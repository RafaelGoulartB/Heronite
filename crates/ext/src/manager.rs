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

/// The extension data this computer syncs ([`ExtManager::synced_values`]):
/// keys written `ext:<id>/<key>`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncedValues {
    /// Global keys.
    pub global: BTreeMap<String, Value>,
    /// Per game (the Collection's key), then per key.
    pub per_game: BTreeMap<String, BTreeMap<String, Value>>,
}

/// The background schedule `m` may run on: its manifest's, when the user
/// approved it if it is optional; without `while_playing` when that part is
/// optional and not approved. `None`: not scheduled.
fn background_allowed(m: &Manifest, grants: &GrantStore) -> Option<crate::manifest::BackgroundPermission> {
    let mut bg = m.permissions.background?;
    let approved = |key: &str| !m.permissions.covers_optional(key) || grants.is_optional_approved(key);
    if !approved("background") {
        return None;
    }
    bg.while_playing = bg.while_playing && approved("background.while_playing");
    Some(bg)
}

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
    secrets: Arc<dyn SecretBackend>,
    /// Extensions loaded from an unpacked folder (`--ext-dev`), by id.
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
            // A folder being worked on (`register_dev`) wins over the installed copy.
            if self.is_dev(&id) {
                continue;
            }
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
    /// install record or digest check. Its data folder is the normal one for
    /// its id. Replaces an extension of the same id registered before (that
    /// one's process is stopped), installed or not.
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
    /// what it holds now; the old process is stopped. A folder that no longer
    /// reads is an error and leaves the running one as it was.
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
    /// `handle:<id>` a file the user granted it. `None` for anything else,
    /// a folder, or a file that is not there.
    pub fn media_path(&self, ext_id: &str, src: &str) -> Option<PathBuf> {
        let ctx = self.broker.context(ext_id)?;
        if let Some(name) = src.strip_prefix("ext-asset:") {
            return package::asset_path(ctx.package_dir.as_deref()?, name);
        }
        let handle = src.strip_prefix("handle:")?;
        let grant = ctx.grants.handle(&crate::permissions::HandleId(handle.to_owned()))?;
        (grant.kind == crate::manifest::PickKind::File && grant.path.is_file()).then_some(grant.path)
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
    /// user-gesture token. The token belongs to this one invocation: only the
    /// host calls this handler makes (and what its `await`s lead to) see it,
    /// not another request of the extension running at the same time, and it
    /// ends with the call.
    pub fn invoke_with_gesture(&self, ext_id: &str, handler: &str, args: Value, opts: InvokeOptions) -> Result<Value, ExtError> {
        let invocation = next_invocation();
        let _token = self.gestures.mint_for(ext_id, invocation, DEFAULT_GESTURE_TTL);
        let res = self.supervisor.invoke_as(ext_id, handler, args, opts, invocation);
        self.gestures.clear_for(ext_id, invocation);
        res
    }

    /// Moves a folder between `ext_id`'s picked handles for a `moveDir`
    /// effect of a turn the user caused (the app keeps the others out), as
    /// [`crate::ConfinedFsBroker::move_dir_with_progress`] does. It runs
    /// outside any script turn: no time limit, and nothing counted against
    /// the extension. The gesture minted for it belongs to an invocation no
    /// script call has, so it covers this move only.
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
        if key.starts_with("background") {
            self.schedule(ext_id);
        }
        Ok(())
    }

    /// Takes back one grant of `ext_id` ([`crate::permissions::GrantEntry::id`]:
    /// `optional:<key>`, `handle:<id>`...); `false` when there was none. An
    /// optional `background` leaves the schedule.
    pub fn revoke_grant(&self, ext_id: &str, grant_id: &str) -> Result<bool, ExtError> {
        let grants = self.grants(ext_id).ok_or_else(|| ExtError::NotInstalled(ext_id.to_owned()))?;
        let revoked = grants.revoke(grant_id)?;
        if revoked && grant_id.starts_with("optional:background") {
            self.schedule(ext_id);
        }
        Ok(revoked)
    }

    /// Queues an event on the coalescing [`EventBus`].
    pub fn emit_event(&self, event: ExtEvent) {
        match &event {
            ExtEvent::GameStarted { .. } => self.scheduler.game_started(),
            ExtEvent::GameStopped { .. } => self.scheduler.game_stopped(),
            _ => {}
        }
        self.event_bus.push(event);
    }

    /// Whether extension `m` may be told `ev`: what its manifest and the
    /// approvals say ([`ExtEvent::should_deliver_to`]; an optional read of
    /// games must be approved), and the games it may not see (hidden ones
    /// without `library.read.hidden`) left out. `None`: not at all.
    fn event_for(&self, ev: &ExtEvent, m: &Manifest) -> Option<ExtEvent> {
        if !ev.should_deliver_to(m) {
            return None;
        }
        if !ev.carries_games() {
            return Some(ev.clone());
        }
        let grants = self.grants(&m.id)?;
        let launch = matches!(ev, ExtEvent::GameStarted { .. } | ExtEvent::GameStopped { .. } | ExtEvent::SessionRecorded { .. });
        if !launch && !read_active(m, &grants, LibraryReadScope::Games) {
            return None;
        }
        if launch && m.permissions.covers_optional("launch.observe") && !grants.is_optional_approved("launch.observe") {
            return None;
        }
        if read_active(m, &grants, LibraryReadScope::Hidden) || ev.game_keys().is_empty() {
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

    /// Tells one extension what the others were told when the app started:
    /// `startup`, and `library.loaded` when `library_loaded` (the library has
    /// loaded already). For an extension enabled or installed after that, or
    /// reloaded in development. Each event is delivered only if the manifest
    /// listens for it, as in [`Self::flush_events`]; returns what was
    /// delivered, by event name.
    pub fn deliver_startup(&self, ext_id: &str, library_loaded: bool) -> Vec<(&'static str, Result<(), ExtError>)> {
        let Some(m) = self.manifests.read().get(ext_id).cloned() else {
            return vec![("startup", Err(ExtError::NotInstalled(ext_id.to_owned())))];
        };
        let mut events = vec![ExtEvent::Startup];
        if library_loaded {
            events.push(ExtEvent::LibraryLoaded);
        }
        events
            .into_iter()
            .filter_map(|ev| {
                let ev = self.event_for(&ev, &m)?;
                Some((ev.name(), self.supervisor.event(ext_id, ev.name(), ev.payload(), InvokeOptions::event())))
            })
            .collect()
    }

    /// Runs background `backgroundTick` handlers for all extensions currently due.
    pub fn tick_scheduler(&self, now: Instant) -> Vec<(String, Result<Value, ExtError>)> {
        let due = self.scheduler.due_at(now);
        let mut outcomes = Vec::new();
        for ext_id in due {
            // The user may have taken the permission back since it was scheduled.
            let allowed =
                self.manifests.read().get(&ext_id).zip(self.grants(&ext_id)).is_some_and(|(m, g)| background_allowed(m, &g).is_some());
            if !allowed {
                self.schedule(&ext_id);
                continue;
            }
            let res = self.supervisor.invoke(&ext_id, "backgroundTick", Value::Null, InvokeOptions::job());
            outcomes.push((ext_id, res));
        }
        outcomes
    }

    /// Asks every registered extension with `launch.hook` or `launch.veto`
    /// (approved, when optional) about the game `game_key` about to start:
    /// it calls the extension's exported `onBeforeLaunch({ game, key })` (`game`
    /// is the game's record as its read scopes show it, `null` when it may
    /// read none). The answer is `{ cancel?: bool, reason?: string, env?:
    /// { NAME: value } }`: only `launch.veto` may cancel, only `launch.hook`
    /// may add environment variables ([`filter_env`]). Each has
    /// [`BEFORE_LAUNCH_EACH`], all together [`BEFORE_LAUNCH_TOTAL`] (they run
    /// at once); blocking, a worker thread's. A slow or failing extension
    /// never blocks the launch: it is skipped and noted in `ran`.
    pub fn before_launch(&self, game_key: &str) -> BeforeLaunch {
        let mut asked: Vec<Manifest> = Vec::new();
        for (id, m) in self.manifests.read().iter() {
            let Some(grants) = self.grants(id) else { continue };
            let active = |key: &str, declared: bool| declared && (!m.permissions.covers_optional(key) || grants.is_optional_approved(key));
            let (hook, veto) = (active("launch.hook", m.permissions.launch.hook), active("launch.veto", m.permissions.launch.veto));
            if hook || veto {
                asked.push(m.clone());
            }
        }
        let mut out = BeforeLaunch::default();
        let (tx, rx) = mpsc::channel::<(String, Result<Value, ExtError>)>();
        let mut waiting: BTreeSet<String> = BTreeSet::new();
        for m in &asked {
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
        for m in &asked {
            let Some(answer) = answers.remove(&m.id) else { continue };
            let (hook, veto) = (m.permissions.launch.hook, m.permissions.launch.veto);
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
    /// undo journal. It is unregistered first (its process stops). Everything
    /// that can be deleted is; the error names what could not.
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
    /// `heronite-sync` to send: keys as `ext:<id>/<key>`. Values that are not
    /// published are left out.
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
                        for ((game, key), v) in &snapshot.game {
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

    /// Takes in what `heronite-sync` brought for extension keys:
    /// `global` is `(ext:<id>/<key>, value)`, `per_game` is `(game key,
    /// ext:<id>/<key>, value)`; `null` clears. Only keys of a registered
    /// extension that declares them with `sync = true` (and a value that fits
    /// their type) are taken; they are kept on disk too. Returns how many
    /// were taken.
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
}
