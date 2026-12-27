use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::CollectionView;

const WHEEL_PX_PER_LINE: f32 = 100. / 3.;

#[derive(Default)]
pub(super) struct WheelScroll {
    pending: f32,
    ticking: bool,
    last: Option<Instant>,
}

impl CollectionView {
    /// GPUI accounts for trailing padding on reveal and on drag, but
    /// excludes it from max_offset_for_scrollbar. When the list fits the
    /// viewport the reported maximum is clamped, so use the last row.
    pub(super) fn list_scroll_max(&self) -> Pixels {
        let max = self.list_state.max_offset_for_scrollbar().y;
        let extra = self.grid_bar_overlap();
        if extra <= px(0.) || max > px(0.) {
            return max + extra;
        }
        let Some(last) = self.list_state.item_count().checked_sub(1).and_then(|ix| self.list_state.bounds_for_item(ix)) else {
            return px(0.);
        };
        let end = last.bottom() - self.list_state.scroll_px_offset_for_scrollbar().y;
        (end + extra - self.list_state.viewport_bounds().bottom()).max(px(0.))
    }

    /// Mouse wheel over the list.
    fn on_wheel(&mut self, delta: ScrollDelta, shift: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.ui.mode == super::CollectionMode::List {
            let (x, y) = match delta {
                ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
                ScrollDelta::Lines(l) => (l.x * WHEEL_PX_PER_LINE, l.y * WHEEL_PX_PER_LINE),
            };
            if shift || x.abs() > y.abs() {
                self.scroll_columns(if x.abs() > y.abs() { -x } else { -y }, cx);
                return;
            }
        }
        match delta {
            ScrollDelta::Pixels(p) => {
                self.list_state.scroll_by(-p.y);
                cx.notify();
            }
            ScrollDelta::Lines(l) => {
                self.wheel.pending += -l.y * WHEEL_PX_PER_LINE;
                if !self.wheel.ticking {
                    self.wheel.ticking = true;
                    self.wheel.last = Some(Instant::now());
                    cx.on_next_frame(window, |this, window, cx| this.tick_wheel(window, cx));
                }
            }
        }
    }

    fn tick_wheel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = self.wheel.last.map_or(0.016, |l| now.duration_since(l).as_secs_f32()).clamp(0.001, 0.05);
        self.wheel.last = Some(now);
        // Exponential ease-out (time constant 40ms): ~95% done in 120ms.
        let k = 1. - (-dt / 0.04).exp();
        let mut step = self.wheel.pending * k;
        if self.wheel.pending.abs() < 1. {
            step = self.wheel.pending;
        }
        self.wheel.pending -= step;
        // Stop at the edges instead of accumulating pending distance.
        let before = self.list_state.scroll_px_offset_for_scrollbar().y;
        self.list_state.scroll_by(px(step));
        let max = self.list_scroll_max();
        if (step < 0. && f32::from(before) >= 0.) || (step > 0. && f32::from(-before) >= f32::from(max)) {
            self.wheel.pending = 0.;
        }
        cx.notify();
        if self.wheel.pending != 0. {
            cx.on_next_frame(window, |this, window, cx| this.tick_wheel(window, cx));
        } else {
            self.wheel.ticking = false;
        }
    }

    pub(super) fn wheel_layer(&self, cx: &mut Context<Self>) -> Canvas<Hitbox> {
        let weak_wheel = cx.entity().downgrade();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |ev: &ScrollWheelEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && hitbox.is_hovered(window) {
                        cx.stop_propagation();
                        let delta = ev.delta;
                        weak_wheel.update(cx, |this, cx| this.on_wheel(delta, ev.modifiers.shift, window, cx)).ok();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}
