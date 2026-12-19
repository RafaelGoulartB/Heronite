use heronite_i18n::{set, tr, trc, Lang};

#[test]
fn action_type_label_and_typing_hint_have_distinct_polish_meanings() {
    set(Lang::Pl);
    assert_eq!(trc!("console action", "Type"), "Typ");
    assert_eq!(tr!("Type"), "Wpisz");

    set(Lang::En);
    assert_eq!(trc!("console action", "Type"), "Type");
    assert_eq!(tr!("Type"), "Type");
}
