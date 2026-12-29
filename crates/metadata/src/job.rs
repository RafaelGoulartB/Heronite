use heronite_data::cover_family::CoverFamily;
use heronite_data::settings::ALL_FIELDS;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::review::ReviewReason;
use crate::sources::extra_fields;
use crate::types::{BulkArgs, BulkItem, BulkProgress, BulkState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateMode {
    Fill,
    Refresh,
    /// Overwrites manual edits, re-matches guessed titles, and clears stale values
    /// from disabled or mismatched sources.
    Replace,
}

impl UpdateMode {
    /// Returns `(overwrite_existing, preserve_manual)`.
    pub fn merge_flags(self) -> (bool, bool) {
        match self {
            Self::Fill => (false, true),
            Self::Refresh => (true, true),
            Self::Replace => (true, false),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobKind {
    #[default]
    Custom,
    FillMissing,
    Covers(CoverFamily),
}

pub const BULK_EXTRA_FIELDS: [&str; 1] = [extra_fields::STEAM_TAGS];

/// All fields updatable by a bulk job (`ALL_FIELDS` + [`BULK_EXTRA_FIELDS`]).
pub fn bulk_fields() -> Vec<String> {
    ALL_FIELDS.iter().chain(BULK_EXTRA_FIELDS.iter()).map(|f| f.to_string()).collect()
}

impl BulkArgs {
    pub fn fill_missing(games: Vec<BulkItem>) -> Self {
        Self { kind: JobKind::FillMissing, ..Self::update(games, UpdateMode::Fill, None, None) }
    }

    pub fn update(games: Vec<BulkItem>, mode: UpdateMode, fields: Option<Vec<String>>, sources: Option<Vec<String>>) -> Self {
        Self { games, mode: Some(mode), fields: Some(fields.unwrap_or_else(bulk_fields)), sources, ..Default::default() }
    }

    pub fn download_covers(games: Vec<BulkItem>, family: CoverFamily) -> Self {
        Self { kind: JobKind::Covers(family), ..Self::update(games, UpdateMode::Fill, Some(vec![family.field().to_owned()]), None) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldChange {
    pub field: String,
    pub source: String,
    /// True when `UpdateMode::Replace` cleared a stale value (`source` is then empty).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub emptied: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "reason")]
pub enum GameOutcome {
    Updated,
    NoChange(NoChangeReason),
    NotFound,
    Offline,
    ToReview(ReviewReason),
    Failed(String),
    Skipped(SkipReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoChangeReason {
    NothingMissing,
    NothingNew,
    Locked,
    /// Nothing changed, and at least one eligible source did not respond.
    SourceMissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkipReason {
    AlreadyFetched,
    NoSource,
    Stopped,
    InNoSource,
    /// The job asked only for pictures and the game's details were never
    /// fetched: the idle fill fetches them, pictures included.
    NoDetails,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameResult {
    /// `runner:appName`.
    pub key: String,
    pub app_name: String,
    pub runner: String,
    pub title: String,
    pub outcome: GameOutcome,
    /// Non-empty only when `outcome` is [`GameOutcome::Updated`].
    pub changes: Vec<FieldChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedJob {
    pub id: u64,
    pub kind: JobKind,
    pub mode: Option<UpdateMode>,
    pub games: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JobTally {
    pub updated: usize,
    pub no_change: usize,
    pub not_found: usize,
    pub offline: usize,
    pub failed: usize,
    pub to_review: usize,
    /// Excludes `SkipReason::Stopped` (counted separately in `stopped`).
    pub skipped: usize,
    pub stopped: usize,
    pub fields: usize,
}

impl BulkProgress {
    pub fn is_running(&self) -> bool {
        matches!(self.state, BulkState::Running | BulkState::Cancelling)
    }

    pub fn left(&self) -> usize {
        if self.is_running() {
            self.total.saturating_sub(self.results.len())
        } else {
            0
        }
    }

    pub fn tally(&self) -> JobTally {
        let mut t = JobTally::default();
        for r in &self.results {
            t.fields += r.changes.len();
            match &r.outcome {
                GameOutcome::Updated => t.updated += 1,
                GameOutcome::NoChange(_) => t.no_change += 1,
                GameOutcome::NotFound => t.not_found += 1,
                GameOutcome::Offline => t.offline += 1,
                GameOutcome::Failed(_) => t.failed += 1,
                GameOutcome::ToReview(_) => t.to_review += 1,
                GameOutcome::Skipped(SkipReason::Stopped) => t.stopped += 1,
                GameOutcome::Skipped(_) => t.skipped += 1,
            }
        }
        t
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameCounts {
    pub games: usize,
    pub no_details: usize,
    pub failed_last_time: usize,
    pub to_review: usize,
    /// Deduplicated union of `no_details`, `failed_last_time`, and `to_review`.
    pub without_match: usize,
    pub no_description: usize,
    pub no_cover: usize,
    /// Games missing a non-tall cover family (excluded from `needs_attention`).
    pub cropped: IndexMap<CoverFamily, usize>,
    pub in_no_source: usize,
    pub needs_attention: usize,
    pub games_missing: usize,
    pub fields_missing: usize,
    pub missing_by_field: IndexMap<String, usize>,
    pub reach: IndexMap<String, usize>,
    pub needs_download: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UndoReport {
    pub job: u64,
    pub games: usize,
    /// Fields left untouched because they changed after the job finished.
    pub kept: usize,
    pub files_removed: usize,
    pub files_restored: usize,
    pub reviews: usize,
}
