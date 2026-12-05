//! General extensions (`extension.toml`, `api = 1`): what they are, what
//! they may do, where they are installed, where they come from, the processes
//! they run in, and the brokers that answer every host call. No GPUI: the app
//! calls this from worker threads.
//!
//! - [`manifest`] and [`schema`]: `extension.toml` read strictly
//!   (permissions, contributions, `[[data]]`, `[library]`, Settings
//!   Schema v2).
//! - [`permissions`]: risk levels and plain-words summaries, the
//!   permissions digest, the update gate ([`PermissionDiff`]), the
//!   `heronite:<module>` imports a manifest opens, and the run-time grants
//!   ([`GrantStore`]).
//! - [`package`]: a `.heronite-ext` zip or its folder, checked.
//! - [`store`]: installed packages, their records, kept settings and data
//!   folders.
//! - [`index`] and [`lists`]: `extensions/index.json`, offline copies,
//!   updates and revocations.
//! - [`ops`]: the host operations and the `heronite:<module>` each belongs to.
//! - [`devtools`]: what an extension's author uses (`heronite-rs ext ...`).
//! - [`synced`]: what an extension publishes under `sync = true` keys, kept.
//! - [`supervisor`]: the `heronite-ext-host` processes, the watchdog and
//!   the circuit breaker; host calls go to a [`HostBroker`].
//! - [`net_broker`]: `UreqListFetcher`, `PublicHttpBroker`, `LocalHttpBroker`,
//!   and sealed `CookieJarStore`.
//! - [`fs_broker`]: `ConfinedFsBroker` and `GestureGuard`.
//! - [`storage`]: `ExtKvStore` (SQLite), `ExtSettingsStore`, and `UndoJournal`.
//! - [`hui`]: declarative HUI surface AST and strict off-UI-thread validator.
//! - [`data_store`]: `ExtDataStore` and immutable `ExtSnapshot` publishing.
//! - [`library_host`], [`events`], [`store_sync`], [`broker`], [`manager`]:
//!   domain `LibraryHost` trait, coalescing `EventBus`, `Scheduler`,
//!   store-sync helpers, unified `RuntimeBroker`, and top-level `ExtManager`.

pub mod broker;
pub mod data_store;
pub mod devtools;
mod error;
pub mod events;
#[cfg(test)]
mod fixtures;
pub mod fs_broker;
pub mod hui;
pub mod index;
pub mod library_host;
pub mod lists;
pub mod manager;
pub mod manifest;
pub mod moments;
pub mod net_broker;
pub mod ops;
pub mod package;
pub mod permissions;
pub mod schema;
pub mod storage;
pub mod store;
pub mod store_sync;
pub mod supervisor;
pub mod synced;

pub use broker::{ExtRuntimeContext, RuntimeBroker};
pub use data_store::{ExtCardBadge, ExtDataStore, ExtSnapshot};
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
    GameQuery, GameRecord, LibraryChange, LibraryHost, NoopLibraryHost, PermissionRequest, PickRequest, SaveAsRequest, SideloadSpec,
};
pub use manager::{BeforeLaunch, ExtManager, SyncedValues};
pub use manifest::{Manifest, API_VERSION, MANIFEST_FILE};
pub use net_broker::{
    CallBudget, CookieJarStore, HttpMethod, HttpRequest, HttpResponse, LocalHttpBroker, LocalHttpError, MemorySecretBackend,
    OsSecretBackend, PublicHttpBroker, SecretBackend, StoredCookie, UreqListFetcher,
};
pub use package::{asset_path, AssetKind, ExtPackage};
pub use permissions::{GrantStore, GrantedPick, HandleId, PermissionDiff, PermissionItem, RiskLevel};
pub use storage::{ExtKvStore, ExtSettingsStore, FieldDelta, SecretRegistry, UndoEntry, UndoJournal};
pub use store::{ExtStore, InstallOrigin, InstallRecord, Kept};
pub use store_sync::{ext_store_app_name, InstallPlan, RemovedStoreGames, StoreGameEntry, StoreLaunchKind, StoreSyncReport};
pub use supervisor::{
    next_invocation, ActivityStats, ExtStatus, ExtensionSupervisor, FailureKind, FailureNote, HostBroker, InvokeOptions, LaunchSpec,
    SupervisorConfig,
};
