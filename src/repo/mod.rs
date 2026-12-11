//! Repository Q/C and Stats
//! 
//! 
//! 
//! 
pub(crate) mod gpt_repository;
pub(crate) use ppkt_wrapper::PpktWrapper;
pub(crate) use cohort_wrapper::CohortWrapper;
pub(crate) mod cohort_dir_iter;
mod compare_ppkt;
pub mod update_report;
pub use update_report::UpdateReport;
mod ppkt_wrapper;
mod cohort_wrapper;
pub mod repo_qc;

use std::{collections::HashSet, path::Path, sync::Arc};
use ontolius::ontology::csr::FullCsrOntology;
use serde::Serialize;

use crate::{RepoQc, cohort_qc::{cohort_dir::CohortDir, cohort_qc::CohortDataQc, qc_report::{QcIssue, QcReport}}, error::PheToolsError, repo::{cohort_dir_iter::CohortDirIter, compare_ppkt::{get_hpo_id_set, load_phenopacket_from_path}, gpt_repository::{GptRepository, UpdateProgress}}};




#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonReport {
    pub id_match: bool,
    pub id_a: String,
    pub id_b: String,
    
    pub added_hpo: Vec<String>,
    pub removed_hpo: Vec<String>,
    
    pub added_variants: Vec<String>,
    pub removed_variants: Vec<String>,
}

pub fn compare_two_phenopackets(path1: String, path2: String, hpo: Arc<FullCsrOntology>) 
    ->  Result<ComparisonReport, String> 
 {
      let a = load_phenopacket_from_path(path1.into(), hpo.clone())?;
    let b = load_phenopacket_from_path(path2.into(), hpo.clone())?;
    let id_match = a.id == b.id;

    let hpo_a: HashSet<String> = get_hpo_id_set(&a);
    let hpo_b: HashSet<String> = get_hpo_id_set(&b);

    let added_hpo = hpo_b.difference(&hpo_a).cloned().collect();
    let removed_hpo = hpo_a.difference(&hpo_b).cloned().collect();

    // 3. Compare Variants (simplified example)
    let var_a: HashSet<_> = a.interpretations.iter()
        .flat_map(|i| &i.diagnosis)
        .flat_map(|d| &d.genomic_interpretations)
        .map(|gi| format!("{:?}", gi)) // Or a specific Variant ID/String
        .collect();
        
    let var_b: HashSet<_> = b.interpretations.iter()
        .flat_map(|i| &i.diagnosis)
        .flat_map(|d| &d.genomic_interpretations)
        .map(|gi| format!("{:?}", gi))
        .collect();

    let added_variants = var_b.difference(&var_a).cloned().collect();
    let removed_variants = var_a.difference(&var_b).cloned().collect();

    let cr = ComparisonReport {
        id_match,
        id_a: a.id.clone(),
        id_b: b.id.clone(),
        added_hpo,
        removed_hpo,
        added_variants,
        removed_variants,
    };
    Ok(cr)
 }




// Update all HPO ids/labels in the entire phenopacket store.
/// `on_progress` is called once per cohort, before it is processed.
pub fn update_all_ppkt<F>(
    ppkt_store_notebook_path: &Path,
    hpo: Arc<FullCsrOntology>,
    on_progress: F,
) -> Result<UpdateReport, String>
where
    F: FnMut(UpdateProgress),
{
    let repo = GptRepository::new(ppkt_store_notebook_path)
        .map_err(|e| e.to_string())?;
    repo.update_all_ppkt(hpo, on_progress).map_err(|e| e.to_string())
}


/// Perform a general quality check on the entire phenopacket store repository
/// ppkt_store_notebook_path points to the directory in PPKT Store that contains the individual gene folders
pub fn get_repo_qc(
    ppkt_store_notebook_path: &Path,
    hpo: Arc<FullCsrOntology>,
) -> Result<RepoQc, String> {
    let cohort_qc = CohortDataQc::new(hpo);
    let mut reports: Vec<QcReport> = Vec::new();
    let mut cohort_count: usize = 0;
    let mut ppkt_count: usize = 0;

    let dir_iter = CohortDirIter::new(ppkt_store_notebook_path).map_err(|e| e.to_string())?;
    for dir_result in dir_iter {
        let cohort_dir = match dir_result {
            Ok(d) => d,
            Err(e) => {
                let mut r = QcReport::new("(unreadable directory)");
                r.issues.push(QcIssue::from(&e));
                reports.push(r);
                continue;
            }
        };

        // problems with the gene directory itself
        let mut dir_report = QcReport::new(&cohort_dir.directory_name);
        for msg in &cohort_dir.loading_errors {
            dir_report.issues.push(QcIssue { domain: "Parse".to_string(), message: msg.clone() });
        }
        for p in &cohort_dir.unexpected_entries {
            dir_report.unexpected_file(&p.to_string_lossy());
        }
        if !dir_report.issues.is_empty() {
            reports.push(dir_report);
        }

        // one QC pass per cohort file
        for cohort_wrap in &cohort_dir.cohort_wrapper_list {
            cohort_count += 1;
            let cohort = cohort_wrap.cohort_data();
            let n_ppkt = cohort.ppkt_count();
            ppkt_count += n_ppkt;
            let report = match cohort_qc.qc_check(cohort) {
                Ok(r) => r,
                Err(e) => {
                    let mut r = QcReport::new(&cohort.acronym());
                    r.issues.push(QcIssue::from(&e));
                    r
                }
            };
            if !report.issues.is_empty() {
                reports.push(report);
            }
        }
    }
    Ok(RepoQc::new(ppkt_store_notebook_path, cohort_count, ppkt_count, reports))
}



#[cfg(test)]
mod tests {
    use phenopackets::ga4gh;
use rstest::{fixture, rstest};

    use crate::{dto::variant_dto::VariantType, test_utils::fixtures::http_client};

    use super::*;

    #[rstest]
    #[ignore = "local file call"]
    fn test_qc() {
        let ppkt_store_directory = "/Users/peterrobinson/GIT/phenopacket-store/notebooks";
        let json_path = "/Users/peterrobinson/data/hpo/hp.json";
        let loader = ontolius::io::OntologyLoaderBuilder::new().obographs_parser().build();
        let hpo: FullCsrOntology = loader.load_from_path(json_path).unwrap();
        let hpo_arc = Arc::new(hpo);
        let path: std::path::PathBuf = std::path::PathBuf::from(ppkt_store_directory);
        let repo_qc = crate::get_repo_qc(&path, hpo_arc.clone()).unwrap(); 
        println!("Q/C report for {}", repo_qc.repo_path.to_string_lossy());
        println!("Cohorts: n={}; total phenopackets: todo", repo_qc.cohort_count);
        let mut i=0;
        for qc_report in repo_qc.errors {
            i += 1;
            for issue in qc_report.issues.iter() {
                println!("[{}-{}-{:?}] {}", i, qc_report.cohort_name, issue.domain, issue.message);
            }
            
        }   
    }

    #[rstest]
    #[ignore = "local file call"]
    fn test_update() {
        let ppkt_store_directory = "/Users/peterrobinson/TMP/notebooks";
        let hpo_path = "/Users/peterrobinson/data/hpo/hp.json";
        let loader = ontolius::io::OntologyLoaderBuilder::new().obographs_parser().build();
        let hpo: FullCsrOntology = loader.load_from_path(hpo_path).unwrap();
        let hpo_arc = Arc::new(hpo);
        let path: std::path::PathBuf = std::path::PathBuf::from(ppkt_store_directory);
        // swallow update progress bar here
        let update_report = crate::update_all_ppkt(&path, hpo_arc, |_|{}).expect("Could not create update report");
        eprintln!("{:?}", update_report);
    }


}