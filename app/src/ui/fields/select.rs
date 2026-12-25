use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::input::{input_surface, search_box};
use super::text::field_label;
use crate::icons::Icon;
use crate::theme;
use crate::ui::dropdown::{menu_item, menu_panel};
use crate::ui::icon;

/// Height of the menu's list before it scrolls.
const MENU_MAX_H: f32 = 280.;

#[derive(Clone, Default)]
pub struct SelectOption {
    pub label: SharedString,
    pub selected: bool,
    /// Heading drawn above the first entry of each group.
    pub group: Option<SharedString>,
    /// Muted text after the label ("last used"...).
    pub note: Option<SharedString>,
    /// Colour dot before the label (the closed select shows the selected entry's).
    pub dot: Option<Rgba>,
    /// More words the search box finds it by (a system's short names: `ps2`, `snes`), never shown.
    pub keywords: Option<SharedString>,
    /// Stays in the menu whatever is searched ("Custom…", for a name the list does not have).
    pub always_match: bool,
}

impl SelectOption {
    /// Whether the menu keeps it while `query` (lower case, trimmed) is searched: its label, group or keywords contain it.
    pub fn matches(&self, query: &str) -> bool {
        let has = |text: &SharedString| text.to_lowercase().contains(query);
        query.is_empty()
            || self.always_match
            || has(&self.label)
            || self.group.as_ref().is_some_and(has)
            || self.keywords.as_ref().is_some_and(has)
    }
}

impl From<(SharedString, bool)> for SelectOption {
    fn from((label, selected): (SharedString, bool)) -> Self {
        Self { label, selected, ..Default::default() }
    }
}

thread_local! {
    /// Scroll position of each menu (the element is rebuilt every frame).
    static SCROLLS: RefCell<HashMap<String, ScrollHandle>> = Default::default();
    /// The menu open in the last frame, to bring its selection into view once when it opens.
    static OPEN: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Where each select was drawn last (window coordinates) and the views' area then (`ui::content_bounds`): the menu opens on the side with room.
    static PLACES: RefCell<HashMap<String, (Bounds<Pixels>, Bounds<Pixels>)>> = Default::default();
}

pub(super) const MENU_GAP: f32 = 4.;
/// Kept free between the menu and the window's edge.
const EDGE: f32 = 12.;
/// The list never gets shorter than this; past it the menu overlaps the window's edge rather than show two rows.
const MENU_MIN_H: f32 = 120.;
/// The menu's padding around the list, and the search box when it has one.
pub(super) const PANEL_PAD: f32 = 16.;
const SEARCH_H: f32 = 44.;

/// Which side of the field `id` its menu opens on (`true`: above), and how tall the menu's list may be (at most `cap`): below, unless the list (about `wanted` px, the rest of the menu `extra`) fits better above.
pub(super) fn menu_side(id: &str, wanted: f32, cap: f32, extra: f32) -> (bool, f32) {
    let Some((at, area)) = PLACES.with(|p| p.borrow().get(id).copied()) else { return (false, cap) };
    let below = f32::from(area.bottom() - at.bottom()) - MENU_GAP - EDGE - extra;
    let above = f32::from(at.top() - area.top()) - MENU_GAP - EDGE - extra;
    let up = below < wanted && above > below;
    let room = if up { above } else { below };
    (up, cap.min(room).max(MENU_MIN_H))
}

/// `SelectField`: label, 40px select and, when `open`, its menu of `options` `(label, selected)`.
pub fn select_field<V: 'static>(
    id: &str,
    label: Option<&str>,
    value: impl Into<SharedString>,
    disabled: bool,
    open: bool,
    options: Vec<(SharedString, bool)>,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_pick: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> Div {
    let options = options.into_iter().map(SelectOption::from).collect();
    select_menu_field(id, label, value, disabled, open, options, None, cx, on_toggle, on_pick)
}

/// A select whose open menu also calls `on_toggle` when clicked outside.
#[allow(clippy::too_many_arguments)]
pub fn dismissible_select_field<V: 'static>(
    id: &str,
    value: impl Into<SharedString>,
    disabled: bool,
    open: bool,
    options: Vec<(SharedString, bool)>,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_pick: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> Div {
    let options = options.into_iter().map(SelectOption::from).collect();
    select_menu(id, None, value, disabled, open, options, None, true, cx, on_toggle, on_pick)
}

/// [`select_field`] with group headings, notes and, given `filter`, a search box over the menu that narrows it to the matching entries.
#[allow(clippy::too_many_arguments)]
pub fn select_menu_field<V: 'static>(
    id: &str,
    label: Option<&str>,
    value: impl Into<SharedString>,
    disabled: bool,
    open: bool,
    options: Vec<SelectOption>,
    filter: Option<&Entity<InputState>>,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_pick: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> Div {
    select_menu(id, label, value, disabled, open, options, filter, false, cx, on_toggle, on_pick)
}

#[allow(clippy::too_many_arguments)]
fn select_menu<V: 'static>(
    id: &str,
    label: Option<&str>,
    value: impl Into<SharedString>,
    disabled: bool,
    open: bool,
    options: Vec<SelectOption>,
    filter: Option<&Entity<InputState>>,
    dismiss_on_outside: bool,
    cx: &mut Context<V>,
    on_toggle: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_pick: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> Div {
    let on_toggle = Rc::new(on_toggle);
    let on_trigger = on_toggle.clone();
    let value_dot = options.iter().find(|o| o.selected).and_then(|o| o.dot);
    let select = input_surface()
        .id(SharedString::from(format!("{id}-select")))
        .relative()
        .flex()
        .items_center()
        .h(px(theme::INPUT_H))
        .w_full()
        .pl(px(14.))
        .pr(px(40.))
        .when(open && !disabled, |d| d.border_color(theme::input_border_focus()))
        .when(disabled, |d| d.opacity(0.5).cursor_not_allowed())
        .when(!disabled, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, w, cx| on_trigger(this, w, cx))))
        .gap(px(9.))
        .children(value_dot.map(dot))
        .child(div().min_w_0().truncate().child(value.into()))
        .child(place_probe(id))
        .child(div().absolute().right(px(14.)).top_0().bottom_0().flex().items_center().child(icon(
            Icon::ExpandMore,
            px(18.),
            theme::text_muted(),
        )));
    let mut wrap = div().relative().flex().flex_col().children(label.map(|l| field_label(l.to_string()))).child(select);
    if !(open && !disabled) {
        OPEN.with(|o| {
            if o.borrow().as_deref() == Some(id) {
                *o.borrow_mut() = None;
            }
        });
        return wrap;
    }
    let query = filter.map(|f| f.read(cx).value().trim().to_lowercase()).unwrap_or_default();
    let on_pick = Rc::new(on_pick);
    let scroll = SCROLLS.with(|s| s.borrow_mut().entry(id.to_string()).or_insert_with(ScrollHandle::new).clone());
    let mut list =
        div().id(SharedString::from(format!("{id}-list"))).flex().flex_col().gap(px(2.)).overflow_y_scroll().track_scroll(&scroll);
    let (mut group, mut children, mut selected_child, mut headings) = (None, 0, None, 0);
    for (i, opt) in options.into_iter().enumerate() {
        if !opt.matches(&query) {
            continue;
        }
        if opt.group.is_some() && opt.group != group {
            group = opt.group.clone();
            list = list.child(group_heading(group.clone().unwrap_or_default(), children == 0));
            children += 1;
            headings += 1;
        }
        if opt.selected {
            selected_child = Some(children);
        }
        let on_pick = on_pick.clone();
        list = list.child(
            menu_item(SharedString::from(format!("{id}-opt-{i}")), opt.selected)
                .children(opt.dot.map(dot))
                .child(div().flex_1().min_w_0().truncate().child(opt.label))
                .children(opt.note.map(|n| div().flex_none().text_size(px(12.)).text_color(theme::text_muted()).child(n)))
                .on_click(cx.listener(move |this, _, w, cx| on_pick(this, i, w, cx))),
        );
        children += 1;
    }
    if children == 0 {
        list = list.child(div().py(px(7.)).px(px(10.)).text_size(px(14.)).text_color(theme::text_muted()).child(tr!("No matches")));
    }
    // Opening: start at the selected entry.
    let opening = OPEN.with(|o| o.borrow_mut().replace(id.to_string()).as_deref() != Some(id));
    if opening {
        scroll.set_offset(point(px(0.), px(0.)));
        if let Some(child) = selected_child {
            scroll.scroll_to_item(child);
        }
    }
    // The list's size is known only after it is laid out: draw once more so the scrollbar shows from the start.
    if scroll.bounds().size.height <= px(0.) {
        let view = cx.entity_id();
        cx.defer(move |cx| cx.notify(view));
    }
    let scrollbar = crate::ui::scrollbar_draggable(
        "select-menu-scrollbar",
        scroll.offset().y,
        scroll.max_offset().y,
        scroll.bounds().size.height,
        {
            let scroll = scroll.clone();
            move |distance, window, _| {
                scroll.set_offset(point(px(0.), px(-distance)));
                window.refresh();
            }
        },
        None,
    );
    // Rows of about 38px and headings of about 26px, up to the usual height.
    let wanted = (((children - headings) * 38 + headings * 26).max(38) as f32).min(MENU_MAX_H);
    let extra = PANEL_PAD + if filter.is_some() { SEARCH_H } else { 0. };
    let (up, list_h) = menu_side(id, wanted, MENU_MAX_H, extra);
    let list = list.max_h(px(list_h));
    let mut menu = menu_panel(100.).w_full();
    if let Some(f) = filter {
        menu = menu.child(search_box(f).w_full().mb(px(4.)));
    }
    let menu = menu.child(div().relative().pr(px(6.)).child(list).children(scrollbar));
    let menu = if dismiss_on_outside {
        let id = id.to_string();
        menu.on_mouse_down_out(cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
            let on_trigger = PLACES.with(|p| p.borrow().get(&id).is_some_and(|(at, _)| at.contains(&ev.position)));
            if !on_trigger {
                on_toggle(this, w, cx);
            }
        }))
    } else {
        menu
    };
    let place = div().absolute().left_0().right_0().occlude();
    // Above: its bottom on the select's top (the wrap ends with the select).
    let place = if up {
        place.bottom(px(theme::INPUT_H + MENU_GAP))
    } else {
        place.top(px(if label.is_some() { 22. } else { 0. } + theme::INPUT_H + MENU_GAP))
    };
    wrap = wrap.child(deferred(place.child(menu)).with_priority(40));
    wrap
}

/// Covers a field (its parent must be `relative`) and records where it was drawn, for [`menu_side`].
pub(super) fn place_probe(id: &str) -> impl IntoElement {
    let id = id.to_string();
    canvas(
        move |bounds, window, _| {
            PLACES.with(|p| p.borrow_mut().insert(id, (bounds, crate::ui::content_bounds(window))));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn dot(color: Rgba) -> Div {
    div().flex_none().size(px(8.)).rounded_full().bg(color)
}

fn group_heading(text: SharedString, first: bool) -> Div {
    div()
        .px(px(10.))
        .pt(px(if first { 4. } else { 10. }))
        .pb(px(2.))
        .text_size(px(11.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_muted())
        .child(text)
}
