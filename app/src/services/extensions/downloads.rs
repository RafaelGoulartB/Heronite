//! The download queue for the extensions that observe it
//! (`[permissions.downloads]`): a copy `downloads.list` reads on the broker's
//! threads, `downloads.changed`, and the pause of an extension that stops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

use gpui_kit::*;
use heronite_ext::downloads::DownloadQueue;
use heronite_ext::supervisor::ExtStatus;
use heronite_ext::ExtEvent;

use super::{data, extensions_started, ExtensionsService};

/// Some registered extension may observe the queue: until then the
/// Downloads service builds nothing for them.
static WATCHED: AtomicBool = AtomicBool::new(false);

/// The queue as the Downloads service handed it last (every game, with its
/// title; the broker makes what each extension is told).
static QUEUE: RwLock<Option<DownloadQueue>> = RwLock::new(None);

/// Whether an extension may observe the download queue now.
pub fn downloads_watched() -> bool {
    WATCHED.load(Ordering::Relaxed)
}

/// The Downloads service's queue now; `tell`: it is worth a `downloads.changed`.
///
/// The event goes out once the current update ends: the Downloads service
/// changes its queue from inside this service's updates too
/// (`downloads.pause`, an extension that stops), and updating this service
/// again from there would panic.
pub fn downloads_changed(cx: &mut App, queue: DownloadQueue, tell: bool) {
    let event = tell.then(|| ExtEvent::DownloadsChanged(queue.change()));
    *QUEUE.write().unwrap_or_else(|e| e.into_inner()) = Some(queue);
    if let Some(event) = event {
        cx.defer(move |cx| {
            if let Some(service) = extensions_started(cx) {
                service.update(cx, |s, cx| s.dispatch_event(event, cx));
            }
        });
    }
}

/// What `downloads.list` reads (an idle, empty queue before the Downloads
/// service handed one over).
pub(super) fn queue_now() -> DownloadQueue {
    QUEUE.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

impl ExtensionsService {
    /// What runs changed: whether some extension may observe the queue now,
    /// with the queue as it is when one starts to, and a pause whose
    /// extension stopped undone.
    pub(super) fn downloads_follow(&mut self, cx: &mut Context<Self>) {
        let watched = self
            .manager
            .as_ref()
            .is_some_and(|m| data::registered_ids(m).iter().any(|id| m.manifest(id).is_some_and(|mf| mf.permissions.downloads.observe)));
        let was = WATCHED.swap(watched, Ordering::Relaxed);
        if !watched {
            *QUEUE.write().unwrap_or_else(|e| e.into_inner()) = None;
        } else if !was {
            if let Some(downloads) = crate::services::try_downloads(cx) {
                let queue = downloads.read(cx).ext_queue();
                *QUEUE.write().unwrap_or_else(|e| e.into_inner()) = Some(queue);
            }
        }
        self.release_downloads_if_stopped(cx);
    }

    /// The extension that paused the queue is no longer registered, or the
    /// circuit breaker stopped it: the queue resumes.
    pub(super) fn release_downloads_if_stopped(&mut self, cx: &mut Context<Self>) {
        let Some(downloads) = crate::services::try_downloads(cx) else { return };
        let Some(by) = downloads.read(cx).paused_by_extension().map(str::to_owned) else { return };
        let runs = self.manager.as_ref().is_some_and(|m| {
            m.supervisor().is_registered(&by) && !m.supervisor().stats(&by).is_some_and(|s| matches!(s.status, ExtStatus::Stopped { .. }))
        });
        if !runs {
            self.release_downloads(&by, cx);
        }
    }

    /// Extension `id` stops (turned off, removed, revoked): a pause of its
    /// own ends with it.
    pub(super) fn release_downloads(&self, id: &str, cx: &mut Context<Self>) {
        let Some(downloads) = crate::services::try_downloads(cx) else { return };
        let name = self.ext_name(id).to_owned();
        downloads.update(cx, |d, cx| d.extension_gone(id, &name, cx));
    }

    /// `downloads.pause` (checked by the broker).
    pub(super) fn pause_downloads(&self, ext_id: &str, cx: &mut Context<Self>) {
        let Some(downloads) = crate::services::try_downloads(cx) else { return };
        let name = self.ext_name(ext_id).to_owned();
        downloads.update(cx, |d, cx| d.pause_for_extension(ext_id, &name, cx));
    }

    /// `downloads.resume` (checked by the broker).
    pub(super) fn resume_downloads(&self, ext_id: &str, cx: &mut Context<Self>) {
        let Some(downloads) = crate::services::try_downloads(cx) else { return };
        let name = self.ext_name(ext_id).to_owned();
        downloads.update(cx, |d, cx| d.resume_for_extension(ext_id, &name, cx));
    }
}
