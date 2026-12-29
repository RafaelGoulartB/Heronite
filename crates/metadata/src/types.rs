pub use heronite_data::cover_family::CoverFamily;
use heronite_data::library::CollectionGame;
use heronite_data::models::{CollectionGameArt, CollectionGameMetadata, LocalGameMeta};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize};

pub use heronite_data::settings::SOURCE_IDS;

use crate::store::as_runner;

/// What a network provider got: tells "nothing there" from "could not ask".
#[derive(Debug, Clone)]
pub enum Lookup<T> {
    Found(T),
    NotFound,
    Unreachable,
    Skipped,
}

impl<T> Lookup<T> {
    pub fn into_option(self) -> Option<T> {
        match self {
            Self::Found(v) => Some(v),
            _ => None,
        }
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Lookup<U> {
        match self {
            Self::Found(v) => Lookup::Found(f(v)),
            Self::NotFound => Lookup::NotFound,
            Self::Unreachable => Lookup::Unreachable,
            Self::Skipped => Lookup::Skipped,
        }
    }

    pub fn and_then<U>(self, f: impl FnOnce(T) -> Lookup<U>) -> Lookup<U> {
        match self {
            Self::Found(v) => f(v),
            Self::NotFound => Lookup::NotFound,
            Self::Unreachable => Lookup::Unreachable,
            Self::Skipped => Lookup::Skipped,
        }
    }

    /// Maps transport errors to `Unreachable` and other errors (bad status/JSON) to `NotFound`.
    pub fn from_error(err: &anyhow::Error) -> Self {
        if crate::http::is_unreachable(err) {
            Self::Unreachable
        } else {
            Self::NotFound
        }
    }
}

/// Ordered from highest to lowest confidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MatchedBy {
    Game,
    SourceId,
    SteamId,
    RomHash,
    ExactTitle,
    FuzzyTitle,
}

impl MatchedBy {
    /// True when the match can be saved without user review (everything except `FuzzyTitle`).
    pub fn is_sure(self) -> bool {
        self != Self::FuzzyTitle
    }

    pub fn by_title(title: &str, found: Option<&str>) -> Self {
        if found.is_some_and(|f| crate::util::score_title(title, f) == 100) {
            Self::ExactTitle
        } else {
            Self::FuzzyTitle
        }
    }
}

/// Parses a release year from ISO (`2011-04-18`, `2011`) or Steam (`18 Apr, 2011`) dates.
pub fn release_year(date: Option<&str>) -> Option<i32> {
    let date = date?;
    let head: String = date.chars().take(4).collect();
    match head.trim().parse::<i32>() {
        Ok(year) => Some(year).filter(|y| *y != 0),
        Err(_) => crate::steam::year_of_date(date),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataCandidate {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_year: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_by: Option<MatchedBy>,
    /// Source-specific game ID (IGDB ID, Steam app ID, Lutris slug), or `None` if id-less.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_id: Option<String>,
    pub metadata: CollectionGameMetadata,
    /// Field IDs (`cover`, `hero`, `coverSquare`, `coverWide`) flagged adult by the source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adult_pictures: Vec<String>,
    /// Candidate series labels; only a unique, supported choice is merged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub series_options: Vec<String>,
    /// Requires explicit selection or corroboration before an unattended refresh saves `series`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub series_needs_review: bool,
}

impl MetadataCandidate {
    pub fn new(source: &str, metadata: CollectionGameMetadata, matched_by: Option<MatchedBy>) -> Self {
        let match_year = release_year(metadata.release_date.as_deref());
        Self {
            source: source.to_owned(),
            match_name: metadata.title.clone(),
            match_year,
            matched_by,
            match_id: None,
            metadata,
            adult_pictures: Vec::new(),
            series_options: Vec::new(),
            series_needs_review: false,
        }
    }

    pub fn drop_adult(&mut self) {
        for field in std::mem::take(&mut self.adult_pictures) {
            if let Some(kind) = ArtKind::from_field(&field) {
                *kind.of_record_mut(&mut self.metadata) = None;
            }
        }
    }

    pub fn with_id(mut self, id: Option<String>) -> Self {
        self.match_id = id.filter(|i| !i.is_empty());
        self
    }

    pub fn hit(&self) -> SourceHit {
        let md = &self.metadata;
        let platform = (!md.platforms.is_empty()).then(|| md.platforms.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
        SourceHit {
            source: self.source.clone(),
            id: self.match_id.clone(),
            title: self.match_name.clone(),
            year: self.match_year,
            platform,
            thumb_url: md.cover_url.clone().filter(|u| u.starts_with("http")),
            matched_by: self.matched_by,
            alt_title: None,
            thumb_adult: self.adult_pictures.iter().any(|f| f == "cover"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceHit {
    pub source: String,
    /// `None` when the source has no pinnable ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
    /// `None` for search hits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_by: Option<MatchedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_title: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thumb_adult: bool,
}

impl SourceHit {
    pub fn drop_adult(&mut self) {
        if std::mem::take(&mut self.thumb_adult) {
            self.thumb_url = None;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotAsked {
    Off,
    NotForThisGame,
    NeedsKey,
    NeedsDownload,
    NotChosen,
    Fallback,
    NotLinked,
    Failing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum SourceAnswer {
    #[serde(rename_all = "camelCase")]
    Found {
        hit: SourceHit,
        pinned: bool,
        used: bool,
    },
    NotFound,
    Unreachable,
    NotAsked {
        why: NotAsked,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceState {
    pub source: String,
    pub answer: SourceAnswer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataPreview {
    pub app_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<CollectionGameMetadata>,
    pub proposed: CollectionGameMetadata,
    pub candidates: Vec<MetadataCandidate>,
    pub igdb_configured: bool,
    /// Every online provider that was asked was unreachable: the candidates
    /// hold local data only and must not be saved as a fetch.
    #[serde(default)]
    pub offline: bool,
    #[serde(default)]
    pub sources: Vec<SourceState>,
    #[serde(default)]
    pub locks: Vec<String>,
    /// Set when an automatic update would not save these candidates but
    /// send the game to review; `proposed` then holds no fetched value
    /// unless a source is pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<crate::review::ReviewReason>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataApplyArgs {
    pub app_name: String,
    pub runner: String,
    pub title: String,
    #[serde(default)]
    pub steam_app_id: Option<String>,
    /// Source ID or `"auto"`.
    #[serde(default)]
    pub source: Option<String>,
    /// `field -> source_id | "keep" | "clear"` ([`crate::merge::CLEAR`]).
    #[serde(default)]
    pub field_picks: Option<IndexMap<String, String>>,
    #[serde(default)]
    pub overwrite_existing: Option<bool>,
    #[serde(default)]
    pub preserve_manual: Option<bool>,
    #[serde(default)]
    pub download_images: Option<bool>,
    #[serde(default)]
    pub igdb_id: Option<i64>,
    #[serde(default)]
    pub lutris_slug: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    /// Subset of `METADATA_FIELDS` to merge; `None` merges all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_fields: Option<Vec<String>>,
    /// Subset of enabled sources to query; `None` queries all enabled sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_sources: Option<Vec<String>>,
    /// `source_id -> Some(game_id)` to pin or `None` to clear pin; omitted sources stay unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pins: Option<IndexMap<String, Option<String>>>,
    /// Sources unlinked from this game (ignored until re-pinned; own Steam IDs are kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlinks: Option<Vec<String>>,
    /// `field -> locked`: applied after merging any picked value for that field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locks: Option<IndexMap<String, bool>>,
}

impl MetadataApplyArgs {
    /// True if `source` is unlinked and not re-pinned in this request.
    pub fn unlinking(&self, source: &str) -> bool {
        let pinned = self.pins.as_ref().is_some_and(|p| p.get(source).is_some_and(Option::is_some));
        !pinned && self.unlinks.as_ref().is_some_and(|u| u.iter().any(|s| s == source))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataSearchHit {
    pub source: String,
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkItem {
    pub app_name: String,
    pub runner: String,
    pub title: String,
    #[serde(default)]
    pub steam_app_id: Option<String>,
}

impl BulkItem {
    /// Returns `None` for software tools so they are never matched against game databases.
    pub fn of(game: &CollectionGame) -> Option<Self> {
        (!game.is_software()).then(|| Self {
            app_name: game.app_name.clone(),
            runner: as_runner(&game.runner).to_owned(),
            title: game.title.clone(),
            steam_app_id: game.steam_app_id.clone(),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkArgs {
    pub games: Vec<BulkItem>,
    #[serde(default)]
    pub overwrite_existing: Option<bool>,
    #[serde(default)]
    pub preserve_manual: Option<bool>,
    /// `None` inherits `settings.metadata.downloadImages`.
    #[serde(default)]
    pub download_images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<crate::job::UpdateMode>,
    /// Subset of [`crate::job::bulk_fields`]; `None` updates all `METADATA_FIELDS` and no extras.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<String>>,
    /// Subset of enabled sources; `None` queries all enabled sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<String>>,
    #[serde(default)]
    pub kind: crate::job::JobKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BulkState {
    #[default]
    Idle,
    Running,
    Cancelling,
    Done,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkProgress {
    pub state: BulkState,
    pub total: usize,
    pub processed: usize,
    pub updated: usize,
    pub skipped: usize,
    pub failed: usize,
    pub percent: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_title: Option<String>,
    pub errors: Vec<String>,
    /// Monotonic per-session job counter (`0` = none yet).
    #[serde(default)]
    pub job: u64,
    #[serde(default)]
    pub kind: crate::job::JobKind,
    #[serde(default)]
    pub mode: Option<crate::job::UpdateMode>,
    /// Unix ms (`0` = not yet).
    #[serde(default)]
    pub started_at_ms: i64,
    #[serde(default)]
    pub finished_at_ms: i64,
    #[serde(skip)]
    pub results: Vec<std::sync::Arc<crate::job::GameResult>>,
    #[serde(default)]
    pub queued: Vec<crate::job::QueuedJob>,
    #[serde(default)]
    pub can_undo: bool,
}

/// `critic_score`: `None` leaves unchanged, `Some(None)` clears (JSON `null`), `Some(Some(n))` sets.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailsPatch {
    pub app_name: String,
    pub runner: String,
    #[serde(default)]
    pub title: Option<String>,
    /// `Some("")` clears it.
    #[serde(default)]
    pub sort_name: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub developers: Option<Vec<String>>,
    #[serde(default)]
    pub publishers: Option<Vec<String>>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub themes: Option<Vec<String>>,
    #[serde(default)]
    pub game_modes: Option<Vec<String>>,
    #[serde(default)]
    pub platforms: Option<Vec<String>>,
    #[serde(default)]
    pub series: Option<String>,
    #[serde(default)]
    pub features: Option<Vec<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub critic_score: Option<Option<f64>>,
    #[serde(default)]
    pub websites: Option<Vec<String>>,
    /// `Some(vec![])` clears all ratings.
    #[serde(default)]
    pub age_ratings: Option<Vec<heronite_data::age_rating::AgeRating>>,
}

fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailsResult {
    pub metadata: CollectionGameMetadata,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<LocalGameMeta>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtKind {
    Cover,
    Hero,
    #[serde(rename = "coverSquare")]
    CoverSquare,
    #[serde(rename = "coverWide")]
    CoverWide,
    Logo,
}

impl ArtKind {
    pub const ALL: [ArtKind; 5] = [Self::Cover, Self::Hero, Self::CoverSquare, Self::CoverWide, Self::Logo];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hero => "hero",
            Self::Logo => "logo",
            cover => cover.family().expect("a cover").field(),
        }
    }

    pub fn from_field(field: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == field)
    }

    pub fn cover(family: CoverFamily) -> Self {
        match family {
            CoverFamily::Tall => Self::Cover,
            CoverFamily::Square => Self::CoverSquare,
            CoverFamily::Wide => Self::CoverWide,
        }
    }

    pub fn family(self) -> Option<CoverFamily> {
        match self {
            Self::Cover => Some(CoverFamily::Tall),
            Self::CoverSquare => Some(CoverFamily::Square),
            Self::CoverWide => Some(CoverFamily::Wide),
            Self::Hero | Self::Logo => None,
        }
    }

    /// Filename stem under `metadata-art/<game>/` and `art/<game>/`.
    pub fn file_stem(self) -> &'static str {
        match self {
            Self::Cover => "cover",
            Self::Hero => "hero",
            Self::CoverSquare => "cover-square",
            Self::CoverWide => "cover-wide",
            Self::Logo => "logo",
        }
    }

    pub fn of_record(self, md: &CollectionGameMetadata) -> Option<&str> {
        match self {
            Self::Cover => md.cover_url.as_deref(),
            Self::Hero => md.hero_url.as_deref(),
            Self::CoverSquare => md.cover_square_url.as_deref(),
            Self::CoverWide => md.cover_wide_url.as_deref(),
            Self::Logo => md.logo_url.as_deref(),
        }
    }

    pub fn of_record_mut(self, md: &mut CollectionGameMetadata) -> &mut Option<String> {
        match self {
            Self::Cover => &mut md.cover_url,
            Self::Hero => &mut md.hero_url,
            Self::CoverSquare => &mut md.cover_square_url,
            Self::CoverWide => &mut md.cover_wide_url,
            Self::Logo => &mut md.logo_url,
        }
    }

    pub fn of_art(self, art: &CollectionGameArt) -> Option<&str> {
        match self {
            Self::Cover => art.cover_url.as_deref(),
            Self::Hero => art.hero_url.as_deref(),
            Self::CoverSquare => art.cover_square_url.as_deref(),
            Self::CoverWide => art.cover_wide_url.as_deref(),
            Self::Logo => art.logo_url.as_deref(),
        }
    }

    pub fn of_art_mut(self, art: &mut CollectionGameArt) -> &mut Option<String> {
        match self {
            Self::Cover => &mut art.cover_url,
            Self::Hero => &mut art.hero_url,
            Self::CoverSquare => &mut art.cover_square_url,
            Self::CoverWide => &mut art.cover_wide_url,
            Self::Logo => &mut art.logo_url,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebImage {
    pub image_url: String,
    pub thumb_url: String,
    pub width: u32,
    pub height: u32,
    /// SteamGridDB style tag (`alternate`, `white_logo`, `official`, ...); empty elsewhere.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub style: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub animated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionImage {
    /// Region name (e.g. `"North America"`), or `""` if unspecified.
    pub region: String,
    pub image: WebImage,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtImages {
    pub launchbox: Vec<RegionImage>,
    pub steamgrid: Vec<WebImage>,
    /// True if SteamGridDB had additional results that failed or timed out.
    pub steamgrid_partial: bool,
    pub web: Vec<WebImage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgdbCredentialTest {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
