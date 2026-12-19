use heronite_i18n::{set, trn, Lang};

#[test]
fn polish_metadata_review_uses_all_four_plural_categories() {
    set(Lang::Pl);
    for (count, expected) in [
        (1.0, "Sprawdź wynik uzupełniania metadanych dla 1 gry"),
        (2.0, "Sprawdź wyniki uzupełniania metadanych dla 2 gier"),
        (5.0, "Sprawdź wyniki uzupełniania metadanych dla 5 gier"),
        (12.0, "Sprawdź wyniki uzupełniania metadanych dla 12 gier"),
        (22.0, "Sprawdź wyniki uzupełniania metadanych dla 22 gier"),
        (1.5, "Sprawdź wyniki uzupełniania metadanych. Liczba gier: 1.5"),
    ] {
        assert_eq!(trn!(count, "Check the metadata result for {n} game", "Check the metadata results for {n} games"), expected);
    }
}
