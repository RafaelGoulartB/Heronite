//! Per-store library reading. Steam has its own existing setting and importer.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use anyhow::Result;

use crate::clients::Client;
use crate::models::{CollectionSettingsFile, LocalMetaFile};
use crate::{json_store, store_folders, xbox, DataPaths};

/// Epic AppName is an opaque, case-sensitive store identifier. This checks
/// its structure only; the caller is responsible for verifying the source.
pub fn usable_epic_app_name(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Epic,
    Gog,
    Amazon,
    Itch,
    Xbox,
    Client(Client),
}

impl Source {
    pub fn id(self) -> &'static str {
        match self {
            Self::Epic => store_folders::EPIC,
            Self::Gog => store_folders::GOG,
            Self::Amazon => store_folders::AMAZON,
            Self::Itch => store_folders::ITCH,
            Self::Xbox => xbox::SOURCE,
            Self::Client(c) => c.id(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Epic => "Epic Games",
            Self::Gog => "GOG",
            Self::Amazon => "Amazon Games",
            Self::Itch => "itch.io",
            Self::Xbox => xbox::NAME,
            Self::Client(c) => c.name(),
        }
    }

    pub fn runner(self) -> &'static str {
        match self {
            Self::Epic => "legendary",
            Self::Gog => "gog",
            Self::Amazon => "nile",
            Self::Itch => "itch",
            Self::Xbox | Self::Client(_) => "sideload",
        }
    }

    /// The account stores keep a catalogue separate from their installation
    /// records. Xbox and the clients share the sideload list with manual games.
    pub fn catalogue(self, paths: &DataPaths) -> Option<(PathBuf, &'static str)> {
        match self {
            Self::Epic => Some((paths.legendary_library(), "library")),
            Self::Gog => Some((paths.gog_library(), "games")),
            Self::Amazon => Some((paths.nile_library(), "library")),
            Self::Itch => Some((paths.itch_library(), "library")),
            Self::Xbox | Self::Client(_) => None,
        }
    }

    /// App names that reading this library brought in. A manually added
    /// executable can have the same store label, but a different launch kind.
    pub fn added(self, paths: &DataPaths) -> Result<HashSet<String>> {
        if let Some((file, key)) = self.catalogue(paths) {
            return Ok(crate::library::store_names(&file, Some(key))?.collect());
        }
        let kind = if self == Self::Xbox { xbox::LAUNCH_KIND } else { crate::clients::LAUNCH_KIND };
        let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
        Ok(metas
            .games
            .into_iter()
            .filter(|(_, m)| m.runner == "sideload" && m.source == self.id() && m.launch_kind == kind)
            .map(|(app, _)| app)
            .collect())
    }

    pub fn enabled(self, paths: &DataPaths) -> bool {
        !disabled(paths).contains(self.id())
    }

    pub fn set_enabled(self, paths: &DataPaths, on: bool) -> Result<()> {
        json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |file| {
            if on {
                file.disabled_store_libraries.remove(self.id());
            } else {
                file.disabled_store_libraries.insert(self.id().to_string());
            }
            Ok(())
        })
    }
}

/// App names still in use by a different runner, including hidden games.
pub fn other_names(paths: &DataPaths, runner: &str) -> Result<HashSet<String>> {
    let mut names: HashSet<_> = crate::library::store_names(&paths.zoom_library(), Some("games"))?.collect();
    if runner != "sideload" {
        names.extend(crate::library::store_names(&paths.sideload_library(), None)?);
    }
    for source in [Source::Epic, Source::Gog, Source::Amazon, Source::Itch] {
        if source.runner() != runner {
            names.extend(source.added(paths)?);
        }
    }
    Ok(names)
}

/// Unknown ids survive a save, including when a newer version added a store.
pub fn disabled(paths: &DataPaths) -> BTreeSet<String> {
    json_store::read::<CollectionSettingsFile>(&paths.collection_settings()).unwrap_or_default().disabled_store_libraries
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reading_defaults_on_and_changes_one_source_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert!(disabled(&paths).is_empty());
        json_store::write(
            &paths.collection_settings(),
            &json!({
                "readSteamLibrary": false, "disabledStoreLibraries": ["future"], "other": 42
            }),
        )
        .unwrap();
        let sources =
            [Source::Epic, Source::Gog, Source::Amazon, Source::Itch, Source::Xbox].into_iter().chain(Client::ALL.map(Source::Client));
        for source in sources.clone() {
            assert!(source.enabled(&paths));
            source.set_enabled(&paths, false).unwrap();
            assert!(!source.enabled(&paths));
        }
        for source in sources {
            assert!(!source.enabled(&paths));
            source.set_enabled(&paths, true).unwrap();
            assert!(source.enabled(&paths));
        }
        let file = json_store::read_value(&paths.collection_settings()).unwrap();
        assert_eq!(file["readSteamLibrary"], false);
        assert_eq!(file["disabledStoreLibraries"], json!(["future"]));
        assert_eq!(file["other"], 42);
    }
}
