//! What keeps the service useful with no window and for what is installed
//! mid-session: the lists read now and then, the library read for the
//! extensions when no window loads it, what an extension enabled or installed
//! after startup missed, and what the rest of the app reads of what is
//! installed (the launch hook's state, the names of the store extensions).

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use heronite_data::library::Library;
use heronite_ext::supervisor::InvokeOptions;
use heronite_ext::{ExtEvent, ExtManager, Manifest};

use super::{launch, ExtAppAction, ExtensionsEvent, ExtensionsService};

/// The lists are read this long after the service starts (the first frames
/// and the library come first).
const LISTS_FIRST_DELAY: Duration = Duration::from_secs(45);
/// How often the lists are read after that (their revocations are the kill switch).
const LISTS_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
/// With no window the library is read for the extensions this long after the start.
const LIBRARY_WAIT: Duration = Duration::from_secs(15);

impl ExtensionsService {
    /// Reads the lists from the network soon and every 12 hours, and the
    /// library for the extensions when no window has done it by then (the
    /// tray, a launch from outside). Once.
    pub(super) fn start_background(&mut self, cx: &mut Context<Self>) {
        if self.background || self.manager.is_none() {
            return;
        }
        self.background = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LISTS_FIRST_DELAY).await;
            loop {
                if this.update(cx, |s, cx| s.fetch_lists(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(LISTS_EVERY).await;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LIBRARY_WAIT).await;
            let Ok(paths) = this.update(cx, |s, _| (!s.library_seen).then(|| s.data_paths.clone())) else { return };
            let Some(paths) = paths else { return };
            let loaded = cx.background_spawn(async move { Library::load(&paths) }).await;
            this.update(cx, |s, cx| match loaded {
                // A window that loaded it meanwhile has already told the extensions.
                Ok(lib) if !s.library_seen => s.library_loaded(Arc::new(lib), cx),
                Ok(_) => {}
                Err(e) => log::warn!("extensions: the library could not be read: {e:#}"),
            })
            .ok();
        })
        .detach();
    }

    /// What is installed changed: tells the parts of the app that read it
    /// without the service (the launch hook) and names the games of the
    /// store extensions.
    pub(super) fn installed_changed(&mut self, cx: &mut Context<Self>) {
        launch::set_state(self.manager.clone(), &self.installed);
        let labels = store_labels(self.installed.iter().filter_map(|e| e.manifest.as_deref()));
        // The library shows the names it was built with: it is read again for the new ones.
        if heronite_data::library::set_ext_store_labels(&labels) {
            cx.emit(ExtensionsEvent::Action(ExtAppAction::ReloadLibrary));
        }
    }

    /// Delivers the queued events now; the task ends when they are delivered.
    pub(super) fn flush_now(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some(manager) = self.manager.clone() else { return Task::ready(()) };
        let deliver = self.deliver.clone();
        cx.background_spawn(async move { deliver_queued(&manager, &deliver) })
    }
}

/// Delivers what is queued, one flush at a time.
pub(super) fn deliver_queued(manager: &ExtManager, deliver: &std::sync::Mutex<()>) {
    let _one_at_a_time = deliver.lock().unwrap_or_else(|e| e.into_inner());
    for (id, outcome) in manager.flush_events() {
        if let Err(e) = outcome {
            log::info!("extension {id}: event: {e}");
        }
    }
}

/// `(store, name)` of the store extensions among `manifests` (`[library]`).
pub(super) fn store_labels<'a>(manifests: impl Iterator<Item = &'a Manifest>) -> Vec<(String, String)> {
    manifests.filter_map(|m| m.library.as_ref().map(|l| (l.store.clone(), l.name.clone()))).collect()
}

/// Gives an extension registered after the app started what it missed:
/// `library.loaded` when the library was handed over, `startup` when it went
/// out. Blocking: a worker thread's.
pub(super) fn catch_up(manager: &ExtManager, manifest: &Manifest, library_seen: bool, startup_sent: bool) {
    for event in missed(library_seen, startup_sent) {
        if !event.should_deliver_to(manifest) {
            continue;
        }
        if let Err(e) = manager.supervisor().event(&manifest.id, event.name(), event.payload(), InvokeOptions::event()) {
            log::info!("extension {}: {}: {e}", manifest.id, event.name());
        }
    }
}

/// The events an extension that registers now has not heard.
fn missed(library_seen: bool, startup_sent: bool) -> Vec<ExtEvent> {
    let mut out = Vec::new();
    if library_seen {
        out.push(ExtEvent::LibraryLoaded);
    }
    if startup_sent {
        out.push(ExtEvent::Startup);
    }
    out
}

#[cfg(test)]
mod tests {
    use heronite_ext::{ExtEvent, Manifest};

    use super::{missed, store_labels};

    fn manifest(extra: &str) -> Manifest {
        heronite_ext::manifest::parse(&format!(
            "api = 1\nid = \"shop\"\nname = \"Shop\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n{extra}"
        ))
        .unwrap()
    }

    #[test]
    fn a_late_extension_hears_what_already_went_out() {
        assert!(missed(false, false).is_empty());
        assert_eq!(missed(true, false), [ExtEvent::LibraryLoaded]);
        assert_eq!(missed(true, true), [ExtEvent::LibraryLoaded, ExtEvent::Startup]);
    }

    #[test]
    fn only_store_extensions_name_a_library() {
        let plain = manifest("");
        let store = manifest("[permissions.library]\nstore = true\n\n[library]\nstore = \"itch\"\nname = \"itch.io\"\n");
        let labels = store_labels([&plain, &store].into_iter());
        assert_eq!(labels, [("itch".to_owned(), "itch.io".to_owned())]);
    }
}
