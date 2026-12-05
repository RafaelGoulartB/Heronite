//! The `moveDir` effect: a folder moved between an extension's picked
//! handles on a thread of its own, outside any script turn, so a copy across
//! drives that takes minutes neither hits a handler's time limit nor counts
//! as a failure of the extension. Its progress and result go back to the
//! surface as messages while it is open.
//!
//! Only a turn the user caused may ask for one (`surfaces::gesture_gate`);
//! the host mints the gesture the broker checks
//! (`ExtManager::move_dir_for_user`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_ext::fs_broker::MOVE_CANCELLED;
use heronite_ext::{MovePhase, MoveProgress};
use serde_json::{json, Value};

use super::{ext_display_name, finish_active_job, register_active_job, ActiveExtJob};
use crate::services::extensions::{ActiveSurfaceId, ExtensionsService};

/// What a `moveDir` effect asks for.
pub struct MoveRequest {
    pub move_id: String,
    pub src_handle: String,
    pub src_rel: String,
    pub dest_handle: String,
    pub dest_name: String,
    pub on_progress: Option<String>,
    pub on_done: String,
}

enum MoveEvent {
    Progress(MoveProgress),
    Done(Result<String, String>),
}

/// The message that tells the surface where a move is.
pub fn move_progress_msg(action: &str, move_id: &str, p: &MoveProgress) -> Value {
    let phase = match p.phase {
        MovePhase::Scanning => "scanning",
        MovePhase::Copying => "copying",
        MovePhase::Verifying => "verifying",
        MovePhase::Removing => "removing",
    };
    json!({
        "action": action,
        "moveId": move_id,
        "phase": phase,
        "bytesDone": p.bytes_done,
        "bytesTotal": p.bytes_total,
        "filesDone": p.files_done,
        "filesTotal": p.files_total,
    })
}

/// The message that ends a move: `{ ok: true, rel }` (where it now is in
/// the destination handle) or `{ ok: false, error }`.
pub fn move_done_msg(action: &str, move_id: &str, result: Result<String, String>) -> Value {
    match result {
        Ok(rel) => json!({ "action": action, "moveId": move_id, "ok": true, "rel": rel }),
        Err(error) => json!({ "action": action, "moveId": move_id, "ok": false, "error": error }),
    }
}

/// Starts the move `req` of `ext_id` for the surface `surface_id`. It is
/// cancelled (its partial copy removed) when the extension is turned off or
/// removed before the copy is in place.
pub fn start_move(surface_id: ActiveSurfaceId, ext_id: &str, req: MoveRequest, svc: &Entity<ExtensionsService>, cx: &mut App) {
    let Some(manager) = svc.read(cx).manager().cloned() else {
        let msg = move_done_msg(&req.on_done, &req.move_id, Err("extensions are disabled".into()));
        svc.update(cx, |s, cx| {
            let _ = s.send_surface_event(surface_id, msg, false, cx);
        });
        return;
    };
    let ext_id = ext_id.to_owned();
    let job_id = format!("move:{}", req.move_id);
    register_active_job(ActiveExtJob {
        ext_id: ext_id.clone(),
        ext_name: ext_display_name(&ext_id),
        job_id: job_id.clone(),
        label: req.dest_name.clone(),
    });
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, mut rx) = unbounded();
    {
        let (thread_ext_id, cancel) = (ext_id.clone(), cancel.clone());
        let (src, src_rel, dest, dest_name) = (req.src_handle.clone(), req.src_rel.clone(), req.dest_handle.clone(), req.dest_name.clone());
        // Its own thread: a long copy must not hold one of the executor's.
        let spawned = std::thread::Builder::new().name("ext-move".into()).spawn(move || {
            let progress_tx = tx.clone();
            let mut report = |p: MoveProgress| {
                let _ = progress_tx.unbounded_send(MoveEvent::Progress(p));
            };
            let res = manager.move_dir_for_user(&thread_ext_id, &src, &src_rel, &dest, &dest_name, &cancel, &mut report);
            let _ = tx.unbounded_send(MoveEvent::Done(res.map_err(|e| e.to_string())));
        });
        if let Err(e) = spawned {
            finish_active_job(&ext_id, &job_id);
            let msg = move_done_msg(&req.on_done, &req.move_id, Err(format!("the move could not start: {e}")));
            svc.update(cx, |s, cx| {
                let _ = s.send_surface_event(surface_id, msg, false, cx);
            });
            return;
        }
    }
    let svc = svc.clone();
    cx.spawn(async move |cx| {
        let result = loop {
            let Some(first) = rx.next().await else { break Err("the move stopped unexpectedly".to_owned()) };
            // Only the newest report matters: a slow surface is not sent a backlog.
            let mut event = first;
            while let MoveEvent::Progress(_) = event {
                match rx.try_recv() {
                    Ok(next) => event = next,
                    Err(_) => break,
                }
            }
            match event {
                MoveEvent::Done(res) => break res,
                MoveEvent::Progress(p) => {
                    svc.update(cx, |s, cx| {
                        if !s.installed_ext(&ext_id).is_some_and(|e| e.enabled()) {
                            cancel.store(true, Ordering::Relaxed);
                        }
                        if let (Some(action), Some(_)) = (&req.on_progress, s.surface(surface_id)) {
                            let _ = s.send_surface_event(surface_id, move_progress_msg(action, &req.move_id, &p), false, cx);
                        }
                    });
                }
            }
        };
        if result.as_ref().is_err_and(|e| e.contains(MOVE_CANCELLED)) {
            log::info!("extension {ext_id}: move {} cancelled", req.move_id);
        }
        finish_active_job(&ext_id, &job_id);
        svc.update(cx, |s, cx| {
            if s.surface(surface_id).is_some() {
                let _ = s.send_surface_event(surface_id, move_done_msg(&req.on_done, &req.move_id, result), false, cx);
            }
            cx.emit(crate::services::extensions::ExtensionsEvent::Changed);
            cx.notify();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use heronite_ext::{MovePhase, MoveProgress};

    use super::{move_done_msg, move_progress_msg};

    #[test]
    fn move_messages_carry_progress_and_outcome() {
        let p = MoveProgress { phase: MovePhase::Copying, bytes_done: 10, bytes_total: 40, files_done: 1, files_total: 3 };
        let msg = move_progress_msg("moving", "m1", &p);
        assert_eq!(
            msg,
            serde_json::json!({
                "action": "moving", "moveId": "m1", "phase": "copying",
                "bytesDone": 10, "bytesTotal": 40, "filesDone": 1, "filesTotal": 3,
            })
        );
        assert_eq!(
            move_done_msg("moved", "m1", Ok("Games/A".into())),
            serde_json::json!({ "action": "moved", "moveId": "m1", "ok": true, "rel": "Games/A" })
        );
        let failed = move_done_msg("moved", "m1", Err("destination already exists".into()));
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["error"], "destination already exists");
        assert!(failed.get("rel").is_none());
    }
}
