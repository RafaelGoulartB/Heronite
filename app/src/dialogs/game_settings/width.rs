//! The drawer's width: its left border drags it, a double click gives back the
//! default. Kept for the next time.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ui_state;

use super::GameSettingsDialog;
use crate::theme;
use crate::ui::NoDragView;

const BASE_W: f32 = 820.;
const MIN_W: f32 = 520.;
/// The drawer's distance from the window's edge.
const INSET: f32 = 10.;
const HANDLE_W: f32 = 10.;
/// A drag ending this close to the default width snaps back to it.
const SNAP_W: f32 = 6.;

/// Marker for the drag of the drawer's border.
struct WidthDrag;

/// `wanted` (`None`: the default) in a window `vw` wide.
fn width_in(vw: f32, wanted: Option<f32>) -> f32 {
    let max = vw * 0.96;
    wanted.unwrap_or(BASE_W).max(MIN_W).min(max)
}

fn window_width(window: &Window) -> f32 {
    f32::from(crate::ui::content_size(window).width)
}

impl GameSettingsDialog {
    pub(super) fn drawer_width(&self, window: &Window) -> f32 {
        width_in(window_width(window), self.width)
    }

    fn end_resize(&mut self, cx: &mut Context<Self>) {
        if self.resizing.take().is_some() {
            self.save_width(cx);
        }
    }

    fn save_width(&self, cx: &mut Context<Self>) {
        let (paths, width) = (self.ctx.app.clone(), self.width);
        cx.background_spawn(async move {
            if let Err(e) = ui_state::set_game_settings_width(&paths, width) {
                log::warn!("Could not save the width of the game settings: {e}");
            }
        })
        .detach();
        cx.notify();
    }

    /// The border the mouse drags, with a grip under the pointer.
    pub(super) fn width_handle(&self, cx: &mut Context<Self>) -> AnyElement {
        let dragging = self.resizing.is_some();
        let grip = div()
            .w(px(4.))
            .h(px(56.))
            .rounded_full()
            .bg(theme::accent())
            .when(!dragging, |d| d.opacity(0.).group_hover("gs-width", |s| s.opacity(1.)));
        div()
            .id("gs-width")
            .group("gs-width")
            .absolute()
            .left_0()
            .top(px(theme::R_DRAWER))
            .bottom(px(theme::R_DRAWER))
            .w(px(HANDLE_W))
            .flex()
            .items_center()
            .pl(px(2.))
            .cursor_col_resize()
            .block_mouse_except_scroll()
            .child(grip)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        this.resizing = None;
                        this.width = None;
                        return this.save_width(cx);
                    }
                    let edge = window_width(window) - INSET - this.drawer_width(window);
                    this.resizing = Some(f32::from(ev.position.x) - edge);
                    cx.notify();
                }),
            )
            .on_drag(WidthDrag, |_, _, _, cx| cx.new(|_| NoDragView))
            .on_drag_move::<WidthDrag>(cx.listener(|this, ev: &DragMoveEvent<WidthDrag>, window, cx| {
                let Some(grab) = this.resizing else { return };
                let vw = window_width(window);
                let w = width_in(vw, Some(vw - INSET - (f32::from(ev.event.position.x) - grab)));
                this.width = ((w - width_in(vw, None)).abs() >= SNAP_W).then_some(w);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_resize(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_resize(cx)))
            .into_any_element()
    }
}
