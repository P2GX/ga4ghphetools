use std::collections::BTreeSet;
use crate::{dto::cohort_data::{CohortData, ModeOfInheritance}, error::cohort_error::CohortError};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SexKind { Male, Female, Other }

pub(crate) fn sex_kind(sex: &str) -> SexKind {
    match sex.trim().to_ascii_uppercase().as_str() {
        "M" | "MALE" => SexKind::Male,
        "F" | "FEMALE" => SexKind::Female,
        _ => SexKind::Other,
    }
}

/// Allowed allele counts in the disease gene, or None if no MOI is recognised
/// (then the row is not judged).
pub(crate)  fn allowable_allele_counts(moi_list: &[ModeOfInheritance], sex: SexKind) -> Option<BTreeSet<usize>> {
    let mut allowed = BTreeSet::new();
    let mut recognised = false;
    for moi in moi_list {
        if moi.is_autosomal_dominant() || moi.is_pseudoautosomal_dominant() {
            allowed.insert(1);
            recognised = true;
        } else if moi.is_autosomal_recessive() || moi.is_pseudoautosomal_recessive() {
            allowed.insert(2);
            recognised = true;
        } else if moi.is_x_chromosomal() {
            recognised = true;
            allowed.insert(1);
            if sex != SexKind::Male {
                allowed.insert(2);   // females and unknown sex: heterozygous or homozygous
            }
        }
    }
    recognised.then_some(allowed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    const AD: &str = "HP:0000006";
    const AR: &str = "HP:0000007";
    const XL: &str = "HP:0001417";    // X-linked inheritance
    const XLR: &str = "HP:0001419";   // X-linked recessive
    const XLD: &str = "HP:0001423";   // X-linked dominant
    const PAD: &str = "HP:0034340";   // pseudoautosomal dominant
    const PAR: &str = "HP:0034341";   // pseudoautosomal recessive
    const MITO: &str = "HP:0001427";  // mitochondrial: not judged
    const YLINKED: &str = "HP:0001450";

    fn moi(id: &str) -> ModeOfInheritance {
        ModeOfInheritance {
            hpo_id: id.to_string(),
            hpo_label: "test".to_string(),
            citation: "PMID:1".to_string(),
        }
    }

    fn mois(ids: &[&str]) -> Vec<ModeOfInheritance> {
        ids.iter().map(|id| moi(id)).collect()
    }

    fn set(counts: &[usize]) -> Option<BTreeSet<usize>> {
        Some(counts.iter().copied().collect())
    }

    // ---------- sex_kind ----------

    #[rstest]
    #[case("M", SexKind::Male)]
    #[case("m", SexKind::Male)]
    #[case(" M ", SexKind::Male)]
    #[case("MALE", SexKind::Male)]
    #[case("male", SexKind::Male)]
    #[case("F", SexKind::Female)]
    #[case("f", SexKind::Female)]
    #[case("FEMALE", SexKind::Female)]
    #[case("Female", SexKind::Female)]
    #[case("O", SexKind::Other)]
    #[case("U", SexKind::Other)]
    #[case("", SexKind::Other)]
    #[case("na", SexKind::Other)]
    #[case("unknown", SexKind::Other)]
    fn test_sex_kind(#[case] input: &str, #[case] expected: SexKind) {
        assert_eq!(expected, sex_kind(input));
    }

    // ---------- single MOI, autosomal ----------

    #[rstest]
    #[case(AD, SexKind::Male, &[1])]
    #[case(AD, SexKind::Female, &[1])]
    #[case(AD, SexKind::Other, &[1])]
    #[case(AR, SexKind::Male, &[2])]
    #[case(AR, SexKind::Female, &[2])]
    #[case(AR, SexKind::Other, &[2])]
    #[case(PAD, SexKind::Male, &[1])]
    #[case(PAD, SexKind::Female, &[1])]
    #[case(PAR, SexKind::Male, &[2])]
    #[case(PAR, SexKind::Female, &[2])]
    fn test_autosomal_counts_do_not_depend_on_sex(
        #[case] moi_id: &str,
        #[case] sex: SexKind,
        #[case] expected: &[usize],
    ) {
        assert_eq!(set(expected), allowable_allele_counts(&mois(&[moi_id]), sex));
    }

    // ---------- single MOI, X-linked ----------

    #[rstest]
    #[case(XL)]
    #[case(XLR)]
    #[case(XLD)]
    fn test_x_linked_male_has_exactly_one_allele(#[case] moi_id: &str) {
        assert_eq!(set(&[1]), allowable_allele_counts(&mois(&[moi_id]), SexKind::Male));
    }

    #[rstest]
    #[case(XL, SexKind::Female)]
    #[case(XLR, SexKind::Female)]
    #[case(XLD, SexKind::Female)]
    #[case(XL, SexKind::Other)]
    #[case(XLR, SexKind::Other)]
    #[case(XLD, SexKind::Other)]
    fn test_x_linked_female_or_unknown_sex_has_one_or_two(
        #[case] moi_id: &str,
        #[case] sex: SexKind,
    ) {
        assert_eq!(set(&[1, 2]), allowable_allele_counts(&mois(&[moi_id]), sex));
    }

    // ---------- multiple MOIs: union of the allowed counts ----------

    #[rstest]
    #[case(&[AD, AR], SexKind::Male, &[1, 2])]
    #[case(&[AD, AR], SexKind::Female, &[1, 2])]
    #[case(&[AD, XL], SexKind::Male, &[1])]
    #[case(&[AD, XL], SexKind::Female, &[1, 2])]
    #[case(&[AR, XLR], SexKind::Male, &[1, 2])]
    #[case(&[AR, XLR], SexKind::Female, &[1, 2])]
    #[case(&[XLR, XLD], SexKind::Male, &[1])]
    fn test_multiple_moi_gives_union(
        #[case] ids: &[&str],
        #[case] sex: SexKind,
        #[case] expected: &[usize],
    ) {
        assert_eq!(set(expected), allowable_allele_counts(&mois(ids), sex));
    }

    #[test]
    fn test_duplicate_moi_entries_do_not_change_result() {
        assert_eq!(set(&[1]), allowable_allele_counts(&mois(&[AD, AD]), SexKind::Male));
    }

    // ---------- unrecognised or empty MOI: the row is not judged ----------

    #[rstest]
    #[case(&[])]
    #[case(&[MITO])]
    #[case(&[YLINKED])]
    #[case(&[MITO, YLINKED])]
    fn test_unrecognised_or_empty_moi_returns_none(#[case] ids: &[&str]) {
        for sex in [SexKind::Male, SexKind::Female, SexKind::Other] {
            assert_eq!(None, allowable_allele_counts(&mois(ids), sex));
        }
    }

    #[test]
    fn test_unrecognised_moi_is_ignored_when_another_is_recognised() {
        assert_eq!(set(&[1]), allowable_allele_counts(&mois(&[MITO, AD]), SexKind::Female));
    }

    #[test]
    fn test_moi_matching_uses_hpo_id_not_label() {
        let mislabelled = ModeOfInheritance {
            hpo_id: AD.to_string(),
            hpo_label: "Autosomal recessive inheritance".to_string(),
            citation: String::new(),
        };
        assert_eq!(set(&[1]), allowable_allele_counts(&[mislabelled], SexKind::Male));
    }
}