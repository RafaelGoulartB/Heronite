//! Extension event bus (with coalescing and echo-loop suppression) and
//! background scheduler (15-minute floor, paused while playing unless opted
//! in; and the runs while a game runs, `playing`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::downloads::DownloadsChange;
use crate::library_host::AppMode;
use crate::manifest::{
    ActivationEvent, BackgroundPermission, LibraryReadScope, Manifest, MAX_BACKGROUND_PLAYING, MIN_BACKGROUND_EVERY, MIN_BACKGROUND_PLAYING,
};

/// What an extension is told in place of the route of a page another
/// extension adds (it does not learn which extensions the user has).
pub const OTHER_EXTENSION_ROUTE: &str = "extension";

/// `route` as extension `ext_id` may be told it: `ext:<id>/<page>` only for
/// its own pages, [`OTHER_EXTENSION_ROUTE`] for another extension's.
pub fn route_seen_by(route: &str, ext_id: &str) -> String {
    match route.strip_prefix("ext:") {
        Some(rest) if rest.split_once('/').is_some_and(|(id, _)| id == ext_id) => route.to_owned(),
        Some(_) => OTHER_EXTENSION_ROUTE.to_owned(),
        None => route.to_owned(),
    }
}

/// Who caused a library mutation (used to suppress extension echo loops).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventCause {
    User,
    Sync,
    Import,
    Store,
    Metadata,
    Ext(String),
}

impl EventCause {
    pub fn wire_string(&self) -> String {
        match self {
            Self::User => "user".into(),
            Self::Sync => "sync".into(),
            Self::Import => "import".into(),
            Self::Store => "store".into(),
            Self::Metadata => "metadata".into(),
            Self::Ext(id) => format!("ext:{id}"),
        }
    }

    pub fn ext_id(&self) -> Option<&str> {
        match self {
            Self::Ext(id) => Some(id.as_str()),
            _ => None,
        }
    }
}

/// Host events delivered to subscribed extensions.
#[derive(Debug, Clone, PartialEq)]
pub enum ExtEvent {
    Startup,
    Shutdown,
    LibraryLoaded,
    GamesChanged {
        keys: Vec<String>,
        changed: Vec<String>,
        cause: EventCause,
    },
    GameStatusChanged {
        key: String,
        from: Option<String>,
        to: Option<String>,
        cause: EventCause,
    },
    GameInstalled {
        key: String,
    },
    GameUninstalled {
        key: String,
    },
    GameStarted {
        key: String,
    },
    GameStopped {
        key: String,
        duration_secs: u64,
    },
    SessionRecorded {
        key: String,
        duration_secs: u64,
    },
    AchievementUnlocked {
        key: String,
        achievement_id: String,
        name: String,
        /// The extension that unlocked it (`games.updateAchievements`), which
        /// is not told; `None` for Heronite's own sources.
        by: Option<String>,
    },
    SelectionChanged {
        keys: Vec<String>,
    },
    SettingsChanged {
        ext_id: String,
        keys: Vec<String>,
    },
    Uri {
        ext_id: String,
        path: String,
        query: BTreeMap<String, String>,
    },
    /// The user entered or left console mode.
    ModeChanged {
        mode: AppMode,
    },
    /// Another page is on screen on the desktop (its route name, see [`Self::seen_by`]).
    PageChanged {
        route: String,
    },
    /// View controls only, never the user's search text or game list.
    ViewChanged(crate::desktop::DesktopView),
    /// The download queue's state, queue or running download changed, or the
    /// running one moved on (`[permissions.downloads] observe`; each
    /// extension is told what it may see of it, see [`DownloadsChange::seen_by`]).
    DownloadsChanged(DownloadsChange),
}

// Discovery and the event dispatcher must always agree on the wire names.
macro_rules! events {
    ($($pattern:pat => $name:literal,)*) => {
        pub const EVENT_NAMES: &[&str] = &[$($name,)*];

        impl ExtEvent {
            /// Name used in activation and ctx.on subscriptions.
            pub fn name(&self) -> &'static str {
                match self { $($pattern => $name,)* }
            }
        }
    };
}

events! {
    ExtEvent::Startup => "startup",
    ExtEvent::Shutdown => "shutdown",
    ExtEvent::LibraryLoaded => "library.loaded",
    ExtEvent::GamesChanged { .. } => "games.changed",
    ExtEvent::GameStatusChanged { .. } => "game.status_changed",
    ExtEvent::GameInstalled { .. } => "game.installed",
    ExtEvent::GameUninstalled { .. } => "game.uninstalled",
    ExtEvent::GameStarted { .. } => "game.started",
    ExtEvent::GameStopped { .. } => "game.stopped",
    ExtEvent::SessionRecorded { .. } => "session.recorded",
    ExtEvent::AchievementUnlocked { .. } => "achievement.unlocked",
    ExtEvent::SelectionChanged { .. } => "selection.changed",
    ExtEvent::SettingsChanged { .. } => "settings.changed",
    ExtEvent::Uri { .. } => "uri",
    ExtEvent::ModeChanged { .. } => "mode.changed",
    ExtEvent::PageChanged { .. } => "page.changed",
    ExtEvent::ViewChanged(_) => "view.changed",
    ExtEvent::DownloadsChanged(_) => "downloads.changed",
}

impl ExtEvent {
    /// Serializes the event payload delivered to guest JS listeners.
    pub fn payload(&self) -> Value {
        match self {
            Self::Startup | Self::Shutdown | Self::LibraryLoaded => json!({}),
            Self::GamesChanged { keys, changed, cause } => json!({
                "keys": keys,
                "changed": changed,
                "cause": cause.wire_string(),
            }),
            Self::GameStatusChanged { key, from, to, cause } => json!({
                "key": key,
                "from": from,
                "to": to,
                "cause": cause.wire_string(),
            }),
            Self::GameInstalled { key } => json!({ "key": key }),
            Self::GameUninstalled { key } => json!({ "key": key }),
            Self::GameStarted { key } => json!({ "key": key }),
            Self::GameStopped { key, duration_secs } => json!({ "key": key, "durationSecs": duration_secs }),
            Self::SessionRecorded { key, duration_secs } => json!({ "key": key, "durationSecs": duration_secs }),
            Self::AchievementUnlocked { key, achievement_id, name, .. } => {
                json!({ "key": key, "achievementId": achievement_id, "name": name })
            }
            Self::SelectionChanged { keys } => json!({ "keys": keys }),
            Self::SettingsChanged { keys, .. } => json!({ "keys": keys }),
            Self::Uri { path, query, .. } => json!({ "path": path, "query": query }),
            Self::ModeChanged { mode } => json!({ "mode": mode }),
            Self::PageChanged { route } => json!({ "route": route }),
            Self::ViewChanged(view) => json!(view),
            Self::DownloadsChanged(change) => change.payload(),
        }
    }

    /// Whether the event is about games of the library (so an extension needs
    /// `library.read.games` to hear it).
    pub fn carries_games(&self) -> bool {
        !matches!(
            self,
            Self::Startup
                | Self::Shutdown
                | Self::SettingsChanged { .. }
                | Self::Uri { .. }
                | Self::ModeChanged { .. }
                | Self::PageChanged { .. }
                | Self::ViewChanged(_)
                | Self::DownloadsChanged(_)
        )
    }

    /// The event as extension `ext_id` hears it: the route of a page another
    /// extension adds is [`OTHER_EXTENSION_ROUTE`] ([`route_seen_by`]).
    pub fn seen_by(&self, ext_id: &str) -> ExtEvent {
        match self {
            Self::PageChanged { route } => Self::PageChanged { route: route_seen_by(route, ext_id) },
            other => other.clone(),
        }
    }

    /// The game keys the event names (none for the ones that carry no game).
    pub fn game_keys(&self) -> Vec<&str> {
        match self {
            Self::GamesChanged { keys, .. } | Self::SelectionChanged { keys } => keys.iter().map(String::as_str).collect(),
            Self::GameStatusChanged { key, .. }
            | Self::GameInstalled { key }
            | Self::GameUninstalled { key }
            | Self::GameStarted { key }
            | Self::GameStopped { key, .. }
            | Self::SessionRecorded { key, .. }
            | Self::AchievementUnlocked { key, .. } => vec![key.as_str()],
            _ => Vec::new(),
        }
    }

    /// The event as an extension that may not see some games should hear it.
    pub fn visible_to(&self, visible: &dyn Fn(&str) -> bool) -> Option<ExtEvent> {
        match self {
            Self::GamesChanged { keys, changed, cause } => {
                if keys.is_empty() {
                    return Some(self.clone());
                }
                let keys: Vec<String> = keys.iter().filter(|k| visible(k)).cloned().collect();
                (!keys.is_empty()).then(|| Self::GamesChanged { keys, changed: changed.clone(), cause: cause.clone() })
            }
            // A selection with some games hidden is a shorter selection; an
            // empty one is not worth a delivery.
            Self::SelectionChanged { keys } => {
                let keys: Vec<String> = keys.iter().filter(|k| visible(k)).cloned().collect();
                (!keys.is_empty() || self.game_keys().is_empty()).then_some(Self::SelectionChanged { keys })
            }
            other => other.game_keys().iter().all(|k| visible(k)).then(|| other.clone()),
        }
    }

    /// Whether `manifest` is eligible to receive `self` (activation, permissions,
    /// targeting, and echo-loop suppression).
    pub fn should_deliver_to(&self, manifest: &Manifest) -> bool {
        // Targeted events only go to their owning extension.
        match self {
            Self::SettingsChanged { ext_id, .. } if ext_id != &manifest.id => return false,
            Self::Uri { ext_id, .. } => {
                return ext_id == &manifest.id && manifest.contributes.uri && manifest.activates_on(&ActivationEvent::Uri);
            }
            _ => {}
        }

        // Echo-loop prevention: never reflect an extension's own library change back to it.
        match self {
            Self::GamesChanged { cause, .. } | Self::GameStatusChanged { cause, .. } if cause.ext_id() == Some(manifest.id.as_str()) => {
                return false;
            }
            Self::AchievementUnlocked { by: Some(by), .. } if *by == manifest.id => return false,
            _ => {}
        }

        if matches!(self, Self::ViewChanged(_)) && !manifest.permissions.ui.desktop {
            return false;
        }

        if matches!(self, Self::DownloadsChanged(_)) && !manifest.permissions.downloads.observe {
            return false;
        }

        // Launch observation permission gate.
        if matches!(self, Self::GameStarted { .. } | Self::GameStopped { .. } | Self::SessionRecorded { .. })
            && !manifest.permissions.launch.observe
        {
            return false;
        }

        // Games of the library: only for an extension that may read them.
        let launch = matches!(self, Self::GameStarted { .. } | Self::GameStopped { .. } | Self::SessionRecorded { .. });
        if self.carries_games() && !launch && !manifest.permissions.library.read.contains(&LibraryReadScope::Games) {
            return false;
        }

        match self {
            Self::Startup => manifest.activates_on(&ActivationEvent::Startup),
            Self::Shutdown => true,
            other => manifest.activates_on(&ActivationEvent::Event(other.name().to_owned())),
        }
    }
}

/// Coalescing queue of pending [`ExtEvent`]s.
#[derive(Debug, Default)]
pub struct EventBus {
    queue: Mutex<VecDeque<ExtEvent>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueues `event`, coalescing consecutive bursts where safe.
    pub fn push(&self, event: ExtEvent) {
        let mut q = self.queue.lock();
        match event {
            ExtEvent::GamesChanged { keys, changed, cause } => {
                if let Some(ExtEvent::GamesChanged { keys: prev_keys, changed: prev_changed, cause: prev_cause }) = q.back_mut() {
                    if *prev_cause == cause {
                        let mut kset: BTreeSet<String> = prev_keys.iter().cloned().collect();
                        kset.extend(keys);
                        *prev_keys = kset.into_iter().collect();
                        let mut cset: BTreeSet<String> = prev_changed.iter().cloned().collect();
                        cset.extend(changed);
                        *prev_changed = cset.into_iter().collect();
                        return;
                    }
                }
                q.push_back(ExtEvent::GamesChanged { keys, changed, cause });
            }
            ExtEvent::SelectionChanged { keys } => {
                q.retain(|e| !matches!(e, ExtEvent::SelectionChanged { .. }));
                q.push_back(ExtEvent::SelectionChanged { keys });
            }
            // Only where the user ended up matters.
            ExtEvent::ModeChanged { mode } => {
                q.retain(|e| !matches!(e, ExtEvent::ModeChanged { .. }));
                q.push_back(ExtEvent::ModeChanged { mode });
            }
            ExtEvent::PageChanged { route } => {
                q.retain(|e| !matches!(e, ExtEvent::PageChanged { .. }));
                q.push_back(ExtEvent::PageChanged { route });
            }
            ExtEvent::ViewChanged(view) => {
                q.retain(|e| !matches!(e, ExtEvent::ViewChanged(_)));
                q.push_back(ExtEvent::ViewChanged(view));
            }
            // Only where the queue is now matters.
            ExtEvent::DownloadsChanged(change) => {
                q.retain(|e| !matches!(e, ExtEvent::DownloadsChanged(_)));
                q.push_back(ExtEvent::DownloadsChanged(change));
            }
            ExtEvent::SettingsChanged { ext_id, keys } => {
                for existing in q.iter_mut() {
                    if let ExtEvent::SettingsChanged { ext_id: eid, keys: prev_keys } = existing {
                        if *eid == ext_id {
                            let mut set: BTreeSet<String> = prev_keys.iter().cloned().collect();
                            set.extend(keys);
                            *prev_keys = set.into_iter().collect();
                            return;
                        }
                    }
                }
                q.push_back(ExtEvent::SettingsChanged { ext_id, keys });
            }
            other => q.push_back(other),
        }
    }

    /// Drains all currently queued (coalesced) events in FIFO order.
    pub fn drain(&self) -> Vec<ExtEvent> {
        self.queue.lock().drain(..).collect()
    }

    pub fn len(&self) -> usize {
        self.queue.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.lock().is_empty()
    }
}

#[derive(Debug, Clone)]
struct ScheduleEntry {
    /// The scheduled run (`every`) and when it is due next.
    every: Option<(Duration, Instant)>,
    while_playing: bool,
    /// The run while a game runs (`playing`): its interval, and when it is
    /// due next (`None` while no game runs).
    playing: Option<(Duration, Option<Instant>)>,
    /// A run while a game runs was started and has not ended yet.
    playing_busy: bool,
}

/// Periodic background task scheduler for extensions declaring `[permissions.background]`.
pub struct Scheduler {
    entries: Mutex<BTreeMap<String, ScheduleEntry>>,
    /// The games running now, as `launch.running` reads them: started and
    /// not stopped yet (a game told twice that it started is one game).
    running: Mutex<BTreeSet<String>>,
    games_running: AtomicUsize,
    /// Called when runs while a game runs become due where none were: the
    /// first game started while an extension has `playing`, or such an
    /// extension came while a game runs ([`Self::playing_wanted`]).
    wake: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeMap::new()),
            running: Mutex::new(BTreeSet::new()),
            games_running: AtomicUsize::new(0),
            wake: Mutex::new(None),
        }
    }

    /// `wake` is called each time runs while a game runs may become due (see
    /// [`Self::playing_wanted`]), so whoever asks [`Self::due_playing_at`]
    /// need not ask while none can be.
    pub fn set_playing_wake(&self, wake: impl Fn() + Send + Sync + 'static) {
        *self.wake.lock() = Some(Box::new(wake));
    }

    fn wake(&self) {
        if let Some(wake) = &*self.wake.lock() {
            wake();
        }
    }

    /// Registers an extension's background schedule (enforcing the 15-minute
    /// floor of `every`, and the bounds of `playing`).
    pub fn register(&self, ext_id: &str, bg: BackgroundPermission, now: Instant) {
        let every = bg.every.map(|every| every.max(MIN_BACKGROUND_EVERY)).map(|every| (every, now + every));
        let playing = bg.playing.map(|p| p.clamp(MIN_BACKGROUND_PLAYING, MAX_BACKGROUND_PLAYING));
        let started = self.is_game_running();
        // While a game runs, its first run is one interval after it came.
        let playing = playing.map(|p| (p, started.then(|| now + p)));
        let wanted = started && playing.is_some();
        let busy = self.entries.lock().get(ext_id).is_some_and(|e| e.playing_busy);
        self.entries
            .lock()
            .insert(ext_id.to_owned(), ScheduleEntry { every, while_playing: bg.while_playing, playing, playing_busy: busy });
        if wanted {
            self.wake();
        }
    }

    pub fn unregister(&self, ext_id: &str) {
        self.entries.lock().remove(ext_id);
    }

    /// Game `key` started at `now`: with the first game, the runs while a
    /// game runs are due one interval later.
    pub fn game_started(&self, key: &str, now: Instant) {
        let first = {
            let mut running = self.running.lock();
            let first = running.is_empty();
            if !running.insert(key.to_owned()) {
                return;
            }
            self.games_running.store(running.len(), Ordering::SeqCst);
            first
        };
        if !first {
            return;
        }
        let mut wanted = false;
        for entry in self.entries.lock().values_mut() {
            if let Some((every, next)) = &mut entry.playing {
                *next = Some(now + *every);
                wanted = true;
            }
        }
        if wanted {
            self.wake();
        }
    }

    /// Game `key` stopped (one it was not told started changes nothing):
    /// with the last one, no run while a game runs is due any more.
    pub fn game_stopped(&self, key: &str) {
        let mut running = self.running.lock();
        if !running.remove(key) {
            return;
        }
        self.games_running.store(running.len(), Ordering::SeqCst);
        if running.is_empty() {
            for entry in self.entries.lock().values_mut() {
                if let Some((_, next)) = &mut entry.playing {
                    *next = None;
                }
            }
        }
    }

    /// Games running now.
    pub fn games_running(&self) -> usize {
        self.games_running.load(Ordering::SeqCst)
    }

    pub fn is_game_running(&self) -> bool {
        self.games_running() > 0
    }

    /// The keys of the games running now, in key order.
    pub fn running_keys(&self) -> Vec<String> {
        self.running.lock().iter().cloned().collect()
    }

    /// Whether a run while a game runs may be due: a game runs and an
    /// extension has `playing`. While it is not, [`Self::due_playing_at`]
    /// gives nothing, and the wake comes when it may.
    pub fn playing_wanted(&self) -> bool {
        self.is_game_running() && self.entries.lock().values().any(|e| e.playing.is_some())
    }

    /// Returns extension IDs whose periodic background run is due at `now`,
    /// advancing their `next_run` timestamps.
    pub fn due_at(&self, now: Instant) -> Vec<String> {
        let playing = self.is_game_running();
        let mut map = self.entries.lock();
        let mut due = Vec::new();
        for (ext_id, entry) in map.iter_mut() {
            if playing && !entry.while_playing {
                continue;
            }
            let Some((every, next_run)) = &mut entry.every else { continue };
            if now >= *next_run {
                *next_run = now + *every;
                due.push(ext_id.clone());
            }
        }
        due
    }

    /// The extensions whose run while a game runs is due at `now`, each then
    /// marked as running until [`Self::playing_done`]; the next one is one
    /// interval later. One whose last run has not ended skips this one.
    pub fn due_playing_at(&self, now: Instant) -> Vec<String> {
        if !self.is_game_running() {
            return Vec::new();
        }
        let mut due = Vec::new();
        for (ext_id, entry) in self.entries.lock().iter_mut() {
            let Some((every, Some(next))) = &mut entry.playing else { continue };
            if now < *next {
                continue;
            }
            *next = now + *every;
            if !entry.playing_busy {
                entry.playing_busy = true;
                due.push(ext_id.clone());
            }
        }
        due
    }

    /// The run while a game runs of `ext_id` ended (or was not started).
    pub fn playing_done(&self, ext_id: &str) {
        if let Some(entry) = self.entries.lock().get_mut(ext_id) {
            entry.playing_busy = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::BACKLOGGD_STATUS;
    use crate::manifest::parse;

    #[test]
    fn event_bus_coalesces_bursts_and_suppresses_echo_loops() {
        let bus = EventBus::new();
        bus.push(ExtEvent::GamesChanged { keys: vec!["g1".into()], changed: vec!["status".into()], cause: EventCause::User });
        bus.push(ExtEvent::GamesChanged { keys: vec!["g2".into(), "g1".into()], changed: vec!["rating".into()], cause: EventCause::User });
        bus.push(ExtEvent::SelectionChanged { keys: vec!["g1".into()] });
        bus.push(ExtEvent::SelectionChanged { keys: vec!["g2".into()] });

        let drained = bus.drain();
        assert_eq!(drained.len(), 2);
        match &drained[0] {
            ExtEvent::GamesChanged { keys, changed, .. } => {
                assert_eq!(keys, &["g1", "g2"]);
                assert_eq!(changed, &["rating", "status"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(drained[1], ExtEvent::SelectionChanged { keys: vec!["g2".into()] });

        let m = parse(BACKLOGGD_STATUS).unwrap();
        let from_user = ExtEvent::GameStatusChanged { key: "g1".into(), from: None, to: Some("playing".into()), cause: EventCause::User };
        let from_self = ExtEvent::GameStatusChanged {
            key: "g1".into(),
            from: None,
            to: Some("playing".into()),
            cause: EventCause::Ext("backloggd-status".into()),
        };
        assert!(from_user.should_deliver_to(&m));
        assert!(!from_self.should_deliver_to(&m));
    }

    #[test]
    fn events_about_games_need_the_games_scope_and_launch_ones_launch_observe() {
        let on = |events: &str, perms: &str| {
            parse(&format!(
                "api = 1\nid = \"ev-demo\"\nname = \"Ev\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[activation]\non = [{events}]\n{perms}"
            ))
            .unwrap()
        };
        let all = "\"startup\", \"event:games.changed\", \"event:game.status_changed\", \"event:game.installed\", \"event:game.uninstalled\", \"event:library.loaded\", \"event:game.started\", \"event:game.stopped\", \"event:session.recorded\", \"event:selection.changed\", \"event:achievement.unlocked\"";
        let events = [
            ExtEvent::GamesChanged { keys: vec!["g".into()], changed: vec![], cause: EventCause::User },
            ExtEvent::GameStatusChanged { key: "g".into(), from: None, to: None, cause: EventCause::User },
            ExtEvent::GameInstalled { key: "g".into() },
            ExtEvent::GameUninstalled { key: "g".into() },
            ExtEvent::LibraryLoaded,
            ExtEvent::SelectionChanged { keys: vec!["g".into()] },
            ExtEvent::AchievementUnlocked { key: "g".into(), achievement_id: "a".into(), name: "A".into(), by: None },
        ];
        let listening_only = on(all, "");
        let reading = on(all, "[permissions.library]\nread = [\"games\"]\n");
        for e in &events {
            assert!(e.carries_games());
            assert!(!e.should_deliver_to(&listening_only), "{}: listening is not reading", e.name());
            assert!(e.should_deliver_to(&reading), "{}", e.name());
        }
        let launch = [
            ExtEvent::GameStarted { key: "g".into() },
            ExtEvent::GameStopped { key: "g".into(), duration_secs: 1 },
            ExtEvent::SessionRecorded { key: "g".into(), duration_secs: 1 },
        ];
        let observing = on(all, "[permissions.launch]\nobserve = true\n");
        for e in &launch {
            assert!(!e.should_deliver_to(&reading), "{}", e.name());
            assert!(e.should_deliver_to(&observing), "{}", e.name());
        }
        assert!(ExtEvent::Startup.should_deliver_to(&listening_only) && ExtEvent::Shutdown.should_deliver_to(&listening_only));
    }

    fn listening(events: &str) -> Manifest {
        parse(&format!(
            "api = 1\nid = \"pager\"\nname = \"Pager\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[activation]\non = [{events}]\n"
        ))
        .unwrap()
    }

    #[test]
    fn view_changes_are_coalesced_and_need_layout_access() {
        let mut ui = heronite_data::ui_state::UiState::default();
        let bus = EventBus::new();
        bus.push(ExtEvent::ViewChanged((&ui).into()));
        ui.grid_view = !ui.grid_view;
        let event = ExtEvent::ViewChanged((&ui).into());
        bus.push(event.clone());
        assert_eq!(bus.drain().as_slice(), std::slice::from_ref(&event));
        let mut m = listening("\"event:view.changed\"");
        assert!(!event.carries_games() && !event.should_deliver_to(&m));
        m.permissions.ui.desktop = true;
        assert!(event.should_deliver_to(&m));
        assert_eq!(event.payload()["mode"], if ui.grid_view { "grid" } else { "focus" });
    }

    #[test]
    fn the_mode_and_the_page_need_no_permission_only_to_be_listened_for() {
        let mode = ExtEvent::ModeChanged { mode: AppMode::Console };
        let page = ExtEvent::PageChanged { route: "stats".into() };
        assert_eq!((mode.name(), mode.payload()), ("mode.changed", json!({ "mode": "console" })));
        assert_eq!(ExtEvent::ModeChanged { mode: AppMode::Desktop }.payload(), json!({ "mode": "desktop" }));
        assert_eq!((page.name(), page.payload()), ("page.changed", json!({ "route": "stats" })));
        for e in [&mode, &page] {
            assert!(!e.carries_games() && e.game_keys().is_empty(), "{}", e.name());
        }
        let both = listening("\"event:mode.changed\", \"event:page.changed\"");
        assert!(mode.should_deliver_to(&both) && page.should_deliver_to(&both));
        let other = listening("\"event:selection.changed\"");
        assert!(!mode.should_deliver_to(&other) && !page.should_deliver_to(&other));
    }

    #[test]
    fn only_the_latest_mode_and_page_are_delivered() {
        let bus = EventBus::new();
        bus.push(ExtEvent::PageChanged { route: "stats".into() });
        bus.push(ExtEvent::ModeChanged { mode: AppMode::Console });
        bus.push(ExtEvent::LibraryLoaded);
        bus.push(ExtEvent::PageChanged { route: "downloads".into() });
        bus.push(ExtEvent::ModeChanged { mode: AppMode::Desktop });
        assert_eq!(
            bus.drain(),
            [
                ExtEvent::LibraryLoaded,
                ExtEvent::PageChanged { route: "downloads".into() },
                ExtEvent::ModeChanged { mode: AppMode::Desktop },
            ]
        );
    }

    fn download_change(state: crate::downloads::QueueState, queue: &[&str]) -> ExtEvent {
        ExtEvent::DownloadsChanged(DownloadsChange { state, current: None, queue: queue.iter().map(|k| (*k).to_owned()).collect() })
    }

    #[test]
    fn only_the_newest_download_change_waits_and_only_observers_listening_hear_it() {
        use crate::downloads::QueueState;
        let bus = EventBus::new();
        bus.push(download_change(QueueState::Running, &["a", "b"]));
        bus.push(ExtEvent::LibraryLoaded);
        bus.push(download_change(QueueState::Paused, &["a"]));
        assert_eq!(bus.drain(), [ExtEvent::LibraryLoaded, download_change(QueueState::Paused, &["a"])]);

        let change = download_change(QueueState::Idle, &[]);
        assert_eq!((change.name(), change.payload()), ("downloads.changed", json!({ "state": "idle", "current": null, "queued": 0 })));
        assert!(!change.carries_games() && change.game_keys().is_empty(), "no library read needed");
        let manifest = |on: &str, perms: &str| {
            parse(&format!(
                "api = 1\nid = \"dl\"\nname = \"DL\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[activation]\non = [{on}]\n{perms}"
            ))
            .unwrap()
        };
        let observe = "[permissions.downloads]\nobserve = true\n";
        assert!(change.should_deliver_to(&manifest("\"event:downloads.changed\"", observe)));
        assert!(!change.should_deliver_to(&manifest("\"event:downloads.changed\"", "")), "listening is not observing");
        assert!(!change.should_deliver_to(&manifest("\"event:games.changed\"", observe)), "observing is not listening");
    }

    fn playing(secs: u64) -> BackgroundPermission {
        BackgroundPermission { every: None, while_playing: false, playing: Some(Duration::from_secs(secs)) }
    }

    #[test]
    fn a_run_while_playing_comes_only_while_a_game_runs_one_interval_apart() {
        let s = Scheduler::new();
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        s.register("tracker", playing(30), t0);
        assert!(!s.playing_wanted() && s.due_playing_at(at(3600)).is_empty(), "no game runs");
        assert!(s.due_at(at(3600)).is_empty(), "no scheduled run without every");

        s.game_started("g1", at(100));
        assert!(s.playing_wanted());
        assert!(s.due_playing_at(at(129)).is_empty(), "the first one an interval after the game started");
        assert_eq!(s.due_playing_at(at(130)), ["tracker"]);
        assert!(s.due_playing_at(at(165)).is_empty(), "skipped while the last one runs");
        s.playing_done("tracker");
        assert!(s.due_playing_at(at(194)).is_empty(), "the next one an interval after the skipped one");
        assert_eq!(s.due_playing_at(at(195)), ["tracker"]);
        s.playing_done("tracker");

        s.game_started("g2", at(196));
        s.game_started("g2", at(197));
        assert_eq!((s.running_keys(), s.games_running()), (vec!["g1".to_owned(), "g2".to_owned()], 2), "told twice: one game");
        assert!(s.due_playing_at(at(224)).is_empty(), "a second game does not start it over");
        s.game_stopped("g1");
        assert_eq!(s.due_playing_at(at(225)), ["tracker"], "one game still runs");
        s.playing_done("tracker");
        s.game_stopped("g2");
        s.game_stopped("g2");
        assert_eq!(s.games_running(), 0, "never below none");
        assert!(!s.playing_wanted() && s.due_playing_at(at(10_000)).is_empty(), "none after the last game stopped");

        s.game_started("g3", at(20_000));
        assert!(s.due_playing_at(at(20_029)).is_empty());
        assert_eq!(s.due_playing_at(at(20_030)), ["tracker"], "counted again from the next first game");
    }

    #[test]
    fn the_scheduled_run_keeps_its_ways_beside_a_run_while_playing() {
        let s = Scheduler::new();
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let both =
            BackgroundPermission { every: Some(Duration::from_secs(3600)), while_playing: false, playing: Some(Duration::from_secs(60)) };
        s.register("both", both, t0);
        assert_eq!(s.due_at(at(3600)), ["both"]);
        s.game_started("g", at(3600));
        assert!(s.due_at(at(7200)).is_empty(), "paused while a game runs, as before");
        assert_eq!(s.due_playing_at(at(3660)), ["both"]);
    }

    #[test]
    fn an_extension_that_comes_while_a_game_runs_starts_an_interval_later_and_wakes_the_poller() {
        let s = Scheduler::new();
        let woken = std::sync::Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        s.set_playing_wake(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        s.game_started("g", t0);
        assert_eq!(woken.load(Ordering::SeqCst), 0, "no extension runs while playing: nothing to wake for");
        s.register("late", playing(10), at(50));
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        assert!(s.due_playing_at(at(59)).is_empty());
        assert_eq!(s.due_playing_at(at(60)), ["late"]);
        s.game_started("h", at(61));
        assert_eq!(woken.load(Ordering::SeqCst), 1, "only the first game wakes it");
    }

    #[test]
    fn the_extension_that_unlocked_an_achievement_is_not_told_of_it() {
        let m = parse(
            "api = 1\nid = \"tracker\"\nname = \"T\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[activation]\non = [\"event:achievement.unlocked\"]\n[permissions.library]\nread = [\"games\"]\n",
        )
        .unwrap();
        let unlocked = |by: Option<&str>| ExtEvent::AchievementUnlocked {
            key: "g".into(),
            achievement_id: "a".into(),
            name: "A".into(),
            by: by.map(str::to_owned),
        };
        assert!(unlocked(None).should_deliver_to(&m), "Heronite's own sources");
        assert!(unlocked(Some("other")).should_deliver_to(&m), "another extension's unlock");
        assert!(!unlocked(Some("tracker")).should_deliver_to(&m), "never back to the one that unlocked it");
        assert_eq!(
            unlocked(Some("other")).payload(),
            json!({ "key": "g", "achievementId": "a", "name": "A" }),
            "the payload does not name it"
        );
    }

    #[test]
    fn a_page_of_another_extension_is_only_an_extension_page() {
        let mine = ExtEvent::PageChanged { route: "ext:pager/board".into() };
        assert_eq!(mine.seen_by("pager"), mine);
        assert_eq!(mine.seen_by("other"), ExtEvent::PageChanged { route: OTHER_EXTENSION_ROUTE.into() });
        assert_eq!(route_seen_by("ext:pager-two/board", "pager"), "extension", "an id that only starts the same is another's");
        assert_eq!(route_seen_by("ext:pager", "pager"), "extension");
        assert_eq!(route_seen_by("settings", "pager"), "settings");
        let selection = ExtEvent::SelectionChanged { keys: vec!["g".into()] };
        assert_eq!(selection.seen_by("other"), selection);
    }
}
