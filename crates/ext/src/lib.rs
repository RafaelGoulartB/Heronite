//! General extensions (`extension.toml`, `api = 1`): what they are, what
//! they may do, where they are installed, where they come from, the processes
//! they run in, and the brokers that answer every host call.

pub mod achievement_import;
pub mod art_import;
pub mod broker;
pub mod data_store;
pub mod desktop;
pub mod devtools;
pub mod downloads;
mod error;
pub mod events;
#[cfg(test)]
mod fixtures;
pub mod fs_broker;
pub mod hui;
pub mod index;
pub mod keybinding;
pub mod library_host;
pub mod library_structure;
pub mod library_views;
pub mod lists;
pub mod manager;
pub mod manifest;
pub mod moments;
pub mod net_broker;
pub mod ops;
pub mod package;
pub mod permissions;
pub mod play_history;
pub mod schema;
pub mod search;
pub mod storage;
pub mod store;
pub mod store_download;
pub mod store_pc;
pub mod store_sync;
pub mod supervisor;
pub mod synced;
pub mod translations;

pub use broker::{ExtRunner, ExtRuntimeContext, RuntimeBroker};
pub use data_store::{DataBatch, ExtCardBadge, ExtDataStore, ExtSnapshot};
pub use error::ExtError;
pub use events::{EventBus, EventCause, ExtEvent, Scheduler};
pub use fs_broker::{
    ConfinedFsBroker, FsEntry, FsEntryKind, FsStat, GestureGuard, ListOptions, MovePhase, MoveProgress, ProgramCandidate, UserGesture,
};
pub use hui::{
    parse_hui_frame, parse_hui_surface, parse_hui_update, validate_effects, HuiEffect, HuiFrame, HuiNode, HuiSurface, HuiUpdate,
    HUI_VERSION,
};
pub use index::{Index, IndexEntry};
pub use library_host::{
    AppInfo, AppMode, ColorScheme, GameQuery, GameRecord, LibraryChange, LibraryHost, NoopLibraryHost, PermissionRequest, PickRequest,
    SaveAsRequest, SideloadSpec,
};
pub use manager::{BeforeLaunch, ExtManager, SyncedValues};
pub use manifest::{Manifest, API_VERSION, MANIFEST_FILE};
pub use net_broker::{
    CallBudget, CookieJarStore, HttpMethod, HttpRequest, HttpResponse, LocalHttpBroker, LocalHttpError, MemorySecretBackend,
    OsSecretBackend, PublicHttpBroker, RedirectMode, SecretBackend, StoredCookie, UreqListFetcher,
};
pub use package::{asset_path, AssetKind, ExtPackage};
pub use permissions::{GrantStore, GrantedPick, HandleId, PermissionDiff, PermissionItem, RiskLevel};
pub use storage::{ExtKvStore, ExtSettingsStore, FieldDelta, SecretRegistry, UndoEntry, UndoJournal};
pub use store::{ExtStore, InstallOrigin, InstallRecord, Kept};
pub use store_sync::{
    ext_store_app_name, DownloadAuth, InstallPlan, NotPlayable, RemovedStoreGames, StoreCover, StoreGameEntry, StoreLaunchKind,
    StoreSyncReport,
};
pub use supervisor::{
    next_invocation, ActivityStats, ExtStatus, ExtensionSupervisor, FailureKind, FailureNote, HostBroker, InvokeOptions, LaunchSpec,
    SupervisorConfig,
};

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_ext;
#[cfg(test)]
#[path = "../tests/game_fields.rs"]
mod game_fields;
