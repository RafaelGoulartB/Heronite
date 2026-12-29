//! Data layer: the files of the data folder (`~/.local/share/heronite`).

// `Appearance` saves its settings with one long `json!`.
#![recursion_limit = "256"]

pub mod ffmpeg;
pub mod json_store;
pub mod models;
pub mod num;
pub mod paths;
pub mod proc;
pub mod temps;
pub mod text;

pub mod added;
pub mod age_rating;
pub mod anticheat;
pub mod appearance;
pub mod art;
pub mod audio_prefs;
pub mod carry_over;
pub mod categories;
pub mod clients;
pub mod collection;
pub mod config_games;
pub mod console_art;
pub mod console_theme;
pub mod copies;
pub mod cover_family;
pub mod custom_fields;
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
pub mod hooks;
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
pub mod prefix_programs;
pub mod protondb;
pub mod quick_launch_prefs;
pub mod ratings;
pub mod removed_games;
pub mod replay_prefs;
pub mod rich_text;
pub mod scan_folder;
pub mod scan_hidden;
pub mod screenshot_prefs;
pub mod sessions;
pub mod settings;
pub mod sideload;
pub mod sideload_uninstall;
pub mod smart_groups;
pub mod software;
pub mod source_prefs;
pub mod stats;
pub mod status;
pub mod status_history;
pub mod steam_dlc;
pub mod steam_owned;
pub mod steam_roots;
pub mod steam_tags;
pub mod store_folders;
pub mod store_libraries;
pub mod table;
pub mod time_format;
pub mod timeline;
pub mod ui_state;
pub mod xbox;

pub use art::{ArtContext, ImageRef};
pub use collection::{FacetFilters, FacetKind, InstallFilter, SortMode, StatusGroup, ViewQuery};
pub use library::{CollectionGame, Library, LibraryStamp};
pub use num::JsNum;
pub use organize::GroupBy;
pub use paths::{AppPaths, DataPaths};

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_data;
#[cfg(test)]
#[path = "../tests/status_labels.rs"]
mod status_labels;
