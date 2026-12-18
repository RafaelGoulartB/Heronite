//! Extension event bus (with coalescing and echo-loop suppression) and
//! background scheduler (15-minute floor, paused while playing unless opted in).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::downloads::DownloadsChange;
use crate::library_host::AppMode;
use crate::manifest::{ActivationEvent, BackgroundPermission, LibraryReadScope, Manifest, MIN_BACKGROUND_EVERY};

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
    /// The download queue's state, queue or running download changed, or the
    /// running one moved on (`[permissions.downloads] observe`; each
    /// extension is told what it may see of it, see [`DownloadsChange::seen_by`]).
    DownloadsChanged(DownloadsChange),
}

impl ExtEvent {
    /// Event name as declared in `[activation] on = ["event:<name>"]` and `ctx.on(...)`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Shutdown => "shutdown",
            Self::LibraryLoaded => "library.loaded",
            Self::GamesChanged { .. } => "games.changed",
            Self::GameStatusChanged { .. } => "game.status_changed",
            Self::GameInstalled { .. } => "game.installed",
            Self::GameUninstalled { .. } => "game.uninstalled",
            Self::GameStarted { .. } => "game.started",
            Self::GameStopped { .. } => "game.stopped",
            Self::SessionRecorded { .. } => "session.recorded",
            Self::AchievementUnlocked { .. } => "achievement.unlocked",
            Self::SelectionChanged { .. } => "selection.changed",
            Self::SettingsChanged { .. } => "settings.changed",
            Self::Uri { .. } => "uri",
            Self::ModeChanged { .. } => "mode.changed",
            Self::PageChanged { .. } => "page.changed",
            Self::DownloadsChanged(_) => "downloads.changed",
        }
    }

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
            Self::AchievementUnlocked { key, achievement_id, name } => {
                json!({ "key": key, "achievementId": achievement_id, "name": name })
            }
            Self::SelectionChanged { keys } => json!({ "keys": keys }),
            Self::SettingsChanged { keys, .. } => json!({ "keys": keys }),
            Self::Uri { path, query, .. } => json!({ "path": path, "query": query }),
            Self::ModeChanged { mode } => json!({ "mode": mode }),
            Self::PageChanged { route } => json!({ "route": route }),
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
            _ => {}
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
    every: Duration,
    while_playing: bool,
    next_run: Instant,
}

/// Periodic background task scheduler for extensions declaring `[permissions.background]`.
pub struct Scheduler {
    entries: Mutex<BTreeMap<String, ScheduleEntry>>,
    games_running: AtomicUsize,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler {
    pub fn new() -> Self {
        Self { entries: Mutex::new(BTreeMap::new()), games_running: AtomicUsize::new(0) }
    }

    /// Registers an extension's background schedule (enforcing the 15-minute floor).
    pub fn register(&self, ext_id: &str, bg: BackgroundPermission, now: Instant) {
        let every = bg.every.max(MIN_BACKGROUND_EVERY);
        self.entries.lock().insert(ext_id.to_owned(), ScheduleEntry { every, while_playing: bg.while_playing, next_run: now + every });
    }

    pub fn unregister(&self, ext_id: &str) {
        self.entries.lock().remove(ext_id);
    }

    /// A game started.
    pub fn game_started(&self) {
        self.games_running.fetch_add(1, Ordering::SeqCst);
    }

    /// A game stopped (never below none).
    pub fn game_stopped(&self) {
        let mut now = self.games_running.load(Ordering::SeqCst);
        while let Err(seen) = self.games_running.compare_exchange(now, now.saturating_sub(1), Ordering::SeqCst, Ordering::SeqCst) {
            now = seen;
        }
    }

    /// Games running now.
    pub fn games_running(&self) -> usize {
        self.games_running.load(Ordering::SeqCst)
    }

    pub fn is_game_running(&self) -> bool {
        self.games_running() > 0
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
            if now >= entry.next_run {
                entry.next_run = now + entry.every;
                due.push(ext_id.clone());
            }
        }
        due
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
            ExtEvent::AchievementUnlocked { key: "g".into(), achievement_id: "a".into(), name: "A".into() },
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
