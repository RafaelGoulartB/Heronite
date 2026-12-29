use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hui::Tone;
use crate::storage::UndoEntry;
use crate::store_sync::{StoreGameEntry, StoreSyncReport};

pub const MAX_QUERY_LIMIT: usize = 500;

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
    /// Stars on a 0..=5 scale with decimals (e.g. 87/100 = 4.35).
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
    /// Stable list identifier (never a file path or extension id).
    pub source: String,
    /// `(current, max)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<(u32, u32)>,
    pub id: String,
    pub name: String,
    pub unlocked: bool,
    pub unlocked_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedAchievement {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub unlocked: bool,
    /// RFC 3339 UTC timestamp; only set when unlocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked_at: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    /// `(current, max)` with `max >= 1` and `current <= max`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<(u32, u32)>,
    /// Percentage `0.0..=100.0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rarity: Option<f32>,
    /// `platinum`, `gold`, `silver`, or `bronze`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<String>,
    /// `progression`, `winCondition`, or `missable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementImport {
    pub key: String,
    pub achievements: Vec<ImportedAchievement>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCount {
    pub key: String,
    pub total: usize,
    pub unlocked: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementUpdate {
    pub id: String,
    /// `Some(false)` is rejected if the achievement is already unlocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked: Option<bool>,
    /// RFC 3339 UTC timestamp; only valid with `unlocked: Some(true)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked_at: Option<String>,
    /// `(current, max)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockCount {
    pub unlocked: usize,
    pub announced: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedSession {
    /// UTC ISO-8601 with milliseconds (`2023-11-04T19:02:00.000Z`).
    pub started_at: String,
    /// `1..=604800` (1 second to 7 days).
    pub duration_secs: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayHistory {
    pub key: String,
    /// Oldest first, non-overlapping.
    #[serde(default)]
    pub sessions: Vec<ImportedSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime_mins: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryCount {
    pub key: String,
    pub added: usize,
    pub skipped: usize,
    pub playtime_mins: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureSource {
    File(crate::art_import::PictureFile),
    Unusable(String),
    /// Removes the picture previously set by this extension.
    TakeBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GivenPicture {
    pub kind: String,
    pub source: PictureSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtGift {
    pub key: String,
    pub pictures: Vec<GivenPicture>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedPicture {
    pub kind: String,
    pub why: String,
}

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
    #[serde(default)]
    pub hidden: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewSmartGroup {
    pub name: String,
    pub rule: heronite_data::smart_groups::Rule,
    pub pinned: bool,
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<NotificationAction>,
    /// Also sends an OS notification when the host window is unfocused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRequest {
    pub text: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationAction {
    pub label: String,
    pub command: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub title: String,
    pub message: Option<String>,
    pub kind: QuestionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionKind {
    Confirm { confirm: Option<String>, cancel: Option<String>, danger: bool },
    Prompt { label: Option<String>, value: String, placeholder: Option<String>, confirm: Option<String>, cancel: Option<String> },
    Choose { items: Vec<QuestionChoice>, cancel: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionChoice {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionAnswer {
    Cancelled,
    Confirmed,
    Text(String),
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveAsRequest {
    pub suggested_name: String,
    #[serde(default)]
    pub filters: Vec<String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    pub key: String,
    pub title: String,
    pub risk: crate::permissions::RiskLevel,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareInfo {
    pub os: OsInfo,
    pub cpu: CpuInfo,
    pub memory_bytes: u64,
    pub gpus: Vec<GpuInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsInfo {
    pub family: String,
    pub name: String,
    /// Kernel release on Linux or OS build on Windows; empty if unknown.
    pub version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfo {
    pub name: String,
    pub threads: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub vendor: String,
    pub name: String,
    /// Dedicated VRAM in bytes; `None` if unavailable.
    pub vram_bytes: Option<u64>,
}

/// One of the user's emulators (`emulators.list`): what a store extension
/// needs to name it in an `emulator` launch, never where it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmulatorInfo {
    pub id: String,
    pub name: String,
    pub definition_id: String,
    pub profiles: Vec<EmulatorProfileInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmulatorProfileInfo {
    pub id: String,
    pub name: String,
    pub platform_id: Option<String>,
    pub platform_name: Option<String>,
    /// Lowercase file extensions without leading dots.
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppMode {
    #[default]
    Desktop,
    Console,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub language: String,
    pub mode: AppMode,
    pub scheme: ColorScheme,
    pub os: String,
    /// Active desktop route (`collection`, `stats`, `ext:<id>/<page>`); `None` in console mode.
    #[serde(default)]
    pub route: Option<String>,
}

/// Domain bridge implemented by `app` so `heronite-ext` stays decoupled from GPUI.
pub trait LibraryHost: Send + Sync {
    fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String>;
    fn query_games(&self, query: &GameQuery) -> Result<Vec<GameRecord>, String>;
    fn list_statuses(&self) -> Result<Vec<NamedItem>, String>;
    fn list_categories(&self) -> Result<Vec<NamedItem>, String>;
    fn list_smart_groups(&self) -> Result<Vec<NamedItem>, String>;
    fn game_sessions(&self, key: &str) -> Result<Vec<SessionRecord>, String>;
    fn game_achievements(&self, key: &str, source: Option<&str>) -> Result<Vec<AchievementRecord>, String>;
    fn stats_period(&self, days: u32) -> Result<PeriodStats, String>;
    fn cover_path(&self, key: &str) -> Result<Option<PathBuf>, String>;
    /// True when hidden games are PIN-locked (blocks `library.read.hidden` access).
    fn hidden_locked(&self) -> bool {
        false
    }
    fn is_hidden(&self, key: &str) -> bool {
        self.get_game(key).ok().flatten().is_some_and(|g| g.hidden)
    }
    fn find_games_by_path(&self, path: &Path) -> Result<Vec<String>, String> {
        let _ = path;
        Ok(Vec::new())
    }
    fn launch_command(&self, key: &str) -> Result<(), String>;
    fn stop_command(&self, key: &str) -> Result<(), String>;
    /// Hands off to the host install flow; returns `Ok` once handed to the UI, not when installation finishes.
    fn install_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        let _ = (ext_id, key);
        Err("install_game unavailable".into())
    }
    fn uninstall_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        let _ = (ext_id, key);
        Err("uninstall_game unavailable".into())
    }
    fn running_games(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn hardware(&self) -> Result<Option<HardwareInfo>, String> {
        Ok(None)
    }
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
    /// Resumes only if `ext_id` itself paused the queue; otherwise returns `false`.
    fn resume_downloads(&self, ext_id: &str) -> Result<bool, String> {
        let _ = ext_id;
        Err("resume_downloads unavailable".into())
    }
    fn list_emulators(&self) -> Result<Vec<EmulatorInfo>, String> {
        Ok(Vec::new())
    }
    fn selected_games(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn app_info(&self) -> Result<AppInfo, String> {
        Err("app_info unavailable".into())
    }

    fn apply_batch(&self, ext_id: &str, label: &str, changes: Vec<LibraryChange>) -> Result<UndoEntry, String>;
    fn undo_batch(&self, ext_id: &str, entry: &UndoEntry) -> Result<(), String>;
    fn add_local_game(&self, ext_id: &str, spec: SideloadSpec) -> Result<String, String>;
    fn sync_store_games(&self, ext_id: &str, store: &str, games: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String>;
    fn remove_owned_games(&self, ext_id: &str, keys: Vec<String>) -> Result<usize, String>;
    /// Replaces `ext_id`'s imported achievements atomically; fails whole if another extension owns a game's set.
    fn set_achievements(&self, ext_id: &str, label: &str, games: Vec<AchievementImport>) -> Result<(UndoEntry, Vec<ImportCount>), String> {
        let _ = (ext_id, label, games);
        Err("set_achievements unavailable".into())
    }
    /// Updates achievements imported by `ext_id`; unlocks are announced only when `may_announce()` allows.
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
    /// Copies extension-provided art into the art store; never overwrites user-chosen or another extension's art.
    fn set_art(&self, ext_id: &str, label: &str, games: Vec<ArtGift>) -> Result<(UndoEntry, Vec<ArtOutcome>), String> {
        let _ = (ext_id, label, games);
        Err("set_art unavailable".into())
    }

    fn create_category(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, String), String> {
        let _ = (ext_id, label, name);
        Err("create_category unavailable".into())
    }
    fn rename_category(&self, ext_id: &str, label: &str, from: &str, to: &str) -> Result<(UndoEntry, String), String> {
        let _ = (ext_id, label, from, to);
        Err("rename_category unavailable".into())
    }
    fn delete_category(&self, ext_id: &str, label: &str, name: &str) -> Result<Option<UndoEntry>, String> {
        let _ = (ext_id, label, name);
        Err("delete_category unavailable".into())
    }
    fn create_smart_group(&self, ext_id: &str, label: &str, group: NewSmartGroup) -> Result<(UndoEntry, String), String> {
        let _ = (ext_id, label, group);
        Err("create_smart_group unavailable".into())
    }
    /// Deletes a smart group created by `ext_id`; returns `Ok(None)` if missing, errors if owned by another.
    fn delete_smart_group(&self, ext_id: &str, label: &str, id: &str) -> Result<Option<UndoEntry>, String> {
        let _ = (ext_id, label, id);
        Err("delete_smart_group unavailable".into())
    }
    fn create_status(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, NamedItem), String> {
        let _ = (ext_id, label, name);
        Err("create_status unavailable".into())
    }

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
    fn ask_user(&self, ext_id: &str, question: Question) -> Result<QuestionAnswer, String> {
        let _ = (ext_id, question);
        Err("ask_user unavailable".into())
    }
    /// Cancels any pending user prompts for `ext_id` when its process exits.
    fn dismiss_user_waits(&self, ext_id: &str) {
        let _ = ext_id;
    }
    fn copy_text(&self, ext_id: &str, req: CopyRequest) -> Result<(), String> {
        let _ = (ext_id, req);
        Err("copy_text unavailable".into())
    }
}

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
