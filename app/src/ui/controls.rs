use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// Critically damped spring: the knob settles in about 150ms.
const TOGGLE_SPRING: SpringConfig = SpringConfig::new(900., 60., 1.);

fn knob_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow { color: theme::shadow_a(0.4), offset: point(px(0.), px(1.)), blur_radius: px(3.), spread_radius: px(0.), inset: false }]
}

/// Accent fill (fading in) and white knob (sliding) of a switch `w` wide with a `knob` circle inset by `inset`.
fn switch_fx(key: String, on: bool, fill: Hsla, w: f32, knob: f32, inset: f32) -> AnyElement {
    let travel = w - knob - 2. * inset;
    let build = move |fx: Div, t: f32| {
        let t = t.clamp(0., 1.);
        fx.child(div().absolute().inset_0().rounded_full().bg(fill).opacity(t)).child(
            div().absolute().top(px(inset)).left(px(inset + travel * t)).size(px(knob)).rounded_full().bg(white()).shadow(knob_shadow()),
        )
    };
    let fx = div().absolute().inset_0();
    if theme::animations() {
        fx.with_spring(
            SharedString::from(format!("{key}-fx")),
            SpringAnimation::new(TOGGLE_SPRING).to(on).with_epsilon(0.002),
            move |d, phase| build(d, phase.0),
        )
        .into_any_element()
    } else {
        build(fx, if on { 1. } else { 0. }).into_any_element()
    }
}

fn switch_box(id: impl Into<ElementId>, on: bool, disabled: bool, fill: Hsla, w: f32, h: f32, knob: f32, inset: f32) -> Stateful<Div> {
    let id: ElementId = id.into();
    let key = format!("{id}");
    div()
        .id(id)
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded_full()
        .bg(theme::toggle_off())
        .when(disabled, |d| d.opacity(0.4).cursor_not_allowed())
        .when(!disabled, |d| d.cursor_pointer())
        .child(switch_fx(key, on, fill, w, knob, inset))
}

/// Toggle switch (40x24 pill, 18px knob): off ink at .16, on = accent. The caller adds `.on_click(..)`. Disabled is drawn at 40% opacity.
pub fn toggle(id: impl Into<ElementId>, on: bool, disabled: bool) -> Stateful<Div> {
    switch_box(id, on, disabled, theme::accent_fill().into(), theme::TOGGLE_W, theme::TOGGLE_H, theme::TOGGLE_KNOB, 3.)
}

/// A [`toggle`] that is on but has no effect yet (something it needs is missing): grey instead of the accent, still clickable.
pub fn toggle_inactive(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    switch_box(id, on, false, theme::ink_a(0.3), theme::TOGGLE_W, theme::TOGGLE_H, theme::TOGGLE_KNOB, 3.)
}

/// Compact switch (30x18) for dense lists (ROM / emulator pickers): the caller adds the click handler and the label next to it.
pub fn mini_checkbox(id: impl Into<ElementId>, checked: bool, disabled: bool) -> Stateful<Div> {
    switch_box(id, checked, disabled, theme::accent_fill().into(), 30., 18., 12., 3.).mt(px(2.))
}

/// A settings row (see [`row`]) whose control is a toggle; the whole row is clickable (the caller adds `.on_click(..)`).
pub fn toggle_row(id: impl Into<ElementId>, label: impl Into<SharedString>, description: Option<&str>, on: bool) -> Stateful<Div> {
    let id: ElementId = id.into();
    let sw = toggle(SharedString::from(format!("{id}-sw")), on, false);
    row(label, description, sw).id(id).cursor_pointer()
}

/// A small switch with its label after it, for a choice in a line of others (a toolbar, the end of a heading).
pub fn inline_switch(id: impl Into<ElementId>, on: bool, label: impl Into<SharedString>) -> Stateful<Div> {
    let id: ElementId = id.into();
    let sw = mini_checkbox(SharedString::from(format!("{id}-sw")), on, false).mt(px(0.));
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(if on { theme::text_bright() } else { theme::text_muted().into() })
        .hover(|s| s.text_color(theme::text_bright()))
        .child(sw)
        .child(label.into())
}

/// The mark of a row that can be picked with others: a circle, ticked while `on`. The row takes the click.
pub fn tick(on: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded_full()
        .border_1()
        .when(on, |d| d.bg(theme::accent()).border_color(theme::accent()).child(icon(Icon::Check, px(13.), theme::on_accent())))
        .when(!on, |d| d.border_color(theme::ink_a(0.28)))
}

/// A [`toggle_row`] without description and with less padding.
pub fn checkbox(id: impl Into<ElementId>, checked: bool, label: impl Into<SharedString>) -> Stateful<Div> {
    toggle_row(id, label, None, checked).py(px(7.))
}

/// A [`toggle_row`] with a short description and the whole text in the tooltip of an (i) after the label.
pub fn toggle_row_info(id: impl Into<ElementId>, label: impl Into<SharedString>, short: &str, full: &str, on: bool) -> Stateful<Div> {
    let id: ElementId = id.into();
    let sw = toggle(SharedString::from(format!("{id}-sw")), on, false);
    let label: SharedString = label.into();
    let tip = info_tip(SharedString::from(format!("{id}-info")), full);
    row_with(label, Some(short), Some(tip.into_any_element()), sw).id(id).cursor_pointer()
}

/// A small (i) whose tooltip holds `text`: the whole help of a setting that shows one line of it.
pub fn info_tip(id: impl Into<ElementId>, text: &str) -> Stateful<Div> {
    div().id(id).flex_none().tooltip(super::tooltip(text.to_string())).child(icon(Icon::InfoOutlined, px(14.), theme::text_dim()))
}

/// Label (14px) with an optional description (13px) on the left, `control` on the right.
pub fn row(label: impl Into<SharedString>, description: Option<&str>, control: impl IntoElement) -> Div {
    row_with(label.into(), description, None, control)
}

/// A [`row`] with `lead` (an [`icon_badge`]) before its label.
pub fn row_lead(lead: impl IntoElement, label: impl Into<SharedString>, description: Option<&str>, control: impl IntoElement) -> Div {
    let r = row_with(label.into(), description, None, control);
    // The badge goes first; the label column keeps growing.
    div().flex().items_center().gap(px(12.)).child(div().flex_none().child(lead)).child(r.flex_1().min_w_0())
}

/// The badge of a section's main switch: its icon on an accent tile (36px).
pub fn icon_badge(ic: Icon) -> Div {
    div().flex_none().size(px(36.)).rounded(px(11.)).bg(theme::accent_tint()).flex().items_center().justify_center().child(icon(
        ic,
        px(19.),
        theme::accent(),
    ))
}

/// Least width of a [`row`]'s label before its control goes under it.
pub const ROW_LABEL_MIN_W: f32 = 200.;

pub(crate) fn row_with(label: SharedString, description: Option<&str>, after_label: Option<AnyElement>, control: impl IntoElement) -> Div {
    div()
        .relative()
        .children(super::find::flash(&label, 8.))
        .flex()
        // A control too wide for the label beside it goes under it (narrow window).
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(px(16.))
        .gap_y(px(8.))
        .py(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_grow(1.)
                .flex_basis(px(ROW_LABEL_MIN_W))
                .min_w_0()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(14.))
                        .text_color(theme::text_primary())
                        .child(div().min_w_0().whitespace_normal().child(label))
                        .children(after_label),
                )
                .children(description.map(|d| {
                    div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(SharedString::from(d.to_string()))
                })),
        )
        .child(div().flex_none().max_w_full().child(control))
}

/// The styled container of a [`card`] without rows (fill, border, radius 16 as the desktop theme scales it, padding 4px 16px) for custom content.
pub fn card_box() -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .px(px(16.))
        .py(px(4.))
        .rounded(px(theme::r_card()))
        .bg(theme::card_fill())
        .border_1()
        .border_color(theme::card_border())
}

/// Group of rows with 1px separators between them.
pub fn card(rows: impl IntoIterator<Item = AnyElement>) -> Div {
    let mut c = card_box();
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            c = c.child(div().h(px(1.)).w_full().bg(theme::row_separator()));
        }
        c = c.child(r);
    }
    c
}

/// `parent` with the rows that only matter because of it (shown while it is on, or one of its values) under it, indented along a line.
pub fn with_sub_rows(parent: AnyElement, rows: Vec<AnyElement>) -> AnyElement {
    if rows.is_empty() {
        return parent;
    }
    div().flex().flex_col().child(parent).child(sub_rows(rows)).into_any_element()
}

/// The indented group of [`with_sub_rows`], for a parent laid out by hand.
pub fn sub_rows(rows: Vec<AnyElement>) -> Div {
    let mut group = div().flex().flex_col().ml(px(4.)).mb(px(10.)).pl(px(16.)).border_l_2().border_color(theme::accent_tint_border());
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            group = group.child(div().h(px(1.)).w_full().bg(theme::row_separator()));
        }
        group = group.child(r);
    }
    group
}

/// Line height of a [`caption`].
pub const CAPTION_H: f32 = 20.;

/// Group heading above a form card.
pub fn caption(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div()
        .relative()
        .children(super::find::flash(&text, 8.))
        .mt(px(14.))
        .mx(px(4.))
        .mb(px(8.))
        .font_family(theme::font_heading())
        .font_weight(theme::W_BOLD)
        .text_size(px(15.))
        .line_height(px(CAPTION_H))
        .text_color(theme::text_primary())
        .child(text)
}

/// Page / sheet title: Rubik 600, 26px.
pub fn page_heading(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::font_heading())
        .text_size(px(26.))
        .line_height(px(32.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_primary())
        .child(text.into())
}

/// Compact heading for sections reached from a sidebar.
pub fn section_title(text: impl Into<SharedString>) -> Div {
    page_heading(text).text_size(px(20.)).line_height(px(26.))
}

/// Drawer / dialog title: Rubik 600, 22px.
pub fn dialog_title(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::font_heading())
        .text_size(px(22.))
        .line_height(px(27.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_primary())
        .child(text.into())
}

/// Lead text under a title: 13px muted.
pub fn help_text(text: impl Into<SharedString>) -> Div {
    div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(text.into())
}

/// What went wrong, on a red tile.
pub fn error_box(text: impl Into<SharedString>) -> Div {
    error_box_with(text, None::<SharedString>)
}

/// [`error_box`] with what the program itself said, quieter, under it.
pub fn error_box_with(text: impl Into<SharedString>, detail: Option<impl Into<SharedString>>) -> Div {
    let detail =
        detail.map(|d| div().text_size(px(11.5)).line_height(px(15.)).text_color(theme::text_muted()).child(Into::<SharedString>::into(d)));
    div()
        .flex()
        .w_full()
        .items_start()
        .gap(px(9.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(theme::r_input()))
        .bg(theme::danger_fill())
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(theme::danger_text())
        .child(div().flex_none().pt(px(1.)).child(icon(Icon::Warning, px(16.), theme::danger_text())))
        .child(div().flex().flex_col().flex_1().min_w_0().gap(px(3.)).child(Into::<SharedString>::into(text)).children(detail))
}

/// Small accent label above a title (11px capitals): only where nothing
/// else says what the title is of (the welcome screens).
pub fn kicker(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div().text_size(px(11.)).text_color(theme::accent()).child(SharedString::from(text.to_uppercase()))
}

/// Keyboard hint chip (`Ctrl K`): 11px mono, radius 5.
pub fn kbd(text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(5.))
        .bg(theme::ink_a(0.08))
        .border_1()
        .border_color(theme::ink_a(0.12))
        .font_family(theme::FONT_MONO)
        .text_size(px(11.))
        // Fixed, so the chip is the same height wherever it sits.
        .line_height(px(16.))
        .text_color(theme::text_muted())
        .child(text.into())
}

/// Round 32px close button (X icon); the caller adds `.on_click(..)`.
pub fn close_button(id: impl Into<ElementId>) -> Stateful<Div> {
    panel_button(id, Icon::Close, 16.)
}

/// A control next to a panel's close button, with the same hit area and hover.
pub fn panel_button(id: impl Into<ElementId>, ic: Icon, icon_size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.))
        .map(theme::control_corners)
        .bg(theme::ink_a(0.08))
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.14)))
        .child(icon(ic, px(icon_size), theme::text_primary()))
}

/// An item of a side list without a line of its own (Settings' sections, a game's settings): icon and label; the open one has the accent tint and bar.
pub fn nav_pill(id: impl Into<ElementId>, ic: Icon, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .relative()
        .gap(px(10.))
        .px(px(12.))
        .py(px(8.))
        .mb(px(2.))
        .rounded(px(theme::r_item()))
        .text_size(px(14.))
        .line_height(px(19.))
        .cursor_pointer()
        .text_color(if active { theme::text_bright() } else { theme::nav_text().into() })
        .when(active, |d| {
            d.bg(theme::accent_tint())
                .font_weight(theme::W_BOLD)
                .child(div().absolute().left_0().top(px(8.)).bottom(px(8.)).w(px(3.)).rounded_full().bg(theme::accent()))
        })
        .when(!active, |d| d.hover(|s| s.bg(theme::ink_a(0.05))))
        .child(icon(ic, px(16.), if active { theme::accent() } else { theme::nav_text() }))
        .child(label.into())
}

/// How many of something an item holds (the changed settings of a category): a small accent pill.
pub fn count_badge(n: usize) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(17.))
        .h(px(17.))
        .px(px(5.))
        .rounded_full()
        .bg(theme::accent_tint())
        .text_size(px(11.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::accent())
        .child(n.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    Primary,
    Glass,
    Ghost,
    Danger,
}

fn button_base(
    id: impl Into<ElementId>,
    kind: ButtonKind,
    ic: Option<Icon>,
    label: SharedString,
    small: bool,
    enabled: bool,
) -> Stateful<Div> {
    let b = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(if small { theme::BUTTON_H_SM } else { theme::BUTTON_H }))
        .px(px(if small { 12. } else { 16. }))
        .map(theme::control_corners)
        .whitespace_nowrap()
        .text_size(px(13.))
        .when_some(ic, |b, ic| {
            let color = match kind {
                ButtonKind::Primary => theme::on_accent(),
                ButtonKind::Glass => theme::button_text(),
                ButtonKind::Ghost => theme::text_muted(),
                ButtonKind::Danger => theme::danger_text(),
            };
            b.child(icon(ic, px(if small { 15. } else { 16. }), color))
        })
        .child(label);
    let b = match kind {
        ButtonKind::Glass => b.bg(theme::button_fill()).border_1().border_color(theme::button_border()).text_color(theme::button_text()),
        ButtonKind::Primary => b.bg(theme::accent_fill()).text_color(theme::on_accent()).font_weight(theme::W_BOLD),
        ButtonKind::Ghost => b.text_color(theme::text_muted()),
        ButtonKind::Danger => b.bg(theme::danger_fill()).text_color(theme::danger_text()),
    };
    if !enabled {
        return b.opacity(0.45).cursor_not_allowed();
    }
    let b = b.cursor_pointer();
    match kind {
        ButtonKind::Glass => b.hover(|s| s.bg(theme::button_fill_hover())),
        ButtonKind::Primary => {
            b.hover(|s| s.bg(if theme::accent_fill() == theme::accent() { theme::accent_overlay() } else { theme::accent() }))
        }
        ButtonKind::Ghost => b.hover(|s| s.bg(theme::ink_a(0.06)).text_color(theme::text_primary())),
        ButtonKind::Danger => b.hover(|s| s.bg(theme::danger_fill_hover())),
    }
}

/// Pill button (36px, 13px, sentence case). See [`ButtonKind`] for the look.
pub fn button(id: impl Into<ElementId>, kind: ButtonKind, label: impl Into<SharedString>) -> Stateful<Div> {
    button_base(id, kind, None, label.into(), false, true)
}

/// Small pill button (30px).
pub fn button_sm(id: impl Into<ElementId>, kind: ButtonKind, label: impl Into<SharedString>) -> Stateful<Div> {
    button_base(id, kind, None, label.into(), true, true)
}

/// A [`button_sm`] drawn disabled (45% opacity, no hover) unless `enabled`.
pub fn button_sm_enabled(id: impl Into<ElementId>, kind: ButtonKind, label: impl Into<SharedString>, enabled: bool) -> Stateful<Div> {
    button_base(id, kind, None, label.into(), true, enabled)
}

/// A [`button_sm`] with an icon before the label that only reacts when `enabled`; disabled ones are drawn at 45% opacity.
pub fn icon_button_sm(
    id: impl Into<ElementId>,
    kind: ButtonKind,
    ic: Icon,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let b = button_base(id, kind, Some(ic), label.into(), true, enabled);
    if enabled {
        b.on_click(on_click)
    } else {
        b
    }
}

/// An [`action_button`] with an icon before the label.
pub fn icon_action_button(
    id: impl Into<ElementId>,
    kind: ButtonKind,
    ic: Icon,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button_base(id, kind, Some(ic), label.into(), false, true).on_click(on_click)
}

/// A [`button`] that only reacts when `enabled`; disabled ones are drawn at 45% opacity.
pub fn action_button(
    id: impl Into<ElementId>,
    kind: ButtonKind,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let b = button_base(id, kind, None, label.into(), false, enabled);
    if enabled {
        b.on_click(on_click)
    } else {
        b
    }
}

/// Segmented pill tabs: a recessed track with the active item lifted (`rgba(255,255,255,.14)`, white text on the dark theme).
pub fn tabs<T: Copy + PartialEq + 'static, L: Clone + Into<SharedString>>(
    id: &str,
    items: &[(T, L)],
    active: T,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    segmented(id, items, active, true, on_select)
}

/// [`tabs`] with an icon before each label: the views a page's header switches between.
pub fn icon_tabs<T: Copy + PartialEq + 'static, L: Clone + Into<SharedString>>(
    id: &str,
    items: &[(T, L, Icon)],
    active: T,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let items = items.iter().map(|(value, label, ic)| (*value, label.clone(), Some(*ic)));
    segments(id, items, active, true, None, on_select)
}

/// [`tabs`] that can be switched off (`enabled` false: dimmed, nothing happens on a click).
pub fn segmented<T: Copy + PartialEq + 'static, L: Clone + Into<SharedString>>(
    id: &str,
    items: &[(T, L)],
    active: T,
    enabled: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let items = items.iter().map(|(value, label)| (*value, label.clone(), None));
    segments(id, items, active, enabled, None, on_select)
}

/// [`segmented`] with one item (`locked`) that cannot be chosen now: it is dimmed, and a click on
/// it still reaches `on_select`, which says why.
pub fn segmented_locked<T: Copy + PartialEq + 'static, L: Clone + Into<SharedString>>(
    id: &str,
    items: &[(T, L)],
    active: T,
    locked: Option<T>,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let items = items.iter().map(|(value, label)| (*value, label.clone(), None));
    segments(id, items, active, true, locked, on_select)
}

fn segments<T: Copy + PartialEq + 'static, L: Into<SharedString>>(
    id: &str,
    items: impl Iterator<Item = (T, L, Option<Icon>)>,
    active: T,
    enabled: bool,
    locked: Option<T>,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let on_select = std::rc::Rc::new(on_select);
    let mut track = div()
        .id(SharedString::from(format!("{id}-seg")))
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(4.))
        .flex_wrap()
        .max_w_full()
        .rounded(px(theme::control_radius().unwrap_or(18.)))
        .bg(theme::seg_track())
        .when(!enabled, |d| d.opacity(0.45));
    for (i, (v, label, ic)) in items.enumerate() {
        let is_active = v == active;
        let is_locked = locked == Some(v);
        let cb = on_select.clone();
        track = track.child(
            div()
                .id(SharedString::from(format!("{id}-tab-{i}")))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(7.))
                .px(px(12.))
                .py(px(6.))
                .map(theme::control_corners)
                .text_size(px(13.))
                .whitespace_nowrap()
                .text_color(if is_active { theme::text_bright() } else { theme::seg_text().into() })
                .when(is_active, |d| d.bg(theme::seg_active()))
                .when(is_locked, |d| d.opacity(0.45))
                .when(enabled, |d| d.cursor_pointer().on_click(move |_, w, cx| cb(v, w, cx)))
                .when(enabled && !is_active && !is_locked, |d| d.hover(|s| s.text_color(theme::text_bright())))
                .children(ic.map(|ic| icon(ic, px(15.), if is_active { theme::accent() } else { theme::seg_text() })))
                .child(label.into()),
        );
    }
    div().flex().min_w_0().child(track)
}

/// The track of a segmented control in a popover, `h` px tall ([`tabs`] in a page): its [`seg_item`]s share the width.
pub fn seg_track(id: impl Into<ElementId>, h: f32) -> Stateful<Div> {
    div().id(id).flex().gap(px(2.)).h(px(h)).p(px(3.)).map(theme::control_corners).bg(theme::seg_track())
}

/// One choice of a [`seg_track`].
pub fn seg_item(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .px(px(10.))
        .map(theme::control_corners)
        .text_size(px(13.))
        .whitespace_nowrap()
        .cursor_pointer()
        .text_color(if on { theme::text_bright() } else { theme::seg_text().into() })
        .when(on, |d| d.bg(theme::seg_active()))
        .when(!on, |d| d.hover(|s| s.text_color(theme::text_bright())))
}

/// A small round button holding an icon of `size` px (dimmed, and without the hover, when `enabled` is false; the click is the caller's).
pub fn icon_button(id: impl Into<ElementId>, ic: Icon, size: f32, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .map(theme::control_corners)
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.08))))
        .when(!enabled, |d| d.opacity(0.3))
        .child(icon(ic, px(size), theme::text_muted()))
}
