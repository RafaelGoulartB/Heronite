//! What the pages share in console mode: the title bar, the room under it, and the presses of an open dialog.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use crate::console::kit::{self, u};
use crate::console::{hint, registry, Btn, Hint, Layer, Pad};

/// A whole screen with its title bar (and `tabs` in it); the page adds its [`body`] below.
pub(super) fn screen(title: &str, tabs: Option<Div>) -> Div {
    let bar = div()
        .flex()
        .flex_none()
        .items_center()
        .h(u(76.))
        .px(u(46.))
        .when(tabs.is_some(), |d| d.gap(u(36.)))
        .child(kit::wordmark(title))
        .children(tabs)
        .child(div().flex_1())
        .child(kit::clock());
    div().relative().flex().flex_col().size_full().child(bar)
}

pub(super) fn body() -> Div {
    div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(16.))
}

/// `true` when the page's open dialog took `pad` (B on a dialog that ignores it closes the dialog).
pub(super) fn dialog_pad(
    dialog: &mut Option<AnyView>,
    sub: &mut Option<Subscription>,
    pad: Pad,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(view) = dialog.clone() else { return false };
    let used = registry::hook_for(&view).is_some_and(|h| h.pad(pad, window, cx));
    if !used && pad == Pad::B {
        *dialog = None;
        *sub = None;
    }
    true
}

/// The hints of what is on top: the layer, the dialog, or the page's own list.
pub(super) fn hints(layer: &Layer, dialog: Option<&AnyView>, cx: &App) -> Vec<Hint> {
    if let Some(h) = layer.hints(cx) {
        return h;
    }
    if let Some(view) = dialog {
        return registry::hook_for(view).map(|h| h.hints(cx)).unwrap_or_else(|| vec![hint(Btn::B, tr!("Close"))]);
    }
    vec![hint(Btn::A, tr!("Select"))]
}
