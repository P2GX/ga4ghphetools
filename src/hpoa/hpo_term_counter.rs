use std::collections::{HashMap, HashSet};

use ontolius::{Identified, ontology::{OntologyTerms, TaxonomyWalk, csr::FullCsrOntology}};

use crate::{dto::{cohort_data::{CohortData, RowData}, hpo_term_dto::{CellValueInner, HpoTermDuplet}}, hpoa::counted_hpo_term::CountedHpoTerm};


/// A term of the cohort and the indices of the HPO columns that are used to count it.
struct CohortTerm<'a> {
    header: &'a HpoTermDuplet,
    /// Usually one column. More than one if the cohort has duplicate columns or both an outdated and the current id of the term.
    columns: Vec<usize>,
    /// The columns of all descendants of the term
    descendant_columns: Vec<usize>,
}

impl CohortTerm<'_> {

    /// Is there a value other than "na" for the term itself?
    fn is_ascertained(&self, row: &RowData) -> bool {
        Self::has_cell(row, &self.columns, CellValueInner::is_ascertained)
    }

    /// Get one value per individual, so that nobody is counted more than once for a term.
    /// Observed (the term or a descendant) has precedence over excluded.
    fn value(&self, row: &RowData) -> CellValueInner {
        if Self::has_cell(row, &self.columns, CellValueInner::is_observed)
            || Self::has_cell(row, &self.descendant_columns, CellValueInner::is_observed) {
            CellValueInner::Observed
        } else if Self::has_cell(row, &self.columns, CellValueInner::is_excluded) {
            CellValueInner::Excluded
        } else {
            CellValueInner::Na
        }
    }

    fn has_cell(row: &RowData, columns: &[usize], test: fn(&CellValueInner) -> bool) -> bool {
        columns.iter().filter_map(|i| row.hpo_data.get(*i)).any(|cell| test(&cell.entry))
    }
}


pub struct HpoTermCounter {
}


impl HpoTermCounter {

    /// Extract a list of CountedHpoTerm objects for the HPO terms of the cohort for each PMID.
    ///
    /// If a term is observed in an individual, then all of its ancestors are inferred to be observed, too. The
    /// cohort usually has "na" for the ancestor in this case (see `sanitize_cohort_data`), and so an individual is
    /// counted as observed for each term of the cohort that is an ancestor of one of the observed terms. This is also
    /// done if the ancestor is excluded, because `sanitize_cohort_data` gives precedence to the observed descendant, too.
    /// A term that is "na" for all individuals of a PMID is not output for this PMID, even if it could be inferred.
    pub fn pmid_term_count_list(
        cohort_dto: &CohortData,
        hpo: &FullCsrOntology
    ) 
    -> Result<Vec<CountedHpoTerm>, String> {
        let cohort_terms = Self::get_cohort_terms(cohort_dto, hpo);
        let mut counted_term_list: Vec<CountedHpoTerm> = Vec::new();
        let mut pmid_to_row_list_d : HashMap<&str, Vec<&RowData>> = HashMap::new();
        for row in &cohort_dto.rows {
            pmid_to_row_list_d
                .entry(&row.individual_data.pmid)
                .or_default()
                .push(row);
        }
        // When we get here, we have a list of individuals for each PMID. For the HPOA output, we want to represent them as
        // HPO terms with the correct frequencies.
        for (pmid, row_list) in &pmid_to_row_list_d {
            for term in &cohort_terms {
                if ! row_list.iter().any(|row| term.is_ascertained(row)) {
                    continue; // Some of our upstream data has "na" values for a specific HPO term. There is no use adding these non-values to the HPOA (because they would yield 0/0)
                }
                let mut cterm = CountedHpoTerm::new(term.header.hpo_id(), term.header.hpo_label(), pmid);
                for row in row_list {
                    cterm.increment_value(&term.value(row));
                }
                counted_term_list.push(cterm);
            }
        }
        Ok(counted_term_list)
    }

    /// Get the distinct terms of the HPO columns. Columns with an outdated (alternative) and the current id belong to the same
    /// term, and the column with the current id is used for the output. This function does not validate the ids (see `CohortDataQc`):
    /// a column with an id that is malformed or not in the ontology is a term without ancestors.
    fn get_cohort_terms<'a>(
        cohort_dto: &'a CohortData,
        hpo: &FullCsrOntology
    ) -> Vec<CohortTerm<'a>> {
        let mut current_ids: Vec<String> = Vec::new();
        let mut ancestor_ids: Vec<HashSet<String>> = Vec::new();
        for header in &cohort_dto.hpo_headers {
            let term = header.to_term_id().ok().and_then(|tid| hpo.term_by_id(&tid));
            current_ids.push(term.map_or_else(|| header.hpo_id().to_string(), |t| t.identifier().to_string()));
            ancestor_ids.push(term
                .map(|t| hpo.iter_ancestor_ids(t.identifier()).map(|tid| tid.to_string()).collect())
                .unwrap_or_default());
        }
        let mut cohort_terms: Vec<CohortTerm> = Vec::new();
        for (i, current_id) in current_ids.iter().enumerate() {
            let columns: Vec<usize> = (0..current_ids.len()).filter(|j| current_ids[*j] == *current_id).collect();
            if columns[0] < i {
                continue; // same term as a previous column
            }
            let header_idx = columns.iter().copied().find(|j| cohort_dto.hpo_headers[*j].hpo_id() == current_id).unwrap_or(i);
            cohort_terms.push(CohortTerm {
                header: &cohort_dto.hpo_headers[header_idx],
                columns,
                descendant_columns: (0..ancestor_ids.len()).filter(|j| ancestor_ids[*j].contains(current_id)).collect(),
            });
        }
        cohort_terms
    }

}
