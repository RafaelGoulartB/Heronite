//! Host events for the extensions: the library loaded and what changed in
//! it since the last load, games started and stopped, settings changed,
//! `heronite://ext/...` addresses. Events are queued on the coalescing bus
//! and delivered off the UI thread a moment later.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use heronite_data::library::Library;
use heronite_ext::{EventCause, ExtEvent};

use super::{ExtensionsService, STARTUP_DELAY};

/// Events of a burst (a batch edit, a reload) go out together.
const FLUSH_SETTLE: Duration = Duration::from_millis(60);

impl ExtensionsService {
    /// Queues `event` for the extensions that listen for it. A `heronite://`
    /// address never carries a user gesture: it may come from any program.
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
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLUSH_SETTLE).await;
            // Cleared before the queue is drained: an event queued while it
            // is delivered gets a flush of its own.
            if this.update(cx, |s, _| s.flush_scheduled = false).is_err() {
                return;
            }
            cx.background_spawn(async move {
                for (id, outcome) in manager.flush_events() {
                    if let Err(e) = outcome {
                        log::info!("extension {id}: event: {e}");
                    }
                }
            })
            .await;
        })
        .detach();
    }

    /// The Collection loaded the library (each reload too). The first load
    /// sends `library.loaded`, and `startup` [`STARTUP_DELAY`] later; the
    /// next ones send what changed since the one before.
    pub fn library_loaded(&mut self, lib: Arc<Library>, cx: &mut Context<Self>) {
        let previous = self.host.set_library(lib.clone());
        if self.manager.is_none() {
            return;
        }
        if !self.library_seen {
            self.library_seen = true;
            self.dispatch_event(ExtEvent::LibraryLoaded, cx);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(STARTUP_DELAY).await;
                this.update(cx, |s, cx| s.dispatch_event(ExtEvent::Startup, cx)).ok();
            })
            .detach();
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

    /// A game started (its process runs).
    pub fn game_started(&mut self, key: &str, cx: &mut Context<Self>) {
        self.dispatch_event(ExtEvent::GameStarted { key: key.to_owned() }, cx);
    }

    /// A game ended after `duration_secs`.
    pub fn game_stopped(&mut self, key: &str, duration_secs: u64, cx: &mut Context<Self>) {
        self.dispatch_event(ExtEvent::GameStopped { key: key.to_owned(), duration_secs }, cx);
        if duration_secs > 0 {
            self.dispatch_event(ExtEvent::SessionRecorded { key: key.to_owned(), duration_secs }, cx);
        }
    }

    /// `heronite://ext/<id>/<path>?<query>`: delivered to `ext_id` when it is
    /// enabled and handles addresses (`[contributes] uri`).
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

/// What changed from `old` to `new`, as events. `cause_of(key, field)`
/// says who changed it: an extension that wrote it a moment ago, else the user.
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
        if o.playtime_minutes != g.playtime_minutes || o.last_played != g.last_played {
            note(EventCause::User, &g.key, "playtime");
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
