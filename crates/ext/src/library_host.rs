//! Domain [`LibraryHost`] trait implemented by `app` to connect general
//! extensions to Heronite's game library, statistics, launcher, and UI actions
//! without coupling `heronite-ext` to GPUI or app internals.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hui::Tone;
use crate::storage::UndoEntry;
use crate::store_sync::{StoreGameEntry, StoreSyncReport};

/// Maximum number of games returned by a single `query_games` call.
pub const MAX_QUERY_LIMIT: usize = 500;

/// Read projection of a game in Heronite's library.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameRecord {
    pub key: String,
    pub app_name: String,
    pub store: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub favourite: bool,
    /// The user's stars, with decimals (87 out of 100 is 4.35).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<f64>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime_mins: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_path: Option<String>,
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameQuery {
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub smart_group: Option<String>,
    #[serde(default)]
    pub projection: Option<Vec<String>>,
    #[serde(default = "default_query_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
}

fn default_query_limit() -> usize {
    100
}

impl Default for GameQuery {
    fn default() -> Self {
        Self { filter: None, smart_group: None, projection: None, limit: default_query_limit(), offset: 0 }
    }
}

/// Named library entity (status, category, or smart group).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedItem {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    pub started_at: String,
    pub ended_at: Option<String>,
    pub duration_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementRecord {
    /// Stable name of the saved list. Never a file path or an extension id.
    pub source: String,
    /// (current, maximum), as in games.setAchievements.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<(u32, u32)>,
    pub id: String,
    pub name: String,
    pub unlocked: bool,
    pub unlocked_at: Option<String>,
}

/// An achievement an extension brings for a game (`games.setAchievements`),
/// checked by the broker: its texts are clean and within their limits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedAchievement {
    pub id: String,
    pub name: String,
    /// Empty when the extension gave none.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub unlocked: bool,
    /// When it was unlocked, in UTC (RFC 3339); only for an unlocked one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked_at: Option<String>,
    /// A secret achievement: its name and description stay hidden until it
    /// is unlocked.
    #[serde(default)]
    pub hidden: bool,
    /// `(current, max)`, `max` at least 1 and `current` at most `max`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<(u32, u32)>,
    /// Share of the players that have it, `0.0..=100.0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rarity: Option<f32>,
    /// `platinum`, `gold`, `silver` or `bronze`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<String>,
    /// `progression`, `winCondition` or `missable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// The achievements an extension gives one game: they replace what it gave
/// that game before (none: it gives it none any more).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementImport {
    pub key: String,
    pub achievements: Vec<ImportedAchievement>,
}

/// What a game has of an [`AchievementImport`] once written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCount {
    pub key: String,
    pub total: usize,
    pub unlocked: usize,
}

/// A change to one achievement an extension imported for a game, while it is
/// played (`games.updateAchievements`), checked by the broker.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementUpdate {
    pub id: String,
    /// `Some(true)`: unlocked (at `unlocked_at`, else now); `Some(false)`:
    /// still locked, refused for one that is unlocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked: Option<bool>,
    /// When it was unlocked, in UTC (RFC 3339); only with `unlocked: true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked_at: Option<String>,
    /// Its progress now, `(current, max)`, in place of what it had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<(u32, u32)>,
}

/// What a `games.updateAchievements` call did: how many achievements went
/// from locked to unlocked, and how many of those were announced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockCount {
    pub unlocked: usize,
    pub announced: usize,
}

/// A past play session an extension brings for a game (`games.addSessions`),
/// checked by the broker: it started in the past and lasted a sane time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedSession {
    /// When it started, in UTC with milliseconds (`2023-11-04T19:02:00.000Z`),
    /// as the journal writes times.
    pub started_at: String,
    /// 1 second to 7 days.
    pub duration_secs: u64,
}

/// What an extension brings of one game's play history: past sessions, a
/// total when they are not known, when it was last played, when it joined
/// the user's library. Times are in UTC, as [`ImportedSession::started_at`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayHistory {
    pub key: String,
    /// Oldest first; none overlaps another.
    #[serde(default)]
    pub sessions: Vec<ImportedSession>,
    /// The time played in all, of which `sessions` are the part known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime_mins: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<String>,
}

/// What a game has of a [`PlayHistory`] once written: the sessions added,
/// the ones it had already (left out), and its time played now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryCount {
    pub key: String,
    pub added: usize,
    pub skipped: usize,
    pub playtime_mins: u64,
}

/// Where a picture an extension gives a game (`games.setArt`) comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureSource {
    /// A file inside a grant of the extension, its path checked by the broker.
    File(crate::art_import::PictureFile),
    /// The file named cannot be one (not there, a link, a folder): why.
    Unusable(String),
    /// `null`: the picture this extension gave the game is taken back.
    TakeBack,
}

/// One kind of picture an extension gives a game: `kind` is one of
/// [`crate::art_import::KINDS`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GivenPicture {
    pub kind: String,
    pub source: PictureSource,
}

/// The pictures an extension gives one game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtGift {
    pub key: String,
    pub pictures: Vec<GivenPicture>,
}

/// A picture of an [`ArtGift`] that was left out, and why.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedPicture {
    pub kind: String,
    pub why: String,
}

/// What a game has of an [`ArtGift`] once written: the kinds it now shows the
/// extension's picture for, the ones taken back, and the ones left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtOutcome {
    pub key: String,
    pub set: Vec<String>,
    pub removed: Vec<String>,
    pub skipped: Vec<SkippedPicture>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodStats {
    pub days: u32,
    pub total_minutes: u64,
    pub sessions: u32,
    pub games_played: u32,
    pub top_games: Vec<(String, u64)>,
}

/// One staged mutation inside an `apply_batch` call.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryChange {
    pub game_key: String,
    #[serde(default)]
    pub status: Option<Option<String>>,
    #[serde(default)]
    pub add_categories: Vec<String>,
    #[serde(default)]
    pub remove_categories: Vec<String>,
    #[serde(default)]
    pub favourite: Option<bool>,
    #[serde(default)]
    pub rating: Option<Option<f64>>,
    #[serde(default)]
    pub notes: Option<Option<String>>,
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
    /// Hides the game (`true`) or shows it again (`false`).
    #[serde(default)]
    pub hidden: Option<bool>,
}

/// A smart category an extension creates (`games.createSmartGroup`),
/// checked by the broker: its name is clean and its rule one Heronite reads
/// whole, within [`crate::library_structure`]'s limits.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSmartGroup {
    pub name: String,
    pub rule: heronite_data::smart_groups::Rule,
    pub pinned: bool,
}

/// Specification for adding a local/sideloaded game inside a user-granted handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideloadSpec {
    pub title: String,
    pub exe_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_path: Option<String>,
    pub handle_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationRequest {
    pub title: Option<String>,
    pub message: String,
    #[serde(default)]
    pub tone: Tone,
    /// The one button of the toast, when the script gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<NotificationAction>,
    /// Also a notification of the system's (`system: true`, with
    /// `[permissions.ui] notifications`, within its rate), which the host
    /// shows only while its window is not in front.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system: bool,
}

/// Text a script puts on the clipboard (`ui.copy`), checked by the broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRequest {
    /// Any text, line breaks and tabs included.
    pub text: String,
    /// What it is ("Test line"), for the toast that says it was copied.
    pub label: Option<String>,
}

/// The button of a toast (`ui.notify`'s `action`): a click runs `command`, one
/// of the extension's own `[[contributes.commands]]`, with `args`, as a
/// palette entry runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationAction {
    pub label: String,
    pub command: String,
    #[serde(default)]
    pub args: Value,
}

/// A quick question a script asks the user (`ui.confirm`, `ui.prompt`,
/// `ui.choose`), checked and cleaned by the broker. Heronite draws it as
/// one of its own dialogs, under the extension's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub title: String,
    /// May hold line breaks.
    pub message: Option<String>,
    pub kind: QuestionKind,
}

/// What a [`Question`] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionKind {
    /// Yes or no; `danger` draws the confirm button as a destructive one.
    Confirm { confirm: Option<String>, cancel: Option<String>, danger: bool },
    /// A line of text, starting as `value`.
    Prompt { label: Option<String>, value: String, placeholder: Option<String>, confirm: Option<String>, cancel: Option<String> },
    /// One item of a list.
    Choose { items: Vec<QuestionChoice>, cancel: Option<String> },
}

/// An item `ui.choose` offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionChoice {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

/// What the user answered to a [`Question`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionAnswer {
    /// Cancel, Esc, or the dialog closed.
    Cancelled,
    Confirmed,
    Text(String),
    /// The id of the item chosen.
    Chosen(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GridPolicyPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_asc: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebLoginRequest {
    pub login_id: String,
    pub start_url: String,
    pub done_url: String,
    pub session_for: String,
}

/// A folder or file the script asks the user to choose (`files.pick`, a
/// HUI picker): the pick it is granted under, and what the dialog offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickRequest {
    pub pick_id: String,
    pub kind: crate::manifest::PickKind,
    #[serde(default)]
    pub filters: Vec<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub grant_parent: bool,
}

/// Where to save a file the script exports (`files.saveAs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveAsRequest {
    pub suggested_name: String,
    #[serde(default)]
    pub filters: Vec<String>,
    #[serde(default)]
    pub title: Option<String>,
}

/// A run-time question for an optional permission (`[permissions.optional]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    pub key: String,
    pub title: String,
    pub risk: crate::permissions::RiskLevel,
}

/// What the computer is (`system.hardware`): what Settings → About shows, for
/// an extension that compares it with what a game asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareInfo {
    pub os: OsInfo,
    pub cpu: CpuInfo,
    pub memory_bytes: u64,
    pub gpus: Vec<GpuInfo>,
}

/// The operating system of [`HardwareInfo`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsInfo {
    pub family: String,
    /// "Arch Linux", "Windows 11 Pro 24H2".
    pub name: String,
    /// The kernel's release on Linux ("6.17.1-arch1-1"), the build on
    /// Windows ("build 26100.4061"); empty when unknown.
    pub version: String,
}

/// The processor of [`HardwareInfo`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfo {
    pub name: String,
    pub threads: u32,
}

/// A graphics card of [`HardwareInfo`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub vendor: String,
    pub name: String,
    /// Its own memory in bytes, when the driver tells it; `None` otherwise.
    pub vram_bytes: Option<u64>,
}

/// One of the user's emulators (`emulators.list`): what a store extension
/// needs to name it in an `emulator` launch, never where it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmulatorInfo {
    pub id: String,
    pub name: String,
    /// The catalog's emulator it is (`retroarch`, `pcsx2`, `custom`).
    pub definition_id: String,
    pub profiles: Vec<EmulatorProfileInfo>,
}

/// A profile of [`EmulatorInfo`]: one system the emulator runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmulatorProfileInfo {
    pub id: String,
    pub name: String,
    /// One of the app's platform ids (`nintendo_snes`); `None` when the profile names none.
    pub platform_id: Option<String>,
    pub platform_name: Option<String>,
    /// The file extensions it opens, lowercase, without the dot.
    pub extensions: Vec<String>,
}

/// Whether the app shows its desktop window or console mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppMode {
    #[default]
    Desktop,
    Console,
}

/// Whether the app's theme is drawn dark or light now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    Dark,
    Light,
}

/// What an extension may know of the app (`app.info`): nothing in it names
/// the user or the computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    /// Heronite's version ("2.3.0").
    pub version: String,
    /// The interface language as the i18n crate names it ("en", "pt-BR").
    pub language: String,
    pub mode: AppMode,
    pub scheme: ColorScheme,
    /// `linux` or `windows`.
    pub os: String,
    /// The page on screen on the desktop, by its route name (`collection`,
    /// `stats`, `ext:<id>/<page>`); `None` in console mode.
    #[serde(default)]
    pub route: Option<String>,
}

/// Domain bridge between `heronite-ext` and the host application (`app`).
pub trait LibraryHost: Send + Sync {
    // -- Read --
    fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String>;
    fn query_games(&self, query: &GameQuery) -> Result<Vec<GameRecord>, String>;
    fn list_statuses(&self) -> Result<Vec<NamedItem>, String>;
    fn list_categories(&self) -> Result<Vec<NamedItem>, String>;
    fn list_smart_groups(&self) -> Result<Vec<NamedItem>, String>;
    fn game_sessions(&self, key: &str) -> Result<Vec<SessionRecord>, String>;
    /// Read an enabled list, or the default list when no source is requested.
    fn game_achievements(&self, key: &str, source: Option<&str>) -> Result<Vec<AchievementRecord>, String>;
    fn stats_period(&self, days: u32) -> Result<PeriodStats, String>;
    fn cover_path(&self, key: &str) -> Result<Option<PathBuf>, String>;
    /// Whether the hidden games are locked now (behind a PIN not typed this
    /// run): `library.read.hidden` then reads none of them, as if it were not
    /// granted. The library itself still has them, flagged hidden.
    fn hidden_locked(&self) -> bool {
        false
    }
    /// Whether the library marks game `key` hidden (a game it does not know
    /// is not): what [`Self::get_game`] says, which a host may answer
    /// without building the whole record.
    fn is_hidden(&self, key: &str) -> bool {
        self.get_game(key).ok().flatten().is_some_and(|g| g.hidden)
    }
    fn find_games_by_path(&self, path: &Path) -> Result<Vec<String>, String> {
        let _ = path;
        Ok(Vec::new())
    }
    fn launch_command(&self, key: &str) -> Result<(), String>;
    fn stop_command(&self, key: &str) -> Result<(), String>;
    /// Starts what Install on game `key`'s page starts (its install dialog,
    /// the download queue, the store's client, or the message that it cannot
    /// be installed), as `ext_id` asks: the user decides there. `Ok` once it
    /// was handed to the interface, not when the install ends.
    fn install_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        let _ = (ext_id, key);
        Err("install_game unavailable".into())
    }
    /// Starts what Uninstall in game `key`'s menu starts (Heronite's own
    /// confirmation, which the user confirms or cancels), as `ext_id` asks.
    fn uninstall_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        let _ = (ext_id, key);
        Err("uninstall_game unavailable".into())
    }
    /// The keys of the games running now, as `game.started` and
    /// `game.stopped` told them.
    fn running_games(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn hardware(&self) -> Result<Option<HardwareInfo>, String> {
        Ok(None)
    }
    /// The download queue now, every game of it with its title (the broker
    /// makes what each extension is told of it).
    fn downloads(&self) -> Result<crate::downloads::DownloadQueue, String> {
        Err("downloads unavailable".into())
    }
    /// Pauses the download queue for this run only, as `ext_id` asks (a
    /// restart never finds it paused by an extension). `false`, and nothing
    /// done, when nothing runs or waits, or it is paused already.
    fn pause_downloads(&self, ext_id: &str) -> Result<bool, String> {
        let _ = ext_id;
        Err("pause_downloads unavailable".into())
    }
    /// Resumes the download queue `ext_id` paused itself. `false`, and
    /// nothing done, when it is not paused, or paused by the user, a lost
    /// connection or another extension.
    fn resume_downloads(&self, ext_id: &str) -> Result<bool, String> {
        let _ = ext_id;
        Err("resume_downloads unavailable".into())
    }
    /// The emulators the user has (found installed or added by hand), with their profiles.
    fn list_emulators(&self) -> Result<Vec<EmulatorInfo>, String> {
        Ok(Vec::new())
    }
    /// The keys of the games selected in the Collection now: the
    /// multi-selection when there is one, else the focused game (none when
    /// nothing is selected). Games the library does not have are left out.
    fn selected_games(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// The app's version, language, mode, colour scheme, system and page.
    fn app_info(&self) -> Result<AppInfo, String> {
        Err("app_info unavailable".into())
    }

    // -- Write (staged batch with cause = "ext:<id>" + UndoEntry returned) --
    fn apply_batch(&self, ext_id: &str, label: &str, changes: Vec<LibraryChange>) -> Result<UndoEntry, String>;
    fn undo_batch(&self, ext_id: &str, entry: &UndoEntry) -> Result<(), String>;
    fn add_local_game(&self, ext_id: &str, spec: SideloadSpec) -> Result<String, String>;
    fn sync_store_games(&self, ext_id: &str, store: &str, games: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String>;
    fn remove_owned_games(&self, ext_id: &str, keys: Vec<String>) -> Result<usize, String>;
    /// Gives each game of `games` the achievements `ext_id` imports for it
    /// (in place of what it imported there before), as one change the user
    /// can undo (`label` names it). Refused whole, before anything is
    /// written, when another extension imported a game's achievements.
    fn set_achievements(&self, ext_id: &str, label: &str, games: Vec<AchievementImport>) -> Result<(UndoEntry, Vec<ImportCount>), String> {
        let _ = (ext_id, label, games);
        Err("set_achievements unavailable".into())
    }
    /// Changes achievements of the set `ext_id` imported for game `key`
    /// (`updates` name only ids of it), refused whole when the set is another
    /// extension's or there is none. An achievement it unlocks is announced
    /// as Heronite's own while the game runs and the set is the one the game
    /// shows, each only when `may_announce` allows one more; else it is
    /// recorded without a notice.
    fn update_achievements(
        &self,
        ext_id: &str,
        key: &str,
        updates: Vec<AchievementUpdate>,
        may_announce: &mut dyn FnMut() -> bool,
    ) -> Result<UnlockCount, String> {
        let _ = (ext_id, key, updates, may_announce);
        Err("update_achievements unavailable".into())
    }
    /// Adds to each game of `games` the play history `ext_id` brings for it,
    /// as one change the user can undo (`label` names it): its sessions go to
    /// the game's journal marked as this call's (the ones it has already are
    /// left out), its time played and last play only move forwards, the day
    /// it was added only backwards. Refused whole, before anything is
    /// written, when a game would hold more sessions than Heronite keeps.
    fn add_sessions(&self, ext_id: &str, label: &str, games: Vec<PlayHistory>) -> Result<(UndoEntry, Vec<HistoryCount>), String> {
        let _ = (ext_id, label, games);
        Err("add_sessions unavailable".into())
    }
    /// Gives each game of `games` the pictures `ext_id` brings for it, copied
    /// into Heronite's own art store, as one change the user can undo
    /// (`label` names it): in place of the pictures Heronite found on its
    /// own, never of one the user chose (or another extension gave), which
    /// is left out with why, as is a file that is not a picture it shows.
    fn set_art(&self, ext_id: &str, label: &str, games: Vec<ArtGift>) -> Result<(UndoEntry, Vec<ArtOutcome>), String> {
        let _ = (ext_id, label, games);
        Err("set_art unavailable".into())
    }

    // -- The library's structure (each change one entry the user can undo, `label` naming it) --

    /// Creates the empty category `name` (checked by the broker); refused
    /// when the category editor would refuse it, or one has that name
    /// whatever its case. Gives the name as written.
    fn create_category(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, String), String> {
        let _ = (ext_id, label, name);
        Err("create_category unavailable".into())
    }
    /// Renames category `from` to `to`, as the category editor renames it
    /// (its games, the smart categories' rules and the saved views follow);
    /// refused when another category has the name `to` whatever its case.
    fn rename_category(&self, ext_id: &str, label: &str, from: &str, to: &str) -> Result<(UndoEntry, String), String> {
        let _ = (ext_id, label, from, to);
        Err("rename_category unavailable".into())
    }
    /// Deletes category `name` (its games stay in the library); `None` when
    /// there is no such category.
    fn delete_category(&self, ext_id: &str, label: &str, name: &str) -> Result<Option<UndoEntry>, String> {
        let _ = (ext_id, label, name);
        Err("delete_category unavailable".into())
    }
    /// Creates a smart category, marked as `ext_id`'s; gives its id.
    fn create_smart_group(&self, ext_id: &str, label: &str, group: NewSmartGroup) -> Result<(UndoEntry, String), String> {
        let _ = (ext_id, label, group);
        Err("create_smart_group unavailable".into())
    }
    /// Deletes the smart category `id` that `ext_id` created; `None` when
    /// there is none with that id (the user deleted it), refused for one
    /// `ext_id` did not create.
    fn delete_smart_group(&self, ext_id: &str, label: &str, id: &str) -> Result<Option<UndoEntry>, String> {
        let _ = (ext_id, label, id);
        Err("delete_smart_group unavailable".into())
    }
    /// Adds a status named `name` to the user's statuses, as Manage statuses
    /// adds one; refused when one has that name whatever its case.
    fn create_status(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, NamedItem), String> {
        let _ = (ext_id, label, name);
        Err("create_status unavailable".into())
    }

    // -- App Actions --
    /// Opens Heronite's own "Remove from Collection" for game `key`, which the
    /// user confirms or cancels; refused, with the reason, for a game it
    /// cannot remove.
    fn remove_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        let _ = (ext_id, key);
        Err("remove_game unavailable".into())
    }
    fn open_metadata_editor(&self, key: &str) -> Result<(), String>;
    fn open_covers(&self, key: &str) -> Result<(), String>;
    fn open_game_settings(&self, key: &str) -> Result<(), String>;
    fn fetch_metadata(&self, key: &str) -> Result<(), String>;
    fn notify(&self, ext_id: &str, req: NotificationRequest) -> Result<(), String>;
    fn navigate(&self, route: &str) -> Result<(), String>;
    fn desktop_view(&self) -> Result<Option<crate::desktop::DesktopView>, String> {
        Ok(None)
    }
    fn set_view(&self, _ext_id: &str, _patch: crate::desktop::ViewPatch) -> Result<(), String> {
        Err("desktop not available".into())
    }
    fn run_action(&self, _ext_id: &str, _action: heronite_package::desktop_action::DesktopAction) -> Result<(), String> {
        Err("desktop not available".into())
    }
    fn set_grid_policy(&self, ext_id: &str, patch: GridPolicyPatch) -> Result<(), String>;
    fn start_web_login(&self, ext_id: &str, req: WebLoginRequest) -> Result<(), String>;

    // -- Interface asked by a script (default: unavailable) --

    fn open_surface(&self, ext_id: &str, surface: &str, props: Value) -> Result<(), String> {
        let _ = (ext_id, surface, props);
        Err("open_surface unavailable".into())
    }
    fn open_url(&self, ext_id: &str, url: &str) -> Result<(), String> {
        let _ = (ext_id, url);
        Err("open_url unavailable".into())
    }
    fn pick_path(&self, ext_id: &str, req: PickRequest) -> Result<Option<PathBuf>, String> {
        let _ = (ext_id, req);
        Err("pick_path unavailable".into())
    }
    fn save_as(&self, ext_id: &str, req: SaveAsRequest) -> Result<Option<PathBuf>, String> {
        let _ = (ext_id, req);
        Err("save_as unavailable".into())
    }
    fn request_permission(&self, ext_id: &str, req: PermissionRequest) -> Result<bool, String> {
        let _ = (ext_id, req);
        Ok(false)
    }
    /// Shows `question` and waits for the user's answer.
    fn ask_user(&self, ext_id: &str, question: Question) -> Result<QuestionAnswer, String> {
        let _ = (ext_id, question);
        Err("ask_user unavailable".into())
    }
    /// `ext_id`'s process goes away: every call of it that waits for the
    /// user ([`Self::ask_user`], [`Self::pick_path`], [`Self::save_as`],
    /// [`Self::request_permission`], an install it opened) returns now, as
    /// if the user had closed what it showed.
    fn dismiss_user_waits(&self, ext_id: &str) {
        let _ = ext_id;
    }
    /// Puts `req.text` on the system's clipboard and says so in a toast.
    fn copy_text(&self, ext_id: &str, req: CopyRequest) -> Result<(), String> {
        let _ = (ext_id, req);
        Err("copy_text unavailable".into())
    }
}

/// Default empty [`LibraryHost`] returning empty reads and refusing writes/actions.
#[derive(Debug, Default)]
pub struct NoopLibraryHost;

impl LibraryHost for NoopLibraryHost {
    fn get_game(&self, _: &str) -> Result<Option<GameRecord>, String> {
        Ok(None)
    }
    fn query_games(&self, _: &GameQuery) -> Result<Vec<GameRecord>, String> {
        Ok(Vec::new())
    }
    fn list_statuses(&self) -> Result<Vec<NamedItem>, String> {
        Ok(Vec::new())
    }
    fn list_categories(&self) -> Result<Vec<NamedItem>, String> {
        Ok(Vec::new())
    }
    fn list_smart_groups(&self) -> Result<Vec<NamedItem>, String> {
        Ok(Vec::new())
    }
    fn game_sessions(&self, _: &str) -> Result<Vec<SessionRecord>, String> {
        Ok(Vec::new())
    }
    fn game_achievements(&self, _: &str, _: Option<&str>) -> Result<Vec<AchievementRecord>, String> {
        Ok(Vec::new())
    }
    fn stats_period(&self, days: u32) -> Result<PeriodStats, String> {
        Ok(PeriodStats { days, ..Default::default() })
    }
    fn cover_path(&self, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn launch_command(&self, _: &str) -> Result<(), String> {
        Err("launch_command unavailable".into())
    }
    fn stop_command(&self, _: &str) -> Result<(), String> {
        Err("stop_command unavailable".into())
    }
    fn apply_batch(&self, _: &str, _: &str, _: Vec<LibraryChange>) -> Result<UndoEntry, String> {
        Err("apply_batch unavailable".into())
    }
    fn undo_batch(&self, _: &str, _: &UndoEntry) -> Result<(), String> {
        Err("undo_batch unavailable".into())
    }
    fn add_local_game(&self, _: &str, _: SideloadSpec) -> Result<String, String> {
        Err("add_local_game unavailable".into())
    }
    fn sync_store_games(&self, _: &str, _: &str, _: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
        Err("sync_store_games unavailable".into())
    }
    fn remove_owned_games(&self, _: &str, _: Vec<String>) -> Result<usize, String> {
        Err("remove_owned_games unavailable".into())
    }
    fn open_metadata_editor(&self, _: &str) -> Result<(), String> {
        Err("open_metadata_editor unavailable".into())
    }
    fn open_covers(&self, _: &str) -> Result<(), String> {
        Err("open_covers unavailable".into())
    }
    fn open_game_settings(&self, _: &str) -> Result<(), String> {
        Err("open_game_settings unavailable".into())
    }
    fn fetch_metadata(&self, _: &str) -> Result<(), String> {
        Err("fetch_metadata unavailable".into())
    }
    fn notify(&self, _: &str, _: NotificationRequest) -> Result<(), String> {
        Ok(())
    }
    fn navigate(&self, _: &str) -> Result<(), String> {
        Err("navigate unavailable".into())
    }
    fn set_grid_policy(&self, _: &str, _: GridPolicyPatch) -> Result<(), String> {
        Err("set_grid_policy unavailable".into())
    }
    fn start_web_login(&self, _: &str, _: WebLoginRequest) -> Result<(), String> {
        Err("start_web_login unavailable".into())
    }
}
