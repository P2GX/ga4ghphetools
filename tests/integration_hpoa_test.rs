/// Tests for the frequencies in the HPOA output

use std::{collections::HashMap, sync::Arc};

use ga4ghphetools::{dto::{cohort_data::{CohortData, DiseaseData, IndividualData, ModeOfInheritance, RowData}, hpo_term_dto::{CellValue, HpoTermDuplet}}, hpoa};
use ontolius::ontology::csr::FullCsrOntology;
use rstest::rstest;
mod common;

use crate::common::hpo_fixture::hpo;

const PMID_1: &str = "PMID:11111111";
const PMID_2: &str = "PMID:22222222";

const NYSTAGMUS: (&str, &str) = ("Nystagmus", "HP:0000639");
const VERTICAL_NYSTAGMUS: (&str, &str) = ("Vertical nystagmus", "HP:0010544");
const SEIZURE: (&str, &str) = ("Seizure", "HP:0001250");
/// Alternative id of Seizure
const SEIZURE_OUTDATED: (&str, &str) = ("Seizure", "HP:0001275");
/// Myoclonic seizure is a grandchild of Seizure
const MYOCLONIC_SEIZURE: (&str, &str) = ("Myoclonic seizure", "HP:0032794");
const NOT_IN_HPO: (&str, &str) = ("Not in this HPO version", "HP:9999999");
const MALFORMED: (&str, &str) = ("Malformed id", "not-a-term-id");


/// Create a cohort from its HPO columns and one (PMID, cell values) pair per individual
fn make_cohort(headers: &[(&str, &str)], individuals: &[(&str, &[&str])]) -> CohortData {
    let disease = DiseaseData {
        disease_id: "OMIM:168885".to_string(),
        disease_label: "Test disease".to_string(),
        mode_of_inheritance_list: vec![ModeOfInheritance {
            hpo_id: "HP:0000006".to_string(),
            hpo_label: "Autosomal dominant inheritance".to_string(),
            citation: PMID_1.to_string(),
        }],
        gene_transcript_list: vec![],
    };
    let hpo_headers = headers.iter().map(|(label, id)| HpoTermDuplet::new(*label, *id)).collect();
    let rows = individuals
        .iter()
        .enumerate()
        .map(|(i, (pmid, cells))| RowData {
            individual_data: IndividualData::new(pmid, "title", &format!("individual {i}"), "", "na", "na", "na", "U"),
            disease_id_list: vec![disease.disease_id.clone()],
            allele_count_map: HashMap::new(),
            hpo_data: cells.iter().map(|cell| cell.parse::<CellValue>().unwrap()).collect(),
        })
        .collect();
    CohortData::mendelian(disease, hpo_headers, rows, "2025-03-03")
}

/// Get the frequency for a term and PMID from the HPOA output, or None if there is no such row
fn get_frequency(cohort: &CohortData, hpo: Arc<FullCsrOntology>, term: (&str, &str), pmid: &str) -> Option<String> {
    let table = hpoa::get_hpoa_dataframe(cohort.clone(), hpo, "0000-0002-0736-9199").unwrap();
    let column = |name: &str| table[0].iter().position(|field| field == name).unwrap();
    let (id_idx, pmid_idx, freq_idx) = (column("phenotypeID"), column("publication"), column("frequency"));
    let rows: Vec<_> = table.iter().filter(|row| row[id_idx] == term.1 && row[pmid_idx] == pmid).collect();
    assert!(rows.len() < 2, "expected at most one row for {} and {}", term.1, pmid);
    rows.first().map(|row| row[freq_idx].clone())
}


/// OMIM:168885, PMID:35737950: seven individuals have Vertical nystagmus, and Nystagmus is excluded in two other individuals.
/// The frequency of Nystagmus was 0/2.
#[rstest]
fn test_individuals_with_descendant_are_counted(hpo: Arc<FullCsrOntology>) {
    let mut individuals: Vec<(&str, &[&str])> = vec![(PMID_1, &["na", "observed"]); 7];
    individuals.extend(vec![(PMID_1, &["excluded", "na"] as &[&str]); 2]);
    let cohort = make_cohort(&[NYSTAGMUS, VERTICAL_NYSTAGMUS], &individuals);
    assert_eq!(Some("7/9".to_string()), get_frequency(&cohort, hpo.clone(), NYSTAGMUS, PMID_1));
    assert_eq!(Some("7/7".to_string()), get_frequency(&cohort, hpo, VERTICAL_NYSTAGMUS, PMID_1));
}

/// The first individual has different combinations of cell values for Seizure and Myoclonic seizure. Both terms are excluded
/// in a second individual.
#[rstest]
#[case("na", "observed", "1/2", "1/2")]
#[case("na", "P2Y", "1/2", "1/2")] // an onset means that the term was observed
#[case("observed", "observed", "1/2", "1/2")] // individual is counted only once
#[case("excluded", "observed", "1/2", "1/2")] // conflict, same solution as in sanitize_cohort_data
#[case("observed", "na", "1/2", "0/1")]
#[case("observed", "excluded", "1/2", "0/2")]
#[case("excluded", "na", "0/2", "0/1")]
#[case("na", "excluded", "0/1", "0/2")]
#[case("na", "na", "0/1", "0/1")]
fn test_ancestor_and_descendant_cell_values(
    #[case] ancestor: &str,
    #[case] descendant: &str,
    #[case] expected_ancestor: &str,
    #[case] expected_descendant: &str,
    #[values(true, false)] ancestor_first: bool,
    hpo: Arc<FullCsrOntology>
) {
    let cohort = if ancestor_first {
        make_cohort(&[SEIZURE, MYOCLONIC_SEIZURE], &[(PMID_1, &[ancestor, descendant]), (PMID_1, &["excluded", "excluded"])])
    } else {
        make_cohort(&[MYOCLONIC_SEIZURE, SEIZURE], &[(PMID_1, &[descendant, ancestor]), (PMID_1, &["excluded", "excluded"])])
    };
    assert_eq!(Some(expected_ancestor.to_string()), get_frequency(&cohort, hpo.clone(), SEIZURE, PMID_1));
    assert_eq!(Some(expected_descendant.to_string()), get_frequency(&cohort, hpo, MYOCLONIC_SEIZURE, PMID_1));
}

/// A term without any ascertained value for a PMID is not output, even if it can be inferred from a descendant
#[rstest]
fn test_no_row_for_term_that_is_not_ascertained(hpo: Arc<FullCsrOntology>) {
    let cohort = make_cohort(&[SEIZURE, MYOCLONIC_SEIZURE], &[(PMID_1, &["na", "observed"]), (PMID_2, &["excluded", "na"])]);
    assert_eq!(None, get_frequency(&cohort, hpo.clone(), SEIZURE, PMID_1));
    assert_eq!(Some("0/1".to_string()), get_frequency(&cohort, hpo, SEIZURE, PMID_2));
}

/// Individuals from different publications are not mixed, and an unrelated term is not affected
#[rstest]
fn test_counts_are_separate_for_each_pmid(hpo: Arc<FullCsrOntology>) {
    let cohort = make_cohort(
        &[SEIZURE, MYOCLONIC_SEIZURE, NYSTAGMUS],
        &[
            (PMID_1, &["na", "observed", "excluded"]),
            (PMID_1, &["excluded", "na", "na"]),
            (PMID_2, &["excluded", "na", "excluded"])
        ]
    );
    assert_eq!(Some("1/2".to_string()), get_frequency(&cohort, hpo.clone(), SEIZURE, PMID_1));
    assert_eq!(Some("0/1".to_string()), get_frequency(&cohort, hpo.clone(), SEIZURE, PMID_2));
    assert_eq!(Some("0/1".to_string()), get_frequency(&cohort, hpo.clone(), NYSTAGMUS, PMID_1));
    assert_eq!(Some("0/1".to_string()), get_frequency(&cohort, hpo, NYSTAGMUS, PMID_2));
}

/// The cohort may contain an id that was merged into another term
#[rstest]
fn test_outdated_ancestor_id(hpo: Arc<FullCsrOntology>) {
    let cohort = make_cohort(
        &[SEIZURE_OUTDATED, MYOCLONIC_SEIZURE],
        &[(PMID_1, &["na", "observed"]), (PMID_1, &["excluded", "na"])]
    );
    assert_eq!(Some("1/2".to_string()), get_frequency(&cohort, hpo, SEIZURE_OUTDATED, PMID_1));
}

/// An individual is counted only once per term if there are several columns for the term. The output has the current id.
#[rstest]
#[case([SEIZURE, SEIZURE])]
#[case([SEIZURE, SEIZURE_OUTDATED])]
#[case([SEIZURE_OUTDATED, SEIZURE])]
fn test_several_columns_for_one_term(#[case] columns: [(&str, &str); 2], hpo: Arc<FullCsrOntology>) {
    let cohort = make_cohort(
        &[columns[0], columns[1], MYOCLONIC_SEIZURE],
        &[
            (PMID_1, &["observed", "na", "observed"]),
            (PMID_1, &["observed", "observed", "na"]),
            (PMID_1, &["excluded", "na", "observed"]),
            (PMID_1, &["observed", "excluded", "na"]),
            (PMID_1, &["excluded", "excluded", "na"])
        ]
    );
    assert_eq!(Some("4/5".to_string()), get_frequency(&cohort, hpo.clone(), SEIZURE, PMID_1));
    assert_eq!(None, get_frequency(&cohort, hpo, SEIZURE_OUTDATED, PMID_1));
}

/// A term that is not in the ontology is counted without its ancestors. The export does not validate the ids.
#[rstest]
fn test_term_not_in_ontology(#[values(NOT_IN_HPO, MALFORMED)] term: (&str, &str), hpo: Arc<FullCsrOntology>) {
    let cohort = make_cohort(&[SEIZURE, term], &[(PMID_1, &["excluded", "observed"])]);
    assert_eq!(Some("0/1".to_string()), get_frequency(&cohort, hpo.clone(), SEIZURE, PMID_1));
    assert_eq!(Some("1/1".to_string()), get_frequency(&cohort, hpo, term, PMID_1));
}

/// A malformed id in a column without values does not prevent the export of the other columns
#[rstest]
fn test_malformed_id_in_unused_column(hpo: Arc<FullCsrOntology>) {
    let cohort = make_cohort(&[SEIZURE, MALFORMED], &[(PMID_1, &["excluded", "na"])]);
    assert_eq!(Some("0/1".to_string()), get_frequency(&cohort, hpo.clone(), SEIZURE, PMID_1));
    assert_eq!(None, get_frequency(&cohort, hpo, MALFORMED, PMID_1));
}
