//! The column of stops at the left of a console screen with several sections
//! (Settings, a game's settings): ↑ ↓ move along it, A or ▶ go into the one
//! shown, B or ◀ come back.

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::kit::{self, u};
use super::motion;
use super::pointer::{self, Clickable};
use super::Pad;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

pub const WIDTH: f32 = 290.;

/// Where the focus of the screen is, for its stops.
#[derive(Clone, Copy)]
pub struct Focus {
    /// The stop shown.
    pub at: usize,
    /// The content has the focus, not the column.
    pub content: bool,
    pub layer_open: bool,
}

/// Stop `i`: its icon and name (and `count`, when it has something to count),
/// on the focus pill while it is shown and the column has the focus.
pub fn stop(id: impl Into<SharedString>, ic: Icon, label: SharedString, count: usize, i: usize, focus: Focus) -> AnyElement {
    let Focus { at, content, layer_open } = focus;
    let on = i == at;
    let lit = on && !content && !layer_open;
    // A click: back from the content (B), ↑ ↓ to the stop; on the one shown, A.
    let mut pads = if content { vec![Pad::B] } else { Vec::new() };
    pads.extend(pointer::along(at, i, Pad::Up, Pad::Down));
    // The mouse over a stop shows it while the column has the focus.
    let hover = if content { Vec::new() } else { pads.clone() };
    if pads.is_empty() {
        pads.push(Pad::A);
    }
    let rest: Hsla = if on { kit::ink(0.08) } else { transparent_black() };
    let row = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(u(14.))
        .h(u(40.))
        .px(u(16.))
        .rounded(u(12.))
        .when(!layer_open, |d| d.on_hover_pads(hover).on_pads(pads));
    motion::spring(id.into(), row, motion::SOFT, lit, move |d, k| {
        let k = k.clamp(0., 1.);
        let fill = motion::mix(rest, theme::console_focus(), k);
        let ink = motion::mix(theme::text_primary(), theme::console_on_focus(), k);
        d.bg(fill)
            .child(icon(ic, u(20.), ink))
            .child(div().flex_1().min_w_0().truncate().text_size(u(16.)).text_color(ink).child(label.clone()))
            .when(count > 0, |d| {
                let tone = motion::mix(theme::accent(), theme::console_on_focus(), k);
                d.child(div().flex_none().text_size(u(14.)).font_weight(theme::W_BOLD).text_color(tone).child(count.to_string()))
            })
    })
}
