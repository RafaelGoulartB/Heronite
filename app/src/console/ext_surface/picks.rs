//! Folder and file pickers an extension's effects ask for while a console
//! surface is open. The system's file chooser cannot be driven with a
//! controller, so the request waits here until the surface opens the
//! console's own browser (see `ExtSurfaceView`).

use gpui_kit::*;

use crate::services::extensions::{ActiveSurfaceId, ExtensionsEvent, ExtensionsService};

/// A picker an effect asked for.
pub(super) struct PickRequest {
    pub surface_id: ActiveSurfaceId,
    pub pick_id: String,
    pub directory: bool,
    /// The extensions a file may have (empty: any).
    pub filters: Vec<String>,
    pub on_result: String,
}

#[derive(Default)]
struct Queue(Vec<PickRequest>);

impl Global for Queue {}

/// Asks the console surface `surface_id` of `ext_id` to pick a folder or a
/// file (of `filters`): what it picks is granted to the extension and sent
/// back to `on_result`.
pub fn request_pick(
    surface_id: ActiveSurfaceId,
    _ext_id: String,
    pick_id: String,
    directory: bool,
    filters: Vec<String>,
    on_result: String,
    svc: Entity<ExtensionsService>,
    cx: &mut App,
) {
    cx.default_global::<Queue>().0.push(PickRequest { surface_id, pick_id, directory, filters, on_result });
    // Wakes the surface, which takes the request in its next `Changed`.
    svc.update(cx, |_, cx| cx.emit(ExtensionsEvent::Changed));
}

/// The requests waiting for `surface_id`.
pub(super) fn take(surface_id: ActiveSurfaceId, cx: &mut App) -> Vec<PickRequest> {
    let Some(queue) = cx.try_global::<Queue>() else { return Vec::new() };
    if queue.0.iter().all(|r| r.surface_id != surface_id) {
        return Vec::new();
    }
    let all = std::mem::take(&mut cx.global_mut::<Queue>().0);
    let (mine, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|r| r.surface_id == surface_id);
    cx.global_mut::<Queue>().0 = rest;
    mine
}
