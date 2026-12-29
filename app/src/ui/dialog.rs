use std::rc::Rc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{close_button, help_text, panel_button, section_title};
use crate::ui::{glass, heading, icon, with_scrollbar};

pub fn close_id(id: &str) -> SharedString {
    SharedString::from(format!("{id}-close"))
}

pub struct DialogProps {
    id: SharedString,
    icon: Icon,
    title: SharedString,
    lead: SharedString,
    bar: Option<AnyElement>,
    width: f32,
    height: Option<f32>,
    priority: usize,
}

impl DialogProps {
    pub fn new(id: impl Into<SharedString>, icon: Icon, title: impl Into<SharedString>, width: f32) -> Self {
        Self { id: id.into(), icon, title: title.into(), lead: SharedString::default(), bar: None, width, height: None, priority: 30 }
    }

    pub fn lead(mut self, text: impl Into<SharedString>) -> Self {
        self.lead = text.into();
        self
    }

    pub fn bar(mut self, tabs: impl IntoElement) -> Self {
        self.bar = Some(tabs.into_any_element());
        self
    }

    pub fn height(mut self, height: impl Into<Option<f32>>) -> Self {
        self.height = height.into();
        self
    }

    /// Raise above deferred overlays drawn at the default dialog priority (30).
    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }
}

pub const PAD: f32 = 28.;
/// Vertical height consumed by a dialog's title, footer, and borders (excluding lead and tab bar).
pub const CHROME_H: f32 = 170.;
pub const LEAD_H: f32 = 22.;

pub fn title_of(what: &str, game: &str) -> SharedString {
    format!("{what} \u{b7} {game}").into()
}

pub fn dialog(
    props: DialogProps,
    body: AnyElement,
    footer: Option<AnyElement>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    build(props, None, body, footer, None, on_close)
}

pub fn dialog_scrolled(
    props: DialogProps,
    scroll: &ScrollHandle,
    body: AnyElement,
    footer: Option<AnyElement>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    build(props, Some(scroll), body, footer, None, on_close)
}

pub fn dialog_scrolled_with_back(
    props: DialogProps,
    scroll: &ScrollHandle,
    body: AnyElement,
    footer: Option<AnyElement>,
    on_back: impl Fn(&mut Window, &mut App) + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    build(props, Some(scroll), body, footer, Some(Rc::new(on_back)), on_close)
}

fn build(
    props: DialogProps,
    scroll: Option<&ScrollHandle>,
    body: AnyElement,
    footer: Option<AnyElement>,
    on_back: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_close = Rc::new(on_close);
    let close = {
        let on_close = on_close.clone();
        close_button(close_id(&props.id)).on_click(move |_, w, cx| on_close(w, cx))
    };
    let back = on_back.map(|back| {
        panel_button(SharedString::from(format!("{}-back", props.id)), Icon::ChevronLeft, 18.).on_click(move |_, w, cx| back(w, cx))
    });
    let header = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(12.))
        .pl(px(PAD))
        .pr(px(20.))
        .pt(px(18.))
        .pb(px(14.))
        .border_b_1()
        .border_color(theme::row_separator())
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .children(back)
                .child(heading::header(props.icon, props.title.clone(), [], props.lead.clone(), None).flex_1().min_w_0())
                .child(close.flex_none()),
        )
        .children(props.bar);
    let content = DialogBody { id: props.id.clone(), body, height: props.height, scroll: scroll.cloned() };
    let mut card = glass::glass_panel(theme::R_SHEET)
        .id(props.id.clone())
        .occlude()
        .flex()
        .flex_col()
        .w(px(props.width))
        .max_w(relative(0.96))
        .max_h(relative(0.95))
        .text_color(theme::text_primary())
        .font_family(theme::font_body())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(content);
    if let Some(footer) = footer {
        card = card.child(
            div()
                .flex()
                .flex_none()
                .justify_end()
                .items_center()
                .gap(px(10.))
                .px(px(PAD))
                .py(px(14.))
                .border_t_1()
                .border_color(theme::row_separator())
                .child(footer),
        );
    }
    let backdrop_close = on_close.clone();
    deferred(
        div()
            .id(SharedString::from(format!("{}-backdrop", props.id)))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::glass_backdrop_veil())
            .on_mouse_down(MouseButton::Left, move |_, w, cx| backdrop_close(w, cx))
            .child(if theme::animations() {
                card.with_animation(
                    SharedString::from(format!("{}-open", props.id)),
                    Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                    |el, t| el.opacity(t).mt(px(18. * (1. - t))),
                )
                .into_any_element()
            } else {
                card.into_any_element()
            }),
    )
    .with_priority(props.priority)
    .into_any_element()
}

#[derive(IntoElement)]
struct DialogBody {
    id: SharedString,
    body: AnyElement,
    height: Option<f32>,
    scroll: Option<ScrollHandle>,
}

impl RenderOnce for DialogBody {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("{}-content", self.id));
        let kept = window.use_keyed_state(key.clone(), cx, |_, _| ScrollHandle::new());
        let scroll = self.scroll.unwrap_or_else(|| kept.read(cx).clone());
        let content =
            div().id(key).flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).px(px(PAD)).pt(px(16.)).pb(px(20.)).child(self.body);
        let area = div().flex().flex_col().min_h_0().map(|d| match self.height {
            Some(h) => d.h(px(h)),
            None => d.flex_1(),
        });
        // Only one dialog is open at a time: one id for its scrollbar.
        with_scrollbar(area.child(content), "dialog-scrollbar", &scroll, 8., 6.)
    }
}

pub struct DrawerProps {
    pub id: SharedString,
    pub width: f32,
}

thread_local! {
    static DRAWER_SCROLLS: std::cell::RefCell<std::collections::HashMap<SharedString, ScrollHandle>> = Default::default();
}

fn drawer_scroll(id: &SharedString) -> ScrollHandle {
    DRAWER_SCROLLS.with(|s| s.borrow_mut().entry(id.clone()).or_insert_with(ScrollHandle::new).clone())
}

/// Scrolls the drawer containing `target` (window coordinates) so it is visible; aligns to top when `top_first` is true.
pub fn reveal_in_drawer(target: Bounds<Pixels>, top_first: bool) {
    const MARGIN: f32 = 12.;
    let handles: Vec<ScrollHandle> = DRAWER_SCROLLS.with(|s| s.borrow().values().cloned().collect());
    let x = target.center().x;
    let Some(h) = handles.into_iter().find(|h| {
        let b = h.bounds();
        b.size.height > px(0.) && x >= b.left() && x <= b.right()
    }) else {
        return;
    };
    let view = h.bounds();
    let (top, bottom) = (view.top() + px(MARGIN), view.bottom() - px(MARGIN));
    let delta = if top_first || target.top() < top {
        target.top() - top
    } else if target.bottom() > bottom {
        (target.bottom() - bottom).min(target.top() - top)
    } else {
        return;
    };
    let offset = h.offset();
    let max = h.max_offset().y;
    h.set_offset(point(offset.x, (offset.y - delta).clamp(-max, px(0.))));
}

pub fn drawer_to_top(id: &str) {
    drawer_scroll(&SharedString::from(id.to_string())).set_offset(point(px(0.), px(0.)));
}

pub fn drawer_header(
    mark: impl IntoElement,
    title: impl Into<SharedString>,
    lead: impl Into<SharedString>,
    actions: impl IntoIterator<Item = AnyElement>,
    close: Stateful<Div>,
) -> Div {
    let lead = lead.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(14.))
        .pl(px(20.))
        .pr(px(16.))
        .pt(px(16.))
        .pb(px(14.))
        .child(div().flex_none().child(mark))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(section_title(title).truncate())
                .when(!lead.is_empty(), |d| d.child(help_text(lead))),
        )
        .child(div().flex().flex_none().self_start().items_center().gap(px(8.)).children(actions).child(close))
}

pub fn drawer_bar(tabs: impl IntoElement) -> Div {
    div().px(px(20.)).pb(px(14.)).child(tabs)
}

pub fn drawer_icon(ic: Icon) -> Div {
    div().flex().items_center().justify_center().size(px(40.)).rounded(px(12.)).bg(theme::accent_tint()).child(icon(
        ic,
        px(21.),
        theme::accent(),
    ))
}

pub fn drawer(
    props: DrawerProps,
    header: AnyElement,
    body: AnyElement,
    footer: Option<AnyElement>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    drawer_with_menu(props, header, None, None, body, footer, on_close)
}

pub fn drawer_with_menu(
    props: DrawerProps,
    header: AnyElement,
    menu: Option<AnyElement>,
    edge: Option<AnyElement>,
    body: AnyElement,
    footer: Option<AnyElement>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_close = std::rc::Rc::new(on_close);
    let scroll = drawer_scroll(&props.id);
    let content = div()
        .id(SharedString::from(format!("{}-body", props.id)))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .px(px(20.))
        .py(px(16.))
        // `HERONITE_DEBUG_DIALOG_SCROLL=<px>`: the body starts scrolled (captures).
        .child(div().when_some(crate::env::parse::<f32>("HERONITE_DEBUG_DIALOG_SCROLL"), |d, y| d.mt(px(-y))).child(body));
    let mut panel = glass::glass_panel(theme::R_DRAWER)
        .id(props.id.clone())
        .occlude()
        .absolute()
        .top(px(10.))
        .right(px(10.))
        .bottom(px(10.))
        .w(px(props.width))
        .max_w(relative(0.96))
        .flex()
        .flex_col()
        .text_color(theme::text_primary())
        .font_family(theme::font_body())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(div().flex_none().border_b_1().border_color(theme::row_separator()).child(header));
    // One drawer is open at a time: one id for its scrollbar.
    let body =
        |area: Div| crate::ui::with_scrollbar(area.flex_1().child(content), "drawer-scrollbar", &scroll, 4., crate::ui::SHEET_BAR_INSET);
    panel = match menu {
        Some(menu) => {
            let body = body(div().flex().flex_col().min_w_0().h_full());
            panel.child(div().flex().flex_1().min_h_0().child(menu).child(body))
        }
        None => panel.child(body(div().flex().flex_col().min_h_0())),
    };
    if let Some(footer) = footer {
        panel = panel.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .px(px(20.))
                .py(px(14.))
                .border_t_1()
                .border_color(theme::row_separator())
                .child(footer),
        );
    }
    panel = panel.children(edge);
    let backdrop_close = on_close.clone();
    deferred(
        div()
            .id(SharedString::from(format!("{}-backdrop", props.id)))
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::glass_backdrop_veil())
            .on_mouse_down(MouseButton::Left, move |_, w, cx| backdrop_close(w, cx))
            .child(if theme::animations() {
                panel
                    .with_animation(
                        SharedString::from(format!("{}-open", props.id)),
                        Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
                        |el, t| el.opacity(t).right(px(10. - 36. * (1. - t))),
                    )
                    .into_any_element()
            } else {
                panel.into_any_element()
            }),
    )
    .with_priority(30)
    .into_any_element()
}

pub const ADDONS_DIALOG_WIDTH: f32 = 1060.;
const ADDONS_BAR: f32 = 52.;
const ADDONS_SEARCH_ROW: f32 = 58.;

pub fn addons_list_height(vh: f32) -> f32 {
    (vh * 0.95 - CHROME_H - LEAD_H - ADDONS_BAR - ADDONS_SEARCH_ROW).clamp(240., 580.)
}

/// Keeps every add-on dialog tab the same height so switching tabs does not jump.
pub fn addons_tab_area(vh: f32, content: impl IntoElement) -> Div {
    div().h(px(addons_area_height(vh))).min_h_0().flex().flex_col().overflow_hidden().child(content)
}

pub fn addons_area_height(vh: f32) -> f32 {
    addons_list_height(vh) + ADDONS_SEARCH_ROW
}

pub fn addons_top_row() -> Div {
    div().h(px(40.)).pr(px(8.)).flex_none().flex().items_center().gap(px(12.))
}

pub fn make_your_own(id: &'static str, label: &str, url: &'static str, tip: &str) -> Stateful<Div> {
    let ink = theme::text_dim();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(5.))
        .rounded(px(8.))
        .text_size(px(12.5))
        .text_color(ink)
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.05)).text_color(theme::text_primary()))
        .on_click(move |_, _, _| crate::ui::open_external(url))
        .child(icon(Icon::Edit, px(14.), ink))
        .child(label.to_owned())
        .child(icon(Icon::OpenInNew, px(12.), ink))
        .tooltip(crate::ui::tooltip(tip.to_owned()))
}
