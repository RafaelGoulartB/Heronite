//! The choices a setting gets from the app (`options_from`: statuses,
//! categories, platforms, stores, smart categories, or the records of a
//! `list` setting), loaded off the UI thread.

use std::collections::BTreeMap;

use heronite_data::categories::Categories;
use heronite_data::smart_groups::SmartGroups;
use heronite_data::DataPaths;
use heronite_ext::schema::{Choice, OptionsSource};
use serde_json::Value;

/// `(stored id, shown name)` of each choice.
pub(super) type Choices = Vec<(String, String)>;

const STORES: [(&str, &str); 10] = [
    ("steam", "Steam"),
    ("epic", "Epic Games"),
    ("gog", "GOG"),
    ("amazon", "Amazon Games"),
    ("xbox", "Xbox"),
    ("battlenet", "Battle.net"),
    ("ea", "EA app"),
    ("ubisoft", "Ubisoft Connect"),
    ("rockstar", "Rockstar Games"),
    ("sideload", "Sideload"),
];

const PLATFORMS: [(&str, &str); 21] = [
    ("linux", "Linux"),
    ("windows", "Windows"),
    ("macos", "macOS"),
    ("dos", "DOS"),
    ("ps1", "PlayStation"),
    ("ps2", "PlayStation 2"),
    ("ps3", "PlayStation 3"),
    ("psp", "PSP"),
    ("switch", "Nintendo Switch"),
    ("wiiu", "Wii U"),
    ("wii", "Wii"),
    ("gamecube", "GameCube"),
    ("3ds", "Nintendo 3DS"),
    ("nds", "Nintendo DS"),
    ("gba", "Game Boy Advance"),
    ("snes", "SNES"),
    ("nes", "NES"),
    ("n64", "Nintendo 64"),
    ("dreamcast", "Dreamcast"),
    ("xbox", "Xbox"),
    ("xbox360", "Xbox 360"),
];

#[derive(Clone, Debug, Default)]
pub(super) struct Catalog {
    statuses: Choices,
    categories: Choices,
    smart_groups: Choices,
}

impl Catalog {
    /// Reads the app's lists. Blocking: run on a worker thread.
    pub(super) fn load(paths: &DataPaths) -> Self {
        let statuses = heronite_data::status::load_statuses(paths)
            .unwrap_or_else(|_| heronite_data::status::default_statuses())
            .into_iter()
            .map(|s| (s.id, heronite_data::status::status_label(&s.name).to_owned()))
            .collect();
        let categories = Categories::load(paths).names().map(|n| (n.to_owned(), n.to_owned())).collect();
        let smart_groups = SmartGroups::load(paths).groups.into_iter().map(|g| (g.id, g.name)).collect();
        Self { statuses, categories, smart_groups }
    }

    fn fixed(list: &[(&str, &str)]) -> Choices {
        list.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
    }

    /// The choices of `src`; a `setting:<key>` list reads the draft.
    pub(super) fn source(&self, src: &OptionsSource, draft: &BTreeMap<String, Value>) -> Choices {
        match src {
            OptionsSource::Statuses => self.statuses.clone(),
            OptionsSource::Categories => self.categories.clone(),
            OptionsSource::Platforms => Self::fixed(&PLATFORMS),
            OptionsSource::Stores => Self::fixed(&STORES),
            OptionsSource::SmartGroups => self.smart_groups.clone(),
            OptionsSource::Setting(key) => record_choices(draft.get(key)),
        }
    }

    /// The fixed `options` then those of `from`, no id twice.
    pub(super) fn resolve(&self, fixed: &[Choice], from: Option<&OptionsSource>, draft: &BTreeMap<String, Value>) -> Choices {
        let mut out: Choices = fixed.iter().map(|c| (c.value.clone(), c.label.clone().unwrap_or_else(|| c.value.clone()))).collect();
        for (id, label) in from.map(|s| self.source(s, draft)).unwrap_or_default() {
            if !out.iter().any(|(have, _)| *have == id) {
                out.push((id, label));
            }
        }
        out
    }
}

/// The records of a `list` as choices: their `id` (or `name`, or place) and `name`.
fn record_choices(list: Option<&Value>) -> Choices {
    let text = |obj: &serde_json::Map<String, Value>, keys: [&str; 2]| {
        keys.iter().find_map(|k| obj.get(*k).and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
    };
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, item)| {
            let obj = item.as_object()?;
            let id = text(obj, ["id", "name"]).unwrap_or_else(|| (i + 1).to_string());
            let label = text(obj, ["name", "label"]).unwrap_or_else(|| id.clone());
            Some((id, label))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heronite_ext::schema::{Choice, OptionsSource};
    use serde_json::json;

    use super::Catalog;

    #[test]
    fn fixed_choices_come_first_and_ids_are_not_repeated() {
        let catalog = Catalog::default();
        let fixed = [Choice { value: "steam".into(), label: Some("My Steam".into()) }];
        let out = catalog.resolve(&fixed, Some(&OptionsSource::Stores), &BTreeMap::new());
        assert_eq!(out[0], ("steam".to_owned(), "My Steam".to_owned()));
        assert_eq!(out.iter().filter(|(id, _)| id == "steam").count(), 1);
        assert!(out.len() > 5);
    }

    #[test]
    fn a_list_setting_gives_its_records() {
        let draft = BTreeMap::from([("shelves".to_owned(), json!([{ "id": "a", "name": "Alpha" }, { "name": "Beta" }, {}]))]);
        let out = Catalog::default().source(&OptionsSource::Setting("shelves".into()), &draft);
        assert_eq!(out, [("a".to_owned(), "Alpha".to_owned()), ("Beta".to_owned(), "Beta".to_owned()), ("3".to_owned(), "3".to_owned())]);
    }
}
