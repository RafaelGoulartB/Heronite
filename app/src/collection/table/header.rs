use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::table::Column;
use heronite_i18n::tr;

use super::layout::{clamp_width, Slot};
use super::{CollectionView, OPTIONS_W};
use crate::collection::header::Menu;
use crate::collection::view_mode::{focus_ring, SwitchTarget};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{icon, tooltip, NoDragView};

struct ResizeColumn(Column);

impl CollectionView {
    pub(super) fn sort_table(&mut self, field: Column, cx: &mut Context<Self>) {
        // Reverse the order shown by the header even when a saved extension
        // or custom field is unavailable and the built-in sort is in use.
        if self.ext_views.order(&self.ui).is_none() {
            self.ui.set_ext_sort(None);
            if self.active_column_sort().is_none() {
                self.ui.column_sort = None;
            }
        }
        self.ui.sort_by_column(field);
        self.refresh_groups();
        self.scroll_list_to_top();
        self.save_ui();
        cx.notify();
    }

    fn column_width(&mut self, field: &Column, width: Option<f32>) {
        let columns = &mut self.ui.list_columns;
        if let Some(i) = columns.index(field) {
            columns.0[i].width = width.map(|w| clamp_width(field, w).round() as u16);
        }
    }

    pub(super) fn resize_focused_column(&mut self, delta: Option<f32>) -> bool {
        let Some(slot) = self.table.cursor.and_then(|i| self.table.layout.slots.get(i)) else { return false };
        let field = slot.field.clone();
        let width = delta.map(|n| slot.width + n);
        self.column_width(&field, width);
        self.save_ui();
        true
    }

    fn end_column_resize(&mut self) {
        if self.table.resize.take().is_some() {
            self.save_ui();
        }
    }

    fn resize_column_handle(&self, slot: &Slot, cx: &mut Context<Self>) -> Stateful<Div> {
        let field = slot.field.clone();
        let width = slot.width;
        div()
            .id(("resize-column", slot.index))
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(px(7.))
            .cursor_col_resize()
            .block_mouse_except_scroll()
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(theme::accent_alpha(0.15)))
            .child(div().w(px(1.)).h(px(14.)).bg(theme::ink_a(0.14)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.table.clear_cursor();
                    if ev.click_count >= 2 {
                        this.table.resize = None;
                        this.column_width(&field, None);
                        this.save_ui();
                        cx.notify();
                    } else {
                        this.table.resize = Some((f32::from(ev.position.x), width));
                    }
                }),
            )
            .on_drag(ResizeColumn(slot.field.clone()), |_, _, _, cx| cx.new(|_| NoDragView))
    }

    fn column_header(&self, slot: &Slot, cx: &mut Context<Self>) -> AnyElement {
        let field = &slot.field;
        let label = if field == &Column::Cover && self.ui.list_icons { tr!("Game icon").into() } else { self.column_label(field) };
        let sorted = self.ext_views.order(&self.ui).is_none()
            && match self.active_column_sort() {
                Some(active) => active == field,
                None => field.sort_mode() == Some(self.ui.sort),
            };
        let color: Hsla = if sorted { theme::accent().into() } else { theme::text_muted().into() };
        let focused = self.table.cursor == Some(slot.index);
        let title = div()
            .id(("column-label", slot.index))
            .h_full()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(5.))
            .pl(px(10.))
            .pr(px(2.))
            .text_color(color)
            .when(focused, |d| d.bg(theme::accent_tint()))
            .map(|d| {
                if field == &Column::Cover {
                    d.justify_center().pl_0().child(icon(Icon::Image, px(15.), color)).tooltip(tooltip(label))
                } else {
                    let title = d.child(div().min_w_0().truncate().child(label.clone()));
                    if field.sortable() {
                        let tip = tr!("Sort by {name}", name = label.as_ref());
                        let sort = field.clone();
                        title
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::ink_a(0.05)).text_color(theme::text_bright()))
                            .tooltip(tooltip(tip))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.table.cursor = None;
                                this.sort_table(sort.clone(), cx);
                            }))
                    } else {
                        title.tooltip(tooltip(label))
                    }
                }
            })
            .when(sorted, |d| {
                let glyph = if field.descending(self.ui.sort_descending) { Icon::ArrowDownward } else { Icon::ArrowUpward };
                d.child(icon(glyph, px(14.), color))
            });
        div().relative().size_full().flex().pr(px(7.)).child(title).child(self.resize_column_handle(slot, cx)).into_any_element()
    }

    pub(super) fn table_header(&self, tick: f32, inset: f32, cx: &mut Context<Self>) -> Div {
        let options = div()
            .id("table-options")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h_full()
            .w(px(OPTIONS_W - inset * 2.))
            .map(theme::control_corners)
            .cursor_pointer()
            .hover(|s| s.bg(theme::ink_a(0.07)))
            .tooltip(tooltip(tr!("Choose columns…")))
            .child(icon(Icon::Tune, px(17.), theme::text_primary()))
            .when(self.open_menu == Some(Menu::Switch(SwitchTarget::Columns)), |d| d.child(focus_ring()))
            .on_click(cx.listener(|this, _, window, cx| this.open_list_columns(window, cx)));
        div()
            .flex()
            .items_center()
            .flex_none()
            .w_full()
            .h(px(38.))
            // The tint reaches the edges and needs its own rounded top.
            // Hover, keyboard focus and the scrolling shadows stay inside.
            .rounded_t(px(theme::r_menu()))
            .p(px(inset))
            .pl(px(inset + tick))
            .bg(theme::ink_a(0.035))
            .border_b_1()
            .border_color(theme::row_separator())
            .text_size(px(12.5))
            .font_weight(theme::W_500)
            .child(self.table.layout.strip(|s| self.column_header(s, cx)))
            .child(options)
            .on_drag_move::<ResizeColumn>(cx.listener(|this, ev: &DragMoveEvent<ResizeColumn>, _, cx| {
                if let Some((start, width)) = this.table.resize {
                    this.column_width(&ev.drag(cx).0, Some(width + f32::from(ev.event.position.x) - start));
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.end_column_resize()))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.end_column_resize()))
    }
}
