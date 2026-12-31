use std::sync::Arc;
use std::time::Duration;

use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui_kit::prelude::*;
use heronite_launch::LaunchEvent;

use super::CollectionView;
use crate::images::Loaded;

impl CollectionView {
    /// Applies decoded images as they arrive, one notify per burst.
    pub(super) fn spawn_image_pump(mut rx: UnboundedReceiver<Loaded>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let alive = this
                    .update(cx, |this, cx| {
                        for item in batch {
                            this.images.on_loaded(item);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn spawn_launch_events(mut events: UnboundedReceiver<LaunchEvent>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                if this.update(cx, |this, cx| this.on_launch_event(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Background jobs and external edits write the same files: reload when they change.
    pub(super) fn spawn_disk_watch(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Ok(changed) = this.update(cx, |this, cx| {
                // While a bulk or idle metadata pass is writing game-by-game,
                // wait for `HubEvent::DataChanged` at the end instead of
                // triggering a full library reload every 2 seconds.
                let meta_busy =
                    cx.try_global::<crate::dialogs::metadata_update::hub::HubGlobal>().is_some_and(|h| h.0.read(cx).service.is_busy());
                // Nor while a slider or "Hold to compare" shows what is not saved.
                let lib = this.lib.clone().filter(|_| !this.refreshing && !meta_busy && !this.background_in_hand())?;
                this.disk_seen.as_ref().map_or_else(|| lib.changed_on_disk(), |s| s.changed_on_disk()).then_some(lib)
            }) else {
                break;
            };
            let Some(lib) = changed else { continue };
            // A slider of the background writes the same file as the settings
            // the library is built with, but no game depends on it.
            let read = lib.clone();
            let background = cx.background_spawn(async move { read.background_change() }).await;
            let told = this.update(cx, |this, cx| {
                // Something began meanwhile: the next look finds the change again.
                if this.refreshing || this.background_in_hand() || !this.lib.as_ref().is_some_and(|l| Arc::ptr_eq(l, &lib)) {
                    return;
                }
                let Some((seen, settings)) = background.filter(|_| !this.saved_beyond_background()) else {
                    return this.reload(cx);
                };
                this.disk_seen = Some(seen);
                this.background_changed(&settings);
                cx.notify();
            });
            if told.is_err() {
                break;
            }
        })
        .detach();
    }
}
