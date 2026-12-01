//! Extension event bus (with coalescing and echo-loop suppression) and
//! background scheduler (15-minute floor, paused while playing unless opted in).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::manifest::{ActivationEvent, BackgroundPermission, Manifest, MIN_BACKGROUND_EVERY};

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

        // Launch observation permission gate.
        if matches!(self, Self::GameStarted { .. } | Self::GameStopped { .. } | Self::SessionRecorded { .. })
            && !manifest.permissions.launch.observe
        {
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
    game_running: AtomicBool,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler {
    pub fn new() -> Self {
        Self { entries: Mutex::new(BTreeMap::new()), game_running: AtomicBool::new(false) }
    }

    /// Registers an extension's background schedule (enforcing the 15-minute floor).
    pub fn register(&self, ext_id: &str, bg: BackgroundPermission, now: Instant) {
        let every = bg.every.max(MIN_BACKGROUND_EVERY);
        self.entries.lock().insert(ext_id.to_owned(), ScheduleEntry { every, while_playing: bg.while_playing, next_run: now + every });
    }

    pub fn unregister(&self, ext_id: &str) {
        self.entries.lock().remove(ext_id);
    }

    /// Updates whether any game is currently running. Background extensions with
    /// `while_playing = false` are paused while this is `true`.
    pub fn set_game_running(&self, running: bool) {
        self.game_running.store(running, Ordering::SeqCst);
    }

    pub fn is_game_running(&self) -> bool {
        self.game_running.load(Ordering::SeqCst)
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
