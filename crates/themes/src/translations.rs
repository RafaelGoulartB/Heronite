//! API 2 layout literals. Data, action ids, native labels and templates
//! never go through these tables. Lookups return plain text to draw.
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use heronite_package::id::check_text;
use toml::Table;

use crate::layout::{LayoutNode, LayoutTarget, LayoutTree, TabLabel};
use crate::ThemeError;

const MAX_LOCALES: usize = 16;
const MAX_ENTRIES: usize = 400;
pub(crate) const MAX_TEXT: usize = 120;
pub(crate) const MAX_BUTTON: usize = 80;
pub(crate) const MAX_TAB: usize = 40;

pub(crate) fn capabilities() -> serde_json::Value {
    serde_json::json!({
        "maxLocales": MAX_LOCALES, "maxEntriesPerLocale": MAX_ENTRIES,
        "literals": { "text.value": MAX_TEXT, "button.label": MAX_BUTTON, "tab.label": MAX_TAB },
    })
}

/// Language and optional region. Canonical codes from the UI are borrowed
/// so translating a label on each visible game card doesn't allocate.
fn locale(code: &str) -> Option<Cow<'_, str>> {
    let (base, region) = match code.split_once(['-', '_']) {
        Some((base, region)) if region.len() == 2 && region.bytes().all(|b| b.is_ascii_alphabetic()) => (base, Some(region)),
        Some(_) => return None,
        None => (code, None),
    };
    if !(2..=3).contains(&base.len()) || !base.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    if base.bytes().all(|b| b.is_ascii_lowercase())
        && region.is_none_or(|r| code.contains('-') && r.bytes().all(|b| b.is_ascii_uppercase()))
    {
        return Some(Cow::Borrowed(code));
    }
    let mut canonical = base.to_ascii_lowercase();
    if let Some(region) = region {
        canonical.push('-');
        canonical.push_str(&region.to_ascii_uppercase());
    }
    Some(Cow::Owned(canonical))
}

fn literal<'a>(at: &str, text: &'a str) -> Result<&'a str, ThemeError> {
    check_text(at, text, MAX_TEXT, false).map_err(ThemeError::Manifest)?;
    let text = text.trim();
    if text.is_empty() || text.starts_with('@') || text.contains(['{', '}']) {
        return Err(ThemeError::Manifest(format!("{at} needs a non-empty literal without braces or a leading @")));
    }
    Ok(text)
}

/// Shared by the package and its resolved themes, independent of language.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ThemeTranslations(Arc<BTreeMap<String, BTreeMap<String, String>>>);

impl ThemeTranslations {
    pub(crate) fn parse(tables: &Table) -> Result<Self, ThemeError> {
        if tables.len() > MAX_LOCALES {
            return Err(ThemeError::Manifest(format!("translations: at most {MAX_LOCALES} locales")));
        }
        let mut out = BTreeMap::new();
        for (raw, table) in tables {
            let code = locale(raw).ok_or_else(|| ThemeError::Manifest(format!("translations: invalid locale {raw:?}")))?;
            let at = format!("translations.{code}");
            let entries = table.as_table().ok_or_else(|| ThemeError::Manifest(format!("{at} must be a table")))?;
            if entries.len() > MAX_ENTRIES {
                return Err(ThemeError::Manifest(format!("{at}: at most {MAX_ENTRIES} entries")));
            }
            let mut texts = BTreeMap::new();
            for (raw_key, value) in entries {
                let key = literal(&at, raw_key)?;
                let field = format!("{at}.{key:?}");
                let value = value.as_str().ok_or_else(|| ThemeError::Manifest(format!("{field} must be text")))?;
                let translation = literal(&field, value)?;
                if texts.insert(key.to_owned(), translation.to_owned()).is_some() {
                    return Err(ThemeError::Manifest(format!("{field} is given twice")));
                }
            }
            if out.insert(code.into_owned(), texts).is_some() {
                return Err(ThemeError::Manifest(format!("{at} is given twice")));
            }
        }
        Ok(Self(Arc::new(out)))
    }

    /// A literal may serve several purposes, so apply the strictest size
    /// limit from every expanded layout, including inactive branches.
    pub(crate) fn check_layouts<'a>(&self, layouts: &'a BTreeMap<LayoutTarget, LayoutTree>) -> Result<(), ThemeError> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut limits = BTreeMap::new();
        let mut record = |text: &'a str, max: usize| {
            let limit = limits.entry(text.trim()).or_insert(max);
            *limit = (*limit).min(max);
        };
        for tree in layouts.values() {
            tree.root.visit(&mut |node| match node {
                LayoutNode::Text { value, template: false, .. } => record(value, MAX_TEXT),
                LayoutNode::Button { button, .. } => {
                    if let Some(label) = &button.label {
                        record(label, MAX_BUTTON);
                    }
                }
                LayoutNode::Tabs { tabs, .. } => {
                    for tab in tabs {
                        if let TabLabel::Text(label) = &tab.label {
                            record(label, MAX_TAB);
                        }
                    }
                }
                _ => {}
            });
        }
        for (code, table) in self.0.iter() {
            for (key, value) in table {
                let Some(&max) = limits.get(key.as_str()) else {
                    return Err(ThemeError::Manifest(format!("translations.{code}: no layout uses the literal {key:?}")));
                };
                if value.chars().count() > max {
                    return Err(ThemeError::Manifest(format!("translations.{code}.{key:?} is longer than {max} characters")));
                }
            }
        }
        Ok(())
    }

    /// Exact locale, base language, then the unchanged source, per string.
    pub(crate) fn lookup<'a>(&'a self, language: &str, text: &'a str) -> &'a str {
        if self.0.is_empty() {
            return text;
        }
        let code = language.trim().split(['.', '@']).next().unwrap_or_default();
        let Some(code) = locale(code) else { return text };
        let key = text.trim();
        let get = |code: &str| self.0.get(code)?.get(key).map(String::as_str);
        get(&code).or_else(|| code.split_once('-').and_then(|(base, _)| get(base))).unwrap_or(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::tests::MINIMAL;
    use crate::package::{assemble, MANIFEST};
    use crate::{resolve, ThemeManifest, ThemePackage};

    fn manifest(extra: &str) -> String {
        format!("{}\n{extra}", MINIMAL.replace("api = 1", "api = 2"))
    }

    fn theme(extra: &str, xml: &str) -> Result<ThemePackage, ThemeError> {
        assemble(
            vec![(MANIFEST.into(), manifest(extra).into_bytes()), ("layouts/focus.xml".into(), xml.as_bytes().to_vec())],
            "test".into(),
        )
    }

    #[test]
    fn per_literal_fallback_is_live_case_sensitive_and_one_pass() {
        let pkg = theme(
            r#"[translations.pt]
                More = "Mais"
                Details = "Mais detalhes"
                Mais = "Outra coisa"
                [translations.PT_br]
                " Details " = " Detalhes "
                [translations.es]
                More = "Más""#,
            r#"<col>
                <defs><component id="action" params="title"><button action="toggle.details" label="{param.title}"/></component></defs>
                <use component="action" title="More"/>
                <when expr="state.details"><tabs><tab id="a" label="Details"><text value="Mais"/></tab></tabs></when>
            </col>"#,
        )
        .unwrap();
        assert!(ThemeManifest::parse_with_warnings(&pkg.manifest_text).unwrap().1.is_empty());
        let zip = crate::package::deterministic_zip(&pkg.files).unwrap();
        let pkg = crate::package::read_zip(&zip).unwrap();
        let theme = resolve(&pkg, &Default::default(), None);
        assert_eq!(theme.translate("pt-BR", "More"), "Mais");
        assert_eq!(theme.translate("pt-BR", "Details"), "Detalhes");
        assert_eq!(theme.translate("PT_br.UTF-8", "  Details "), "Detalhes");
        assert_eq!(theme.translate("pt-PT", "Details"), "Mais detalhes");
        assert_eq!(theme.translate("pt", "Details"), "Mais detalhes");
        assert_eq!(theme.translate("es_MX", "More"), "Más");
        assert_eq!(theme.translate("pt-BR", "more"), "more");
        assert_eq!(theme.translate("fr", " More "), " More ");
        assert_eq!(theme.translate("pt-?", "More"), "More");
        assert_eq!(theme.translate("pt-BR", "Missing"), "Missing");
        assert!(matches!(locale("pt-BR"), Some(Cow::Borrowed(_))));
    }

    #[test]
    fn tables_require_api_two_and_safe_distinct_literals() {
        let legacy = assemble(vec![(MANIFEST.into(), MINIMAL.as_bytes().to_vec())], "legacy".into()).unwrap();
        assert_eq!(resolve(&legacy, &Default::default(), None).translate("pt", "  Old "), "  Old ");
        assert!(ThemeManifest::parse(&format!("{MINIMAL}\n[translations.pt]")).unwrap_err().to_string().contains("api = 2"));
        for extra in [
            "[translations]\npt = 1",
            "[translations.pt-AB-CD]",
            "[translations.pt_]",
            "[translations.123]",
            "[translations.pt-BR]\n[translations.PT_br]",
            "[translations.pt]\na = 'One'\n' a ' = 'Two'",
            "[translations.pt]\n' ' = 'X'",
            "[translations.pt]\na = ' '",
            "[translations.pt]\na = 1",
            "[translations.pt]\na = ['bar']",
            "[translations.pt]\na = 'a\u{202e}b'",
            "[translations.pt]\n'a\u{200b}' = 'bar'",
            "[translations.pt]\na = \"line\\nbreak\"",
            "[translations.pt]\na = '{ext.demo.x}'",
            "[translations.pt]\n'{game.title}' = 'abc'",
            "[translations.pt]\n'@overview' = 'abc'",
            "[translations.pt]\na = '@details'",
        ] {
            assert!(ThemeManifest::parse(&manifest(extra)).is_err(), "{extra}");
        }
    }

    #[test]
    fn limits_apply_to_every_language_and_use_of_the_same_source() {
        let mut entries = String::from("[translations.pt]\n");
        for i in 0..MAX_ENTRIES {
            entries.push_str(&format!("label{i} = 'OK'\n"));
        }
        ThemeManifest::parse(&manifest(&entries)).unwrap();
        entries.push_str("more = 'No'\n");
        assert!(ThemeManifest::parse(&manifest(&entries)).is_err());
        let mut tables = String::new();
        for c in 'a'..='p' {
            tables.push_str(&format!("[translations.a{c}]\n"));
        }
        ThemeManifest::parse(&manifest(&tables)).unwrap();
        tables.push_str("[translations.fr]\n");
        assert!(ThemeManifest::parse(&manifest(&tables)).is_err());

        for (xml, limit) in [
            (r#"<col><text value="More"/></col>"#, 120),
            (r#"<col><button action="view.focus" label="More"/></col>"#, 80),
            (r#"<col><text value="More"/><when expr="false"><tabs><tab id="t" label="More"/></tabs></when></col>"#, 40),
        ] {
            let table = format!("[translations.pt]\nMore = '{}'\n", "á".repeat(limit));
            theme(&table, xml).unwrap();
            let too_long = format!("{table}[translations.pt-BR]\nMore = '{}'", "á".repeat(limit + 1));
            assert!(theme(&too_long, xml).unwrap_err().to_string().contains(&limit.to_string()));
        }
    }

    #[test]
    fn templates_commands_native_labels_and_identifiers_are_not_translation_sources() {
        let xml = r#"<col>
            <text template="Example"/>
            <button action="view.focus"/>
            <button action="ext:demo.run"/>
            <tabs><tab id="mine" label="@overview"/></tabs>
        </col>"#;
        for key in ["Example", "Focus", "view.focus", "ext:demo.run", "mine", "Overview", "unused"] {
            let e = theme(&format!("[translations.pt]\n'{key}' = 'Text'"), xml).unwrap_err();
            assert!(e.to_string().contains("no layout uses"), "{e}");
        }
    }

    #[test]
    fn markup_stays_plain_text_and_never_becomes_a_layout_node() {
        let literal = r#"<button action="view.focus"/>"#;
        let pkg = theme(&format!("[translations.pt]\nLabel = '{literal}'"), r#"<col><text value="Label"/></col>"#).unwrap();
        let theme = resolve(&pkg, &Default::default(), None);
        assert_eq!(theme.translate("pt", "Label"), literal);
        assert_eq!(theme.layouts.focus.unwrap().node_count(), 2);
        let caps = crate::layout::parser::capabilities();
        assert_eq!(caps["translations"]["literals"]["tab.label"], 40);
        assert_eq!(caps["translations"]["maxEntriesPerLocale"], 400);
    }
}
