//! Turns manifest YAML into [`Manifest`].

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer};

use crate::model::manifest::{FileConstraint, FileEntry, GameEntry, Manifest, ManifestError, RegistryConstraint, RegistryEntry};

/// Parses a Ludusavi manifest. Duplicate keys keep the last value.
pub fn parse_manifest(text: &str) -> Result<Manifest, ManifestError> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Err(ManifestError::new("manifest is empty"));
    }
    let options = serde_saphyr::options! { duplicate_keys: serde_saphyr::DuplicateKeyPolicy::LastWins };
    let raw = serde_saphyr::from_str_with_options::<BTreeMap<String, Option<RawGameEntry>>>(text, options)
        .map_err(|e| ManifestError::new(format!("invalid manifest YAML: {e}")))?;

    let mut entries = BTreeMap::new();
    for (title, raw_entry) in raw {
        let title = title.trim().to_string();
        if title.is_empty() {
            continue;
        }
        let Some(raw_entry) = raw_entry else { continue };
        entries.insert(title, raw_entry.into_entry());
    }
    if entries.is_empty() {
        return Err(ManifestError::new("manifest has no games"));
    }
    Ok(Manifest::new(entries))
}

#[derive(Debug, Deserialize)]
struct RawGameEntry {
    #[serde(default)]
    files: Option<BTreeMap<String, Option<RawFileEntry>>>,
    #[serde(default)]
    registry: Option<BTreeMap<String, Option<RawRegistryEntry>>>,
    #[serde(default)]
    steam: Option<RawStoreId>,
    #[serde(default)]
    gog: Option<RawStoreId>,
    #[serde(default)]
    id: Option<RawExtraIds>,
    #[serde(default)]
    alias: Option<String>,
}

impl RawGameEntry {
    fn into_entry(self) -> GameEntry {
        let mut steam_ids = Vec::new();
        let mut gog_ids = Vec::new();
        if let Some(id) = self.steam.and_then(|steam| steam.id).and_then(RawId::into_non_empty) {
            push_unique(&mut steam_ids, id);
        }
        if let Some(id) = self.gog.and_then(|gog| gog.id).and_then(RawId::into_non_empty) {
            push_unique(&mut gog_ids, id);
        }
        if let Some(extra) = self.id {
            for id in extra.steam_extra {
                if let Some(id) = id.into_non_empty() {
                    push_unique(&mut steam_ids, id);
                }
            }
            for id in extra.gog_extra {
                if let Some(id) = id.into_non_empty() {
                    push_unique(&mut gog_ids, id);
                }
            }
        }
        let files =
            self.files.unwrap_or_default().into_iter().map(|(path, entry)| (path, entry.unwrap_or_default().into_file_entry())).collect();
        let registry = self
            .registry
            .unwrap_or_default()
            .into_iter()
            .map(|(path, entry)| (path, entry.unwrap_or_default().into_registry_entry()))
            .collect();
        GameEntry { files, registry, steam_ids, gog_ids, alias: self.alias.and_then(|alias| non_empty(alias.trim())) }
    }
}

fn push_unique(items: &mut Vec<String>, value: String) {
    if !items.contains(&value) {
        items.push(value);
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then_some(value.to_string())
}

#[derive(Debug, Deserialize, Default)]
struct RawStoreId {
    #[serde(default)]
    id: Option<RawId>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawExtraIds {
    #[serde(default)]
    steam_extra: Vec<RawId>,
    #[serde(default)]
    gog_extra: Vec<RawId>,
}

#[derive(Debug, Deserialize, Default)]
struct RawFileEntry {
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    when: Vec<RawFileConstraint>,
}

impl RawFileEntry {
    fn into_file_entry(self) -> FileEntry {
        FileEntry { tags: self.tags, when: self.when.into_iter().map(RawFileConstraint::into_constraint).collect() }
    }
}

#[derive(Debug, Deserialize, Default)]
struct RawFileConstraint {
    #[serde(default)]
    os: Option<String>,
    #[serde(default)]
    store: Option<String>,
}

impl RawFileConstraint {
    fn into_constraint(self) -> FileConstraint {
        FileConstraint { os: self.os, store: self.store }
    }
}

#[derive(Debug, Deserialize, Default)]
struct RawRegistryEntry {
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    when: Vec<RawRegistryConstraint>,
}

impl RawRegistryEntry {
    fn into_registry_entry(self) -> RegistryEntry {
        RegistryEntry { tags: self.tags, when: self.when.into_iter().map(RawRegistryConstraint::into_constraint).collect() }
    }
}

#[derive(Debug, Deserialize, Default)]
struct RawRegistryConstraint {
    #[serde(default)]
    store: Option<String>,
}

impl RawRegistryConstraint {
    fn into_constraint(self) -> RegistryConstraint {
        RegistryConstraint { store: self.store }
    }
}

/// A store id accepted as either an integer or text.
#[derive(Debug, Clone)]
struct RawId(String);

impl RawId {
    fn into_non_empty(self) -> Option<String> {
        non_empty(self.0.trim())
    }
}

impl<'de> Deserialize<'de> for RawId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct IdVisitor;

        impl Visitor<'_> for IdVisitor {
            type Value = RawId;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a game id as an integer or a string")
            }

            fn visit_str<E>(self, value: &str) -> Result<RawId, E>
            where
                E: de::Error,
            {
                Ok(RawId(value.to_string()))
            }

            fn visit_string<E>(self, value: String) -> Result<RawId, E>
            where
                E: de::Error,
            {
                Ok(RawId(value))
            }

            fn visit_u64<E>(self, value: u64) -> Result<RawId, E>
            where
                E: de::Error,
            {
                Ok(RawId(value.to_string()))
            }

            fn visit_i64<E>(self, value: i64) -> Result<RawId, E>
            where
                E: de::Error,
            {
                Ok(RawId(value.to_string()))
            }
        }

        deserializer.deserialize_any(IdVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::GameRef;

    const SAMPLE: &str = r#"---
"Other Game":
  steam:
    id: 1
  files:
    "<home>/other":
      tags:
        - save
"Alias Game":
  alias: Test Game
"Test Game":
  steam:
    id: 449940
  id:
    steamExtra:
      - 449941
      - "449942"
  files:
    "<winLocalAppData>/test/saves":
      tags:
        - save
      when:
        - os: windows
          store: steam
    "<home>/test/default":
    "<home>/test/config":
      tags:
        - config
      when:
        - os: linux
    "<home>/test/config-and-save":
      tags:
        - config
        - save
  registry:
    HKEY_CURRENT_USER/Software/Test:
      tags:
        - save
      when:
        - store: steam
"Gog Game":
  gog:
    id: 1234567890
  id:
    gogExtra:
      - 987654321
  files:
    "<home>/gog":
      tags:
        - save
"#;

    fn game(title: &str) -> GameRef {
        GameRef { app_name: title.to_lowercase().replace(' ', "-"), title: title.to_string(), ..Default::default() }
    }

    #[test]
    fn parses_files_registry_and_ids() {
        let manifest = parse_manifest(SAMPLE).unwrap();
        assert_eq!(manifest.len(), 4);
        let entry = manifest.get("Test Game").unwrap();
        assert_eq!(entry.steam_ids, vec!["449940".to_string(), "449941".to_string(), "449942".to_string()]);
        assert_eq!(entry.files.len(), 4);
        assert_eq!(entry.registry.len(), 1);

        let file = entry.files.get("<winLocalAppData>/test/saves").unwrap();
        assert_eq!(file.tags, vec!["save".to_string()]);
        assert_eq!(file.when, vec![FileConstraint { os: Some("windows".into()), store: Some("steam".into()) }]);
        assert!(file.is_save());

        let default_entry = entry.files.get("<home>/test/default").unwrap();
        assert!(default_entry.tags.is_empty());
        assert!(default_entry.is_save());

        let config = entry.files.get("<home>/test/config").unwrap();
        assert!(!config.is_save());
        assert_eq!(config.when, vec![FileConstraint { os: Some("linux".into()), store: None }]);

        let registry = entry.registry.get("HKEY_CURRENT_USER/Software/Test").unwrap();
        assert!(registry.is_save());
        assert_eq!(registry.when, vec![RegistryConstraint { store: Some("steam".into()) }]);
    }

    #[test]
    fn finds_by_steam_id_extra_id_title_and_app_name() {
        let manifest = parse_manifest(SAMPLE).unwrap();

        let by_id = GameRef { steam_app_id: Some("449940".into()), ..Default::default() };
        assert_eq!(manifest.find(&by_id).unwrap().0, "Test Game");

        let by_extra = GameRef { steam_app_id: Some("449942".into()), title: "Wrong".into(), ..Default::default() };
        assert_eq!(manifest.find(&by_extra).unwrap().0, "Test Game");

        let by_title = game("  test-game! ");
        assert_eq!(manifest.find(&by_title).unwrap().0, "Test Game");

        let by_app_name = GameRef { app_name: "test gameplay".into(), title: "".into(), ..Default::default() };
        assert!(manifest.find(&by_app_name).is_none());
        let by_app_name = GameRef { app_name: "test game".into(), title: "".into(), ..Default::default() };
        assert_eq!(manifest.find(&by_app_name).unwrap().0, "Test Game");

        let by_gog = GameRef { gog_id: Some("987654321".into()), ..Default::default() };
        assert_eq!(manifest.find(&by_gog).unwrap().0, "Gog Game");
    }

    #[test]
    fn alias_resolves_to_the_target_entry() {
        let manifest = parse_manifest(SAMPLE).unwrap();
        let (title, entry) = manifest.find(&game("Alias Game")).unwrap();
        assert_eq!(title, "Test Game");
        assert!(entry.files.contains_key("<winLocalAppData>/test/saves"));
    }

    #[test]
    fn missing_titles_and_short_titles_do_not_match() {
        let manifest = parse_manifest(SAMPLE).unwrap();
        assert!(manifest.find(&game("Unknown Game")).is_none());

        let short = parse_manifest("\"Ab\":\n  steam:\n    id: 5\n").unwrap();
        assert!(short.find(&game("Ab")).is_none());
    }

    #[test]
    fn save_iterators_skip_config_only_entries() {
        let manifest = parse_manifest(SAMPLE).unwrap();
        let entry = manifest.get("Test Game").unwrap();
        let saves: Vec<&str> = entry.save_files().map(|(path, _)| path).collect();
        assert_eq!(saves, vec!["<home>/test/config-and-save", "<home>/test/default", "<winLocalAppData>/test/saves",]);
        let registry: Vec<&str> = entry.save_registry().map(|(path, _)| path).collect();
        assert_eq!(registry, vec!["HKEY_CURRENT_USER/Software/Test"]);
    }

    #[test]
    fn rejects_empty_or_invalid_manifest() {
        assert!(parse_manifest("").is_err());
        assert!(parse_manifest("   \n# comment\n").is_err());
        assert!(parse_manifest("\"Game\": [unclosed").is_err());
        assert!(parse_manifest("{}\n").is_err());
    }

    const REAL_SAMPLE: &str = include_str!("../../../tests/fixtures/ludusavi_manifest_sample.yaml");

    #[test]
    fn parses_real_manifest_entries() {
        let manifest = parse_manifest(REAL_SAMPLE).unwrap();
        assert_eq!(manifest.len(), 6);

        let celeste = manifest.get("Celeste").unwrap();
        assert_eq!(celeste.steam_ids, vec!["504230".to_string()]);
        assert_eq!(celeste.files.len(), 9);
        let config = celeste.files.get("<base>/Saves/settings.celeste").unwrap();
        assert!(!config.is_save());
        assert_eq!(config.when, vec![FileConstraint { os: Some("windows".into()), store: None }]);
        let microsoft = celeste.files.get("<winLocalAppData>/Packages/MattMakesGamesInc.Celeste_79daxvg0dq3v6/SystemAppData/wgs").unwrap();
        assert!(microsoft.is_save());
        assert_eq!(microsoft.when, vec![FileConstraint { os: Some("windows".into()), store: Some("microsoft".into()) }]);

        let hollow = manifest.get("Hollow Knight").unwrap();
        assert_eq!(hollow.steam_ids, vec!["367520".to_string(), "598190".to_string(), "916000".to_string()]);
        assert_eq!(hollow.gog_ids, vec!["1308320804".to_string(), "1984697392".to_string(), "2031197911".to_string()]);
        assert!(hollow.registry.contains_key("HKEY_CURRENT_USER/Software/Team Cherry/Hollow Knight"));
        assert!(hollow.save_registry().next().is_none(), "Hollow Knight's registry key is config only");

        let orbits = manifest.get("12 Orbits").unwrap();
        let registry = orbits.registry.get("HKEY_CURRENT_USER/Software/Roman Uhlig/12 orbits").unwrap();
        assert!(registry.is_save());
        assert_eq!(orbits.steam_ids, vec!["529950".to_string()]);

        let by_steam = GameRef { steam_app_id: Some("504230".into()), ..Default::default() };
        assert_eq!(manifest.find(&by_steam).unwrap().0, "Celeste");
        let by_gog = GameRef { gog_id: Some("1308320804".into()), ..Default::default() };
        assert_eq!(manifest.find(&by_gog).unwrap().0, "Hollow Knight");
        assert_eq!(manifest.find(&game("-KLAUS-")).unwrap().0, "Klaus");
        assert_eq!(manifest.get("Klaus").unwrap().steam_ids, vec!["729370".to_string()]);
    }
}
