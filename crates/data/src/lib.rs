//! Data layer: the files of the data folder (`~/.local/share/heronite`).

pub mod ffmpeg;
pub mod json_store;
pub mod models;
pub mod num;
pub mod paths;
pub mod proc;
pub mod temps;
/// Helpers for other crates' tests (fake command-line tools).
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;

pub mod added;
pub mod age_rating;
pub mod anticheat;
pub mod appearance;
pub mod art;
pub mod carry_over;
pub mod categories;
pub mod clients;
pub mod collection;
pub mod config_games;
pub mod console_art;
pub mod console_theme;
pub mod copies;
pub mod cover_family;
pub mod details_url;
pub mod field_names;
pub mod focus;
pub mod fuzzy;
pub mod game_actions;
pub mod game_config;
pub mod game_links;
pub mod heronite_ui_import;
pub mod hidden_lock;
pub mod hltb;
pub mod install_health;
pub mod install_origins;
pub mod install_size;
pub mod interface_gpu;
pub mod journal;
pub mod language;
pub mod launch_presets;
pub mod launchers;
pub mod library;
pub mod maintenance;
pub mod migrate;
pub mod onboarding;
pub mod organize;
pub mod overlay_prefs;
pub mod playtime;
pub mod quick_launch_prefs;
pub mod ratings;
pub mod reviews;
pub mod removed_games;
pub mod replay_prefs;
pub mod screenshot_prefs;
pub mod sessions;
pub mod settings;
pub mod sideload;
pub mod sideload_uninstall;
pub mod smart_groups;
pub mod source_prefs;
pub mod stats;
pub mod status;
pub mod status_history;
pub mod steam_owned;
pub mod steam_roots;
pub mod steam_tags;
pub mod store_folders;
pub mod timeline;
pub mod ui_state;
pub mod xbox;

pub use art::{ArtContext, ImageRef};
pub use collection::{FacetFilters, FacetKind, InstallFilter, SortMode, StatusGroup, ViewQuery};
pub use library::{CollectionGame, Library, LibraryStamp};
pub use num::JsNum;
pub use organize::GroupBy;
pub use paths::{AppPaths, DataPaths};

#[cfg(test)]
mod roundtrip_tests {
    //! Run with `HERONITE_FIXTURE=/tmp/heronite-fixture cargo test -p heronite-data`
    //! against a copy of a real data folder.
    use crate::json_store;
    use crate::models::*;
    use serde::{de::DeserializeOwned, Serialize};
    use std::path::PathBuf;

    fn check<T: DeserializeOwned + Serialize + Default>(root: &std::path::Path, rel: &str) {
        let p = root.join(rel);
        if !p.exists() {
            eprintln!("skip {rel}");
            return;
        }
        let original = json_store::read_value(&p).unwrap();
        let typed: T = json_store::read(&p).unwrap_or_else(|e| panic!("{rel}: {e:#}"));
        let back = serde_json::to_value(&typed).unwrap();
        assert!(original == back, "{rel} did not round-trip");
    }

    #[test]
    fn real_files_round_trip() {
        let Some(root) = std::env::var_os("HERONITE_FIXTURE").map(PathBuf::from) else {
            eprintln!("HERONITE_FIXTURE not set; skipping");
            return;
        };
        check::<LocalMetaFile>(&root, "local_library/library.json");
        check::<SessionsFile>(&root, "local_library/sessions.json");
        check::<StatusesFile>(&root, "local_library/statuses.json");
        check::<CollectionSettingsFile>(&root, "local_library/settings.json");
        check::<MetadataFile>(&root, "local_library/metadata.json");
        check::<ArtFile>(&root, "local_library/art.json");
        check::<TimestampFile>(&root, "store/timestamp.json");
        check::<StoreConfigFile>(&root, "store/config.json");
        check::<SideloadLibraryFile>(&root, "sideload_apps/library.json");
    }
}
