use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::order::LayerId;

use super::ModsPanel;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderList {
    Basic,
    Advanced,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct OrderRow {
    pub key: String,
    pub layers: Vec<LayerId>,
    pub anchors: Vec<LayerId>,
}

#[derive(Default)]
struct Selection {
    keys: HashSet<String>,
    anchor: Option<String>,
    // The fixed writable row is highlighted but never a drag or bulk target.
    overwrite: bool,
}

impl Selection {
    fn click(&mut self, rows: &[OrderRow], row: usize, modifiers: Modifiers) {
        self.overwrite = false;
        let key = &rows[row].key;
        let additive = modifiers.control || modifiers.platform;
        if modifiers.shift {
            let anchor = self.anchor.as_ref().and_then(|key| rows.iter().position(|r| r.key == *key)).unwrap_or(row);
            if !additive {
                self.keys.clear();
            }
            self.keys.extend(rows[anchor.min(row)..=anchor.max(row)].iter().filter(|r| !r.layers.is_empty()).map(|r| r.key.clone()));
            self.anchor.get_or_insert_with(|| key.clone());
        } else {
            if !additive {
                self.keys.clear();
            }
            if !self.keys.insert(key.clone()) {
                self.keys.remove(key);
            }
            self.anchor = Some(key.clone());
        }
    }
}

#[derive(Clone)]
struct Layout {
    rows: Rc<Vec<OrderRow>>,
    bounds: Rc<RefCell<Vec<Option<Bounds<Pixels>>>>>,
    scroll: ScrollHandle,
}

#[derive(Default)]
struct ListState {
    selection: Selection,
    layout: Option<Layout>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Insertion {
    row: usize,
    after: bool,
}

struct Drag {
    list: OrderList,
    rows: Rc<Vec<OrderRow>>,
    source: usize,
    selected: Vec<usize>,
    layers: HashSet<LayerId>,
    insertion: Option<Insertion>,
    order: Vec<usize>,
    shifts: HashMap<usize, Pixels>,
    revision: u64,
    last_frame: Instant,
}

/// A timeline of complete orders. Cursor movement is committed only after
/// the service verifies that the loaded game still matches the snapshot.
#[derive(Default)]
pub(super) struct OrderHistory {
    orders: VecDeque<Vec<LayerId>>,
    cursor: usize,
}

impl OrderHistory {
    const LIMIT: usize = 50;

    pub(super) fn invalidate_if_changed(&mut self, current: &[LayerId]) -> bool {
        if self.orders.get(self.cursor).is_some_and(|ids| ids != current) {
            *self = Self::default();
            return true;
        }
        false
    }

    fn record(&mut self, before: Vec<LayerId>, after: Vec<LayerId>) {
        self.invalidate_if_changed(&before);
        if before == after {
            return;
        }
        if self.orders.is_empty() {
            self.orders.push_back(before);
        }
        self.orders.truncate(self.cursor + 1);
        self.orders.push_back(after);
        if self.orders.len() > Self::LIMIT + 1 {
            self.orders.pop_front();
        }
        self.cursor = self.orders.len() - 1;
    }

    fn can_step(&self, redo: bool) -> bool {
        if redo {
            self.cursor + 1 < self.orders.len()
        } else {
            self.cursor > 0
        }
    }

    pub(super) fn step(&mut self, redo: bool, restore: impl FnOnce(&[LayerId], &[LayerId]) -> bool) -> bool {
        if !self.can_step(redo) {
            return false;
        }
        let next = if redo { self.cursor + 1 } else { self.cursor - 1 };
        if !restore(&self.orders[self.cursor], &self.orders[next]) {
            return false;
        }
        self.cursor = next;
        true
    }
}

/// A conflict can involve several layers of the current mod. The writable
/// Overwrite row is a separate selection target with no movable layer ID.
#[derive(Clone, Default)]
pub(super) struct ConflictSelection {
    pub layers: HashSet<LayerId>,
    pub overwrite: bool,
}

#[derive(Default)]
pub(super) struct Reorder {
    basic: ListState,
    advanced: ListState,
    drag: Option<Drag>,
    revision: u64,
    before_search: Option<(String, HashSet<String>)>,
    pub open: HashSet<String>,
    pub pending_selection: ConflictSelection,
    pub history: OrderHistory,
}

impl Reorder {
    // Open matching branches while searching without losing the user's
    // expansion state or forcing a manually collapsed match open each frame.
    pub(super) fn search_groups(&mut self, query: &str, groups: &HashSet<String>) {
        if query.is_empty() {
            if let Some((_, saved)) = self.before_search.take() {
                self.open = saved;
            }
        } else if self.before_search.as_ref().is_none_or(|(previous, _)| previous != query) {
            let original = self.before_search.take().map_or_else(|| std::mem::take(&mut self.open), |(_, saved)| saved);
            self.before_search = Some((query.to_owned(), original));
            self.open.clone_from(groups);
        }
    }

    fn list(&mut self, list: OrderList) -> &mut ListState {
        match list {
            OrderList::Basic => &mut self.basic,
            OrderList::Advanced => &mut self.advanced,
        }
    }

    pub(super) fn selected(&self, list: OrderList, key: &str) -> bool {
        match list {
            OrderList::Basic => &self.basic,
            OrderList::Advanced => &self.advanced,
        }
        .selection
        .keys
        .contains(key)
    }

    pub(super) fn clear_selection(&mut self, list: OrderList) {
        self.list(list).selection = Selection::default();
    }

    pub(super) fn retain_visible(&mut self, list: OrderList, keys: &[String]) {
        let selection = &mut self.list(list).selection;
        if selection.keys.is_empty() && selection.anchor.is_none() {
            return;
        }
        let visible: HashSet<_> = keys.iter().collect();
        selection.keys.retain(|key| visible.contains(key));
        selection.overwrite &= !selection.keys.is_empty();
        if selection.anchor.as_ref().is_some_and(|key| !visible.contains(key)) {
            selection.anchor = None;
        }
    }

    pub(super) fn select_layers(&mut self, mut keys: impl Iterator<Item = String>, overwrite: bool) {
        let anchor = keys.next();
        let keys = anchor.iter().cloned().chain(keys).collect();
        let overwrite = overwrite && anchor.is_some();
        self.advanced.selection = Selection { keys, anchor, overwrite };
    }

    pub(super) fn overwrite_selected(&self) -> bool {
        self.advanced.selection.overwrite
    }

    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn cancel(&mut self) -> bool {
        self.drag.take().is_some()
    }
}

#[derive(Clone)]
pub(super) struct OrderView {
    list: OrderList,
    layout: Layout,
    pub order: Rc<Vec<usize>>,
    dragging: bool,
}

impl OrderView {
    pub(super) fn reveal(&self, index: usize, window: &Window) {
        let layout = self.layout.clone();
        window.on_next_frame(move |_, _| {
            let Some(row) = layout.bounds.borrow().get(index).copied().flatten() else { return };
            let scroll = layout.scroll;
            let viewport = scroll.bounds();
            if row.top() < viewport.top() || row.bottom() > viewport.bottom() {
                let offset = scroll.offset();
                let y = (offset.y + viewport.top() - row.top() + px(50.)).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(point(offset.x, y));
            }
        });
    }
}

#[derive(Clone)]
struct HandleDrag {
    list: OrderList,
}

struct DragChip {
    name: SharedString,
    count: usize,
}

impl Render for DragChip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::ui::glass::glass_menu_surface(theme::R_ITEM)
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .text_size(px(13.5))
            .text_color(theme::text_primary())
            .child(icon(Icon::DragIndicator, px(16.), theme::text_dim()))
            .child(self.name.clone())
            .children((self.count > 1).then(|| div().text_color(theme::text_muted()).child(format!("×{}", self.count))))
    }
}

impl ModsPanel {
    pub(super) fn order_view(&mut self, list: OrderList, rows: Vec<OrderRow>, scroll: ScrollHandle) -> OrderView {
        let drag = self.reorder.drag.as_ref().filter(|drag| drag.list == list && *drag.rows == rows);
        let dragging = drag.is_some();
        let order = Rc::new(drag.map_or_else(|| (0..rows.len()).collect(), |drag| drag.order.clone()));
        let layout = Layout { bounds: Rc::new(RefCell::new(vec![None; rows.len()])), rows: Rc::new(rows), scroll };
        self.reorder.list(list).layout = Some(layout.clone());
        OrderView { list, layout, order, dragging }
    }

    pub(super) fn reorder_handle(
        &self,
        id: &str,
        view: &OrderView,
        row: usize,
        name: SharedString,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let view = view.clone();
        let entity = cx.entity().downgrade();
        div()
            .id(format!("mods-drag-{id}"))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(20.))
            .h(px(40.))
            .rounded(px(6.))
            .cursor(CursorStyle::OpenHand)
            .hover(|s| s.bg(theme::white_a(0.06)))
            .tooltip(crate::ui::tooltip_titled(
                tr!("Drag to change the order"),
                tr!("Ctrl-click to select several rows. Shift-click to select a range."),
            ))
            .when(!view.layout.rows[row].layers.is_empty(), |handle| {
                handle.on_drag(HandleDrag { list: view.list }, move |_, _, window, cx| {
                    let count = entity.update(cx, |this, cx| this.start_reorder(&view, row, window, cx)).unwrap_or(1);
                    cx.new(|_| DragChip { name: name.clone(), count })
                })
            })
            .child(icon(Icon::DragIndicator, px(18.), theme::text_dim()))
    }

    pub(super) fn order_row(
        &mut self,
        view: &OrderView,
        index: usize,
        position: usize,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = &view.layout.rows[index].key;
        let selected = self.reorder.list(view.list).selection.keys.contains(key);
        let drag = self.reorder.drag.as_ref().filter(|_| view.dragging);
        let moving = drag.is_some_and(|drag| drag.selected.binary_search(&index).is_ok());
        let bounds = view.layout.bounds.clone();
        let clicked = view.clone();
        let id = SharedString::from(format!("mods-reorder-row-{key}"));
        let row = div()
            .id(id)
            .relative()
            .flex_none()
            .when(position > 0, |row| row.border_t_1().border_color(theme::row_separator()))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.select_order_row(&clicked, index, event.modifiers());
                cx.notify();
            }))
            .child(canvas(move |area, _, _| bounds.borrow_mut()[index] = Some(area), |_, _, _, _| {}).absolute().inset_0());
        let tile = div()
            .rounded(px(theme::R_ITEM))
            .when(selected, |tile| match view.list {
                OrderList::Basic => tile.bg(theme::accent_wash()),
                OrderList::Advanced => tile.bg(theme::accent_alpha(0.18)),
            })
            .when(moving, |tile| tile.opacity(0.42))
            .child(content);
        let tile = match drag.and_then(|drag| drag.shifts.get(&index).map(|&delta| (drag.revision, delta))) {
            Some((revision, delta)) if theme::animations() => tile
                .with_animation(
                    SharedString::from(format!("mods-shift-{key}-{revision}")),
                    Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()),
                    move |tile, t| tile.relative().top(delta * (1. - t)),
                )
                .into_any_element(),
            _ => tile.into_any_element(),
        };
        row.child(tile).into_any_element()
    }

    pub(super) fn order_drop_area(&self, card: Div, view: &OrderView, cx: &mut Context<Self>) -> Stateful<Div> {
        let list = view.list;
        let id = match list {
            OrderList::Basic => "mods-basic-reorder",
            OrderList::Advanced => "mods-advanced-reorder",
        };
        card.id(id).on_drop::<HandleDrag>(cx.listener(move |this, drag: &HandleDrag, window, cx| {
            if drag.list == list {
                this.finish_reorder(list, window, cx);
                cx.stop_propagation();
            }
        }))
    }

    fn select_order_row(&mut self, view: &OrderView, row: usize, modifiers: Modifiers) {
        if self.reorder.drag.is_some() || view.layout.rows[row].layers.is_empty() {
            return;
        }
        self.reorder.list(view.list).selection.click(&view.layout.rows, row, modifiers);
    }

    fn start_reorder(&mut self, view: &OrderView, source: usize, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let rows = view.layout.rows.clone();
        let key = &rows[source].key;
        if !self.reorder.list(view.list).selection.keys.contains(key) {
            self.select_order_row(view, source, Modifiers::default());
        }
        let keys = &self.reorder.list(view.list).selection.keys;
        let layers: HashSet<_> = rows.iter().filter(|r| keys.contains(&r.key)).flat_map(|r| r.layers.iter().cloned()).collect();
        // Carry expanded descendants with their header in the live preview.
        let selected: Vec<_> = (0..rows.len()).filter(|&i| rows[i].layers.iter().all(|l| layers.contains(l))).collect();
        let count = layers.len();
        let order = (0..rows.len()).collect();
        self.reorder.drag = Some(Drag {
            list: view.list,
            rows,
            source,
            selected,
            layers,
            order,
            insertion: None,
            shifts: HashMap::new(),
            revision: 0,
            last_frame: Instant::now(),
        });
        self.reorder_frame(window, cx);
        cx.notify();
        count
    }

    fn reorder_frame(&self, window: &Window, cx: &Context<Self>) {
        let entity = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            entity
                .update(cx, |this, cx| {
                    if this.reorder.drag.is_none() {
                        return;
                    }
                    if !cx.has_active_drag() {
                        this.reorder.cancel();
                        cx.notify();
                        return;
                    }
                    if cx.active_drag_cursor_style() != Some(CursorStyle::ClosedHand) {
                        cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
                    }
                    this.preview_reorder(window.mouse_position(), true, cx);
                    this.reorder_frame(window, cx);
                })
                .ok();
        });
    }

    fn preview_reorder(&mut self, pointer: Point<Pixels>, autoscroll: bool, cx: &mut Context<Self>) {
        let Some(list) = self.reorder.drag.as_ref().map(|drag| drag.list) else { return };
        let Some(layout) = self.reorder.list(list).layout.clone() else { return };
        let Some(drag) = self.reorder.drag.as_mut() else { return };
        if *drag.rows != *layout.rows {
            self.reorder.cancel();
            cx.notify();
            return;
        }
        let bounds = layout.bounds.borrow();
        let viewport = layout.scroll.bounds();
        let Some(source) = bounds[drag.source] else { return };
        let now = Instant::now();
        let dt = now.duration_since(drag.last_frame).as_secs_f32().min(0.05);
        drag.last_frame = now;
        if pointer.x < source.left() || pointer.x > source.right() || !viewport.contains(&pointer) {
            return;
        }
        if autoscroll {
            let offset = layout.scroll.offset();
            let speed = scroll_speed(pointer.y, viewport.top(), viewport.bottom());
            let y = (offset.y + speed * dt).clamp(-layout.scroll.max_offset().y, px(0.));
            if y != offset.y {
                layout.scroll.set_offset(point(offset.x, y));
                cx.notify();
            }
        }
        if drag.insertion.is_none() && source.contains(&pointer) {
            return;
        }
        let targets = drag
            .order
            .iter()
            .copied()
            .filter(|&i| drag.selected.binary_search(&i).is_err() && drag.rows[i].anchors.iter().all(|id| !drag.layers.contains(id)));
        let insertion = insertion_at(targets.filter_map(|i| bounds[i].map(|b| (i, b.center().y))), pointer.y);
        if insertion == drag.insertion {
            return;
        }
        let Some(insertion) = insertion else { return };
        let order = preview_order(drag.rows.len(), &drag.selected, insertion);
        let Some(mut top) = drag.order.first().and_then(|&i| bounds[i]).map(|b| b.top()) else { return };
        let mut shifts = HashMap::new();
        for &i in &order {
            if let Some(b) = bounds[i] {
                if drag.selected.binary_search(&i).is_err() && b.top() != top {
                    shifts.insert(i, b.top() - top);
                }
                top += b.size.height;
            }
        }
        self.reorder.revision += 1;
        drag.revision = self.reorder.revision;
        drag.shifts = shifts;
        drag.insertion = Some(insertion);
        drag.order = order;
        cx.notify();
    }

    fn finish_reorder(&mut self, list: OrderList, window: &Window, cx: &mut Context<Self>) {
        self.preview_reorder(window.mouse_position(), false, cx);
        let Some(drag) = self.reorder.drag.take().filter(|drag| drag.list == list) else { return };
        if let Some(insertion) = drag.insertion.filter(|_| !drag.order.iter().copied().eq(0..drag.rows.len())) {
            let key = self.key.clone();
            let moving: Vec<_> = drag.layers.into_iter().collect();
            let anchors = &drag.rows[insertion.row].anchors;
            if let Some((old, new)) =
                self.service.update(cx, |service, cx| service.move_layers(&key, &moving, anchors, insertion.after, cx))
            {
                self.reorder.history.record(old, new);
                self.reorder.clear_selection(OrderList::Advanced);
            }
        }
        cx.notify();
    }
}

fn scroll_speed(y: Pixels, top: Pixels, bottom: Pixels) -> Pixels {
    let band = px(56.).min((bottom - top) / 2.);
    if band <= px(0.) {
        return px(0.);
    }
    let toward_top = f32::from((top + band - y).max(px(0.))) / f32::from(band);
    let toward_bottom = f32::from((y - bottom + band).max(px(0.))) / f32::from(band);
    px(920. * (toward_top.powi(2) - toward_bottom.powi(2)))
}

fn insertion_at(rows: impl Iterator<Item = (usize, Pixels)>, y: Pixels) -> Option<Insertion> {
    let mut last = None;
    for (row, center) in rows {
        if y < center {
            return Some(Insertion { row, after: false });
        }
        last = Some(Insertion { row, after: true });
    }
    last
}

fn preview_order(count: usize, selected: &[usize], insertion: Insertion) -> Vec<usize> {
    let mut order: Vec<_> = (0..count).filter(|i| selected.binary_search(i).is_err()).collect();
    if let Some(index) = order.iter().position(|&i| i == insertion.row) {
        let index = index + usize::from(insertion.after);
        order.splice(index..index, selected.iter().copied());
    }
    order
}

#[cfg(test)]
mod tests {
    use super::{insertion_at, preview_order, scroll_speed, Insertion, OrderHistory, OrderRow, Selection};
    use gpui_kit::{px, Modifiers};
    use heronite_mods::order::LayerId;

    fn ids(order: &str) -> Vec<LayerId> {
        order.chars().map(|key| LayerId { mod_id: key.to_string(), option: None }).collect()
    }

    #[test]
    fn stacked_moves_undo_and_redo_with_hidden_slots_and_a_new_branch() {
        let mut history = OrderHistory::default();
        let orders = ["abXcd", "dabcX", "bcdaX", "bXcda"];
        for pair in orders.windows(2) {
            history.record(ids(pair[0]), ids(pair[1]));
        }
        let mut actual = ids(orders[3]);
        let mut restore = |current: &[LayerId], next: &[LayerId]| {
            assert_eq!(current, actual);
            actual = next.to_vec();
            true
        };
        for _ in 0..3 {
            assert!(history.step(false, &mut restore));
        }
        assert!(!history.can_step(false));
        assert!(!history.step(true, |_, _| false), "a rejected move must not consume redo");
        for _ in 0..3 {
            assert!(history.step(true, &mut restore));
        }
        assert!(!history.can_step(true));
        assert!(history.step(false, &mut restore));
        assert_eq!(actual, ids(orders[2]));
        history.record(actual, ids("Xabcd"));
        assert!(!history.can_step(true));
        assert!(history.step(false, |_, next| next == ids(orders[2])));
        assert!(history.step(false, |_, next| next == ids(orders[1])));
        assert!(history.invalidate_if_changed(&ids("abcd")));
        assert!(!history.can_step(false) && !history.can_step(true));
    }

    #[test]
    fn history_retains_fifty_moves_and_ignores_no_ops() {
        let mut history = OrderHistory::default();
        let mut current = ids("abc");
        for _ in 0..60 {
            let old = current.clone();
            current.rotate_left(1);
            history.record(old, current.clone());
        }
        for _ in 0..50 {
            assert!(history.step(false, |_, _| true));
        }
        assert!(!history.can_step(false));
        let first = history.orders[0].clone();
        history.record(first.clone(), first);
        for _ in 0..50 {
            assert!(history.step(true, |_, _| true));
        }
        assert!(!history.can_step(true));
    }

    #[test]
    fn layer_search_reveals_nested_matches_and_restores_expansion() {
        let mut reorder = super::Reorder::default();
        let groups = std::collections::HashSet::from(["mod".to_string(), "package".to_string()]);
        reorder.open.insert("mod".to_string());
        reorder.search_groups("armor", &groups);
        assert_eq!(reorder.open, groups);
        reorder.open.remove("package");
        reorder.search_groups("armor", &groups);
        assert!(!reorder.open.contains("package"));
        reorder.search_groups("boots", &groups);
        assert_eq!(reorder.open, groups);
        reorder.search_groups("", &groups);
        assert_eq!(reorder.open, std::collections::HashSet::from(["mod".to_string()]));
    }

    #[test]
    fn filtering_installed_mods_drops_hidden_rows_and_range_anchor() {
        let mut reorder = super::Reorder::default();
        let list = super::OrderList::Basic;
        reorder.basic.selection.keys.extend(["a".to_string(), "b".to_string()]);
        reorder.basic.selection.anchor = Some("b".to_string());
        reorder.retain_visible(list, &["a".to_string()]);
        assert!(reorder.selected(list, "a"));
        assert!(!reorder.selected(list, "b"));
        assert!(reorder.basic.selection.anchor.is_none());
    }

    #[test]
    fn expanding_keeps_group_selection_and_collapsing_drops_hidden_targets() {
        let mut reorder = super::Reorder::default();
        let keys = ["mod", "package", "layer"].map(String::from);
        reorder.select_layers([keys[0].clone()].into_iter(), false);
        reorder.retain_visible(super::OrderList::Advanced, &keys);
        assert!(reorder.selected(super::OrderList::Advanced, "mod"));
        assert_eq!(reorder.advanced.selection.keys.len(), 1);

        reorder.select_layers([keys[1].clone(), keys[0].clone()].into_iter(), false);
        reorder.retain_visible(super::OrderList::Advanced, &keys[..1]);
        assert!(reorder.selected(super::OrderList::Advanced, "mod"));
        assert!(!reorder.selected(super::OrderList::Advanced, "package"));
        assert!(reorder.advanced.selection.anchor.is_none());
    }

    #[test]
    fn overwrite_is_highlighted_but_never_becomes_an_editable_row() {
        let mut reorder = super::Reorder::default();
        let rows = ["a", "b"].map(|key| OrderRow { key: key.to_owned(), layers: ids(key), anchors: Vec::new() });
        reorder.select_layers(std::iter::once("a".into()), true);
        assert!(reorder.overwrite_selected());
        assert_eq!(reorder.advanced.selection.keys.len(), 1);
        assert!(reorder.selected(super::OrderList::Advanced, "a"));
        reorder.advanced.selection.click(&rows, 1, Modifiers::default());
        assert!(!reorder.overwrite_selected());
        reorder.select_layers(std::iter::once("a".into()), true);
        reorder.select_layers(["b".to_owned(), "a".to_owned()].into_iter(), false);
        assert!(!reorder.overwrite_selected());
        reorder.select_layers(std::iter::once("a".into()), true);
        reorder.retain_visible(super::OrderList::Advanced, &["b".to_owned()]);
        assert!(!reorder.overwrite_selected());
    }

    #[test]
    fn conflict_selection_is_replaced_by_normal_clicks_and_can_be_cleared() {
        let mut reorder = super::Reorder::default();
        let rows = ["a", "b", "c", "d"].map(|key| OrderRow { key: key.to_owned(), layers: ids(key), anchors: Vec::new() });
        reorder.select_layers(["a".to_string(), "c".to_string()].into_iter(), false);
        let selection = &mut reorder.advanced.selection;
        assert_eq!(selection.anchor.as_deref(), Some("a"));
        assert_eq!(selection.keys.len(), 2);
        selection.click(&rows, 2, Modifiers { control: true, ..Default::default() });
        assert_eq!(selection.keys.len(), 1);
        assert!(selection.keys.contains("a"));
        selection.click(&rows, 3, Modifiers::default());
        assert_eq!(selection.keys.len(), 1);
        assert!(selection.keys.contains("d"));
        reorder.clear_selection(super::OrderList::Advanced);
        assert!(reorder.advanced.selection.keys.is_empty());
        assert!(reorder.advanced.selection.anchor.is_none());
    }

    #[test]
    fn ctrl_and_shift_select_rows_in_display_order() {
        let rows: Vec<_> = ["base", "empty", "patch", "optional"]
            .into_iter()
            .map(|key| OrderRow {
                key: key.into(),
                layers: (key != "empty").then(|| LayerId { mod_id: key.into(), option: None }).into_iter().collect(),
                anchors: Vec::new(),
            })
            .collect();
        let mut selection = Selection::default();
        selection.click(&rows, 0, Modifiers::default());
        selection.click(&rows, 3, Modifiers { control: true, ..Default::default() });
        assert!(selection.keys.contains("base") && selection.keys.contains("optional"));
        selection.click(&rows, 3, Modifiers { control: true, ..Default::default() });
        assert!(!selection.keys.contains("optional"));
        selection.click(&rows, 0, Modifiers { shift: true, ..Default::default() });
        assert_eq!(selection.keys.len(), 3);
        assert!(!selection.keys.contains("empty"));
    }

    #[test]
    fn a_discontiguous_selection_moves_as_a_block_at_either_edge() {
        let rows = || [(0, px(20.)), (2, px(60.)), (4, px(100.))].into_iter();
        assert_eq!(preview_order(5, &[1, 3], insertion_at(rows(), px(3.)).unwrap()), [1, 3, 0, 2, 4]);
        assert_eq!(preview_order(5, &[1, 3], insertion_at(rows(), px(120.)).unwrap()), [0, 2, 4, 1, 3]);
        assert_eq!(insertion_at(rows(), px(38.)), Some(Insertion { row: 2, after: false }));
    }

    #[test]
    fn drag_scroll_accelerates_toward_both_viewport_edges() {
        let speed = |y| scroll_speed(px(y), px(100.), px(500.));
        assert!(speed(101.) > speed(135.) && speed(135.) > px(0.));
        assert_eq!(speed(300.), px(0.));
        assert!(speed(499.) < speed(465.) && speed(465.) < px(0.));
    }
}
