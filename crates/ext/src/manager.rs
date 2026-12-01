//! Top-level [`ExtManager`] coordinating installed extensions, runtime grants,
//! the process supervisor, published snapshots, event delivery, background
//! scheduling, and the [`RuntimeBroker`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use heronite_package::revocation::RevokedEntry;
use parking_lot::RwLock;
use serde_json::Value;

use crate::broker::RuntimeBroker;
use crate::data_store::{ExtDataStore, ExtSnapshot};
use crate::events::{EventBus, ExtEvent, Scheduler};
use crate::fs_broker::{GestureGuard, DEFAULT_GESTURE_TTL};
use crate::library_host::LibraryHost;
use crate::manifest::Manifest;
use crate::net_broker::{CookieJarStore, OsSecretBackend, SecretBackend};
use crate::permissions::GrantStore;
use crate::storage::{ExtSettingsStore, UndoEntry};
use crate::store::{ExtStore, Installed};
use crate::supervisor::{ExtensionSupervisor, InvokeOptions, LaunchSpec, SupervisorConfig};
use crate::ExtError;

/// What the extensions with `launch.hook` / `launch.veto` answered before a
/// game starts ([`ExtManager::before_launch`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BeforeLaunch {
    /// The first veto: the extension's id and its reason (one line, scrubbed).
    /// Only an extension with `launch.veto` (approved) can cancel.
    pub cancelled: Option<(String, String)>,
    /// Environment variables to add to the game's process (`launch.hook`),
    /// already checked: names `[A-Z_][A-Z0-9_]*`, values one line, never a
    /// variable the launcher owns (`PATH`, `LD_PRELOAD`, `WINE*`...).
    pub env: BTreeMap<String, String>,
    /// Per extension that ran: its id and how it went (`Ok` or the error),
    /// for the activity log.
    pub ran: Vec<(String, Result<(), String>)>,
}

/// Top-level coordinator wiring [`ExtStore`], [`ExtensionSupervisor`],
/// [`ExtDataStore`], [`EventBus`], [`Scheduler`], and [`RuntimeBroker`].
pub struct ExtManager {
    store: ExtStore,
    local_library_ext_dir: PathBuf,
    supervisor: Arc<ExtensionSupervisor>,
    data_store: Arc<ExtDataStore>,
    event_bus: Arc<EventBus>,
    scheduler: Arc<Scheduler>,
    gestures: Arc<GestureGuard>,
    cookies: Arc<CookieJarStore>,
    broker: Arc<RuntimeBroker>,
    manifests: RwLock<BTreeMap<String, Manifest>>,
}

impl ExtManager {
    /// Creates an [`ExtManager`] rooted at `root_dir` using the OS keyring for
    /// secrets and sealed cookies.
    pub fn new(root_dir: impl Into<PathBuf>, supervisor_config: SupervisorConfig, library_host: Arc<dyn LibraryHost>) -> Self {
        Self::with_secrets(root_dir, supervisor_config, library_host, Arc::new(OsSecretBackend))
    }

    /// Creates an [`ExtManager`] with an explicit [`SecretBackend`] (useful in
    /// tests or headless environments).
    pub fn with_secrets(
        root_dir: impl Into<PathBuf>,
        supervisor_config: SupervisorConfig,
        library_host: Arc<dyn LibraryHost>,
        secrets: Arc<dyn SecretBackend>,
    ) -> Self {
        let root_dir = root_dir.into();
        let local_library_ext_dir = root_dir.join("extensions/local");
        Self::with_paths(root_dir, local_library_ext_dir, supervisor_config, library_host, secrets)
    }

    /// Creates an [`ExtManager`] with explicit root and local-library-extension
    /// directories (the latter holds persisted `undo.json` journals).
    pub fn with_paths(
        root_dir: impl Into<PathBuf>,
        local_library_ext_dir: impl Into<PathBuf>,
        supervisor_config: SupervisorConfig,
        library_host: Arc<dyn LibraryHost>,
        secrets: Arc<dyn SecretBackend>,
    ) -> Self {
        let store = ExtStore::new(root_dir);
        let data_store = Arc::new(ExtDataStore::new());
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(Scheduler::new());
        let gestures = Arc::new(GestureGuard::new());
        let cookies = Arc::new(CookieJarStore::new(secrets.clone()));
        let broker = Arc::new(RuntimeBroker::new(data_store.clone(), library_host, gestures.clone(), cookies.clone(), secrets));
        let supervisor = Arc::new(ExtensionSupervisor::new(supervisor_config, broker.clone()));

        let sup_req = Arc::downgrade(&supervisor);
        let sup_err = Arc::downgrade(&supervisor);
        broker.set_activity_recorders(
            move |ext_id, host| {
                if let Some(sup) = sup_req.upgrade() {
                    sup.record_request(ext_id, host);
                }
            },
            move |ext_id, msg| {
                if let Some(sup) = sup_err.upgrade() {
                    sup.record_error(ext_id, msg);
                }
            },
        );

        Self {
            store,
            local_library_ext_dir: local_library_ext_dir.into(),
            supervisor,
            data_store,
            event_bus,
            scheduler,
            gestures,
            cookies,
            broker,
            manifests: RwLock::new(BTreeMap::new()),
        }
    }

    pub fn store(&self) -> &ExtStore {
        &self.store
    }

    pub fn supervisor(&self) -> &ExtensionSupervisor {
        &self.supervisor
    }

    pub fn data_store(&self) -> &Arc<ExtDataStore> {
        &self.data_store
    }

    pub fn event_bus(&self) -> &Arc<EventBus> {
        &self.event_bus
    }

    pub fn scheduler(&self) -> &Arc<Scheduler> {
        &self.scheduler
    }

    pub fn gesture_guard(&self) -> &Arc<GestureGuard> {
        &self.gestures
    }

    pub fn cookies(&self) -> &Arc<CookieJarStore> {
        &self.cookies
    }

    pub fn broker(&self) -> &Arc<RuntimeBroker> {
        &self.broker
    }

    /// Cheap `Arc` clone of the latest published [`ExtSnapshot`] for UI rendering.
    pub fn snapshot(&self) -> Arc<ExtSnapshot> {
        self.data_store.snapshot()
    }

    /// Recovers interrupted installs and registers all enabled installed
    /// extensions into the broker, data store, scheduler, and supervisor.
    pub fn load_installed(&self, revoked: &[RevokedEntry]) -> Vec<(String, Result<(), ExtError>)> {
        self.store.recover();
        let mut results = Vec::new();
        for (id, loaded) in self.store.list(revoked) {
            match loaded {
                Ok(inst) if inst.record.enabled && inst.record.stopped_reason.is_none() => {
                    results.push((id, self.register_installed(&inst)));
                }
                Ok(_) => results.push((id, Ok(()))),
                Err(e) => results.push((id, Err(e))),
            }
        }
        results
    }

    /// Registers one already-installed extension across all subsystems.
    pub fn register_installed(&self, installed: &Installed) -> Result<(), ExtError> {
        let manifest = installed.package.manifest.clone();
        let data_dir = self.store.ensure_data_dir(&manifest.id)?;
        let spec = LaunchSpec::from_package(&installed.package);

        self.broker.register_extension(manifest.clone(), data_dir, &self.local_library_ext_dir)?;
        if let Some(bg) = manifest.permissions.background {
            self.scheduler.register(&manifest.id, bg, Instant::now());
        } else {
            self.scheduler.unregister(&manifest.id);
        }
        self.manifests.write().insert(manifest.id.clone(), manifest);
        self.supervisor.register(spec);
        Ok(())
    }

    /// Unregisters and stops an extension across all subsystems.
    pub fn unregister(&self, ext_id: &str) {
        self.supervisor.unregister(ext_id);
        self.scheduler.unregister(ext_id);
        self.broker.unregister_extension(ext_id);
        self.manifests.write().remove(ext_id);
    }

    /// Returns the [`GrantStore`] for a registered extension.
    pub fn grants(&self, ext_id: &str) -> Option<Arc<GrantStore>> {
        self.broker.context(ext_id).map(|c| c.grants.clone())
    }

    /// Returns the [`ExtSettingsStore`] for a registered extension.
    pub fn settings(&self, ext_id: &str) -> Option<Arc<ExtSettingsStore>> {
        self.broker.context(ext_id).map(|c| c.settings.clone())
    }

    /// Invokes an exported handler of `ext_id` without a user-gesture token.
    pub fn invoke(&self, ext_id: &str, handler: &str, args: Value, opts: InvokeOptions) -> Result<Value, ExtError> {
        self.supervisor.invoke(ext_id, handler, args, opts)
    }

    /// Invokes an exported handler of `ext_id` with a fresh, host-minted
    /// user-gesture token (cleared automatically when the call completes).
    pub fn invoke_with_gesture(&self, ext_id: &str, handler: &str, args: Value, opts: InvokeOptions) -> Result<Value, ExtError> {
        let _token = self.gestures.mint(ext_id, DEFAULT_GESTURE_TTL);
        let res = self.supervisor.invoke(ext_id, handler, args, opts);
        self.gestures.clear(ext_id);
        res
    }

    /// Queues an event on the coalescing [`EventBus`].
    pub fn emit_event(&self, event: ExtEvent) {
        if let ExtEvent::GameStarted { .. } = &event {
            self.scheduler.set_game_running(true);
        } else if let ExtEvent::GameStopped { .. } = &event {
            self.scheduler.set_game_running(false);
        }
        self.event_bus.push(event);
    }

    /// Drains queued events and delivers each to eligible registered extensions.
    pub fn flush_events(&self) -> Vec<(String, Result<(), ExtError>)> {
        let events = self.event_bus.drain();
        let manifests: Vec<Manifest> = self.manifests.read().values().cloned().collect();
        let mut outcomes = Vec::new();
        for ev in events {
            let name = ev.name();
            let payload = ev.payload();
            for m in &manifests {
                if ev.should_deliver_to(m) {
                    let res = self.supervisor.event(&m.id, name, payload.clone(), InvokeOptions::event());
                    outcomes.push((m.id.clone(), res));
                }
            }
        }
        outcomes
    }

    /// Runs background `backgroundTick` handlers for all extensions currently due.
    pub fn tick_scheduler(&self, now: Instant) -> Vec<(String, Result<Value, ExtError>)> {
        let due = self.scheduler.due_at(now);
        let mut outcomes = Vec::new();
        for ext_id in due {
            let res = self.supervisor.invoke(&ext_id, "backgroundTick", Value::Null, InvokeOptions::job());
            outcomes.push((ext_id, res));
        }
        outcomes
    }

    /// Asks every registered extension with `launch.hook` or `launch.veto`
    /// about the game `game_key` about to start (`onBeforeLaunch`), each within
    /// a short budget; blocking (a worker thread's). A slow or failing
    /// extension never blocks the launch: it is skipped and noted in `ran`.
    pub fn before_launch(&self, game_key: &str) -> BeforeLaunch {
        // Implemented by the extension crate's launch hook work package.
        let _ = game_key;
        BeforeLaunch::default()
    }

    /// Undoes the most recent library batch mutation persisted for `ext_id`.
    pub fn undo_last_batch(&self, ext_id: &str) -> Result<Option<UndoEntry>, ExtError> {
        self.broker.undo_last_batch(ext_id)
    }

    pub fn local_library_ext_dir(&self) -> &Path {
        &self.local_library_ext_dir
    }
}
