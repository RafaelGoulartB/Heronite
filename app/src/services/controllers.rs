//! Match saved profiles on startup and when a controller reconnects.
//! A single watch on /dev/input stays idle between changes.
use std::path::Path;
use std::time::Duration;

use futures::{
    channel::mpsc,
    future::{select, Either},
    StreamExt,
};
use gpui_kit::{App, AppContext};
use heronite_data::AppPaths;
use notify::{EventKind, RecursiveMode, Watcher};

pub fn start(app: AppPaths, cx: &mut App) {
    if cfg!(debug_assertions) && crate::env::flag("HERONITE_DEBUG_INPUT") {
        return;
    }
    let (mut tx, mut rx) = mpsc::channel(1);
    let Ok(mut watcher) = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| matches!(event.kind, EventKind::Create(_) | EventKind::Remove(_))) {
            let _ = tx.try_send(());
        }
    }) else {
        return;
    };
    if let Err(e) = watcher.watch(Path::new("/dev/input"), RecursiveMode::NonRecursive) {
        log::debug!("Controller watch: {e}");
    }
    cx.spawn(async move |cx| {
        let _watcher = watcher;
        // InputPlumber lists a controller about five seconds after its nodes
        // appear: one more pass when they settle.
        let mut settled = false;
        loop {
            let paths = app.clone();
            cx.background_spawn(async move {
                if let Err(e) = heronite_input::refresh(&paths) {
                    log::warn!("Controller profiles: {e}");
                }
            })
            .await;
            let event = if settled {
                rx.next().await
            } else {
                match select(rx.next(), cx.background_executor().timer(Duration::from_secs(7))).await {
                    Either::Left((event, _)) => event,
                    Either::Right(_) => {
                        settled = true;
                        continue;
                    }
                }
            };
            if event.is_none() {
                break;
            }
            settled = false;
            // The daemon publishes sources and virtual pads separately.
            cx.background_executor().timer(Duration::from_millis(650)).await;
            while rx.try_recv().is_ok() {}
        }
    })
    .detach();
}
