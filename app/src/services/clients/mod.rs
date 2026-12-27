mod debug;
mod ea_account;
mod ea_vault;
mod run;
mod setup;
pub mod shortcuts;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_clients::collection::{self, Report};
use heronite_clients::setup::Step;
use heronite_clients::{Account, Client, Status};
use heronite_data::clients::{ClientPrefs, LastSync};
use heronite_data::proc::Cancel;
use heronite_data::store_libraries::Source;
use heronite_data::DataPaths;
use heronite_i18n::tr;

pub use debug::debug_client;
pub use ea_account::EaAccount;

use super::proton_setup::Setup as WineSetup;

const FIRST_DELAY: Duration = Duration::from_secs(10);
const INTERVAL: Duration = Duration::from_secs(15 * 60);
/// How often a client whose page is on screen is asked whether it runs.
const POLL: Duration = Duration::from_secs(3);
/// How often a client only expected to run (no page on screen) is asked: it may stay open for hours beside its games.
const POLL_WATCHED: Duration = Duration::from_secs(15);
/// How long a client that was asked to start may take to show up (includes a first-time Steam Linux Runtime fetch by umu).
const OPENING: Duration = Duration::from_secs(90);

pub enum ClientsEvent {
    /// A client's games were brought into the Collection.
    Synced(Client, Report),
    /// A client was forgotten: this many of its entries left the Collection.
    Removed(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// Waiting for the default Proton: there is none on this PC yet.
    Wine(WineSetup),
    Step(Step),
}

/// What a client is doing for the user right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Activity {
    #[default]
    Idle,
    SettingUp(Progress),
    /// Asked to start; waiting for it to show up.
    Opening,
    Closing,
    Adopting,
    Forgetting,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
}

impl Notice {
    fn error(text: impl Into<String>) -> Self {
        Self { text: text.into(), error: true }
    }

    fn info(text: impl Into<String>) -> Self {
        Self { text: text.into(), error: false }
    }
}

#[derive(Clone, Default)]
pub struct ClientState {
    /// `None` until the first look.
    pub status: Option<Status>,
    pub activity: Activity,
    pub syncing: bool,
    /// The client's program runs (only asked while it matters).
    pub running: bool,
    /// A program other than the client's runs in its prefix.
    pub game_running: bool,
    pub notice: Option<Notice>,
    pub report: Option<Report>,
    pub last: Option<LastSync>,
    /// The last read of the account's library (the EA account, Ubisoft Connect's cache); `None` when the client never told what it owns.
    pub owned: Option<LastSync>,
    pub in_collection: usize,
    /// App names of its games the user took out of the Collection.
    pub removed: BTreeSet<String>,
    /// The Collection's entries of its installed games, by the client's id
    /// ([`collection::entries`]).
    pub entries: BTreeMap<String, String>,
    /// Its shortcuts on the Desktop and in the application menu (Linux).
    pub shortcuts: shortcuts::Shortcuts,
    pub shortcut_busy: bool,
    /// Shortcut changes done, and how many there were when the running look began: a look that began before the last change keeps its result.
    shortcuts_changes: u64,
    shortcuts_read_at: u64,
    cancel: Option<Arc<Cancel>>,
    visible: bool,
    /// A client this app opened, set up or started a game through: asked until it closes.
    watched: bool,
    opened_at: Option<Instant>,
    reading: bool,
    /// Another look was asked meanwhile (with a sync or not).
    again: Option<bool>,
}

impl ClientState {
    pub fn installed(&self) -> bool {
        self.status.as_ref().is_some_and(Status::installed)
    }

    pub fn prefix(&self) -> Option<&Path> {
        self.status.as_ref().and_then(|s| s.prefix.as_deref())
    }

    pub fn account(&self) -> Account {
        self.status.as_ref().map(|s| s.account.clone()).unwrap_or_default()
    }

    /// Something other than a sync is going on: the actions wait.
    pub fn busy(&self) -> bool {
        self.activity != Activity::Idle
    }

    /// A setup was asked to stop and has not yet.
    pub fn cancelling(&self) -> bool {
        matches!(self.activity, Activity::SettingUp(_)) && self.cancel.as_ref().is_some_and(|c| c.is_requested())
    }

    /// The key in the Collection of the client's game `id`, while it is there.
    pub fn collection_key(&self, id: &str) -> Option<String> {
        self.entries.get(id).filter(|app| !self.removed.contains(*app)).map(|app| format!("sideload_{app}"))
    }
}

pub struct Clients {
    paths: DataPaths,
    states: BTreeMap<Client, ClientState>,
    /// Setups waiting for the default Proton to download.
    waiting_wine: BTreeSet<Client>,
    wine_sub: Option<Subscription>,
    poller: Option<Task<()>>,
    /// `HERONITE_DEBUG_CLIENT`: this client shows invented facts and nothing is run for it.
    frozen: Option<Client>,
    /// The EA account (optional): the games it owns that are not installed.
    pub ea: EaAccount,
}

impl EventEmitter<ClientsEvent> for Clients {}

/// `$HOME`, the way the clients' functions want it.
fn home() -> String {
    crate::env::home().unwrap_or_else(|| "/".into())
}

struct Read {
    status: Status,
    /// `None` when nothing was synced (not asked, or not installed).
    synced: Option<Result<Report, String>>,
    last: Option<LastSync>,
    owned: Option<LastSync>,
    in_collection: usize,
    removed: BTreeSet<String>,
    entries: BTreeMap<String, String>,
    shortcuts: shortcuts::Shortcuts,
}

/// Brings the games the account owns, as the client's own files tell (Ubisoft Connect's cache), into the Collection, not installed.
fn sync_owned(paths: &DataPaths, client: Client) -> Report {
    let Some(place) = heronite_clients::place_of(paths, client, &home()) else { return Report::default() };
    let Some(owned) = heronite_clients::owned_games(client, &place) else { return Report::default() };
    heronite_clients::owned::sync(paths, client, &owned).unwrap_or_else(|e| {
        log::warn!("{}: bringing the games the account owns: {e:#}", client.name());
        Report::default()
    })
}

/// Looks at `clients` and, when asked, brings the installed ones' games into the Collection.
fn read(paths: &DataPaths, clients: &[(Client, bool)], sync: bool) -> Vec<(Client, Read)> {
    let home = home();
    let disabled = heronite_data::store_libraries::disabled(paths);
    let statuses: Vec<_> = clients
        .iter()
        .map(|&(c, enabled)| {
            let enabled = enabled && !disabled.contains(c.id());
            let status =
                heronite_clients::place_of(paths, c, &home).map(|place| heronite_clients::inspect(c, &place, enabled)).unwrap_or_default();
            (c, status, enabled)
        })
        .collect();
    let prefs_initial = ClientPrefs::load(paths);
    let any = statuses
        .iter()
        .any(|(c, s, enabled)| s.installed() || prefs_initial.last.contains_key(c) || prefs_initial.owned.contains_key(c) || !enabled);
    let (prefs, counts) = if any { (prefs_initial, collection::counts(paths)) } else { Default::default() };
    let mounts = sync.then(heronite_data::install_health::Mounts::current);
    let mut mount_cache = sync.then(|| heronite_data::install_health::MountCache::load(paths));
    let out: Vec<(Client, Read)> = statuses
        .into_iter()
        .map(|(client, status, enabled)| {
            // An empty list while reading is off is not an uninstall.
            let sync = sync && enabled && Source::Client(client).enabled(paths);
            let client_key = format!("client_{}", client.id());
            if let (Some(m), Some(cache)) = (mounts.as_ref(), mount_cache.as_mut()) {
                if status.installed() {
                    if let Some(p) = status.prefix.as_deref().or(status.exe.as_deref()) {
                        cache.observe(&client_key, p, m);
                    }
                }
            }
            let storage_offline = if let (Some(m), Some(cache)) = (mounts.as_ref(), mount_cache.as_ref()) {
                let remembered = cache.get(&client_key);
                let remembered_offline = remembered.is_some_and(|r| {
                    let p = Path::new(&r.mount_point);
                    p != Path::new("/") && !m.is_mounted(p)
                });
                remembered_offline
                    || status
                        .prefix
                        .as_deref()
                        .is_some_and(|p| heronite_data::install_health::is_path_storage_unavailable(p, remembered, m))
            } else {
                false
            };
            let client_removed = !status.installed()
                && !storage_offline
                && prefs.last.contains_key(&client)
                && counts.get(&client).copied().unwrap_or(0) > 0;
            let synced = if sync && status.installed() {
                // The owned games after the installed ones, so they are matched to them.
                let synced = collection::sync(paths, client, &status.games).map(|mut report| {
                    report.added += sync_owned(paths, client).added;
                    report
                });
                Some(synced.map_err(|e| format!("{e:#}")))
            } else if sync && client_removed {
                match (mounts.as_ref(), mount_cache.as_ref()) {
                    (Some(m), Some(cache)) => Some(collection::mark_all_uninstalled(paths, client, m, cache).map_err(|e| format!("{e:#}"))),
                    _ => None,
                }
            } else {
                None
            };
            // Read after the sync, which records when it ran.
            let prefs = if matches!(synced, Some(Ok(_))) { ClientPrefs::load(paths) } else { prefs.clone() };
            // Counted again once the sync added entries (the account's games).
            let in_collection = match &synced {
                Some(Ok(report)) if report.added > 0 => collection::counts(paths).get(&client).copied().unwrap_or(0),
                _ => counts.get(&client).copied().unwrap_or(0),
            };
            // Only the clients under Wine get shortcuts from Heronite; one whose prefix was deleted by hand may still have them.
            let shortcuts = if heronite_clients::native() { Default::default() } else { shortcuts::placed(client) };
            let read = Read {
                shortcuts,
                entries: collection::entries(paths, client, &status.games, &prefs),
                last: prefs.last.get(&client).cloned(),
                owned: prefs.owned.get(&client).cloned(),
                removed: prefs.removed.get(&client).cloned().unwrap_or_default(),
                in_collection,
                synced,
                status,
            };
            (client, read)
        })
        .collect();
    if let Some(cache) = mount_cache.as_mut() {
        cache.save(paths);
    }
    out
}

impl Clients {
    pub fn new(paths: DataPaths, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            paths,
            states: Client::ALL.into_iter().map(|c| (c, ClientState::default())).collect(),
            waiting_wine: BTreeSet::new(),
            wine_sub: None,
            poller: None,
            frozen: None,
            ea: EaAccount::default(),
        };
        if let Some((client, name)) = debug_client() {
            this.states.insert(client, debug::fake(client, &name));
            this.frozen = Some(client);
        }
        if heronite_platform::supported(heronite_platform::Feature::StoreClients) {
            this.ea = EaAccount::from_prefs(&ClientPrefs::load(&this.paths));
        }
        if !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS") && heronite_platform::supported(heronite_platform::Feature::StoreClients) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FIRST_DELAY).await;
                loop {
                    if this.update(cx, |this, cx| this.sync_all(cx)).is_err() {
                        return;
                    }
                    cx.background_executor().timer(INTERVAL).await;
                }
            })
            .detach();
        }
        this
    }

    /// What was last seen of `client`; `None` until the first look.
    pub fn status(&self, client: Client) -> Option<&Status> {
        self.states[&client].status.as_ref()
    }

    pub fn state(&self, client: Client) -> &ClientState {
        &self.states[&client]
    }

    fn state_mut(&mut self, client: Client) -> &mut ClientState {
        self.states.get_mut(&client).expect("a state for every client")
    }

    pub fn signed_in(&self) -> usize {
        Client::ALL
            .into_iter()
            .filter(|c| self.status(*c).is_some_and(|s| s.installed() && matches!(s.account, Account::SignedIn(_))))
            .count()
    }

    /// Looks at every client again (files only).
    pub fn look(&mut self, cx: &mut Context<Self>) {
        self.refresh(&Client::ALL, false, cx);
    }

    pub fn reading_changed(&mut self, client: Client, on: bool, cx: &mut Context<Self>) {
        if client == Client::Ea {
            self.ea.reading_changed();
        }
        self.refresh(&[client], on, cx);
    }

    /// Brings the client's installed games into the Collection now.
    pub fn sync(&mut self, client: Client, cx: &mut Context<Self>) {
        if self.frozen == Some(client) || !crate::services::store_libraries::enabled(Source::Client(client), cx) {
            return;
        }
        self.state_mut(client).notice = None;
        self.refresh(&[client], true, cx);
    }

    /// Syncs every installed (or previously synced) client quietly, used by the Collection's Refresh button.
    pub fn sync_all(&mut self, cx: &mut Context<Self>) {
        let clients: Vec<_> =
            Client::ALL.into_iter().filter(|c| crate::services::store_libraries::enabled(Source::Client(*c), cx)).collect();
        self.refresh(&clients, true, cx);
    }

    /// A client page came on screen or went away: the client is asked whether it runs while one is on screen.
    pub fn set_visible(&mut self, client: Client, on: bool, cx: &mut Context<Self>) {
        let st = self.state_mut(client);
        if std::mem::replace(&mut st.visible, on) == on {
            return;
        }
        if on {
            self.refresh(&[client], false, cx);
            // A fresh loop asks at once.
            self.poller = None;
            self.ensure_polling(cx);
        }
    }

    /// A game of `client` was started: the client opens (or is open) and is followed until it closes.
    pub fn game_started(&mut self, client: Client, cx: &mut Context<Self>) {
        let st = self.state_mut(client);
        st.watched = true;
        st.opened_at = Some(Instant::now());
        self.ensure_polling(cx);
    }

    /// A game of `client` ended: its play time is the launcher's, but what is installed may have changed.
    pub fn game_ended(&mut self, client: Client, cx: &mut Context<Self>) {
        self.refresh(&[client], true, cx);
    }

    /// The user took `app_name` (a game of `client`) out of the Collection.
    pub fn note_removed(&mut self, client: Client, app_name: &str, cx: &mut Context<Self>) {
        let st = self.state_mut(client);
        if st.removed.insert(app_name.to_string()) {
            st.in_collection = st.in_collection.saturating_sub(1);
        }
        let (paths, app_name) = (self.paths.clone(), app_name.to_string());
        let installed = self.state(client).status.as_ref().map(|s| s.games.clone()).unwrap_or_default();
        cx.background_spawn(async move {
            if let Err(e) = collection::mark_removed(&paths, client, &app_name, &installed) {
                log::warn!("{}: leaving {app_name} out of the Collection: {e:#}", client.name());
            }
        })
        .detach();
        cx.notify();
    }

    /// Settings → Library brought back `app_name`, a game of `client` the user took out (`removed_games::release` already let it in): the client syncs now, and for EA the account's library is read again.
    pub fn restored(&mut self, client: Client, app_name: &str, cx: &mut Context<Self>) {
        self.state_mut(client).removed.remove(app_name);
        self.sync(client, cx);
        if client == Client::Ea {
            self.read_ea(true, cx);
        }
    }

    /// Looks at `clients` (files only) and, with `sync`, brings the games of the installed ones into the Collection.
    fn refresh(&mut self, clients: &[Client], sync: bool, cx: &mut Context<Self>) {
        let mut todo = Vec::new();
        for &client in clients {
            if self.frozen == Some(client) {
                continue;
            }
            let enabled = crate::services::store_libraries::enabled(Source::Client(client), cx);
            let st = self.state_mut(client);
            if st.reading {
                st.again = Some(st.again.unwrap_or(false) || sync);
                continue;
            }
            st.reading = true;
            st.shortcuts_read_at = st.shortcuts_changes;
            st.syncing = sync && enabled;
            todo.push((client, enabled));
        }
        if todo.is_empty() {
            return;
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let reads = cx.background_spawn(async move { read(&paths, &todo, sync) }).await;
            this.update(cx, |this, cx| this.refreshed(reads, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    fn refreshed(&mut self, reads: Vec<(Client, Read)>, cx: &mut Context<Self>) {
        let mut events = Vec::new();
        let mut again = Vec::new();
        let mut ea_synced = false;
        for (client, read) in reads {
            let st = self.state_mut(client);
            st.reading = false;
            st.syncing = false;
            st.in_collection = read.in_collection;
            st.removed = read.removed;
            st.entries = read.entries;
            st.last = read.last;
            st.owned = read.owned;
            if !st.shortcut_busy && st.shortcuts_read_at == st.shortcuts_changes {
                st.shortcuts = read.shortcuts;
            }
            if !read.status.installed() {
                st.running = false;
                st.game_running = false;
                st.watched = false;
            }
            match read.synced {
                Some(Ok(report)) => {
                    st.report = Some(report);
                    // The backend records when it changed something; a sync that found nothing new still counts.
                    let games = read.status.games.len();
                    st.last = Some(LastSync { at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true), games });
                    events.push(ClientsEvent::Synced(client, report));
                    ea_synced |= client == Client::Ea;
                }
                Some(Err(e)) => {
                    log::warn!("{}: bringing the games in: {e}", client.name());
                    st.notice = Some(Notice::error(tr!(
                        "Could not bring the games of {client} into the Collection: {error}",
                        client = client.name(),
                        error = e
                    )));
                }
                None => {}
            }
            st.status = Some(read.status);
            if let Some(sync) = st.again.take() {
                again.push((client, sync));
            }
        }
        for (client, sync) in again {
            self.refresh(&[client], sync, cx);
        }
        for ev in events {
            cx.emit(ev);
        }
        // After the installed games, so the account's are matched to them.
        if ea_synced {
            self.read_ea(false, cx);
        }
        self.ensure_polling(cx);
        cx.notify();
    }

    /// Starts asking which clients run, when one is on screen or expected to run; the loop ends by itself when none is.
    fn ensure_polling(&mut self, cx: &mut Context<Self>) {
        if self.poller.is_some() || self.poll_targets().is_empty() {
            return;
        }
        self.poller = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(targets) = this.update(cx, |this, _| this.poll_targets()) else { return };
                if targets.is_empty() {
                    break;
                }
                let seen = cx
                    .background_spawn(async move {
                        targets
                            .into_iter()
                            .map(|(c, status)| {
                                let (running, game) = heronite_clients::run::running(c, &status);
                                (c, running, game)
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                let Ok(visible) = this.update(cx, |this, cx| {
                    this.polled(seen, cx);
                    this.states.values().any(|s| s.visible)
                }) else {
                    return;
                };
                cx.background_executor().timer(if visible { POLL } else { POLL_WATCHED }).await;
            }
            this.update(cx, |this, _| this.poller = None).ok();
        }));
    }

    /// The installed clients whose state matters now, with what was last seen of them (their prefix, or their program and games on Windows).
    fn poll_targets(&self) -> Vec<(Client, Status)> {
        self.states
            .iter()
            .filter(|(c, s)| (s.visible || s.watched) && self.frozen != Some(**c))
            .filter_map(|(c, s)| s.status.as_ref().filter(|st| st.installed()).map(|st| (*c, st.clone())))
            .collect()
    }

    fn polled(&mut self, seen: Vec<(Client, bool, bool)>, cx: &mut Context<Self>) {
        let mut closed = Vec::new();
        let mut changed = false;
        for (client, running, game) in seen {
            let st = self.state_mut(client);
            let was = std::mem::replace(&mut st.running, running);
            // Only a change repaints: the Collection watches this service too.
            changed |= was != running || st.game_running != game;
            st.game_running = game;
            let activity = st.activity.clone();
            if running {
                st.opened_at = None;
                if st.activity == Activity::Opening {
                    st.activity = Activity::Idle;
                }
            } else if was {
                st.watched = false;
                closed.push(client);
            } else if st.watched && st.opened_at.is_none_or(|t| t.elapsed() > OPENING) {
                // It never showed up.
                st.watched = false;
                st.opened_at = None;
                if st.activity == Activity::Opening {
                    st.activity = Activity::Idle;
                }
            }
            changed |= st.activity != activity;
        }
        // It may have been used to install or remove games.
        if !closed.is_empty() {
            self.refresh(&closed, true, cx);
        }
        if changed {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use heronite_clients::setup::Step;
    use heronite_data::proc::Cancel;

    use super::{Activity, ClientState, Progress};

    #[test]
    fn a_queued_refresh_keeps_installed_games_when_reading_was_turned_off() {
        use heronite_clients::{collection, Client, ClientGame};
        use heronite_data::{json_store, store_libraries::Source, DataPaths};

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let client = Client::Ubisoft;
        let game = ClientGame { id: "1".into(), title: "One".into(), folder: None, launch: "uplay://launch/1/0".into() };
        collection::sync(&paths, client, &[game]).unwrap();
        let before = json_store::read_value(&paths.sideload_library()).unwrap();
        assert_eq!(before["games"][0]["is_installed"], true);
        Source::Client(client).set_enabled(&paths, false).unwrap();

        // The client is missing, and this refresh was queued with reading on.
        let (_, snapshot) = super::read(&paths, &[(client, true)], true).pop().unwrap();
        assert!(snapshot.synced.is_none());
        assert!(snapshot.status.games.is_empty());
        assert_eq!(snapshot.in_collection, 1);
        assert_eq!(json_store::read_value(&paths.sideload_library()).unwrap(), before);
    }

    #[test]
    fn a_game_taken_out_has_no_key_before_the_next_read() {
        let mut st = ClientState::default();
        assert_eq!(st.collection_key("1"), None);
        st.entries.insert("1".into(), "ea_1".into());
        assert_eq!(st.collection_key("1").as_deref(), Some("sideload_ea_1"));
        st.removed.insert("ea_1".into());
        assert_eq!(st.collection_key("1"), None);
    }

    #[test]
    fn only_a_setup_that_was_asked_to_stop_is_cancelling() {
        let mut st = ClientState::default();
        assert!(!st.cancelling());
        let cancel = Cancel::new();
        st.cancel = Some(cancel.clone());
        st.activity = Activity::SettingUp(Progress::Step(Step::Installing));
        assert!(!st.cancelling());
        cancel.request();
        assert!(st.cancelling());
        st.activity = Activity::Idle;
        assert!(!st.cancelling());
    }
}
