use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use crate::icons::Icon;
use crate::theme;
use crate::ui::colour_picker::ColourPicker;
use crate::ui::{icon, tooltip};

/// The swatches under a list row. `on_pick` gets `None` for the default colour.
pub(super) fn strip<T: 'static>(
    id: &str,
    default_fill: Rgba,
    current: Option<String>,
    custom_open: bool,
    cx: &mut Context<T>,
    on_pick: impl Fn(&mut T, Option<String>, &mut Window, &mut Context<T>) + Clone + 'static,
    on_custom: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> Div {
    let swatch = |id: String, fill: Rgba, colour: Option<String>, on: bool| {
        let on_pick = on_pick.clone();
        div()
            .id(id)
            .flex_none()
            .size(px(20.))
            .rounded_full()
            .bg(fill)
            .cursor_pointer()
            .when(on, |d| d.border_2().border_color(theme::text_bright()))
            .when(!on, |d| d.border_1().border_color(theme::ink_a(0.18)))
            .on_click(cx.listener(move |this, _, w, cx| on_pick(this, colour.clone(), w, cx)))
    };
    let own_fill =
        current.as_deref().filter(|cur| !theme::GROUP_COLOURS.iter().any(|p| p.eq_ignore_ascii_case(cur))).and_then(theme::parse_hex);
    let custom_btn = div()
        .id(format!("{id}-custom"))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded_full()
        .bg(own_fill.map(Hsla::from).unwrap_or_else(|| theme::ink_a(if custom_open { 0.16 } else { 0.1 })))
        .cursor_pointer()
        .when(own_fill.is_some(), |d| d.border_2().border_color(theme::text_bright()))
        .when(own_fill.is_none() && custom_open, |d| d.border_2().border_color(theme::accent()))
        .when(own_fill.is_none() && !custom_open, |d| d.border_1().border_color(theme::ink_a(0.18)))
        .when(own_fill.is_none(), |d| d.hover(|s| s.bg(theme::ink_a(0.16))).child(icon(Icon::Palette, px(12.), theme::text_primary())))
        .tooltip(tooltip(tr!("Your own colour")))
        .on_click(cx.listener(move |this, _, w, cx| on_custom(this, w, cx)));

    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .pl(px(34.))
        .pb(px(4.))
        .child(swatch(format!("{id}-default"), default_fill, None, current.is_none()).tooltip(tooltip(tr!("Default colour"))))
        .children(theme::GROUP_COLOURS.iter().enumerate().map(|(k, c)| {
            let fill = theme::parse_hex(c).unwrap_or_else(theme::accent);
            let on = current.as_deref().is_some_and(|cur| cur.eq_ignore_ascii_case(c));
            swatch(format!("{id}-{k}"), fill, Some((*c).to_owned()), on)
        }))
        .child(div().w(px(1.)).h(px(16.)).mx(px(2.)).bg(theme::ink_a(0.12)))
        .child(custom_btn)
}

/// The strip's panel, whose place [`reveal`] reads from `bounds`.
pub(super) fn panel(bounds: Rc<Cell<Bounds<Pixels>>>, strip: Div) -> Div {
    let probe = canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full();
    div().relative().flex().flex_col().gap(px(4.)).child(probe).child(strip)
}

pub(super) fn picker_row(picker: &Entity<ColourPicker>, actions: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap(px(10.))
        .pl(px(34.))
        .pt(px(4.))
        .pb(px(6.))
        .child(div().flex_1().min_w(px(220.)).max_w(px(300.)).child(picker.clone()))
        .child(actions)
}

/// Scrolls the panel into view and clears `pending`, once both are laid out. True when the view must draw again.
pub(super) fn reveal(scroll: &ScrollHandle, panel: Bounds<Pixels>, pending: &mut bool) -> bool {
    let vp = scroll.bounds();
    if vp.size.height <= px(0.) || panel.size.height <= px(0.) {
        return true;
    }
    *pending = false;
    let pad = px(8.);
    let at = scroll.offset();
    let next_y = if panel.bottom() + pad > vp.bottom() {
        at.y - (panel.bottom() + pad - vp.bottom())
    } else if panel.top() - pad < vp.top() {
        at.y + (vp.top() - (panel.top() - pad))
    } else {
        return false;
    };
    scroll.set_offset(point(at.x, next_y.min(px(0.))));
    true
}
