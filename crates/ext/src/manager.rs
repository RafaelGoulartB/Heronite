//! Top-level [`ExtManager`] coordinating installed extensions, runtime grants,
//! the process supervisor, published snapshots, event delivery, background
//! scheduling, and the [`RuntimeBroker`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use heronite_package::revocation::RevokedEntry;
use parking_lot::RwLock;
use serde_json::Value;

use crate::broker::{read_active, RuntimeBroker};
use crate::data_store::{ExtDataStore, ExtSnapshot};
use crate::events::{EventBus, ExtEvent, Scheduler};
use crate::fs_broker::{GestureGuard, MoveProgress, DEFAULT_GESTURE_TTL};
use crate::library_host::LibraryHost;
use crate::manifest::{DataScope, LibraryReadScope, Manifest};
use crate::net_broker::{CookieJarStore, OsSecretBackend, SecretBackend};
use crate::package;
use crate::permissions::{GrantStore, HandleId};
use crate::storage::{ExtSettingsStore, SecretRegistry, UndoEntry};
use crate::store::{ExtStore, Installed};
use crate::supervisor::{next_invocation, ExtensionSupervisor, InvokeOptions, LaunchSpec, SupervisorConfig};
use crate::ExtError;

/// What one extension may take to answer `onBeforeLaunch`.
pub const BEFORE_LAUNCH_EACH: Duration = Duration::from_secs(3);
/// What all of them may take together.
pub const BEFORE_LAUNCH_TOTAL: Duration = Duration::from_secs(6);
/// The handler `launch.hook` / `launch.veto` extensions export.
pub const BEFORE_LAUNCH_HANDLER: &str = "onBeforeLaunch";
/// The most environment variables one extension may add to a launch.
pub const MAX_LAUNCH_ENV: usize = 32;
/// The longest an environment variable's value may be.
pub const MAX_ENV_VALUE: usize = 1024;
/// The longest reason a veto may give.
pub const MAX_VETO_REASON: usize = 200;

/// Names of environment variables only the launcher sets (exactly, or by
/// prefix, see [`env_name_allowed`]).
const OWNED_ENV: &[&str] = &["PATH", "HOME", "USER", "LOGNAME", "SHELL", "DISPLAY", "WAYLAND_DISPLAY", "LD_PRELOAD", "LD_LIBRARY_PATH"];
const OWNED_ENV_PREFIXES: &[&str] = &["WINE", "PROTON", "STEAM", "DXVK", "VKD3D", "XDG_", "LD_", "DYLD_"];

/// Whether an extension with `launch.hook` may set environment variable
/// `name`: `[A-Z_][A-Z0-9_]{0,63}`, and not one the launcher owns (`PATH`,
/// `LD_*`, `WINE*`, `PROTON*`, `STEAM*`, `DXVK*`, `VKD3D*`, `HOME`, `USER`,
/// `DISPLAY`, `WAYLAND_DISPLAY`, `XDG_*`).
pub fn env_name_allowed(name: &str) -> bool {
    let mut bytes = name.bytes();
    let shape = bytes.next().is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
        && name.len() <= 64
        && bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    shape && !OWNED_ENV.contains(&name) && !OWNED_ENV_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// The environment variables of an `onBeforeLaunch` answer's `env` that may
/// be set: allowed names ([`env_name_allowed`]), string values on one line of
/// at most [`MAX_ENV_VALUE`] characters, at most [`MAX_LAUNCH_ENV`] of them.
pub fn filter_env(raw: &Value) -> BTreeMap<String, String> {
    let Some(map) = raw.as_object() else { return BTreeMap::new() };
    let mut out = BTreeMap::new();
    for (name, value) in map {
        let Some(value) = value.as_str() else { continue };
        let one_line = !value.chars().any(|c| c == '\n' || c == '\r' || c == '\0');
        if env_name_allowed(name) && one_line && value.chars().count() <= MAX_ENV_VALUE && out.len() < MAX_LAUNCH_ENV {
            out.insert(name.clone(), value.to_owned());
        } else {
            log::warn!("extensions: a launch environment variable was refused ({})", crate::manifest::shown(name));
        }
    }
    out
}

/// The extension data this computer syncs ([`ExtManager::synced_values`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncedValues {
    pub global: BTreeMap<String, Value>,
    pub per_game: BTreeMap<String, BTreeMap<String, Value>>,
}

/// What of `[permissions.background]` runs: each part declared and, when
/// optional, approved (`background` for `every`, `background.playing` for
/// `playing`, which also needs `launch.observe` as it names the games).
fn background_allowed(m: &Manifest, grants: &GrantStore) -> Option<crate::manifest::BackgroundPermission> {
    let mut bg = m.permissions.background?;
    let approved = |key: &str| !m.permissions.covers_optional(key) || grants.is_optional_approved(key);
    if !approved("background") {
        bg.every = None;
    }
    bg.while_playing = bg.while_playing && bg.every.is_some() && approved("background.while_playing");
    if !approved("background.playing") || !approved("launch.observe") {
        bg.playing = None;
    }
    (bg.every.is_some() || bg.playing.is_some()).then_some(bg)
}

/// What `backgroundTick` is given while a game runs: `playing` the games
/// running now that the extension may see.
pub fn playing_tick_payload(playing: &[String]) -> Value {
    serde_json::json!({ "reason": "playing", "playing": playing })
}

/// What the extensions with `launch.hook` / `launch.veto` answered before a
/// game starts ([`ExtManager::before_launch`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BeforeLaunch {
    pub cancelled: Option<(String, String)>,
    /// Environment variables to add to the game's process (`launch.hook`),
    /// already checked: names `[A-Z_][A-Z0-9_]*`, values one line, never a
    /// variable the launcher owns (`PATH`, `LD_PRELOAD`, `WINE*`...).
    pub env: BTreeMap<String, String>,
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
    secrets: Arc<dyn SecretBackend>,
    dev: RwLock<BTreeMap<String, PathBuf>>,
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
        let broker = Arc::new(RuntimeBroker::new(data_store.clone(), library_host, gestures.clone(), cookies.clone(), secrets.clone()));
        let max_failures = supervisor_config.max_failures;
        let supervisor = Arc::new(ExtensionSupervisor::new(supervisor_config, broker.clone()));

        // The circuit breaker lasts: failures and the stop are written to the
        // install record, so a stopped extension stays stopped after a
        // restart until the user enables it again (`ExtStore::set_enabled`).
        let failing = store.clone();
        supervisor.set_failure_hook(move |id, note| {
            let saved = failing.record_failure(id, &note.reason, max_failures).and_then(|_| {
                if note.stopped {
                    failing.record_stopped(id, &note.reason)
                } else {
                    Ok(())
                }
            });
            if let Err(e) = saved {
                // A development extension (no record) has nothing to keep.
                log::debug!("extensions: {id}: the failure was not recorded: {e}");
            }
        });
        let healed = store.clone();
        supervisor.set_success_hook(move |id| {
            let _ = healed.record_success(id);
        });

        let runner: Arc<dyn crate::broker::ExtRunner> = supervisor.clone();
        broker.set_runner(Arc::downgrade(&runner));
        drop(runner);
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
            secrets,
            dev: RwLock::new(BTreeMap::new()),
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
        self.register_listed(&self.store.list(revoked))
    }

    /// Registers the enabled extensions of `listed` (what [`ExtStore::list`]
    /// read, after [`ExtStore::recover`]), so a caller that also shows them
    /// reads each package once.
    pub fn register_listed(&self, listed: &[(String, Result<Installed, ExtError>)]) -> Vec<(String, Result<(), ExtError>)> {
        let mut results = Vec::new();
        for (id, loaded) in listed {
            // A folder being worked on (`register_dev`) wins over the installed copy.
            if self.is_dev(id) {
                continue;
            }
            match loaded {
                Ok(inst) if inst.record.enabled && inst.record.stopped_reason.is_none() => {
                    results.push((id.clone(), self.register_installed(inst)));
                }
                Ok(_) => results.push((id.clone(), Ok(()))),
                Err(e) => results.push((id.clone(), Err(e.clone()))),
            }
        }
        results
    }

    /// Registers one already-installed extension across all subsystems.
    pub fn register_installed(&self, installed: &Installed) -> Result<(), ExtError> {
        let id = installed.package.manifest.id.clone();
        self.register_package(&installed.package, Some(self.store.packages_dir().join(&id)))?;
        // What failed before the last restart still counts towards the limit.
        self.supervisor.seed_failures(&id, installed.record.failures_in_a_row);
        Ok(())
    }

    fn register_package(&self, pkg: &package::ExtPackage, package_dir: Option<PathBuf>) -> Result<(), ExtError> {
        let manifest = pkg.manifest.clone();
        let data_dir = self.store.ensure_data_dir(&manifest.id)?;
        let spec = LaunchSpec::from_package(pkg);

        self.broker.register_extension_in(manifest.clone(), data_dir, &self.local_library_ext_dir, package_dir)?;
        self.manifests.write().insert(manifest.id.clone(), manifest.clone());
        self.schedule(&manifest.id);
        self.supervisor.register(spec);
        Ok(())
    }

    /// Puts `ext_id` on the background schedule when its manifest asks for one
    /// and the user allows it (an optional `background` is not run before
    /// they approve it, [`Self::approve_optional`]); off it otherwise.
    fn schedule(&self, ext_id: &str) {
        let (Some(manifest), Some(grants)) = (self.manifests.read().get(ext_id).cloned(), self.grants(ext_id)) else {
            self.scheduler.unregister(ext_id);
            return;
        };
        match background_allowed(&manifest, &grants) {
            Some(bg) => self.scheduler.register(ext_id, bg, Instant::now()),
            None => self.scheduler.unregister(ext_id),
        }
    }

    /// Registers the unpacked extension in `dir` for development, as if
    /// installed: its manifest and files read like an install does
    /// ([`package::read`]), nothing written to the installed packages and no
    /// install record or digest check.
    pub fn register_dev(&self, dir: &Path) -> Result<Manifest, ExtError> {
        let dir = std::fs::canonicalize(dir).map_err(|e| ExtError::Package(format!("{}: {e}", dir.display())))?;
        let pkg = package::read(&dir)?;
        if !pkg.manifest.supports_current_os() {
            return Err(ExtError::Package(format!("{} does not run on this system", pkg.manifest.name)));
        }
        let id = pkg.manifest.id.clone();
        if self.supervisor.is_registered(&id) {
            self.unregister(&id);
        }
        self.register_package(&pkg, Some(dir.clone()))?;
        self.dev.write().insert(id, dir);
        Ok(pkg.manifest)
    }

    /// Reads the folder of development extension `id` again and registers
    /// what it holds now; the old process is stopped.
    pub fn reload_dev(&self, id: &str) -> Result<Manifest, ExtError> {
        let dir = self.dev.read().get(id).cloned().ok_or_else(|| ExtError::NotInstalled(id.to_owned()))?;
        let pkg = package::read(&dir)?;
        if pkg.manifest.id != id {
            return Err(ExtError::Package(format!("the folder now holds extension {}, not {id}", pkg.manifest.id)));
        }
        self.unregister(id);
        self.register_package(&pkg, Some(dir.clone()))?;
        self.dev.write().insert(id.to_owned(), dir);
        Ok(pkg.manifest)
    }

    /// The file a `video` (or other media) node of registered extension
    /// `ext_id` names: `ext-asset:<name>` in its package's `assets/`, or
    /// `handle:<id>` a file the user granted it.
    pub fn media_path(&self, ext_id: &str, src: &str) -> Option<PathBuf> {
        let ctx = self.broker.context(ext_id)?;
        if let Some(name) = src.strip_prefix("ext-asset:") {
            return package::asset_path(ctx.package_dir.as_deref()?, name);
        }
        let handle = src.strip_prefix("handle:")?;
        let grant = ctx.grants.handle(&crate::permissions::HandleId(handle.to_owned()))?;
        (grant.kind == crate::manifest::PickKind::File && grant.path.is_file()).then_some(grant.path)
    }

    /// Whether a registered extension asks to read the hidden games
    /// (`library.read.hidden`): only then does it need them in the library.
    pub fn any_reads_hidden(&self) -> bool {
        self.manifests.read().values().any(|m| m.permissions.library.read.contains(&LibraryReadScope::Hidden))
    }

    /// The manifest of registered extension `id`.
    pub fn manifest(&self, id: &str) -> Option<Manifest> {
        self.manifests.read().get(id).cloned()
    }

    /// Whether `id` was registered from a folder for development
    /// ([`Self::register_dev`]).
    pub fn is_dev(&self, id: &str) -> bool {
        self.dev.read().contains_key(id)
    }

    /// The development extensions and their folders.
    pub fn dev_extensions(&self) -> Vec<(String, PathBuf)> {
        self.dev.read().iter().map(|(id, dir)| (id.clone(), dir.clone())).collect()
    }

    /// Unregisters and stops an extension across all subsystems.
    pub fn unregister(&self, ext_id: &str) {
        self.supervisor.unregister(ext_id);
        self.scheduler.unregister(ext_id);
        self.broker.unregister_extension(ext_id);
        self.manifests.write().remove(ext_id);
        self.dev.write().remove(ext_id);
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
    /// user-gesture token.
    pub fn invoke_with_gesture(&self, ext_id: &str, handler: &str, args: Value, opts: InvokeOptions) -> Result<Value, ExtError> {
        let invocation = next_invocation();
        let _token = self.gestures.mint_for(ext_id, invocation, DEFAULT_GESTURE_TTL);
        let res = self.supervisor.invoke_as(ext_id, handler, args, opts, invocation);
        self.gestures.clear_for(ext_id, invocation);
        res
    }

    /// Moves a folder between `ext_id`'s picked handles for a `moveDir`
    /// effect of a turn the user caused (the app keeps the others out), as
    /// [`crate::ConfinedFsBroker::move_dir_with_progress`] does.
    #[allow(clippy::too_many_arguments)]
    pub fn move_dir_for_user(
        &self,
        ext_id: &str,
        src_handle: &str,
        src_rel: &str,
        dest_handle: &str,
        dest_name: &str,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(MoveProgress),
    ) -> Result<String, ExtError> {
        let ctx = self.broker.context(ext_id).ok_or_else(|| ExtError::NotInstalled(ext_id.to_owned()))?;
        let invocation = next_invocation();
        let token = self.gestures.mint_for(ext_id, invocation, DEFAULT_GESTURE_TTL);
        let (src, dest) = (HandleId(src_handle.to_owned()), HandleId(dest_handle.to_owned()));
        let res = ctx.fs.move_dir_with_progress(&src, src_rel, &dest, dest_name, Some(&token), cancel, progress);
        self.gestures.clear_for(ext_id, invocation);
        res
    }

    /// The user approved optional permission `key` of `ext_id` (from its
    /// Permissions tab, or a dialog the app showed): kept, and, for
    /// `background`, the extension goes on the schedule now.
    pub fn approve_optional(&self, ext_id: &str, key: &str) -> Result<(), ExtError> {
        let manifest = self.manifests.read().get(ext_id).cloned().ok_or_else(|| ExtError::NotInstalled(ext_id.to_owned()))?;
        let grants = self.grants(ext_id).ok_or_else(|| ExtError::NotInstalled(ext_id.to_owned()))?;
        grants.approve_optional(&manifest, key)?;
        // `playing` also needs `launch.observe`.
        if key.starts_with("background") || key == "launch.observe" {
            self.schedule(ext_id);
        }
        Ok(())
    }

    /// Takes back one grant of `ext_id` ([`crate::permissions::GrantEntry::id`].
    pub fn revoke_grant(&self, ext_id: &str, grant_id: &str) -> Result<bool, ExtError> {
        let grants = self.grants(ext_id).ok_or_else(|| ExtError::NotInstalled(ext_id.to_owned()))?;
        let revoked = grants.revoke(grant_id)?;
        if revoked && (grant_id.starts_with("optional:background") || grant_id == "optional:launch.observe") {
            self.schedule(ext_id);
        }
        Ok(revoked)
    }

    /// Queues an event on the coalescing [`EventBus`].
    pub fn emit_event(&self, event: ExtEvent) {
        match &event {
            ExtEvent::GameStarted { key } => self.scheduler.game_started(key, Instant::now()),
            ExtEvent::GameStopped { key, .. } => self.scheduler.game_stopped(key),
            _ => {}
        }
        self.event_bus.push(event);
    }

    /// Whether extension `m` may be told `ev`: what its manifest and the
    /// approvals say ([`ExtEvent::should_deliver_to`]; an optional read of
    /// games must be approved), and the games it may not see (hidden ones
    /// without `library.read.hidden`) left out, and another extension's page
    /// named only as one ([`ExtEvent::seen_by`]). `None`: not at all.
    fn event_for(&self, ev: &ExtEvent, m: &Manifest) -> Option<ExtEvent> {
        if !ev.should_deliver_to(m) {
            return None;
        }
        if matches!(ev, ExtEvent::ViewChanged(_))
            && m.permissions.covers_optional("ui.desktop")
            && !self.grants(&m.id)?.is_optional_approved("ui.desktop")
        {
            return None;
        }
        if let ExtEvent::DownloadsChanged(change) = ev {
            let grants = self.grants(&m.id)?;
            if m.permissions.covers_optional("downloads.observe") && !grants.is_optional_approved("downloads.observe") {
                return None;
            }
            let titles = read_active(m, &grants, LibraryReadScope::Games);
            let reads_hidden = self.broker.reads_hidden(m, &grants);
            return Some(ExtEvent::DownloadsChanged(change.seen_by(titles, &|key| !reads_hidden && self.broker.is_hidden(key))));
        }
        if !ev.carries_games() {
            return Some(ev.seen_by(&m.id));
        }
        let grants = self.grants(&m.id)?;
        let launch = matches!(ev, ExtEvent::GameStarted { .. } | ExtEvent::GameStopped { .. } | ExtEvent::SessionRecorded { .. });
        if !launch && !read_active(m, &grants, LibraryReadScope::Games) {
            return None;
        }
        if launch && m.permissions.covers_optional("launch.observe") && !grants.is_optional_approved("launch.observe") {
            return None;
        }
        if self.broker.reads_hidden(m, &grants) || ev.game_keys().is_empty() {
            return Some(ev.clone());
        }
        ev.visible_to(&|key| !self.broker.is_hidden(key))
    }

    /// Drains queued events and delivers each to eligible registered extensions.
    pub fn flush_events(&self) -> Vec<(String, Result<(), ExtError>)> {
        let events = self.event_bus.drain();
        let manifests: Vec<Manifest> = self.manifests.read().values().cloned().collect();
        let mut outcomes = Vec::new();
        for ev in events {
            for m in &manifests {
                if let Some(ev) = self.event_for(&ev, m) {
                    let res = self.supervisor.event(&m.id, ev.name(), ev.payload(), InvokeOptions::event());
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
            // The user may have taken the permission back since it was scheduled.
            let allowed = self
                .manifests
                .read()
                .get(&ext_id)
                .zip(self.grants(&ext_id))
                .is_some_and(|(m, g)| background_allowed(m, &g).is_some_and(|b| b.every.is_some()));
            if !allowed {
                self.schedule(&ext_id);
                continue;
            }
            let res = self.supervisor.invoke(&ext_id, "backgroundTick", Value::Null, InvokeOptions::job());
            outcomes.push((ext_id, res));
        }
        outcomes
    }

    /// The extensions whose `backgroundTick` is due at `now` while a game
    /// runs ([`Scheduler::due_playing_at`]), each with the games it is told
    /// of: those running that it may see (hidden ones only with
    /// `library.read.hidden`, as `launch.running` gives them). One that may
    /// see none of them is not called this time.
    pub fn due_playing(&self, now: Instant) -> Vec<(String, Vec<String>)> {
        let due = self.scheduler.due_playing_at(now);
        if due.is_empty() {
            return Vec::new();
        }
        let running = self.scheduler.running_keys();
        let mut out = Vec::new();
        for ext_id in due {
            let seen = self.manifests.read().get(&ext_id).cloned().zip(self.grants(&ext_id)).and_then(|(m, g)| {
                // The user may have taken the permission back since it was scheduled.
                background_allowed(&m, &g)?.playing?;
                let reads_hidden = self.broker.reads_hidden(&m, &g);
                let seen: Vec<String> = running.iter().filter(|k| reads_hidden || !self.broker.is_hidden(k)).cloned().collect();
                (!seen.is_empty()).then_some(seen)
            });
            match seen {
                Some(seen) => out.push((ext_id, seen)),
                None => self.scheduler.playing_done(&ext_id),
            }
        }
        out
    }

    /// Calls the `backgroundTick` of each extension due while a game runs
    /// ([`Self::due_playing`]), each on a thread of its own so a slow one
    /// holds no other back; gives the ones called. A tick has the limits of
    /// a scheduled one, and the next is skipped while it runs.
    pub fn tick_playing(&self, now: Instant) -> Vec<String> {
        let mut started = Vec::new();
        for (ext_id, playing) in self.due_playing(now) {
            let (supervisor, scheduler, id) = (self.supervisor.clone(), self.scheduler.clone(), ext_id.clone());
            let spawned = std::thread::Builder::new().name(format!("ext-{ext_id}-playing")).spawn(move || {
                if let Err(e) = supervisor.invoke(&id, "backgroundTick", playing_tick_payload(&playing), InvokeOptions::job()) {
                    log::info!("extension {id}: background run while playing: {e}");
                }
                scheduler.playing_done(&id);
            });
            match spawned {
                Ok(_) => started.push(ext_id),
                Err(e) => {
                    log::warn!("extension {ext_id}: the run while playing could not start: {e}");
                    self.scheduler.playing_done(&ext_id);
                }
            }
        }
        started
    }

    /// Asks every registered extension with `launch.hook` or `launch.veto`
    /// (approved, when optional) about the game `game_key` about to start.
    pub fn before_launch(&self, game_key: &str) -> BeforeLaunch {
        // Each asked extension with what of its answer counts: `env` with an
        // active hook, `cancel` with an active veto.
        let mut asked: Vec<(Manifest, bool, bool)> = Vec::new();
        for (id, m) in self.manifests.read().iter() {
            let Some(grants) = self.grants(id) else { continue };
            let active = |key: &str, declared: bool| declared && (!m.permissions.covers_optional(key) || grants.is_optional_approved(key));
            let (hook, veto) = (active("launch.hook", m.permissions.launch.hook), active("launch.veto", m.permissions.launch.veto));
            if hook || veto {
                asked.push((m.clone(), hook, veto));
            }
        }
        let mut out = BeforeLaunch::default();
        let (tx, rx) = mpsc::channel::<(String, Result<Value, ExtError>)>();
        let mut waiting: BTreeSet<String> = BTreeSet::new();
        for (m, _, _) in &asked {
            let known = self.supervisor.stats(&m.id).map(|s| s.exports).unwrap_or_default();
            if !known.is_empty() && !known.iter().any(|e| e == BEFORE_LAUNCH_HANDLER) {
                continue; // started, and has no such handler
            }
            let payload = serde_json::json!({ "game": self.broker.game_for(&m.id, game_key), "key": game_key });
            let (supervisor, id, tx) = (self.supervisor.clone(), m.id.clone(), tx.clone());
            let spawned = std::thread::Builder::new().name(format!("ext-{id}-before-launch")).spawn(move || {
                let opts = InvokeOptions::new(Duration::from_millis(500), BEFORE_LAUNCH_EACH);
                let res = supervisor.invoke(&id, BEFORE_LAUNCH_HANDLER, payload, opts);
                let _ = tx.send((id, res));
            });
            match spawned {
                Ok(_) => {
                    waiting.insert(m.id.clone());
                }
                Err(e) => out.ran.push((m.id.clone(), Err(format!("could not ask it: {e}")))),
            }
        }
        drop(tx);
        let deadline = Instant::now() + BEFORE_LAUNCH_TOTAL;
        let mut answers: BTreeMap<String, Result<Value, ExtError>> = BTreeMap::new();
        while !waiting.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok((id, res)) => {
                    waiting.remove(&id);
                    answers.insert(id, res);
                }
                Err(_) => break,
            }
        }
        for id in waiting {
            out.ran.push((id, Err(format!("it did not answer within {} s", BEFORE_LAUNCH_TOTAL.as_secs()))));
        }
        // In the order of their ids, so the first veto and the env are the same each time.
        for (m, hook, veto) in &asked {
            let (hook, veto) = (*hook, *veto);
            let Some(answer) = answers.remove(&m.id) else { continue };
            match answer {
                Ok(value) => {
                    if veto && value.get("cancel").and_then(Value::as_bool) == Some(true) && out.cancelled.is_none() {
                        let reason = value.get("reason").and_then(Value::as_str).unwrap_or("");
                        let reason = heronite_package::net::scrub(&heronite_package::id::one_line(reason));
                        let reason: String = reason.chars().take(MAX_VETO_REASON).collect();
                        let reason = if reason.trim().is_empty() { "cancelled by the extension".to_owned() } else { reason };
                        out.cancelled = Some((m.id.clone(), reason));
                    }
                    if hook {
                        for (name, v) in filter_env(value.get("env").unwrap_or(&Value::Null)) {
                            out.env.entry(name).or_insert(v);
                        }
                    }
                    out.ran.push((m.id.clone(), Ok(())));
                }
                Err(e) => out.ran.push((m.id.clone(), Err(e.to_string()))),
            }
        }
        out
    }

    /// Deletes everything private an extension kept, for good, without its
    /// package having to load: every keyring secret (the ones its settings
    /// declare, read leniently from the installed package or the registered
    /// manifest when there is one, and every one it wrote with
    /// `ctx.secrets.set`, from its registry), the sealed cookie jars, and its
    /// data folder (settings, storage, grants, synced values, caches) and
    /// undo journal. It is unregistered first (its process stops).
    pub fn forget_private(&self, id: &str) -> Result<(), ExtError> {
        if !heronite_package::id::valid_id(id) {
            return Err(ExtError::NotInstalled(crate::manifest::shown(id)));
        }
        let manifest =
            self.manifests.read().get(id).cloned().or_else(|| self.store.read_installed_manifest(id)).or_else(|| self.dev_manifest(id));
        self.unregister(id);
        let mut problems = Vec::new();
        let data_dir = self.store.data_dir(id)?;

        let settings = ExtSettingsStore::open(id, &data_dir, self.secrets.clone());
        let schema = manifest.as_ref().map(|m| m.settings.clone()).unwrap_or_default();
        if let Err(e) = settings.delete_all_secrets(&schema) {
            problems.push(e.to_string());
        }
        let registry = SecretRegistry::open(&data_dir);
        let mut sessions: BTreeSet<String> = registry.sessions().into_iter().collect();
        sessions.extend(["default".to_owned(), "local".to_owned()]);
        sessions.extend(manifest.iter().flat_map(|m| m.permissions.auth.web_login.iter().map(|w| w.id.clone())));
        for session in sessions {
            if let Err(e) = self.cookies.clear_session(id, &session) {
                problems.push(format!("cookies of {session}: {e}"));
            }
        }
        if data_dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&data_dir) {
                problems.push(format!("{}: {e}", data_dir.display()));
            }
        }
        let undo_dir = self.local_library_ext_dir.join(id);
        if undo_dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&undo_dir) {
                problems.push(format!("{}: {e}", undo_dir.display()));
            }
        }
        self.store.delete_kept(id);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(ExtError::Store(problems.join("; ")))
        }
    }

    fn dev_manifest(&self, id: &str) -> Option<Manifest> {
        let dir = self.dev.read().get(id).cloned()?;
        package::read(&dir).ok().map(|p| p.manifest)
    }

    /// What this computer has under `[[data]]` keys with `sync = true`, for
    /// `heronite-sync` to send: keys as `ext:<id>/<key>`.
    pub fn synced_values(&self) -> SyncedValues {
        let snapshot = self.data_store.snapshot();
        let mut out = SyncedValues::default();
        for (id, m) in self.manifests.read().iter() {
            for d in m.data.iter().filter(|d| d.sync) {
                let full = format!("ext:{id}/{}", d.key);
                match d.scope {
                    DataScope::Global => {
                        if let Some(v) = snapshot.get_global(id, &d.key) {
                            out.global.insert(full, v.clone());
                        }
                    }
                    DataScope::Game => {
                        let dotted = format!("{id}.{}", d.key);
                        for ((game, key), v) in snapshot.game.iter() {
                            if *key == dotted {
                                out.per_game.entry(game.clone()).or_default().insert(full.clone(), v.clone());
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Takes in what `heronite-sync` brought for extension keys.
    pub fn apply_synced(&self, global: &[(String, Value)], per_game: &[(String, String, Value)]) -> usize {
        let split = |full: &str| -> Option<(String, String)> {
            let rest = full.strip_prefix("ext:")?;
            let (id, key) = rest.split_once('/')?;
            (!id.is_empty() && !key.is_empty()).then(|| (id.to_owned(), key.to_owned()))
        };
        let mut taken = 0;
        for (full, value) in global {
            if let Some((id, key)) = split(full) {
                taken += usize::from(self.broker.apply_synced_value(&id, None, &key, value.clone()));
            }
        }
        for (game, full, value) in per_game {
            if let Some((id, key)) = split(full) {
                taken += usize::from(self.broker.apply_synced_value(&id, Some(game), &key, value.clone()));
            }
        }
        taken
    }

    /// Undoes the most recent library batch mutation persisted for `ext_id`.
    pub fn undo_last_batch(&self, ext_id: &str) -> Result<Option<UndoEntry>, ExtError> {
        self.broker.undo_last_batch(ext_id)
    }

    pub fn local_library_ext_dir(&self) -> &Path {
        &self.local_library_ext_dir
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn launcher_owned_environment_variables_are_refused() {
        for ok in ["MY_FLAG", "_X", "A1", "ENABLE_LAYER", "WINDOW_ID"] {
            assert!(env_name_allowed(ok), "{ok}");
        }
        for bad in [
            "",
            "lower",
            "1ABC",
            "A-B",
            "A B",
            "PATH",
            "HOME",
            "USER",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "LD_AUDIT",
            "WINEPREFIX",
            "WINEDLLOVERRIDES",
            "PROTON_LOG",
            "STEAM_COMPAT_DATA_PATH",
            "DXVK_HUD",
            "VKD3D_CONFIG",
            "XDG_RUNTIME_DIR",
            "DXVK_",
        ] {
            assert!(!env_name_allowed(bad), "{bad}");
        }
        assert!(env_name_allowed(&"A".repeat(64)) && !env_name_allowed(&"A".repeat(65)));
    }

    #[test]
    fn only_clean_environment_variables_are_kept() {
        let raw = json!({
            "MY_FLAG": "1",
            "PATH": "/evil",
            "WINEDEBUG": "-all",
            "MULTI": "a\nb",
            "NUL": "a\0b",
            "NUMBER": 5,
            "LONG": "x".repeat(1025),
            "EDGE": "x".repeat(1024),
            "lower": "no",
        });
        let kept = filter_env(&raw);
        assert_eq!(kept.keys().collect::<Vec<_>>(), ["EDGE", "MY_FLAG"]);
        assert!(filter_env(&json!("not a map")).is_empty() && filter_env(&Value::Null).is_empty());
        let many: serde_json::Map<String, Value> = (0..100).map(|i| (format!("V{i:03}"), json!("x"))).collect();
        assert_eq!(filter_env(&Value::Object(many)).len(), MAX_LAUNCH_ENV);
    }

    use crate::downloads::{DownloadCurrent, DownloadKind, DownloadsChange, QueueState};
    use crate::library_host::*;
    use crate::store_sync::{StoreGameEntry, StoreSyncReport};

    /// A library with one hidden game, `secret`.
    struct OneHidden(NoopLibraryHost);

    impl LibraryHost for OneHidden {
        fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String> {
            Ok((key == "secret").then(|| GameRecord { key: key.into(), hidden: true, ..Default::default() }))
        }
        fn query_games(&self, q: &GameQuery) -> Result<Vec<GameRecord>, String> {
            self.0.query_games(q)
        }
        fn list_statuses(&self) -> Result<Vec<NamedItem>, String> {
            self.0.list_statuses()
        }
        fn list_categories(&self) -> Result<Vec<NamedItem>, String> {
            self.0.list_categories()
        }
        fn list_smart_groups(&self) -> Result<Vec<NamedItem>, String> {
            self.0.list_smart_groups()
        }
        fn game_sessions(&self, k: &str) -> Result<Vec<SessionRecord>, String> {
            self.0.game_sessions(k)
        }
        fn game_achievements(&self, k: &str, source: Option<&str>) -> Result<Vec<AchievementRecord>, String> {
            self.0.game_achievements(k, source)
        }
        fn stats_period(&self, d: u32) -> Result<PeriodStats, String> {
            self.0.stats_period(d)
        }
        fn cover_path(&self, k: &str) -> Result<Option<PathBuf>, String> {
            self.0.cover_path(k)
        }
        fn launch_command(&self, k: &str) -> Result<(), String> {
            self.0.launch_command(k)
        }
        fn stop_command(&self, k: &str) -> Result<(), String> {
            self.0.stop_command(k)
        }
        fn apply_batch(&self, e: &str, l: &str, c: Vec<LibraryChange>) -> Result<UndoEntry, String> {
            self.0.apply_batch(e, l, c)
        }
        fn undo_batch(&self, e: &str, u: &UndoEntry) -> Result<(), String> {
            self.0.undo_batch(e, u)
        }
        fn add_local_game(&self, e: &str, s: SideloadSpec) -> Result<String, String> {
            self.0.add_local_game(e, s)
        }
        fn sync_store_games(&self, e: &str, s: &str, g: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
            self.0.sync_store_games(e, s, g)
        }
        fn remove_owned_games(&self, e: &str, k: Vec<String>) -> Result<usize, String> {
            self.0.remove_owned_games(e, k)
        }
        fn open_metadata_editor(&self, k: &str) -> Result<(), String> {
            self.0.open_metadata_editor(k)
        }
        fn open_covers(&self, k: &str) -> Result<(), String> {
            self.0.open_covers(k)
        }
        fn open_game_settings(&self, k: &str) -> Result<(), String> {
            self.0.open_game_settings(k)
        }
        fn fetch_metadata(&self, k: &str) -> Result<(), String> {
            self.0.fetch_metadata(k)
        }
        fn notify(&self, e: &str, r: NotificationRequest) -> Result<(), String> {
            self.0.notify(e, r)
        }
        fn navigate(&self, r: &str) -> Result<(), String> {
            self.0.navigate(r)
        }
        fn set_grid_policy(&self, e: &str, p: GridPolicyPatch) -> Result<(), String> {
            self.0.set_grid_policy(e, p)
        }
        fn start_web_login(&self, e: &str, r: WebLoginRequest) -> Result<(), String> {
            self.0.start_web_login(e, r)
        }
    }

    /// Registers, as a folder in development, an extension listening for
    /// desktop view and download events with `permissions`.
    fn listening(manager: &ExtManager, dir: &Path, id: &str, permissions: &str) -> Manifest {
        let folder = dir.join(id);
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = format!(
            "api = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[activation]\non = [\"event:downloads.changed\", \"event:view.changed\"]\n{permissions}"
        );
        std::fs::write(folder.join(crate::MANIFEST_FILE), manifest).unwrap();
        std::fs::write(folder.join("main.js"), "export function onEvent() {}\n").unwrap();
        manager.register_dev(&folder).unwrap()
    }

    #[test]
    fn a_view_subscription_tracks_the_live_desktop_grant() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ExtManager::with_secrets(
            dir.path().join("root"),
            SupervisorConfig::new(dir.path().join("no-host")),
            Arc::new(NoopLibraryHost),
            Arc::new(crate::MemorySecretBackend::new()),
        );
        let m = listening(
            &manager,
            dir.path(),
            "optional-desktop",
            "[permissions.ui]\ndesktop = true\n[permissions.optional]\nlist = [\"ui.desktop\"]\n",
        );
        let event = ExtEvent::ViewChanged((&heronite_data::ui_state::UiState::default()).into());
        assert!(manager.event_for(&event, &m).is_none());
        manager.approve_optional(&m.id, "ui.desktop").unwrap();
        assert_eq!(manager.event_for(&event, &m), Some(event.clone()));
        assert!(manager.revoke_grant(&m.id, "optional:ui.desktop").unwrap());
        assert!(manager.event_for(&event, &m).is_none());
    }

    #[test]
    fn each_extension_is_told_of_the_download_queue_what_it_may_see() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ExtManager::with_secrets(
            dir.path().join("root"),
            SupervisorConfig::new(dir.path().join("no-host")),
            Arc::new(OneHidden(NoopLibraryHost)),
            Arc::new(crate::MemorySecretBackend::new()),
        );
        let current = |key: &str| DownloadCurrent {
            key: key.into(),
            kind: DownloadKind::Update,
            title: Some("A title".into()),
            percent: 50.,
            downloaded_bytes: 1,
            speed_bytes: 2,
            eta_secs: None,
        };
        let change = |key: &str| {
            ExtEvent::DownloadsChanged(DownloadsChange {
                state: QueueState::Running,
                current: Some(current(key)),
                queue: vec![key.into(), "shown".into()],
            })
        };
        let told = |m: &Manifest, key: &str| manager.event_for(&change(key), m).map(|e| e.payload());

        let plain = listening(&manager, dir.path(), "plain", "[permissions.downloads]\nobserve = true\n");
        let shown = told(&plain, "shown").expect("observing and listening");
        assert!(shown["current"].get("title").is_none(), "no title without reading games: {shown}");
        assert_eq!(shown["queued"], 2);
        let hidden = told(&plain, "secret").unwrap();
        assert_eq!((hidden["state"].as_str(), hidden["current"].is_null(), hidden["queued"].as_u64()), (Some("running"), true, Some(1)));

        let reader = listening(
            &manager,
            dir.path(),
            "reader",
            "[permissions.library]\nread = [\"games\", \"hidden\"]\n[permissions.downloads]\nobserve = true\n",
        );
        assert_eq!(told(&reader, "secret").unwrap()["current"]["title"], "A title");

        let deaf = listening(&manager, dir.path(), "deaf", "");
        assert!(told(&deaf, "shown").is_none(), "listening is not observing");

        let later = listening(
            &manager,
            dir.path(),
            "later",
            "[permissions.downloads]\nobserve = true\n[permissions.optional]\nlist = [\"downloads.observe\"]\n",
        );
        assert!(told(&later, "shown").is_none(), "an optional observe not approved yet");
        manager.approve_optional("later", "downloads.observe").unwrap();
        assert!(told(&later, "shown").is_some());
    }

    #[test]
    fn a_run_while_playing_names_only_the_running_games_the_extension_may_see() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ExtManager::with_secrets(
            dir.path().join("root"),
            SupervisorConfig::new(dir.path().join("no-host")),
            Arc::new(OneHidden(NoopLibraryHost)),
            Arc::new(crate::MemorySecretBackend::new()),
        );
        let tick = "[permissions.launch]\nobserve = true\n[permissions.background]\nplaying = \"30s\"\n";
        listening(&manager, dir.path(), "plain", tick);
        listening(&manager, dir.path(), "reader", &format!("{tick}[permissions.library]\nread = [\"games\", \"hidden\"]\n"));
        listening(&manager, dir.path(), "later", &format!("{tick}[permissions.optional]\nlist = [\"background.playing\"]\n"));
        let soon = || Instant::now() + Duration::from_secs(31);
        assert!(manager.due_playing(soon()).is_empty(), "no game runs");

        manager.emit_event(ExtEvent::GameStarted { key: "secret".into() });
        assert_eq!(
            manager.due_playing(soon()),
            [("reader".to_owned(), vec!["secret".to_owned()])],
            "a hidden game alone: only for who sees it"
        );
        manager.scheduler().playing_done("reader");

        manager.emit_event(ExtEvent::GameStarted { key: "shown".into() });
        let later = Instant::now() + Duration::from_secs(62);
        let due = manager.due_playing(later);
        assert_eq!(
            due,
            [("plain".to_owned(), vec!["shown".to_owned()]), ("reader".to_owned(), vec!["secret".to_owned(), "shown".to_owned()])]
        );
        assert_eq!(playing_tick_payload(&due[0].1), json!({ "reason": "playing", "playing": ["shown"] }));
        for (id, _) in &due {
            manager.scheduler().playing_done(id);
        }
        manager.approve_optional("later", "background.playing").unwrap();
        let ids: Vec<String> = manager.due_playing(later + Duration::from_secs(31)).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["later", "plain", "reader"], "an optional run once the user allows it");

        manager.emit_event(ExtEvent::GameStopped { key: "secret".into(), duration_secs: 1 });
        manager.emit_event(ExtEvent::GameStopped { key: "shown".into(), duration_secs: 1 });
        assert!(manager.due_playing(later + Duration::from_secs(3600)).is_empty(), "none after the last game stopped");
    }
}
