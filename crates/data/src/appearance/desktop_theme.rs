//! The desktop theme in use and its options, kept in `appearance.json` beside
//! [`super::Appearance`] under keys of their own:
//!
//! - `desktopTheme`: the id of the installed theme in use (missing: the
//!   built-in look);
//! - `desktopThemeOptions`: per theme id, the variant picked and the values
//!   of its options (`{"nord": {"variant": "frost", "options": {...}}}`),
//!   kept for a theme not in use so switching back finds them;
//! - `desktopThemeLists`: the addresses of the lists of themes the user
//!   added.
//!
//! [`DesktopThemePrefs::save`] writes only these keys (read-modify-write), so
//! the appearance settings and keys a later version adds stay as they are,
//! and [`super::Appearance::save`] leaves these alone. Loading is lenient:
//! anything missing or wrong is left out.

use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json_store;
use crate::paths::AppPaths;

const ACTIVE_KEY: &str = "desktopTheme";
const OPTIONS_KEY: &str = "desktopThemeOptions";
const LISTS_KEY: &str = "desktopThemeLists";

/// The most lists of themes kept.
pub const MAX_THEME_LISTS: usize = 32;

/// A theme's id as `heronite_package::id::valid_id` checks it (this crate
/// sits below that one): 2 to 40 lowercase letters and digits in groups
/// joined by single dashes.
fn theme_id(id: &str) -> bool {
    (2..=40).contains(&id.len())
        && id.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

/// What the user picked for one theme.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ThemeOptionsState {
    /// The variant picked (one the theme's manifest names); `None`: its
    /// default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// The values of its options, by option id, as the theme's manifest
    /// types them (checked against it when the theme is applied).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, serde_json::Value>,
}

impl ThemeOptionsState {
    /// Nothing picked: the theme's defaults.
    pub fn is_empty(&self) -> bool {
        self.variant.is_none() && self.options.is_empty()
    }

    fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let variant = map.get("variant").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
        let options = match map.get("options") {
            Some(Value::Object(o)) => o.iter().filter(|(k, _)| !k.trim().is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => BTreeMap::new(),
        };
        Some(Self { variant, options })
    }
}

/// The desktop theme settings (see the module).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopThemePrefs {
    /// The id of the theme in use; `None`: the built-in look.
    pub active_theme: Option<String>,
    /// What was picked for each theme, by theme id.
    pub theme_options: BTreeMap<String, ThemeOptionsState>,
    /// The lists of themes the user added (addresses), in the order added.
    pub theme_lists: Vec<String>,
}

impl DesktopThemePrefs {
    /// Reads the keys of `doc` (the whole of `appearance.json`).
    pub fn from_value(doc: &Value) -> Self {
        let active_theme = doc.get(ACTIVE_KEY).and_then(Value::as_str).map(str::trim).filter(|id| theme_id(id)).map(str::to_owned);
        let theme_options = match doc.get(OPTIONS_KEY) {
            Some(Value::Object(map)) => map
                .iter()
                .filter(|(id, _)| theme_id(id))
                .filter_map(|(id, v)| Some((id.clone(), ThemeOptionsState::from_value(v)?)))
                .filter(|(_, state)| !state.is_empty())
                .collect(),
            _ => BTreeMap::new(),
        };
        let mut theme_lists: Vec<String> = Vec::new();
        if let Some(Value::Array(items)) = doc.get(LISTS_KEY) {
            for url in items.iter().filter_map(Value::as_str).map(str::trim).filter(|u| !u.is_empty()) {
                if theme_lists.len() < MAX_THEME_LISTS && !theme_lists.iter().any(|u| u == url) {
                    theme_lists.push(url.to_owned());
                }
            }
        }
        Self { active_theme, theme_options, theme_lists }
    }

    /// Sets the keys of `doc` (an object) to these settings; a key whose
    /// value is the default is removed. Other keys are left alone.
    pub fn write_into(&self, doc: &mut serde_json::Map<String, Value>) {
        match &self.active_theme {
            Some(id) => doc.insert(ACTIVE_KEY.into(), Value::String(id.clone())),
            None => doc.remove(ACTIVE_KEY),
        };
        let options: serde_json::Map<String, Value> = self
            .theme_options
            .iter()
            .filter(|(_, state)| !state.is_empty())
            .filter_map(|(id, state)| Some((id.clone(), serde_json::to_value(state).ok()?)))
            .collect();
        if options.is_empty() {
            doc.remove(OPTIONS_KEY);
        } else {
            doc.insert(OPTIONS_KEY.into(), Value::Object(options));
        }
        if self.theme_lists.is_empty() {
            doc.remove(LISTS_KEY);
        } else {
            doc.insert(LISTS_KEY.into(), Value::Array(self.theme_lists.iter().cloned().map(Value::String).collect()));
        }
    }

    /// What was picked for `id`; the defaults when nothing was.
    pub fn options_of(&self, id: &str) -> ThemeOptionsState {
        self.theme_options.get(id).cloned().unwrap_or_default()
    }

    /// A missing or unreadable file gives the defaults.
    pub fn load(paths: &AppPaths) -> Self {
        match json_store::read_value(&paths.appearance()) {
            Ok(value) if value.is_object() => Self::from_value(&value),
            _ => Self::default(),
        }
    }

    /// Writes these keys atomically; every other key of the file is kept.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        json_store::update_value(&paths.appearance(), |doc| {
            if !doc.is_object() {
                *doc = Value::Object(Default::default());
            }
            self.write_into(doc.as_object_mut().expect("object"));
            Ok(())
        })
    }

    /// Changes the settings as saved now (read, `f`, write), so two changes
    /// made one after the other never undo each other. Returns them as
    /// written.
    pub fn update(paths: &AppPaths, f: impl FnOnce(&mut Self)) -> Result<Self> {
        json_store::update_value(&paths.appearance(), |doc| {
            if !doc.is_object() {
                *doc = Value::Object(Default::default());
            }
            let mut prefs = Self::from_value(doc);
            f(&mut prefs);
            prefs.write_into(doc.as_object_mut().expect("object"));
            Ok(prefs)
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::appearance::{Appearance, Theme};

    fn paths(dir: &std::path::Path) -> AppPaths {
        AppPaths { config: dir.join("cfg"), cache: dir.join("cache") }
    }

    fn sample() -> DesktopThemePrefs {
        let mut options = BTreeMap::new();
        options.insert("accent".to_owned(), json!("#88c0d0"));
        options.insert("compact".to_owned(), json!(true));
        options.insert("radius".to_owned(), json!(6));
        let mut theme_options = BTreeMap::new();
        theme_options.insert("nord".to_owned(), ThemeOptionsState { variant: Some("frost".into()), options });
        theme_options.insert("dracula".to_owned(), ThemeOptionsState { variant: Some("dark".into()), options: BTreeMap::new() });
        DesktopThemePrefs {
            active_theme: Some("nord".into()),
            theme_options,
            theme_lists: vec!["https://themes.example.org/index.json".into()],
        }
    }

    #[test]
    fn missing_or_corrupt_file_gives_the_built_in_look() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        assert_eq!(DesktopThemePrefs::load(&p), DesktopThemePrefs::default());
        std::fs::create_dir_all(&p.config).unwrap();
        std::fs::write(p.appearance(), "not json").unwrap();
        assert_eq!(DesktopThemePrefs::load(&p), DesktopThemePrefs::default());
        std::fs::write(p.appearance(), "[1, 2]").unwrap();
        assert_eq!(DesktopThemePrefs::load(&p), DesktopThemePrefs::default());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        let prefs = sample();
        prefs.save(&p).unwrap();
        assert_eq!(DesktopThemePrefs::load(&p), prefs);
        let on_disk = json_store::read_value(&p.appearance()).unwrap();
        assert_eq!(on_disk["desktopTheme"], "nord");
        assert_eq!(
            on_disk["desktopThemeOptions"]["nord"],
            json!({"variant": "frost", "options": {"accent": "#88c0d0", "compact": true, "radius": 6}})
        );
        assert_eq!(on_disk["desktopThemeOptions"]["dracula"], json!({"variant": "dark"}), "no empty options written");
        assert_eq!(on_disk["desktopThemeLists"], json!(["https://themes.example.org/index.json"]));
        // Back to the built-in look: the keys go.
        DesktopThemePrefs::default().save(&p).unwrap();
        let on_disk = json_store::read_value(&p.appearance()).unwrap();
        assert_eq!(on_disk, json!({}));
    }

    #[test]
    fn it_lives_beside_the_appearance_and_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        std::fs::create_dir_all(&p.config).unwrap();
        std::fs::write(p.appearance(), r#"{"later": {"x": 1}, "theme": "light"}"#).unwrap();
        sample().save(&p).unwrap();
        let appearance = Appearance::load(&p);
        assert_eq!(appearance.theme, Theme::Light, "the appearance read as before");
        Appearance { collection_opacity: 40., ..appearance }.save(&p).unwrap();
        assert_eq!(DesktopThemePrefs::load(&p), sample(), "saving the appearance keeps the theme");
        DesktopThemePrefs { active_theme: None, ..sample() }.save(&p).unwrap();
        assert_eq!(Appearance::load(&p).collection_opacity, 40., "saving the theme keeps the appearance");
        let on_disk = json_store::read_value(&p.appearance()).unwrap();
        assert_eq!(on_disk["later"], json!({"x": 1}));
        assert!(on_disk.get("desktopTheme").is_none());
    }

    #[test]
    fn loading_is_lenient() {
        let doc = json!({
            "desktopTheme": "Not An Id",
            "desktopThemeOptions": {
                "nord": {"variant": "  ", "options": {"accent": "#fff", "": 1}, "later": true},
                "../evil": {"variant": "x"},
                "solar": "not an object",
                "empty": {},
                "mono": {"variant": 3, "options": [1]}
            },
            "desktopThemeLists": ["https://a.org/i.json", " https://a.org/i.json ", 4, "", "https://b.org/i.json"]
        });
        let prefs = DesktopThemePrefs::from_value(&doc);
        assert_eq!(prefs.active_theme, None, "an id that is not one");
        assert_eq!(prefs.theme_options.keys().collect::<Vec<_>>(), ["nord"]);
        let nord = prefs.options_of("nord");
        assert_eq!(nord.variant, None);
        assert_eq!(nord.options.keys().collect::<Vec<_>>(), ["accent"]);
        assert_eq!(prefs.options_of("missing"), ThemeOptionsState::default());
        assert_eq!(prefs.theme_lists, ["https://a.org/i.json", "https://b.org/i.json"], "each once, in order");
        assert_eq!(DesktopThemePrefs::from_value(&json!({"desktopTheme": " nord "})).active_theme.as_deref(), Some("nord"));
        assert_eq!(DesktopThemePrefs::from_value(&json!({"desktopTheme": 5})).active_theme, None);
        let many: Vec<String> = (0..MAX_THEME_LISTS + 5).map(|i| format!("https://l{i}.org/i.json")).collect();
        assert_eq!(DesktopThemePrefs::from_value(&json!({ "desktopThemeLists": many })).theme_lists.len(), MAX_THEME_LISTS);
    }

    #[test]
    fn update_changes_what_is_saved_now() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        sample().save(&p).unwrap();
        let after = DesktopThemePrefs::update(&p, |t| t.active_theme = Some("dracula".into())).unwrap();
        assert_eq!(after.active_theme.as_deref(), Some("dracula"));
        assert_eq!(after.options_of("nord").variant.as_deref(), Some("frost"), "the rest as saved");
        assert_eq!(DesktopThemePrefs::load(&p), after);
    }
}
