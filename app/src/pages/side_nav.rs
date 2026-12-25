use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Page, PageEvent};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{close_button, help_text, section_title};
use crate::ui::{glass, icon, scroll_of, with_scrollbar, SHEET_BAR_INSET};

const NAV_W: f32 = 264.;
const RAIL_W: f32 = 68.;
/// Widest the content of a page beside a list gets (Settings' sections too).
pub const BODY_MAX: f32 = 1000.;

pub fn compact(window: &Window) -> bool {
    crate::ui::content_size(window).width < px(940.)
}

fn padding(window: &Window) -> f32 {
    if compact(window) {
        16.
    } else {
        32.
    }
}

/// Horizontal room for the page beside the list: [`super::content_width`]
/// minus the list.
pub fn content_width(window: &Window) -> f32 {
    let side = if compact(window) { RAIL_W } else { NAV_W };
    (f32::from(crate::ui::content_size(window).width) - 24. - 2. * padding(window) - side - 2.).min(BODY_MAX)
}

/// Room beside a column `max` wide, on each side of it; `list`: there is one.
fn margin(window: &Window, max: f32, list: bool) -> f32 {
    let side = match list {
        false => 0.,
        true if compact(window) => RAIL_W,
        true => NAV_W,
    };
    let room = f32::from(crate::ui::content_size(window).width) - 24. - side - 2.;
    ((room - max) / 2.).max(padding(window))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    On,
    Attention,
    Busy,
    Off,
    Broken,
}

fn dot(d: Dot) -> Div {
    let base = div().flex_none().size(px(8.)).rounded_full();
    match d {
        Dot::On => base.bg(theme::success()),
        Dot::Attention => base.bg(theme::warning()),
        Dot::Busy => base.bg(theme::accent()),
        Dot::Off => base.border_1().border_color(theme::text_dim()),
        Dot::Broken => base.bg(theme::danger_text()),
    }
}

/// The colour of the line under an item: the dot's when it asks for
/// something, else muted.
fn line_color(d: Option<Dot>) -> Rgba {
    match d {
        Some(Dot::Attention) => theme::warning(),
        Some(Dot::Broken) => theme::danger_text(),
        _ => theme::text_muted(),
    }
}

/// What an item is told by: its icon, or a few letters where items of a kind
/// have no logo of their own.
#[derive(Clone, Debug)]
pub enum Mark {
    Icon(Icon),
    Letters(SharedString),
}

impl From<Icon> for Mark {
    fn from(ic: Icon) -> Self {
        Mark::Icon(ic)
    }
}

/// A consistent frame for logos of different shapes.
pub fn mark_box(mark: impl Into<Mark>, tint: impl Into<Hsla>) -> Div {
    let tile = div().flex().flex_none().items_center().justify_center().size(px(32.)).rounded(px(9.)).bg(theme::ink_a(0.06));
    match mark.into() {
        Mark::Icon(ic) => tile.child(icon(ic, px(18.), tint)),
        Mark::Letters(text) => {
            tile.font_family(theme::font_heading()).text_size(px(12.5)).font_weight(theme::W_BOLD).text_color(tint.into()).child(text)
        }
    }
}

fn item_base(id: impl Into<ElementId>, rail: bool) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .px(px(if rail { 6. } else { 10. }))
        .py(px(6.))
        .mb(px(2.))
        .rounded(px(10.))
        .cursor_pointer()
}

/// An item of the list: its mark, `title`, `line` (when not empty) and
/// its dot (none for an item that has no state, as an overview).
pub fn item(
    rail: bool,
    id: impl Into<ElementId>,
    mark: impl Into<Mark>,
    title: impl Into<SharedString>,
    line: impl Into<SharedString>,
    d: impl Into<Option<Dot>>,
    active: bool,
) -> Stateful<Div> {
    let d: Option<Dot> = d.into();
    let line: SharedString = line.into();
    let title = title.into();
    let row = item_base(id, rail)
        .when(active, |el| {
            el.bg(theme::accent_tint())
                .child(div().absolute().left_0().top(px(10.)).bottom(px(10.)).w(px(3.)).rounded_full().bg(theme::accent()))
        })
        .when(!active, |el| el.hover(|s| s.bg(theme::ink_a(0.05))))
        .child(mark_box(mark, if active { theme::accent() } else { theme::nav_text() }));
    if rail {
        let tip = if line.is_empty() { title.to_string() } else { format!("{title} · {line}") };
        return row
            .tooltip(crate::ui::tooltip(tip))
            .children(d.filter(|d| *d != Dot::Off).map(|d| dot(d).absolute().bottom(px(4.)).right(px(4.))));
    }
    row.child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(14.))
                    .truncate()
                    .text_color(if active { theme::text_bright() } else { theme::nav_text().into() })
                    .when(active, |d| d.font_weight(theme::W_BOLD))
                    .child(title),
            )
            .when(!line.is_empty(), |el| el.child(div().text_size(px(12.)).truncate().text_color(line_color(d)).child(line))),
    )
    .children(d.map(dot))
}

/// The item that adds one more to the list: a dashed "+" in the accent.
pub fn add_item(rail: bool, id: impl Into<ElementId>, title: impl Into<SharedString>, line: impl Into<SharedString>) -> Stateful<Div> {
    let title = title.into();
    if rail {
        return item_base(id, true).child(mark_box(Icon::Add, theme::accent())).tooltip(crate::ui::tooltip(title));
    }
    item_base(id, false)
        .hover(|s| s.bg(theme::ink_a(0.05)))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(30.))
                .rounded(px(9.))
                .border_1()
                .border_dashed()
                .border_color(theme::accent_tint_border())
                .child(icon(Icon::Add, px(16.), theme::accent())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(14.)).truncate().text_color(theme::accent()).child(title))
                .child(div().text_size(px(12.)).truncate().text_color(theme::text_muted()).child(line.into())),
        )
}

/// The list's title: an icon, the name, and `trailing` on the right.
pub fn heading(ic: Icon, title: impl Into<SharedString>, trailing: Option<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .pb(px(10.))
        .child(icon(ic, px(18.), theme::text_primary()))
        .child(
            div()
                .flex_1()
                .font_family(theme::font_heading())
                .text_size(px(19.))
                .font_weight(theme::W_BOLD)
                .text_color(theme::text_primary())
                .child(title.into()),
        )
        .children(trailing)
}

/// A group's caption in the list, with how many it holds on the right.
pub fn group(label: &'static str, count: Option<usize>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(9.))
        .px(px(10.))
        .pt(px(12.))
        .pb(px(6.))
        .text_size(px(11.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_muted())
        .child(label.to_uppercase())
        .child(div().flex_1().h(px(1.)).bg(theme::row_separator()))
        .children(count.map(|n| div().child(n.to_string())))
}

/// A dashed link under the list to another page: an icon, its name, a line
/// on what is there, and the "opens elsewhere" arrow.
pub fn link(
    rail: bool,
    id: impl Into<ElementId>,
    ic: Icon,
    title: impl Into<SharedString>,
    line: impl Into<SharedString>,
) -> Stateful<Div> {
    let title = title.into();
    if rail {
        return item_base(id, true)
            .hover(|s| s.bg(theme::ink_a(0.08)))
            .child(mark_box(ic, theme::nav_text()))
            .tooltip(crate::ui::tooltip(title));
    }
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(9.))
        .rounded(px(12.))
        .border_1()
        .border_dashed()
        .border_color(theme::ink_a(0.16))
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.05)))
        .child(icon(ic, px(16.), theme::text_muted()))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(13.5)).text_color(theme::nav_text()).child(title))
                .child(div().text_size(px(12.)).truncate().text_color(theme::text_dim()).child(line.into())),
        )
        .child(icon(Icon::OpenInNew, px(14.), theme::text_dim()))
}

/// The list on the left: `heading`, then `items` scrolling (kept under
/// `key`), then `footer` pinned at the bottom.
pub fn nav<V: 'static>(
    key: &'static str,
    heading: Div,
    items: Vec<AnyElement>,
    active: Option<usize>,
    footer: Option<AnyElement>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Div {
    let rail = compact(window);
    let scroll = scroll_of(key, cx);
    // Reveal a newly selected destination once, without fighting manual scrolling.
    let last = window.use_keyed_state(key, cx, |_, _| None);
    let current = Some((active, rail, crate::ui::content_size(window).height));
    if *last.read(cx) != current {
        last.update(cx, |v, _| *v = current);
        if let Some(index) = active {
            let handle = scroll.clone();
            window.on_next_frame(move |_, cx| {
                handle.scroll_to_item(index);
                cx.refresh_windows();
            });
        }
    }
    let list = div()
        .id(key)
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
        .flex()
        .flex_col()
        .children(items);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(if rail { RAIL_W } else { NAV_W }))
        .h_full()
        .px(px(if rail { 11. } else { 12. }))
        .pt(px(if rail { 12. } else { 22. }))
        .pb(px(12.))
        .rounded_l(px(theme::r_sheet()))
        .bg(if theme::is_light() { theme::white_a(0.38) } else { theme::black_a(0.16) })
        .border_r_1()
        .border_color(theme::row_separator())
        .when(!rail, |d| d.child(heading.flex_none()))
        .child(with_scrollbar(div().flex_1().min_h_0().child(list), "side-nav-scrollbar", &scroll, -10., 0.))
        .children(footer.map(|f| div().flex_none().pt(px(9.)).border_t_1().border_color(theme::row_separator()).child(f)))
}

pub fn header(
    mark: impl Into<Mark>,
    title: impl Into<SharedString>,
    tags: impl IntoIterator<Item = AnyElement>,
    lead: impl Into<SharedString>,
    actions: Option<AnyElement>,
) -> Div {
    let lead = lead.into();
    let label = div()
        .flex()
        .items_center()
        .min_h(px(32.))
        .gap(px(10.))
        .child(match mark.into() {
            Mark::Icon(ic) => icon(ic, px(20.), theme::accent()).into_any_element(),
            letters => mark_box(letters, theme::accent()).into_any_element(),
        })
        .child(div().flex_1().min_w_0().flex().flex_wrap().items_center().gap(px(10.)).child(section_title(title)).children(tags));
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                .child(label.flex_grow(1.).flex_basis(px(270.)).min_w_0())
                .children(actions),
        )
        .when(!lead.is_empty(), |d| d.child(help_text(lead)))
}

/// Keep the page identity and actions visible while reading a long list.
/// On short windows scroll the header so it never crowds out the form.
pub fn sheet<V: EventEmitter<PageEvent> + 'static>(
    key: impl Into<SharedString>,
    nav: Option<Div>,
    header: Div,
    window: &Window,
    cx: &mut Context<V>,
    body: impl IntoElement,
) -> Div {
    let key: SharedString = key.into();
    let scroll = scroll_of(key.clone(), cx);
    let max = if nav.is_some() { BODY_MAX } else { 920. };
    let pad = px(padding(window));
    let header = div()
        .flex_none()
        .w_full()
        .max_w(px(max))
        .mx_auto()
        .pt(px(14.))
        .pb(px(14.))
        .border_b_1()
        .border_color(theme::row_separator())
        // Clear of the close button, where the column reaches under it.
        .child(div().when(margin(window, max, nav.is_some()) < 48., |d| d.pr(px(44.))).child(header));
    let (pinned, inline) = if crate::ui::content_size(window).height < px(620.) { (None, Some(header)) } else { (Some(header), None) };
    let content = div()
        .id(ElementId::Name(key))
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
        .px(pad)
        .pb(px(28.))
        .children(inline)
        .child(div().flex().flex_col().w_full().max_w(px(max)).mx_auto().pt(px(6.)).child(body));
    let close = close_button("page-close")
        .absolute()
        .top(px(14.))
        .right(px(20.))
        .on_click(cx.listener(|_, _, _, cx| cx.emit(PageEvent::Navigate(Page::Collection))));
    div().size_full().p(px(12.)).pt(px(2.)).child(
        glass::glass_panel(theme::R_SHEET)
            .relative()
            .size_full()
            .flex()
            .text_color(theme::text_primary())
            .font_family(theme::font_body())
            .children(nav)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(pinned.map(|h| div().flex_none().px(pad).child(h)))
                    .child(with_scrollbar(div().flex_1().min_h_0().child(content), "side-page-scrollbar", &scroll, 4., SHEET_BAR_INSET)),
            )
            .child(close),
    )
}

/// Where a [`popover`] opens from the button it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    /// Under it, their right edges in line.
    Under,
    /// Beside it, to the right.
    Beside,
}

/// `menu` over the page, next to the button it is a child of the frame of. A
/// press outside closes it, but for the second one of a double click.
pub fn popover(
    id: &'static str,
    menu: impl IntoElement,
    opens: Opens,
    close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (anchor, spot) = match opens {
        Opens::Under => (Anchor::TopRight, div().absolute().top(px(38.)).right_0()),
        Opens::Beside => (Anchor::TopLeft, div().absolute().top_0().left_full().ml(px(10.))),
    };
    let close = move |ev: &MouseDownEvent, window: &mut Window, cx: &mut App| {
        if ev.click_count < 2 {
            close(ev, window, cx);
        }
    };
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id(SharedString::from(format!("{id}-catcher")))
                        .w(px(20000.))
                        .h(px(20000.))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, close),
                ),
            )
            .with_priority(20),
        )
        .child(
            spot.child(
                deferred(
                    anchored()
                        .anchor(anchor)
                        .snap_to_window_with_margin(px(8.))
                        .child(div().id(id).occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu)),
                )
                .with_priority(21),
            ),
        )
        .into_any_element()
}
