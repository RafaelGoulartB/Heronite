//! `[translations.<language>]`: the texts Heronite draws from a manifest
//! (command names, menu items, tabs, page and widget titles, settings
//! labels, the description), in the languages of Heronite's interface.
//!
//! ```toml
//! [translations.pt-BR]
//! "Export library…" = "Exportar biblioteca…"
//! ```
//!
//! A table is keyed by a text as the manifest writes it; its value is that
//! text in the table's language. Heronite resolves them once, when the
//! interface reads the manifest ([`crate::Manifest::localized`]): the
//! script never sees a translation, and ids, keys, `when` expressions and
//! the values of `[[data]]` are never translated. The extension's `name`
//! is not translated either: it identifies the extension.

use std::collections::{BTreeMap, BTreeSet};

use heronite_package::id::check_text;

use crate::manifest::{err, shown, Manifest, MenuItem};
use crate::schema::{FieldKind, SettingField};
use crate::ExtError;

/// The most languages one manifest translates into.
pub const MAX_LANGUAGES: usize = 16;
/// The most texts one language translates.
pub const MAX_ENTRIES: usize = 400;
/// The most characters of a translation (a field with a lower limit keeps
/// its own).
pub const MAX_VALUE: usize = 200;
/// The most characters of a text a table names (the longest text a
/// manifest may write, its `description`).
const MAX_KEY: usize = 300;

/// Language code → (text as written → its translation).
pub type Translations = BTreeMap<String, BTreeMap<String, String>>;

/// The language codes a table may be for: those of Heronite's interface
/// ([`heronite_i18n::Lang::code`]) and their base languages (`pt`, `zh`),
/// which serve every variant of the language.
pub fn known_languages() -> Vec<&'static str> {
    let mut out = Vec::new();
    for lang in heronite_i18n::Lang::ALL {
        let code = lang.code();
        out.push(code);
        if let Some((base, _)) = code.split_once('-') {
            out.push(base);
        }
    }
    out
}

/// Checks the tables as read: known languages, their number and size, and
/// each key and value as a text of the interface is checked.
pub(crate) fn parse(raw: Translations) -> Result<Translations, ExtError> {
    if raw.len() > MAX_LANGUAGES {
        return Err(err(format!("[translations] has more than {MAX_LANGUAGES} languages")));
    }
    let known = known_languages();
    let mut out = Translations::new();
    for (language, table) in raw {
        if !known.contains(&language.as_str()) {
            return Err(err(format!(
                "translations.{}: Heronite has no language with this code; the codes are {}",
                shown(&language),
                known.join(", ")
            )));
        }
        let at = format!("translations.{language}");
        if table.len() > MAX_ENTRIES {
            return Err(err(format!("{at} has more than {MAX_ENTRIES} texts")));
        }
        let mut texts = BTreeMap::new();
        for (key, value) in table {
            let key = key.trim().to_owned();
            check_text(&format!("{at}: a text it translates"), &key, MAX_KEY, true).map_err(err)?;
            let value = value.trim().to_owned();
            check_text(&format!("{at}: the translation of \"{}\"", shown(&key)), &value, MAX_VALUE, true).map_err(err)?;
            texts.insert(key, value);
        }
        out.insert(language, texts);
    }
    Ok(out)
}

/// A text of the manifest Heronite draws: where it is (for an error), the
/// text, and the rules its field has (most characters, line breaks).
struct Text<'a> {
    field: String,
    text: &'a mut String,
    max: usize,
    newlines: bool,
}

/// The texts [`texts`] gathers.
struct Gathered<'a>(Vec<Text<'a>>);

impl<'a> Gathered<'a> {
    /// A text on one line.
    fn line(&mut self, field: String, text: &'a mut String, max: usize) {
        self.0.push(Text { field, text, max, newlines: false });
    }
}

/// Every text of `m` that a translation applies to, in order.
fn texts(m: &mut Manifest) -> Vec<Text<'_>> {
    let Manifest { description, contributes: c, settings, permissions, .. } = m;
    let mut out = Gathered(Vec::new());
    if let Some(d) = description {
        out.0.push(Text { field: "description".into(), text: d, max: 300, newlines: true });
    }
    for cmd in &mut c.commands {
        out.line(format!("contributes.commands.{}.label", cmd.id), &mut cmd.label, 80);
    }
    for (at, items) in
        [("sidebar", &mut c.sidebar), ("library_add_menu", &mut c.library_add_menu), ("header_actions", &mut c.header_actions)]
    {
        for item in items {
            out.line(format!("contributes.{at}.{}.label", item.id), &mut item.label, 60);
        }
    }
    for p in &mut c.nav_pages {
        out.line(format!("contributes.nav_pages.{}.label", p.id), &mut p.label, 40);
    }
    menu_texts("contributes.game_menu", &mut c.game_menu, &mut out);
    for w in &mut c.widgets {
        if let Some(label) = &mut w.label {
            out.line(format!("contributes.widgets.{}.label", w.id), label, 60);
        }
    }
    for s in &mut c.console_shelves {
        out.line(format!("contributes.console_shelves.{}.label", s.id), &mut s.label, 40);
    }
    for b in &mut c.card_badges {
        if let Some(text) = &mut b.text {
            out.line(format!("contributes.card_badges.{}.text", shown(&b.from)), text, 24);
        }
    }
    for f in &mut c.game_fields {
        out.line(format!("contributes.game_fields.{}.label", f.id), &mut f.label, crate::library_views::MAX_LABEL);
        if let Some(text) = &mut f.tooltip {
            out.line(format!("contributes.game_fields.{}.tooltip", f.id), text, crate::library_views::MAX_FIELD_TOOLTIP);
        }
    }
    for t in &mut c.nav_tabs {
        if let Some(label) = &mut t.label {
            out.line(format!("contributes.nav_tabs.{}.label", t.id), label, 24);
        }
    }
    for s in &mut c.search {
        out.line(format!("contributes.search.{}.label", s.id), &mut s.label, 60);
        if let Some(placeholder) = &mut s.placeholder {
            out.line(format!("contributes.search.{}.placeholder", s.id), placeholder, 120);
        }
    }
    let views = crate::library_views::MAX_LABEL;
    for v in &mut c.collections {
        out.line(format!("contributes.collections.{}.label", v.id), &mut v.label, views);
    }
    for v in &mut c.filters {
        out.line(format!("contributes.filters.{}.label", v.id), &mut v.label, views);
    }
    for v in &mut c.sorts {
        out.line(format!("contributes.sorts.{}.label", v.id), &mut v.label, views);
    }
    for p in &mut settings.pages {
        out.line(format!("settings.pages.{}.label", p.id), &mut p.label, 40);
    }
    for s in &mut settings.sections {
        out.line(format!("settings.sections.{}.label", s.id), &mut s.label, 60);
        if let Some(help) = &mut s.help {
            out.line(format!("settings.sections.{}.help", s.id), help, 300);
        }
    }
    for f in &mut settings.fields {
        let at = format!("setting {}", f.key);
        field_texts(&at, f, &mut out);
    }
    for p in &mut permissions.files.pick {
        out.line(format!("permissions.files.pick.{}.purpose", p.id), &mut p.purpose, 120);
    }
    out.0
}

fn menu_texts<'a>(at: &str, items: &'a mut [MenuItem], out: &mut Gathered<'a>) {
    for item in items {
        let here = format!("{at}.{}", item.id);
        out.line(format!("{here}.label"), &mut item.label, 60);
        menu_texts(&format!("{here}.items"), &mut item.items, out);
    }
}

fn field_texts<'a>(at: &str, f: &'a mut SettingField, out: &mut Gathered<'a>) {
    if let Some(label) = &mut f.label {
        out.line(format!("{at}.label"), label, 80);
    }
    if let Some(help) = &mut f.help {
        out.line(format!("{at}.help"), help, 300);
    }
    if let Some(placeholder) = &mut f.placeholder {
        out.line(format!("{at}.placeholder"), placeholder, 120);
    }
    match &mut f.kind {
        FieldKind::Select { options, .. } | FieldKind::Multiselect { options, .. } => {
            for o in options {
                if let Some(label) = &mut o.label {
                    out.line(format!("{at}.options.{}.label", o.value), label, 60);
                }
            }
        }
        FieldKind::Button { confirm: Some(confirm), .. } => out.line(format!("{at}.confirm"), confirm, 200),
        FieldKind::List { item: nested, .. } | FieldKind::Table { column: nested, .. } => {
            for sub in nested {
                let here = format!("{at}.{}", sub.key);
                field_texts(&here, sub, out);
            }
        }
        _ => {}
    }
}

/// The translation of `text` into `language`: its own table's, else its
/// base language's (`pt` for `pt-BR`), else none.
fn lookup<'a>(translations: &'a Translations, language: &str, text: &str) -> Option<&'a String> {
    let base = language.split_once('-').map(|(base, _)| base);
    std::iter::once(language).chain(base).find_map(|code| translations.get(code)?.get(text.trim()))
}

/// Refuses a translation that breaks the rules of the field whose text it
/// translates (a tab's label is shorter than a command's), naming the field.
pub(crate) fn check(m: &mut Manifest) -> Result<(), ExtError> {
    let translations = std::mem::take(&mut m.translations);
    let result = (|| {
        for t in texts(m) {
            for (language, table) in &translations {
                let Some(value) = table.get(t.text.trim()) else { continue };
                check_text(&format!("translations.{language}: the translation of {}", t.field), value, t.max, t.newlines).map_err(err)?;
            }
        }
        Ok(())
    })();
    m.translations = translations;
    result
}

/// `m` with its texts in `language` ([`lookup`]'s order, then the text as
/// written). Its `translations` are left out: there is nothing left to
/// translate, so translating it again changes nothing.
pub(crate) fn localized(m: &Manifest, language: &str) -> Manifest {
    let mut out = m.clone();
    let translations = std::mem::take(&mut out.translations);
    if translations.is_empty() {
        return out;
    }
    for t in texts(&mut out) {
        if let Some(value) = lookup(&translations, language, t.text) {
            *t.text = value.clone();
        }
    }
    out
}

/// The texts `m`'s tables translate that are nowhere in the manifest, as
/// `(language, text)`: a mistake, or a table shared by several manifests.
pub fn unused(m: &Manifest) -> Vec<(String, String)> {
    let mut copy = m.clone();
    let written: BTreeSet<String> = texts(&mut copy).into_iter().map(|t| t.text.trim().to_owned()).collect();
    let mut out = Vec::new();
    for (language, table) in &m.translations {
        for key in table.keys().filter(|k| !written.contains(k.as_str())) {
            out.push((language.clone(), key.clone()));
        }
    }
    out
}

#[cfg(test)]
#[path = "translations_tests.rs"]
mod tests;
