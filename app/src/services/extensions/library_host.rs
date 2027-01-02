use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;
use heronite_achievements::Source;
use heronite_data::categories::Categories;
use heronite_data::focus::effective_install_path;
use heronite_data::install_origins::canonicalize_prefix;
use heronite_data::library::{CollectionGame, Library};
use heronite_data::smart_groups::{Facts, SmartGroups};
use heronite_data::{AppPaths, DataPaths};
use heronite_ext::hui::Tone;
use heronite_ext::library_host::{
    AchievementImport, AchievementRecord, AchievementUpdate, AppInfo, AppMode, ArtGift, ArtOutcome, ColorScheme, CopyRequest, EmulatorInfo,
    GameQuery, GameRecord, GridPolicyPatch, HardwareInfo, HistoryCount, ImportCount, LibraryChange, LibraryHost, NamedItem, NewSmartGroup,
    NotificationRequest, PeriodStats, PermissionRequest, PickRequest, PlayHistory, Question, QuestionAnswer, SaveAsRequest, SessionRecord,
    SideloadSpec, UnlockCount, WebLoginRequest,
};
use heronite_ext::store_sync::{StoreGameEntry, StoreSyncReport};
use heronite_ext::{EventCause, UndoEntry};
use serde_json::Value;

use super::interaction::{wait, Reply, Unanswered, UserWaits};
use super::{ExtAppAction, GridProposal};

/// How long a write of an extension names it as the cause of the change the next library load sees (the Collection reloads within a few seconds).
const CAUSE_TTL: Duration = Duration::from_secs(60);

/// The metadata fields an extension may read and write (`metadata.<key>`), as `metadata.json` names them.
pub(super) const METADATA_FIELDS: &[&str] = &[
    "title",
    "sortName",
    "description",
    "releaseDate",
    "series",
    "developers",
    "publishers",
    "genres",
    "themes",
    "gameModes",
    "platforms",
    "features",
    "criticScore",
    "websites",
    "ageRatings",
];

pub struct AppLibraryHost {
    pub(super) paths: DataPaths,
    /// Where the PIN of the hidden games is kept ([`LibraryHost::hidden_locked`]).
    pub(super) app_paths: AppPaths,
    library: RwLock<Option<Arc<Library>>>,
    actions: UnboundedSender<ExtAppAction>,
    /// `(game key, field)` → the extension that wrote it, and when.
    recent: std::sync::Mutex<HashMap<(String, String), (String, Instant)>>,
    waits: UserWaits,
}

impl AppLibraryHost {
    pub fn new(paths: DataPaths, actions: UnboundedSender<ExtAppAction>) -> Self {
        Self {
            app_paths: AppPaths::for_data(&paths),
            paths,
            library: RwLock::new(None),
            actions,
            recent: Default::default(),
            waits: UserWaits::default(),
        }
    }

    /// Keeps `lib` as the library reads use (every game, hidden ones too: the
    /// broker leaves them out for the extensions that may not see them); gives
    /// the one it replaces.
    pub fn set_library(&self, lib: Arc<Library>) -> Option<Arc<Library>> {
        self.library.write().unwrap_or_else(|e| e.into_inner()).replace(lib)
    }

    /// The library as loaded last, if any (never read here).
    pub(super) fn loaded(&self) -> Option<Arc<Library>> {
        self.library.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The library as loaded last, else read now.
    pub(super) fn library(&self) -> Result<Arc<Library>, String> {
        if let Some(lib) = self.library.read().unwrap_or_else(|e| e.into_inner()).clone() {
            return Ok(lib);
        }
        let lib = Arc::new(Library::load_with(&self.paths, true).map_err(|e| format!("the library could not be read: {e:#}"))?);
        Ok(self.library.write().unwrap_or_else(|e| e.into_inner()).get_or_insert(lib).clone())
    }

    pub(super) fn game(&self, key: &str) -> Result<Arc<CollectionGame>, String> {
        self.library()?.get(key).cloned().ok_or_else(|| format!("no game {key} in the library"))
    }

    /// Where the host's worker threads send what they ask of the app.
    pub(super) fn actions(&self) -> UnboundedSender<ExtAppAction> {
        self.actions.clone()
    }

    pub(super) fn send(&self, action: ExtAppAction) -> Result<(), String> {
        self.actions.unbounded_send(action).map_err(|_| "the app is closing".to_owned())
    }

    /// Asks the interface a question for `ext_id` and waits for its answer (at most five minutes, less when `ext_id` goes away meanwhile: [`LibraryHost::dismiss_user_waits`]): `make` builds the action around the [`Reply`].
    fn ask<T: Send + 'static>(&self, ext_id: &str, make: impl FnOnce(Reply<T>) -> ExtAppAction) -> Result<Option<T>, String> {
        let (reply, rx) = Reply::channel();
        let _waiting = self.waits.open(ext_id, &reply);
        self.send(make(reply))?;
        match wait(&rx) {
            Ok(answer) => Ok(Some(answer)),
            Err(Unanswered::Dismissed) => Ok(None),
            Err(Unanswered::TimedOut) => Err("the user did not answer in time".to_owned()),
        }
    }

    fn desktop(&self, ext_id: &str, request: super::DesktopRequest) -> Result<(), String> {
        let answer = self.ask(ext_id, |reply| ExtAppAction::Desktop { ext_id: ext_id.into(), request, reply })?;
        answer.unwrap_or_else(|| Err("desktop request was cancelled".into()))
    }

    /// After a change to the library's structure, already written: the
    /// Collection's view state follows (before the library is read again,
    /// which drops what names a category or a smart category that is gone),
    /// then the library is read again. The call succeeded even if the app is
    /// closing.
    fn written(&self, ext_id: &str, follow: Option<super::view_follow::ViewFollow>) {
        let sent = follow.map_or(Ok(()), |f| self.send(ExtAppAction::FollowViews(f))).and_then(|()| self.send(ExtAppAction::ReloadLibrary));
        if sent.is_err() {
            log::debug!("extension {ext_id}: its change to the library's categories shows at the next start");
        }
    }

    /// Notes that `ext_id` wrote `field` of `key` (see [`Self::cause_of`]).
    pub(super) fn note_write(&self, ext_id: &str, key: &str, field: &str) {
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        recent.retain(|_, (_, at)| at.elapsed() < CAUSE_TTL);
        recent.insert((key.to_owned(), field.to_owned()), (ext_id.to_owned(), Instant::now()));
    }

    /// Who changed `field` of `key`: the extension that wrote it a moment ago (taken, so the change is told once), else the user.
    pub fn cause_of(&self, key: &str, field: &str) -> EventCause {
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        match recent.remove(&(key.to_owned(), field.to_owned())) {
            Some((ext, at)) if at.elapsed() < CAUSE_TTL => EventCause::Ext(ext),
            _ => EventCause::User,
        }
    }

    fn record(&self, g: &CollectionGame, cats: &Categories, ratings: &HashMap<String, u8>) -> GameRecord {
        self.record_for(g, cats, ratings, None)
    }

    /// The record of `g`, leaving out the costly parts (metadata, categories, the cover's file) when `projection` would drop them anyway: what [`project`] keeps of it is the same.
    fn record_for(
        &self,
        g: &CollectionGame,
        cats: &Categories,
        ratings: &HashMap<String, u8>,
        projection: Option<&[String]>,
    ) -> GameRecord {
        let wants = |f: &str| projection.is_none_or(|p| p.iter().any(|x| x == f));
        let wants_metadata = projection.is_none_or(|p| p.iter().any(|x| x == "metadata" || x.starts_with("metadata.")));
        let md = g.metadata.as_ref().filter(|_| wants_metadata).and_then(|m| serde_json::to_value(m.as_ref()).ok());
        let metadata: BTreeMap<String, Value> = METADATA_FIELDS
            .iter()
            .filter_map(|k| md.as_ref()?.get(*k).filter(|v| !v.is_null()).map(|v| ((*k).to_owned(), v.clone())))
            .collect();
        GameRecord {
            key: g.key.clone(),
            app_name: g.app_name.clone(),
            store: store_of(g),
            title: g.title.clone(),
            steam_app_id: g.tag_steam_id().map(str::to_owned),
            status: g.status_raw.clone(),
            categories: if wants("categories") {
                cats.of_game(&g.runner, &g.app_name).into_iter().map(str::to_owned).collect()
            } else {
                Vec::new()
            },
            platforms: g.metadata.as_ref().map(|m| m.platforms.clone()).unwrap_or_default(),
            favourite: g.favourite,
            rating: ratings.get(&g.key).map(|r| heronite_data::ratings::stars(*r)),
            hidden: g.hidden,
            installed: g.installed,
            playtime_mins: Some(g.playtime_minutes),
            last_played: g.last_played.clone(),
            notes: g.notes().map(str::to_owned),
            install_path: effective_install_path(&g.game, g.meta.as_deref()).map(str::to_owned),
            cover_path: wants("coverPath").then(|| local_cover(g)).flatten().map(|p| p.to_string_lossy().into_owned()),
            metadata,
        }
    }
}

/// Where a game comes from, as extensions see it: the overlay's `source` (`steam`, `epic`, `ext:<store>`, ...), else its runner.
fn store_of(g: &CollectionGame) -> String {
    store_str(g).to_owned()
}

fn store_str(g: &CollectionGame) -> &str {
    g.meta.as_ref().map(|m| m.source.as_str()).filter(|s| !s.is_empty()).unwrap_or(&g.runner)
}

/// The absolute paths `g` lives at: its executables and its install folder.
fn game_paths(g: &CollectionGame) -> impl Iterator<Item = &Path> {
    [g.meta.as_ref().and_then(|m| m.remapped_executable.as_deref()), g.game.install.executable.as_deref()]
        .into_iter()
        .chain([effective_install_path(&g.game, g.meta.as_deref())])
        .flatten()
        .map(Path::new)
        .filter(|p| p.is_absolute())
}

/// `path` as [`AppLibraryHost::find_games_by_path`] compares it: links resolved as far as it exists, and lowercased on Windows, whose paths ignore case.
fn path_key(path: &Path) -> PathBuf {
    let real = canonicalize_prefix(path);
    if cfg!(windows) {
        PathBuf::from(real.to_string_lossy().to_lowercase())
    } else {
        real
    }
}

/// The game's cover when it is a file on this computer.
fn local_cover(g: &CollectionGame) -> Option<PathBuf> {
    let url = g.art.as_ref()?.cover_url.as_deref()?;
    let path = url.strip_prefix("file://").unwrap_or(url);
    let path = Path::new(path);
    (path.is_absolute() && path.is_file()).then(|| path.to_path_buf())
}

/// A query's `filter` (`installed`, `favourite`, `hidden`, `status`, `store`, `category`, `platform`, `search`, `keys`; a key not given, or not of its type, does not filter), read once and checked against the game itself: a page then builds the records of its own games only.
#[derive(Default)]
struct GameFilter<'a> {
    installed: Option<bool>,
    favourite: Option<bool>,
    hidden: Option<bool>,
    status: Option<&'a str>,
    /// Against [`store_of`], ignoring ASCII case.
    store: Option<&'a str>,
    category: Option<&'a str>,
    platform: Option<&'a str>,
    /// Trimmed and lowercased: found in the lowercased title.
    search: Option<String>,
    keys: Option<HashSet<&'a str>>,
}

impl<'a> GameFilter<'a> {
    fn new(filter: Option<&'a Value>) -> Self {
        let Some(f) = filter.and_then(Value::as_object) else { return Self::default() };
        let flag = |k: &str| f.get(k).and_then(Value::as_bool);
        let text = |k: &str| f.get(k).and_then(Value::as_str);
        Self {
            installed: flag("installed"),
            favourite: flag("favourite"),
            hidden: flag("hidden"),
            status: text("status"),
            store: text("store"),
            category: text("category"),
            platform: text("platform"),
            search: text("search").map(|q| q.trim().to_lowercase()),
            keys: f.get("keys").and_then(Value::as_array).map(|keys| keys.iter().filter_map(Value::as_str).collect()),
        }
    }

    fn matches(&self, g: &CollectionGame, cats: &Categories) -> bool {
        let flag = |want: Option<bool>, v: bool| want.is_none_or(|want| want == v);
        flag(self.installed, g.installed)
            && flag(self.favourite, g.favourite)
            && flag(self.hidden, g.hidden)
            && self.status.is_none_or(|s| g.status_raw.as_deref() == Some(s))
            && self.store.is_none_or(|s| store_str(g).eq_ignore_ascii_case(s))
            && self.category.is_none_or(|c| cats.contains(c, &g.runner, &g.app_name))
            && self.platform.is_none_or(|p| g.metadata.as_ref().is_some_and(|m| m.platforms.iter().any(|x| x.eq_ignore_ascii_case(p))))
            && self.search.as_deref().is_none_or(|q| g.title.to_lowercase().contains(q))
            && self.keys.as_ref().is_none_or(|keys| keys.contains(g.key.as_str()))
    }
}

/// Keeps only the fields `projection` names (the key, title, app name, store and Steam app id always stay); `metadata.<key>` keeps one metadata field.
pub(super) fn project(rec: &mut GameRecord, projection: &[String]) {
    let has = |f: &str| projection.iter().any(|p| p == f);
    if !has("status") {
        rec.status = None;
    }
    if !has("categories") {
        rec.categories.clear();
    }
    if !has("platforms") {
        rec.platforms.clear();
    }
    if !has("rating") {
        rec.rating = None;
    }
    if !has("playtimeMins") {
        rec.playtime_mins = None;
    }
    if !has("lastPlayed") {
        rec.last_played = None;
    }
    if !has("notes") {
        rec.notes = None;
    }
    if !has("installPath") {
        rec.install_path = None;
    }
    if !has("coverPath") {
        rec.cover_path = None;
    }
    if !has("metadata") {
        rec.metadata.retain(|k, _| has(&format!("metadata.{k}")));
    }
}

fn session_record(s: &heronite_data::models::LocalGameSession) -> SessionRecord {
    SessionRecord {
        started_at: s.started_at.clone(),
        ended_at: (!s.ended_at.is_empty()).then(|| s.ended_at.clone()),
        duration_secs: s.elapsed_seconds.get().max(0.) as u64,
    }
}

impl LibraryHost for AppLibraryHost {
    fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String> {
        let lib = self.library()?;
        let Some(g) = lib.get(key) else { return Ok(None) };
        let (cats, ratings) = (Categories::load(&self.paths), heronite_data::ratings::load(&self.paths));
        Ok(Some(self.record(g, &cats, &ratings)))
    }

    fn query_games(&self, query: &GameQuery) -> Result<Vec<GameRecord>, String> {
        let lib = self.library()?;
        let (cats, ratings) = (Categories::load(&self.paths), heronite_data::ratings::load(&self.paths));
        let groups = query.smart_group.as_ref().map(|_| SmartGroups::load(&self.paths));
        let group = match (&query.smart_group, &groups) {
            (Some(id), Some(groups)) => Some(groups.get(id).ok_or_else(|| format!("no smart group {id}"))?),
            _ => None,
        };
        let facts = Facts {
            organize: heronite_data::organize::Organize {
                extras: None,
                ratings: Some(&ratings),
                categories: Some(&cats),
                statuses: &lib.statuses,
                ..Default::default()
            },
            wiki: None,
            updates: None,
            today: chrono::Local::now().date_naive(),
        };
        // Games before `offset` are only counted: a page builds the records of its own games, not of every game before it.
        let filter = GameFilter::new(query.filter.as_ref());
        let mut out = Vec::new();
        let mut skipped = 0;
        for g in &lib.games {
            if !filter.matches(g, &cats) || group.is_some_and(|grp| !grp.matches(g, &facts)) {
                continue;
            }
            if skipped < query.offset {
                skipped += 1;
                continue;
            }
            let mut rec = self.record_for(g, &cats, &ratings, query.projection.as_deref());
            if let Some(projection) = &query.projection {
                project(&mut rec, projection);
            }
            out.push(rec);
            if out.len() >= query.limit {
                break;
            }
        }
        Ok(out)
    }

    fn list_statuses(&self) -> Result<Vec<NamedItem>, String> {
        let statuses = heronite_data::status::load_statuses(&self.paths).map_err(|e| format!("{e:#}"))?;
        Ok(statuses.into_iter().map(|s| NamedItem { name: heronite_data::status::status_label(&s.name).to_owned(), id: s.id }).collect())
    }

    fn list_categories(&self) -> Result<Vec<NamedItem>, String> {
        Ok(Categories::load(&self.paths).names().map(|n| NamedItem { id: n.to_owned(), name: n.to_owned() }).collect())
    }

    fn list_smart_groups(&self) -> Result<Vec<NamedItem>, String> {
        Ok(SmartGroups::load(&self.paths).groups.into_iter().map(|g| NamedItem { id: g.id, name: g.name }).collect())
    }

    fn game_sessions(&self, key: &str) -> Result<Vec<SessionRecord>, String> {
        let g = self.game(key)?;
        Ok(g.sessions.as_ref().map(|list| list.iter().map(session_record).collect()).unwrap_or_default())
    }

    fn game_achievements(&self, key: &str, source: Option<&str>) -> Result<Vec<AchievementRecord>, String> {
        let g = self.game(key)?;
        achievements_of(&self.paths, &g, source)
    }

    fn stats_period(&self, days: u32) -> Result<PeriodStats, String> {
        let lib = self.library()?;
        let since = chrono::Utc::now() - chrono::Duration::days(i64::from(days));
        let mut stats = PeriodStats { days, ..Default::default() };
        let mut by_game: Vec<(String, u64)> = Vec::new();
        for g in &lib.games {
            let Some(sessions) = &g.sessions else { continue };
            let mut secs = 0u64;
            for s in sessions.iter() {
                let started = chrono::DateTime::parse_from_rfc3339(&s.started_at).ok();
                if started.is_some_and(|t| t >= since) {
                    secs += session_record(s).duration_secs;
                    stats.sessions += 1;
                }
            }
            if secs > 0 {
                by_game.push((g.key.clone(), secs / 60));
            }
        }
        stats.games_played = by_game.len() as u32;
        stats.total_minutes = by_game.iter().map(|(_, m)| m).sum();
        by_game.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        by_game.truncate(10);
        stats.top_games = by_game;
        Ok(stats)
    }

    fn cover_path(&self, key: &str) -> Result<Option<PathBuf>, String> {
        Ok(local_cover(self.game(key)?.as_ref()))
    }

    fn find_games_by_path(&self, path: &Path) -> Result<Vec<String>, String> {
        let lib = self.library()?;
        let root = path_key(path);
        Ok(lib.games.iter().filter(|g| game_paths(g).any(|p| path_key(p).starts_with(&root))).map(|g| g.key.clone()).collect())
    }

    fn launch_command(&self, key: &str) -> Result<(), String> {
        self.game(key)?;
        self.send(ExtAppAction::Launch(key.to_owned()))
    }

    fn stop_command(&self, key: &str) -> Result<(), String> {
        self.game(key)?;
        self.send(ExtAppAction::Stop(key.to_owned()))
    }

    fn install_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        self.game(key)?;
        let answer = self.ask(ext_id, |reply| ExtAppAction::Install { ext_id: ext_id.to_owned(), key: key.to_owned(), reply })?;
        answer.unwrap_or_else(|| Err("Heronite could not show the install".to_owned()))
    }

    fn uninstall_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        self.game(key)?;
        let answer = self.ask(ext_id, |reply| ExtAppAction::Uninstall { ext_id: ext_id.to_owned(), key: key.to_owned(), reply })?;
        answer.unwrap_or_else(|| Err("Heronite could not show the uninstall".to_owned()))
    }

    fn running_games(&self) -> Result<Vec<String>, String> {
        Ok(super::events::running_now())
    }

    fn downloads(&self) -> Result<heronite_ext::downloads::DownloadQueue, String> {
        Ok(super::downloads::queue_now())
    }

    fn pause_downloads(&self, ext_id: &str) -> Result<bool, String> {
        let queue = super::downloads::queue_now();
        if queue.queue.is_empty() || queue.state == heronite_ext::downloads::QueueState::Paused {
            return Ok(false);
        }
        self.send(ExtAppAction::PauseDownloads { ext_id: ext_id.to_owned() })?;
        Ok(true)
    }

    fn resume_downloads(&self, ext_id: &str) -> Result<bool, String> {
        // Only a pause of its own: the user's pause is the user's to end.
        if !super::downloads::queue_now().paused_by(ext_id) {
            return Ok(false);
        }
        self.send(ExtAppAction::ResumeDownloads { ext_id: ext_id.to_owned() })?;
        Ok(true)
    }

    fn is_hidden(&self, key: &str) -> bool {
        // The game alone: no record (categories, ratings) to build for it.
        self.library().ok().and_then(|lib| lib.get(key).map(|g| g.hidden)).unwrap_or(false)
    }

    fn hidden_locked(&self) -> bool {
        !crate::services::hidden_lock::open(&self.app_paths)
    }

    fn hardware(&self) -> Result<Option<HardwareInfo>, String> {
        // Read once: the computer does not change while Heronite runs.
        static HARDWARE: OnceLock<HardwareInfo> = OnceLock::new();
        let info = HARDWARE.get_or_init(|| crate::pages::settings::sysinfo::hardware_info(&crate::pages::settings::sysinfo::gather()));
        Ok(Some(info.clone()))
    }

    fn list_emulators(&self) -> Result<Vec<EmulatorInfo>, String> {
        super::store_emulated::list_emulators(&self.paths)
    }

    fn selected_games(&self) -> Result<Vec<String>, String> {
        let lib = self.library()?;
        Ok(super::events::selected_now().into_iter().filter(|key| lib.get(key).is_some()).collect())
    }

    fn app_info(&self) -> Result<AppInfo, String> {
        // Each of these is process-wide: readable off the UI thread.
        let console = crate::console::active();
        Ok(AppInfo {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            language: heronite_i18n::current().code().to_owned(),
            mode: if console { AppMode::Console } else { AppMode::Desktop },
            scheme: if crate::theme::is_light() { ColorScheme::Light } else { ColorScheme::Dark },
            os: std::env::consts::OS.to_owned(),
            route: (!console).then(super::events::shown_route),
        })
    }

    fn apply_batch(&self, ext_id: &str, label: &str, changes: Vec<LibraryChange>) -> Result<UndoEntry, String> {
        let entry = self.write_batch(ext_id, label, changes)?;
        self.send(ExtAppAction::ReloadLibrary)?;
        Ok(entry)
    }

    fn undo_batch(&self, ext_id: &str, entry: &UndoEntry) -> Result<(), String> {
        let reverted = self.revert_batch(ext_id, entry)?;
        if !reverted.achievements.is_empty() {
            self.send(ExtAppAction::AchievementsChanged(reverted.achievements))?;
        }
        // Before the library is read again, which drops what names a category or a smart category that is gone.
        for follow in reverted.follows {
            self.send(ExtAppAction::FollowViews(follow))?;
        }
        self.send(ExtAppAction::ReloadLibrary)
    }

    fn set_achievements(&self, ext_id: &str, label: &str, games: Vec<AchievementImport>) -> Result<(UndoEntry, Vec<ImportCount>), String> {
        let (entry, counts, keys) = self.write_achievements(ext_id, label, games)?;
        // Written already: the call succeeded even if the app is closing.
        if !keys.is_empty() && self.send(ExtAppAction::AchievementsChanged(keys)).is_err() {
            log::debug!("extension {ext_id}: the achievements it imported show at the next start");
        }
        Ok((entry, counts))
    }

    fn update_achievements(
        &self,
        ext_id: &str,
        key: &str,
        updates: Vec<AchievementUpdate>,
        may_announce: &mut dyn FnMut() -> bool,
    ) -> Result<UnlockCount, String> {
        let running = super::events::running_now().iter().any(|k| k == key);
        let written = self.write_unlocks(ext_id, key, updates, running, may_announce)?;
        // Written already: the call succeeded even if the app is closing.
        if let Some(changed) = written.changed {
            if self.send(ExtAppAction::AchievementsChanged(vec![changed])).is_err() {
                log::debug!("extension {ext_id}: the achievements it unlocked show at the next start");
            }
        }
        if let Some((title, unlocks)) = written.announce {
            let action = ExtAppAction::AchievementsUnlocked { ext_id: ext_id.to_owned(), key: key.to_owned(), title, unlocks };
            if self.send(action).is_err() {
                log::debug!("extension {ext_id}: the app is closing, its unlocks are not announced");
            }
        }
        Ok(written.count)
    }

    fn add_sessions(&self, ext_id: &str, label: &str, games: Vec<PlayHistory>) -> Result<(UndoEntry, Vec<HistoryCount>), String> {
        let (entry, counts, _) = self.write_history(ext_id, label, games)?;
        // Written already: the call succeeded even if the app is closing.
        if !entry.changes.is_empty() && self.send(ExtAppAction::ReloadLibrary).is_err() {
            log::debug!("extension {ext_id}: the play history it imported shows at the next start");
        }
        Ok((entry, counts))
    }

    fn set_art(&self, ext_id: &str, label: &str, games: Vec<ArtGift>) -> Result<(UndoEntry, Vec<ArtOutcome>), String> {
        let (entry, outcomes) = self.write_art(ext_id, label, games)?;
        // Written already: the call succeeded even if the app is closing. The
        // library read again shows the new pictures (new files, new addresses).
        if !entry.changes.is_empty() && self.send(ExtAppAction::ReloadLibrary).is_err() {
            log::debug!("extension {ext_id}: the pictures it gave show at the next start");
        }
        Ok((entry, outcomes))
    }

    fn create_category(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, String), String> {
        let made = self.write_new_category(ext_id, label, name)?;
        self.written(ext_id, None);
        Ok(made)
    }

    fn rename_category(&self, ext_id: &str, label: &str, from: &str, to: &str) -> Result<(UndoEntry, String), String> {
        let (entry, follow) = self.write_category_rename(ext_id, label, from, to)?;
        self.written(ext_id, Some(follow));
        Ok((entry, to.trim().to_owned()))
    }

    fn delete_category(&self, ext_id: &str, label: &str, name: &str) -> Result<Option<UndoEntry>, String> {
        let Some((entry, follow)) = self.write_category_delete(ext_id, label, name)? else { return Ok(None) };
        self.written(ext_id, Some(follow));
        Ok(Some(entry))
    }

    fn create_smart_group(&self, ext_id: &str, label: &str, group: NewSmartGroup) -> Result<(UndoEntry, String), String> {
        let made = self.write_new_smart_group(ext_id, label, group)?;
        self.written(ext_id, None);
        Ok(made)
    }

    fn delete_smart_group(&self, ext_id: &str, label: &str, id: &str) -> Result<Option<UndoEntry>, String> {
        let Some((entry, follow)) = self.write_smart_group_delete(ext_id, label, id)? else { return Ok(None) };
        self.written(ext_id, Some(follow));
        Ok(Some(entry))
    }

    fn create_status(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, NamedItem), String> {
        let made = self.write_new_status(ext_id, label, name)?;
        self.written(ext_id, None);
        Ok(made)
    }

    fn remove_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        self.game(key)?;
        let answer = self.ask(ext_id, |reply| ExtAppAction::RemoveGame { ext_id: ext_id.to_owned(), key: key.to_owned(), reply })?;
        answer.unwrap_or_else(|| Err("Heronite could not show Remove from Collection".to_owned()))
    }

    fn add_local_game(&self, ext_id: &str, spec: SideloadSpec) -> Result<String, String> {
        let key = self.write_local_game(ext_id, spec)?;
        self.send(ExtAppAction::ReloadLibrary)?;
        Ok(key)
    }

    fn sync_store_games(&self, ext_id: &str, store: &str, games: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
        let covers = games.iter().any(|g| g.cover.is_some());
        let report = self.write_store_games(ext_id, store, games)?;
        if report.added + report.updated > 0 {
            self.send(ExtAppAction::ReloadLibrary)?;
        }
        // Fetched afterwards, on their own thread: a sync may list thousands of games.
        if covers {
            super::store_covers::synced(self, ext_id);
        }
        Ok(report)
    }

    fn remove_owned_games(&self, ext_id: &str, keys: Vec<String>) -> Result<usize, String> {
        let removed = self.delete_owned_games(ext_id, &keys)?;
        if removed > 0 {
            self.send(ExtAppAction::ReloadLibrary)?;
        }
        Ok(removed)
    }

    fn open_metadata_editor(&self, key: &str) -> Result<(), String> {
        self.game(key)?;
        self.send(ExtAppAction::OpenMetadataEditor(key.to_owned()))
    }

    fn open_covers(&self, key: &str) -> Result<(), String> {
        self.game(key)?;
        self.send(ExtAppAction::OpenCovers(key.to_owned()))
    }

    fn open_game_settings(&self, key: &str) -> Result<(), String> {
        self.game(key)?;
        self.send(ExtAppAction::OpenGameSettings { key: key.to_owned(), tab: None })
    }

    fn fetch_metadata(&self, key: &str) -> Result<(), String> {
        self.game(key)?;
        self.send(ExtAppAction::FetchMetadata(key.to_owned()))
    }

    fn notify(&self, ext_id: &str, req: NotificationRequest) -> Result<(), String> {
        let error = matches!(req.tone, Tone::Danger | Tone::Warning);
        self.send(ExtAppAction::Notify {
            ext_id: ext_id.to_owned(),
            title: req.title,
            body: req.message,
            error,
            action: req.action,
            system: req.system,
        })
    }

    fn desktop_view(&self) -> Result<Option<heronite_ext::desktop::DesktopView>, String> {
        Ok(if crate::console::active() { None } else { super::events::desktop_view() })
    }

    fn set_view(&self, ext_id: &str, patch: heronite_ext::desktop::ViewPatch) -> Result<(), String> {
        self.desktop(ext_id, super::DesktopRequest::SetView(patch))
    }

    fn run_action(&self, ext_id: &str, action: heronite_package::desktop_action::DesktopAction) -> Result<(), String> {
        self.desktop(ext_id, super::DesktopRequest::Run(action))
    }

    fn navigate(&self, route: &str) -> Result<(), String> {
        if let Some(key) = route.strip_prefix("game:") {
            self.game(key)?;
        }
        self.send(ExtAppAction::Navigate(route.to_owned()))
    }

    fn set_grid_policy(&self, ext_id: &str, patch: GridPolicyPatch) -> Result<(), String> {
        self.send(ExtAppAction::SetGridPolicy { ext_id: ext_id.to_owned(), policy: GridProposal::from_patch(&patch) })
    }

    fn start_web_login(&self, ext_id: &str, req: WebLoginRequest) -> Result<(), String> {
        self.send(ExtAppAction::RequestWebLogin { ext_id: ext_id.to_owned(), spec: req })
    }

    fn open_surface(&self, ext_id: &str, surface: &str, props: Value) -> Result<(), String> {
        self.send(ExtAppAction::OpenSurfaceFor { ext_id: ext_id.to_owned(), surface: surface.to_owned(), props })
    }

    fn open_url(&self, ext_id: &str, url: &str) -> Result<(), String> {
        if !heronite_package::id::https_url(url) {
            return Err("only https addresses open in the browser".to_owned());
        }
        log::info!("extension {ext_id} opens {} in the browser", heronite_package::net::shown(url));
        heronite_platform::shell::open(url).map_err(|e| format!("the browser could not be opened: {e}"))
    }

    fn pick_path(&self, ext_id: &str, req: PickRequest) -> Result<Option<PathBuf>, String> {
        let answer = self.ask(ext_id, |reply| ExtAppAction::PickPath { ext_id: ext_id.to_owned(), req, reply })?;
        answer.unwrap_or_else(|| Err("the file chooser could not be shown".to_owned()))
    }

    fn save_as(&self, ext_id: &str, req: SaveAsRequest) -> Result<Option<PathBuf>, String> {
        let answer = self.ask(ext_id, |reply| ExtAppAction::SaveAs { ext_id: ext_id.to_owned(), req, reply })?;
        answer.unwrap_or_else(|| Err("the save dialog could not be shown".to_owned()))
    }

    fn request_permission(&self, ext_id: &str, req: PermissionRequest) -> Result<bool, String> {
        // Nobody to answer (no window): not allowed this time.
        Ok(self.ask(ext_id, |reply| ExtAppAction::RequestPermission { ext_id: ext_id.to_owned(), req, reply })?.unwrap_or(false))
    }

    fn ask_user(&self, ext_id: &str, question: Question) -> Result<QuestionAnswer, String> {
        // Closed without an answer (the extension went away, the window closed): cancelled.
        let answer = self.ask(ext_id, |reply| ExtAppAction::AskUser { ext_id: ext_id.to_owned(), question, reply })?;
        answer.unwrap_or(Ok(QuestionAnswer::Cancelled))
    }

    fn copy_text(&self, ext_id: &str, req: CopyRequest) -> Result<(), String> {
        self.send(ExtAppAction::Copy { ext_id: ext_id.to_owned(), text: req.text, label: req.label })
    }

    fn dismiss_user_waits(&self, ext_id: &str) {
        let n = self.waits.dismiss(ext_id);
        if n > 0 {
            log::info!("extension {ext_id} went away: {n} of its questions to the user were dismissed");
        }
    }
}

/// Extension API names are independent of the translated tab labels.
fn source_key(source: Source) -> &'static str {
    match source {
        Source::Steam => "steam",
        Source::Gog => "gog",
        Source::Epic => "epic",
        Source::RetroAchievements => "retroachievements",
        Source::Local => "local",
        Source::Rpcs3 => "rpcs3",
        Source::ShadPs4 => "shadps4",
        Source::Xenia => "xenia",
        Source::Extension => "imported",
    }
}

/// A query only reads Heronite's saved copy, never the game files. Consult
/// the same source order as the dialog, including when a source is off.
fn achievements_of(paths: &DataPaths, g: &CollectionGame, source: Option<&str>) -> Result<Vec<AchievementRecord>, String> {
    let prefs = heronite_achievements::prefs::read(&heronite_data::AppPaths::for_data(paths));
    let order = heronite_achievements::target::order_of(&heronite_achievements::targets_with(g, &prefs));
    let mut copy = heronite_achievements::store::read(paths, &g.runner, &g.app_name);
    if copy.set(Source::Steam).is_some() {
        use heronite_achievements::{accounts, sources::steam};
        let accounts = accounts::read(paths);
        let client = if accounts.steam_web.as_ref().is_some_and(|web| web.library) { None } else { steam::client_account(paths) };
        steam::discard_other_player(&mut copy, &accounts, client.as_ref().map(|p| p.id.as_str()));
    }
    let set = match source {
        None | Some("primary") => copy.primary(&order),
        Some(name) => {
            let source = Source::ALL.into_iter().find(|s| source_key(*s) == name).ok_or("unknown achievement source")?;
            if !order.contains(&source) {
                return Ok(Vec::new());
            }
            copy.set(source)
        }
    };
    let Some(set) = set else { return Ok(Vec::new()) };
    Ok(set
        .achievements
        .iter()
        .map(|a| {
            let secret = a.hidden && !a.unlocked;
            AchievementRecord {
                source: source_key(set.source).to_owned(),
                id: a.id.clone(),
                name: if secret { String::new() } else { a.name.clone() },
                unlocked: a.unlocked,
                unlocked_at: a.unlocked_at.map(|t| t.to_rfc3339()),
                progress: a.progress.filter(|_| !secret).map(|p| (p.current, p.max)),
            }
        })
        .collect())
}

#[cfg(test)]
#[path = "library_host_tests.rs"]
mod tests;
