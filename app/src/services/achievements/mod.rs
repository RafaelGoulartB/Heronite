mod emulators;
#[cfg(target_os = "linux")]
mod file_watch;
mod local;
mod moments;

pub use local::{LocalAction, LocalStatus};

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use gpui_kit::*;
use heronite_achievements::accounts::{self, Accounts};
use heronite_achievements::live;
use heronite_achievements::prefs::{self, Prefs};
use heronite_achievements::sources::{retro, steam, Ctx};
use heronite_achievements::target::order_of;
use heronite_achievements::{store, sync, Achievement, GameAchievements, Problem, Source, SourceTarget};
use heronite_data::{AppPaths, CollectionGame, DataPaths};
use heronite_i18n::{tr, trn};
use heronite_launch::LaunchEvent;
use heronite_metadata::{Endpoints, Http};

use crate::overlay::Unlock;

/// Maximum age of the source timestamp for an automatic capture.
/// A late poll can still deliver the normal achievement notice.
pub(crate) const MOMENT_MAX_AGE: chrono::Duration = chrono::Duration::seconds(10);

/// A copy read this long ago is refreshed when the game is focused.
const STALE: chrono::Duration = chrono::Duration::hours(6);
/// A source that said "no achievements" is asked again after this long.
const STALE_NONE: chrono::Duration = chrono::Duration::days(3);
/// Wait after a game exits, so the store (or Steam's files) catch up.
const AFTER_EXIT: Duration = Duration::from_secs(20);
/// A game is not refreshed again sooner than this, whatever asks.
const MIN_GAP: Duration = Duration::from_secs(60);
/// How long a session that ended is kept for the refreshes after it (the one `AFTER_EXIT` later, or one asked sooner).
const ENDED_FOR: Duration = Duration::from_secs(60);

/// What the service knows about one game (`runner_appName`).
#[derive(Clone, Default)]
pub struct GameEntry {
    pub game: Arc<GameAchievements>,
    /// The order of its sources (the set shown is the first with achievements).
    pub order: Vec<Source>,
    /// Why a source gave nothing at the last refresh.
    pub problems: Vec<(Source, Problem)>,
    pub loaded: bool,
    /// A refresh runs (shown: "Updating…").
    pub refreshing: bool,
    pub local: LocalStatus,
    /// A live check reads it (not shown: it comes every few seconds while the game runs).
    live_reading: bool,
    refreshed_at: Option<Instant>,
    /// A source became available while the game was already in the cache.
    new_source: bool,
    /// The refresh after the game ended came while it was being read: it runs once that read is done.
    refresh_after: bool,
    /// The session that ended, for that refresh.
    after_session: Option<AfterSession>,
}

/// A game's session that just ended, for the refresh after it.
#[derive(Clone)]
struct AfterSession {
    since: DateTime<Utc>,
    /// The sources its live check read: what they unlocked in the session is told even when the check missed it (an unlock in its last seconds).
    sources: Vec<Source>,
}

impl AfterSession {
    /// Two sessions that ended before their refresh ran: from the first start, with the sources of both.
    fn with(mut self, other: Option<AfterSession>) -> AfterSession {
        if let Some(other) = other {
            self.since = self.since.min(other.since);
            for source in other.sources {
                if !self.sources.contains(&source) {
                    self.sources.push(source);
                }
            }
        }
        self
    }
}

impl GameEntry {
    /// Installing a game or changing the enabled sources must not release
    /// the entry's writer while a store or live read is still in flight.
    fn set_order(&mut self, order: Vec<Source>) {
        if self.order == order {
            return;
        }
        self.new_source |= order.iter().any(|s| s.is_read() && !self.order.contains(s));
        self.problems.retain(|(s, _)| order.contains(s));
        if !order.contains(&Source::Local) {
            self.local.cancel_pending();
        }
        self.order = order;
        self.refreshed_at = None;
    }

    fn refresh_new_source(&mut self) -> bool {
        self.new_source && self.refresh_now_or_after_read()
    }

    fn refresh_now_or_after_read(&mut self) -> bool {
        self.refreshed_at = None;
        if self.busy() {
            self.refresh_after = true;
            return false;
        }
        true
    }

    /// One read at a time: a refresh or a live check.
    fn busy(&self) -> bool {
        self.refreshing || self.live_reading
    }

    pub fn primary(&self) -> Option<&heronite_achievements::AchievementSet> {
        self.game.primary(&self.order)
    }

    /// The problem of the first source, when it has no set to show.
    pub fn problem(&self) -> Option<&(Source, Problem)> {
        if self.primary().is_some() {
            return None;
        }
        self.problems.first()
    }
}

/// A game the service can refresh without the Collection.
#[derive(Clone)]
struct Known {
    runner: String,
    app_name: String,
    title: String,
    /// Potential sources only. Apply the current preferences at dispatch,
    /// even for a game queued before the user changed them.
    available: Vec<SourceTarget>,
}

impl Known {
    fn of(game: &CollectionGame) -> Self {
        let all = Prefs { game_files: true, emulator_trophies: true, ..Prefs::default() };
        Self {
            runner: game.runner.clone(),
            app_name: game.app_name.clone(),
            title: game.title.clone(),
            available: heronite_achievements::targets_with(game, &all),
        }
    }

    fn targets(&self, prefs: Prefs) -> Vec<SourceTarget> {
        self.available
            .iter()
            .filter(|target| match target {
                SourceTarget::Local(_) => prefs.game_files,
                SourceTarget::Trophies(_) => prefs.emulator_trophies,
                _ => true,
            })
            .cloned()
            .collect()
    }
}

/// Which session authorized a read. Its notification window may include
/// a previous session. Only the current session can authorize a capture.
struct LiveRead {
    sources: Vec<Source>,
    since: DateTime<Utc>,
    permission: std::sync::Weak<()>,
}

struct Live {
    key: String,
    moments: moments::Session,
    /// When the session started: what was unlocked before is history.
    since: DateTime<Utc>,
    /// The sources it reads (the ones the options allow).
    sources: Vec<Source>,
    /// The sources a check asked for while the game was being read: they are read after.
    pending: Vec<Source>,
    /// The sources read on a timer ([`live::polled`]) that are still asked this session, how often, and when next.
    polled: Vec<Source>,
    poll_every: Duration,
    poll_at: Instant,
    failures: live::Failures,
    #[cfg(target_os = "linux")]
    relocate: Option<futures::channel::mpsc::Sender<()>>,
    _task: Task<()>,
}

#[cfg(target_os = "linux")]
impl Live {
    fn relocate(&mut self, source: Source) {
        if let Some(tx) = self.relocate.as_mut().filter(|_| self.sources.contains(&source)) {
            let _ = tx.try_send(());
        }
    }
}

/// "Update now" of Settings: how far it got.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Bulk {
    pub done: usize,
    pub total: Option<usize>,
    pub running: bool,
    pub steam_error: Option<&'static str>,
}

impl Bulk {
    fn next_game(&mut self, queue: &mut VecDeque<String>) -> Option<String> {
        // Another game's live read can finish while we wait for the keyring.
        // An empty queue only means "finished" once the list is ready.
        self.total?;
        let next = queue.pop_front();
        if next.is_some() {
            self.done += 1;
        } else {
            self.running = false;
        }
        next
    }
}

pub struct Achievements {
    data_paths: DataPaths,
    app_paths: AppPaths,
    accounts: Accounts,
    /// Last local Steam player observed by the worker. Never saved with the credentials.
    steam_client: Option<steam::ClientAccount>,
    prefs: Prefs,
    writing_prefs: Option<Task<()>>,
    games: HashMap<String, GameEntry>,
    known: HashMap<String, Known>,
    /// Launch events and the overlay carry only the app name.
    by_app: HashMap<String, String>,
    queue: VecDeque<String>,
    pub bulk: Bulk,
    /// What each emulator's RetroAchievements login looks like, at the last write or check.
    emulators: Vec<heronite_achievements::emulators::Status>,
    /// One client for the reads, so they reuse its connections (a running Epic game is asked every 30 s).
    http: Http,
    /// The user signed out while an emulator was open: their login is cleared from it once it closes (`retry_running_emulators`).
    emulator_sign_out: Option<String>,
    /// The user's home (where the emulators keep their settings).
    home: std::path::PathBuf,
    /// The games that run, and which of them are checked live.
    sessions: live::Sessions,
    /// Cancel pending lookups on exit or a change of capture preferences.
    starting: HashMap<String, Task<()>>,
    lives: HashMap<String, Live>,
    /// When each running game started (its live check counts from there, even one that starts later, when the options change mid-session).
    started_at: HashMap<String, DateTime<Utc>>,
    /// The sessions that ended (by app name, and when), until the refresh `AFTER_EXIT` later takes them: a refresh asked meanwhile tells what they unlocked too.
    ended: HashMap<String, (AfterSession, Instant)>,
}

struct AchievementsGlobal(Entity<Achievements>);
impl Global for AchievementsGlobal {}

/// The Steam page already saved the shared key and the selected account.
pub(super) fn steam_changed(web: Option<accounts::SteamWeb>, client: Option<steam::ClientAccount>, cx: &mut App) {
    if let Some(svc) = cx.try_global::<AchievementsGlobal>().map(|g| g.0.clone()) {
        svc.update(cx, |this, cx| {
            this.steam_client = client;
            this.accounts.steam_web = web;
            this.accounts.steam_web_api_key = None;
            this.filter_steam_games();
            this.bulk.steam_error = None;
            this.refresh_source(Source::Steam, cx);
        });
    }
}

/// The service (created on first use; it moves the old GOG cache over).
pub fn get(cx: &mut App) -> Entity<Achievements> {
    if let Some(g) = cx.try_global::<AchievementsGlobal>() {
        return g.0.clone();
    }
    let data_paths = DataPaths::detect();
    let app_paths = AppPaths::for_data(&data_paths);
    let entity = cx.new(|cx| Achievements::new(data_paths, app_paths, cx));
    cx.set_global(AchievementsGlobal(entity.clone()));
    // A newly installed emulator gets the login too.
    entity.update(cx, |s, cx| s.sync_emulators(None, cx));
    entity
}

/// Achievements are on: their game section (Settings → Appearance → Game sections, which Settings → Achievements switches too) is shown.
pub fn enabled() -> bool {
    crate::theme::appearance().sections.shown(heronite_data::appearance::Section::Achievements)
}

pub fn key_of(runner: &str, app_name: &str) -> String {
    format!("{runner}_{app_name}")
}

/// The interface language changed: refresh the loaded games whose sources localize (ignoring `MIN_GAP`) so their titles and descriptions follow.
pub fn on_language_changed(cx: &mut App) {
    if !enabled() {
        return;
    }
    let Some(entity) = cx.try_global::<AchievementsGlobal>().map(|g| g.0.clone()) else { return };
    entity.update(cx, |this, cx| {
        let keys: Vec<String> = this
            .games
            .iter_mut()
            .filter(|(_, e)| e.order.iter().any(|s| s.is_localized()))
            .filter_map(|(k, e)| if e.refresh_now_or_after_read() { Some(k.clone()) } else { None })
            .collect();
        for key in keys {
            this.refresh(&key, cx);
        }
    });
}

/// Return whether existing games must be rechecked against a different player.
fn update_client(current: &mut Option<steam::ClientAccount>, player: Option<steam::ClientAccount>) -> bool {
    let Some(player) = player else { return false };
    if current.as_ref().is_some_and(|c| c.observed > player.observed) {
        return false;
    }
    let changed = current.as_ref().is_none_or(|c| c.id != player.id);
    *current = Some(player);
    changed
}

/// A read started before the account switch must not show the old player's
/// unlocks or trigger a notification while its replacement is queued.
fn for_current_player(mut out: sync::Outcome, accounts: &Accounts, client: Option<&str>) -> sync::Outcome {
    if steam::discard_other_player(&mut out.game, accounts, client) {
        out.new_unlocks.retain(|(source, _)| *source != Source::Steam);
    }
    out
}

/// Whether any source of `order` in `copy` needs a refresh (too old, or fetched in another interface language for a localized source); what an extension imported is never read again.
fn is_stale(copy: &GameAchievements, order: &[Source], lang: &str, now: DateTime<Utc>) -> bool {
    order.iter().filter(|s| s.is_read()).any(|s| match (copy.set(*s), copy.empty_at.get(s)) {
        (Some(set), _) => now - set.fetched_at > STALE || (s.is_localized() && set.lang.as_deref() != Some(lang)),
        (None, Some(at)) => now - *at > STALE_NONE,
        (None, None) => true,
    })
}

impl Achievements {
    fn new(data_paths: DataPaths, app_paths: AppPaths, cx: &mut Context<Self>) -> Self {
        let accounts = accounts::read(&data_paths);
        let prefs = prefs::read(&app_paths);
        if heronite_achievements::migrate::needs_gog_cache(&data_paths) {
            let paths = data_paths.clone();
            cx.background_spawn(async move {
                match heronite_achievements::migrate::gog_cache(&paths) {
                    Ok(n) => log::info!("moved the achievements of {n} GOG games into the local copy"),
                    Err(e) => log::warn!("moving the GOG achievements cache: {e:#}"),
                }
            })
            .detach();
        }
        Self {
            data_paths,
            app_paths,
            accounts,
            steam_client: None,
            prefs,
            writing_prefs: None,
            games: HashMap::new(),
            known: HashMap::new(),
            by_app: HashMap::new(),
            queue: VecDeque::new(),
            bulk: Bulk::default(),
            emulators: Vec::new(),
            http: Http::new(Endpoints::default()),
            emulator_sign_out: None,
            home: dirs::home_dir().unwrap_or_default(),
            sessions: live::Sessions::default(),
            starting: HashMap::new(),
            lives: HashMap::new(),
            started_at: HashMap::new(),
            ended: HashMap::new(),
        }
    }

    pub fn entry(&self, key: &str) -> Option<&GameEntry> {
        self.games.get(key)
    }

    pub fn prefs(&self) -> Prefs {
        self.prefs
    }

    pub fn accounts(&self) -> &Accounts {
        &self.accounts
    }

    fn remember(&mut self, known: Known) -> String {
        let key = key_of(&known.runner, &known.app_name);
        if let Some(entry) = self.games.get_mut(&key) {
            entry.set_order(order_of(&known.targets(self.prefs)));
        }
        self.by_app.insert(known.app_name.clone(), key.clone());
        self.known.insert(key.clone(), known);
        key
    }

    fn known_for_app(&self, app: &str) -> Option<&Known> {
        let key = self.lives.get(app).map(|l| &l.key).or_else(|| self.by_app.get(app))?;
        self.known.get(key)
    }

    /// The Collection shows `game`: read its copy, and refresh it when old.
    pub fn want(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        if !enabled() {
            return;
        }
        // A game with no source of its own is read too: an extension may have imported its achievements.
        let key = self.remember(Known::of(game));
        if let Some(entry) = self.games.get_mut(&key) {
            if entry.refresh_new_source() {
                self.refresh(&key, cx);
            }
        } else {
            self.read_copy(key, false, cx);
        }
    }

    /// The entry of a game by its app name (how the overlay knows the game that runs).
    pub fn entry_of_app(&self, app_name: &str) -> Option<&GameEntry> {
        let k = self.known_for_app(app_name)?;
        self.games.get(&key_of(&k.runner, &k.app_name))
    }

    /// The overlay is open over `app_name`: read its copy (the Collection may never have shown it), and with `refresh` read its sources again (at most once a minute, like every refresh).
    pub fn want_playing(&mut self, app_name: &str, refresh: bool, cx: &mut Context<Self>) {
        if !enabled() {
            return;
        }
        if let Some(known) = self.known_for_app(app_name) {
            let key = key_of(&known.runner, &known.app_name);
            if !self.games.contains_key(&key) {
                self.read_copy(key, refresh, cx);
            } else if refresh {
                self.refresh(&key, cx);
            }
            return;
        }
        let (paths, name, prefs) = (self.data_paths.clone(), app_name.to_string(), self.prefs);
        cx.spawn(async move |this, cx| {
            let Some(known) = cx.background_spawn(async move { find_game(&paths, &name, &prefs) }).await else { return };
            this.update(cx, |this, cx| {
                let key = this.remember(known);
                if !this.games.contains_key(&key) {
                    this.read_copy(key, refresh, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn filter_steam_games(&mut self) {
        #[cfg(target_os = "linux")]
        for live in self.lives.values_mut() {
            live.relocate(Source::Steam);
        }
        let player = self.steam_client.as_ref().map(|p| p.id.as_str());
        for entry in self.games.values_mut().filter(|e| e.game.set(Source::Steam).is_some()) {
            if steam::discard_other_player(Arc::make_mut(&mut entry.game), &self.accounts, player) {
                entry.new_source = true;
                entry.refreshed_at = None;
            }
        }
    }

    fn observe_steam_client(&mut self, player: Option<steam::ClientAccount>, cx: &mut Context<Self>) {
        if self.accounts.steam_web.as_ref().is_some_and(|w| w.library) {
            return;
        }
        if update_client(&mut self.steam_client, player) {
            self.filter_steam_games();
            cx.notify();
        }
    }

    fn current_steam_read(&mut self, key: &str, mut out: sync::Outcome, cx: &mut Context<Self>) -> sync::Outcome {
        let player = out.steam_client.take();
        if let (Some(previous), Some(current)) = (&player, &self.steam_client) {
            if previous.observed < current.observed && previous.id != current.id {
                // An older read lost the race to a different player. Read
                // this game for the new player as soon as its writer is free.
                if let Some(entry) = self.games.get_mut(key) {
                    entry.refresh_after = true;
                }
            }
        }
        self.observe_steam_client(player, cx);
        for_current_player(out, &self.accounts, self.steam_client.as_ref().map(|p| p.id.as_str()))
    }

    /// Reads the copy of a known game, then refreshes it when it is old (or with `refresh`).
    fn read_copy(&mut self, key: String, refresh: bool, cx: &mut Context<Self>) {
        let Some(known) = self.known.get(&key) else { return };
        let (paths, runner, app_name) = (self.data_paths.clone(), known.runner.clone(), known.app_name.clone());
        let order = order_of(&known.targets(self.prefs));
        let check_client = order.contains(&Source::Steam) && !self.accounts.steam_web.as_ref().is_some_and(|web| web.library);
        self.games.insert(key.clone(), GameEntry { order, ..Default::default() });
        cx.spawn(async move |this, cx| {
            let (mut copy, client) = cx
                .background_spawn(async move {
                    let copy = store::read(&paths, &runner, &app_name);
                    let client = check_client.then(|| steam::client_account(&paths)).flatten();
                    (copy, client)
                })
                .await;
            this.update(cx, |this, cx| {
                this.observe_steam_client(client, cx);
                let Some(entry) = this.games.get_mut(&key) else { return };
                if entry.loaded {
                    return;
                }
                let now = Utc::now();
                let lang = heronite_i18n::current().code();
                steam::discard_other_player(&mut copy, &this.accounts, this.steam_client.as_ref().map(|p| p.id.as_str()));
                let stale = is_stale(&copy, &entry.order, lang, now);
                entry.game = Arc::new(copy);
                entry.loaded = true;
                cx.notify();
                if stale || refresh {
                    this.refresh(&key, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads every source of a game again (no-op while it is being read, or when it was read less than a minute ago).
    pub fn refresh(&mut self, key: &str, cx: &mut Context<Self>) {
        self.refresh_with(key, None, cx);
    }

    /// [`Self::refresh`]; with `after`, the game's session just ended.
    fn refresh_with(&mut self, key: &str, after: Option<AfterSession>, cx: &mut Context<Self>) {
        if !enabled() {
            return;
        }
        let Some(known) = self.known.get(key).cloned() else { return };
        let targets = known.targets(self.prefs);
        // A refresh asked right after the game ended (the Refresh button) tells what the session's live check missed, as the one `AFTER_EXIT` later would.
        let after = after.or_else(|| self.ended.get(&known.app_name).filter(|(_, at)| at.elapsed() <= ENDED_FOR).map(|(a, _)| a.clone()));
        let entry = self.games.entry(key.to_string()).or_insert_with(|| GameEntry { order: order_of(&targets), ..Default::default() });
        if entry.busy() || entry.refreshed_at.is_some_and(|t| t.elapsed() < MIN_GAP) {
            return;
        }
        entry.refreshing = true;
        entry.new_source = false;
        cx.notify();
        // The game runs: its live sources are read as its live check reads them (from the start of the session that just ended, when it started again within `AFTER_EXIT`).
        let read = self.lives.values().find(|l| l.key == key).map(|l| {
            let mut sources = l.sources.clone();
            let mut since = l.since;
            if let Some(a) = &after {
                sources.extend(a.sources.iter().filter(|s| !l.sources.contains(s)));
                since = since.min(a.since);
            }
            LiveRead { sources, since, permission: l.moments.permission() }
        });
        let (paths, accounts, http, key) = (self.data_paths.clone(), self.accounts.clone(), self.http.clone(), key.to_string());
        let lang = heronite_i18n::current().code();
        let after_since = after.as_ref().map(|a| a.since);
        let session = read.as_ref().map(|r| (r.sources.clone(), r.since));
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_spawn(async move {
                    let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang };
                    let out = match (&session, after_since) {
                        (Some((sources, since)), _) => {
                            let session = sync::Session { sources, since: *since };
                            sync::refresh_in_session(&ctx, &known.runner, &known.app_name, &targets, session)
                        }
                        (None, Some(since)) => sync::refresh_after_session(&ctx, &known.runner, &known.app_name, &targets, since),
                        (None, None) => sync::refresh(&ctx, &known.runner, &known.app_name, &targets),
                    };
                    (out, known.title)
                })
                .await;
            this.update(cx, |this, cx| this.refreshed(&key, out, read, after, cx)).ok();
        })
        .detach();
    }

    /// A refresh ended; `session` is the session it read for (its sources and start), `after` the one that had just ended.
    fn refreshed(
        &mut self,
        key: &str,
        (out, title): (sync::Outcome, String),
        session: Option<LiveRead>,
        after: Option<AfterSession>,
        cx: &mut Context<Self>,
    ) {
        let out = self.current_steam_read(key, out, cx);
        let Some(entry) = self.games.get_mut(key) else { return };
        entry.game = Arc::new(out.game);
        entry.loaded = true;
        entry.refreshing = false;
        if entry.local.finish(out.local) {
            #[cfg(target_os = "linux")]
            for live in self.lives.values_mut().filter(|l| l.key == key) {
                live.relocate(Source::Local);
            }
            // The local scan did not ask any of the game's other sources.
            entry.problems.retain(|(source, _)| *source != Source::Local);
            entry.problems.extend(out.problems);
            entry.refreshed_at = None;
        } else {
            entry.problems = out.problems;
            entry.refreshed_at = Some(Instant::now());
        }
        // A refresh while the game runs (the overlay's panel asked) may find the session's unlocks before its live check does; one after it ended, what its live check missed (to the desktop, the game is gone).
        let in_it = match (&session, &after) {
            (Some(read), _) => in_session(&out.new_unlocks, read.since, &read.sources),
            (None, Some(a)) => in_session(&out.new_unlocks, a.since, &a.sources),
            (None, None) => Vec::new(),
        };
        let over_game = over_game(&entry.game, &title, in_it);
        self.deliver(key, title, out.new_unlocks, over_game, session.map(|r| r.permission), cx);
        cx.notify();
        self.run_waiting_refresh(key, cx);
        self.next_in_queue(cx);
        // A live check that waited for this refresh.
        let waiting = self
            .lives
            .iter_mut()
            .find(|(_, l)| l.key == key && !l.pending.is_empty())
            .map(|(app, l)| (app.clone(), std::mem::take(&mut l.pending)));
        if let Some((app, sources)) = waiting {
            self.live_check(&app, &sources, cx);
        }
    }

    /// The refresh after the game ended waited for the read that just ended: it runs now.
    fn run_waiting_refresh(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.games.get_mut(key) else { return };
        if entry.local.pending() {
            self.run_local(key, cx);
            return;
        }
        if !std::mem::take(&mut entry.refresh_after) {
            return;
        }
        entry.refreshed_at = None;
        let after = entry.after_session.take();
        self.refresh_with(key, after, cx);
    }

    fn apply(&mut self, changes: Vec<live::Change>, cx: &mut Context<Self>) {
        for change in changes {
            match change {
                live::Change::Start(app_name) => self.start_live(app_name, cx),
                live::Change::Stop(app_name) => {
                    self.starting.remove(&app_name);
                    if let Some(l) = self.lives.remove(&app_name) {
                        log::info!("achievements: stopped the live check of {}", l.key);
                    }
                }
            }
        }
    }

    /// The options changed: the live checks start again with them (their sources may differ), for the games that run now too.
    fn restart_live(&mut self, cx: &mut Context<Self>) {
        let wanted = enabled() && live::wanted(&self.prefs);
        let changes = self.sessions.restart(wanted);
        self.apply(changes, cx);
    }

    /// Achievements may have been switched on or off (any appearance change calls this): checks start for the games that run, or all stop.
    pub fn sync_live(&mut self, cx: &mut Context<Self>) {
        let wanted = enabled() && live::wanted(&self.prefs);
        let changes = self.sessions.sync(wanted);
        self.apply(changes, cx);
    }

    /// Finds the running game (the Collection may never have shown it), then starts its check.
    fn start_live(&mut self, app_name: String, cx: &mut Context<Self>) {
        let armed_at = Utc::now();
        if let Some(known) = self.known_for_app(&app_name).cloned() {
            self.begin_live(app_name, Some(known), armed_at, cx);
            return;
        }
        let (paths, prefs) = (self.data_paths.clone(), self.prefs);
        let name = app_name.clone();
        let task = cx.spawn(async move |this, cx| {
            let lookup = name.clone();
            let known = cx.background_spawn(async move { find_game(&paths, &lookup, &prefs) }).await;
            this.update(cx, |this, cx| {
                this.starting.remove(&name);
                this.begin_live(name, known, armed_at, cx);
            })
            .ok();
        });
        self.starting.insert(app_name, task);
    }

    fn begin_live(&mut self, app_name: String, known: Option<Known>, armed_at: DateTime<Utc>, cx: &mut Context<Self>) {
        // The game ended, or the options changed, while it was found.
        if !self.sessions.is_watched(&app_name) || self.lives.contains_key(&app_name) {
            return;
        }
        let sources = known.as_ref().map(|k| live::sources_of(&self.prefs, &k.targets(self.prefs))).unwrap_or_default();
        let Some(known) = known.filter(|_| !sources.is_empty()) else {
            log::debug!("achievements: {app_name} has no source to check while it runs");
            self.sessions.not_watched(&app_name);
            return;
        };
        let key = self.remember(known.clone());
        let since = self.started_at.get(&app_name).copied().unwrap_or_else(Utc::now);
        let labels: Vec<&str> = sources.iter().map(|s| s.label()).collect();
        log::info!("achievements: checking {key} while it runs ({})", labels.join(", "));
        #[cfg(target_os = "linux")]
        let (task, relocate) = {
            let files = live::with_files(&sources);
            if files.is_empty() {
                (self.poll_files(app_name.clone(), known, Vec::new(), cx), None)
            } else {
                let (monitor, tx) = file_watch::Monitor::new();
                (self.watch_files(app_name.clone(), files, monitor, cx), Some(tx))
            }
        };
        #[cfg(not(target_os = "linux"))]
        let task = {
            let targets = known.available.iter().filter(|t| sources.contains(&t.source())).cloned().collect();
            self.poll_files(app_name.clone(), known, targets, cx)
        };
        let polled = live::polled(&sources);
        let moments = moments::Session::new(since.max(armed_at), &key, &app_name, &self.prefs, cx);
        self.lives.insert(
            app_name,
            Live {
                key,
                moments,
                since,
                sources,
                pending: Vec::new(),
                polled,
                poll_every: live::NETWORK_POLL,
                // Not at once: the game's launch may still be signing in to its store.
                poll_at: Instant::now() + live::NETWORK_POLL,
                failures: live::Failures::default(),
                #[cfg(target_os = "linux")]
                relocate,
                _task: task,
            },
        );
    }

    /// A settled file change asks for a live read. Server sources have their own deadlines.
    fn poll_files(&self, app_name: String, known: Known, targets: Vec<SourceTarget>, cx: &mut Context<Self>) -> Task<()> {
        let (paths, accounts, http) = (self.data_paths.clone(), self.accounts.clone(), self.http.clone());
        let on_change = live::with_files(&targets.iter().map(SourceTarget::source).collect::<Vec<_>>());
        cx.spawn(async move |this, cx| {
            let mut poll = live::Poll::default();
            let mut files: Arc<Vec<std::path::PathBuf>> = Arc::default();
            let mut n = 0u32;
            loop {
                if !on_change.is_empty() {
                    if n.is_multiple_of(live::RELOCATE_EVERY) {
                        let (paths, accounts, http, targets) = (paths.clone(), accounts.clone(), http.clone(), targets.clone());
                        let (runner, app) = (known.runner.clone(), known.app_name.clone());
                        files = Arc::new(
                            cx.background_spawn(async move {
                                let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
                                let pin = store::read(&paths, &runner, &app).local;
                                targets.iter().flat_map(|t| live::watched_files(&ctx, t, pin.as_ref())).collect::<Vec<_>>()
                            })
                            .await,
                        );
                    }
                    n = n.wrapping_add(1);
                    let look = |files: &Arc<Vec<std::path::PathBuf>>| {
                        let files = files.clone();
                        cx.background_spawn(async move { live::stamp(&files) })
                    };
                    if poll.see(look(&files).await) == live::Seen::Changed {
                        for _ in 0..live::SETTLE_TRIES {
                            cx.background_executor().timer(live::SETTLE).await;
                            if poll.see(look(&files).await) == live::Seen::Same {
                                break;
                            }
                        }
                        if this.update(cx, |this, cx| this.live_check(&app_name, &on_change, cx)).is_err() {
                            return;
                        }
                    }
                }
                let Ok(next_poll) = this.update(cx, |this, cx| this.poll_servers(&app_name, cx)) else { return };
                // Without files to watch (an Epic game) it sleeps until the next server read, and stops when none is left.
                let wait = match (on_change.is_empty(), next_poll) {
                    (false, _) => live::POLL,
                    (true, Some(at)) => at.saturating_duration_since(Instant::now()).max(live::POLL),
                    (true, None) => return,
                };
                cx.background_executor().timer(wait).await;
                let go_on = this
                    .update(cx, |this, cx| {
                        if !enabled() {
                            this.sync_live(cx);
                        }
                        this.lives.contains_key(&app_name)
                    })
                    .unwrap_or(false);
                if !go_on {
                    return;
                }
            }
        })
    }

    #[cfg(target_os = "linux")]
    fn watch_files(&self, app_name: String, sources: Vec<Source>, mut monitor: file_watch::Monitor, cx: &mut Context<Self>) -> Task<()> {
        let (paths, http) = (self.data_paths.clone(), self.http.clone());
        let locate = Arc::new(move |known: Known, accounts: &Accounts| {
            let ctx = Ctx { paths: &paths, http: &http, accounts, lang: "en" };
            let pin = store::read(&paths, &known.runner, &known.app_name).local;
            known
                .available
                .iter()
                .filter(|t| sources.contains(&t.source()))
                .map(|t| (t.source(), live::watched_files(&ctx, t, pin.as_ref())))
                .collect()
        });
        cx.spawn(async move |this, cx| {
            let mut changed = Vec::new();
            loop {
                let Ok(Some((server, lookup))) = this.update(cx, |this, cx| {
                    if !enabled() {
                        this.sync_live(cx);
                    }
                    let session = this.lives.get(&app_name)?;
                    let lookup =
                        if monitor.needs_paths() { Some((this.known.get(&session.key)?.clone(), this.accounts.clone())) } else { None };
                    if !changed.is_empty() {
                        this.live_check(&app_name, &changed, cx);
                    }
                    Some((this.poll_servers(&app_name, cx), lookup))
                }) else {
                    return;
                };
                let executor = cx.background_executor().clone();
                let locate = locate.clone();
                (monitor, changed) = cx
                    .background_spawn(async move {
                        if let Some((known, accounts)) = lookup {
                            monitor.locate(locate(known, &accounts));
                        }
                        let changed = monitor.next(server, |wait| executor.timer(wait)).await;
                        (monitor, changed)
                    })
                    .await;
            }
        })
    }

    /// Reads the polled sources of a running game when their time has come; when the next read is due (`None`: none left to read).
    fn poll_servers(&mut self, app_name: &str, cx: &mut Context<Self>) -> Option<Instant> {
        let live = self.lives.get_mut(app_name)?;
        if live.polled.is_empty() {
            return None;
        }
        if Instant::now() < live.poll_at {
            return Some(live.poll_at);
        }
        live.poll_at = Instant::now() + live.poll_every;
        let (due, next) = (live.polled.clone(), live.poll_at);
        self.live_check(app_name, &due, cx);
        Some(next)
    }

    /// Reads `wanted` of the live sources of a running game, or after the read of it that runs now.
    fn live_check(&mut self, app_name: &str, wanted: &[Source], cx: &mut Context<Self>) {
        let Some(live) = self.lives.get_mut(app_name) else { return };
        let key = live.key.clone();
        let Some(known) = self.known.get(&key).cloned() else { return };
        if key_of(&known.runner, &known.app_name) != key {
            return;
        }
        let targets = known.targets(self.prefs);
        let entry = self.games.entry(key.clone()).or_insert_with(|| GameEntry { order: order_of(&targets), ..Default::default() });
        if entry.busy() {
            for source in wanted {
                if !live.pending.contains(source) {
                    live.pending.push(*source);
                }
            }
            return;
        }
        let sources: Vec<Source> = live.sources.iter().copied().filter(|s| wanted.contains(s)).collect();
        if sources.is_empty() {
            return;
        }
        // Not drawn (no `cx.notify`): only a read that changes something is.
        entry.live_reading = true;
        let since = live.since;
        // What this read covers, kept for when it ends: the check may have stopped by then (the game ended, the options changed).
        let read = LiveRead { sources: sources.clone(), since, permission: live.moments.permission() };
        let (paths, accounts, http, app_name) = (self.data_paths.clone(), self.accounts.clone(), self.http.clone(), app_name.to_string());
        let lang = heronite_i18n::current().code();
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_spawn(async move {
                    let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang };
                    let out = sync::refresh_live(&ctx, &known.runner, &known.app_name, &targets, &sources, since);
                    (out, known.title)
                })
                .await;
            this.update(cx, |this, cx| this.live_checked(&app_name, &key, read, out, cx)).ok();
        })
        .detach();
    }

    /// A live read of `read` ended; `since` is the start of the session it read for (the game may have ended since: then its unlocks go to the desktop).
    fn live_checked(
        &mut self,
        app_name: &str,
        key: &str,
        session: LiveRead,
        (out, title): (sync::Outcome, String),
        cx: &mut Context<Self>,
    ) {
        let read = &session.sources;
        let out = self.current_steam_read(key, out, cx);
        let game = Arc::new(out.game);
        // A read that found nothing new changes nothing on screen: the views are not drawn again.
        let mut changed = false;
        if let Some(entry) = self.games.get_mut(key) {
            entry.live_reading = false;
            let diagnostics_changed = entry.local.update(out.local);
            // The other sources' problems stay: they were not read.
            let mut problems: Vec<(Source, Problem)> = entry.problems.iter().filter(|(s, _)| !read.contains(s)).cloned().collect();
            problems.extend(out.problems.iter().cloned());
            changed = out.changed || diagnostics_changed || !entry.loaded || problems != entry.problems;
            if changed {
                entry.game = game.clone();
                entry.problems = problems;
                entry.loaded = true;
            }
        }
        let mut again = Vec::new();
        let over_game = self::over_game(&game, &title, in_session(&out.new_unlocks, session.since, read));
        if let Some(l) = self.lives.get_mut(app_name).filter(|l| l.key == key) {
            again = std::mem::take(&mut l.pending);
            if session.permission.ptr_eq(&l.moments.permission()) {
                for (source, e) in l.failures.after_read(read, &out.problems) {
                    log::warn!("achievements of {key} from {} while it runs: {e}", source.label());
                }
                if let Some((polled, every)) = after_poll(&l.polled, l.poll_every, read, &out.problems, &game) {
                    (l.polled, l.poll_every, l.poll_at) = (polled, every, Instant::now() + every);
                }
            }
        }
        self.deliver(key, title, out.new_unlocks, over_game, Some(session.permission), cx);
        if changed {
            cx.notify();
        }
        // Before the live check asked again: that one then waits for it.
        self.run_waiting_refresh(key, cx);
        if !again.is_empty() {
            self.live_check(app_name, &again, cx);
        }
        self.next_in_queue(cx);
    }

    /// New unlocks: the ones of a game's session over it while it `running` (when asked), and a desktop notification of the others (when asked) and of the session's ones the overlay cannot draw (instead of them).
    fn announce(&self, title: &str, unlocks: &[(Source, Achievement)], over_game: &[Unlock], running: bool, cx: &mut Context<Self>) {
        let wanted = if self.prefs.overlay_notices { over_game } else { &[] };
        let overlay = crate::overlay::get(cx).filter(|_| running && !wanted.is_empty());
        let shown: Vec<bool> = match overlay {
            Some(overlay) => {
                overlay.update(cx, |o, cx| wanted.iter().map(|u| o.show_achievement(u.clone(), self.prefs.notice, cx)).collect())
            }
            None => vec![false; wanted.len()],
        };
        let missed = shown.iter().filter(|s| !**s).count();
        if missed > 0 {
            log::info!("{missed} new achievements in {title} cannot show over the game (no layer-shell, exclusive fullscreen, the option is off, or the game ended): they go to the desktop");
        }
        let desktop = for_the_desktop(self.prefs.notify, unlocks, wanted, &shown);
        if !desktop.is_empty() {
            notify_names(title, &desktop);
        }
    }

    /// Achievements extension `ext_id` unlocked in the set it imported for the running game `key` (`games.updateAchievements`), announced as the game's own live unlocks are: the desktop notification and the notice over the game, each as the user chose, and `achievement.unlocked` for the other extensions (never back to `ext_id`).
    pub fn announce_extension_unlocks(&mut self, ext_id: &str, key: &str, title: &str, unlocks: Vec<Achievement>, cx: &mut Context<Self>) {
        if !enabled() || unlocks.is_empty() {
            return;
        }
        let unlocks: Vec<(Source, Achievement)> = unlocks.into_iter().map(|a| (Source::Extension, a)).collect();
        let game = self.games.get(key).map(|e| e.game.clone()).unwrap_or_default();
        let over_game = self::over_game(&game, title, unlocks.clone());
        let running = self.lives.values().any(|l| l.key == key);
        self.announce(title, &unlocks, &over_game, running, cx);
        tell_extensions(key, &unlocks, Some(ext_id), cx);
    }

    /// Every launch event, from the hub: a game that runs is checked live, and one that ended is read again a little later.
    pub fn on_launch_event(&mut self, ev: &LaunchEvent, cx: &mut Context<Self>) {
        match ev {
            LaunchEvent::Running { app_name, .. } => {
                self.started_at.entry(app_name.clone()).or_insert_with(Utc::now);
                self.ended.retain(|_, (_, at)| at.elapsed() <= ENDED_FOR);
                let wanted = enabled() && live::wanted(&self.prefs);
                let change = self.sessions.started(app_name, wanted);
                self.apply(change.into_iter().collect(), cx);
                return;
            }
            // An error may come before the `Exited` (a playtime record that could not be written) or alone.
            LaunchEvent::Error { app_name, .. } => {
                self.session_end(app_name);
                let change = self.sessions.ended(app_name);
                self.apply(change.into_iter().collect(), cx);
                return;
            }
            LaunchEvent::Exited { .. } => {}
            _ => return,
        }
        let LaunchEvent::Exited { app_name, .. } = ev else { return };
        // Capture the runner before stopping the live check. A different
        // store can use the same app name during the post-exit delay.
        let finished = self.known_for_app(app_name).map(|k| key_of(&k.runner, &k.app_name));
        self.session_end(app_name);
        let change = self.sessions.ended(app_name);
        self.apply(change.into_iter().collect(), cx);
        self.retry_running_emulators(cx);
        if !enabled() {
            return;
        }
        let app_name = app_name.clone();
        let exited = Instant::now();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AFTER_EXIT).await;
            let known = this.update(cx, |this, _| finished.as_ref().and_then(|key| this.known.get(key)).cloned()).ok().flatten();
            let known = match known {
                Some(k) => Some(k),
                // The Collection never showed it (closed to the tray): find it.
                None => {
                    let paths = this.update(cx, |this, _| this.data_paths.clone()).ok();
                    let name = app_name.clone();
                    let prefs = this.update(cx, |this, _| this.prefs).unwrap_or_default();
                    cx.background_spawn(async move { paths.and_then(|p| find_game(&p, &name, &prefs)) }).await
                }
            };
            let Some(known) = known else { return };
            this.update(cx, |this, cx| {
                // A later session that ended meanwhile (the game started and closed again) keeps the entry for its own refresh.
                let later = this.ended.get(&known.app_name).is_some_and(|(_, at)| *at > exited);
                let after = if later {
                    this.ended.get(&known.app_name).map(|(a, _)| a.clone())
                } else {
                    this.ended.remove(&known.app_name).filter(|(_, at)| at.elapsed() <= ENDED_FOR).map(|(a, _)| a)
                };
                let key = this.remember(known);
                if let Some(e) = this.games.get_mut(&key) {
                    e.refreshed_at = None;
                    // A read still runs (a last live check): this one follows it instead of being dropped.
                    if e.busy() {
                        e.refresh_after = true;
                        e.after_session = after.map(|a| a.with(e.after_session.take())).or(e.after_session.take());
                        return;
                    }
                }
                this.refresh_with(&key, after, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The session of `app_name` ends now: its start and live sources are kept in `ended` for the refreshes after it.
    fn session_end(&mut self, app_name: &str) {
        let Some(since) = self.started_at.remove(app_name) else { return };
        let sources = self.lives.get(app_name).map(|l| l.sources.clone()).unwrap_or_default();
        let earlier = self.ended.remove(app_name).filter(|(_, at)| at.elapsed() <= ENDED_FOR).map(|(a, _)| a);
        self.ended.insert(app_name.to_string(), (AfterSession { since, sources }.with(earlier), Instant::now()));
    }

    /// Settings → "Update now": every game of the Collection with a source.
    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        if self.bulk.running || !enabled() {
            return;
        }
        self.bulk = Bulk { running: true, ..Default::default() };
        cx.notify();
        let paths = self.data_paths.clone();
        let steam = self.accounts.steam_web.clone();
        let prefs = self.prefs;
        cx.spawn(async move |this, cx| {
            let (games, error) = cx
                .background_spawn(async move {
                    // Only this explicit action may open the portal when the PC
                    // is the library source. Other stores still update on Cancel.
                    let error = steam.and_then(|web| match web.key(&paths, true) {
                        Ok(Some(_)) => None,
                        Ok(None) => Some(tr!("Enter your Steam Web API key.")),
                        Err(_) => Some(tr!("Unlock your system keyring and try again.")),
                    });
                    (every_game(&paths, &prefs), error)
                })
                .await;
            this.update(cx, |this, cx| {
                this.bulk.steam_error = error;
                this.bulk.total = Some(games.len());
                for k in games {
                    let key = this.remember(k);
                    this.queue.push_back(key);
                }
                cx.notify();
                this.next_in_queue(cx);
            })
            .ok();
        })
        .detach();
    }

    /// One game of "Update now" at a time, so the stores see a polite pace.
    fn next_in_queue(&mut self, cx: &mut Context<Self>) {
        if !self.bulk.running || self.games.values().any(GameEntry::busy) {
            return;
        }
        while let Some(key) = self.bulk.next_game(&mut self.queue) {
            // A read may have finished since the queue was built.
            if let Some(e) = self.games.get_mut(&key) {
                e.refreshed_at = None;
            }
            self.refresh(&key, cx);
            if self.games.get(&key).is_some_and(|e| e.refreshing) {
                cx.notify();
                return;
            }
        }
        cx.notify();
    }

    /// Saves the RetroAchievements account (`None` signs out) and reads the games that were waiting for it.
    pub fn set_retro_account(&mut self, account: Option<accounts::RetroAccount>, cx: &mut Context<Self>) {
        let before = self.signed_in_user();
        self.accounts.retro_achievements = account;
        self.save_accounts(Source::RetroAchievements, cx);
        self.sync_emulators(before, cx);
    }

    /// The optional Web API key of the RetroAchievements account.
    pub fn set_retro_api_key(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(account) = self.accounts.retro_achievements.as_mut() else { return };
        let key = key.trim().to_string();
        if account.api_key == key {
            return;
        }
        account.api_key = key;
        self.save_accounts(Source::RetroAchievements, cx);
    }

    pub fn set_steam_key(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        if self.accounts.steam_web.is_some() {
            return;
        }
        self.accounts.steam_web_api_key = key.filter(|k| !k.trim().is_empty()).map(|k| k.trim().to_string());
        self.save_accounts(Source::Steam, cx);
    }

    fn save_accounts(&mut self, source: Source, cx: &mut Context<Self>) {
        let (paths, accounts) = (self.data_paths.clone(), self.accounts.clone());
        cx.background_spawn(async move {
            if let Err(e) = accounts::update(&paths, |saved| match source {
                Source::RetroAchievements => saved.retro_achievements = accounts.retro_achievements,
                Source::Steam if saved.steam_web.is_none() => saved.steam_web_api_key = accounts.steam_web_api_key,
                _ => {}
            }) {
                log::warn!("saving the achievement accounts: {e:#}");
            }
        })
        .detach();
        self.refresh_source(source, cx);
    }

    fn refresh_source(&mut self, source: Source, cx: &mut Context<Self>) {
        let waiting: Vec<String> = self
            .games
            .iter_mut()
            .filter(|(_, e)| e.order.contains(&source))
            .filter_map(|(k, e)| if e.refresh_now_or_after_read() { Some(k.clone()) } else { None })
            .collect();
        for key in waiting {
            self.refresh(&key, cx);
        }
        cx.notify();
    }

    pub fn set_prefs(&mut self, prefs: Prefs, cx: &mut Context<Self>) {
        let emulators_changed = (prefs.emulators, prefs.hardcore) != (self.prefs.emulators, self.prefs.hardcore);
        let sources_changed = (prefs.game_files, prefs.emulator_trophies) != (self.prefs.game_files, self.prefs.emulator_trophies);
        let live_changed = (
            live::wanted(&prefs),
            prefs.moments,
            prefs.rare_moments_only,
            prefs.live_steam,
            prefs.live_epic,
            prefs.game_files,
            prefs.gog_comet,
            prefs.emulator_trophies,
        ) != (
            live::wanted(&self.prefs),
            self.prefs.moments,
            self.prefs.rare_moments_only,
            self.prefs.live_steam,
            self.prefs.live_epic,
            self.prefs.game_files,
            self.prefs.gog_comet,
            self.prefs.emulator_trophies,
        );
        let user = self.signed_in_user();
        if !live_changed && prefs.use_native_niri_screenshot() != self.prefs.use_native_niri_screenshot() {
            let now = Utc::now();
            for live in self.lives.values_mut() {
                live.moments.change_screenshot_backend(now);
            }
        }
        self.prefs = prefs;
        if emulators_changed {
            self.sync_emulators(user, cx);
        }
        if sources_changed {
            // Keep the per-game writer and its queue, including a scan that
            // is waiting for the store read that preceded the preference change.
            for (key, entry) in &mut self.games {
                if let Some(known) = self.known.get(key) {
                    entry.set_order(order_of(&known.targets(prefs)));
                }
            }
        }
        if live_changed {
            self.restart_live(cx);
        }
        let app = self.app_paths.clone();
        // Rapid changes to the mode and the filter must reach disk in order.
        let before = self.writing_prefs.take();
        self.writing_prefs = Some(cx.background_spawn(async move {
            if let Some(previous) = before {
                previous.await;
            }
            if let Err(e) = prefs::write(&app, &prefs) {
                log::warn!("saving the achievement options: {e:#}");
            }
        }));
        cx.notify();
    }

    /// A search of RetroAchievements games for the ROM of `key` (its consoles first), to run off the UI thread.
    pub fn retro_search(&self, key: &str, query: String) -> Option<impl FnOnce() -> Vec<retro::GameHit> + Send + 'static> {
        let target = self.known.get(key)?.available.iter().find_map(|t| match t {
            SourceTarget::Retro(r) => Some(r.clone()),
            _ => None,
        })?;
        let (paths, accounts) = (self.data_paths.clone(), self.accounts.clone());
        Some(move || {
            let http = Http::new(Endpoints::default());
            let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
            retro::search_games(&ctx, &retro::consoles::for_target(&target), &query)
        })
    }

    /// Pins the RetroAchievements game of a ROM (`None` = by its hash again).
    pub fn pin_retro_game(&mut self, key: &str, game_id: Option<u32>, cx: &mut Context<Self>) {
        let Some(known) = self.known.get(key).cloned() else { return };
        let order = order_of(&known.targets(self.prefs));
        let paths = self.data_paths.clone();
        let accounts = self.accounts.clone();
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let http = Http::new(Endpoints::default());
                    let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
                    sync::pin_retro_game(&ctx, &known.runner, &known.app_name, game_id, &order)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Err(e) = result {
                    log::warn!("pinning the RetroAchievements game: {e:#}");
                }
                if let Some(e) = this.games.get_mut(&key) {
                    e.refreshed_at = None;
                }
                this.refresh(&key, cx);
            })
            .ok();
        })
        .detach();
    }

    /// An extension imported achievements for these games, or an undo took them back: their loaded copies are read again (their sources are not asked).
    pub fn reload(&mut self, keys: &[String], cx: &mut Context<Self>) {
        for key in keys {
            let Some(known) = self.known.get(key) else { continue };
            if !self.games.contains_key(key) {
                continue;
            }
            let (paths, runner, app_name, key) = (self.data_paths.clone(), known.runner.clone(), known.app_name.clone(), key.clone());
            cx.spawn(async move |this, cx| {
                let (mut copy, client) = cx
                    .background_spawn(async move {
                        let copy = store::read(&paths, &runner, &app_name);
                        let client = copy.set(Source::Steam).and_then(|_| steam::client_account(&paths));
                        (copy, client)
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.observe_steam_client(client, cx);
                    let Some(entry) = this.games.get_mut(&key) else { return };
                    steam::discard_other_player(&mut copy, &this.accounts, this.steam_client.as_ref().map(|p| p.id.as_str()));
                    entry.game = Arc::new(copy);
                    entry.loaded = true;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// The user removes the achievements an extension imported for a game (whichever extension did; its own sources stay as they are).
    pub fn remove_imported(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(known) = self.known.get(key).cloned() else { return };
        let order = order_of(&known.targets(self.prefs));
        let (paths, key) = (self.data_paths.clone(), key.to_string());
        cx.spawn(async move |this, cx| {
            let removed = cx
                .background_spawn(async move { heronite_achievements::imported::remove(&paths, &known.runner, &known.app_name, &order) })
                .await;
            match removed {
                Ok(Some(set)) => log::info!("achievements of {key}: removed the {} that {} imported", set.total(), set.external_id),
                Ok(None) => {}
                Err(e) => log::warn!("removing the imported achievements of {key}: {e:#}"),
            }
            this.update(cx, |this, cx| this.reload(std::slice::from_ref(&key), cx)).ok();
        })
        .detach();
    }
}

/// Settings → Achievements' test buttons: the notification of `n` made-up unlocks, as a real refresh would send it.
pub fn notify_test(n: usize) {
    let names = [tr!("First Steps"), tr!("Treasure Hunter"), tr!("Untouchable"), tr!("Speed Demon")];
    let names: Vec<String> = names.iter().cycle().take(n).map(|name| name.to_string()).collect();
    notify_names(tr!("Heronite (test)"), &names);
}

/// `achievement.unlocked` for the extensions: each new unlock of the game `key`; `by`, the extension that unlocked them, is not told.
fn tell_extensions(key: &str, unlocks: &[(Source, Achievement)], by: Option<&str>, cx: &mut App) {
    if unlocks.is_empty() {
        return;
    }
    let told: Vec<(String, String)> = unlocks.iter().map(|(_, a)| (a.id.clone(), a.name.clone())).collect();
    crate::services::extensions::achievements_unlocked(cx, key, &told, by);
}

/// The desktop notification of a game's new achievements (by name): the first few are named.
pub fn notify_names(title: &str, names: &[String]) {
    if names.is_empty() {
        return;
    }
    let shown: Vec<&str> = names.iter().map(String::as_str).take(3).collect();
    let more = names.len().saturating_sub(shown.len());
    let mut body = shown.join(", ");
    if more > 0 {
        body.push_str(&tr!(" and {n} more", n = more));
    }
    let n = names.len();
    crate::system::notify::send(trn!(n, "{n} new achievement in {title}", "{n} new achievements in {title}", title), body);
}

/// The names of the new unlocks a desktop notification tells: with `notify`, every one the overlay did not take (`shown` says which of `over_game` it did); without, only the ones of `over_game` it could not show.
fn for_the_desktop(notify: bool, unlocks: &[(Source, Achievement)], over_game: &[Unlock], shown: &[bool]) -> Vec<String> {
    let taken = |source: Source, id: &str| over_game.iter().zip(shown).any(|(u, s)| *s && u.source == source && u.achievement.id == id);
    if notify {
        return unlocks.iter().filter(|(s, a)| !taken(*s, &a.id)).map(|(_, a)| a.name.clone()).collect();
    }
    over_game.iter().zip(shown).filter(|(_, s)| !**s).map(|(u, _)| u.achievement.name.clone()).collect()
}

/// After a live read of `read`, when it read polled sources: the ones still asked this session (one with nothing to read, no achievements there or no account, is not) and the wait before the next read (doubling while one fails: offline, a server error).
fn after_poll(
    polled: &[Source],
    every: Duration,
    read: &[Source],
    problems: &[(Source, Problem)],
    game: &GameAchievements,
) -> Option<(Vec<Source>, Duration)> {
    let was_read = |s: &Source| read.contains(s);
    if !polled.iter().any(was_read) {
        return None;
    }
    let failed = |s: Source| problems.iter().any(|(p, why)| *p == s && matches!(why, Problem::Failed(_)));
    let nothing = |s: Source| {
        problems.iter().any(|(p, why)| *p == s && matches!(why, Problem::NeedsAccount))
            || game.empty_at.contains_key(&s)
            || game.set(s).is_none_or(|set| set.achievements.is_empty())
    };
    let kept = polled.iter().copied().filter(|s| !was_read(s) || failed(*s) || !nothing(*s)).collect();
    let every = if polled.iter().any(|s| was_read(s) && failed(*s)) { (every * 2).min(live::NETWORK_POLL_MAX) } else { live::NETWORK_POLL };
    Some((kept, every))
}

/// The unlocks of a running game's session, from its live sources, oldest first: the ones to show over the game.
fn in_session(unlocks: &[(Source, Achievement)], since: DateTime<Utc>, sources: &[Source]) -> Vec<(Source, Achievement)> {
    let cutoff = since - heronite_achievements::merge::SESSION_SLACK;
    let mut out: Vec<(Source, Achievement)> = unlocks
        .iter()
        .filter(|(s, a)| sources.contains(s) && a.unlocked_at.or(a.noticed_at).is_some_and(|t| t >= cutoff))
        .cloned()
        .collect();
    out.sort_by_key(|(_, a)| a.unlocked_at.or(a.noticed_at));
    out
}

/// The notices of a game's new unlocks, each with the name of its Steam Achievement Set when the game has more than one ("Base game" for the unnamed one).
fn over_game(game: &GameAchievements, title: &str, unlocks: Vec<(Source, Achievement)>) -> Vec<Unlock> {
    unlocks
        .into_iter()
        .map(|(source, achievement)| {
            let set = game.sets.iter().find(|s| s.source == source).filter(|s| !s.sections().is_empty());
            let group = set
                .and_then(|s| s.group_of(s.achievements.iter().find(|a| a.id == achievement.id).unwrap_or(&achievement)))
                .map(|g| crate::ui::achievements::section_label(Some(g)));
            Unlock { achievement, source, group, game: title.to_string() }
        })
        .collect()
}

/// A game of the Collection by its app name, with its sources.
fn find_game(paths: &DataPaths, app_name: &str, prefs: &Prefs) -> Option<Known> {
    let lib = heronite_data::Library::load(paths).ok()?;
    let game = lib.games.iter().find(|g| g.app_name == app_name)?;
    known_of(game, prefs)
}

fn known_of(game: &CollectionGame, prefs: &Prefs) -> Option<Known> {
    let known = Known::of(game);
    (!known.targets(*prefs).is_empty()).then_some(known)
}

fn every_game(paths: &DataPaths, prefs: &Prefs) -> Vec<Known> {
    match heronite_data::Library::load(paths) {
        Ok(lib) => lib.games.iter().filter_map(|g| known_of(g, prefs)).collect(),
        Err(e) => {
            log::warn!("reading the Collection for the achievements: {e:#}");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's own `test` macro would shadow `#[test]`.
    use super::{after_poll, for_the_desktop, in_session, is_stale, over_game, AfterSession, GameEntry, Known, Prefs, Unlock};
    use chrono::{TimeZone, Utc};
    use heronite_achievements::live::{NETWORK_POLL, NETWORK_POLL_MAX};
    use heronite_achievements::Problem;
    use heronite_achievements::{Achievement, AchievementGroup, AchievementSet, GameAchievements, Source};

    #[test]
    fn installing_a_game_adds_local_files_to_an_already_loaded_entry() {
        let mut entry = GameEntry {
            order: vec![Source::Epic, Source::Extension],
            loaded: true,
            refreshed_at: Some(std::time::Instant::now()),
            ..Default::default()
        };
        assert!(!entry.refresh_new_source());
        entry.set_order(vec![Source::Epic, Source::Local, Source::Extension]);
        assert!(entry.refresh_new_source());
        assert!(entry.refreshed_at.is_none());
        assert!(entry.order.contains(&Source::Local));
    }

    #[test]
    fn enabling_files_waits_for_a_running_store_read_and_rechecks_the_current_options() {
        let known = Known {
            runner: "gog".into(),
            app_name: "480".into(),
            title: "Game".into(),
            available: vec![super::SourceTarget::Gog { product_id: "480".into() }, super::SourceTarget::Local(Default::default())],
        };
        let mut prefs = Prefs::default();
        let order = |prefs| super::order_of(&known.targets(prefs));
        let mut entry = GameEntry { order: order(prefs), loaded: true, refreshing: true, ..Default::default() };
        assert_eq!(entry.order, [Source::Gog, Source::Extension]);
        prefs.game_files = true;
        entry.set_order(order(prefs));
        assert_eq!(entry.order, [Source::Gog, Source::Local, Source::Extension]);
        assert!(!entry.refresh_new_source());
        assert!(entry.busy() && entry.refresh_after);
        prefs.game_files = false;
        entry.set_order(order(prefs));
        assert_eq!(entry.order, [Source::Gog, Source::Extension]);
        assert!(entry.busy());
    }

    fn unlock(id: &str, minute: u32) -> Achievement {
        let at = Utc.with_ymd_and_hms(2026, 9, 19, 12, minute, 0).unwrap();
        Achievement { id: id.into(), name: id.into(), unlocked: true, unlocked_at: Some(at), ..Default::default() }
    }

    #[test]
    fn only_the_sessions_unlocks_of_live_sources_show_over_the_game() {
        let since = Utc.with_ymd_and_hms(2026, 9, 19, 12, 30, 0).unwrap();
        let unlocks = vec![
            (Source::Local, unlock("second", 50)),
            (Source::Local, unlock("before", 0)),
            (Source::Steam, unlock("steam", 45)),
            (Source::Local, unlock("first", 40)),
        ];
        let shown: Vec<String> = in_session(&unlocks, since, &[Source::Local]).into_iter().map(|(_, a)| a.id).collect();
        assert_eq!(shown, ["first", "second"]);
    }

    fn group(id: &str, name: &str, dlc: u32) -> AchievementGroup {
        AchievementGroup { id: id.into(), name: name.into(), dlc_app_id: Some(dlc), ..Default::default() }
    }

    fn in_group(id: &str, group: &str) -> Achievement {
        Achievement { group: Some(group.into()), ..unlock(id, 40) }
    }

    fn set(source: Source, achievements: Vec<Achievement>, groups: Vec<AchievementGroup>) -> AchievementSet {
        AchievementSet {
            source,
            external_id: "1".into(),
            title: None,
            fetched_at: Utc::now(),
            lang: None,
            achievements,
            groups,
            unknown: Default::default(),
        }
    }

    #[test]
    fn a_live_read_cannot_finish_a_bulk_update_still_waiting_for_the_keyring() {
        let mut bulk = super::Bulk { running: true, ..Default::default() };
        let mut queue = std::collections::VecDeque::new();
        assert!(bulk.next_game(&mut queue).is_none());
        assert!(bulk.running);
        queue.push_back("game".to_owned());
        bulk.total = Some(queue.len());
        assert_eq!(bulk.next_game(&mut queue).as_deref(), Some("game"));
        assert_eq!(bulk.done, 1);
        assert!(bulk.next_game(&mut queue).is_none());
        assert!(!bulk.running);
    }

    #[test]
    fn changing_the_client_player_accepts_fresh_unlocks_and_ignores_late_replies() {
        use super::steam::ClientAccount;
        let now = std::time::Instant::now();
        let first = ClientAccount { id: "7".into(), observed: now };
        let second = ClientAccount { id: "42".into(), observed: now + std::time::Duration::from_secs(1) };
        let mut current = Some(first.clone());
        assert!(super::update_client(&mut current, Some(second)));
        assert!(!super::update_client(&mut current, Some(first)));
        assert!(!super::update_client(&mut current, None));
        let mut out = super::sync::Outcome::default();
        let mut fresh = set(Source::Steam, vec![unlock("new", 1)], vec![]);
        fresh.unknown.insert("steamAccountId".into(), "42".into());
        out.game.sets.push(fresh);
        out.new_unlocks.push((Source::Steam, unlock("new", 1)));
        let result = super::for_current_player(out, &super::Accounts::default(), current.as_ref().map(|p| p.id.as_str()));
        assert!(result.game.set(Source::Steam).is_some());
        assert_eq!(result.new_unlocks.len(), 1);
    }

    #[test]
    fn switching_steam_players_hides_old_unlocks_and_queues_a_refresh() {
        let accounts = serde_json::from_str(r#"{"steamWeb":{"steamId":"76561197960287930","library":true,"slot":1}}"#).unwrap();
        let mut previous = set(Source::Steam, vec![unlock("old", 1)], vec![]);
        previous.unknown.insert("steamAccountId".into(), "7".into());
        let mut out = super::sync::Outcome::default();
        out.game.sets.push(previous);
        out.new_unlocks = vec![(Source::Steam, unlock("old", 1)), (Source::Local, unlock("local", 1))];
        let pc = super::for_current_player(out.clone(), &super::Accounts::default(), Some("22202"));
        assert!(pc.game.set(Source::Steam).is_none());
        assert_eq!(pc.new_unlocks.len(), 1);
        let out = super::for_current_player(out, &accounts, None);
        assert!(out.game.set(Source::Steam).is_none());
        assert!(is_stale(&out.game, &[Source::Steam], "en", Utc::now()));
        assert_eq!(out.new_unlocks.len(), 1);
        assert_eq!(out.new_unlocks[0].0, Source::Local);
        let mut entry = GameEntry { refreshing: true, refreshed_at: Some(std::time::Instant::now()), ..Default::default() };
        assert!(!entry.refresh_now_or_after_read());
        assert!(entry.refresh_after && entry.refreshed_at.is_none());
    }

    #[test]
    fn the_set_shows_only_when_the_game_has_more_than_one() {
        let two =
            set(Source::Local, vec![in_group("a", "0"), in_group("b", "7")], vec![group("0", "", 0), group("7", "The Pale Reach", 7)]);
        let game = GameAchievements { sets: vec![two], ..Default::default() };
        let unlocks = vec![(Source::Local, in_group("b", "7")), (Source::Local, in_group("a", "0"))];
        let groups: Vec<Option<String>> = over_game(&game, "G", unlocks).into_iter().map(|u| u.group).collect();
        assert_eq!(groups, [Some("The Pale Reach".to_string()), Some("Base game".to_string())]);
        let u = over_game(&game, "G", vec![(Source::Local, unlock("b", 40))]);
        assert_eq!(u[0].group.as_deref(), Some("The Pale Reach"));

        let one = set(Source::Local, vec![in_group("a", "0"), in_group("b", "0")], vec![group("0", "", 0)]);
        let game = GameAchievements { sets: vec![one], ..Default::default() };
        let u = over_game(&game, "G", vec![(Source::Local, in_group("a", "0"))]);
        assert_eq!(u[0].group, None);
        assert_eq!(u[0].source, Source::Local);

        let u = over_game(&GameAchievements::default(), "G", vec![(Source::Steam, in_group("b", "7"))]);
        assert_eq!((u[0].group.as_deref(), u[0].game.as_str()), (None, "G"));
    }

    #[test]
    fn a_polled_source_with_nothing_to_read_stops_and_one_that_fails_waits_longer() {
        let with_epic = GameAchievements { sets: vec![set(Source::Epic, vec![unlock("a", 1)], Vec::new())], ..Default::default() };
        let polled = [Source::Epic];
        // Not read this time (a file-change check): nothing changes.
        assert!(after_poll(&polled, NETWORK_POLL, &[Source::Local], &[], &with_epic).is_none());
        // Read fine: asked again at the usual pace.
        assert_eq!(after_poll(&polled, NETWORK_POLL * 4, &polled, &[], &with_epic), Some((vec![Source::Epic], NETWORK_POLL)));
        // Failing: the wait doubles, up to the longest.
        let offline = [(Source::Epic, Problem::Failed("offline".into()))];
        assert_eq!(after_poll(&polled, NETWORK_POLL, &polled, &offline, &with_epic), Some((vec![Source::Epic], NETWORK_POLL * 2)));
        assert_eq!(after_poll(&polled, NETWORK_POLL_MAX, &polled, &offline, &GameAchievements::default()).unwrap().1, NETWORK_POLL_MAX);
        assert_eq!(after_poll(&polled, NETWORK_POLL, &polled, &offline, &GameAchievements::default()).unwrap().0, polled, "kept to retry");
        // No achievements there, or no account: not asked again this session.
        assert_eq!(after_poll(&polled, NETWORK_POLL, &polled, &[], &GameAchievements::default()), Some((Vec::new(), NETWORK_POLL)));
        let signed_out = [(Source::Epic, Problem::NeedsAccount)];
        assert!(after_poll(&polled, NETWORK_POLL, &polled, &signed_out, &with_epic).unwrap().0.is_empty());
        let mut said_none = with_epic.clone();
        said_none.empty_at.insert(Source::Epic, chrono::Utc::now());
        assert!(after_poll(&polled, NETWORK_POLL, &polled, &[], &said_none).unwrap().0.is_empty(), "the copy kept, but none now");
    }

    #[test]
    fn two_sessions_that_ended_count_from_the_first() {
        let at = |m| Utc.with_ymd_and_hms(2026, 9, 19, 12, m, 0).unwrap();
        let first = AfterSession { since: at(10), sources: vec![Source::Epic] };
        let second = AfterSession { since: at(40), sources: vec![Source::Local, Source::Epic] };
        let both = second.clone().with(Some(first));
        assert_eq!((both.since, both.sources), (at(10), vec![Source::Local, Source::Epic]));
        assert_eq!(second.clone().with(None).since, at(40));
    }

    #[test]
    fn the_desktop_tells_what_the_overlay_does_not_show() {
        let unlocks = vec![(Source::Epic, unlock("a", 40)), (Source::Epic, unlock("b", 41)), (Source::Steam, unlock("old", 1))];
        let over: Vec<Unlock> = unlocks[..2]
            .iter()
            .map(|(source, a)| Unlock { achievement: a.clone(), source: *source, group: None, game: "G".into() })
            .collect();
        // The overlay showed "a" but not "b" (its window could not open).
        let shown = [true, false];
        assert_eq!(for_the_desktop(false, &unlocks, &over, &shown), ["b"]);
        assert_eq!(for_the_desktop(true, &unlocks, &over, &shown), ["b", "old"]);
        // Over the game off: nothing is taken.
        assert_eq!(for_the_desktop(true, &unlocks, &[], &[]), ["a", "b", "old"]);
        assert!(for_the_desktop(false, &unlocks, &[], &[]).is_empty());
        assert!(for_the_desktop(false, &unlocks, &over, &[true, true]).is_empty());
    }

    #[test]
    fn what_an_extension_imported_never_makes_a_game_stale() {
        let old = Utc.with_ymd_and_hms(2024, 3, 2, 20, 0, 0).unwrap();
        let imported = AchievementSet { fetched_at: old, ..set(Source::Extension, vec![unlock("a", 1)], Vec::new()) };
        let game = GameAchievements { sets: vec![imported], ..Default::default() };
        let order = heronite_achievements::target::order_of(&[]);
        assert!(!is_stale(&game, &order, "en", Utc::now()), "nothing to read again: no refresh, nothing announced");
        let with_gog = heronite_achievements::target::order_of(&[heronite_achievements::SourceTarget::Gog { product_id: "1".into() }]);
        assert!(is_stale(&game, &with_gog, "en", Utc::now()), "the game's own source is still read");
    }
}
