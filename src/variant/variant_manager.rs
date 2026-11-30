//! VariantManager
//! This class is meant to help validating HGVS variants. The user can send requests from the GUI to validate these
//! variants. If we start with a large number of such variants, then it is possible that the
//! VariantValidator API may not correctly validate all variants; but we add all validated variants
//! to the CohortDto (that the user sends from the front end, because the CohortDto in the front-end
//! represents our source of truth). 
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::{thread};
use std::time::Duration;

use crate::dto::cohort_data::{CohortData, GeneTranscriptData};
use crate::dto::intergenic_variant::IntergenicHgvsVariant;
use crate::dto::variant_dto::{VariantDto, VariantType};
use crate::dto::hgvs_variant::HgvsVariant;
use crate::variant::intergenic_hgvs_validator::IntergenicHgvsValidator;
use crate::variant::structural_validator::StructuralValidator;
use crate::variant::vv_http;
use crate::{variant::hgvs_variant_validator::HgvsVariantValidator};
use crate::dto::structural_variant::StructuralVariant;

const MAX_ATTEMPTS: u32 = 4;
/// Stop a batch after this many service failures in a row (the server isn't answering at all).
const MAX_CONSECUTIVE_SERVICE_ERRORS: u32 = 3;

#[derive(Debug, Default)]
pub struct ValidationReport {
    pub n_validated: usize,
    /// Rejected by the service as invalid: allele -> reason
    pub invalid: HashMap<String, String>,
    /// Not validated because the service failed or timed out: allele -> reason
    pub service_failures: HashMap<String, String>,
}

impl ValidationReport {
    /// Message for the user when a service problem prevented all validation.
    pub fn service_summary(&self) -> Option<String> {
        let first = self.service_failures.values().next()?;
        Some(format!(
            "{first}. No variants could be validated and the table was not changed. Please try again later."
        ))
    }

    /// Reason to store in a table cell for an allele that was not validated.
    pub fn reason_for(&self, allele: &str) -> String {
        if let Some(msg) = self.invalid.get(allele) {
            msg.clone()
        } else if let Some(msg) = self.service_failures.get(allele) {
            msg.clone()
        } else {
            format!("Unknown allele: '{allele}'")
        }
    }
}

pub struct VariantManager {
    hgvs_validator: HgvsVariantValidator,
    structural_validator: StructuralValidator,
    intergenic_validator: IntergenicHgvsValidator,
    /// Gene symbol for the variants we are validating
    gene_symbol: String,
    /// HUGO Gene Nomenclature Committee (HGNC) identifier for the above gene
    hgnc_id: String,
    /// Transcript of reference for the above gene
    transcript: String,
    /// Set of all allele strings (e.g., c.123A>T or DEL Ex 5)
    allele_set: HashSet<String>,   
}


fn build_http_client() -> Result<Arc<reqwest::blocking::Client>, String> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .map(Arc::new)
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

impl VariantManager {
    /// Construct a `VariantManager`` object for a specific gene/HGNC/transcript
    /// # Arguments
    ///
    /// * `symbol`     – Gene symbol (e.g. `"BRCA1"`).
    /// * `hgnc`       – HGNC identifier for the gene (e.g., `"HGNC:123"``).
    /// * `transcript` – Transcript identifier against which the variants should be validated (e.g., `"NM_123.1"`).
    pub fn new(symbol: &str, hgnc: &str, transcript: &str) -> Result<Self, String> {
        let client = build_http_client()?;
        Ok(Self {
            hgvs_validator: HgvsVariantValidator::hg38(client.clone()),
            structural_validator: StructuralValidator::hg38(client.clone())?,
            intergenic_validator: IntergenicHgvsValidator::hg38(client.clone()),
            gene_symbol: symbol.to_string(),
            hgnc_id: hgnc.to_string(),
            transcript: transcript.to_string(),
            allele_set: HashSet::new(),
        })
    }

    /// Construct a VariantManager object for a specific gene/HGNC/transcript
    pub fn from_gene_transcript_dto(dto: &GeneTranscriptData) -> Result<Self, String> {
        Self::new(&dto.gene_symbol, &dto.hgnc_id, &dto.transcript)
    }

    /// Perform up to 4 rounds of validation using the VariantValidator API
    /// For each round, increase the latency between network calls
    pub fn validate_all_variants<F>(
        &mut self,
        all_alleles: &HashSet<String>,
        mut progress_cb: F,
        total_row_count: u32,
    ) -> Result<ValidationReport, String>
    where
        F: FnMut(u32, u32),
    {
        if let Some(bad) = all_alleles.iter().find(|a| !a.is_ascii()) {
            return Err(format!("Non-ASCII character in allele label: '{bad}'"));
        }
        self.allele_set = all_alleles.clone();

        let mut report = ValidationReport::default();
        let mut validated: HashSet<&String> = HashSet::new();
        let mut pending: Vec<&String> = all_alleles.iter().collect();
        let mut latency = 250_u64; // ms between API calls, increased each round
        let mut consecutive_service_errors = 0_u32;
        let mut last_service_error = String::new();

        'rounds: for _ in 0..MAX_ATTEMPTS {
            let mut retry: Vec<&String> = Vec::new();
            for allele in pending {
                match self.validate_allele(allele) {
                    Ok(()) => {
                        validated.insert(allele);
                        consecutive_service_errors = 0;
                    }
                    Err(e) if vv_http::is_service_error(&e) => {
                        // transient: try again in the next round
                        last_service_error = e;
                        consecutive_service_errors += 1;
                        retry.push(allele);
                        if consecutive_service_errors >= MAX_CONSECUTIVE_SERVICE_ERRORS {
                            break 'rounds; // the server is not answering; do not keep waiting on timeouts
                        }
                    }
                    Err(e) => {
                        // the service answered, but rejected this variant: retrying will not help
                        report.invalid.insert(allele.clone(), e);
                        consecutive_service_errors = 0;
                    }
                }
                thread::sleep(Duration::from_millis(latency));
                progress_cb(validated.len() as u32, total_row_count);
            }
            pending = retry;
            if pending.is_empty() {
                break;
            }
            latency += 250;
        }

        report.n_validated = validated.len();
        // everything neither validated nor rejected was lost to service problems
        for allele in all_alleles {
            if !validated.contains(allele) && !report.invalid.contains_key(allele) {
                report.service_failures.insert(allele.clone(), last_service_error.clone());
            }
        }
        Ok(report)
    }

    fn validate_allele(&mut self, allele: &str) -> Result<(), String> {
        if allele.starts_with("c.") || allele.starts_with("n.") {
            self.validate_hgvs(allele)
        } else if allele.starts_with("NC_") {
            self.validate_intergenic(allele)
        } else {
            self.validate_sv(allele)
        }
    }



    /// Perform up to 4 rounds of validation using the VariantValidator API
    /// For each round, increase the latency between network calls
    pub fn validate_all_sv<F>(
        &mut self, all_alleles: &HashSet<String>,
        mut progress_cb: F)  
    -> Result<(), String> 
    where F: FnMut(u32, u32) {
        let mut attempts = 0;
        let max_attempts = 4;
        let mut latency = 250_u64; // time in milliseconds to wait between API calls
        let mut n_validated: u32 = 0;
        let n_alleles = all_alleles.len() as u32;
        self.allele_set = all_alleles.clone();
        while n_validated < n_alleles && attempts < max_attempts {
            for allele in all_alleles {
                if ! allele.is_ascii() {
                    return Err(format!("Non-ASCII character in allele label: '{allele}'"));
                }
                if ! allele.starts_with("c.") 
                    && ! allele.starts_with("n.") 
                    && self.validate_sv(&allele).is_ok() {
                        n_validated += 1;
                }
                // sleep to try to avoid network issues; (start at 250 milliseconds, increase as much in each iteration)
                thread::sleep(Duration::from_millis(latency));
                progress_cb(n_validated, n_alleles);
            }
            latency += 250;
            attempts += 1;
        }
        Ok(())
    }


   pub fn validate_all_hgvs<F>(
        &mut self, all_alleles: &HashSet<String>,
        mut progress_cb: F)  
    -> Result<(), String> 
    where F: FnMut(u32, u32) {
        let n_alleles = all_alleles.len();
        let mut attempts = 0;
        let max_attempts = 4;
        let mut latency = 250 as u64; // time in milliseconds to wait between API calls
        let mut n_validated: u32 = 0;
        let n_alleles = all_alleles.len() as u32;
        self.allele_set = all_alleles.clone();

        while n_validated < n_alleles && attempts < max_attempts {
            for allele in all_alleles {
                if allele.starts_with("c.") || allele.starts_with("n.") {
                    match self.validate_hgvs(allele) {
                        Ok(_) => n_validated += 1,
                        Err(e) => {eprintln!("{e}");} 
                    }
                } 
                // sleep to try to avoid network issues; (start at 250 milliseconds, increase as much in each iteration)
                thread::sleep(Duration::from_millis(latency));
                progress_cb(n_validated, n_alleles);
            }
            latency += 250;
            attempts += 1;
        }       
        // When we get here, we will have all variants that could be validated. If some were not validated, either we had not
        // internet or there is actually an error. We will enter their variantKey as na, and the front end will need to do something.
        Ok(())
    }

   


    /// Completely analogous to validate_all_sv, see there for documentation
    fn validate_hgvs(&mut self, hgvs: &str) -> Result<(), String> {
        let vv_dto = VariantDto::hgvs_c(hgvs, &self.transcript, &self.hgnc_id, &self.gene_symbol);
        self.hgvs_validator.validate(vv_dto)
    }

    fn validate_intergenic(&mut self, intergenic: &str) -> Result<(), String> {
        let vv_dto = VariantDto::hgvs_g(intergenic, &self.hgnc_id, &self.gene_symbol);
        self.intergenic_validator.validate(vv_dto)
    }

    pub(crate) fn get_validated_hgvs(&mut self, hgvs: &str) 
    -> Result<HgvsVariant, String> {
        let vv_dto = VariantDto::hgvs_c(hgvs, &self.transcript, &self.hgnc_id, &self.gene_symbol);
        self.hgvs_validator.get_validated_hgvs(&vv_dto)
    }

    pub fn get_validated_structural_variant(&mut self, allele: &str, var_type: VariantType)
    -> Result<StructuralVariant, String> {
        let vv_dto = VariantDto::sv(allele, &self.transcript, &self.hgnc_id, &self.gene_symbol, var_type);
        self.structural_validator.get_validated_sv(&vv_dto)
    }

    pub(crate) fn get_validated_intergenic_hgvs(&mut self, hgvs: &str) 
    -> Result<IntergenicHgvsVariant, String> {
        let vv_dto = VariantDto::hgvs_g(hgvs, &self.hgnc_id, &self.gene_symbol);
        println!("123 - vv_dto {:?}", &vv_dto);
        self.intergenic_validator.get_validated_g_hgvs(&vv_dto)
    }


    /// Validates a single structural variant (SV) string.
    ///
    /// This function creates a `VariantDto` from the provided SV string and
    /// uses the `structural_validator` to perform validation. Validation
    /// includes checking the variant format and encoding it as a
    /// chromosomal structural variant.
    ///
    /// # Arguments
    ///
    /// * `sv` - A structural variant string, e.g., `DEL Ex 5` or other symbolic non-precise SVs.
    ///
    /// # Returns
    ///
    /// * `Ok(())` if the variant was successfully validated and added to the
    ///   set of validated structural variants.
    /// * `Err(String)` if validation failed (e.g., invalid format or
    ///   unsupported variant type).
    ///
    /// # Notes
    ///
    /// This function is intended to be called multiple times for multiple
    /// variants. Once a variant is validated, it is stored internally and
    /// will be skipped in subsequent calls.
    pub fn validate_sv(&mut self, sv: &str) -> Result<(), String> {
        let vv_dto = VariantDto::sv(sv, &self.transcript, &self.hgnc_id, &self.gene_symbol, VariantType::Sv);
        self.structural_validator.validate(vv_dto)
    }
    
    /// Take ownership of the map of validated HGVS variants (map is replaced with empty map in the struct)
    pub fn hgvs_map(&mut self) -> HashMap<String, HgvsVariant> {
        self.hgvs_validator.hgvs_map()
    }
    /// Take ownership of the map of validated Structural variants
    pub fn sv_map(&mut self) -> HashMap<String, StructuralVariant> {
        self.structural_validator.sv_map()
    }

    pub fn intergenic_map(&mut self) -> HashMap<String, IntergenicHgvsVariant> {
        self.intergenic_validator.ig_map()
    }

    /// Analyze cohort variants and report their validation status.
    ///
    /// This method iterates over all alleles observed in the cohort and
    /// aggregates them into a per-variant summary. Each unique variant is
    /// represented by a [`VariantDto`] that records how often it occurs and
    /// whether it has been validated.
    ///
    /// The resulting DTOs are intended for consumption by the front end,
    /// allowing it to identify which variants still require validation.
    ///
    /// # Arguments
    ///
    /// * `cohort_dto` – Cohort data containing observed alleles and variant definitions.
    ///
    /// # Returns
    ///
    /// * `Ok(Vec<VariantDto>)` containing one entry per unique variant observed
    ///   in the cohort.
    /// * `Err(String)` if variant analysis cannot be completed.
    ///
    /// # Behavior
    ///
    /// * Variants are keyed by allele identifier.
    /// * If a variant can be resolved to an HGVS or structural variant, the
    ///   corresponding [`VariantDto`] is created from that representation.
    /// * If a variant cannot be resolved, it is marked as
    ///   [`VariantType::Unknown`] and flagged as not validated.
    ///
    /// # Notes
    ///
    /// * Variant counts reflect the total number of times an allele appears across
    ///   all cohort rows (i.e., biallelic variants in a sample are counted 2 times).
    /// * Unknown or unresolved variants are still included in the output to
    ///   ensure completeness.
    pub fn analyze_variants(&self, cohort_dto: CohortData)
    -> Result<Vec<VariantDto>, String> {
        let mut var_ana_map: HashMap<String, VariantDto> = HashMap::new();
        for row in &cohort_dto.rows {
            for allele_key in row.allele_count_map.keys() {
                if let Some(hgvs) = cohort_dto.hgvs_variants.get(allele_key) {
                    var_ana_map
                        .entry(allele_key.to_string()) // key type = String
                        .and_modify(|existing| {
                            existing.count += 1; 
                        })
                        .or_insert_with(|| VariantDto::from_hgvs(hgvs, allele_key));
                } else if let Some(sv) = cohort_dto.structural_variants.get(allele_key) {
                    var_ana_map
                        .entry(allele_key.to_string()) 
                        .and_modify(|existing| {
                            existing.count += 1; 
                        })
                        .or_insert_with(|| VariantDto::from_sv(sv, allele_key));   
                } else {
                    let v_ana = VariantDto::not_validated(allele_key);
                    var_ana_map.insert(allele_key.to_string(), v_ana);
                }
            }
        }
        let var_list: Vec<VariantDto> = var_ana_map.into_values().collect();
        Ok(var_list)
    }


}



#[cfg(test)]
mod tests {
    use crate::{dto::{structural_variant::StructuralVariant, variant_dto::VariantType}, variant::variant_manager::VariantManager};

    

    #[test]
    #[ignore = "API call"]
    fn test_sv_key_is_identical() {
        let label = "deletion of exons 2-9";
        let mut manager = VariantManager::new("CNTNAP2", "HGNC:13830", "NM_014141.6")
            .expect("Could not create variant manager");
        let sv = manager.validate_sv(label);
        let sv = manager.get_validated_structural_variant(label, VariantType::Del).unwrap();
        let vkey = StructuralVariant::generate_variant_key(label, "CNTNAP2", crate::dto::structural_variant::SvType::Sv);
        assert_eq!(sv.variant_key(), vkey);
    }   

    #[test]
     #[ignore = "API call"]
    fn test_malformed_sv() {
        // Note this test does not make it to the API and thus does not touch the network
        let label = "deletion:c.[6236 + 1_6237–1]_[6432 + 1_6433–1]del";
        let hgnc = "HGNC:15625";
        let symbol = "NBAS";
        let transcript = "NM_015909.4";
        let mut manager = VariantManager::new(symbol, hgnc, transcript).expect("Could not create variant manager");
        let sv = manager.get_validated_structural_variant(label, VariantType::Del);
        let result = manager.validate_sv(label);
        assert!(result.is_err());
        let err_msg = result.unwrap_err();
        assert_eq!( "'deletion:c.[6236\u{2009}+\u{2009}1_6237–1]_[6432\u{2009}+\u{2009}1_6433–1]del': Non-ASCII character '\u{2009}' at index 16", err_msg);
    }


    #[test]
    #[ignore = "API call"]
    fn test_intergenic() {
        let symbol = "KLF1";
        let transcript = "NM_006563.5";
        let hgnc = "HGNC:6345";
        let allele = "NC_000019.10:g.12887294G>A";
        let mut manager = VariantManager::new(symbol, hgnc, transcript).expect("Could not create variant manager");
        let result = manager.get_validated_intergenic_hgvs(allele);
        assert!(result.is_ok());
        let ig = result.unwrap();
        println!("{:?}", ig);
    }

    #[test]
    #[ignore = "API call"]
    fn test_intergenic_tmem216() {
        let symbol = "TMEM216";
        let transcript = "NM_001173990.3";
        let hgnc = "HGNC:25018";
        let allele = "NC_000011.10:g.61392563G>T";
        let mut manager = VariantManager::new(symbol, hgnc, transcript).expect("Could not create variant manager");
        let result = manager.get_validated_intergenic_hgvs(allele);
        assert!(result.is_ok());
       let ig = result.unwrap();
        println!("{:?}", ig);
    }


    #[test]
    #[ignore = "API call"]
    fn test_intergenic_snord118() {
         let symbol = "SNORD118";
        let transcript = "NR_033294.1";
        let hgnc = "HGNC:32952";
        let allele = "NC_000017.11:g.8173448G>C";
         let mut manager = VariantManager::new(symbol, hgnc, transcript).expect("Could not create variant manager");
        let result = manager.get_validated_intergenic_hgvs(allele);
        assert!(result.is_ok());
       let ig = result.unwrap();
        println!("{:?}", ig);

    }


}