use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::theme;
use crate::ui::glass;

/// Glass menu panel (radius 14, padding 6): the popover of every dropdown, context menu and select list.
pub fn menu_panel(min_w: f32) -> Div {
    glass::glass_menu_surface(theme::R_MENU).flex().flex_col().gap(px(2.)).min_w(px(min_w)).p(px(6.))
}

/// One menu row: 14px, padding 7/10, radius 10, hover `rgba(255,255,255,.07)`; the active item gets the accent tint.
pub fn menu_item(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .w_full()
        .py(px(7.))
        .px(px(10.))
        .rounded(px(theme::R_ITEM))
        .text_size(px(14.))
        .cursor_pointer()
        .text_color(if active { theme::text_bright() } else { theme::text_primary().into() })
        .when(active, |d| d.bg(theme::accent_tint()))
        .hover(|s| s.bg(if active { theme::accent_tint() } else { theme::menu_item_hover() }).text_color(theme::text_bright()))
}

pub fn menu_separator() -> Div {
    div().h(px(1.)).my(px(4.)).mx(px(4.)).bg(theme::ink_a(0.08))
}

/// Lies under an open list (drawn at priority 40) and over the rest of the
/// window: a click anywhere else closes the list and does nothing more.
pub fn press_catcher(id: &'static str, close: impl Fn(&mut Window, &mut App) + 'static) -> Deferred {
    let catcher = div().id(id).w(px(20000.)).h(px(20000.)).occlude().on_mouse_down(MouseButton::Left, move |_, w, cx| {
        cx.stop_propagation();
        close(w, cx);
    });
    deferred(anchored().position(point(px(0.), px(0.))).child(catcher)).with_priority(39)
}

/// `menu` over a window-wide catcher that closes it, `top` px under the top
/// left of the (relative) button it is a child of.
pub fn menu_under(
    catcher_id: impl Into<ElementId>,
    top: f32,
    menu: impl IntoElement,
    close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    // Out of the flow: its children are placed from the button's top-left.
    div()
        .absolute()
        .top_0()
        .left_0()
        .child(
            deferred(
                anchored()
                    .position(point(px(0.), px(0.)))
                    .child(div().id(catcher_id).w(px(20000.)).h(px(20000.)).occlude().on_mouse_down(MouseButton::Left, close)),
            )
            .with_priority(20),
        )
        .child(
            div().absolute().top(px(top)).left_0().child(
                deferred(
                    anchored()
                        .snap_to_window_with_margin(px(8.))
                        .child(div().occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu)),
                )
                .with_priority(21),
            ),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    /// For a button near the right edge: the menu grows to the left.
    Right,
}

/// Hover callback of a dropdown: `(part, hovered)`.
pub type HoverFn = std::rc::Rc<dyn Fn(u8, bool, &mut Window, &mut App)>;

pub const PART_BUTTON: u8 = 1;
pub const PART_PANEL: u8 = 2;

pub fn dropdown(
    id: impl Into<ElementId>,
    button: impl IntoElement,
    menu: Option<AnyElement>,
    align: Align,
    on_hover: HoverFn,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let h1 = on_hover.clone();
    let mut container = div().id(id.clone()).relative().flex_none().on_hover(move |h, w, cx| h1(PART_BUTTON, *h, w, cx)).child(button);
    if let Some(menu) = menu {
        let h2 = on_hover.clone();
        let positioned = div()
            .id(ElementId::Name(format!("{id}-panel").into()))
            .pt(px(4.))
            .occlude()
            .on_hover(move |h, w, cx| h2(PART_PANEL, *h, w, cx))
            .child(menu);
        let place = div().absolute().top(px(32.));
        let (place, corner) = match align {
            Align::Left => (place.left_0(), Anchor::TopLeft),
            Align::Right => (place.right_0(), Anchor::TopRight),
        };
        // A wide menu keeps inside a narrow window.
        let positioned = anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(positioned);
        container = container.child(deferred(place.child(positioned)).with_priority(10));
    }
    container
}
