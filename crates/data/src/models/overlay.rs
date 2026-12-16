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
    /// 'sideload' | 'legendary' | 'gog' | 'nile'
    pub runner: String,
    #[serde(default)]
    pub playnite_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    /// 'steam' | 'epic' | 'gog' | 'amazon' | 'xbox' | 'emulator' | 'manual' | 'other'
    #[serde(default)]
    pub source: String,
    /// 'steam-uri' | 'executable' | 'emulator' | 'unavailable'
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
    /// 'auto' | 'linux' | 'windows'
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
    /// 'playnite' | 'heroic'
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
#[serde(rename_all = "camelCase")]
pub struct CompletionStatus {
    pub id: String,
    pub name: String,
    /// 'playing' | 'plan-to-play' | 'on-hold' | 'played' | 'endless' | 'beaten'
    /// | 'completed' | 'abandoned' | 'not-played' | 'custom'
    pub slug: String,
    pub sort_order: JsNum,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playnite_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playnite_ids: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

// local_library/metadata.json
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataFile {
    /// Keyed by `"runner:appName"`.
    #[serde(default)]
    pub games: IndexMap<String, CollectionGameMetadata>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataFileWire {
    #[serde(default)]
    games: IndexMap<String, CollectionGameMetadata>,
    #[serde(flatten)]
    extra: Extra,
}

impl<'de> Deserialize<'de> for MetadataFile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let mut wire = MetadataFileWire::deserialize(deserializer)?;
        for metadata in wire.games.values_mut() {
            metadata.migrate_legacy_critic_score();
        }
        Ok(Self { games: wire.games, extra: wire.extra })
    }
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
    /// What the A-Z sorts read instead of the title (never shown); only the
    /// user sets it, so fetching metadata never changes it.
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
    /// Scores and review summaries that belong to specific integrations,
    /// keyed by stable provider metric ids from integrations.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub community_ratings: IndexMap<String, crate::reviews::IntegrationRating>,
    /// One per board ([`crate::age_rating::merge`]).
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
    /// The square cover (`crate::cover_family::CoverFamily::Square`); its
    /// source is `fieldSources.coverSquare`. `coverUrl` stays the tall cover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_square_url: Option<String>,
    /// The wide cover (16:9, Steam's header); its source is
    /// `fieldSources.coverWide`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_wide_url: Option<String>,
    /// The game's logo, transparent around its title (console mode shows it
    /// instead of the title); its source is `fieldSources.logo`.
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

impl CollectionGameMetadata {
    /// Moves a pre-provider `criticScore` from `extra` into its provider-keyed
    /// `communityRatings` entry before this record is used or written.
    pub fn migrate_legacy_critic_score(&mut self) {
        use crate::reviews::{
            COMMUNITY_RATINGS, GAMEDB_CRITIC_SCORE, IGDB_CRITIC_SCORE, LAUNCHBOX_COMMUNITY_RATING, LEGACY_CRITIC_SCORE_ID,
            MANUAL_CRITIC_SCORE, METACRITIC_SCORE, PLAYNITE_CRITIC_SCORE,
        };
        use serde_json::Value;

        // Earlier versions stored extension scores under the same suffix as
        // built-in critic scores. Extensions now publish their `.score` field.
        let old_ids: Vec<_> = self
            .community_ratings
            .keys()
            .filter_map(|id| {
                let provider = id.strip_suffix(".criticScore")?;
                (!matches!(provider, "igdb" | "gamedb" | "playnite" | "manual")).then(|| (id.clone(), format!("{provider}.score")))
            })
            .collect();
        for (old, new) in old_ids {
            if let Some(mut rating) = self.community_ratings.shift_remove(&old) {
                // Older standalone integrations have no built-in source match.
                // Keep their saved result visible after changing its metric id.
                if matches!(old.split('.').next(), Some("metacritic" | "opencritic")) {
                    rating.explicitly_selected = true;
                }
                self.community_ratings.entry(new.clone()).or_insert(rating);
            }
            if self.extra.get(LEGACY_CRITIC_SCORE_ID).and_then(Value::as_str) == Some(old.as_str()) {
                self.extra.insert(LEGACY_CRITIC_SCORE_ID.into(), Value::String(new));
            }
        }

        // Locks were stored separately from field values. Preserve them even
        // when the old score was empty or has already been migrated.
        if let Some(locks) = self.extra.get_mut("lockedFields").and_then(Value::as_array_mut) {
            if locks.iter().any(|field| field.as_str() == Some("criticScore")) {
                locks.retain(|field| field.as_str() != Some("criticScore"));
                if !locks.iter().any(|field| field.as_str() == Some(COMMUNITY_RATINGS)) {
                    locks.push(Value::String(COMMUNITY_RATINGS.into()));
                }
            }
        }
        let source = self.field_sources.shift_remove("criticScore");
        let legacy = self.extra.remove("criticScore").and_then(|value| value.as_f64()).filter(|n| n.is_finite());
        let Some(legacy) = legacy else {
            // The old editor marked a cleared score as manual and omitted
            // the numeric field entirely. Keep that clear through Fill.
            if source.as_deref() == Some("manual") && self.community_ratings.is_empty() {
                let clears = self.extra.entry("manualClears").or_insert_with(|| Value::Array(Vec::new()));
                if let Some(clears) = clears.as_array_mut() {
                    if !clears.iter().any(|v| v.as_str() == Some(COMMUNITY_RATINGS)) {
                        clears.push(Value::String(COMMUNITY_RATINGS.into()));
                    }
                    self.field_sources.insert(COMMUNITY_RATINGS.into(), "manual".into());
                }
            }
            return;
        };
        let source = source.as_deref().unwrap_or("manual");
        let id = match source {
            "steam" => METACRITIC_SCORE.to_owned(),
            "igdb" => IGDB_CRITIC_SCORE.to_owned(),
            "gamedb" => GAMEDB_CRITIC_SCORE.to_owned(),
            "playnite" => PLAYNITE_CRITIC_SCORE.to_owned(),
            "launchbox" => LAUNCHBOX_COMMUNITY_RATING.to_owned(),
            "manual" => MANUAL_CRITIC_SCORE.to_owned(),
            _ => format!("{source}.score"),
        };
        self.extra.entry(LEGACY_CRITIC_SCORE_ID).or_insert_with(|| Value::String(id.clone()));
        self.community_ratings.entry(id).or_insert_with(|| {
            let mut rating = crate::reviews::IntegrationRating::score(legacy);
            if matches!(source, "metacritic" | "opencritic") {
                rating.explicitly_selected = true;
            }
            if source == "launchbox" {
                rating.score_label = Some("Community rating".into());
                rating.score_scale = Some(5.0);
            }
            rating
        });
    }
}

// local_library/art.json
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtFile {
    /// Keyed by `"runner:appName"`.
    #[serde(default)]
    pub games: IndexMap<String, CollectionGameArt>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A game's pictures set by hand. JSON (every key optional): `coverUrl`
/// (the tall cover), `heroUrl`, the other cover families beside them,
/// `coverSquareUrl` and `coverWideUrl` (`crate::cover_family`), and
/// `logoUrl`, each a `localart://art/...` URL. A `logoUrl` written by hand
/// may also be a web address or a path ([`crate::console_art`]).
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

#[cfg(test)]
mod review_migration_tests {
    use super::*;
    use crate::reviews::{COMMUNITY_RATINGS, IGDB_CRITIC_SCORE, LEGACY_CRITIC_SCORE_ID};

    #[test]
    fn migrates_manual_clear_without_losing_other_clears() {
        let mut md = CollectionGameMetadata::default();
        md.field_sources.insert("criticScore".into(), "manual".into());
        md.extra.insert("manualClears".into(), serde_json::json!(["description"]));
        md.migrate_legacy_critic_score();
        md.migrate_legacy_critic_score();
        assert_eq!(md.extra["manualClears"], serde_json::json!(["description", COMMUNITY_RATINGS]));
        assert_eq!(md.field_sources[COMMUNITY_RATINGS], "manual");
    }

    #[test]
    fn migrates_legacy_locks_even_without_a_score() {
        let mut md = CollectionGameMetadata::default();
        md.extra.insert("lockedFields".into(), serde_json::json!(["criticScore", "description", COMMUNITY_RATINGS]));
        md.migrate_legacy_critic_score();
        md.migrate_legacy_critic_score();
        assert_eq!(md.extra["lockedFields"], serde_json::json!(["description", COMMUNITY_RATINGS]));
    }

    #[test]
    fn preserves_standalone_provider_scores_without_a_source_match() {
        for provider in ["metacritic", "opencritic"] {
            let mut md = CollectionGameMetadata::default();
            md.field_sources.insert("criticScore".into(), provider.into());
            md.extra.insert("criticScore".into(), serde_json::json!(84));
            let old = format!("{provider}.criticScore");
            md.community_ratings.insert(old.clone(), crate::reviews::IntegrationRating::score(81.0));
            md.extra.insert(LEGACY_CRITIC_SCORE_ID.into(), serde_json::json!(old));
            md.migrate_legacy_critic_score();
            let id = format!("{provider}.score");
            assert!(md.community_ratings[&id].explicitly_selected);
            assert_eq!(md.extra[LEGACY_CRITIC_SCORE_ID], serde_json::json!(id));

            let mut older = CollectionGameMetadata::default();
            older.field_sources.insert("criticScore".into(), provider.into());
            older.extra.insert("criticScore".into(), serde_json::json!(84));
            older.migrate_legacy_critic_score();
            assert!(older.community_ratings[&id].explicitly_selected);
        }
    }

    #[test]
    fn migrates_builtin_and_extension_score_ids() {
        let mut md = CollectionGameMetadata::default();
        md.field_sources.insert("criticScore".into(), "igdb".into());
        md.extra.insert("criticScore".into(), serde_json::json!(82));
        md.community_ratings.insert("myExtension.criticScore".into(), crate::reviews::IntegrationRating::score(74.0));
        md.extra.insert(LEGACY_CRITIC_SCORE_ID.into(), serde_json::json!("myExtension.criticScore"));
        md.migrate_legacy_critic_score();
        assert!(md.community_ratings.contains_key(IGDB_CRITIC_SCORE));
        assert!(md.community_ratings.contains_key("myExtension.score"));
        assert!(!md.community_ratings.contains_key("myExtension.criticScore"));
        assert_eq!(md.extra[LEGACY_CRITIC_SCORE_ID], serde_json::json!("myExtension.score"));
    }
}
