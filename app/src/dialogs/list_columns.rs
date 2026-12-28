//! The picker edits a draft. Applying it leaves the Collection's filters,
//! group and order alone. Closing or cancelling discards the draft.

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::custom_fields::CustomFields;
use heronite_data::table::{Column, ListColumns};
use heronite_data::text::facet_key;
use heronite_i18n::tr;

use super::DialogEvent;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button, count_badge, icon_button, tick, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps, CHROME_H, LEAD_H};
use crate::ui::fields::{new_input, search_box};
use crate::ui::heading::group_label;
use crate::ui::{icon, tooltip, with_scrollbar};

struct Choice {
    field: Column,
    group: &'static str,
    label: SharedString,
    search: String,
}

struct DragColumn(usize, SharedString);

struct DragLabel(SharedString);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.))
            .py(px(7.))
            .rounded(px(8.))
            .bg(theme::glass_fill_solid())
            .text_size(px(13.))
            .text_color(theme::text_bright())
            .child(self.0.clone())
    }
}

pub struct ColumnDialog {
    columns: ListColumns,
    choices: Vec<Choice>,
    input: Entity<InputState>,
    shown_focus: FocusHandle,
    search: String,
    all: ScrollHandle,
    shown: ScrollHandle,
    /// Keyboard cursor, in the filtered results or the visible columns.
    cursor: Option<usize>,
    ordering: bool,
    _keys: Subscription,
}

impl EventEmitter<ListColumns> for ColumnDialog {}
impl EventEmitter<DialogEvent> for ColumnDialog {}

impl ColumnDialog {
    pub fn new(columns: ListColumns, fields: &CustomFields, protondb_on: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut choices = Vec::new();
        let mut add = |field: Column, group| {
            let label = SharedString::from(field.label(&fields.fields).to_owned());
            let aliases = match field {
                Column::Hltb(_) => " hltb how long to beat",
                Column::ProtonDb => " proton db",
                _ => "",
            };
            let search = facet_key(&format!("{group} {label}{aliases}"));
            choices.push(Choice { field, group, search, label });
        };
        for f in &fields.fields {
            add(Column::Custom(f.id.clone()), tr!("Custom fields"));
        }
        for (group, items) in Column::groups() {
            for field in items.iter().filter(|f| f.available(fields, protondb_on)) {
                add(field.clone(), group);
            }
        }
        let input = new_input(window, cx, "", tr!("Search columns"));
        cx.subscribe(&input, |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.search = facet_key(state.read(cx).value().as_ref());
                this.cursor = (!this.search.is_empty()).then_some(0);
                this.ordering = false;
                this.all.set_offset(Point::default());
                cx.notify();
            }
        })
        .detach();
        // Handle Tab and the arrow keys before the input's bindings. Tab would
        // otherwise focus a field underneath the modal, including game search.
        let weak = cx.entity().downgrade();
        let handle = window.window_handle();
        let keys = cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle() != handle {
                return;
            }
            let Some(view) = weak.upgrade() else { return };
            if view.update(cx, |this, cx| this.on_key(&ev.keystroke, window, cx)) {
                cx.stop_propagation();
            }
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        Self {
            columns,
            choices,
            input,
            shown_focus: cx.focus_handle(),
            search: String::new(),
            all: ScrollHandle::new(),
            shown: ScrollHandle::new(),
            cursor: None,
            ordering: false,
            _keys: keys,
        }
    }

    fn matches(&self) -> impl Iterator<Item = &Choice> {
        self.choices.iter().filter(|c| c.search.contains(&self.search))
    }

    fn toggle(&mut self, field: Column, cx: &mut Context<Self>) {
        let add = self.columns.index(&field).is_none();
        self.columns.toggle(field);
        if add {
            self.shown.scroll_to_bottom();
        } else if self.ordering {
            self.cursor = self.cursor.map(|i| i.min(self.columns.0.len() - 1));
        }
        cx.notify();
    }

    fn move_column(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        self.columns.move_to(from, to);
        self.shown.scroll_to_item(to);
        if self.ordering {
            self.cursor = Some(to);
        }
        cx.notify();
    }

    fn apply(&self, cx: &mut Context<Self>) {
        cx.emit(self.columns.clone());
        cx.emit(DialogEvent::Close);
    }

    fn on_key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = ks.modifiers;
        let len = if self.ordering { self.columns.0.len() } else { self.matches().count() };
        let at = self.cursor.unwrap_or(0);
        match ks.key.as_str() {
            "f" if m.control => {
                self.ordering = false;
                self.input.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all(window, cx);
                });
            }
            "tab" if !(m.control || m.alt || m.platform) => {
                self.ordering = !self.ordering;
                self.cursor = Some(0);
                if self.ordering {
                    window.focus(&self.shown_focus, cx);
                    self.shown.scroll_to_item(0);
                } else {
                    self.input.update(cx, |input, cx| input.focus(window, cx));
                    self.all.scroll_to_item(0);
                }
            }
            "home" | "end" if self.ordering => {
                let to = if ks.key == "home" { 0 } else { len - 1 };
                self.cursor = Some(to);
                if m.alt {
                    self.move_column(at, to, cx);
                }
                self.shown.scroll_to_item(to);
            }
            "up" | "down" if len > 0 => {
                let down = ks.key == "down";
                let to = match self.cursor {
                    None => {
                        if down {
                            0
                        } else {
                            len - 1
                        }
                    }
                    Some(i) => i.saturating_add_signed(if down { 1 } else { -1 }).min(len - 1),
                };
                self.cursor = Some(to);
                if self.ordering {
                    if m.alt {
                        self.move_column(at, to, cx);
                    }
                    self.shown.scroll_to_item(to);
                } else {
                    self.all.scroll_to_item(to);
                }
            }
            "enter" if m.control || self.cursor.is_none() => self.apply(cx),
            "enter" | "delete" | "space" if self.ordering => {
                if let Some(spec) = self.columns.0.get(at) {
                    self.toggle(spec.field.clone(), cx);
                }
            }
            "enter" => {
                let selected = self.matches().nth(at).map(|c| c.field.clone());
                if let Some(field) = selected {
                    self.toggle(field, cx);
                }
            }
            "escape" => cx.emit(DialogEvent::Close),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn choices(&self, cx: &mut Context<Self>) -> Div {
        let mut previous = "";
        let mut list = div().id("choose-fields").overflow_y_scroll().track_scroll(&self.all).flex_1().min_h_0().px(px(6.)).py(px(4.));
        let mut empty = true;
        for (i, choice) in self.matches().enumerate() {
            empty = false;
            let heading = previous != choice.group;
            previous = choice.group;
            let field = choice.field.clone();
            let checked = self.columns.index(&field).is_some();
            let enabled = !checked || self.columns.0.len() > 1;
            let on = !self.ordering && self.cursor == Some(i);
            let item = item_row(("column-choice", i), on)
                .when(enabled, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.toggle(field.clone(), cx))))
                .when(!enabled, |d| d.opacity(0.6))
                .child(tick(checked))
                .tooltip(tooltip(choice.label.clone()))
                .child(div().flex_1().min_w_0().truncate().child(choice.label.clone()));
            list = list.child(div().when(heading, |d| d.child(group_label(choice.group).mx(px(8.)).mt(px(10.)).mb(px(4.)))).child(item));
        }
        let list =
            list.when(empty, |d| d.child(div().p(px(16.)).text_size(px(13.)).text_color(theme::text_muted()).child(tr!("No results"))));
        let search = div().flex().items_center().h(px(38.)).flex_none().child(search_box(&self.input));
        pane(search, list, "column-choices-bar", &self.all)
    }

    fn visible(&self, cx: &mut Context<Self>) -> Div {
        let count = self.columns.0.len();
        let mut list = div()
            .id("visible-fields")
            .track_focus(&self.shown_focus)
            .overflow_y_scroll()
            .track_scroll(&self.shown)
            .flex_1()
            .min_h_0()
            .px(px(6.))
            .py(px(6.));
        for (i, spec) in self.columns.0.iter().enumerate() {
            let field = spec.field.clone();
            let Some(choice) = self.choices.iter().find(|c| c.field == field) else { continue };
            let on = self.ordering && self.cursor == Some(i);
            let up = icon_button(("column-up", i), Icon::ExpandLess, 17., i > 0)
                .tooltip(tooltip(format!("{}  ·  Alt ↑", tr!("Move up"))))
                .when(i > 0, |b| b.on_click(cx.listener(move |this, _, _, cx| this.move_column(i, i - 1, cx))));
            let down = icon_button(("column-down", i), Icon::ExpandMore, 17., i + 1 < count)
                .tooltip(tooltip(format!("{}  ·  Alt ↓", tr!("Move down"))))
                .when(i + 1 < count, |b| b.on_click(cx.listener(move |this, _, _, cx| this.move_column(i, i + 1, cx))));
            let remove = icon_button(("column-remove", i), Icon::Close, 15., count > 1)
                .tooltip(tooltip(tr!("Hide column")))
                .when(count > 1, |b| b.on_click(cx.listener(move |this, _, _, cx| this.toggle(field.clone(), cx))));
            let row = item_row(("shown-column", i), on)
                .h(px(40.))
                .gap(px(1.))
                .pr(px(2.))
                .child(
                    div()
                        .id(("column-grip", i))
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .cursor_grab()
                        .tooltip(tooltip(tr!("Drag to reorder")))
                        .child(icon(Icon::DragIndicator, px(16.), theme::text_dim()))
                        .child(div().min_w_0().truncate().child(choice.label.clone()))
                        .on_drag(DragColumn(i, choice.label.clone()), |drag, _, _, cx| cx.new(|_| DragLabel(drag.1.clone()))),
                )
                .child(up)
                .child(down)
                .child(remove)
                .drag_over::<DragColumn>(|s, _, _, _| s.bg(theme::accent_tint()))
                .on_drop(cx.listener(move |this, drag: &DragColumn, _, cx| this.move_column(drag.0, i, cx)));
            list = list.child(row);
        }
        let title = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(38.))
            .gap(px(9.))
            .pl(px(4.))
            .text_size(px(14.))
            .font_weight(theme::W_BOLD)
            .child(tr!("Visible columns"))
            .child(count_badge(count));
        pane(title, list, "visible-columns-bar", &self.shown)
    }
}

fn item_row(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .w_full()
        .h(px(35.))
        .px(px(8.))
        .gap(px(10.))
        .rounded(px(8.))
        .text_size(px(13.5))
        .when(active, |d| d.bg(theme::accent_tint()))
        .hover(|s| s.bg(theme::menu_item_hover()))
}

fn pane(header: Div, list: Stateful<Div>, bar: &'static str, scroll: &ScrollHandle) -> Div {
    let area = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .bg(theme::card_fill())
        .border_1()
        .border_color(theme::card_border())
        .rounded(px(theme::r_card()))
        .child(list);
    div().flex().flex_col().flex_1().min_w_0().h_full().gap(px(10.)).child(header).child(with_scrollbar(area, bar, scroll, 1., 8.))
}

impl Render for ColumnDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let h = (f32::from(crate::ui::content_size(window).height) * 0.92 - CHROME_H - LEAD_H - 24.).clamp(174., 496.);
        let body = div().flex().w_full().h(px(h)).gap(px(18.)).child(self.choices(cx)).child(self.visible(cx));
        let footer = div()
            .w_full()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(8.))
            .child(button("columns-reset", ButtonKind::Ghost, tr!("Reset to defaults")).on_click(cx.listener(|this, _, window, cx| {
                this.columns = ListColumns::default();
                this.shown.set_offset(Point::default());
                this.cursor = None;
                this.ordering = false;
                this.input.update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
            })))
            .child(div().flex_1())
            .child(
                button("columns-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))),
            )
            .child(
                button("columns-apply", ButtonKind::Primary, tr!("Apply"))
                    .tooltip(tooltip(format!("{}  ·  Ctrl Enter", tr!("Apply"))))
                    .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
            );
        let props = DialogProps::new("list-columns", Icon::ViewList, tr!("List columns"), 766.)
            .lead(tr!("Choose fields on the left. Drag visible columns to change their order."));
        let view = cx.entity().downgrade();
        dialog(props, body.into_any_element(), Some(footer.into_any_element()), move |_, cx| {
            view.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
        })
    }
}
