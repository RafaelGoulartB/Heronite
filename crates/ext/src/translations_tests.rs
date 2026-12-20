use super::*;
use crate::manifest::parse;

const BASE: &str = r#"
api = 1
id = "words"
name = "Words"
version = "1.0.0"
author = "Tests"
main = "main.js"
"#;

fn manifest(extra: &str) -> Result<Manifest, ExtError> {
    parse(&format!("{BASE}{extra}"))
}

/// One of every contribution, setting and pick whose text Heronite draws.
const EVERYTHING: &str = r#"
description = "Plans what to play."

[permissions.files]
pick = [{ id = "notes", kind = "folder", access = "read", purpose = "Reads your notes" }]

[[data]]
key = "planned"
scope = "game"
type = "bool"

[[data]]
key = "hours"
scope = "game"
type = "number"

[[data]]
key = "ready"
scope = "global"
type = "bool"

[[contributes.commands]]
id = "export"
label = "Export library"

[[contributes.sidebar]]
id = "side"
label = "Plan in the menu"
command = "export"

[[contributes.library_add_menu]]
id = "add"
label = "Add from the plan"
command = "export"

[[contributes.header_actions]]
id = "head"
label = "Plan button"
command = "export"

[[contributes.nav_pages]]
id = "plan"
label = "Backlog plan"
surface = "plan"

[[contributes.game_menu]]
id = "more"
label = "Plan menu"
when = "data.ready"

[[contributes.game_menu.items]]
id = "first"
label = "Plan it first"
command = "export"

[[contributes.widgets]]
id = "card"
label = "Plan card"
targets = ["drawer"]
surface = "card"

[[contributes.console_shelves]]
id = "shelf"
label = "Plan shelf"

[[contributes.card_badges]]
from = "planned"
tone = "accent"
text = "Planned"

[[contributes.game_fields]]
id = "time"
label = "Planned hours"
target = "game.details"
from = "hours"
tooltip = "Time estimate"
command = "export"

[[contributes.nav_tabs]]
id = "tab"
route = "ext:words/plan"
label = "Plan tab"

[[contributes.keybindings]]
command = "export"
key = "ctrl+alt+e"

[[contributes.search]]
id = "find"
label = "Search the plan"
keyword = "plan"
placeholder = "A game of the plan"

[[contributes.collections]]
id = "next"
label = "Plan collection"
from = "next"

[[contributes.filters]]
id = "planned"
label = "Plan filter"
from = "planned"

[[contributes.sorts]]
id = "hours"
label = "Plan sort"
from = "hours"

[[settings.pages]]
id = "main"
label = "Plan page"

[[settings.sections]]
id = "general"
label = "Plan section"
help = "Plan section help"

[[settings.fields]]
key = "greeting"
type = "text"
label = "Greeting"
help = "Greeting help"
placeholder = "Greeting placeholder"
section = "general"

[[settings.fields]]
key = "mode"
type = "select"
label = "Mode"
options = [{ value = "fast", label = "Fast mode" }, "slow"]

[[settings.fields]]
key = "reset"
type = "button"
label = "Reset"
action = "reset"
confirm = "Reset the plan?"

[[settings.fields]]
key = "games"
type = "list"
label = "Games"

[[settings.fields.item]]
key = "title"
type = "text"
label = "Title of a game"
"#;

/// The texts [`EVERYTHING`] translates, one per field a translation reaches.
const WRITTEN: &[&str] = &[
    "Plans what to play.",
    "Export library",
    "Plan in the menu",
    "Add from the plan",
    "Plan button",
    "Backlog plan",
    "Plan menu",
    "Plan it first",
    "Plan card",
    "Plan shelf",
    "Planned",
    "Planned hours",
    "Time estimate",
    "Plan tab",
    "Search the plan",
    "A game of the plan",
    "Plan collection",
    "Plan filter",
    "Plan sort",
    "Plan page",
    "Plan section",
    "Plan section help",
    "Greeting",
    "Greeting help",
    "Greeting placeholder",
    "Mode",
    "Fast mode",
    "Reset",
    "Reset the plan?",
    "Games",
    "Title of a game",
    "Reads your notes",
];

/// `[translations.<language>]` translating each of `texts` as `<mark> <text>`
/// (clipped to fit a tab's label).
fn table(language: &str, mark: &str, texts: &[&str]) -> String {
    let mut out = format!("\n[translations.{language}]\n");
    for t in texts {
        let value: String = format!("{mark} {t}").chars().take(24).collect();
        out.push_str(&format!("{} = {}\n", toml::Value::String((*t).into()), toml::Value::String(value)));
    }
    out
}

#[test]
fn every_text_heronite_draws_is_translated() {
    let m = manifest(&format!("{EVERYTHING}{}", table("de", "DE", WRITTEN))).unwrap();
    let mut written = m.clone();
    let as_written: Vec<String> = texts(&mut written).into_iter().map(|t| t.text.clone()).collect();
    assert_eq!(as_written, WRITTEN, "every field a translation reaches, in order");

    let mut german = m.localized("de");
    assert!(german.translations.is_empty(), "nothing is left to translate");
    for t in texts(&mut german) {
        assert!(t.text.starts_with("DE "), "{}: {}", t.field, t.text);
    }
    let c = &german.contributes;
    assert_eq!(c.commands[0].label, "DE Export library");
    assert_eq!(c.game_menu[0].items[0].label, "DE Plan it first");
    assert_eq!(c.game_fields[0].label, "DE Planned hours");
    let field = serde_json::to_value(&c.game_fields[0]).unwrap();
    assert_eq!(field["tooltip"], "DE Time estimate");
    assert_eq!(field["command"], "export");
    assert_eq!(c.nav_tabs[0].label.as_deref(), Some("DE Plan tab"));
    assert_eq!(german.description.as_deref(), Some("DE Plans what to play."));
    let crate::schema::FieldKind::Select { options, .. } = &german.settings.fields[1].kind else { panic!("a select") };
    assert_eq!(options[0].label.as_deref(), Some("DE Fast mode"));
    assert_eq!(options[1].label, None, "a plain option is its value, which the script reads");
    assert_eq!(german.permissions.files.pick[0].purpose, "DE Reads your notes");
    assert_eq!(german.name, "Words", "the name identifies the extension");
    assert_eq!(german.localized("de"), german, "translating it again changes nothing");
}

#[test]
fn ids_keys_and_expressions_are_never_translated() {
    let tables = table("de", "DE", &["export", "data.ready", "plan", "planned", "hours", "greeting", "fast", "ctrl+alt+e", "Words"]);
    let m = manifest(&format!("{EVERYTHING}{tables}")).unwrap();
    let german = m.localized("de");
    let c = &german.contributes;
    assert_eq!(c.commands[0].id, "export");
    assert_eq!(c.sidebar[0].command, "export");
    assert_eq!(c.game_menu[0].when.as_deref(), Some("data.ready"));
    assert_eq!(c.nav_pages[0].surface, "plan");
    assert_eq!(c.search[0].keyword, "plan");
    assert_eq!(c.filters[0].from, "planned");
    assert_eq!(c.sorts[0].from, "hours");
    assert_eq!(c.keybindings[0].key, "ctrl+alt+e");
    assert_eq!(german.settings.fields[0].key, "greeting");
    let crate::schema::FieldKind::Select { options, .. } = &german.settings.fields[1].kind else { panic!("a select") };
    assert_eq!(options[0].value, "fast");
    assert_eq!(german.name, "Words");
    let mut unchanged = m.clone();
    unchanged.translations.clear();
    assert_eq!(german, unchanged, "none of these is a text Heronite draws");
}

#[test]
fn a_text_falls_back_to_its_base_language_then_to_what_was_written() {
    let tables = format!("{}{}", table("pt-BR", "BR", &["Export library"]), table("pt", "PT", &["Export library", "Backlog plan"]));
    let m = manifest(&format!("{EVERYTHING}{tables}")).unwrap();
    let br = m.localized("pt-BR");
    assert_eq!(br.contributes.commands[0].label, "BR Export library", "its own language first");
    assert_eq!(br.contributes.nav_pages[0].label, "PT Backlog plan", "then the base language");
    assert_eq!(br.contributes.console_shelves[0].label, "Plan shelf", "then as written");
    assert_eq!(m.localized("pt").contributes.commands[0].label, "PT Export library");
    assert_eq!(m.localized("de").contributes.commands[0].label, "Export library", "no table: as written");
    assert_eq!(m.localized("en"), {
        let mut c = m.clone();
        c.translations.clear();
        c
    });
}

#[test]
fn the_tables_are_read_and_checked() {
    let m = manifest("[translations.pt-BR]\n\"  Hello  \" = \"  Olá  \"\n[translations.de]\n").unwrap();
    assert_eq!(m.translations["pt-BR"]["Hello"], "Olá", "trimmed as the manifest's own texts are");
    assert!(m.translations["de"].is_empty());

    let e = manifest("[translations.pt-PT]\n\"Hello\" = \"Olá\"\n").unwrap_err().to_string();
    assert!(e.contains("translations.pt-PT: Heronite has no language with this code"), "{e}");
    assert!(e.contains("en, pt-BR, pt, es, de, fr, zh-CN, zh, ru, tr"), "it lists the known ones: {e}");

    let e = manifest("[translations.de]\n\"Hello\" = \"\"\n").unwrap_err().to_string();
    assert!(e.contains("translations.de: the translation of \"Hello\" is empty"), "{e}");
    let e = manifest(&format!("[translations.de]\n\"Hello\" = \"{}\"\n", "x".repeat(201))).unwrap_err().to_string();
    assert!(e.contains("is longer than 200 characters"), "{e}");
    let e = manifest("[translations.de]\n\"Hello\" = \"a\\u200bb\"\n").unwrap_err().to_string();
    assert!(e.contains("invisible"), "checked as a HUI text: {e}");
    let e = manifest("[translations.de]\n\"Hello\" = \"a\\u0007b\"\n").unwrap_err().to_string();
    assert!(e.contains("control characters"), "{e}");
    assert!(manifest("[translations.de]\n\"Hello\" = 3\n").is_err(), "a translation is a text");

    let many: String = (0..=MAX_ENTRIES).map(|i| format!("\"t{i}\" = \"u{i}\"\n")).collect();
    let e = manifest(&format!("[translations.de]\n{many}")).unwrap_err().to_string();
    assert!(e.contains("translations.de has more than 400 texts"), "{e}");
    let languages: String = (0..=MAX_LANGUAGES).map(|i| format!("[translations.x{i}]\n")).collect();
    let e = manifest(&languages).unwrap_err().to_string();
    assert!(e.contains("more than 16 languages"), "{e}");
}

#[test]
fn a_translation_longer_than_its_field_allows_is_refused_with_the_field_named() {
    let tooltip = format!("[translations.de]\n\"Time estimate\" = \"{}\"\n", "x".repeat(121));
    let e = manifest(&format!("{EVERYTHING}{tooltip}")).unwrap_err().to_string();
    assert!(e.contains("contributes.game_fields.time.tooltip is longer than 120 characters"), "{e}");
    let long_tab = "[translations.de]\n\"Plan tab\" = \"Der Reiter des Plans für alle\"\n";
    let e = manifest(&format!("{EVERYTHING}{long_tab}")).unwrap_err().to_string();
    assert!(e.contains("translations.de: the translation of contributes.nav_tabs.tab.label is longer than 24 characters"), "{e}");
    let two_lines = "[translations.de]\n\"Export library\" = \"Bibliothek\\nexportieren\"\n";
    let e = manifest(&format!("{EVERYTHING}{two_lines}")).unwrap_err().to_string();
    assert!(e.contains("contributes.commands.export.label has control characters or line breaks"), "{e}");
    let description = "[translations.de]\n\"Plans what to play.\" = \"Plant,\\nwas du spielst.\"\n";
    assert!(manifest(&format!("{EVERYTHING}{description}")).is_ok(), "a description may have line breaks");
}

#[test]
fn unused_names_the_texts_a_table_translates_that_the_manifest_does_not_have() {
    let tables = "[translations.de]\n\"Export library\" = \"Exportieren\"\n\"Import library\" = \"Importieren\"\n";
    let m = manifest(&format!("{EVERYTHING}{tables}")).unwrap();
    assert_eq!(unused(&m), [("de".to_owned(), "Import library".to_owned())]);
}
