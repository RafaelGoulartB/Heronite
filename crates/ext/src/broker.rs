//! Unified [`RuntimeBroker`] implementing [`crate::supervisor::HostBroker`].
//!
//! Routes every `ctx.*` host call from `heronite-ext-host` through manifest
//! permission checks, scope redaction, [`GestureGuard`], rate/byte budgets,
//! activity stats recording, and the concrete brokers (network, filesystem,
//! KV/settings/secrets, published data store, image tools, text helpers, and
//! [`LibraryHost`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use heronite_images::palette::extract_from_path;
use heronite_images::render::{render_to_file, RenderFit, RenderFormat, RenderSpec};
use heronite_package::net::scrub;
use parking_lot::{Mutex, RwLock};
use serde_json::{json, Value};

use crate::data_store::ExtDataStore;
use crate::fs_broker::{
    parse_relative_components, ConfinedFsBroker, GestureGuard, ListOptions, UserGesture, DEFAULT_PROGRAM_DEPTH, DEFAULT_PROGRAM_RESULTS,
    MAX_WRITE_BYTES,
};
use crate::hui::Tone;
use crate::library_host::{
    GameQuery, GameRecord, GridPolicyPatch, LibraryChange, LibraryHost, NotificationRequest, PermissionRequest, PickRequest, SaveAsRequest,
    SideloadSpec, WebLoginRequest, MAX_QUERY_LIMIT,
};
use crate::manifest::{DataScope, FileGrantTarget, LibraryCreateScope, LibraryReadScope, LibraryWriteScope, Manifest, PickKind};
use crate::net_broker::{CallBudget, CookieJarStore, HttpMethod, HttpRequest, LocalHttpBroker, PublicHttpBroker, SecretBackend};
use crate::package::{asset_kind, asset_path, ASSETS_DIR};
use crate::permissions::{self, GrantStore, HandleId, RiskLevel};
use crate::storage::{ExtKvStore, ExtSettingsStore, SecretRegistry, UndoEntry, UndoJournal};
use crate::store_sync::{ext_store_app_name, RemovedStoreGames, StoreGameEntry};
use crate::supervisor::HostBroker;
use crate::synced::SyncedStore;
use crate::ExtError;

type RequestRecorder = Arc<dyn Fn(&str, &str) + Send + Sync>;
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
    /// The folder the package's files are in (`assets/` is read from it);
    /// `None` when the extension has none (a test).
    pub package_dir: Option<PathBuf>,
    /// Names of the secrets and cookie sessions it made (see [`SecretRegistry`]).
    pub secret_registry: SecretRegistry,
    /// What it published under `sync = true` keys, kept across restarts.
    pub synced: SyncedStore,
}

/// What the broker knows about the request a host call belongs to.
struct CallCtx {
    /// The invocation (`0`: none).
    invocation: u64,
    /// The user's gesture of that request, if it has one.
    gesture: Option<UserGesture>,
    /// What the request may still send over the network.
    budget: Arc<CallBudget>,
}

/// A token bucket: `capacity` at most, `per_sec` given back each second.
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

/// Notifications an extension may show: a burst of 5, then one every 2 s.
const NOTIFY_BURST: f64 = 5.0;
const NOTIFY_PER_SEC: f64 = 0.5;
/// Log lines: a burst of 200, then 20 a second.
const LOG_BURST: f64 = 200.0;
const LOG_PER_SEC: f64 = 20.0;
/// A request over a minute old with no end is not kept (see [`RuntimeBroker::budget_for`]).
const BUDGET_KEEP: Duration = Duration::from_secs(600);
/// What the calls that belong to no request share, renewed this often.
const LOOSE_BUDGET_WINDOW: Duration = Duration::from_secs(60);
/// A refused optional permission is not asked again for this long.
const DENIED_FOR: Duration = Duration::from_secs(300);
/// The longest title, message and log line a script may send.
const MAX_NOTIFY_TITLE: usize = 120;
const MAX_NOTIFY_MESSAGE: usize = 500;
const MAX_LOG_LINE: usize = 2000;
/// The most bytes `assets.readText` and `assets.readBytes` give.
pub const MAX_ASSET_READ: u64 = 4 * 1024 * 1024;
/// The most `assets.list` names.
const MAX_ASSET_LIST: usize = 256;
/// The most bytes of `props` for `ui.openSurface`.
const MAX_SURFACE_PROPS: usize = 64 * 1024;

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
    /// The network budget of each request in flight (see [`Self::budget_for`]).
    budgets: Mutex<HashMap<(String, u64), (Arc<CallBudget>, Instant)>>,
    /// Token buckets of `ui.notify` and `log.*`, by extension.
    buckets: Mutex<HashMap<(String, &'static str), Bucket>>,
    /// Serialises the questions about optional permissions (one dialog at a time).
    asking: Mutex<()>,
    /// Optional permissions the user refused lately.
    denied: Mutex<HashMap<(String, String), Instant>>,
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
            asking: Mutex::new(()),
            denied: Mutex::new(HashMap::new()),
        }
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
    /// settings, undo journal, and removed-store-games stores.
    pub fn register_extension(
        &self,
        manifest: Manifest,
        data_dir: PathBuf,
        local_library_ext_dir: &std::path::Path,
    ) -> Result<Arc<ExtRuntimeContext>, ExtError> {
        self.register_extension_in(manifest, data_dir, local_library_ext_dir, None)
    }

    /// [`Self::register_extension`] for an extension whose package files are
    /// in `package_dir` (what `assets.*` reads).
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
        redact_game(&ctx, game)
    }

    /// Sets the synced `[[data]]` key `key` of `ext_id` (of game `game_key`, or
    /// global) to what another PC brought: `null` clears it. Only keys with
    /// `sync = true` and the right scope are taken; the value is checked like
    /// any published one. Returns whether it was taken.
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

    /// Whether game `key` is hidden and `ctx`'s extension may not see hidden games.
    fn hidden_to(&self, ctx: &ExtRuntimeContext, key: &str) -> bool {
        !read_active(&ctx.manifest, &ctx.grants, LibraryReadScope::Hidden) && self.is_hidden(key)
    }

    /// Whether the library marks game `key` hidden (a game it does not know
    /// is not).
    pub fn is_hidden(&self, key: &str) -> bool {
        self.library.get_game(key).ok().flatten().is_some_and(|g| g.hidden)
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

    /// The network budget of request `invocation` of `ext_id`: one for the
    /// whole request (32 requests, 6 MiB), made when its first call needs it
    /// and dropped when the request ends. The calls that belong to no
    /// request (`invocation` 0) share one that is renewed every minute.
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

    /// Whether `ext_id` may do `what` now (a token of its `bucket`).
    fn allow_rate(&self, ext_id: &str, bucket: &'static str, capacity: f64, per_sec: f64) -> bool {
        let mut map = self.buckets.lock();
        map.entry((ext_id.to_owned(), bucket)).or_insert_with(|| Bucket { tokens: capacity, last: Instant::now() }).take(capacity, per_sec)
    }

    /// Lets the call through when `key` is not an optional permission of the
    /// manifest, or the user approved it. Otherwise (and only when the call
    /// is part of a user's gesture) asks the user now through
    /// [`LibraryHost::request_permission`], keeping the answer when yes.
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
        match self.library.request_permission(ext_id, PermissionRequest { key: key.to_owned(), title, risk })? {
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
            // ---------------------------------------------------------------
            // Network (Public + Local).
            "http.get" => self.handle_http(ctx, Some(HttpMethod::Get), args, false, call),
            "http.post" => self.handle_http(ctx, Some(HttpMethod::Post), args, false, call),
            "http.request" => self.handle_http(ctx, None, args, false, call),
            "http.local" => self.handle_http(ctx, None, args, true, call),

            // ---------------------------------------------------------------
            // Confined Filesystem (`fs.*` and `files.*`).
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

            // ---------------------------------------------------------------
            // Storage (Global KV, Per-game KV, External IDs).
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

            // ---------------------------------------------------------------
            // Settings & Secrets.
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

            // ---------------------------------------------------------------
            // Published Snapshot Data (`data.*`).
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

            // ---------------------------------------------------------------
            // Library Read / Write / Stats (`games.*`, `library.*`, `stats.*`).
            "games.get" | "library.get" => {
                self.need_read(ctx, call, LibraryReadScope::Games)?;
                let key = req_str(&args, "key").or_else(|_| req_str(&args, "id"))?;
                let game = self.library.get_game(key)?;
                let filtered = game.and_then(|g| redact_game(ctx, g));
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
                if !read_active(&ctx.manifest, &ctx.grants, LibraryReadScope::Hidden) {
                    let mut filter = match query.filter.take() {
                        Some(Value::Object(map)) => map,
                        _ => serde_json::Map::new(),
                    };
                    filter.insert("hidden".into(), Value::Bool(false));
                    query.filter = Some(Value::Object(filter));
                }
                let games = self.library.query_games(&query)?;
                let filtered: Vec<GameRecord> = games.into_iter().filter_map(|g| redact_game(ctx, g)).take(query.limit).collect();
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
                serde_json::to_value(self.library.game_achievements(key)?).map_err(|e| e.to_string())
            }
            "stats.period" | "library.statsPeriod" => {
                self.need_read(ctx, call, LibraryReadScope::Playtime)?;
                let days = args.get("days").and_then(Value::as_u64).unwrap_or(30).clamp(1, 3650) as u32;
                let mut stats = self.library.stats_period(days)?;
                if !read_active(&ctx.manifest, &ctx.grants, LibraryReadScope::Hidden) {
                    stats.top_games.retain(|(key, _)| !self.is_hidden(key));
                }
                serde_json::to_value(stats).map_err(|e| e.to_string())
            }
            "games.applyBatch" | "library.applyBatch" => {
                let label = opt_str(&args, "label").unwrap_or("Extension batch update");
                let changes: Vec<LibraryChange> =
                    serde_json::from_value(args.get("changes").cloned().ok_or_else(|| "applyBatch requires \"changes\"".to_owned())?)
                        .map_err(|e| format!("invalid changes: {e}"))?;
                for scope in needed_write_scopes(&changes) {
                    let key = format!("library.write.{}", crate::manifest::enum_text(&scope));
                    self.need(ctx, call, ctx.manifest.permissions.library.write.contains(&scope), &key)?;
                }
                let undo = self.library.apply_batch(ext_id, label, changes)?;
                ctx.undo.push(undo.clone()).map_err(|e| e.to_string())?;
                serde_json::to_value(undo).map_err(|e| e.to_string())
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

            // ---------------------------------------------------------------
            // Store Sync (`store.*`).
            "store.sync" => {
                let lib_plugin = self.need_store(ctx, call)?;
                let games: Vec<StoreGameEntry> =
                    serde_json::from_value(args.get("games").cloned().ok_or_else(|| "store.sync requires \"games\"".to_owned())?)
                        .map_err(|e| format!("invalid store games: {e}"))?;
                let filtered: Vec<StoreGameEntry> =
                    games.into_iter().filter(|g| !ctx.removed_store_games.is_removed(&g.store_game_id)).collect();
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

            // ---------------------------------------------------------------
            // Launch control (`launch.*`).
            "launch.start" => {
                self.need(ctx, call, ctx.manifest.permissions.launch.control, "launch.control")?;
                let key = req_str(&args, "key")?;
                self.library.launch_command(key)?;
                Ok(json!(true))
            }
            "launch.stop" => {
                self.need(ctx, call, ctx.manifest.permissions.launch.control, "launch.control")?;
                let key = req_str(&args, "key")?;
                self.library.stop_command(key)?;
                Ok(json!(true))
            }

            // ---------------------------------------------------------------
            // The computer (`system.hardware`): null when the host cannot tell.
            "system.hardware" => {
                self.need(ctx, call, ctx.manifest.permissions.system.hardware, "system.hardware")?;
                match self.library.hardware()? {
                    Some(info) => serde_json::to_value(info).map_err(|e| e.to_string()),
                    None => Ok(Value::Null),
                }
            }

            // ---------------------------------------------------------------
            // Images (`images.palette`, `images.render`).
            "images.palette" => {
                self.need(ctx, call, ctx.manifest.permissions.images.palette, "images.palette")?;
                self.need_read(ctx, call, LibraryReadScope::Art)?;
                let key = req_str(&args, "gameKey").or_else(|_| req_str(&args, "key"))?;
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

            // ---------------------------------------------------------------
            // Text helpers (`text.*`).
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

            // ---------------------------------------------------------------
            // App actions, UI, Layout, Auth, Notify, Log.
            "app.openMetadataEditor" => {
                let key = req_str(&args, "key")?;
                self.library.open_metadata_editor(key)?;
                Ok(json!(true))
            }
            "app.openCovers" => {
                let key = req_str(&args, "key")?;
                self.library.open_covers(key)?;
                Ok(json!(true))
            }
            "app.openGameSettings" => {
                let key = req_str(&args, "key")?;
                self.library.open_game_settings(key)?;
                Ok(json!(true))
            }
            "app.fetchMetadata" => {
                let key = req_str(&args, "key")?;
                self.library.fetch_metadata(key)?;
                Ok(json!(true))
            }
            "app.navigate" => {
                let route = req_str(&args, "route")?;
                self.library.navigate(route)?;
                Ok(json!(true))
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
                if !self.allow_rate(ext_id, "notify", NOTIFY_BURST, NOTIFY_PER_SEC) {
                    return Err("too many notifications: wait a moment before showing another".into());
                }
                let title = opt_str(&args, "title").map(|s| clip(&heronite_package::id::one_line(&scrub(s)), MAX_NOTIFY_TITLE));
                let tone: Tone = args.get("tone").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or(Tone::Neutral);
                let message = clip(&heronite_package::id::one_line(&scrub(message)), MAX_NOTIFY_MESSAGE);
                self.library.notify(ext_id, NotificationRequest { title, message, tone })?;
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
            "auth.openBrowser" => {
                self.need(ctx, call, ctx.manifest.permissions.auth.oauth, "auth.oauth")?;
                let url =
                    args.as_str().or_else(|| opt_str(&args, "url")).ok_or_else(|| "auth.openBrowser requires a \"url\"".to_owned())?;
                let url = check_browser_url(url)?;
                self.library.open_url(ext_id, &url)?;
                Ok(json!(true))
            }
            "log.info" | "log.warn" | "log.error" | "log.debug" => {
                if !self.allow_rate(ext_id, "log", LOG_BURST, LOG_PER_SEC) {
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

            // ---------------------------------------------------------------
            // The package's own assets (`assets.*`).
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
    /// `http.fetch` sends (`{ url, method?, headers?, body?, timeoutMs? }`),
    /// under the same hosts, rate and budget, answered as
    /// `{ status, headers, body, url }`. Blocking: a worker thread's. Each
    /// effect has a call budget of its own, and no gesture.
    pub fn effect_http(&self, ext_id: &str, request: Value) -> Result<Value, String> {
        let ctx = self.context(ext_id).ok_or_else(|| format!("{ext_id} is not enabled"))?;
        let call = CallCtx { invocation: 0, gesture: None, budget: Arc::new(CallBudget::default()) };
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
        let req = HttpRequest { method, url, headers, body, session_id, timeout };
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

    /// `files.pick(pickId, { filters?, title? })`: asks the user for a folder or
    /// file of a pick the manifest declares, checks the choice is of the
    /// pick's kind, grants it and answers `{ handle, name, kind, access }`
    /// (`null` when the user cancels). A `grant = "parent"` pick grants the
    /// chosen file's folder: `{ handle, rel, name, kind: "folder", access }`,
    /// `rel` the file inside it and `name` the folder's.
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
        let Some(chosen) = self.library.pick_path(&ctx.manifest.id, request)? else {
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

    /// `files.saveAs({ suggestedName, text | bytes (base64), filters?, title? })`:
    /// the user picks where; the file is written there whole or not at all.
    /// Answers `{ name }` (`null` when the user cancels).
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
        let Some(dest) = self.library.save_as(&ctx.manifest.id, request)? else {
            return Ok(Value::Null);
        };
        if dest.is_dir() || dest.file_name().is_none() {
            return Err("the chosen place is not a file".into());
        }
        heronite_data::temps::write_atomic(&dest, &content, None).map_err(|e| format!("cannot save the file: {e}"))?;
        Ok(json!({ "name": dest.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()), "bytes": content.len() }))
    }

    fn need_secrets(&self, ctx: &ExtRuntimeContext, call: &CallCtx) -> Result<(), String> {
        self.need(ctx, call, ctx.manifest.permissions.auth.secrets, "auth.secrets")
    }

    fn need_store<'a>(&self, ctx: &'a ExtRuntimeContext, call: &CallCtx) -> Result<&'a crate::manifest::LibraryPlugin, String> {
        self.need(ctx, call, ctx.manifest.permissions.library.store, "library.store")?;
        ctx.manifest.library.as_ref().ok_or_else(|| "manifest has no [library] table".to_owned())
    }

    /// The request `invocation` of `ext_id` and what the broker keeps for it.
    fn call_ctx(&self, ext_id: &str, invocation: u64) -> CallCtx {
        CallCtx { invocation, gesture: self.gestures.current_for(ext_id, invocation), budget: self.budget_for(ext_id, invocation) }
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

    fn invocation_ended(&self, ext_id: &str, invocation: u64) {
        if invocation == 0 {
            return;
        }
        self.budgets.lock().remove(&(ext_id.to_owned(), invocation));
        self.gestures.clear_for(ext_id, invocation);
    }
}

// ---------------------------------------------------------------------------
// Permission & scope helpers.

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| format!("missing required string argument \"{key}\""))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn req_handle(args: &Value, key: &str) -> Result<HandleId, String> {
    Ok(HandleId(req_str(args, key)?.to_owned()))
}

/// Host operations that open something for the user or act on a game: each
/// needs the user's gesture (a click that started this request), so a
/// background event, a timer or an address cannot.
fn needs_gesture(op: &str) -> bool {
    matches!(
        op,
        "app.openMetadataEditor"
            | "app.openCovers"
            | "app.openGameSettings"
            | "app.fetchMetadata"
            | "app.navigate"
            | "app.startWebLogin"
            | "auth.webLogin"
            | "launch.start"
            | "launch.stop"
            | "ui.openSurface"
            | "files.pick"
            | "files.saveAs"
            | "auth.openBrowser"
    )
}

/// Whether the user approved optional permission `key` (or all hosts, for a host).
fn optional_approved(ctx: &ExtRuntimeContext, key: &str) -> bool {
    ctx.grants.is_optional_approved(key) || (key.starts_with("network.hosts.") && ctx.grants.is_optional_approved("network.hosts"))
}

/// What the dialog says about `key`: its plain-words title and its risk.
fn describe_key(m: &Manifest, key: &str) -> (String, RiskLevel) {
    permissions::summary(m)
        .into_iter()
        .find(|i| i.key.split(':').next() == Some(key))
        .map_or_else(|| (key.to_owned(), RiskLevel::Medium), |i| (i.title, i.level))
}

/// Whether `key` is a `[[data]]` key of `m` with `sync = true` and `scope`.
fn is_synced(m: &Manifest, key: &str, scope: DataScope) -> bool {
    m.data_key(key).is_some_and(|d| d.sync && d.scope == scope)
}

/// `text` cut to `max` characters.
fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The file extensions a dialog offers: at most 16, each 1-10 letters or
/// digits (any case, a dot is dropped), as lowercase.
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

/// `url` as an address to open in the browser: `https`, a named host, no
/// credentials, at most 2048 characters.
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

/// The file of asset `name` of `ctx`'s package, and the name as kept.
fn asset_file(ctx: &ExtRuntimeContext, name: &str) -> Result<(PathBuf, String), String> {
    let dir = ctx.package_dir.as_deref().ok_or("this extension has no package folder")?;
    let name = name.trim_start_matches('/').to_owned();
    let path = asset_path(dir, &name).ok_or_else(|| format!("the package has no asset \"{}\"", crate::manifest::shown(&name)))?;
    Ok((path, name))
}

/// An asset's bytes, at most [`MAX_ASSET_READ`].
fn read_asset(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_ASSET_READ {
        return Err(format!("asset \"{name}\" is larger than {MAX_ASSET_READ} bytes"));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// `assets.list()`: the package's assets, `{ name, size, kind }` each.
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

/// Whether `scope` of the manifest's `library.read` is in force: declared,
/// and approved when it is optional.
pub(crate) fn read_active(m: &Manifest, grants: &GrantStore, scope: LibraryReadScope) -> bool {
    if !m.permissions.library.read.contains(&scope) {
        return false;
    }
    let key = format!("library.read.{}", crate::manifest::enum_text(&scope));
    !m.permissions.covers_optional(&key) || grants.is_optional_approved(&key)
}

/// `g` as `ctx`'s extension may see it: what its read scopes (the ones in
/// force) do not cover is taken out, and a hidden game is not shown at all.
pub(crate) fn redact_game(ctx: &ExtRuntimeContext, g: GameRecord) -> Option<GameRecord> {
    redact_for(&ctx.manifest, &ctx.grants, g)
}

/// [`redact_game`] for a manifest and its grants.
pub(crate) fn redact_for(m: &Manifest, grants: &GrantStore, mut g: GameRecord) -> Option<GameRecord> {
    let has = |scope| read_active(m, grants, scope);
    if g.hidden && !has(LibraryReadScope::Hidden) {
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

/// The write scopes `changes` need.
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
    }
    out
}

#[cfg(test)]
#[path = "broker_tests.rs"]
mod tests;
