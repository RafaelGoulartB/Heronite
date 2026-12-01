//! Extension event bus (with coalescing and echo-loop suppression) and
//! background scheduler (15-minute floor, paused while playing unless opted in).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::manifest::{ActivationEvent, BackgroundPermission, LibraryReadScope, Manifest, MIN_BACKGROUND_EVERY};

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtEvent {
    Startup,
    Shutdown,
    LibraryLoaded,
    GamesChanged { keys: Vec<String>, changed: Vec<String>, cause: EventCause },
    GameStatusChanged { key: String, from: Option<String>, to: Option<String>, cause: EventCause },
    GameInstalled { key: String },
    GameUninstalled { key: String },
    GameStarted { key: String },
    GameStopped { key: String, duration_secs: u64 },
    SessionRecorded { key: String, duration_secs: u64 },
    AchievementUnlocked { key: String, achievement_id: String, name: String },
    SelectionChanged { keys: Vec<String> },
    SettingsChanged { ext_id: String, keys: Vec<String> },
    Uri { ext_id: String, path: String, query: BTreeMap<String, String> },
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
        }
    }

    /// Whether the event is about games of the library (so an extension needs
    /// `library.read.games` to hear it). Startup, shutdown, its own settings
    /// and its addresses are not.
    pub fn carries_games(&self) -> bool {
        !matches!(self, Self::Startup | Self::Shutdown | Self::SettingsChanged { .. } | Self::Uri { .. })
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

    /// The event as an extension that may not see some games should hear it:
    /// games for which `visible` is `false` are left out of a list of keys,
    /// and `None` when nothing is left (or the event is about one game that
    /// may not be seen). Events with no game are returned as they are.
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
    /// targeting, and echo-loop suppression). An event about games needs
    /// `library.read.games`; one about launches (`game.started`,
    /// `game.stopped`, `session.recorded`) `launch.observe`, as before. Hidden
    /// games are left out by [`Self::visible_to`], which needs the library.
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

    /// Enqueues `event`, coalescing consecutive bursts where safe:
    /// - `GamesChanged` with the same `cause` merges `keys` & `changed`.
    /// - `SelectionChanged` keeps only the latest selection.
    /// - `SettingsChanged` for the same `ext_id` merges changed `keys`.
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

// ---------------------------------------------------------------------------
// Background Scheduler (15-min floor, pauses while a game runs unless opted in).

#[derive(Debug, Clone)]
struct ScheduleEntry {
    every: Duration,
    while_playing: bool,
    next_run: Instant,
}

/// Periodic background task scheduler for extensions declaring `[permissions.background]`.
pub struct Scheduler {
    entries: Mutex<BTreeMap<String, ScheduleEntry>>,
    /// Games running now (more than one can).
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

    /// Sets whether any game is running: one game, or none. Prefer
    /// [`Self::game_started`] and [`Self::game_stopped`], which count games
    /// (two at once, one of them ends: a game is still running).
    pub fn set_game_running(&self, running: bool) {
        self.games_running.store(usize::from(running), Ordering::SeqCst);
    }

    /// A game started. Background extensions with `while_playing = false` are
    /// paused while any game runs.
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
    use crate::fixtures::{ANIKI_HELPER, BACKLOGGD_STATUS};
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

        // Echo-loop suppression: backloggd-status should receive user status changes,
        // NOT its own `EventCause::Ext("backloggd-status")` status changes.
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
        // Launch events: launch.observe, as before (and not the games scope alone).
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
        // Startup and shutdown are not about games.
        assert!(ExtEvent::Startup.should_deliver_to(&listening_only) && ExtEvent::Shutdown.should_deliver_to(&listening_only));
    }

    #[test]
    fn hidden_games_are_left_out_of_what_an_extension_hears() {
        let hidden = |k: &str| k != "h";
        let changed = ExtEvent::GamesChanged {
            keys: vec!["a".into(), "h".into(), "b".into()],
            changed: vec!["status".into()],
            cause: EventCause::Sync,
        };
        assert_eq!(
            changed.visible_to(&hidden),
            Some(ExtEvent::GamesChanged { keys: vec!["a".into(), "b".into()], changed: vec!["status".into()], cause: EventCause::Sync })
        );
        assert_eq!(ExtEvent::GamesChanged { keys: vec!["h".into()], changed: vec![], cause: EventCause::User }.visible_to(&hidden), None);
        assert!(ExtEvent::GamesChanged { keys: vec![], changed: vec![], cause: EventCause::User }.visible_to(&hidden).is_some());
        assert_eq!(ExtEvent::GameStarted { key: "h".into() }.visible_to(&hidden), None);
        assert!(ExtEvent::GameStarted { key: "a".into() }.visible_to(&hidden).is_some());
        assert_eq!(
            ExtEvent::SelectionChanged { keys: vec!["h".into(), "a".into()] }.visible_to(&hidden),
            Some(ExtEvent::SelectionChanged { keys: vec!["a".into()] })
        );
        assert_eq!(ExtEvent::SelectionChanged { keys: vec!["h".into()] }.visible_to(&hidden), None);
        assert!(ExtEvent::SelectionChanged { keys: vec![] }.visible_to(&hidden).is_some(), "clearing the selection is not a game");
        assert!(ExtEvent::LibraryLoaded.visible_to(&hidden).is_some());
        assert_eq!(ExtEvent::GameInstalled { key: "x".into() }.game_keys(), ["x"]);
    }

    #[test]
    fn the_scheduler_counts_the_games_running() {
        let sched = Scheduler::new();
        assert!(!sched.is_game_running());
        sched.game_started();
        sched.game_started();
        sched.game_stopped();
        assert!(sched.is_game_running(), "one of two games is still running");
        assert_eq!(sched.games_running(), 1);
        sched.game_stopped();
        sched.game_stopped();
        assert!(!sched.is_game_running() && sched.games_running() == 0, "never below none");
        // The older way still works.
        sched.set_game_running(true);
        assert!(sched.is_game_running());
        sched.set_game_running(false);
        assert!(!sched.is_game_running());
    }

    #[test]
    fn scheduler_enforces_floor_and_pauses_while_playing() {
        let sched = Scheduler::new();
        let t0 = Instant::now();
        // Attempt shorter than 15m -> clamped to MIN_BACKGROUND_EVERY (15m).
        sched.register("ext-a", BackgroundPermission { every: Duration::from_secs(60), while_playing: false }, t0);
        sched.register("ext-b", BackgroundPermission { every: Duration::from_secs(1800), while_playing: true }, t0);

        assert!(sched.due_at(t0 + Duration::from_secs(600)).is_empty(), "15-min floor enforced");

        sched.set_game_running(true);
        assert!(sched.due_at(t0 + Duration::from_secs(1000)).is_empty(), "ext-a paused while playing");
        assert_eq!(sched.due_at(t0 + Duration::from_secs(1801)), vec!["ext-b"]);

        sched.set_game_running(false);
        assert_eq!(sched.due_at(t0 + Duration::from_secs(1802)), vec!["ext-a"]);

        // ANIKI_HELPER has `every = "1h", while_playing = false`.
        let aniki = parse(ANIKI_HELPER).unwrap();
        let bg = aniki.permissions.background.unwrap();
        assert_eq!(bg.every, Duration::from_secs(3600));
        assert!(!bg.while_playing);
    }
}
