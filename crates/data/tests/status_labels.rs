use heronite_data::status::{default_statuses, slug_from_status_name, status_label};
use heronite_i18n::{set, tr, Lang};

#[test]
fn russian_game_statuses_are_distinct_from_playtime_and_statistics() {
    // The language is the program's.
    if !heronite_testing::alone(concat!(module_path!(), "::russian_game_statuses_are_distinct_from_playtime_and_statistics")) {
        return;
    }
    set(Lang::Ru);
    let statuses = default_statuses();
    let name = |slug: &str| statuses.iter().find(|s| s.slug == slug).unwrap().name.as_str();
    assert_eq!(name("played"), "Played");
    assert_eq!(status_label(name("played")), "Наиграна");
    assert_eq!(tr!("Played"), "Наиграно");
    assert_eq!(status_label(name("beaten")), "Пройдена");
    assert_eq!(status_label(name("completed")), "Пройдена на 100%");
    assert_eq!(tr!("Beaten"), "Пройдено");
    assert_eq!(status_label(name("playing")), "Сейчас играю");
    assert_eq!(status_label(name("endless")), "Долгоиграющая");
    assert_eq!(tr!("Playing"), "Играю");
    assert_eq!(status_label(name("on-hold")), "Отложена");
    assert_eq!(status_label(name("abandoned")), "Заброшена");
    assert_eq!(tr!("Abandoned"), "Заброшено");
    assert_eq!(status_label(name("not-played")), "Не запускалась");
    assert_eq!(status_label(name("plan-to-play")), "В планах");
    // A custom name can also be a word with a translation elsewhere.
    assert_eq!(status_label("Play"), "Play");

    // Importing the same names from Playnite should reuse the built-in statuses.
    for status in &statuses {
        let label = status_label(&status.name);
        assert_eq!(slug_from_status_name(label), status.slug, "{label}");
    }

    set(Lang::En);
    for status in &statuses {
        assert_eq!(status_label(&status.name), status.name);
    }
}

#[test]
fn ukrainian_statuses_round_trip_when_imported() {
    if !heronite_testing::alone(concat!(module_path!(), "::ukrainian_statuses_round_trip_when_imported")) {
        return;
    }
    set(Lang::Uk);
    assert_eq!(status_label("Played"), "Зіграно");
    assert_eq!(status_label("Beaten"), "Пройдено");
    for status in default_statuses() {
        let label = status_label(&status.name);
        assert_eq!(slug_from_status_name(label), status.slug, "{label}");
    }
    set(Lang::En);
}

#[test]
fn italian_statuses_round_trip_when_imported() {
    if !heronite_testing::alone(concat!(module_path!(), "::italian_statuses_round_trip_when_imported")) {
        return;
    }
    set(Lang::It);
    assert_eq!(status_label("Beaten"), "Finito");
    for status in default_statuses() {
        let label = status_label(&status.name);
        assert_eq!(slug_from_status_name(label), status.slug, "{label}");
    }
    set(Lang::En);
}
