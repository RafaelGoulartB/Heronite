//! Unified [`RuntimeBroker`] implementing [`crate::supervisor::HostBroker`].
//!
//! Routes every `ctx.*` host call from `heronite-ext-host` through manifest
//! permission checks, scope redaction, [`GestureGuard`], rate/byte budgets,
//! activity stats recording, and the concrete brokers (network, filesystem,
//! KV/settings/secrets, published data store, image tools, text helpers, and
//! [`LibraryHost`]).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use heronite_images::palette::extract_from_path;
use heronite_images::render::{render_to_file, RenderFit, RenderFormat, RenderSpec};
use heronite_package::net::scrub;
use parking_lot::RwLock;
use serde_json::{json, Value};

use crate::data_store::ExtDataStore;
use crate::fs_broker::{parse_relative_components, ConfinedFsBroker, GestureGuard, ListOptions};
use crate::hui::Tone;
use crate::library_host::{
    GameQuery, GameRecord, GridPolicyPatch, LibraryChange, LibraryHost, NotificationRequest, SideloadSpec, WebLoginRequest, MAX_QUERY_LIMIT,
};
use crate::manifest::{LibraryCreateScope, LibraryReadScope, LibraryWriteScope, Manifest};
use crate::net_broker::{CallBudget, CookieJarStore, HttpMethod, HttpRequest, LocalHttpBroker, PublicHttpBroker, SecretBackend};
use crate::permissions::{GrantStore, HandleId};
use crate::storage::{ExtKvStore, ExtSettingsStore, UndoEntry, UndoJournal};
use crate::store_sync::{ext_store_app_name, RemovedStoreGames, StoreGameEntry};
use crate::supervisor::HostBroker;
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
}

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
        std::fs::create_dir_all(&data_dir)?;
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
        });
        self.contexts.write().insert(ext_id, ctx.clone());
        Ok(ctx)
    }

    pub fn unregister_extension(&self, ext_id: &str) {
        self.contexts.write().remove(ext_id);
        self.data_store.unregister(ext_id);
        self.gestures.clear(ext_id);
    }

    pub fn context(&self, ext_id: &str) -> Option<Arc<ExtRuntimeContext>> {
        self.contexts.read().get(ext_id).cloned()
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

    fn dispatch(&self, ctx: &ExtRuntimeContext, op: &str, args: Value) -> Result<Value, String> {
        let ext_id = &ctx.manifest.id;
        match op {
            // ---------------------------------------------------------------
            // Network (Public + Local).
            "http.get" => self.handle_http(ctx, Some(HttpMethod::Get), args, false),
            "http.post" => self.handle_http(ctx, Some(HttpMethod::Post), args, false),
            "http.request" => self.handle_http(ctx, None, args, false),
            "http.local" => self.handle_http(ctx, None, args, true),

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
                let gesture = self.gestures.current(ext_id);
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
                let depth = args.get("depth").and_then(Value::as_u64).unwrap_or(4) as usize;
                let found = ctx.fs.find_programs(&handle, rel, depth).map_err(|e| e.to_string())?;
                serde_json::to_value(found).map_err(|e| e.to_string())
            }
            "fs.moveDir" | "files.moveDir" => {
                let src_handle = req_handle(&args, "srcHandle")?;
                let src_rel = req_str(&args, "srcRel")?;
                let dest_handle = req_handle(&args, "destHandle")?;
                let dest_name = req_str(&args, "destName")?;
                let gesture = self.gestures.current(ext_id);
                let moved = ctx.fs.move_dir(&src_handle, src_rel, &dest_handle, dest_name, gesture.as_ref()).map_err(|e| e.to_string())?;
                Ok(json!({ "rel": moved }))
            }
            "fs.trash" | "files.trash" => {
                let handle = req_handle(&args, "handle")?;
                let rel = req_str(&args, "rel")?;
                let gesture = self.gestures.current(ext_id);
                ctx.fs.trash_path(&handle, rel, gesture.as_ref()).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }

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
            "store.game.get" => {
                let game_key = req_str(&args, "gameKey")?;
                let key = req_str(&args, "key")?;
                Ok(ctx.kv.get_game(game_key, key).map_err(|e| e.to_string())?.unwrap_or(Value::Null))
            }
            "store.game.set" => {
                let game_key = req_str(&args, "gameKey")?;
                let key = req_str(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                ctx.kv.set_game(game_key, key, &value).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "store.game.delete" => {
                let game_key = req_str(&args, "gameKey")?;
                let key = req_str(&args, "key")?;
                Ok(json!(ctx.kv.delete_game(game_key, key).map_err(|e| e.to_string())?))
            }
            "store.game.list" => {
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
            "secrets.get" => {
                require_secrets(ctx)?;
                let key = req_str(&args, "key")?;
                Ok(ctx.settings.get_secret(key).map_err(|e| e.to_string())?.map(Value::String).unwrap_or(Value::Null))
            }
            "secrets.set" => {
                require_secrets(ctx)?;
                let key = req_str(&args, "key")?;
                let value = req_str(&args, "value")?;
                ctx.settings.set_secret(key, value).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "secrets.delete" => {
                require_secrets(ctx)?;
                let key = req_str(&args, "key")?;
                ctx.settings.delete_secret(key).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "secrets.has" => {
                require_secrets(ctx)?;
                let key = req_str(&args, "key")?;
                Ok(json!(ctx.settings.has_secret(key).map_err(|e| e.to_string())?))
            }

            // ---------------------------------------------------------------
            // Published Snapshot Data (`data.*`).
            "data.set" => {
                let key = req_str(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                let epoch = self.data_store.set_global(ext_id, key, value).map_err(|e| e.to_string())?;
                Ok(json!({ "epoch": epoch }))
            }
            "data.setGame" => {
                let game_key = req_str(&args, "gameKey")?;
                let key = req_str(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                let epoch = self.data_store.set_game(ext_id, game_key, key, value).map_err(|e| e.to_string())?;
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
                require_read(ctx, LibraryReadScope::Games)?;
                let key = req_str(&args, "key").or_else(|_| req_str(&args, "id"))?;
                let game = self.library.get_game(key)?;
                let filtered = game.and_then(|g| redact_game(ctx, g));
                serde_json::to_value(filtered).map_err(|e| e.to_string())
            }
            "games.query" | "library.query" => {
                require_read(ctx, LibraryReadScope::Games)?;
                let mut query: GameQuery = if args.is_null() {
                    GameQuery::default()
                } else {
                    serde_json::from_value(args).map_err(|e| format!("invalid query: {e}"))?
                };
                query.limit = query.limit.clamp(1, MAX_QUERY_LIMIT);
                let games = self.library.query_games(&query)?;
                let filtered: Vec<GameRecord> = games.into_iter().filter_map(|g| redact_game(ctx, g)).take(query.limit).collect();
                serde_json::to_value(filtered).map_err(|e| e.to_string())
            }
            "games.statuses" | "library.statuses" => {
                require_read(ctx, LibraryReadScope::Games)?;
                serde_json::to_value(self.library.list_statuses()?).map_err(|e| e.to_string())
            }
            "games.categories" | "library.categories" => {
                require_read(ctx, LibraryReadScope::Games)?;
                serde_json::to_value(self.library.list_categories()?).map_err(|e| e.to_string())
            }
            "games.smartGroups" | "library.smartGroups" => {
                require_read(ctx, LibraryReadScope::Games)?;
                serde_json::to_value(self.library.list_smart_groups()?).map_err(|e| e.to_string())
            }
            "games.sessions" | "library.sessions" => {
                require_read(ctx, LibraryReadScope::Activity)?;
                let key = req_str(&args, "key")?;
                serde_json::to_value(self.library.game_sessions(key)?).map_err(|e| e.to_string())
            }
            "games.achievements" | "library.achievements" => {
                require_read(ctx, LibraryReadScope::Games)?;
                let key = req_str(&args, "key")?;
                serde_json::to_value(self.library.game_achievements(key)?).map_err(|e| e.to_string())
            }
            "stats.period" | "library.statsPeriod" => {
                require_read(ctx, LibraryReadScope::Playtime)?;
                let days = args.get("days").and_then(Value::as_u64).unwrap_or(30).clamp(1, 3650) as u32;
                serde_json::to_value(self.library.stats_period(days)?).map_err(|e| e.to_string())
            }
            "games.applyBatch" | "library.applyBatch" => {
                let label = opt_str(&args, "label").unwrap_or("Extension batch update");
                let changes: Vec<LibraryChange> =
                    serde_json::from_value(args.get("changes").cloned().ok_or_else(|| "applyBatch requires \"changes\"".to_owned())?)
                        .map_err(|e| format!("invalid changes: {e}"))?;
                check_write_scopes(ctx, &changes)?;
                let undo = self.library.apply_batch(ext_id, label, changes)?;
                ctx.undo.push(undo.clone()).map_err(|e| e.to_string())?;
                serde_json::to_value(undo).map_err(|e| e.to_string())
            }
            "games.addLocal" | "library.addLocal" => {
                if !ctx.manifest.permissions.library.create.contains(&LibraryCreateScope::Sideload) {
                    return Err("library.create.sideload is not granted".into());
                }
                let gesture = self.gestures.current(ext_id);
                self.gestures.require(ext_id, gesture.as_ref(), "games.addLocal").map_err(|e| e.to_string())?;
                let mut spec: SideloadSpec = serde_json::from_value(args).map_err(|e| format!("invalid sideload spec: {e}"))?;
                // Verify executable resides inside the granted handle.
                let handle = HandleId(spec.handle_id.clone());
                let (_grant, abs_exe) = ctx.fs.resolve_confined_path(&handle, &spec.exe_path, true).map_err(|e| e.to_string())?;
                spec.exe_path = abs_exe.to_string_lossy().into_owned();
                let key = self.library.add_local_game(ext_id, spec)?;
                Ok(json!({ "key": key }))
            }

            // ---------------------------------------------------------------
            // Store Sync (`store.*`).
            "store.sync" => {
                let lib_plugin = require_store(ctx)?;
                let games: Vec<StoreGameEntry> =
                    serde_json::from_value(args.get("games").cloned().ok_or_else(|| "store.sync requires \"games\"".to_owned())?)
                        .map_err(|e| format!("invalid store games: {e}"))?;
                let filtered: Vec<StoreGameEntry> =
                    games.into_iter().filter(|g| !ctx.removed_store_games.is_removed(&g.store_game_id)).collect();
                let report = self.library.sync_store_games(ext_id, &lib_plugin.store, filtered)?;
                serde_json::to_value(report).map_err(|e| e.to_string())
            }
            "store.removeOwned" => {
                let _lib_plugin = require_store(ctx)?;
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
                let lib_plugin = require_store(ctx)?;
                let store_game_id = req_str(&args, "storeGameId")?;
                Ok(Value::String(ext_store_app_name(&lib_plugin.store, store_game_id)))
            }

            // ---------------------------------------------------------------
            // Launch control (`launch.*`).
            "launch.start" => {
                if !ctx.manifest.permissions.launch.control {
                    return Err("launch.control permission is not granted".into());
                }
                let key = req_str(&args, "key")?;
                self.library.launch_command(key)?;
                Ok(json!(true))
            }
            "launch.stop" => {
                if !ctx.manifest.permissions.launch.control {
                    return Err("launch.control permission is not granted".into());
                }
                let key = req_str(&args, "key")?;
                self.library.stop_command(key)?;
                Ok(json!(true))
            }

            // ---------------------------------------------------------------
            // Images (`images.palette`, `images.render`).
            "images.palette" => {
                if !ctx.manifest.permissions.images.palette {
                    return Err("images.palette permission is not granted".into());
                }
                require_read(ctx, LibraryReadScope::Art)?;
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
                if !ctx.manifest.permissions.images.render {
                    return Err("images.render permission is not granted".into());
                }
                let src_path = if let Some(game_key) = opt_str(&args, "gameKey") {
                    require_read(ctx, LibraryReadScope::Art)?;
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
                if !ctx.manifest.permissions.ui.layout {
                    return Err("ui.layout permission is not granted".into());
                }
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
                let opt_key = format!("auth.web_login.{login_id}");
                if ctx.manifest.permissions.is_optional(&opt_key) && !ctx.grants.is_optional_approved(&opt_key) {
                    return Err(format!("optional permission \"{opt_key}\" has not been approved by the user"));
                }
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
                let title = opt_str(&args, "title").map(|s| heronite_package::id::one_line(&scrub(s)));
                let tone: Tone = args.get("tone").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or(Tone::Neutral);
                self.library
                    .notify(ext_id, NotificationRequest { title, message: heronite_package::id::one_line(&scrub(message)), tone })?;
                Ok(json!(true))
            }
            "log.info" | "log.warn" | "log.error" | "log.debug" => {
                let msg = args.as_str().or_else(|| opt_str(&args, "message")).unwrap_or("");
                let clean = heronite_package::id::one_line(&scrub(msg));
                match op {
                    "log.error" => log::error!("ext[{ext_id}]: {clean}"),
                    "log.warn" => log::warn!("ext[{ext_id}]: {clean}"),
                    "log.debug" => log::debug!("ext[{ext_id}]: {clean}"),
                    _ => log::info!("ext[{ext_id}]: {clean}"),
                }
                Ok(Value::Null)
            }
            _ => Err(format!("{op}: unknown host operation")),
        }
    }

    /// A HUI `http` effect of `ext_id`'s surface: the same request a script's
    /// `http.fetch` sends (`{ url, method?, headers?, body?, timeoutMs? }`),
    /// under the same hosts, rate and budget, answered as
    /// `{ status, headers, body, url }`. Blocking: a worker thread's.
    pub fn effect_http(&self, ext_id: &str, request: Value) -> Result<Value, String> {
        let ctx = self.context(ext_id).ok_or_else(|| format!("{ext_id} is not enabled"))?;
        self.handle_http(&ctx, None, request, false)
    }

    fn handle_http(&self, ctx: &ExtRuntimeContext, forced_method: Option<HttpMethod>, args: Value, local: bool) -> Result<Value, String> {
        let url = args.as_str().or_else(|| opt_str(&args, "url")).ok_or_else(|| "http call requires \"url\"".to_owned())?.to_owned();
        let method = match forced_method {
            Some(m) => m,
            None => HttpMethod::parse(opt_str(&args, "method").unwrap_or("GET"))?,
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
        let timeout = args.get("timeoutMs").and_then(Value::as_u64).map(Duration::from_millis);
        let req = HttpRequest { method, url, headers, body, session_id, timeout };
        let budget = CallBudget::default();

        let resp =
            if local { ctx.local_http.send(&req, &budget).map_err(|e| e.to_string())? } else { ctx.public_http.send(&req, &budget)? };
        Ok(json!({
            "status": resp.status,
            "headers": resp.headers,
            "body": resp.body_text(),
            "url": resp.url,
        }))
    }
}

impl HostBroker for RuntimeBroker {
    fn handle_call(&self, ext_id: &str, op: &str, args: Value) -> Result<Value, String> {
        let Some(ctx) = self.context(ext_id) else {
            return Err(format!("extension \"{ext_id}\" is not registered with RuntimeBroker"));
        };
        match self.dispatch(&ctx, op, args) {
            Ok(v) => Ok(v),
            Err(e) => {
                let clean = scrub(&e);
                self.record_error(ext_id, &format!("{op}: {clean}"));
                Err(clean)
            }
        }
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

fn require_secrets(ctx: &ExtRuntimeContext) -> Result<(), String> {
    if ctx.manifest.permissions.auth.secrets {
        Ok(())
    } else {
        Err("auth.secrets permission is not granted".into())
    }
}

fn require_read(ctx: &ExtRuntimeContext, scope: LibraryReadScope) -> Result<(), String> {
    if ctx.manifest.permissions.library.read.contains(&scope) {
        Ok(())
    } else {
        Err(format!("library.read.{scope:?} permission is not granted"))
    }
}

fn require_store(ctx: &ExtRuntimeContext) -> Result<&crate::manifest::LibraryPlugin, String> {
    if !ctx.manifest.permissions.library.store {
        return Err("library.store permission is not granted".into());
    }
    ctx.manifest.library.as_ref().ok_or_else(|| "manifest has no [library] table".to_owned())
}

fn redact_game(ctx: &ExtRuntimeContext, mut g: GameRecord) -> Option<GameRecord> {
    let read = &ctx.manifest.permissions.library.read;
    if g.hidden && !read.contains(&LibraryReadScope::Hidden) {
        return None;
    }
    if !read.contains(&LibraryReadScope::Playtime) {
        g.playtime_mins = None;
    }
    if !read.contains(&LibraryReadScope::Activity) {
        g.last_played = None;
    }
    if !read.contains(&LibraryReadScope::Notes) {
        g.notes = None;
    }
    if !read.contains(&LibraryReadScope::Paths) {
        g.install_path = None;
    }
    if !read.contains(&LibraryReadScope::Art) {
        g.cover_path = None;
    }
    Some(g)
}

fn check_write_scopes(ctx: &ExtRuntimeContext, changes: &[LibraryChange]) -> Result<(), String> {
    let write = &ctx.manifest.permissions.library.write;
    for ch in changes {
        if ch.status.is_some() && !write.contains(&LibraryWriteScope::Status) {
            return Err("library.write.status permission is not granted".into());
        }
        if (!ch.add_categories.is_empty() || !ch.remove_categories.is_empty()) && !write.contains(&LibraryWriteScope::Categories) {
            return Err("library.write.categories permission is not granted".into());
        }
        if ch.favourite.is_some() && !write.contains(&LibraryWriteScope::Favourite) {
            return Err("library.write.favourite permission is not granted".into());
        }
        if ch.rating.is_some() && !write.contains(&LibraryWriteScope::Rating) {
            return Err("library.write.rating permission is not granted".into());
        }
        if ch.notes.is_some() && !write.contains(&LibraryWriteScope::Notes) {
            return Err("library.write.notes permission is not granted".into());
        }
        if !ch.metadata.is_empty() && !write.contains(&LibraryWriteScope::Metadata) {
            return Err("library.write.metadata permission is not granted".into());
        }
    }
    Ok(())
}
