use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use heronite_data::library::Library;
use heronite_ext::supervisor::InvokeOptions;
use heronite_ext::{ExtEvent, ExtManager, Manifest};

use super::super::addon_updates::{CHECK_EVERY, RETRY};
use super::{data, launch, ExtAppAction, ExtensionsEvent, ExtensionsService};

/// The lists are read this long after the service starts (the first frames and the library come first).
const LISTS_FIRST_DELAY: Duration = Duration::from_secs(45);
/// With no window the library is read for the extensions this long after the start.
const LIBRARY_WAIT: Duration = Duration::from_secs(15);

impl ExtensionsService {
    /// Reads the lists from the network soon and every 12 hours, and the library for the extensions when no window has done it by then (the tray, a launch from outside).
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
                // The first connection can fail on desktop startup. Check
                // just the missed lists for updates and revocations.
                cx.background_executor().timer(RETRY).await;
                if this.update(cx, |s, cx| s.retry_failed_lists(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(CHECK_EVERY - RETRY).await;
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

    /// What is installed changed: tells the parts of the app that read it without the service (the launch hook) and names the games of the store extensions.
    pub(super) fn installed_changed(&mut self, cx: &mut Context<Self>) {
        launch::set_state(self.manager.clone(), &self.installed);
        // An extension that reads the hidden games came: the library it has
        // left them out (see `library_loaded`).
        if let Some(lib) = self.host.loaded().filter(|l| l.hidden_left_out()) {
            if self.manager.as_ref().is_some_and(|m| m.any_reads_hidden()) {
                self.library_loaded(lib, cx);
            }
        }
        super::store_download::set_manager(self.manager.clone());
        // Its thread reads the whole overlay file: only once a store extension runs.
        let stores = self.manager.as_ref().is_some_and(|m| any_store(data::registered_ids(m).iter().filter_map(|id| m.manifest(id))));
        if stores {
            super::store_covers::started(&self.host);
        }
        let labels = store_labels(self.installed.iter().filter_map(|e| e.manifest.as_deref()));
        // The library shows the names it was built with: it is read again for the new ones.
        if heronite_data::library::set_ext_store_labels(&labels) {
            cx.emit(ExtensionsEvent::Action(ExtAppAction::ReloadLibrary));
        }
        self.downloads_follow(cx);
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

/// Whether one of `manifests` is a store extension's (`[library]`).
fn any_store(mut manifests: impl Iterator<Item = Manifest>) -> bool {
    manifests.any(|m| m.library.is_some())
}

/// `(store, name)` of the store extensions among `manifests` (`[library]`).
pub(super) fn store_labels<'a>(manifests: impl Iterator<Item = &'a Manifest>) -> Vec<(String, String)> {
    manifests.filter_map(|m| m.library.as_ref().map(|l| (l.store.clone(), l.name.clone()))).collect()
}

/// Gives an extension registered after the app started what it missed: `library.loaded` when the library was handed over, `startup` when it went out.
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

    use super::{any_store, missed};

    fn manifest(extra: &str) -> Manifest {
        heronite_ext::manifest::parse(&format!(
            "api = 1\nid = \"shop\"\nname = \"Shop\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n{extra}"
        ))
        .unwrap()
    }

    #[test]
    fn the_store_covers_wait_for_a_store_extension() {
        let tool = manifest("");
        let store = manifest("\n[permissions.library]\nstore = true\n\n[library]\nstore = \"shop\"\nname = \"Shop\"\n");
        assert!(!any_store(std::iter::empty()));
        assert!(!any_store([tool.clone()].into_iter()));
        assert!(any_store([tool, store].into_iter()));
    }

    #[test]
    fn a_late_extension_hears_what_already_went_out() {
        assert!(missed(false, false).is_empty());
        assert_eq!(missed(true, false), [ExtEvent::LibraryLoaded]);
        assert_eq!(missed(true, true), [ExtEvent::LibraryLoaded, ExtEvent::Startup]);
    }
}
