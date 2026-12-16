//! Provider-specific review and score results shown in the Collection.

use serde::{Deserialize, Serialize};
use heronite_i18n::tr;

use crate::num::JsNum;

/// Score bands used for review summaries and score grouping. Scores are
/// normalized to 0–100 before choosing a band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreBand {
    UniversalAcclaim,
    GenerallyFavorable,
    MixedOrAverage,
    GenerallyUnfavorable,
    OverwhelmingDislike,
}

impl ScoreBand {
    pub const ALL: [Self; 5] = [
        Self::UniversalAcclaim,
        Self::GenerallyFavorable,
        Self::MixedOrAverage,
        Self::GenerallyUnfavorable,
        Self::OverwhelmingDislike,
    ];

    pub fn from_score(score: f64) -> Self {
        match score.round().clamp(0.0, 100.0) as u8 {
            90..=100 => Self::UniversalAcclaim,
            75..=89 => Self::GenerallyFavorable,
            50..=74 => Self::MixedOrAverage,
            20..=49 => Self::GenerallyUnfavorable,
            _ => Self::OverwhelmingDislike,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::UniversalAcclaim => "universalAcclaim",
            Self::GenerallyFavorable => "generallyFavorable",
            Self::MixedOrAverage => "mixedOrAverage",
            Self::GenerallyUnfavorable => "generallyUnfavorable",
            Self::OverwhelmingDislike => "overwhelmingDislike",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::UniversalAcclaim => tr!("Universal Acclaim"),
            Self::GenerallyFavorable => tr!("Generally Favorable"),
            Self::MixedOrAverage => tr!("Mixed or Average"),
            Self::GenerallyUnfavorable => tr!("Generally Unfavorable"),
            Self::OverwhelmingDislike => tr!("Overwhelming Dislike"),
        }
    }
}

/// Native display scale for older records that did not store it.
pub fn display_scale(id: &str, scale: Option<f64>) -> Option<f64> {
    // Older store results were normalized correctly but labelled as a
    // ten-point scale. Their native ratings use five stars.
    if matches!(id, GOG_REVIEWS_ALL_TIME | EPIC_REVIEWS_ALL_TIME) {
        Some(5.0)
    } else {
        scale.or_else(|| (id == IGDB_USER_RATING).then_some(10.0))
    }
}

/// Display a normalized score without a scale suffix. Only positive-review
/// percentages use a percent sign.
pub fn score_text(score: f64, percentage: bool, scale: Option<f64>) -> String {
    if percentage {
        return format!("{score:.0}%");
    }
    match scale.filter(|scale| scale.is_finite() && *scale > 0.0 && *scale != 100.0) {
        Some(scale) => {
            let value = format!("{:.1}", score * scale / 100.0);
            value.strip_suffix(".0").unwrap_or(&value).to_owned()
        }
        None => format!("{score:.0}"),
    }
}

/// One mergeable metadata field contains a map of provider metric ids to
/// results. Providers can add metrics without changing the saved record shape.
pub const COMMUNITY_RATINGS: &str = "communityRatings";
/// Identifies the provider result that replaced a legacy `criticScore`.
pub const LEGACY_CRITIC_SCORE_ID: &str = "legacyCriticScoreId";

/// Stable metric ids. The map can also contain ids supplied by future
/// integrations; these constants describe the built-in metrics and UI labels.
pub const METACRITIC_SCORE: &str = "metacritic.score";
pub const IGDB_CRITIC_SCORE: &str = "igdb.criticScore";
pub const IGDB_USER_RATING: &str = "igdb.userRating";
pub const GAMEDB_CRITIC_SCORE: &str = "gamedb.criticScore";
pub const PLAYNITE_CRITIC_SCORE: &str = "playnite.criticScore";
pub const LAUNCHBOX_COMMUNITY_RATING: &str = "launchbox.communityRating";
pub const MANUAL_CRITIC_SCORE: &str = "manual.criticScore";
pub const STEAM_REVIEWS_ALL_TIME: &str = "steam.allTime";
pub const STEAM_REVIEWS_RECENT: &str = "steam.recent";
pub const GOG_REVIEWS_ALL_TIME: &str = "gog.allTime";
pub const EPIC_REVIEWS_ALL_TIME: &str = "epic.allTime";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RatingKind {
    CriticScore,
    PositiveReviews,
    AverageRating,
}

#[derive(Debug, Clone, Copy)]
pub struct RatingDefinition {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: RatingKind,
}

/// Built-in metrics shown and sorted by the Collection. The stored result
/// itself remains generic and does not depend on this list.
pub const RATING_DEFINITIONS: [RatingDefinition; 11] = [
    RatingDefinition { id: METACRITIC_SCORE, label: "Metacritic", kind: RatingKind::CriticScore },
    RatingDefinition { id: IGDB_CRITIC_SCORE, label: "IGDB critic score", kind: RatingKind::CriticScore },
    RatingDefinition { id: IGDB_USER_RATING, label: "IGDB user rating", kind: RatingKind::AverageRating },
    RatingDefinition { id: GAMEDB_CRITIC_SCORE, label: "GameDB critic score", kind: RatingKind::CriticScore },
    RatingDefinition { id: PLAYNITE_CRITIC_SCORE, label: "Playnite critic score", kind: RatingKind::CriticScore },
    RatingDefinition { id: LAUNCHBOX_COMMUNITY_RATING, label: "LaunchBox community rating", kind: RatingKind::AverageRating },
    RatingDefinition { id: MANUAL_CRITIC_SCORE, label: "Manual score", kind: RatingKind::CriticScore },
    RatingDefinition { id: STEAM_REVIEWS_ALL_TIME, label: "Steam reviews, all time", kind: RatingKind::PositiveReviews },
    RatingDefinition { id: STEAM_REVIEWS_RECENT, label: "Steam reviews, last 30 days", kind: RatingKind::PositiveReviews },
    RatingDefinition { id: GOG_REVIEWS_ALL_TIME, label: "GOG rating", kind: RatingKind::AverageRating },
    RatingDefinition { id: EPIC_REVIEWS_ALL_TIME, label: "Epic rating", kind: RatingKind::AverageRating },
];

pub fn definition(id: &str) -> Option<&'static RatingDefinition> {
    RATING_DEFINITIONS.iter().find(|d| d.id == id)
}

/// Whether one result belongs to critic reviews. Unclassified future metrics
/// are considered critic scores unless their data identifies a player rating.
pub fn is_critic_rating(id: &str, rating: &IntegrationRating) -> bool {
    match rating.kind.or_else(|| definition(id).map(|d| d.kind)) {
        Some(RatingKind::CriticScore) => true,
        Some(RatingKind::AverageRating | RatingKind::PositiveReviews) => false,
        None => rating.positive_reviews.is_none() && rating.score_scale.is_none(),
    }
}

/// The store whose player ratings should be preferred for this game.
pub fn native_review_provider(game: &crate::library::CollectionGame) -> Option<&'static str> {
    match game.source_label {
        s if s.starts_with("Steam") => Some("steam"),
        "GOG" => Some("gog"),
        "Epic" => Some("epic"),
        _ => match game.runner.as_str() {
            "steam" => Some("steam"),
            "gog" => Some("gog"),
            "epic" | "legendary" => Some("epic"),
            _ => None,
        },
    }
}

/// The sidebar selector and collection sorting use the same provider order.
pub fn review_provider_order(provider: &str, critic: bool, native: Option<&str>) -> u8 {
    if critic {
        match provider {
            "metacritic" => 0,
            "igdb" => 1,
            "gamedb" => 2,
            "playnite" => 3,
            "manual" => 4,
            _ => 5,
        }
    } else if native == Some(provider) {
        0
    } else {
        match provider {
            "steam" => 1,
            "gog" => 2,
            "epic" => 3,
            "igdb" => 4,
            "launchbox" => 5,
            _ => 6,
        }
    }
}

/// The preferred available score in a review group.
pub fn preferred_rating(
    game: &crate::library::CollectionGame,
    critic: bool,
) -> Option<(&str, &IntegrationRating)> {
    let ratings = &game.metadata.as_deref()?.community_ratings;
    let native = native_review_provider(game);
    ratings
        .iter()
        .filter(|(id, rating)| {
            rating.score.is_some() && rating_available(game, id) && is_critic_rating(id, rating) == critic
        })
        .min_by_key(|(id, _)| {
            let provider = id.split_once('.').map_or(id.as_str(), |(provider, _)| provider);
            (review_provider_order(provider, critic, native), usize::from(id.ends_with(".recent")), id.as_str())
        })
        .map(|(id, rating)| (id.as_str(), rating))
}

/// Whether `provider` can contribute results for this game. Store-owned
/// ratings apply to games from that store; other integrations apply when the
/// metadata record has a source match (GOG/Epic require an explicit pinned
/// match; IGDB may also use its typed id, and Playnite can be linked through
/// the local overlay).
/// Steam matches use the same stricter rule as the library UI so an
/// incidental Steam id from another catalogue does not make the game look
/// Steam-linked.
pub fn provider_available(game: &crate::library::CollectionGame, provider: &str) -> bool {
    let native = match provider {
        "steam" => game.source_label.starts_with("Steam") || game.runner == "steam",
        "gog" => game.runner == "gog" || game.source_label.eq_ignore_ascii_case("gog"),
        "epic" => {
            matches!(game.runner.as_str(), "legendary" | "epic") || game.source_label.eq_ignore_ascii_case("epic")
        }
        other => game.runner.eq_ignore_ascii_case(other) || game.source_label.eq_ignore_ascii_case(other),
    };
    if native {
        return true;
    }

    if provider == "steam" {
        // A Steam id on the Collection game comes from an explicit local
        // Steam link (or a Steam-owned copy). IGDB's incidental Steam id is
        // only on the metadata record and must not expose Steam reviews.
        return game
            .steam_app_id
            .as_deref()
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            || game.metadata.as_deref().is_some_and(crate::library::steam_id_is_a_link);
    }
    let Some(metadata) = game.metadata.as_deref() else { return false };
    if matches!(provider, "gog" | "epic") {
        // Store review lookups outside the native library must come from an
        // explicit user-selected source match, never a title-only guess.
        return metadata
            .extra
            .get("sourceMatches")
            .and_then(|matches| matches.get(provider))
            .is_some_and(|matched| {
                matched.get("pinned").and_then(serde_json::Value::as_bool) == Some(true)
                    && matched.get("id").and_then(serde_json::Value::as_str).is_some_and(|id| !id.trim().is_empty())
            });
    }
    if provider == "igdb" && metadata.igdb_id.is_some_and(|id| id.get() != 0.0) {
        return true;
    }
    if provider == "playnite" {
        let seeded_from_playnite = metadata
            .field_sources
            .get(crate::reviews::COMMUNITY_RATINGS)
            .is_some_and(|source| source == "playnite");
        let linked_in_overlay = game.meta.as_deref().is_some_and(|meta| {
            let id = meta.playnite_id.trim();
            let generated_id = format!("heroic_{}", game.app_name);
            !id.is_empty() && id != generated_id.as_str()
        });
        if seeded_from_playnite || linked_in_overlay {
            return true;
        }
    }

    metadata
        .extra
        .get("sourceMatches")
        .and_then(|matches| matches.get(provider))
        .and_then(|matched| matched.get("id"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|id| !id.trim().is_empty())
}

/// Whether the source for one metric is actually linked to this game. The
/// Steam details carry Metacritic's score and review link through Steam's
/// store metadata; there is no separate Metacritic source integration.
pub fn rating_available(game: &crate::library::CollectionGame, id: &str) -> bool {
    let provider = id.split_once('.').map_or(id, |(provider, _)| provider);
    if provider.is_empty() {
        return false;
    }
    // A user may explicitly choose one field from an uncertain search result
    // without linking the entire source record.
    if game.metadata.as_deref().and_then(|md| md.community_ratings.get(id)).is_some_and(|r| r.explicitly_selected) {
        return true;
    }
    if provider == "manual" {
        return true;
    }
    if provider == "metacritic" {
        provider_available(game, "steam")
    } else {
        provider_available(game, provider)
    }
}

/// One integration's score or review result. Scores use `0..=100`; review
/// percentages are positive / total. Average ratings are normalized to the
/// same range for sorting, while their definition controls display wording.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationRating {
    /// Explicit category for metrics supplied by integrations. Older records
    /// omit this and are classified from built-in definitions and score data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<RatingKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<JsNum>,
    /// Qualitative name provided by the source for this score, such as
    /// Steam's "Overwhelmingly Positive" review summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub positive_reviews: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_reviews: Option<u64>,
    /// Optional provider label, so integrations can contribute displayable
    /// metrics before a dedicated built-in label is added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Display scale for average ratings (`10` for player ratings). `score`
    /// stays normalized to `0..=100` so different sources sort consistently.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_scale: Option<f64>,
    /// Direct page for the original reviews or rating, when the provider has
    /// one. This remains optional for providers and older stored results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_url: Option<String>,
    /// The user selected this score from an otherwise unlinked search result.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicitly_selected: bool,
}

impl IntegrationRating {
    pub fn from_review_counts(positive: u64, total: u64) -> Self {
        Self {
            kind: Some(RatingKind::PositiveReviews),
            score: (total > 0).then(|| JsNum(positive as f64 * 100.0 / total as f64)),
            score_label: None,
            positive_reviews: Some(positive),
            total_reviews: Some(total),
            label: None,
            score_scale: None,
            review_url: None,
            explicitly_selected: false,
        }
    }

    pub fn score(score: f64) -> Self {
        Self { score: score.is_finite().then(|| JsNum(score.clamp(0.0, 100.0))), ..Self::default() }
    }

    /// A normalized numeric score with an explicit critic/player category.
    pub fn score_with_kind(score: f64, kind: RatingKind) -> Self {
        Self { kind: Some(kind), ..Self::score(score) }
    }

    pub fn average_rating(score: f64, total: Option<u64>, label: impl Into<String>) -> Self {
        Self {
            kind: Some(RatingKind::AverageRating),
            score: score.is_finite().then(|| JsNum(score.clamp(0.0, 100.0))),
            score_label: None,
            total_reviews: total,
            label: Some(label.into()),
            score_scale: Some(10.0),
            ..Self::default()
        }
    }

    pub fn has_value(&self) -> bool {
        self.score.is_some() || self.positive_reviews.is_some() || self.total_reviews.is_some()
    }

    /// The provider's qualitative verdict, excluding older metric captions
    /// that describe the score type rather than its value.
    pub fn qualitative_label(&self, id: &str) -> Option<&str> {
        let label = self.score_label.as_deref()?.trim();
        if label.is_empty() {
            return None;
        }
        let caption = match id {
            IGDB_CRITIC_SCORE | GAMEDB_CRITIC_SCORE => Some("Critic aggregate"),
            IGDB_USER_RATING => Some("User rating"),
            PLAYNITE_CRITIC_SCORE => Some("Critic score"),
            LAUNCHBOX_COMMUNITY_RATING => Some("Community rating"),
            MANUAL_CRITIC_SCORE => Some("Manual score"),
            _ => None,
        };
        (!caption.is_some_and(|caption| label.eq_ignore_ascii_case(caption))).then_some(label)
    }
}


#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn numeric_scores_and_percentages_are_distinct() {
        assert_eq!(score_text(96.0, false, None), "96");
        assert_eq!(score_text(96.0, true, None), "96%");
        assert_eq!(score_text(84.0, false, display_scale(IGDB_USER_RATING, None)), "8.4");
    }

    #[test]
    fn store_ratings_use_five_stars_including_old_records() {
        for id in [GOG_REVIEWS_ALL_TIME, EPIC_REVIEWS_ALL_TIME] {
            assert_eq!(display_scale(id, Some(10.0)), Some(5.0));
            assert_eq!(score_text(88.0, false, display_scale(id, None)), "4.4");
        }
    }
}
