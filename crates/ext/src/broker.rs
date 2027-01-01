//! Unified [`RuntimeBroker`] implementing [`crate::supervisor::HostBroker`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use heronite_images::palette::extract_from_path;
use heronite_images::render::{render_to_file, RenderFit, RenderFormat, RenderSpec};
use heronite_package::net::scrub;
use parking_lot::{Mutex, RwLock};
use serde_json::{json, Value};

use crate::data_store::{DataBatch, ExtDataStore};
use crate::fs_broker::{
    parse_relative_components, ConfinedFsBroker, GestureGuard, ListOptions, UserGesture, DEFAULT_GESTURE_TTL, DEFAULT_PROGRAM_DEPTH,
    DEFAULT_PROGRAM_RESULTS, MAX_READ_CHUNK, MAX_WRITE_BYTES,
};
use crate::hui::Tone;
use crate::library_host::{
    ArtGift, CopyRequest, GameQuery, GameRecord, GivenPicture, GridPolicyPatch, LibraryChange, LibraryHost, NotificationAction,
    NotificationRequest, PermissionRequest, PickRequest, PictureSource, Question, QuestionAnswer, QuestionChoice, QuestionKind,
    SaveAsRequest, SideloadSpec, WebLoginRequest, MAX_QUERY_LIMIT,
};
use crate::library_structure as structure;
use crate::manifest::{DataScope, FileGrantTarget, LibraryCreateScope, LibraryReadScope, LibraryWriteScope, Manifest, PickKind};
use crate::net_broker::{
    CallBudget, CookieJarStore, HttpMethod, HttpRequest, LocalHttpBroker, PublicHttpBroker, RedirectMode, SecretBackend,
};
use crate::package::{asset_kind, asset_path, ASSETS_DIR};
use crate::permissions::{self, GrantStore, HandleId, RiskLevel};
use crate::storage::{ExtKvStore, ExtSettingsStore, SecretRegistry, UndoEntry, UndoJournal};
use crate::store_sync::{check_cover, check_install_plan, ext_store_app_name, RemovedStoreGames, StoreGameEntry, StoreLaunchKind};
use crate::supervisor::{next_invocation, waiting_for_user, HostBroker};
use crate::synced::SyncedStore;
use crate::ExtError;

type RequestRecorder = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Runs a command of another extension for `ext.run`: the
/// [`crate::supervisor::ExtensionSupervisor`] in the app.
pub trait ExtRunner: Send + Sync {
    /// Calls `onCommand(payload)` of `ext_id` as request `invocation` (from
    /// [`next_invocation`]), with a command's limits; what it settles to.
    fn run_command(&self, ext_id: &str, payload: Value, invocation: u64) -> Result<Value, ExtError>;
    /// Whether `ext_id` was stopped after failing too often, until the user
    /// turns it on again.
    fn is_stopped(&self, ext_id: &str) -> bool;
}
type ErrorRecorder = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Per-extension broker context held by [`RuntimeBroker`].
pub struct ExtRuntimeContext {
    pub manifest: Manifest,
    pub data_dir: PathBuf,
    pub grants: Arc<GrantStore>,
    pub public_http: PublicHttpBroker,
    pub local_http: LocalHttpBroker,
    pub fs: ConfinedFsBroker,
    pub kv: Arc<ExtKvStore>,
    pub settings: Arc<ExtSettingsStore>,
    pub undo: Arc<UndoJournal>,
    pub removed_store_games: Arc<RemovedStoreGames>,
    pub package_dir: Option<PathBuf>,
    pub secret_registry: SecretRegistry,
    pub synced: SyncedStore,
}

struct CallCtx {
    invocation: u64,
    gesture: Option<UserGesture>,
    budget: Arc<CallBudget>,
    private: bool,
}

struct Bucket {
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn take(&mut self, capacity: f64, per_sec: f64) -> bool {
        let now = Instant::now();
        self.tokens = (self.tokens + now.duration_since(self.last).as_secs_f64() * per_sec).min(capacity);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

const NOTIFY_BURST: f64 = 5.0;
const NOTIFY_PER_SEC: f64 = 0.5;
/// One system notification (`ui.notify`'s `system`) every 30 seconds.
const SYSTEM_NOTIFY_PER_SEC: f64 = 1.0 / 30.0;
/// `downloads.pause` and `downloads.resume`, together, at most this many
/// times in [`DOWNLOADS_CONTROL_WINDOW`] for each extension: a pause may
/// restart a download from its beginning, so the queue must not flap.
const DOWNLOADS_CONTROL_MAX: usize = 6;
const DOWNLOADS_CONTROL_WINDOW: Duration = Duration::from_secs(60);
/// `games.updateAchievements` announces at most this many unlocks in
/// [`UNLOCK_NOTICES_WINDOW`] for each extension; the others are recorded
/// without a notice.
pub const UNLOCK_NOTICES_MAX: usize = 10;
const UNLOCK_NOTICES_WINDOW: Duration = Duration::from_secs(60);
/// `ext.run` at most this many times in [`EXT_RUN_WINDOW`] for each calling
/// extension.
const EXT_RUN_MAX: usize = 30;
const EXT_RUN_WINDOW: Duration = Duration::from_secs(60);
/// The JSON of `ext.run`'s `args`, as a command's arguments elsewhere.
const MAX_EXT_RUN_ARGS: usize = MAX_ACTION_ARGS;
/// The JSON of what `ext.run` answers.
const MAX_EXT_RUN_ANSWER: usize = 64 * 1024;
/// The games one `data.read` asks for (`gameKeys`).
const MAX_READ_GAMES: usize = 500;
/// The most characters `ui.copy` puts on the clipboard.
const MAX_COPY_TEXT: usize = 100_000;
/// `ui.copy`'s `label`, as a toast's button label.
const MAX_COPY_LABEL: usize = 40;
const LOG_BURST: f64 = 200.0;
const LOG_PER_SEC: f64 = 20.0;
const BUDGET_KEEP: Duration = Duration::from_secs(600);
const LOOSE_BUDGET_WINDOW: Duration = Duration::from_secs(60);
const DENIED_FOR: Duration = Duration::from_secs(300);
const MAX_NOTIFY_TITLE: usize = 120;
const MAX_NOTIFY_MESSAGE: usize = 500;
const MAX_LOG_LINE: usize = 2000;
/// The most bytes `assets.readText` and `assets.readBytes` give.
pub const MAX_ASSET_READ: u64 = 4 * 1024 * 1024;
const MAX_ASSET_LIST: usize = 256;
const MAX_SURFACE_PROPS: usize = 64 * 1024;
/// A toast's button label (`ui.notify`'s `action.label`), as a list item's badge.
const MAX_ACTION_LABEL: usize = 40;
/// The JSON of `ui.notify`'s `action.args`.
const MAX_ACTION_ARGS: usize = 2048;
const MAX_QUESTION_TITLE: usize = crate::hui::MAX_TITLE_CHARS;
const MAX_QUESTION_MESSAGE: usize = crate::hui::MAX_TEXT_CHARS;
/// Button labels and `ui.prompt`'s `label`, as a HUI button's.
const MAX_QUESTION_BUTTON: usize = 64;
/// `ui.prompt`'s starting text and its answer.
const MAX_PROMPT_TEXT: usize = crate::hui::MAX_TEXT_CHARS;
const MAX_PROMPT_PLACEHOLDER: usize = 120;
const MAX_CHOICES: usize = 50;
const MAX_CHOICE_ID: usize = 64;
const MAX_CHOICE_LABEL: usize = 120;
const MAX_CHOICE_DESCRIPTION: usize = 240;
/// A category the user named may be longer than one an extension names
/// ([`structure::MAX_NAME`]): renaming or deleting it takes its name as it is.
const MAX_EXISTING_NAME: usize = 1024;

/// Routes all guest host calls (`ctx.*` / `heronite:<module>`) to their
/// respective brokers with full permission, scope, gesture, and budget checks.
pub struct RuntimeBroker {
    contexts: RwLock<HashMap<String, Arc<ExtRuntimeContext>>>,
    data_store: Arc<ExtDataStore>,
    library: Arc<dyn LibraryHost>,
    gestures: Arc<GestureGuard>,
    cookies: Arc<CookieJarStore>,
    secrets: Arc<dyn SecretBackend>,
    request_recorder: RwLock<Option<RequestRecorder>>,
    error_recorder: RwLock<Option<ErrorRecorder>>,
    budgets: Mutex<HashMap<(String, u64), (Arc<CallBudget>, Instant)>>,
    buckets: Mutex<HashMap<(String, &'static str), Bucket>>,
    /// When each extension last paused or resumed the downloads, within
    /// [`DOWNLOADS_CONTROL_WINDOW`].
    download_controls: Mutex<HashMap<String, VecDeque<Instant>>>,
    /// When each extension's last announced unlocks were ([`Self::allow_unlock_notice`]).
    unlock_notices: Mutex<HashMap<String, VecDeque<Instant>>>,
    asking: Mutex<()>,
    denied: Mutex<HashMap<(String, String), Instant>>,
    /// The extensions with a question (`ui.confirm`, ...) open now: one each.
    questions: Mutex<BTreeSet<String>>,
    /// What runs another extension's command (`ext.run`); weak, as it holds
    /// this broker.
    runner: RwLock<Option<Weak<dyn ExtRunner>>>,
    /// When each extension called `ext.run`, within [`EXT_RUN_WINDOW`].
    ext_runs: Mutex<HashMap<String, VecDeque<Instant>>>,
    /// The extensions waiting for an `ext.run` now: one each.
    ext_running: Mutex<HashSet<String>>,
    /// The requests that run a command for `ext.run`: their handler may not
    /// call it again.
    run_by_other: Mutex<HashSet<u64>>,
}

impl RuntimeBroker {
    pub fn new(
        data_store: Arc<ExtDataStore>,
        library: Arc<dyn LibraryHost>,
        gestures: Arc<GestureGuard>,
        cookies: Arc<CookieJarStore>,
        secrets: Arc<dyn SecretBackend>,
    ) -> Self {
        Self {
            contexts: RwLock::new(HashMap::new()),
            data_store,
            library,
            gestures,
            cookies,
            secrets,
            request_recorder: RwLock::new(None),
            error_recorder: RwLock::new(None),
            budgets: Mutex::new(HashMap::new()),
            buckets: Mutex::new(HashMap::new()),
            download_controls: Mutex::new(HashMap::new()),
            unlock_notices: Mutex::new(HashMap::new()),
            asking: Mutex::new(()),
            denied: Mutex::new(HashMap::new()),
            questions: Mutex::new(BTreeSet::new()),
            runner: RwLock::new(None),
            ext_runs: Mutex::new(HashMap::new()),
            ext_running: Mutex::new(HashSet::new()),
            run_by_other: Mutex::new(HashSet::new()),
        }
    }

    /// Sets what runs another extension's command for `ext.run` (without it
    /// `ext.run` is refused, and no extension counts as stopped).
    pub fn set_runner(&self, runner: Weak<dyn ExtRunner>) {
        *self.runner.write() = Some(runner);
    }

    fn runner(&self) -> Option<Arc<dyn ExtRunner>> {
        self.runner.read().as_ref().and_then(Weak::upgrade)
    }

    /// Extension `ext_id` as another extension may reach it: registered (installed
    /// and turned on) and not stopped after its failures.
    fn reachable(&self, ext_id: &str) -> Option<Arc<ExtRuntimeContext>> {
        let ctx = self.context(ext_id)?;
        if self.runner().is_some_and(|r| r.is_stopped(ext_id)) {
            return None;
        }
        Some(ctx)
    }

    /// Attaches callbacks for recording network host requests and broker errors
    /// into [`crate::supervisor::ExtensionSupervisor`]'s `ActivityStats`.
    pub fn set_activity_recorders(
        &self,
        on_request: impl Fn(&str, &str) + Send + Sync + 'static,
        on_error: impl Fn(&str, &str) + Send + Sync + 'static,
    ) {
        *self.request_recorder.write() = Some(Arc::new(on_request));
        *self.error_recorder.write() = Some(Arc::new(on_error));
    }

    /// Registers an installed extension into the broker, opening its grants, KV,
    /// settings, undo journal, and removed-store-games stores; its package
    /// files, when given, are in `package_dir` (what `assets.*` reads).
    pub fn register_extension_in(
        &self,
        manifest: Manifest,
        data_dir: PathBuf,
        local_library_ext_dir: &std::path::Path,
        package_dir: Option<PathBuf>,
    ) -> Result<Arc<ExtRuntimeContext>, ExtError> {
        std::fs::create_dir_all(&data_dir)?;
        let data_dir_for_registry = data_dir.clone();
        let ext_id = manifest.id.clone();
        let grants = Arc::new(GrantStore::open(&data_dir));
        let kv = Arc::new(ExtKvStore::open_default(&data_dir)?);
        let settings = Arc::new(ExtSettingsStore::open(&ext_id, &data_dir, self.secrets.clone()));
        let undo = Arc::new(UndoJournal::open(local_library_ext_dir, &ext_id));
        let removed_store_games = Arc::new(RemovedStoreGames::open(&data_dir));

        let req_rec = self.request_recorder.read().clone();
        let eid_pub = ext_id.clone();
        let on_pub_req: Option<Arc<dyn Fn(&str) + Send + Sync>> =
            req_rec.clone().map(|rec| Arc::new(move |host: &str| rec(&eid_pub, host)) as Arc<dyn Fn(&str) + Send + Sync>);
        let eid_loc = ext_id.clone();
        let on_loc_req: Option<Arc<dyn Fn(&str) + Send + Sync>> =
            req_rec.map(|rec| Arc::new(move |host: &str| rec(&eid_loc, host)) as Arc<dyn Fn(&str) + Send + Sync>);

        let public_http = PublicHttpBroker::from_manifest(&manifest, grants.clone(), self.cookies.clone(), on_pub_req);
        let local_http = LocalHttpBroker::from_manifest(&manifest, grants.clone(), self.cookies.clone(), on_loc_req);
        let fs = ConfinedFsBroker::new(&ext_id, grants.clone());

        self.data_store.register_manifest(&manifest);
        // What was published under `sync` keys before (or arrived from another PC).
        let kept = SyncedStore::open(&data_dir_for_registry).snapshot();
        for (key, value) in &kept.global {
            if is_synced(&manifest, key, DataScope::Global) {
                let _ = self.data_store.set_global(&ext_id, key, value.clone());
            }
        }
        for (game, values) in &kept.games {
            for (key, value) in values {
                if is_synced(&manifest, key, DataScope::Game) {
                    let _ = self.data_store.set_game(&ext_id, game, key, value.clone());
                }
            }
        }

        let ctx = Arc::new(ExtRuntimeContext {
            manifest,
            data_dir,
            grants,
            public_http,
            local_http,
            fs,
            kv,
            settings,
            undo,
            removed_store_games,
            package_dir,
            secret_registry: SecretRegistry::open(&data_dir_for_registry),
            synced: SyncedStore::open(&data_dir_for_registry),
        });
        self.contexts.write().insert(ext_id, ctx.clone());
        Ok(ctx)
    }

    pub fn unregister_extension(&self, ext_id: &str) {
        self.contexts.write().remove(ext_id);
        self.data_store.unregister(ext_id);
        self.gestures.clear(ext_id);
        self.budgets.lock().retain(|(id, _), _| id != ext_id);
        self.buckets.lock().retain(|(id, _), _| id != ext_id);
        self.download_controls.lock().remove(ext_id);
        self.ext_runs.lock().remove(ext_id);
        self.denied.lock().retain(|(id, _), _| id != ext_id);
    }

    pub fn context(&self, ext_id: &str) -> Option<Arc<ExtRuntimeContext>> {
        self.contexts.read().get(ext_id).cloned()
    }

    /// Game `key` as `ext_id` may see it (its read scopes in force; `None`
    /// when the game is unknown, hidden to it, or it may read no games).
    pub fn game_for(&self, ext_id: &str, key: &str) -> Option<GameRecord> {
        let ctx = self.context(ext_id)?;
        if !read_active(&ctx.manifest, &ctx.grants, LibraryReadScope::Games) {
            return None;
        }
        let game = self.library.get_game(key).ok()??;
        self.redact(&ctx, game)
    }

    /// Sets the synced `[[data]]` key `key` of `ext_id` (of game `game_key`, or
    /// global) to what another PC brought: `null` clears it.
    pub fn apply_synced_value(&self, ext_id: &str, game_key: Option<&str>, key: &str, value: Value) -> bool {
        let Some(ctx) = self.context(ext_id) else { return false };
        let scope = if game_key.is_some() { DataScope::Game } else { DataScope::Global };
        if !is_synced(&ctx.manifest, key, scope) {
            return false;
        }
        let done = match game_key {
            Some(game) => {
                self.data_store.set_game(ext_id, game, key, value.clone()).is_ok() && ctx.synced.set_game(game, key, &value).is_ok()
            }
            None => self.data_store.set_global(ext_id, key, value.clone()).is_ok() && ctx.synced.set_global(key, &value).is_ok(),
        };
        if !done {
            log::warn!("extensions: {ext_id}: a synced value of \"{}\" was refused", crate::manifest::shown(key));
        }
        done
    }

    /// Whether the extension of `m` sees hidden games now: `library.read.hidden`
    /// in force, and the games not locked behind the PIN.
    pub(crate) fn reads_hidden(&self, m: &Manifest, grants: &GrantStore) -> bool {
        read_active(m, grants, LibraryReadScope::Hidden) && !self.library.hidden_locked()
    }

    fn hidden_to(&self, ctx: &ExtRuntimeContext, key: &str) -> bool {
        !self.reads_hidden(&ctx.manifest, &ctx.grants) && self.is_hidden(key)
    }

    /// Refuses game `key` when it is hidden to `ctx`'s extension, as if the
    /// library had no such game.
    fn need_visible(&self, ctx: &ExtRuntimeContext, key: &str) -> Result<(), String> {
        if self.hidden_to(ctx, key) {
            return Err(format!("no game {key} in the library"));
        }
        Ok(())
    }

    /// Whether `ext_id` may be shown game `key` (a HUI effect that names it):
    /// a game hidden to it is not there, as for its calls.
    pub fn sees_game(&self, ext_id: &str, key: &str) -> bool {
        self.context(ext_id).is_some_and(|ctx| !self.hidden_to(&ctx, key))
    }

    /// `g` as `ctx`'s extension may see it (see [`redact_for`]).
    fn redact(&self, ctx: &ExtRuntimeContext, g: GameRecord) -> Option<GameRecord> {
        redact_for(&ctx.manifest, &ctx.grants, self.reads_hidden(&ctx.manifest, &ctx.grants), g)
    }

    /// Whether the library marks game `key` hidden (a game it does not know
    /// is not).
    pub fn is_hidden(&self, key: &str) -> bool {
        self.library.is_hidden(key)
    }

    pub fn undo_last_batch(&self, ext_id: &str) -> Result<Option<UndoEntry>, ExtError> {
        let ctx = self.context(ext_id).ok_or_else(|| ExtError::NotInstalled(ext_id.to_owned()))?;
        let Some(entry) = ctx.undo.latest() else {
            return Ok(None);
        };
        self.library.undo_batch(ext_id, &entry).map_err(ExtError::Runtime)?;
        ctx.undo.pop_latest()
    }

    fn record_error(&self, ext_id: &str, msg: &str) {
        if let Some(rec) = self.error_recorder.read().as_ref() {
            rec(ext_id, msg);
        }
    }

    fn budget_for(&self, ext_id: &str, invocation: u64) -> Arc<CallBudget> {
        let now = Instant::now();
        let mut budgets = self.budgets.lock();
        budgets.retain(|_, (_, made)| now.duration_since(*made) < BUDGET_KEEP);
        let entry = budgets.entry((ext_id.to_owned(), invocation)).or_insert_with(|| (Arc::new(CallBudget::default()), now));
        if invocation == 0 && now.duration_since(entry.1) >= LOOSE_BUDGET_WINDOW {
            *entry = (Arc::new(CallBudget::default()), now);
        }
        entry.0.clone()
    }

    fn allow_rate(&self, ext_id: &str, bucket: &'static str, capacity: f64, per_sec: f64) -> bool {
        let mut map = self.buckets.lock();
        map.entry((ext_id.to_owned(), bucket)).or_insert_with(|| Bucket { tokens: capacity, last: Instant::now() }).take(capacity, per_sec)
    }

    /// One more `downloads.pause` or `downloads.resume` of `ext_id` now, unless
    /// it made [`DOWNLOADS_CONTROL_MAX`] of them in the last minute.
    fn allow_download_control(&self, ext_id: &str) -> bool {
        let mut map = self.download_controls.lock();
        take_from_window(map.entry(ext_id.to_owned()).or_default(), Instant::now(), DOWNLOADS_CONTROL_MAX, DOWNLOADS_CONTROL_WINDOW)
    }

    /// One more announced unlock of `ext_id` now (`games.updateAchievements`),
    /// unless it had [`UNLOCK_NOTICES_MAX`] of them in the last minute: past
    /// that, its unlocks are recorded without a notice.
    fn allow_unlock_notice(&self, ext_id: &str) -> bool {
        let mut map = self.unlock_notices.lock();
        take_from_window(map.entry(ext_id.to_owned()).or_default(), Instant::now(), UNLOCK_NOTICES_MAX, UNLOCK_NOTICES_WINDOW)
    }

    /// `data.read`: a value another extension publishes with `expose = true`,
    /// from the snapshot (that extension is not asked).
    fn data_read(&self, ctx: &ExtRuntimeContext, args: &Value, call: &CallCtx) -> Result<Value, String> {
        let other = req_str(args, "extension")?;
        let key = req_str(args, "key")?;
        if !ctx.manifest.permissions.extensions.read.iter().any(|id| id == other) {
            return Err(format!("\"{}\" is not in [permissions.extensions] read", crate::manifest::shown(other)));
        }
        self.gate(ctx, call, &format!("extensions.read.{other}"))?;
        let one = args.get("gameKey").filter(|v| !v.is_null());
        let many = args.get("gameKeys").filter(|v| !v.is_null());
        let game_keys: Option<Vec<&str>> = match (one, many) {
            (Some(_), Some(_)) => return Err("data.read takes gameKey or gameKeys, not both".into()),
            (Some(v), None) => Some(vec![v.as_str().ok_or("gameKey is a string")?]),
            (None, Some(v)) => {
                let list = v.as_array().ok_or("gameKeys is a list of game keys")?;
                if list.len() > MAX_READ_GAMES {
                    return Err(format!("gameKeys lists more than {MAX_READ_GAMES} games: split it into several calls"));
                }
                Some(list.iter().map(|k| k.as_str().ok_or("gameKeys is a list of game keys")).collect::<Result<_, _>>()?)
            }
            (None, None) => None,
        };
        let nothing = if many.is_some() { json!({}) } else { Value::Null };
        // An extension that is not there (or not running) publishes nothing:
        // the one that reads it works without it.
        let Some(theirs) = self.reachable(other) else { return Ok(nothing) };
        let spec = theirs
            .manifest
            .data_key(key)
            .filter(|d| d.expose)
            .ok_or_else(|| format!("\"{other}\" does not expose \"{}\" to other extensions", crate::manifest::shown(key)))?;
        let snapshot = self.data_store.snapshot();
        match (spec.scope, game_keys) {
            (DataScope::Global, None) => Ok(snapshot.get_global(other, key).cloned().unwrap_or(Value::Null)),
            (DataScope::Global, Some(_)) => Err(format!("\"{key}\" of \"{other}\" is a global key: read it without gameKey or gameKeys")),
            (DataScope::Game, None) => Err(format!("\"{key}\" of \"{other}\" is a game key: read it with gameKey or gameKeys")),
            (DataScope::Game, Some(keys)) => {
                let reads_hidden = self.reads_hidden(&ctx.manifest, &ctx.grants);
                let seen = |game: &str| snapshot.get_game(game, other, key).filter(|_| reads_hidden || !self.is_hidden(game)).cloned();
                if many.is_none() {
                    return Ok(keys.first().and_then(|game| seen(game)).unwrap_or(Value::Null));
                }
                let values: serde_json::Map<String, Value> =
                    keys.into_iter().filter_map(|game| seen(game).map(|v| (game.to_owned(), v))).collect();
                Ok(Value::Object(values))
            }
        }
    }

    /// `ext.run`: runs a command another extension marks `expose = true`, as
    /// a click on it would, and answers what its `onCommand` returned.
    fn ext_run(&self, ctx: &ExtRuntimeContext, args: &Value, call: &CallCtx) -> Result<Value, String> {
        let ext_id = &ctx.manifest.id;
        let other = req_str(args, "extension")?;
        let command = req_str(args, "command")?;
        let (other_shown, command_shown) = (crate::manifest::shown(other), crate::manifest::shown(command));
        // No chains: the command another extension runs never runs a third
        // one (nor the first back), so no request waits on one that waits on it.
        if self.run_by_other.lock().contains(&call.invocation) {
            return Err("ext.run cannot be called from a command another extension ran".into());
        }
        if call.invocation == 0 {
            return Err("ext.run is called from a handler while it runs, not from work left running after it returned".into());
        }
        if other == ext_id.as_str() {
            return Err("ext.run runs another extension's command: call your own code directly".into());
        }
        if !ctx.manifest.permissions.extensions.run.iter().any(|id| id == other) {
            return Err(format!("\"{other_shown}\" is not in [permissions.extensions] run"));
        }
        self.gate(ctx, call, &format!("extensions.run.{other}"))?;
        let given = args.get("args").cloned().unwrap_or(Value::Null);
        if serde_json::to_string(&given).map_or(usize::MAX, |t| t.len()) > MAX_EXT_RUN_ARGS {
            return Err(format!("ext.run's args are more than {MAX_EXT_RUN_ARGS} bytes of JSON"));
        }
        let Some(theirs) = self.reachable(other) else {
            return Err(format!("\"{other_shown}\" is not installed, is turned off or was stopped after its failures"));
        };
        if !theirs.manifest.contributes.commands.iter().any(|c| c.id == command && c.expose) {
            return Err(format!("\"{other_shown}\" does not expose the command \"{command_shown}\" to other extensions"));
        }
        let Some(runner) = self.runner() else { return Err("ext.run is not available".into()) };
        if !self.ext_running.lock().insert(ext_id.clone()) {
            return Err("an ext.run of this extension is still running: await it before the next".into());
        }
        let _running = Released(|| {
            self.ext_running.lock().remove(ext_id);
        });
        let allowed = {
            let mut map = self.ext_runs.lock();
            take_from_window(map.entry(ext_id.clone()).or_default(), Instant::now(), EXT_RUN_MAX, EXT_RUN_WINDOW)
        };
        if !allowed {
            return Err(format!("ext.run is limited to {EXT_RUN_MAX} calls a minute: try again later"));
        }
        let invocation = next_invocation();
        self.run_by_other.lock().insert(invocation);
        // The command counts as something the user did only when the call
        // that runs it does.
        if call.gesture.is_some() {
            self.gestures.mint_for(other, invocation, DEFAULT_GESTURE_TTL);
        }
        let _ended = Released(|| {
            self.gestures.clear_for(other, invocation);
            self.run_by_other.lock().remove(&invocation);
        });
        let payload = json!({ "command": command, "args": given, "from": ext_id });
        let answer = {
            // The other extension's command has its own limits; the wait for
            // it is not counted against this request's.
            let _waiting = waiting_for_user(call.invocation);
            runner.run_command(other, payload, invocation)
        };
        let answer = answer.map_err(|e| format!("\"{other_shown}\" did not run \"{command_shown}\": {e}"))?;
        if serde_json::to_string(&answer).map_or(usize::MAX, |t| t.len()) > MAX_EXT_RUN_ANSWER {
            return Err(format!("\"{other_shown}\" answered \"{command_shown}\" with more than {} KiB of JSON", MAX_EXT_RUN_ANSWER / 1024));
        }
        Ok(answer)
    }

    /// Lets the call through when `key` is not an optional permission of the
    /// manifest, or the user approved it.
    fn gate(&self, ctx: &ExtRuntimeContext, call: &CallCtx, key: &str) -> Result<(), String> {
        let m = &ctx.manifest;
        if !m.permissions.covers_optional(key) || optional_approved(ctx, key) {
            return Ok(());
        }
        let ext_id = &m.id;
        if call.gesture.is_none() {
            return Err(format!("\"{key}\" is an optional permission the user has not allowed yet; it is asked only after a user action"));
        }
        let _one_at_a_time = self.asking.lock();
        if optional_approved(ctx, key) {
            return Ok(());
        }
        let memo = (ext_id.clone(), key.to_owned());
        if self.denied.lock().get(&memo).is_some_and(|at| at.elapsed() < DENIED_FOR) {
            return Err(format!("the user did not allow \"{key}\""));
        }
        let (title, risk) = describe_key(m, key);
        let asked = {
            let _waiting = waiting_for_user(call.invocation);
            self.library.request_permission(ext_id, PermissionRequest { key: key.to_owned(), title, risk })?
        };
        match asked {
            true => {
                self.denied.lock().remove(&memo);
                ctx.grants.approve_optional(m, key).map_err(|e| e.to_string())
            }
            false => {
                self.denied.lock().insert(memo, Instant::now());
                Err(format!("the user did not allow \"{key}\""))
            }
        }
    }

    /// A permission that must be in the manifest (`declared`) and, if it is
    /// optional, approved ([`Self::gate`]).
    fn need(&self, ctx: &ExtRuntimeContext, call: &CallCtx, declared: bool, key: &str) -> Result<(), String> {
        if !declared {
            return Err(format!("{key} permission is not granted"));
        }
        self.gate(ctx, call, key)
    }

    fn need_write(&self, ctx: &ExtRuntimeContext, call: &CallCtx, scope: LibraryWriteScope) -> Result<(), String> {
        let key = format!("library.write.{}", crate::manifest::enum_text(&scope));
        self.need(ctx, call, ctx.manifest.permissions.library.write.contains(&scope), &key)
    }

    /// Hiding or showing a game: `library.write.hidden` was checked; the
    /// extension must see the hidden games now as well (`library.read.hidden`
    /// in force, and the games not locked behind the PIN).
    fn need_hidden_writable(&self, ctx: &ExtRuntimeContext, call: &CallCtx) -> Result<(), String> {
        self.need_read(ctx, call, LibraryReadScope::Hidden)?;
        if self.library.hidden_locked() {
            return Err(
                "the hidden games are locked behind a PIN that was not typed since Heronite started: no game is hidden or shown until the user unlocks them"
                    .into(),
            );
        }
        Ok(())
    }

    fn need_read(&self, ctx: &ExtRuntimeContext, call: &CallCtx, scope: LibraryReadScope) -> Result<(), String> {
        let key = format!("library.read.{}", crate::manifest::enum_text(&scope));
        self.need(ctx, call, ctx.manifest.permissions.library.read.contains(&scope), &key)
    }

    fn dispatch(&self, ctx: &ExtRuntimeContext, op: &str, args: Value, call: &CallCtx) -> Result<Value, String> {
        let ext_id = &ctx.manifest.id;
        if needs_gesture(op) {
            self.gestures.require(ext_id, call.gesture.as_ref(), op).map_err(|e| e.to_string())?;
        }
        let gesture = call.gesture.clone();
        match op {
            "http.get" => self.handle_http(ctx, Some(HttpMethod::Get), args, false, call),
            "http.post" => self.handle_http(ctx, Some(HttpMethod::Post), args, false, call),
            "http.request" => self.handle_http(ctx, None, args, false, call),
            "http.local" => self.handle_http(ctx, None, args, true, call),

            "fs.list" | "files.list" => {
                let handle = req_handle(&args, "handle")?;
                let rel = opt_str(&args, "rel").unwrap_or("");
                let opts = ListOptions {
                    glob: opt_str(&args, "glob").map(str::to_owned),
                    depth: args.get("depth").and_then(Value::as_u64).unwrap_or(1) as usize,
                    max: args.get("max").and_then(Value::as_u64).unwrap_or(500) as usize,
                };
                let entries = ctx.fs.list(&handle, rel, opts).map_err(|e| e.to_string())?;
                serde_json::to_value(entries).map_err(|e| e.to_string())
            }
            "fs.stat" | "files.stat" => {
                let handle = req_handle(&args, "handle")?;
                let rel = opt_str(&args, "rel").unwrap_or("");
                let stat = ctx.fs.stat(&handle, rel).map_err(|e| e.to_string())?;
                serde_json::to_value(stat).map_err(|e| e.to_string())
            }
            "fs.readText" | "files.readText" => {
                let handle = req_handle(&args, "handle")?;
                let rel = opt_str(&args, "rel").unwrap_or("");
                let text = ctx.fs.read_text(&handle, rel).map_err(|e| e.to_string())?;
                Ok(Value::String(text))
            }
            "fs.readBytes" | "files.readBytes" => {
                let handle = req_handle(&args, "handle")?;
                let rel = opt_str(&args, "rel").unwrap_or("");
                let offset = match args.get("offset") {
                    None | Some(Value::Null) => 0,
                    Some(o) => o.as_u64().ok_or("offset is a whole number of bytes from 0")?,
                };
                let length = match args.get("length") {
                    None | Some(Value::Null) => MAX_READ_CHUNK,
                    Some(l) => l.as_u64().ok_or(format!("length is a number of bytes from 1 to {MAX_READ_CHUNK} (2 MiB)"))?,
                };
                let chunk = ctx.fs.read_bytes(&handle, rel, offset, length).map_err(|e| e.to_string())?;
                Ok(json!({
                    "bytes": BASE64.encode(&chunk.bytes),
                    "encoding": "base64",
                    "size": chunk.size,
                    "offset": chunk.offset,
                    "length": chunk.bytes.len(),
                    "eof": chunk.eof,
                }))
            }
            "fs.readJson" | "files.readJson" => {
                let handle = req_handle(&args, "handle")?;
                let rel = opt_str(&args, "rel").unwrap_or("");
                ctx.fs.read_json(&handle, rel).map_err(|e| e.to_string())
            }
            "fs.writeText" | "files.writeText" => {
                let handle = req_handle(&args, "handle")?;
                let rel = req_str(&args, "rel")?;
                let content = req_str(&args, "content")?;
                let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
                let written = ctx.fs.write_text(&handle, rel, content, overwrite, gesture.as_ref()).map_err(|e| e.to_string())?;
                Ok(json!({ "bytes": written }))
            }
            "fs.mkdir" | "files.mkdir" => {
                let handle = req_handle(&args, "handle")?;
                let rel = req_str(&args, "rel")?;
                ctx.fs.mkdir(&handle, rel).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "fs.findPrograms" | "files.findPrograms" => {
                let handle = req_handle(&args, "handle")?;
                let rel = opt_str(&args, "rel").unwrap_or("");
                let depth = args.get("depth").and_then(Value::as_u64).map_or(DEFAULT_PROGRAM_DEPTH, |d| d as usize);
                let max = args.get("max").and_then(Value::as_u64).map_or(DEFAULT_PROGRAM_RESULTS, |m| m as usize);
                let found = ctx.fs.find_programs(&handle, rel, depth, max).map_err(|e| e.to_string())?;
                serde_json::to_value(found).map_err(|e| e.to_string())
            }
            "fs.space" | "files.space" => {
                let handle = req_handle(&args, "handle")?;
                let space = ctx.fs.space(&handle).map_err(|e| e.to_string())?;
                serde_json::to_value(space).map_err(|e| e.to_string())
            }
            "fs.moveDir" | "files.moveDir" => {
                let src_handle = req_handle(&args, "srcHandle")?;
                let src_rel = req_str(&args, "srcRel")?;
                let dest_handle = req_handle(&args, "destHandle")?;
                let dest_name = req_str(&args, "destName")?;
                let moved = ctx.fs.move_dir(&src_handle, src_rel, &dest_handle, dest_name, gesture.as_ref()).map_err(|e| e.to_string())?;
                Ok(json!({ "rel": moved }))
            }
            "fs.trash" | "files.trash" => {
                let handle = req_handle(&args, "handle")?;
                let rel = req_str(&args, "rel")?;
                ctx.fs.trash_path(&handle, rel, gesture.as_ref()).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }

            "files.pick" => self.pick_path(ctx, call, &args),
            "files.saveAs" => self.save_as(ctx, call, &args),

            "storage.get" => {
                let key = req_str(&args, "key")?;
                Ok(ctx.kv.get(key).map_err(|e| e.to_string())?.unwrap_or(Value::Null))
            }
            "storage.set" => {
                let key = req_str(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                ctx.kv.set(key, &value).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "storage.delete" => {
                let key = req_str(&args, "key")?;
                Ok(json!(ctx.kv.delete(key).map_err(|e| e.to_string())?))
            }
            "storage.list" => {
                let prefix = opt_str(&args, "prefix");
                let keys = ctx.kv.list_keys(prefix).map_err(|e| e.to_string())?;
                serde_json::to_value(keys).map_err(|e| e.to_string())
            }
            "store.game.get" | "storage.game.get" => {
                let game_key = req_str(&args, "gameKey")?;
                let key = req_str(&args, "key")?;
                Ok(ctx.kv.get_game(game_key, key).map_err(|e| e.to_string())?.unwrap_or(Value::Null))
            }
            "store.game.set" | "storage.game.set" => {
                let game_key = req_str(&args, "gameKey")?;
                let key = req_str(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                ctx.kv.set_game(game_key, key, &value).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "store.game.delete" | "storage.game.delete" => {
                let game_key = req_str(&args, "gameKey")?;
                let key = req_str(&args, "key")?;
                Ok(json!(ctx.kv.delete_game(game_key, key).map_err(|e| e.to_string())?))
            }
            "store.game.list" | "storage.game.list" => {
                let game_key = req_str(&args, "gameKey")?;
                let map = ctx.kv.list_game_entries(game_key).map_err(|e| e.to_string())?;
                serde_json::to_value(map).map_err(|e| e.to_string())
            }
            "ids.get" => {
                let game_key = req_str(&args, "gameKey")?;
                let provider = req_str(&args, "provider")?;
                Ok(ctx.kv.get_external_id(game_key, provider).map_err(|e| e.to_string())?.map(Value::String).unwrap_or(Value::Null))
            }
            "ids.set" => {
                let game_key = req_str(&args, "gameKey")?;
                let provider = req_str(&args, "provider")?;
                let id = req_str(&args, "id")?;
                ctx.kv.set_external_id(game_key, provider, id).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "ids.delete" => {
                let game_key = req_str(&args, "gameKey")?;
                let provider = req_str(&args, "provider")?;
                Ok(json!(ctx.kv.delete_external_id(game_key, provider).map_err(|e| e.to_string())?))
            }
            "ids.find" => {
                let provider = req_str(&args, "provider")?;
                let id = req_str(&args, "id")?;
                Ok(ctx.kv.find_game_by_external_id(provider, id).map_err(|e| e.to_string())?.map(Value::String).unwrap_or(Value::Null))
            }
            "ids.list" => {
                let game_key = req_str(&args, "gameKey")?;
                let map = ctx.kv.list_external_ids(game_key).map_err(|e| e.to_string())?;
                serde_json::to_value(map).map_err(|e| e.to_string())
            }

            "settings.get" => {
                let key = req_str(&args, "key")?;
                Ok(ctx.settings.get(&ctx.manifest.settings, key).map_err(|e| e.to_string())?.unwrap_or(Value::Null))
            }
            "settings.all" => {
                let map = ctx.settings.all_for_view(&ctx.manifest.settings);
                serde_json::to_value(map).map_err(|e| e.to_string())
            }
            "settings.getSecret" => {
                // A secret the manifest declares as a setting: its own, no
                // `auth.secrets` needed (the user typed it for this extension).
                let key = req_str(&args, "key")?;
                let declared = ctx.manifest.settings.field(key).is_some_and(|f| f.kind == crate::schema::FieldKind::Secret);
                if !declared {
                    return Err(format!("\"{}\" is not a secret setting of this extension", crate::manifest::shown(key)));
                }
                Ok(ctx.settings.get_secret(key).map_err(|e| e.to_string())?.map(Value::String).unwrap_or(Value::Null))
            }
            "secrets.get" => {
                self.need_secrets(ctx, call)?;
                let key = req_str(&args, "key")?;
                Ok(ctx.settings.get_secret(key).map_err(|e| e.to_string())?.map(Value::String).unwrap_or(Value::Null))
            }
            "secrets.set" => {
                self.need_secrets(ctx, call)?;
                let key = req_str(&args, "key")?;
                let value = req_str(&args, "value")?;
                ctx.settings.set_secret(key, value).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "secrets.delete" => {
                self.need_secrets(ctx, call)?;
                let key = req_str(&args, "key")?;
                ctx.settings.delete_secret(key).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "secrets.has" => {
                self.need_secrets(ctx, call)?;
                let key = req_str(&args, "key")?;
                Ok(json!(ctx.settings.has_secret(key).map_err(|e| e.to_string())?))
            }

            "data.set" => {
                let key = req_str(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                let epoch = self.data_store.set_global(ext_id, key, value.clone()).map_err(|e| e.to_string())?;
                if is_synced(&ctx.manifest, key, DataScope::Global) {
                    ctx.synced.set_global(key, &value).map_err(|e| e.to_string())?;
                }
                Ok(json!({ "epoch": epoch }))
            }
            "data.setGame" => {
                let game_key = req_str(&args, "gameKey")?;
                let key = req_str(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                let epoch = self.data_store.set_game(ext_id, game_key, key, value.clone()).map_err(|e| e.to_string())?;
                if is_synced(&ctx.manifest, key, DataScope::Game) {
                    ctx.synced.set_game(game_key, key, &value).map_err(|e| e.to_string())?;
                }
                Ok(json!({ "epoch": epoch }))
            }
            "data.publishList" => {
                let list = req_str(&args, "list")?;
                let keys: Vec<String> = args
                    .get("gameKeys")
                    .and_then(Value::as_array)
                    .ok_or_else(|| "data.publishList requires \"gameKeys\" array".to_owned())?
                    .iter()
                    .map(|v| v.as_str().map(str::to_owned).ok_or_else(|| "gameKeys must be strings".to_owned()))
                    .collect::<Result<_, _>>()?;
                let epoch = self.data_store.publish_list(ext_id, list, keys).map_err(|e| e.to_string())?;
                Ok(json!({ "epoch": epoch }))
            }
            "data.setMany" => {
                let batch = data_batch(&args)?;
                let m = &ctx.manifest;
                let global: Vec<(String, Value)> =
                    batch.global.iter().filter(|(k, _)| is_synced(m, k, DataScope::Global)).map(|(k, v)| (k.clone(), v.clone())).collect();
                let games: Vec<(String, String, Value)> = batch
                    .games
                    .iter()
                    .flat_map(|(g, values)| values.iter().map(move |(k, v)| (g, k, v)))
                    .filter(|(_, k, _)| is_synced(m, k, DataScope::Game))
                    .map(|(g, k, v)| (g.clone(), k.clone(), v.clone()))
                    .collect();
                let replace: Vec<String> = batch.replace.iter().filter(|k| is_synced(m, k, DataScope::Game)).cloned().collect();
                let (epoch, changed) = self.data_store.set_many(ext_id, batch).map_err(|e| e.to_string())?;
                if !global.is_empty() || !games.is_empty() || !replace.is_empty() {
                    let global: Vec<(&str, &Value)> = global.iter().map(|(k, v)| (k.as_str(), v)).collect();
                    let games: Vec<(&str, &str, &Value)> = games.iter().map(|(g, k, v)| (g.as_str(), k.as_str(), v)).collect();
                    let replace: Vec<&str> = replace.iter().map(String::as_str).collect();
                    ctx.synced.apply(&global, &games, &replace).map_err(|e| e.to_string())?;
                }
                Ok(json!({ "epoch": epoch, "changed": changed }))
            }

            "data.read" => self.data_read(ctx, &args, call),
            "ext.run" => self.ext_run(ctx, &args, call),

            "games.get" | "library.get" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                let key = req_str(&args, "key").or_else(|_| req_str(&args, "id"))?;
                let game = self.library.get_game(key)?;
                let filtered = game.and_then(|g| self.redact(ctx, g));
                serde_json::to_value(filtered).map_err(|e| e.to_string())
            }
            "games.query" | "library.query" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                let mut query: GameQuery = if args.is_null() {
                    GameQuery::default()
                } else {
                    serde_json::from_value(args).map_err(|e| format!("invalid query: {e}"))?
                };
                query.limit = query.limit.clamp(1, MAX_QUERY_LIMIT);
                // Hidden games are filtered by the library before paging, so
                // a page is never short for an extension that cannot see them.
                if !self.reads_hidden(&ctx.manifest, &ctx.grants) {
                    let mut filter = match query.filter.take() {
                        Some(Value::Object(map)) => map,
                        _ => serde_json::Map::new(),
                    };
                    filter.insert("hidden".into(), Value::Bool(false));
                    query.filter = Some(Value::Object(filter));
                }
                let games = self.library.query_games(&query)?;
                let filtered: Vec<GameRecord> = games.into_iter().filter_map(|g| self.redact(ctx, g)).take(query.limit).collect();
                serde_json::to_value(filtered).map_err(|e| e.to_string())
            }
            "games.statuses" | "library.statuses" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                serde_json::to_value(self.library.list_statuses()?).map_err(|e| e.to_string())
            }
            "games.categories" | "library.categories" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                serde_json::to_value(self.library.list_categories()?).map_err(|e| e.to_string())
            }
            "games.smartGroups" | "library.smartGroups" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                serde_json::to_value(self.library.list_smart_groups()?).map_err(|e| e.to_string())
            }
            "games.sessions" | "library.sessions" => {
                self.need_read(ctx, call, LibraryReadScope::Activity)?;
                let key = req_str(&args, "key")?;
                if self.hidden_to(ctx, key) {
                    return Ok(json!([]));
                }
                serde_json::to_value(self.library.game_sessions(key)?).map_err(|e| e.to_string())
            }
            "games.achievements" | "library.achievements" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                let key = req_str(&args, "key")?;
                if self.hidden_to(ctx, key) {
                    return Ok(json!([]));
                }
                let source = args.get("source").map(|v| v.as_str().ok_or("achievement source must be a string")).transpose()?;
                serde_json::to_value(self.library.game_achievements(key, source)?).map_err(|e| e.to_string())
            }
            "stats.period" | "library.statsPeriod" => {
                self.need_read(ctx, call, LibraryReadScope::Playtime)?;
                let days = args.get("days").and_then(Value::as_u64).unwrap_or(30).clamp(1, 3650) as u32;
                let mut stats = self.library.stats_period(days)?;
                if !self.reads_hidden(&ctx.manifest, &ctx.grants) {
                    stats.top_games.retain(|(key, _)| !self.is_hidden(key));
                }
                serde_json::to_value(stats).map_err(|e| e.to_string())
            }
            "games.applyBatch" | "library.applyBatch" => {
                let label = opt_str(&args, "label").unwrap_or("Extension batch update");
                let changes: Vec<LibraryChange> =
                    serde_json::from_value(args.get("changes").cloned().ok_or_else(|| "applyBatch requires \"changes\"".to_owned())?)
                        .map_err(|e| format!("invalid changes: {e}"))?;
                for change in &changes {
                    self.need_visible(ctx, &change.game_key)?;
                }
                for scope in needed_write_scopes(&changes) {
                    self.need_write(ctx, call, scope)?;
                }
                if changes.iter().any(|c| c.hidden.is_some()) {
                    self.need_hidden_writable(ctx, call)?;
                }
                let undo = self.library.apply_batch(ext_id, label, changes)?;
                ctx.undo.push(undo.clone()).map_err(|e| e.to_string())?;
                serde_json::to_value(undo).map_err(|e| e.to_string())
            }
            "games.setAchievements" | "library.setAchievements" => {
                let declared = ctx.manifest.permissions.library.write.contains(&LibraryWriteScope::Achievements);
                self.need(ctx, call, declared, "library.write.achievements")?;
                let request = crate::achievement_import::request_of(&args)?;
                for game in &request.games {
                    self.need_visible(ctx, &game.key)?;
                }
                let (undo, counts) = self.library.set_achievements(ext_id, &request.label, request.games)?;
                if !undo.changes.is_empty() {
                    ctx.undo.push(undo).map_err(|e| e.to_string())?;
                }
                Ok(crate::achievement_import::answer(&counts, request.bulk))
            }
            "games.updateAchievements" | "library.updateAchievements" => {
                self.need_write(ctx, call, LibraryWriteScope::Unlocks)?;
                let request = crate::achievement_import::update_request_of(&args)?;
                self.need_visible(ctx, &request.key)?;
                let mut may_announce = || self.allow_unlock_notice(ext_id);
                let counts = self.library.update_achievements(ext_id, &request.key, request.achievements, &mut may_announce)?;
                Ok(json!({ "unlocked": counts.unlocked, "announced": counts.announced }))
            }
            "games.addSessions" | "library.addSessions" => {
                let declared = ctx.manifest.permissions.library.write.contains(&LibraryWriteScope::Playtime);
                self.need(ctx, call, declared, "library.write.playtime")?;
                let request = crate::play_history::request_of(&args)?;
                for game in &request.games {
                    self.need_visible(ctx, &game.key)?;
                }
                let (undo, counts) = self.library.add_sessions(ext_id, &request.label, request.games)?;
                if !undo.changes.is_empty() {
                    ctx.undo.push(undo).map_err(|e| e.to_string())?;
                }
                Ok(crate::play_history::answer(&counts))
            }
            "games.setArt" | "library.setArt" => {
                let declared = ctx.manifest.permissions.library.write.contains(&LibraryWriteScope::Art);
                self.need(ctx, call, declared, "library.write.art")?;
                let request = crate::art_import::request_of(&args)?;
                for game in &request.games {
                    self.need_visible(ctx, &game.key)?;
                }
                // Every file is checked before anything is written: a handle the
                // extension does not hold refuses the whole call.
                let mut gifts = Vec::with_capacity(request.games.len());
                for game in request.games {
                    let mut pictures = Vec::with_capacity(game.pictures.len());
                    for picture in game.pictures {
                        let source = match picture.source {
                            None => PictureSource::TakeBack,
                            Some((handle, rel)) => match ctx.fs.picture_file(&handle, &rel) {
                                Ok(Ok(file)) => PictureSource::File(file),
                                Ok(Err(why)) => PictureSource::Unusable(why),
                                Err(e) => return Err(format!("game \"{}\": {}: {e}", crate::manifest::shown(&game.key), picture.kind)),
                            },
                        };
                        pictures.push(GivenPicture { kind: picture.kind.to_owned(), source });
                    }
                    gifts.push(ArtGift { key: game.key, pictures });
                }
                let (undo, outcomes) = self.library.set_art(ext_id, &request.label, gifts)?;
                if !undo.changes.is_empty() {
                    ctx.undo.push(undo).map_err(|e| e.to_string())?;
                }
                Ok(crate::art_import::answer(&outcomes))
            }
            "games.createCategory" | "library.createCategory" => {
                // No new power under `categories`: adding a game to a new name makes one too.
                let declared = &ctx.manifest.permissions.library.write;
                let scope = if declared.contains(&LibraryWriteScope::Categories) || !declared.contains(&LibraryWriteScope::Structure) {
                    LibraryWriteScope::Categories
                } else {
                    LibraryWriteScope::Structure
                };
                self.need_write(ctx, call, scope)?;
                let name = structure::name_of(&args, "name", structure::MAX_NAME)?;
                let label = structure::label_of(&args, || format!("New category “{name}”"))?;
                let (undo, name) = self.library.create_category(ext_id, &label, &name)?;
                ctx.undo.push(undo).map_err(|e| e.to_string())?;
                Ok(json!({ "name": name }))
            }
            "games.renameCategory" | "library.renameCategory" => {
                self.need_write(ctx, call, LibraryWriteScope::Structure)?;
                // Any category the user has, whatever its name's length; the new name within the limit.
                let from = structure::name_of(&args, "from", MAX_EXISTING_NAME)?;
                let to = structure::name_of(&args, "to", structure::MAX_NAME)?;
                let label = structure::label_of(&args, || format!("Renamed category “{from}” to “{to}”"))?;
                let (undo, name) = self.library.rename_category(ext_id, &label, &from, &to)?;
                ctx.undo.push(undo).map_err(|e| e.to_string())?;
                Ok(json!({ "name": name }))
            }
            "games.deleteCategory" | "library.deleteCategory" => {
                self.need_write(ctx, call, LibraryWriteScope::Structure)?;
                let name = structure::name_of(&args, "name", MAX_EXISTING_NAME)?;
                let label = structure::label_of(&args, || format!("Deleted category “{name}”"))?;
                let Some(undo) = self.library.delete_category(ext_id, &label, &name)? else { return Ok(json!(false)) };
                ctx.undo.push(undo).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "games.createSmartGroup" | "library.createSmartGroup" => {
                self.need_write(ctx, call, LibraryWriteScope::Structure)?;
                let group = structure::smart_group_of(&args)?;
                let label = structure::label_of(&args, || format!("New smart category “{}”", group.name))?;
                let (undo, id) = self.library.create_smart_group(ext_id, &label, group)?;
                ctx.undo.push(undo).map_err(|e| e.to_string())?;
                Ok(json!({ "id": id }))
            }
            "games.deleteSmartGroup" | "library.deleteSmartGroup" => {
                self.need_write(ctx, call, LibraryWriteScope::Structure)?;
                let id = structure::name_of(&args, "id", structure::MAX_NAME)?;
                let label = structure::label_of(&args, || "Deleted a smart category".to_owned())?;
                let Some(undo) = self.library.delete_smart_group(ext_id, &label, &id)? else { return Ok(json!(false)) };
                ctx.undo.push(undo).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "games.createStatus" | "library.createStatus" => {
                self.need_write(ctx, call, LibraryWriteScope::Structure)?;
                let name = structure::name_of(&args, "name", structure::MAX_STATUS_NAME)?;
                let label = structure::label_of(&args, || format!("New status “{name}”"))?;
                let (undo, status) = self.library.create_status(ext_id, &label, &name)?;
                ctx.undo.push(undo).map_err(|e| e.to_string())?;
                serde_json::to_value(status).map_err(|e| e.to_string())
            }
            "games.addLocal" | "library.addLocal" => {
                self.need(
                    ctx,
                    call,
                    ctx.manifest.permissions.library.create.contains(&LibraryCreateScope::Sideload),
                    "library.create.sideload",
                )?;
                self.gestures.require(ext_id, gesture.as_ref(), "games.addLocal").map_err(|e| e.to_string())?;
                let mut spec: SideloadSpec = serde_json::from_value(args).map_err(|e| format!("invalid sideload spec: {e}"))?;
                // Verify executable resides inside the granted handle.
                let handle = HandleId(spec.handle_id.clone());
                let (_grant, abs_exe) = ctx.fs.resolve_confined_path(&handle, &spec.exe_path, true).map_err(|e| e.to_string())?;
                spec.exe_path = abs_exe.to_string_lossy().into_owned();
                if let Some(rel) = spec.work_dir.as_deref().filter(|r| !r.is_empty()) {
                    let (_grant, abs_dir) = ctx.fs.resolve_confined_path(&handle, rel, true).map_err(|e| e.to_string())?;
                    if !abs_dir.is_dir() {
                        return Err("workDir must be a folder".into());
                    }
                    spec.work_dir = Some(abs_dir.to_string_lossy().into_owned());
                }
                let key = self.library.add_local_game(ext_id, spec)?;
                Ok(json!({ "key": key }))
            }

            "games.findByPath" | "library.findByPath" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                let handle = req_handle(&args, "handle")?;
                let rel = opt_str(&args, "rel").unwrap_or("");
                let (_grant, path) = ctx.fs.resolve_confined_path(&handle, rel, false).map_err(|e| e.to_string())?;
                let mut keys = self.library.find_games_by_path(&path)?;
                keys.retain(|key| !self.hidden_to(ctx, key));
                Ok(json!(keys))
            }

            "store.sync" => {
                let lib_plugin = self.need_store(ctx, call)?;
                let raw = args.get("games").cloned().ok_or_else(|| "store.sync requires \"games\"".to_owned())?;
                if let Some((n, why)) = crate::store_sync::ignored_last_played(&raw).filter(|_| !call.private) {
                    let note = format!("store.sync: the lastPlayed of {n} game(s) was ignored, the rest synced: {why}");
                    log::info!("extension {ext_id}: {note}");
                    self.record_error(ext_id, &note);
                }
                let games: Vec<StoreGameEntry> = serde_json::from_value(raw).map_err(|e| format!("invalid store games: {e}"))?;
                let mut filtered: Vec<StoreGameEntry> =
                    games.into_iter().filter(|g| !ctx.removed_store_games.is_removed(&g.store_game_id)).collect();
                for entry in &mut filtered {
                    check_install_plan(entry, &lib_plugin.install)?;
                    if let Some(crate::InstallPlan::Handoff { uri, .. }) = &entry.install_plan {
                        if heronite_package::net::check(uri, &ctx.manifest.permissions.network.hosts).is_err() {
                            return Err("installPlan: the handoff host must be declared in [permissions.network] hosts".into());
                        }
                    }
                    check_cover(entry)?;
                    confine_rom(ctx, entry)?;
                }
                let report = self.library.sync_store_games(ext_id, &lib_plugin.store, filtered)?;
                serde_json::to_value(report).map_err(|e| e.to_string())
            }
            "store.removeOwned" => {
                let _lib_plugin = self.need_store(ctx, call)?;
                let keys: Vec<String> =
                    serde_json::from_value(args.get("keys").cloned().ok_or_else(|| "store.removeOwned requires \"keys\"".to_owned())?)
                        .map_err(|e| format!("invalid keys: {e}"))?;
                for k in &keys {
                    let _ = ctx.removed_store_games.mark_removed(k);
                }
                let removed = self.library.remove_owned_games(ext_id, keys)?;
                Ok(json!({ "removed": removed }))
            }
            "store.appName" => {
                let lib_plugin = self.need_store(ctx, call)?;
                let store_game_id = req_str(&args, "storeGameId")?;
                Ok(Value::String(ext_store_app_name(&lib_plugin.store, store_game_id)))
            }
            "games.selected" | "library.selected" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                let mut keys = self.library.selected_games()?;
                keys.retain(|key| !self.hidden_to(ctx, key));
                Ok(json!({ "keys": keys }))
            }
            "emulators.list" => {
                self.need_read(ctx, call, LibraryReadScope::Emulators)?;
                serde_json::to_value(self.library.list_emulators()?).map_err(|e| e.to_string())
            }

            "launch.start" => {
                self.need(ctx, call, ctx.manifest.permissions.launch.control, "launch.control")?;
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                self.library.launch_command(key)?;
                Ok(json!(true))
            }
            "launch.stop" => {
                self.need(ctx, call, ctx.manifest.permissions.launch.control, "launch.control")?;
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                self.library.stop_command(key)?;
                Ok(json!(true))
            }
            "launch.install" => {
                self.need(ctx, call, ctx.manifest.permissions.launch.control, "launch.control")?;
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                let game = self.library.get_game(key)?.ok_or_else(|| format!("no game {key} in the library"))?;
                if game.installed {
                    return Err(format!("{} is already installed", shown_title(&game)));
                }
                self.library.install_game(ext_id, key)?;
                Ok(json!(true))
            }
            "launch.uninstall" => {
                self.need(ctx, call, ctx.manifest.permissions.launch.control, "launch.control")?;
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                let game = self.library.get_game(key)?.ok_or_else(|| format!("no game {key} in the library"))?;
                if !game.installed {
                    return Err(format!("{} is not installed", shown_title(&game)));
                }
                self.library.uninstall_game(ext_id, key)?;
                Ok(json!(true))
            }
            "launch.running" => {
                self.need(ctx, call, ctx.manifest.permissions.launch.observe, "launch.observe")?;
                let mut keys = self.library.running_games()?;
                keys.retain(|key| !self.hidden_to(ctx, key));
                Ok(json!({ "keys": keys }))
            }

            "downloads.list" => {
                self.need(ctx, call, ctx.manifest.permissions.downloads.observe, "downloads.observe")?;
                let queue = self.library.downloads()?;
                let titles = read_active(&ctx.manifest, &ctx.grants, LibraryReadScope::Games);
                let reads_hidden = self.reads_hidden(&ctx.manifest, &ctx.grants);
                let own_pause = queue.paused_by(ext_id);
                let mut answer =
                    serde_json::to_value(queue.seen_by(titles, &|key| !reads_hidden && self.is_hidden(key))).map_err(|e| e.to_string())?;
                answer["ownPause"] = json!(own_pause);
                Ok(answer)
            }
            "downloads.pause" | "downloads.resume" => {
                self.need(ctx, call, ctx.manifest.permissions.downloads.control, "downloads.control")?;
                if !self.allow_download_control(ext_id) {
                    return Err(format!(
                        "downloads.pause and downloads.resume are limited to {DOWNLOADS_CONTROL_MAX} calls a minute: try again later"
                    ));
                }
                let changed =
                    if op == "downloads.pause" { self.library.pause_downloads(ext_id)? } else { self.library.resume_downloads(ext_id)? };
                Ok(json!(changed))
            }

            "system.hardware" => {
                self.need(ctx, call, ctx.manifest.permissions.system.hardware, "system.hardware")?;
                match self.library.hardware()? {
                    Some(info) => serde_json::to_value(info).map_err(|e| e.to_string()),
                    None => Ok(Value::Null),
                }
            }

            "images.palette" => {
                self.need(ctx, call, ctx.manifest.permissions.images.palette, "images.palette")?;
                self.need_read(ctx, call, LibraryReadScope::Art)?;
                let key = req_str(&args, "gameKey").or_else(|_| req_str(&args, "key"))?;
                self.need_visible(ctx, key)?;
                let Some(path) = self.library.cover_path(key)? else {
                    return Ok(Value::Null);
                };
                let pal = extract_from_path(&path).map_err(|e| format!("palette extraction failed: {e}"))?;
                Ok(json!({
                    "dominant": pal.dominant_hex(),
                    "vibrant": pal.vibrant_hex(),
                    "muted": pal.muted_hex(),
                    "accent": pal.accent_hex(),
                    "swatches": pal.swatches_hex(),
                }))
            }
            "images.render" => {
                self.need(ctx, call, ctx.manifest.permissions.images.render, "images.render")?;
                let src_path = if let Some(game_key) = opt_str(&args, "gameKey") {
                    self.need_read(ctx, call, LibraryReadScope::Art)?;
                    self.need_visible(ctx, game_key)?;
                    self.library.cover_path(game_key)?.ok_or_else(|| format!("game \"{game_key}\" has no cover image"))?
                } else {
                    let handle = req_handle(&args, "srcHandle")?;
                    let rel = req_str(&args, "srcRel")?;
                    ctx.fs.resolve_confined_path(&handle, rel, true).map_err(|e| e.to_string())?.1
                };
                let out_name = req_str(&args, "outputName")?;
                let parts = parse_relative_components(out_name).map_err(|e| e.to_string())?;
                if parts.len() != 1 {
                    return Err("images.render outputName must be a single safe filename".into());
                }
                let dst_dir = ctx.data_dir.join("cache");
                std::fs::create_dir_all(&dst_dir).map_err(|e| e.to_string())?;
                let dst_path = dst_dir.join(&parts[0]);

                let width = args.get("width").and_then(Value::as_u64).unwrap_or(512) as u32;
                let height = args.get("height").and_then(Value::as_u64).unwrap_or(512) as u32;
                let fit = match opt_str(&args, "fit").unwrap_or("cover") {
                    "contain" => RenderFit::Contain,
                    _ => RenderFit::Cover,
                };
                let format = match opt_str(&args, "format").unwrap_or("png") {
                    "webp" => RenderFormat::Webp,
                    "jpeg" | "jpg" => RenderFormat::Jpeg,
                    _ => RenderFormat::Png,
                };
                let spec = RenderSpec { width, height, fit, background: [0, 0, 0, 255], format };
                let out = render_to_file(&src_path, &dst_path, &spec).map_err(|e| format!("render failed: {e}"))?;
                Ok(json!({
                    "name": parts[0],
                    "width": out.width,
                    "height": out.height,
                    "bytes": out.bytes,
                }))
            }

            "text.cleanTitle" => {
                let raw = args
                    .as_str()
                    .or_else(|| opt_str(&args, "title"))
                    .or_else(|| opt_str(&args, "text"))
                    .ok_or_else(|| "text.cleanTitle requires a string".to_owned())?;
                let cleaned = heronite_data::text::title_key(raw);
                Ok(Value::String(cleaned))
            }
            "text.facetKey" => {
                let raw = args.as_str().or_else(|| opt_str(&args, "text")).ok_or_else(|| "text.facetKey requires a string".to_owned())?;
                Ok(Value::String(heronite_data::text::facet_key(raw)))
            }
            "text.sanitizeFilename" => {
                let raw =
                    args.as_str().or_else(|| opt_str(&args, "name")).ok_or_else(|| "text.sanitizeFilename requires a string".to_owned())?;
                Ok(Value::String(heronite_data::text::sanitize_filename(raw)))
            }

            "app.openMetadataEditor" => {
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                self.library.open_metadata_editor(key)?;
                Ok(json!(true))
            }
            "app.openCovers" => {
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                self.library.open_covers(key)?;
                Ok(json!(true))
            }
            "app.openGameSettings" => {
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                self.library.open_game_settings(key)?;
                Ok(json!(true))
            }
            "app.fetchMetadata" => {
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                self.library.fetch_metadata(key)?;
                Ok(json!(true))
            }
            "app.removeGame" => {
                self.need(ctx, call, ctx.manifest.permissions.library.remove, "library.remove")?;
                let key = req_str(&args, "key")?;
                self.need_visible(ctx, key)?;
                self.library.get_game(key)?.ok_or_else(|| format!("no game {key} in the library"))?;
                self.library.remove_game(ext_id, key)?;
                Ok(json!(true))
            }
            "app.navigate" => {
                let route = req_str(&args, "route")?;
                if let Some(key) = route.strip_prefix("game:") {
                    self.need_visible(ctx, key)?;
                }
                self.library.navigate(route)?;
                Ok(json!(true))
            }
            "app.capabilities" => Ok(crate::desktop::capabilities()),
            "app.view" | "app.setView" | "app.runAction" => {
                self.need(ctx, call, ctx.manifest.permissions.ui.desktop, "ui.desktop")?;
                match op {
                    "app.view" => return Ok(json!(self.library.desktop_view()?)),
                    "app.setView" => self.library.set_view(ext_id, crate::desktop::ViewPatch::parse(args)?)?,
                    _ => self.library.run_action(ext_id, crate::desktop::action(req_str(&args, "id")?)?)?,
                }
                Ok(json!(true))
            }
            "app.info" => {
                let mut info = self.library.app_info()?;
                info.route = info.route.map(|route| crate::events::route_seen_by(&route, ext_id));
                serde_json::to_value(info).map_err(|e| e.to_string())
            }
            "app.setGridPolicy" | "layout.setGridPolicy" => {
                self.need(ctx, call, ctx.manifest.permissions.ui.layout, "ui.layout")?;
                let patch: GridPolicyPatch = serde_json::from_value(args).map_err(|e| format!("invalid grid policy: {e}"))?;
                self.library.set_grid_policy(ext_id, patch)?;
                Ok(json!(true))
            }
            "app.startWebLogin" | "auth.webLogin" => {
                let login_id = req_str(&args, "id").or_else(|_| req_str(&args, "loginId"))?;
                let spec = ctx
                    .manifest
                    .permissions
                    .auth
                    .web_login
                    .iter()
                    .find(|w| w.id == login_id)
                    .ok_or_else(|| format!("unknown web_login \"{login_id}\""))?;
                self.gate(ctx, call, &format!("auth.web_login.{login_id}"))?;
                self.library.start_web_login(
                    ext_id,
                    WebLoginRequest {
                        login_id: spec.id.clone(),
                        start_url: spec.start.clone(),
                        done_url: spec.done.clone(),
                        session_for: spec.session_for.clone(),
                    },
                )?;
                Ok(json!(true))
            }
            "notify" | "notify.send" | "ui.notify" | "app.notify" => {
                let message =
                    args.as_str().or_else(|| opt_str(&args, "message")).ok_or_else(|| "notify requires a \"message\"".to_owned())?;
                let action = notify_action(&ctx.manifest, args.get("action"))?;
                let wants_system = match args.get("system") {
                    None | Some(Value::Null) => false,
                    Some(v) => v.as_bool().ok_or("system is true or false")?,
                };
                if wants_system {
                    if !ctx.manifest.permissions.ui.notifications {
                        return Err("system: true needs [permissions.ui] notifications = true in the manifest".into());
                    }
                    self.gate(ctx, call, "ui.notifications")?;
                }
                if !self.allow_rate(ext_id, "notify", NOTIFY_BURST, NOTIFY_PER_SEC) {
                    return Err("too many notifications: wait a moment before showing another".into());
                }
                // Past its own rate the toast still shows, and the call
                // still answers true: only the system's notification is left out.
                let system = wants_system && self.allow_rate(ext_id, "notify.system", 1.0, SYSTEM_NOTIFY_PER_SEC);
                if wants_system && !system {
                    log::debug!("extensions: {ext_id}: a system notification within 30 seconds of the last one shows as a toast only");
                }
                let title = opt_str(&args, "title").map(|s| clip(&heronite_package::id::one_line(&scrub(s)), MAX_NOTIFY_TITLE));
                let tone: Tone = args.get("tone").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or(Tone::Neutral);
                let message = clip(&heronite_package::id::one_line(&scrub(message)), MAX_NOTIFY_MESSAGE);
                self.library.notify(ext_id, NotificationRequest { title, message, tone, action, system })?;
                Ok(json!(true))
            }
            "ui.copy" => {
                let request = copy_request(&args)?;
                self.library.copy_text(ext_id, request)?;
                Ok(json!(true))
            }
            "ui.openSurface" => {
                let surface = args
                    .as_str()
                    .or_else(|| opt_str(&args, "surface"))
                    .ok_or_else(|| "ui.openSurface requires a \"surface\"".to_owned())?;
                crate::manifest::handler_name("surface", surface).map_err(|e| e.to_string())?;
                let props = args.get("props").cloned().unwrap_or(Value::Null);
                if serde_json::to_vec(&props).map_or(true, |b| b.len() > MAX_SURFACE_PROPS) {
                    return Err(format!("props are larger than {MAX_SURFACE_PROPS} bytes"));
                }
                self.library.open_surface(ext_id, surface, props)?;
                Ok(json!(true))
            }
            "ui.confirm" | "ui.prompt" | "ui.choose" => self.ask_user(ctx, call, op, &args),
            "auth.openBrowser" => {
                self.need(ctx, call, ctx.manifest.permissions.auth.oauth, "auth.oauth")?;
                let url =
                    args.as_str().or_else(|| opt_str(&args, "url")).ok_or_else(|| "auth.openBrowser requires a \"url\"".to_owned())?;
                let url = check_browser_url(url)?;
                self.library.open_url(ext_id, &url)?;
                Ok(json!(true))
            }
            "log.info" | "log.warn" | "log.error" | "log.debug" => {
                if call.private || !self.allow_rate(ext_id, "log", LOG_BURST, LOG_PER_SEC) {
                    return Ok(Value::Null);
                }
                let msg = args.as_str().or_else(|| opt_str(&args, "message")).unwrap_or("");
                let clean = clip(&heronite_package::id::one_line(&scrub(msg)), MAX_LOG_LINE);
                match op {
                    "log.error" => log::error!("ext[{ext_id}]: {clean}"),
                    "log.warn" => log::warn!("ext[{ext_id}]: {clean}"),
                    "log.debug" => log::debug!("ext[{ext_id}]: {clean}"),
                    _ => log::info!("ext[{ext_id}]: {clean}"),
                }
                Ok(Value::Null)
            }

            "assets.list" => assets_list(ctx),
            "assets.readText" => {
                let (path, name) =
                    asset_file(ctx, req_str(&args, "name").or_else(|_| args.as_str().ok_or("assets.readText requires a name"))?)?;
                let bytes = read_asset(&path, &name)?;
                String::from_utf8(bytes).map(Value::String).map_err(|_| format!("asset \"{name}\" is not UTF-8 text"))
            }
            "assets.readBytes" => {
                let (path, name) =
                    asset_file(ctx, req_str(&args, "name").or_else(|_| args.as_str().ok_or("assets.readBytes requires a name"))?)?;
                Ok(Value::String(BASE64.encode(read_asset(&path, &name)?)))
            }
            _ => Err(format!("{op}: unknown host operation")),
        }
    }

    /// A HUI `http` effect of `ext_id`'s surface: the same request a script's
    /// `http.fetch` sends (`{ url, method?, headers?, body?, timeoutMs?, redirect? }`),
    /// under the same hosts, rate and budget, answered as
    /// `{ status, headers, body, url }`. Blocking: a worker thread's.
    pub fn effect_http(&self, ext_id: &str, request: Value) -> Result<Value, String> {
        let ctx = self.context(ext_id).ok_or_else(|| format!("{ext_id} is not enabled"))?;
        let call = CallCtx { invocation: 0, gesture: None, budget: Arc::new(CallBudget::default()), private: false };
        self.handle_http(&ctx, None, request, false, &call)
    }

    fn handle_http(
        &self,
        ctx: &ExtRuntimeContext,
        forced_method: Option<HttpMethod>,
        args: Value,
        local: bool,
        call: &CallCtx,
    ) -> Result<Value, String> {
        let url = args.as_str().or_else(|| opt_str(&args, "url")).ok_or_else(|| "http call requires \"url\"".to_owned())?.to_owned();
        let method = match forced_method {
            Some(m) => m,
            None => HttpMethod::parse(opt_str(&args, "method").unwrap_or("GET"))?,
        };
        let as_bytes = match opt_str(&args, "responseType").unwrap_or("text") {
            "text" | "json" => false,
            "bytes" | "base64" => true,
            other => return Err(format!("responseType \"{}\" is not text or bytes", crate::manifest::shown(other))),
        };
        let mut headers = BTreeMap::new();
        if let Some(obj) = args.get("headers").and_then(Value::as_object) {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    headers.insert(k.clone(), s.to_owned());
                }
            }
        }
        let body = match args.get("body") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_bytes().to_vec()),
            Some(other) => {
                headers.entry("Content-Type".into()).or_insert_with(|| "application/json".into());
                Some(serde_json::to_vec(other).map_err(|e| e.to_string())?)
            }
        };
        let session_id = opt_str(&args, "sessionId").or_else(|| opt_str(&args, "session")).map(str::to_owned);
        if let Some(sid) = &session_id {
            // So removing the extension can delete the cookies of this session too.
            if sid.len() > 64 || sid.chars().any(char::is_control) {
                return Err("sessionId is at most 64 characters, on one line".into());
            }
            ctx.secret_registry.add_session(sid).map_err(|e| e.to_string())?;
        }
        let timeout = args.get("timeoutMs").and_then(Value::as_u64).map(Duration::from_millis);
        let redirect = match args.get("redirect") {
            None | Some(Value::Null) => RedirectMode::Follow,
            Some(v) => RedirectMode::parse(v.as_str().ok_or("redirect is \"follow\" or \"manual\"")?)?,
        };
        let req = HttpRequest { method, url, headers, body, session_id, timeout, redirect };
        let budget = &*call.budget;

        let resp = if local {
            // The local network is its own optional permission.
            self.gate(ctx, call, "network.local")?;
            ctx.local_http.send(&req, budget).map_err(|e| e.to_string())?
        } else {
            if let Some(key) = ctx.public_http.optional_key_for(&req.url) {
                self.gate(ctx, call, &key)?;
            }
            if ctx.public_http.cookies_pending() && call.gesture.is_some() {
                // Without the jar the request still goes: only a yes turns it on.
                let _ = self.gate(ctx, call, "network.cookies");
            }
            ctx.public_http.send(&req, budget)?
        };
        let (body, encoding) = if as_bytes { (BASE64.encode(&resp.body), "base64") } else { (resp.body_text(), "utf8") };
        Ok(json!({
            "status": resp.status,
            "headers": resp.headers,
            "body": body,
            "encoding": encoding,
            "url": resp.url,
        }))
    }

    fn pick_path(&self, ctx: &ExtRuntimeContext, call: &CallCtx, args: &Value) -> Result<Value, String> {
        let pick_id =
            args.as_str().or_else(|| opt_str(args, "pickId")).or_else(|| opt_str(args, "pick")).ok_or("files.pick requires a pickId")?;
        let pick = ctx
            .manifest
            .permissions
            .files
            .pick(pick_id)
            .ok_or_else(|| format!("the manifest declares no pick \"{}\"", crate::manifest::shown(pick_id)))?;
        self.gate(ctx, call, &format!("files.pick.{}", pick.id))?;
        let filters = filters_of(args.get("filters"))?;
        let title = opt_str(args, "title").map(|t| clip(&heronite_package::id::one_line(&scrub(t)), MAX_NOTIFY_TITLE));
        let grant_parent = pick.grant == FileGrantTarget::Parent;
        let request = PickRequest { pick_id: pick.id.clone(), kind: pick.kind, filters, title, grant_parent };
        let chosen = {
            let _waiting = waiting_for_user(call.invocation);
            self.library.pick_path(&ctx.manifest.id, request)?
        };
        let Some(chosen) = chosen else {
            return Ok(Value::Null);
        };
        // What was chosen is what the pick says (never the other kind), and real.
        // Parent picks inspect the raw path first so a symlink cannot redirect the granted folder.
        let (granted, handle_path) = if grant_parent {
            let meta = std::fs::symlink_metadata(&chosen).map_err(|e| format!("the chosen path cannot be used: {e}"))?;
            if !meta.file_type().is_symlink() && !meta.is_file() {
                return Err(format!("pick \"{}\" is for a file, and what was chosen is not", pick.id));
            }
            let granted = ctx.grants.grant_pick(&ctx.manifest, &pick.id, &chosen, None, None).map_err(|e| e.to_string())?;
            let folder = ctx.grants.handle(&granted.handle).map(|g| g.path).unwrap_or(chosen);
            (granted, folder)
        } else {
            let path = std::fs::canonicalize(&chosen).map_err(|e| format!("the chosen path cannot be used: {e}"))?;
            let kind_ok = match pick.kind {
                PickKind::Folder => path.is_dir(),
                PickKind::File => path.is_file(),
            };
            if !kind_ok {
                let wanted = if pick.kind == PickKind::Folder { "a folder" } else { "a file" };
                return Err(format!("pick \"{}\" is for {wanted}, and what was chosen is not", pick.id));
            }
            let granted = ctx.grants.grant_pick(&ctx.manifest, &pick.id, &path, None, None).map_err(|e| e.to_string())?;
            (granted, path)
        };
        let mut answer = json!({
            "handle": granted.handle.0,
            "name": handle_path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            "kind": crate::manifest::enum_text(&pick.granted_kind()),
            "access": pick.access.text(),
        });
        if let Some(rel) = granted.rel {
            answer["rel"] = json!(rel);
        }
        Ok(answer)
    }

    fn save_as(&self, ctx: &ExtRuntimeContext, call: &CallCtx, args: &Value) -> Result<Value, String> {
        self.need(ctx, call, ctx.manifest.permissions.files.export, "files.export")?;
        let name = req_str(args, "suggestedName")?;
        let parts = parse_relative_components(name).map_err(|e| e.to_string())?;
        if parts.len() != 1 {
            return Err("suggestedName must be a file name, not a path".into());
        }
        let content: Vec<u8> = match (args.get("text"), args.get("bytes")) {
            (Some(Value::String(t)), None) => t.clone().into_bytes(),
            (None, Some(Value::String(b))) => BASE64.decode(b.trim()).map_err(|_| "bytes is not base64".to_owned())?,
            _ => return Err("files.saveAs needs either \"text\" or \"bytes\" (base64)".into()),
        };
        if content.len() > MAX_WRITE_BYTES {
            return Err(format!("the file is larger than {MAX_WRITE_BYTES} bytes"));
        }
        let request = SaveAsRequest {
            suggested_name: parts[0].clone(),
            filters: filters_of(args.get("filters"))?,
            title: opt_str(args, "title").map(|t| clip(&heronite_package::id::one_line(&scrub(t)), MAX_NOTIFY_TITLE)),
        };
        let dest = {
            let _waiting = waiting_for_user(call.invocation);
            self.library.save_as(&ctx.manifest.id, request)?
        };
        let Some(dest) = dest else {
            return Ok(Value::Null);
        };
        if dest.is_dir() || dest.file_name().is_none() {
            return Err("the chosen place is not a file".into());
        }
        heronite_data::temps::write_atomic(&dest, &content, None).map_err(|e| format!("cannot save the file: {e}"))?;
        Ok(json!({ "name": dest.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()), "bytes": content.len() }))
    }

    /// `ui.confirm`, `ui.prompt`, `ui.choose`: asks the user and waits for the
    /// answer (`true`/`false`, the text or `null`, the item's id or `null`).
    /// One question of an extension at a time.
    fn ask_user(&self, ctx: &ExtRuntimeContext, call: &CallCtx, op: &str, args: &Value) -> Result<Value, String> {
        let question = question_of(op, args)?;
        let ext_id = &ctx.manifest.id;
        if !self.questions.lock().insert(ext_id.clone()) {
            return Err("another question of this extension is open: wait for its answer".into());
        }
        let _open = OpenQuestion { questions: &self.questions, ext_id };
        let answer = {
            let _waiting = waiting_for_user(call.invocation);
            self.library.ask_user(ext_id, question.clone())?
        };
        Ok(answer_value(&question.kind, answer))
    }

    fn need_secrets(&self, ctx: &ExtRuntimeContext, call: &CallCtx) -> Result<(), String> {
        self.need(ctx, call, ctx.manifest.permissions.auth.secrets, "auth.secrets")
    }

    fn need_store<'a>(&self, ctx: &'a ExtRuntimeContext, call: &CallCtx) -> Result<&'a crate::manifest::LibraryPlugin, String> {
        self.need(ctx, call, ctx.manifest.permissions.library.store, "library.store")?;
        ctx.manifest.library.as_ref().ok_or_else(|| "manifest has no [library] table".to_owned())
    }

    fn call_ctx(&self, ext_id: &str, invocation: u64) -> CallCtx {
        CallCtx {
            invocation,
            gesture: self.gestures.current_for(ext_id, invocation),
            budget: self.budget_for(ext_id, invocation),
            private: false,
        }
    }
}

impl HostBroker for RuntimeBroker {
    fn handle_call(&self, ext_id: &str, op: &str, args: Value) -> Result<Value, String> {
        self.handle_call_in(ext_id, op, args, 0)
    }

    fn handle_call_in(&self, ext_id: &str, op: &str, args: Value, invocation: u64) -> Result<Value, String> {
        let Some(ctx) = self.context(ext_id) else {
            return Err(format!("extension \"{ext_id}\" is not registered with RuntimeBroker"));
        };
        let call = self.call_ctx(ext_id, invocation);
        debug_assert_eq!(call.invocation, invocation);
        match self.dispatch(&ctx, op, args, &call) {
            Ok(v) => Ok(v),
            Err(e) => {
                let clean = scrub(&e);
                self.record_error(ext_id, &format!("{op}: {clean}"));
                Err(clean)
            }
        }
    }

    fn handle_private_call_in(&self, ext_id: &str, op: &str, args: Value, invocation: u64) -> Result<Value, String> {
        let ctx = self.context(ext_id).ok_or("The store is no longer available.")?;
        let mut call = self.call_ctx(ext_id, invocation);
        call.private = true;
        self.dispatch(&ctx, op, args, &call).map_err(|_| "The store download request failed.".to_owned())
    }

    fn invocation_ended(&self, ext_id: &str, invocation: u64) {
        if invocation == 0 {
            return;
        }
        self.budgets.lock().remove(&(ext_id.to_owned(), invocation));
        self.gestures.clear_for(ext_id, invocation);
    }

    fn dismiss_user_waits(&self, ext_id: &str) {
        self.library.dismiss_user_waits(ext_id);
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| format!("missing required string argument \"{key}\""))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn req_handle(args: &Value, key: &str) -> Result<HandleId, String> {
    Ok(HandleId(req_str(args, key)?.to_owned()))
}

/// How a refusal names `game`: its title, else its key.
fn shown_title(game: &GameRecord) -> &str {
    if game.title.trim().is_empty() {
        &game.key
    } else {
        &game.title
    }
}

pub(crate) fn needs_gesture(op: &str) -> bool {
    matches!(
        op,
        "app.openMetadataEditor"
            | "app.openCovers"
            | "app.openGameSettings"
            | "app.fetchMetadata"
            | "app.navigate"
            | "app.runAction"
            | "app.setView"
            | "app.startWebLogin"
            | "auth.webLogin"
            | "launch.start"
            | "launch.stop"
            | "launch.install"
            | "launch.uninstall"
            | "games.renameCategory"
            | "library.renameCategory"
            | "games.deleteCategory"
            | "library.deleteCategory"
            | "app.removeGame"
            | "ui.openSurface"
            | "ui.confirm"
            | "ui.prompt"
            | "ui.choose"
            | "ui.copy"
            | "files.pick"
            | "files.saveAs"
            | "auth.openBrowser"
    )
}

/// Marks an extension's question open while it lives.
struct OpenQuestion<'a> {
    questions: &'a Mutex<BTreeSet<String>>,
    ext_id: &'a str,
}

impl Drop for OpenQuestion<'_> {
    fn drop(&mut self) {
        self.questions.lock().remove(self.ext_id);
    }
}

/// The text `key` of `args`: required, at most `max` characters, no control
/// or invisible characters (line breaks only when `newlines`).
fn question_text(args: &Value, key: &str, max: usize, newlines: bool) -> Result<String, String> {
    match args.get(key) {
        Some(Value::String(s)) => heronite_package::id::check_text(key, s, max, newlines).map(|()| s.clone()),
        None | Some(Value::Null) => Err(format!("missing required string argument \"{key}\"")),
        Some(_) => Err(format!("{key} is not a string")),
    }
}

/// [`question_text`] for a text that may be left out (an empty one is left out).
fn opt_question_text(args: &Value, key: &str, max: usize, newlines: bool) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(_) => question_text(args, key, max, newlines).map(Some),
    }
}

/// The question `op` asks with `args`, checked: what breaks a limit is
/// refused, as a HUI frame is.
fn question_of(op: &str, args: &Value) -> Result<Question, String> {
    if !args.is_object() {
        return Err(format!("{op} takes an object such as {{ title, message }}"));
    }
    let title = question_text(args, "title", MAX_QUESTION_TITLE, false)?;
    let message = opt_question_text(args, "message", MAX_QUESTION_MESSAGE, true)?;
    let button = |key| opt_question_text(args, key, MAX_QUESTION_BUTTON, false);
    let kind = match op {
        "ui.confirm" => QuestionKind::Confirm {
            confirm: button("confirm")?,
            cancel: button("cancel")?,
            danger: match args.get("danger") {
                None | Some(Value::Null) => false,
                Some(v) => v.as_bool().ok_or("danger is true or false")?,
            },
        },
        "ui.prompt" => {
            let value = match args.get("value") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) if s.is_empty() => String::new(),
                Some(_) => question_text(args, "value", MAX_PROMPT_TEXT, false)?,
            };
            QuestionKind::Prompt {
                label: button("label")?,
                value,
                placeholder: opt_question_text(args, "placeholder", MAX_PROMPT_PLACEHOLDER, false)?,
                confirm: button("confirm")?,
                cancel: button("cancel")?,
            }
        }
        _ => QuestionKind::Choose { items: choices_of(args.get("items"))?, cancel: button("cancel")? },
    };
    Ok(Question { title, message, kind })
}

/// `ui.choose`'s `items`: 1 to [`MAX_CHOICES`] of `{ id, label, description? }`, ids unique.
fn choices_of(items: Option<&Value>) -> Result<Vec<QuestionChoice>, String> {
    let list = items.and_then(Value::as_array).ok_or("items is a list of { id, label, description? }")?;
    if list.is_empty() || list.len() > MAX_CHOICES {
        return Err(format!("items holds 1 to {MAX_CHOICES} items"));
    }
    let mut ids = BTreeSet::new();
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let id = question_text(item, "id", MAX_CHOICE_ID, false).map_err(|e| format!("an item's {e}"))?;
        if !ids.insert(id.clone()) {
            return Err(format!("two items have the id \"{id}\""));
        }
        let label = question_text(item, "label", MAX_CHOICE_LABEL, false).map_err(|e| format!("item \"{id}\": {e}"))?;
        let description =
            opt_question_text(item, "description", MAX_CHOICE_DESCRIPTION, false).map_err(|e| format!("item \"{id}\": {e}"))?;
        out.push(QuestionChoice { id, label, description });
    }
    Ok(out)
}

/// What the script gets for `answer`: `ui.confirm` `true` or `false`,
/// `ui.prompt` the text (one line, cleaned, clipped) or `null`, `ui.choose`
/// the id of an item it offered or `null`.
fn answer_value(kind: &QuestionKind, answer: QuestionAnswer) -> Value {
    match (kind, answer) {
        (QuestionKind::Confirm { .. }, answer) => json!(answer == QuestionAnswer::Confirmed),
        (QuestionKind::Prompt { .. }, QuestionAnswer::Text(text)) => {
            let clean: String = text.chars().filter(|c| !c.is_control() && !heronite_package::id::is_format_char(*c)).collect();
            json!(clip(&clean, MAX_PROMPT_TEXT))
        }
        (QuestionKind::Choose { items, .. }, QuestionAnswer::Chosen(id)) if items.iter().any(|i| i.id == id) => json!(id),
        _ => Value::Null,
    }
}

/// `ui.copy`'s `{ text, label? }`, checked: `text` is any text of at most
/// [`MAX_COPY_TEXT`] characters with no control character but line breaks
/// and tabs; `label` is one line, as a HUI text.
fn copy_request(args: &Value) -> Result<CopyRequest, String> {
    if !args.is_object() {
        return Err("ui.copy takes an object such as { text, label }".into());
    }
    let text = match args.get("text") {
        Some(Value::String(t)) => t,
        None | Some(Value::Null) => return Err("missing required string argument \"text\"".into()),
        Some(_) => return Err("text is not a string".into()),
    };
    if text.is_empty() {
        return Err("text is empty".into());
    }
    if text.chars().count() > MAX_COPY_TEXT {
        return Err(format!("text is longer than {MAX_COPY_TEXT} characters"));
    }
    if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err("text has control characters other than line breaks and tabs".into());
    }
    let label = opt_question_text(args, "label", MAX_COPY_LABEL, false)?;
    Ok(CopyRequest { text: text.clone(), label })
}

/// `ui.notify`'s `action` (`{ label, command, args? }`), checked: `command`
/// must be one of the extension's `[[contributes.commands]]`.
fn notify_action(m: &Manifest, action: Option<&Value>) -> Result<Option<NotificationAction>, String> {
    let Some(action) = action.filter(|a| !a.is_null()) else { return Ok(None) };
    if !action.is_object() {
        return Err("action is { label, command, args? }".into());
    }
    let label = question_text(action, "label", MAX_ACTION_LABEL, false).map_err(|e| format!("action: {e}"))?;
    let command = req_str(action, "command").map_err(|e| format!("action: {e}"))?;
    if !m.contributes.commands.iter().any(|c| c.id == command) {
        return Err(format!("action: \"{}\" is not one of the extension's [[contributes.commands]]", crate::manifest::shown(command)));
    }
    let args = action.get("args").cloned().unwrap_or(Value::Null);
    if serde_json::to_vec(&args).map_or(true, |b| b.len() > MAX_ACTION_ARGS) {
        return Err(format!("action: args are larger than {MAX_ACTION_ARGS} bytes"));
    }
    Ok(Some(NotificationAction { label, command: command.to_owned(), args }))
}

fn optional_approved(ctx: &ExtRuntimeContext, key: &str) -> bool {
    ctx.grants.is_optional_approved(key) || crate::manifest::list_key_of(key).is_some_and(|list| ctx.grants.is_optional_approved(list))
}

fn describe_key(m: &Manifest, key: &str) -> (String, RiskLevel) {
    permissions::summary(m)
        .into_iter()
        .find(|i| i.key.split(':').next() == Some(key))
        .map_or_else(|| (key.to_owned(), RiskLevel::Medium), |i| (i.title, i.level))
}

fn is_synced(m: &Manifest, key: &str, scope: DataScope) -> bool {
    m.data_key(key).is_some_and(|d| d.sync && d.scope == scope)
}

/// The arguments of `data.setMany` as a [`DataBatch`]: `global`, `games`,
/// `lists` and `replace`, each optional.
fn data_batch(args: &Value) -> Result<DataBatch, String> {
    let field = |name: &str| args.get(name).filter(|v| !v.is_null());
    let object = |name: &str, v: &Value| -> Result<BTreeMap<String, Value>, String> {
        let map = v.as_object().ok_or_else(|| format!("data.setMany: \"{name}\" is an object"))?;
        Ok(map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
    };
    let mut batch = DataBatch::default();
    if let Some(v) = field("global") {
        batch.global = object("global", v)?;
    }
    if let Some(v) = field("games") {
        for (game_key, values) in object("games", v)? {
            let at = format!("games[\"{}\"]", crate::manifest::shown(&game_key));
            batch.games.insert(game_key, object(&at, &values)?);
        }
    }
    if let Some(v) = field("lists") {
        for (list, keys) in object("lists", v)? {
            let at = || format!("data.setMany: lists[\"{}\"] is a list of game keys", crate::manifest::shown(&list));
            let keys =
                keys.as_array().ok_or_else(at)?.iter().map(|k| k.as_str().map(str::to_owned).ok_or_else(at)).collect::<Result<_, _>>()?;
            batch.lists.insert(list, keys);
        }
    }
    if let Some(v) = field("replace") {
        let keys = v.as_array().ok_or("data.setMany: \"replace\" is a list of keys")?;
        for key in keys {
            batch.replace.insert(key.as_str().ok_or("data.setMany: \"replace\" is a list of keys")?.to_owned());
        }
    }
    Ok(batch)
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn filters_of(value: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else { return Ok(Vec::new()) };
    let list = value.as_array().ok_or("filters is a list of file extensions")?;
    if list.len() > 16 {
        return Err("more than 16 filters".into());
    }
    list.iter()
        .map(|f| {
            let ext = f.as_str().map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase()).unwrap_or_default();
            if (1..=10).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
                Ok(ext)
            } else {
                Err("a filter is a file extension such as \"zip\"".to_owned())
            }
        })
        .collect()
}

fn check_browser_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    if url.len() > 2048 || !heronite_package::id::https_url(url) {
        return Err("auth.openBrowser opens https addresses only".into());
    }
    let parsed = url::Url::parse(url).map_err(|_| "not an address".to_owned())?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("auth.openBrowser opens https addresses with a host and no user name or password".into());
    }
    Ok(parsed.to_string())
}

/// Sets where the ROM of an `emulator` entry is: `rom_path` inside the granted
/// folder `handle_id`, as `games.addLocal` checks a program's (no `..`, no
/// absolute path, no link), whether or not the file is there yet.
fn confine_rom(ctx: &ExtRuntimeContext, entry: &mut StoreGameEntry) -> Result<(), String> {
    let StoreLaunchKind::Emulator { handle_id, rom_path, rom_file, .. } = &mut entry.launch else { return Ok(()) };
    let shown = crate::manifest::shown;
    let fail = |why: &str| format!("game \"{}\": rom_path \"{}\": {why}", shown(&entry.store_game_id), shown(rom_path));
    if parse_relative_components(rom_path).is_ok_and(|parts| parts.is_empty()) {
        return Err(fail("names no file in the folder"));
    }
    let (_grant, path) = ctx.fs.resolve_confined_path(&HandleId(handle_id.clone()), rom_path, false).map_err(|e| fail(&e.to_string()))?;
    *rom_file = Some(path);
    Ok(())
}

fn asset_file(ctx: &ExtRuntimeContext, name: &str) -> Result<(PathBuf, String), String> {
    let dir = ctx.package_dir.as_deref().ok_or("this extension has no package folder")?;
    let name = name.trim_start_matches('/').to_owned();
    let path = asset_path(dir, &name).ok_or_else(|| format!("the package has no asset \"{}\"", crate::manifest::shown(&name)))?;
    Ok((path, name))
}

fn read_asset(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_ASSET_READ {
        return Err(format!("asset \"{name}\" is larger than {MAX_ASSET_READ} bytes"));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

fn assets_list(ctx: &ExtRuntimeContext) -> Result<Value, String> {
    let Some(dir) = ctx.package_dir.as_deref() else { return Ok(json!([])) };
    let mut out = Vec::new();
    collect_assets(&dir.join(ASSETS_DIR), "", &mut out);
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    out.truncate(MAX_ASSET_LIST);
    Ok(Value::Array(out))
}

fn collect_assets(dir: &Path, prefix: &str, out: &mut Vec<Value>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else { continue };
        if name.starts_with('.') || kind.is_symlink() || out.len() >= MAX_ASSET_LIST * 2 {
            continue;
        }
        let rel = format!("{prefix}{name}");
        if kind.is_dir() {
            collect_assets(&entry.path(), &format!("{rel}/"), out);
        } else if let Some(asset) = asset_kind(&format!("{ASSETS_DIR}/{rel}")) {
            let size = entry.metadata().map_or(0, |m| m.len());
            out.push(json!({ "name": rel, "size": size, "kind": format!("{asset:?}").to_ascii_lowercase() }));
        }
    }
}

/// Runs its closure when dropped: what a call undoes however it ends.
struct Released<F: FnMut()>(F);

impl<F: FnMut()> Drop for Released<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// Notes a use at `now` in `times` (the uses of the last `window`, oldest
/// first), unless there were `max` of them already.
fn take_from_window(times: &mut VecDeque<Instant>, now: Instant, max: usize, window: Duration) -> bool {
    while times.front().is_some_and(|t| now.saturating_duration_since(*t) >= window) {
        times.pop_front();
    }
    if times.len() >= max {
        return false;
    }
    times.push_back(now);
    true
}

pub(crate) fn read_active(m: &Manifest, grants: &GrantStore, scope: LibraryReadScope) -> bool {
    if !m.permissions.library.read.contains(&scope) {
        return false;
    }
    let key = format!("library.read.{}", crate::manifest::enum_text(&scope));
    !m.permissions.covers_optional(&key) || grants.is_optional_approved(&key)
}

/// `g` as the extension of `m` may see it: what its read scopes (the ones in
/// force) do not cover is taken out, and a hidden game is not shown at all
/// unless it `reads_hidden` ([`RuntimeBroker::reads_hidden`]).
pub(crate) fn redact_for(m: &Manifest, grants: &GrantStore, reads_hidden: bool, mut g: GameRecord) -> Option<GameRecord> {
    let has = |scope| read_active(m, grants, scope);
    if g.hidden && !reads_hidden {
        return None;
    }
    if !has(LibraryReadScope::Playtime) {
        g.playtime_mins = None;
    }
    if !has(LibraryReadScope::Activity) {
        g.last_played = None;
    }
    if !has(LibraryReadScope::Notes) {
        g.notes = None;
    }
    if !has(LibraryReadScope::Paths) {
        g.install_path = None;
    }
    if !has(LibraryReadScope::Art) {
        g.cover_path = None;
    }
    Some(g)
}

fn needed_write_scopes(changes: &[LibraryChange]) -> BTreeSet<LibraryWriteScope> {
    let mut out = BTreeSet::new();
    for ch in changes {
        if ch.status.is_some() {
            out.insert(LibraryWriteScope::Status);
        }
        if !ch.add_categories.is_empty() || !ch.remove_categories.is_empty() {
            out.insert(LibraryWriteScope::Categories);
        }
        if ch.favourite.is_some() {
            out.insert(LibraryWriteScope::Favourite);
        }
        if ch.rating.is_some() {
            out.insert(LibraryWriteScope::Rating);
        }
        if ch.notes.is_some() {
            out.insert(LibraryWriteScope::Notes);
        }
        if !ch.metadata.is_empty() {
            out.insert(LibraryWriteScope::Metadata);
        }
        if ch.hidden.is_some() {
            out.insert(LibraryWriteScope::Hidden);
        }
    }
    out
}

#[cfg(test)]
#[path = "broker_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "broker_structure_tests.rs"]
mod structure_tests;
