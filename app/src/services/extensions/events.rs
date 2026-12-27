use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::library::Library;
use heronite_ext::{AppMode, EventCause, ExtEvent};

use super::{extensions_started, lifecycle, ExtensionsService, STARTUP_DELAY};

/// Events of a burst (a batch edit, a reload) go out together.
const FLUSH_SETTLE: Duration = Duration::from_millis(60);
/// The selection moves with each arrow key: `selection.changed` goes out once it rests this long.
const SELECTION_SETTLE: Duration = Duration::from_millis(300);
/// The most unlocks told to the extensions at once.
const MAX_UNLOCKS: usize = 20;
/// A name an extension is given is at most this long (characters).
const MAX_NAME: usize = 200;

/// The selection as the Collection reports it, and how to wake the service.
struct SelectionSlot {
    latest: Option<String>,
    wake: Option<UnboundedSender<()>>,
}

static SELECTION: Mutex<SelectionSlot> = Mutex::new(SelectionSlot { latest: None, wake: None });

/// What the Collection shows, as `app.info` and `games.selected` read it on
/// the broker's threads (they cannot ask the views).
struct Shown {
    view: Option<heronite_ext::desktop::DesktopView>,
    /// The route of the desktop page on screen; empty for the Collection.
    route: String,
    /// The focused game.
    focused: Option<String>,
    /// The multi-selection, in the order the games were picked.
    picked: Vec<String>,
}

static SHOWN: Mutex<Shown> = Mutex::new(Shown { view: None, route: String::new(), focused: None, picked: Vec::new() });

fn shown() -> std::sync::MutexGuard<'static, Shown> {
    SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The route of the desktop page on screen (`collection`, `stats`, `ext:<id>/<page>`).
pub(super) fn shown_route() -> String {
    let route = shown().route.clone();
    if route.is_empty() {
        crate::pages::Page::Collection.route()
    } else {
        route
    }
}

/// The games selected in the Collection now: the multi-selection, else the focused game.
pub(super) fn selected_now() -> Vec<String> {
    let s = shown();
    if s.picked.is_empty() {
        s.focused.iter().cloned().collect()
    } else {
        s.picked.clone()
    }
}

/// The games running now, as `launch.running` reads them on the broker's
/// threads: those `game.started` told and `game.stopped` did not yet.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The game `key` runs now (`game.started`), or ended (`game.stopped`).
/// Kept also before the extensions start, so one started later reads it.
pub fn game_running(key: &str, running: bool) {
    let mut set = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if running {
        set.insert(key.to_owned());
    } else {
        set.remove(key);
    }
}

/// The keys of the games running now, in key order.
pub(super) fn running_now() -> Vec<String> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
}

/// The Collection's focused game is gone (Esc, or console mode moved off every game).
pub fn selection_cleared() {
    shown().focused = None;
}

/// The Collection's multi-selection is now `keys` (empty: none).
pub fn picked_changed(keys: &[impl AsRef<str>]) {
    shown().picked = keys.iter().map(|k| k.as_ref().to_owned()).collect();
}

pub(super) fn desktop_view() -> Option<heronite_ext::desktop::DesktopView> {
    shown().view
}

/// The first desktop frame is a change too. Startup in console mode
/// may have left subscribers with no view yet.
pub fn view_changed(cx: &mut App, view: heronite_ext::desktop::DesktopView) {
    if shown().view.replace(view) == Some(view) {
        return;
    }
    let Some(service) = extensions_started(cx) else { return };
    // The first frame can precede registration. The loader publishes
    // the latest snapshot once every enabled extension can receive it.
    service.update(cx, |s, cx| {
        if !s.loading {
            s.dispatch_event(ExtEvent::ViewChanged(view), cx);
        }
    });
}

/// The desktop now shows the page of `route` (`page.changed`, when it is another page).
pub fn page_changed(cx: &mut App, route: String) {
    {
        let mut s = shown();
        let now = if route == crate::pages::Page::Collection.route() { String::new() } else { route.clone() };
        if s.route == now {
            return;
        }
        s.route = now;
    }
    let Some(service) = extensions_started(cx) else { return };
    service.update(cx, |s, cx| s.dispatch_event(ExtEvent::PageChanged { route }, cx));
}

/// The user entered (`console`) or left console mode (`mode.changed`); either way the desktop's page is the Collection.
pub fn mode_changed(cx: &mut App, console: bool) {
    shown().route.clear();
    let Some(service) = extensions_started(cx) else { return };
    let mode = if console { AppMode::Console } else { AppMode::Desktop };
    service.update(cx, |s, cx| s.dispatch_event(ExtEvent::ModeChanged { mode }, cx));
}

/// The Collection selected the game `key` (`selection.changed`, once it rests).
pub fn selection_changed(key: &str) {
    shown().focused = Some(key.to_owned());
    let mut slot = SELECTION.lock().unwrap_or_else(|e| e.into_inner());
    if slot.latest.as_deref() == Some(key) {
        return;
    }
    slot.latest = Some(key.to_owned());
    if let Some(wake) = &slot.wake {
        let _ = wake.unbounded_send(());
    }
}

/// New achievements unlocked in the game `key` (`achievement.unlocked`): `(id, name)` each.
pub fn achievements_unlocked(cx: &mut App, key: &str, unlocks: &[(String, String)], by: Option<&str>) {
    let Some(service) = extensions_started(cx) else { return };
    service.update(cx, |s, cx| s.achievements_unlocked(key, unlocks, by, cx));
}

fn short(text: &str) -> String {
    text.chars().take(MAX_NAME).collect()
}

impl ExtensionsService {
    /// Queues `event` for the extensions that listen for it.
    pub fn dispatch_event(&mut self, event: ExtEvent, cx: &mut Context<Self>) {
        let Some(manager) = &self.manager else { return };
        manager.emit_event(event);
        self.schedule_flush(cx);
    }

    fn schedule_flush(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = self.manager.clone() else { return };
        if self.flush_scheduled {
            return;
        }
        self.flush_scheduled = true;
        let deliver = self.deliver.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLUSH_SETTLE).await;
            // Cleared before the queue is drained: an event queued while it is delivered gets a flush of its own.
            if this.update(cx, |s, _| s.flush_scheduled = false).is_err() {
                return;
            }
            cx.background_spawn(async move { lifecycle::deliver_queued(&manager, &deliver) }).await;
        })
        .detach();
    }

    /// Passes the selection to the extensions once it rests (see [`selection_changed`]).
    pub(super) fn pump_selection(cx: &mut Context<Self>) {
        let (wake, mut woken): (UnboundedSender<()>, UnboundedReceiver<()>) = unbounded();
        SELECTION.lock().unwrap_or_else(|e| e.into_inner()).wake = Some(wake);
        cx.spawn(async move |this, cx| {
            let mut told: Option<String> = None;
            while woken.next().await.is_some() {
                cx.background_executor().timer(SELECTION_SETTLE).await;
                while woken.try_recv().is_ok() {}
                let now = SELECTION.lock().unwrap_or_else(|e| e.into_inner()).latest.clone();
                if now == told {
                    continue;
                }
                told = now.clone();
                let Some(key) = now else { continue };
                if this.update(cx, |s, cx| s.dispatch_event(ExtEvent::SelectionChanged { keys: vec![key] }, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// New unlocks of the game `key`.
    fn achievements_unlocked(&mut self, key: &str, unlocks: &[(String, String)], by: Option<&str>, cx: &mut Context<Self>) {
        for (id, name) in unlocks.iter().take(MAX_UNLOCKS) {
            let by = by.map(str::to_owned);
            let event = ExtEvent::AchievementUnlocked { key: key.to_owned(), achievement_id: short(id), name: short(name), by };
            self.dispatch_event(event, cx);
        }
    }

    /// The library was loaded (by the Collection, each reload too).
    ///
    /// The extensions get every game, hidden ones too (the broker leaves them
    /// out for those without `library.read.hidden`): when the Collection left
    /// them out ("Show hidden games" off) and an extension asks for them, the
    /// library is read again with them. Without one, a second copy of a big
    /// library would only cost memory.
    pub fn library_loaded(&mut self, lib: Arc<Library>, cx: &mut Context<Self>) {
        self.library_generation += 1;
        if !lib.hidden_left_out() || !self.manager.as_ref().is_some_and(|m| m.any_reads_hidden()) {
            self.host_library(lib, cx);
            return;
        }
        let generation = self.library_generation;
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let full = cx.background_spawn(async move { Library::load_with(&paths, true) }).await;
            let full = match full {
                Ok(full) => Arc::new(full),
                Err(err) => {
                    log::warn!("extensions: the library could not be read with the hidden games: {err:#}");
                    lib
                }
            };
            this.update(cx, |s, cx| {
                if s.library_generation == generation {
                    s.host_library(full, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Gives `lib` to the extensions: `library.loaded` the first time, then what changed.
    fn host_library(&mut self, lib: Arc<Library>, cx: &mut Context<Self>) {
        let previous = self.host.set_library(lib.clone());
        if self.manager.is_none() {
            return;
        }
        if !self.library_seen {
            self.library_seen = true;
            // The extensions are still being read: they would miss it.
            if self.loading {
                self.library_pending = true;
            } else {
                self.announce_library(cx);
            }
            return;
        }
        let Some(previous) = previous else { return };
        let host = self.host.clone();
        cx.spawn(async move |this, cx| {
            let events =
                cx.background_spawn(async move { library_changes(&previous, &lib, &|key, field| host.cause_of(key, field)) }).await;
            this.update(cx, |s, cx| {
                for ev in events {
                    s.dispatch_event(ev, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `library.loaded` now, `startup` after [`STARTUP_DELAY`].
    pub(super) fn announce_library(&mut self, cx: &mut Context<Self>) {
        self.dispatch_event(ExtEvent::LibraryLoaded, cx);
        crate::system::start_guard::startup_scheduled(cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STARTUP_DELAY).await;
            let delivered = this.update(cx, |s, cx| {
                s.startup_sent = true;
                s.dispatch_event(ExtEvent::Startup, cx);
                s.flush_now(cx)
            });
            if let Ok(delivered) = delivered {
                delivered.await;
                cx.update(crate::system::start_guard::startup_delivered);
            }
        })
        .detach();
    }

    pub fn game_started(&mut self, key: &str, cx: &mut Context<Self>) {
        self.dispatch_event(ExtEvent::GameStarted { key: key.to_owned() }, cx);
    }

    /// A game ended after `duration_secs`; `recorded`: its session was written (a game that failed to start is not).
    pub fn game_stopped(&mut self, key: &str, duration_secs: u64, recorded: bool, cx: &mut Context<Self>) {
        self.dispatch_event(ExtEvent::GameStopped { key: key.to_owned(), duration_secs }, cx);
        if recorded && duration_secs > 0 {
            self.dispatch_event(ExtEvent::SessionRecorded { key: key.to_owned(), duration_secs }, cx);
        }
    }

    /// `heronite://ext/<id>/<path>?<query>`: delivered to `ext_id` when it is enabled and handles addresses (`[contributes] uri`).
    pub fn open_uri(&mut self, ext_id: &str, path: &str, query: BTreeMap<String, String>, cx: &mut Context<Self>) {
        if self.loading {
            self.pending_uris.push(ExtEvent::Uri { ext_id: ext_id.to_owned(), path: path.to_owned(), query });
            return;
        }
        if !self.installed.iter().any(|e| e.id == ext_id && e.enabled()) {
            log::info!("heronite://ext/{ext_id}: no such extension is enabled");
            return;
        }
        self.dispatch_event(ExtEvent::Uri { ext_id: ext_id.to_owned(), path: path.to_owned(), query }, cx);
    }
}

/// What changed from `old` to `new`, as events.
pub(super) fn library_changes(old: &Library, new: &Library, cause_of: &dyn Fn(&str, &str) -> EventCause) -> Vec<ExtEvent> {
    #[derive(Default)]
    struct Burst {
        keys: BTreeSet<String>,
        changed: BTreeSet<String>,
    }
    let mut bursts: BTreeMap<String, (EventCause, Burst)> = BTreeMap::new();
    let mut note = |cause: EventCause, key: &str, field: &str| {
        let entry = bursts.entry(cause.wire_string()).or_insert_with(|| (cause, Burst::default()));
        entry.1.keys.insert(key.to_owned());
        entry.1.changed.insert(field.to_owned());
    };
    let mut out = Vec::new();
    for g in &new.games {
        let Some(o) = old.get(&g.key) else {
            note(EventCause::User, &g.key, "added");
            continue;
        };
        if o.status_raw != g.status_raw {
            let cause = cause_of(&g.key, "status");
            out.push(ExtEvent::GameStatusChanged {
                key: g.key.clone(),
                from: o.status_raw.clone(),
                to: g.status_raw.clone(),
                cause: cause.clone(),
            });
            note(cause, &g.key, "status");
        }
        if o.favourite != g.favourite {
            note(cause_of(&g.key, "favourite"), &g.key, "favourite");
        }
        if o.title != g.title {
            note(cause_of(&g.key, "title"), &g.key, "title");
        }
        if o.hidden != g.hidden {
            note(cause_of(&g.key, "hidden"), &g.key, "hidden");
        }
        if o.playtime_minutes != g.playtime_minutes || o.last_played != g.last_played {
            note(cause_of(&g.key, "playtime"), &g.key, "playtime");
        }
        match (o.installed, g.installed) {
            (false, true) => out.push(ExtEvent::GameInstalled { key: g.key.clone() }),
            (true, false) => out.push(ExtEvent::GameUninstalled { key: g.key.clone() }),
            _ => {}
        }
    }
    for g in &old.games {
        if new.get(&g.key).is_none() {
            note(EventCause::User, &g.key, "removed");
        }
    }
    for (_, (cause, burst)) in bursts {
        out.push(ExtEvent::GamesChanged { keys: burst.keys.into_iter().collect(), changed: burst.changed.into_iter().collect(), cause });
    }
    out
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring `gpui_kit`'s own `test` macro over `#[test]`.
    use heronite_data::library::Library;
    use heronite_data::sideload::{self, SideloadPlatform, SideloadSpec};
    use heronite_data::DataPaths;
    use heronite_ext::{EventCause, ExtEvent};

    use super::library_changes;

    fn two_games(dir: &std::path::Path) -> DataPaths {
        let paths = DataPaths::at(dir);
        let spec = |name: &str| SideloadSpec {
            app_name: name.into(),
            title: name.into(),
            executable: format!("/opt/{name}/run"),
            platform: SideloadPlatform::Linux,
            art_cover: String::new(),
            art_square: String::new(),
            browser_url: String::new(),
            custom_user_agent: String::new(),
            launch_full_screen: false,
            run_as: None,
            install: false,
            install_folder: String::new(),
            command: String::new(),
        };
        sideload::save_games(&paths, &[spec("Shown"), spec("Secret")]).unwrap();
        paths
    }

    fn hide(paths: &DataPaths, on: bool) {
        heronite_data::config_games::set_hidden(paths, &[("Secret".into(), "Secret".into(), on)]).unwrap();
    }

    fn changes(old: &Library, new: &Library) -> Vec<ExtEvent> {
        library_changes(old, new, &|_, _| EventCause::User)
    }

    #[test]
    fn the_library_with_hidden_games_changes_nothing_when_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let paths = two_games(dir.path());
        hide(&paths, true);
        // "Show hidden games" on and off: the Collection reads the library
        // with and without them; the extensions keep the full one both times.
        let full = Library::load_with(&paths, true).unwrap();
        assert!(full.get("sideload_Secret").is_some_and(|g| g.hidden) && !full.hidden_left_out());
        let shown = Library::load(&paths).unwrap();
        assert!(shown.hidden_left_out() && shown.get("sideload_Secret").is_none());
        assert!(changes(&full, &Library::load_with(&paths, true).unwrap()).is_empty());
    }

    #[test]
    fn hiding_a_game_is_a_change_not_a_removal() {
        let dir = tempfile::tempdir().unwrap();
        let paths = two_games(dir.path());
        let before = Library::load_with(&paths, true).unwrap();
        hide(&paths, true);
        let after = Library::load_with(&paths, true).unwrap();
        let hidden =
            || ExtEvent::GamesChanged { keys: vec!["sideload_Secret".into()], changed: vec!["hidden".into()], cause: EventCause::User };
        assert_eq!(changes(&before, &after), [hidden()]);
        hide(&paths, false);
        assert_eq!(changes(&after, &Library::load_with(&paths, true).unwrap()), [hidden()]);
    }

    #[test]
    fn a_play_time_an_extension_wrote_is_told_as_its_change() {
        let dir = tempfile::tempdir().unwrap();
        let paths = two_games(dir.path());
        let before = Library::load_with(&paths, true).unwrap();
        heronite_data::playtime::set_playtime_minutes(&paths, "Shown", 90.0).unwrap();
        let after = Library::load_with(&paths, true).unwrap();
        let cause = |_: &str, field: &str| if field == "playtime" { EventCause::Ext("migrate".into()) } else { EventCause::User };
        let changed = ExtEvent::GamesChanged {
            keys: vec!["sideload_Shown".into()],
            changed: vec!["playtime".into()],
            cause: EventCause::Ext("migrate".into()),
        };
        assert_eq!(library_changes(&before, &after, &cause), [changed], "the broker does not send it back to the extension that wrote it");
    }
}
