//! Cached ProtonDB compatibility ratings for the library.

use std::collections::HashMap;

use heronite_i18n::tr;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::library::CollectionGame;
use crate::models::Extra;
use crate::paths::DataPaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum ProtonDbTier {
    Borked = 0,
    Pending = 1,
    Bronze = 2,
    Silver = 3,
    Gold = 4,
    Platinum = 5,
    Native = 6,
}

impl ProtonDbTier {
    pub const ALL: [ProtonDbTier; 7] = [Self::Native, Self::Platinum, Self::Gold, Self::Silver, Self::Bronze, Self::Pending, Self::Borked];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Platinum => "platinum",
            Self::Gold => "gold",
            Self::Silver => "silver",
            Self::Bronze => "bronze",
            Self::Pending => "pending",
            Self::Borked => "borked",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        Self::ALL.into_iter().find(|t| t.as_str().eq_ignore_ascii_case(value))
    }

    pub fn sort_rank(self) -> i64 {
        self as u8 as i64
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Native => tr!("Native"),
            Self::Platinum => "Platinum",
            Self::Gold => "Gold",
            Self::Silver => "Silver",
            Self::Bronze => "Bronze",
            Self::Pending => tr!("Pending"),
            Self::Borked => "Borked",
        }
    }

    pub fn color_hex(self) -> &'static str {
        match self {
            Self::Native => "#3ecf8e",
            Self::Platinum => "#b4c7dc",
            Self::Gold => "#cfb53b",
            Self::Silver => "#a6a6a6",
            Self::Bronze => "#cd7f32",
            Self::Pending => "#9aa0a6",
            Self::Borked => "#e5534b",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProtonDbApp {
    /// A missing tier caches a 404 or an app with no reports until the next refresh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<ProtonDbTier>,
    /// Unix timestamp in seconds.
    pub fetched_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProtonDbFile {
    pub apps: IndexMap<String, ProtonDbApp>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl ProtonDbFile {
    pub fn load(paths: &DataPaths) -> Self {
        json_store::read(&paths.protondb()).unwrap_or_else(|err| {
            log::warn!("ProtonDB ratings unreadable, ignored: {err:#}");
            Self::default()
        })
    }
}

/// Only rated Steam apps are needed while browsing the library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProtonDbRatings {
    enabled: bool,
    by_app: HashMap<u32, ProtonDbTier>,
}

impl ProtonDbRatings {
    pub fn load(paths: &DataPaths, enabled: bool) -> Self {
        if !enabled {
            return Self::default();
        }
        Self::from_file(&ProtonDbFile::load(paths))
    }

    pub fn from_file(file: &ProtonDbFile) -> Self {
        Self::from_map(file.apps.iter().filter_map(|(id, app)| Some((id.parse().ok()?, app.tier?))).collect())
    }

    pub fn from_map(by_app: HashMap<u32, ProtonDbTier>) -> Self {
        Self { enabled: true, by_app }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn len(&self) -> usize {
        self.by_app.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_app.is_empty()
    }

    pub fn tier_for_app(&self, steam_app_id: &str) -> Option<ProtonDbTier> {
        if !self.enabled {
            return None;
        }
        self.by_app.get(&steam_app_id.trim().parse::<u32>().ok()?).copied()
    }

    pub fn for_game(&self, g: &CollectionGame, emulated: bool) -> Option<ProtonDbTier> {
        if !self.enabled || emulated || g.launch_kind.as_deref() == Some("emulator") {
            return None;
        }
        if let Some(tier) = g.tag_steam_id().and_then(|id| self.tier_for_app(id)) {
            return Some(tier);
        }
        let native =
            g.game.is_linux_native == Some(true) || g.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("linux"));
        native.then_some(ProtonDbTier::Native)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests_support::game_with;
    use serde_json::json;

    #[test]
    fn tiers_have_stable_keys_ranks_and_display_values() {
        let tiers = ProtonDbTier::ALL;
        assert_eq!(tiers.map(ProtonDbTier::sort_rank), [6, 5, 4, 3, 2, 1, 0]);
        assert!(tiers.windows(2).all(|pair| pair[0] > pair[1]));
        assert_eq!(tiers.map(ProtonDbTier::label), ["Native", "Platinum", "Gold", "Silver", "Bronze", "Pending", "Borked"]);
        assert_eq!(tiers.map(ProtonDbTier::color_hex), ["#3ecf8e", "#b4c7dc", "#cfb53b", "#a6a6a6", "#cd7f32", "#9aa0a6", "#e5534b"]);
        for tier in tiers {
            assert_eq!(ProtonDbTier::parse(&format!(" {} ", tier.label())), Some(tier));
            assert_eq!(serde_json::to_value(tier).unwrap(), tier.as_str());
            assert_eq!(serde_json::from_value::<ProtonDbTier>(json!(tier.as_str())).unwrap(), tier);
        }
        assert_eq!(ProtonDbTier::parse("unrated"), None);
        assert_eq!(ProtonDbTier::parse(""), None);
    }

    #[test]
    fn cache_retains_misses_and_extra_keys_but_only_indexes_numeric_ratings_when_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert_eq!(paths.protondb(), dir.path().join("store_cache/protondb.json"));
        let doc = json!({
            "apps": {
                "42": {"tier": "silver", "fetchedAt": 100},
                "43": {"fetchedAt": 101},
                "bad": {"tier": "gold", "fetchedAt": 102}
            },
            "future": {"value": 1}
        });
        json_store::write(&paths.protondb(), &doc).unwrap();
        let file = ProtonDbFile::load(&paths);
        assert_eq!(file.apps["43"], ProtonDbApp { tier: None, fetched_at: 101 });
        assert_eq!(serde_json::to_value(&file).unwrap(), doc);

        let disabled = ProtonDbRatings::load(&paths, false);
        assert!(!disabled.is_enabled() && disabled.is_empty());
        assert_eq!(disabled.tier_for_app("42"), None);
        let ratings = ProtonDbRatings::load(&paths, true);
        assert!(ratings.is_enabled());
        assert_eq!(ratings.len(), 1);
        assert_eq!(ratings.tier_for_app(" 42 "), Some(ProtonDbTier::Silver));
        assert_eq!(ratings.tier_for_app("43"), None);
        assert_eq!(ratings.tier_for_app("bad"), None);

        std::fs::write(paths.protondb(), "{").unwrap();
        assert_eq!(ProtonDbRatings::load(&paths, true), ProtonDbRatings::from_map(HashMap::new()));
    }

    #[test]
    fn cached_tier_precedes_native_fallback_and_emulated_games_are_excluded() {
        let ratings = ProtonDbRatings::from_map([(42, ProtonDbTier::Gold)].into());
        let matched = game_with("matched", "gog", |info, _, metadata, _, _| {
            metadata.steam_app_id = Some("42".into());
            info.is_linux_native = Some(true);
        });
        let flagged = game_with("native", "gog", |info, _, _, _, _| info.is_linux_native = Some(true));
        let linux = game_with("linux", "gog", |info, _, _, _, _| info.install.platform = Some("LiNuX".into()));
        let rom = game_with("rom", "sideload", |info, _, _, meta, _| {
            meta.launch_kind = "emulator".into();
            meta.steam_app_id = Some("42".into());
            info.is_linux_native = Some(true);
        });
        assert_eq!(ratings.for_game(&matched, false), Some(ProtonDbTier::Gold));
        assert_eq!(ratings.for_game(&flagged, false), Some(ProtonDbTier::Native));
        assert_eq!(ratings.for_game(&linux, false), Some(ProtonDbTier::Native));
        assert_eq!(ratings.for_game(&matched, true), None);
        assert_eq!(ratings.for_game(&rom, false), None);
        assert_eq!(ProtonDbRatings::default().for_game(&flagged, false), None);
    }
}
