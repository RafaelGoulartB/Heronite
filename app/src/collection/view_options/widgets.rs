//! The menu's rows and controls.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Dropdown, Held};
use crate::collection::CollectionView;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{seg_item, seg_track};
use crate::ui::dropdown::{menu_item, menu_panel, press_catcher};
use crate::ui::icon;

/// Height of a button with a list.
const BUTTON_H: f32 = 30.;

/// The rows out of the way of a control in hand (about 150ms).
pub(super) const FADE: SpringConfig = SpringConfig::new(900., 60., 1.);

pub(super) type Pick = Rc<dyn Fn(&mut CollectionView, &mut Window, &mut Context<CollectionView>)>;

/// `el` fading out while `hidden`.
pub(super) fn faded(id: impl Into<ElementId>, hidden: bool, el: Div) -> AnyElement {
    if !theme::animations() {
        return el.when(hidden, |d| d.opacity(0.)).into_any_element();
    }
    el.with_spring(id, SpringAnimation::new(FADE).to(hidden).with_epsilon(0.004), |d, phase| d.opacity(1. - phase.0.clamp(0., 1.)))
        .into_any_element()
}

/// The name of a control as wide as the menu, over it, with `right` at its end.
pub(super) fn over(text: &'static str, right: Option<String>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .mb(px(-3.))
        .text_size(px(14.5))
        .line_height(px(20.))
        .text_color(theme::text_primary())
        .child(text)
        .children(right.map(|r| div().text_size(px(12.5)).text_color(theme::text_muted()).child(r)))
}

/// A label on the left, its control on the right.
pub(super) fn option_row(label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .flex()
        // A long name in some language: its control goes under it.
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(px(10.))
        .gap_y(px(4.))
        .min_h(px(30.))
        .text_size(px(14.5))
        .text_color(theme::text_primary())
        .child(div().min_w_0().child(label.into()))
        .child(control)
}

pub(super) fn note(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_muted()).child(text.into())
}

/// A small segmented control; `pick` runs with the value clicked.
pub(super) fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    items: &[(T, &'static str)],
    current: impl Into<Option<T>>,
    full: bool,
    cx: &mut Context<CollectionView>,
    pick: impl Fn(&mut CollectionView, T, &mut Context<CollectionView>) + 'static,
) -> Div {
    let current = current.into();
    let pick = Rc::new(pick);
    let buttons = items.iter().enumerate().map(|(i, (value, label))| {
        let (value, on) = (*value, Some(*value) == current);
        let pick = pick.clone();
        // Beside its name each choice is as wide as its text.
        seg_item((id, i), on)
            .when(!full, |d| d.flex_none())
            .text_size(px(12.5))
            .child(*label)
            .on_click(cx.listener(move |this, _, _, cx| pick(this, value, cx)))
    });
    let buttons: Vec<_> = buttons.collect();
    div()
        .flex()
        .flex_none()
        .when(full, |d| d.w_full())
        .child(seg_track(SharedString::from(format!("{id}-track")), 30.).when(full, |d| d.w_full()).children(buttons))
}

/// A rounded chip, filled with the accent while `on`.
pub(super) fn chip(on: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h(px(28.))
        .px(px(10.))
        .rounded_full()
        .border_1()
        .text_size(px(12.5))
        .whitespace_nowrap()
        .border_color(if on { theme::accent_tint_border() } else { theme::ink_a(0.14) })
        .when(on, |d| d.bg(theme::accent_tint()).text_color(theme::text_bright()))
        .when(!on, |d| d.text_color(theme::text_muted()).hover(|s| s.text_color(theme::text_bright())))
}

/// A [`chip`] that switches something, as the pills of the filters.
pub(super) fn switch_chip(on: bool) -> Div {
    chip(on).when(!on, |d| d.bg(theme::button_fill()).border_color(theme::button_border()).text_color(theme::text_primary()))
}

/// A tile of a choice shown by a picture.
pub(super) fn tile(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_1()
        .min_w_0()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .p(px(7.))
        .rounded(px(theme::R_ITEM))
        .border_1()
        .border_color(if on { theme::accent().into() } else { theme::card_border() })
        .bg(if on { theme::accent_tint() } else { theme::card_fill() })
        .when(!on, |d| d.cursor_pointer().hover(|s| s.bg(theme::button_fill())))
        .text_size(px(12.5))
        .text_color(if on { theme::text_bright() } else { theme::text_muted().into() })
}

/// A colour to pick, or `ic` on a faint fill; ringed while `on`.
pub(super) fn dot(id: impl Into<ElementId>, colour: Option<(u8, u8, u8)>, ic: Option<Icon>, on: bool) -> Stateful<Div> {
    let ink = colour.is_none_or(heronite_data::appearance::is_light_colour);
    let inner = div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded_full()
        .border_1()
        .border_color(theme::ink_a(0.2))
        .bg(colour.map_or(theme::ink_a(0.08), |(r, g, b)| theme::rgb_a(r, g, b, 1.).into()))
        .children(ic.map(|ic| {
            let c: Hsla = match (colour.is_some(), ink) {
                (false, _) => theme::text_muted().into(),
                (true, true) => theme::black_a(0.7),
                (true, false) => theme::white_a(0.9),
            };
            icon(ic, px(13.), c)
        }));
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded_full()
        .border_2()
        .border_color(if on { theme::accent().into() } else { transparent_black() })
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.08)))
        .child(inner)
}

pub(super) fn dot_divider() -> Div {
    div().w(px(1.)).h(px(18.)).mx(px(4.)).bg(theme::ink_a(0.14))
}

/// A link of the menu, with its icon.
pub(super) fn link(id: &'static str, glyph: Icon, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h(px(26.))
        .px(px(7.))
        .rounded(px(8.))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child(icon(glyph, px(14.), theme::text_muted()))
        .child(label.into())
}

impl CollectionView {
    /// A row of the menu. While a control is in hand the other rows fade out
    /// and its own stays, on a surface of its own (`held`: the control the
    /// row has).
    pub(super) fn look_row(&self, id: impl Into<SharedString>, held: Option<Held>, el: impl IntoElement) -> AnyElement {
        let id: SharedString = id.into();
        let now = self.view_look.held;
        let surface = held.map(|h| {
            let d = div()
                .absolute()
                .top(px(-6.))
                .bottom(px(-6.))
                .left(px(-10.))
                .right(px(-10.))
                .rounded(px(theme::R_MENU))
                .border_1()
                .border_color(theme::ink_a(0.12))
                // Nothing blurs what is behind it: it hides it.
                .bg(Hsla { a: 1., ..theme::glass_fill_solid() });
            faded(SharedString::from(format!("{id}-surface")), now != Some(h), d)
        });
        let row = div().relative().children(surface).child(div().relative().child(el));
        faded(SharedString::from(format!("{id}-row")), now.is_some() && now != held, row)
    }

    /// The value picked in one of the menu's lists; a click opens the list.
    pub(super) fn look_select(
        &mut self,
        which: Dropdown,
        button: Stateful<Div>,
        items: Vec<(SharedString, bool, Pick)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.view_look.dropdown == Some(which);
        // The reset is an icon, without a frame of its own.
        let button = button.when(open && which != Dropdown::Reset, |b| b.border_color(theme::input_border_focus()));
        let button = button.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
            this.view_look.dropdown = Some(which);
            cx.notify();
        }));
        let menu = open.then(|| {
            let mut menu = menu_panel(150.);
            for (i, (label, on, pick)) in items.into_iter().enumerate() {
                let row = menu_item(("look-choice", i), on)
                    .text_size(px(14.5))
                    .child(div().flex_1().whitespace_nowrap().child(label))
                    .when(on, |d| d.child(icon(Icon::Check, px(15.), theme::accent())));
                menu = menu.child(row.on_click(cx.listener(move |this, _, window, cx| {
                    this.view_look.dropdown = None;
                    pick(this, window, cx);
                    cx.notify();
                })));
            }
            let close = cx.listener(|this, _: &(), _, cx| {
                this.view_look.dropdown = None;
                cx.notify();
            });
            let list = div().py(px(3.)).occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu);
            // Under the button, or over it when the window ends before: never
            // on it, where a second click would pick something.
            let list = anchored().anchor(Anchor::TopRight).offset(point(px(0.), px(BUTTON_H))).child(list);
            div()
                .absolute()
                .top_0()
                .right_0()
                .child(press_catcher("look-catcher", move |w, cx| close(&(), w, cx)))
                .child(deferred(list).with_priority(40))
        });
        div().relative().flex_none().child(button).children(menu)
    }
}

/// The button of a list that shows its value.
pub(super) fn select_button(id: &'static str, value: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(3.))
        .h(px(30.))
        .pl(px(12.))
        .pr(px(8.))
        .rounded(px(theme::r_input()))
        .bg(theme::input_fill())
        .border_1()
        .border_color(theme::input_border())
        .hover(|s| s.border_color(theme::input_border_focus()))
        .text_size(px(13.))
        .whitespace_nowrap()
        .text_color(theme::text_primary())
        .child(value.into())
        .child(icon(Icon::ExpandMore, px(16.), theme::text_muted()))
}
