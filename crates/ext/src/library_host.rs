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
///
/// [`crate::broker::RuntimeBroker`] redacts sensitive fields according to the
/// extension's declared `[permissions.library] read` scopes before serializing
/// the record to guest JS.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameRecord {
    pub key: String,
    pub app_name: String,
    pub store: String,
    pub title: String,
    /// The game's Steam app id: its own (a Steam game, or one joined to its
    /// Steam copy), else the one its metadata matched (a game from another
    /// store that is also on Steam). Kept by every projection.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<f32>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub installed: bool,
    /// Requires `LibraryReadScope::Playtime`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime_mins: Option<u64>,
    /// Requires `LibraryReadScope::Activity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<String>,
    /// Requires `LibraryReadScope::Notes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Requires `LibraryReadScope::Paths`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<String>,
    /// Requires `LibraryReadScope::Art`.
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
    pub id: String,
    pub name: String,
    pub unlocked: bool,
    pub unlocked_at: Option<String>,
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
    pub rating: Option<Option<f32>>,
    #[serde(default)]
    pub notes: Option<Option<String>>,
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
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
    /// Fixed grid column count (the app clamps it to `2..=16`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<u8>,
    /// `"tight"`, `"normal"` or `"loose"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<String>,
    /// `"reflow"` or `"overlay"`.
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
    /// A `[permissions.files] pick` id.
    pub pick_id: String,
    pub kind: crate::manifest::PickKind,
    /// File extensions offered (`zip`, lowercase, no dot); empty: any.
    #[serde(default)]
    pub filters: Vec<String>,
    /// The dialog's title (one line, already scrubbed).
    #[serde(default)]
    pub title: Option<String>,
    /// Choosing the file grants the folder it is in (`grant = "parent"`):
    /// the dialog says so, whatever `title` the script gave.
    #[serde(default)]
    pub grant_parent: bool,
}

/// Where to save a file the script exports (`files.saveAs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveAsRequest {
    /// The name offered (a file name, no folder).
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
    /// The permission key (`network.hosts.api.example.org`, `files.pick.source`...).
    pub key: String,
    /// What it allows, in plain words (from `permissions::summary`).
    pub title: String,
    pub risk: crate::permissions::RiskLevel,
}

/// What the computer is (`system.hardware`): what Settings → About shows, for
/// an extension that compares it with what a game asks for. Nothing in it
/// names the user: no user or computer name, no serial number, no address.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareInfo {
    pub os: OsInfo,
    pub cpu: CpuInfo,
    /// The memory the system can use, in bytes (a little less than what is
    /// installed: the firmware and integrated graphics keep a part); 0 when
    /// unknown.
    pub memory_bytes: u64,
    /// The graphics cards, integrated ones included, in the system's order.
    pub gpus: Vec<GpuInfo>,
}

/// The operating system of [`HardwareInfo`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsInfo {
    /// `linux`, `windows` or `macos`.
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
    /// As its maker words it ("AMD Ryzen 7 5800X 8-Core Processor"); empty
    /// when unknown.
    pub name: String,
    /// The threads it runs at once (logical processors).
    pub threads: u32,
}

/// A graphics card of [`HardwareInfo`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    /// "NVIDIA", "AMD", "Intel".
    pub vendor: String,
    /// The model without the maker ("GeForce RTX 4070", "Radeon RX 6800 XT").
    pub name: String,
    /// Its own memory in bytes, when the driver tells it; `None` otherwise.
    pub vram_bytes: Option<u64>,
}

/// Domain bridge between `heronite-ext` and the host application (`app`).
///
/// Every method is called from a broker worker thread, never the UI thread;
/// the ones that ask the user something (`pick_path`, `save_as`,
/// `request_permission`) block until the user answers (or the host gives up)
/// and must not be called while holding locks the UI needs.
pub trait LibraryHost: Send + Sync {
    // -- Read --
    fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String>;
    fn query_games(&self, query: &GameQuery) -> Result<Vec<GameRecord>, String>;
    fn list_statuses(&self) -> Result<Vec<NamedItem>, String>;
    fn list_categories(&self) -> Result<Vec<NamedItem>, String>;
    fn list_smart_groups(&self) -> Result<Vec<NamedItem>, String>;
    fn game_sessions(&self, key: &str) -> Result<Vec<SessionRecord>, String>;
    fn game_achievements(&self, key: &str) -> Result<Vec<AchievementRecord>, String>;
    fn stats_period(&self, days: u32) -> Result<PeriodStats, String>;
    fn cover_path(&self, key: &str) -> Result<Option<PathBuf>, String>;
    /// Keys of the games whose executable or install folder is `path` or
    /// inside it (`games.findByPath`; hidden ones included, the broker
    /// filters them). `path` is absolute and already confined to a handle.
    fn find_games_by_path(&self, path: &Path) -> Result<Vec<String>, String> {
        let _ = path;
        Ok(Vec::new())
    }
    fn launch_command(&self, key: &str) -> Result<(), String>;
    fn stop_command(&self, key: &str) -> Result<(), String>;
    /// What this computer is (`system.hardware`); `None` when the host
    /// cannot tell.
    fn hardware(&self) -> Result<Option<HardwareInfo>, String> {
        Ok(None)
    }

    // -- Write (staged batch with cause = "ext:<id>" + UndoEntry returned) --
    fn apply_batch(&self, ext_id: &str, label: &str, changes: Vec<LibraryChange>) -> Result<UndoEntry, String>;
    fn undo_batch(&self, ext_id: &str, entry: &UndoEntry) -> Result<(), String>;
    fn add_local_game(&self, ext_id: &str, spec: SideloadSpec) -> Result<String, String>;
    fn sync_store_games(&self, ext_id: &str, store: &str, games: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String>;
    fn remove_owned_games(&self, ext_id: &str, keys: Vec<String>) -> Result<usize, String>;

    // -- App Actions --
    fn open_metadata_editor(&self, key: &str) -> Result<(), String>;
    fn open_covers(&self, key: &str) -> Result<(), String>;
    fn open_game_settings(&self, key: &str) -> Result<(), String>;
    fn fetch_metadata(&self, key: &str) -> Result<(), String>;
    fn notify(&self, ext_id: &str, req: NotificationRequest) -> Result<(), String>;
    fn navigate(&self, route: &str) -> Result<(), String>;
    fn set_grid_policy(&self, ext_id: &str, patch: GridPolicyPatch) -> Result<(), String>;
    fn start_web_login(&self, ext_id: &str, req: WebLoginRequest) -> Result<(), String>;

    // -- Interface asked by a script (default: unavailable) --

    /// Opens the extension's HUI surface `surface` with `props` (`ui.openSurface`).
    fn open_surface(&self, ext_id: &str, surface: &str, props: Value) -> Result<(), String> {
        let _ = (ext_id, surface, props);
        Err("open_surface unavailable".into())
    }
    /// Opens an `https` address in the user's browser (`auth.openBrowser`,
    /// the OAuth flow; its answer comes back as a `heronite://ext/<id>/...` URI).
    fn open_url(&self, ext_id: &str, url: &str) -> Result<(), String> {
        let _ = (ext_id, url);
        Err("open_url unavailable".into())
    }
    /// Asks the user for a folder or file; `None` when they cancel.
    fn pick_path(&self, ext_id: &str, req: PickRequest) -> Result<Option<PathBuf>, String> {
        let _ = (ext_id, req);
        Err("pick_path unavailable".into())
    }
    /// Asks the user where to save a file; `None` when they cancel.
    fn save_as(&self, ext_id: &str, req: SaveAsRequest) -> Result<Option<PathBuf>, String> {
        let _ = (ext_id, req);
        Err("save_as unavailable".into())
    }
    /// Asks the user to allow an optional permission now; `Ok(true)` when allowed.
    fn request_permission(&self, ext_id: &str, req: PermissionRequest) -> Result<bool, String> {
        let _ = (ext_id, req);
        Ok(false)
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
    fn game_achievements(&self, _: &str) -> Result<Vec<AchievementRecord>, String> {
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
