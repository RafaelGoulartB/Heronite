//! The Collection table shares its groups, row virtualization and details
//! drawer with the other views. The header lives outside the vertical list.

mod cells;
mod header;
mod layout;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::table::{Column, ListColumns};

use super::list_view::ListSurface;
use super::{CollectionMode, CollectionView};
use crate::dialogs::list_columns::ColumnDialog;
use crate::theme;
use layout::{Layout, Slot};

const INSET: f32 = 12.;
const OPTIONS_W: f32 = 38.;
const TICK_W: f32 = 32.;

#[derive(Default)]
pub(super) struct TableState {
    layout: Layout,
    /// Pointer x and column width at the start of a drag.
    resize: Option<(f32, f32)>,
    /// Column highlighted by keyboard traversal.
    cursor: Option<usize>,
    descriptions: cells::Descriptions,
    steam_caches: Option<Vec<std::path::PathBuf>>,
    finding_caches: Option<Task<()>>,
}

impl TableState {
    pub(super) fn clear_cursor(&mut self) {
        self.cursor = None;
    }
}

impl Layout {
    /// Clip moving cells at the frozen title and skip work for offscreen cells.
    fn strip(&self, mut draw: impl FnMut(&Slot) -> AnyElement) -> Div {
        let mut fixed = div().flex().h_full().w(px(self.width)).flex_none().overflow_hidden();
        let mut scrolling = div().relative().flex().h_full().flex_1().min_w_0().overflow_hidden();
        for slot in self.slots.iter().filter(|s| self.visible(s)) {
            let cell = div().flex_none().h_full().w(px(slot.width)).child(draw(slot));
            if slot.left < self.pinned {
                fixed = fixed.child(cell);
            } else {
                scrolling = scrolling.child(cell.absolute().left(px(slot.left - self.pinned - self.offset)).top_0());
            }
        }
        // A shadow at a clipped edge distinguishes a partial value from a
        // shorter number. Keep it off both ends when all the columns fit.
        let shade = |angle| {
            div().absolute().top_0().bottom_0().w(px(12.)).bg(linear_gradient(
                angle,
                linear_color_stop(theme::shadow_a(0.24), 0.),
                linear_color_stop(theme::shadow_a(0.), 1.),
            ))
        };
        fixed.child(
            scrolling
                .when(self.offset > 0., |d| d.child(shade(90.).left_0()))
                .when(self.offset < self.max, |d| d.child(shade(270.).right_0())),
        )
    }
}

impl CollectionView {
    pub(super) fn active_column_sort(&self) -> Option<&Column> {
        let lib = self.lib.as_ref()?;
        self.ui.column_sort.as_ref().filter(|c| c.available(&lib.custom_fields, self.protondb_library_on()))
    }

    pub(super) fn column_label(&self, field: &Column) -> SharedString {
        let fields = self.lib.as_ref().map_or(&[][..], |l| l.custom_fields.fields.as_slice());
        SharedString::from(field.label(fields).to_owned())
    }

    pub(super) fn open_list_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lib) = &self.lib else { return };
        let protondb_on = self.protondb_library_on();
        let columns = ListColumns(self.ui.list_columns.visible(&lib.custom_fields, protondb_on));
        let view = cx.new(|cx| ColumnDialog::new(columns, &lib.custom_fields, protondb_on, window, cx));
        cx.subscribe(&view, |this, _, columns: &ListColumns, cx| {
            let Some(lib) = &this.lib else { return };
            this.ui.list_columns.apply_visible(columns, &lib.custom_fields, this.protondb_library_on());
            this.table.layout = Layout::default();
            this.table.cursor = None;
            this.table.resize = None;
            this.table.descriptions = cells::Descriptions::default();
            this.show_mode(CollectionMode::List, cx);
            this.save_ui();
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &crate::dialogs::DialogEvent, window, cx| {
            if matches!(event, crate::dialogs::DialogEvent::Close) {
                window.focus(&this.focus_handle, cx);
            }
        })
        .detach();
        self.open_dialog(view, cx);
    }

    pub(super) fn render_table(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let radius = theme::r_menu();
        let inset = layout::corner_inset(radius);
        let content = (width - INSET * 2. - inset * 2.).max(1.);
        let tick = if self.sel.active() { TICK_W } else { 0. };
        // Borrow both inner margins from the picker column. The data
        // columns keep their widths and the picker stays centred.
        let options_w = OPTIONS_W - inset * 2.;
        let available = (content - options_w - tick).max(1.);
        let columns =
            self.lib.as_ref().map_or_else(Vec::new, |lib| self.ui.list_columns.visible(&lib.custom_fields, self.protondb_library_on()));
        self.table.layout = Layout::fit(columns, available, self.table.layout.offset);
        if let Some(i) = self.table.cursor {
            self.table.layout.reveal(i);
        }
        if self.ui.list_icons && self.table.layout.shows(&Column::Cover) {
            self.prepare_icon_sources(cx);
        }
        let layout = &self.table.layout;
        let bar =
            crate::ui::horizontal_scrollbar("table-scrollbar", px(-layout.offset), px(layout.max), px(layout.width - layout.pinned), {
                let this = cx.entity().downgrade();
                move |value, _, cx| {
                    this.update(cx, |this, cx| {
                        this.table.clear_cursor();
                        this.table.layout.scroll_to(value);
                        cx.notify();
                    })
                    .ok();
                }
            })
            .map(|bar| {
                div()
                    .relative()
                    .flex_none()
                    .h(px(12.))
                    .ml(px(tick + layout.pinned))
                    .mr(px(options_w))
                    .border_t_1()
                    .border_color(theme::row_separator())
                    .child(bar)
            });
        let header = self.table_header(tick, inset, cx);
        let rows = self.render_list_column(content, ListSurface::Default, cx);
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .mx(px(inset))
            .mb(px(inset))
            .child(div().flex_1().min_h_0().child(rows))
            .children(bar);
        let panel = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(radius))
            .bg(theme::glass_fill_solid())
            .child(header)
            .child(body);
        div().w(px(width)).flex_none().h_full().px(px(INSET)).pb(px(INSET)).child(panel)
    }

    pub(super) fn scroll_columns(&mut self, delta: f32, cx: &mut Context<Self>) {
        let layout = &mut self.table.layout;
        layout.scroll_to(layout.offset + delta);
        self.table.cursor = None;
        cx.notify();
    }

    pub(super) fn table_key(&mut self, ev: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.ui.mode != CollectionMode::List || !self.list_free() || !self.focus_handle.is_focused(window) {
            return false;
        }
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        if m.alt || m.platform || m.function {
            return false;
        }
        if m.control && self.table.cursor.is_some() {
            match ks.key.as_str() {
                "left" if m.shift => return self.resize_focused_column(Some(-12.)),
                "right" if m.shift => return self.resize_focused_column(Some(12.)),
                "backspace" if !m.shift => return self.resize_focused_column(None),
                _ => {}
            }
        }
        if m.shift {
            return false;
        }
        let layout = &self.table.layout;
        let step = match ks.key.as_str() {
            "left" => -1,
            "right" => 1,
            // Releasing Ctrl after moving to a heading must not turn Enter
            // into Play or Install on the selected game.
            "enter" if self.table.cursor.is_some() => {
                let Some(slot) = self.table.cursor.and_then(|i| layout.slots.get(i)) else {
                    self.table.clear_cursor();
                    return true;
                };
                if slot.field.sortable() {
                    self.sort_table(slot.field.clone(), cx);
                }
                return true;
            }
            "escape" if self.table.cursor.take().is_some() => return true,
            _ => {
                self.table.cursor = None;
                return false;
            }
        };
        if m.control || self.table.cursor.is_some() {
            let next = match self.table.cursor {
                Some(i) => layout.slots.get(i.saturating_add_signed(step)),
                None if step < 0 => layout.slots.last(),
                // Start on Title in the default layout. Move left to resize the cover.
                None => layout.slots.iter().find(|s| s.field != Column::Cover).or_else(|| layout.slots.first()),
            };
            if let Some(i) = next.map(|s| s.index) {
                self.table.cursor = Some(i);
            }
        } else if layout.max > 0. {
            self.scroll_columns(step as f32 * 140., cx);
        } else {
            return false;
        }
        true
    }
}
