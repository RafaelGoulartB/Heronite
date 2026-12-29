//! Collection overlay files in `local_library/`.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Extra;
use crate::age_rating::AgeRating;
use crate::num::JsNum;

// local_library/library.json
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMetaFile {
    #[serde(default)]
    pub games: IndexMap<String, LocalGameMeta>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalGameRom {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub path: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalGameMeta {
    pub app_name: String,
    pub runner: String,
    #[serde(default)]
    pub playnite_id: String,
    /// The official Playnite Epic plugin's GameId, which is the Epic AppName.
    /// Distinct from the Playnite database id used by store_game_id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playnite_epic_app_name: Option<String>,
    /// A live import has established the current Epic identity (including
    /// no Epic AppName). Independent of the origin of the launch settings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub playnite_epic_identity_from_live: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    /// 'steam' | 'epic' | 'gog' | 'amazon' | 'xbox' | 'emulator' | 'manual' | 'other'
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub launch_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steam_app_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_game_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_install_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_executable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remapped_executable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launcher_args: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roms: Option<Vec<LocalGameRom>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emulator_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emulator_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emulator_profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_rom_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_state_keys: Option<IndexMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_as: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_status_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playnite_completion_status_id: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

// local_library/sessions.json
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsFile {
    #[serde(default)]
    pub sessions: IndexMap<String, Vec<LocalGameSession>>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalGameSession {
    pub started_at: String,
    pub ended_at: String,
    pub elapsed_seconds: JsNum,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_action_name: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// At most this many sessions are kept per game (Heronite kept 200: a game
/// played every day lost its older months to Statistics and the year in
/// review). About 190 bytes each on disk.
pub const MAX_SESSIONS_PER_GAME: usize = 5000;

// local_library/statuses.json
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusesFile {
    #[serde(default)]
    pub statuses: Vec<CompletionStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_playnite_library_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_playnite_drive_map: Option<Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", from = "RawCompletionStatus")]
pub struct CompletionStatus {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub sort_order: JsNum,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playnite_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playnite_ids: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCompletionStatus {
    id: String,
    name: String,
    slug: String,
    sort_order: JsNum,
    #[serde(default, deserialize_with = "super::lenient::opt_string_strict")]
    color: Option<String>,
    #[serde(default, deserialize_with = "super::lenient::opt_string_strict")]
    colour: Option<String>,
    #[serde(default)]
    playnite_id: Option<String>,
    #[serde(default)]
    playnite_ids: Option<Vec<String>>,
    #[serde(flatten)]
    extra: Extra,
}

impl From<RawCompletionStatus> for CompletionStatus {
    fn from(raw: RawCompletionStatus) -> Self {
        // Prefer a valid `color`, falling back to `colour` so both spellings work without duplicate-field errors.
        let valid = |s: &Option<String>| s.as_deref().and_then(|c| crate::status::normalize_status_color(Some(c)));
        let color = valid(&raw.color).or_else(|| valid(&raw.colour)).or(raw.color).or(raw.colour);
        Self {
            id: raw.id,
            name: raw.name,
            slug: raw.slug,
            sort_order: raw.sort_order,
            color,
            playnite_id: raw.playnite_id,
            playnite_ids: raw.playnite_ids,
            extra: raw.extra,
        }
    }
}

// local_library/metadata.json
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataFile {
    #[serde(default)]
    pub games: IndexMap<String, CollectionGameMetadata>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionGameMetadata {
    pub app_name: String,
    pub runner: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub igdb_id: Option<JsNum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub igdb_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lutris_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steam_app_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Only the user sets it, so fetching metadata never changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(default)]
    pub developers: Vec<String>,
    #[serde(default)]
    pub publishers: Vec<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub themes: Vec<String>,
    #[serde(default)]
    pub game_modes: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub critic_score: Option<JsNum>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub age_ratings: Vec<AgeRating>,
    #[serde(default)]
    pub websites: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hero_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_square_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_wide_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo_url: Option<String>,
    #[serde(default)]
    pub field_sources: IndexMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_error: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

// local_library/art.json
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtFile {
    #[serde(default)]
    pub games: IndexMap<String, CollectionGameArt>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionGameArt {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hero_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_square_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_wide_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo_url: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}
