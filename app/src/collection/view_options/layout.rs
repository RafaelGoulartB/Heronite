//! The "Layout" tab: the list and the details of the active view.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{CoverLabel, Density};
use heronite_data::table::Column;
use heronite_data::ui_state::{DrawerMode, FocusCoverSize, GridAlign, GridArt, GridGap, GridLabel};
use heronite_i18n::{tr, trc};

use super::sliders::LookField;
use super::widgets::{option_row, over, segments, select_button, tile, Pick};
use super::Dropdown;
use crate::collection::{CollectionMode, CollectionView};
use crate::icons::Icon;
use crate::pages::settings::appearance::label_items;
use crate::theme;
use crate::ui::controls::toggle;
use crate::ui::dropdown::menu_separator;

impl CollectionView {
    pub(super) fn layout_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match self.ui.mode {
            CollectionMode::Focus => self.focus_layout_tab(cx),
            CollectionMode::Grid => self.grid_layout_tab(window, cx),
            CollectionMode::List => {
                let columns = super::widgets::link("choose-columns", Icon::Tune, tr!("Choose columns…"))
                    .cursor_pointer()
                    .bg(theme::ink_a(0.07))
                    .hover(|s| s.bg(theme::ink_a(0.12)))
                    .on_click(cx.listener(|this, _, window, cx| this.open_list_columns(window, cx)));
                let mut out = vec![self.look_row("choose", None, option_row(tr!("List columns"), columns))];
                if self.ui.list_columns.index(&Column::Cover).is_some() {
                    let choices = [(false, tr!("Cover")), (true, tr!("Game icon"))];
                    let image = segments("list-image", &choices, self.ui.list_icons, false, cx, |this, icons, cx| {
                        this.ui.list_icons = icons;
                        this.save_ui();
                        cx.notify();
                    });
                    out.push(self.look_row("list-image", None, option_row(tr!("List image"), image)));
                }
                out.push(self.density_row(cx));
                out.push(self.slider_row(LookField::ListRowHeight, tr!("Row height"), window, cx));
                out.extend(self.drawer_rows(cx));
                out
            }
        }
    }

    fn focus_layout_tab(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows = self.ui.focus_list;
        let sizes = [(FocusCoverSize::Small, tr!("Small")), (FocusCoverSize::Medium, tr!("Medium")), (FocusCoverSize::Large, tr!("Large"))];
        let kinds = div()
            .flex()
            .gap(px(8.))
            .child(
                list_option("list-covers", tr!("Covers"), false, !rows)
                    .on_click(cx.listener(|this, _, _, cx| this.set_focus_list(false, cx))),
            )
            .child(list_option("list-rows", tr!("Rows"), true, rows).on_click(cx.listener(|this, _, _, cx| this.set_focus_list(true, cx))));
        let mut out = vec![self.look_row("list-kicker", None, over(tr!("Game list"), None)), self.look_row("list-kinds", None, kinds)];
        if !rows {
            let size = segments("focus-size", &sizes, self.ui.focus_cover_size, false, cx, |this, size, cx| {
                this.ui.focus_cover_size = size;
                this.save_ui();
                this.relayout_cards(cx);
            });
            out.push(self.look_row("list-size", None, option_row(tr!("Cover size"), size)));
        }
        out.push(self.density_row(cx));
        out.push(self.cover_label_row(tr!("Under the cover"), cx));
        out.push(self.group_copies_row(cx));
        out
    }

    fn grid_layout_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let columns: [(Option<u8>, &'static str); 8] = [
            (None, tr!("Auto")),
            (Some(4), "4"),
            (Some(5), "5"),
            (Some(6), "6"),
            (Some(7), "7"),
            (Some(8), "8"),
            (Some(10), "10"),
            (Some(12), "12"),
        ];
        let gaps = [(GridGap::Tight, tr!("Tight")), (GridGap::Normal, tr!("Normal")), (GridGap::Loose, tr!("Loose"))];
        let aligns = [(GridAlign::Start, trc!("alignment", "Start")), (GridAlign::Centre, tr!("Centre"))];
        let labels = [
            (GridLabel::Nothing, trc!("under the cover", "Nothing")),
            (GridLabel::Title, tr!("Title")),
            (GridLabel::Info, tr!("Info")),
            (GridLabel::TitleInfo, tr!("Title and info")),
        ];
        let size = self.slider_row(LookField::GridCover, tr!("Cover size"), window, cx);
        let columns = segments("grid-columns", &columns, self.ui.grid_columns, false, cx, |this, n, cx| {
            this.ui.grid_columns = n;
            this.save_ui();
            this.relayout_cards(cx);
        });
        let gap = segments("grid-gap", &gaps, self.ui.grid_gap, false, cx, |this, gap, cx| {
            this.ui.grid_gap = gap;
            this.save_ui();
            this.relayout_cards(cx);
        });
        let align = segments("grid-align", &aligns, self.ui.grid_align, false, cx, |this, align, cx| {
            this.ui.grid_align = align;
            this.save_ui();
            cx.notify();
        });
        let label = segments("grid-label", &labels, self.ui.grid_label, false, cx, |this, label, cx| {
            this.ui.grid_label = label;
            this.save_ui();
            this.relayout_cards(cx);
        });
        let mut out = vec![
            size,
            self.look_row("columns", None, option_row(tr!("Columns"), columns)),
            self.look_row("gap", None, option_row(tr!("Spacing"), gap)),
            self.density_row(cx),
            self.look_row("line-1", None, menu_separator().my_0()),
            self.look_row("label", None, option_row(tr!("Under the cover"), label)),
        ];
        if self.ui.grid_label.info() {
            out.push(self.cover_label_row(tr!("Info shows"), cx));
        }
        out.push(self.look_row("align", None, option_row(tr!("Alignment"), align)));
        out.extend(self.drawer_rows(cx));
        out
    }

    fn drawer_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let drawers = [(DrawerMode::Reflow, tr!("Push")), (DrawerMode::Overlay, tr!("Overlay")), (DrawerMode::Bar, tr!("Bar"))];
        let drawer = segments("grid-drawer", &drawers, self.grid_policy().drawer, false, cx, |this, mode, cx| {
            this.ui.grid_drawer_mode = Some(mode);
            this.save_ui();
            this.relayout_cards(cx);
        });
        let arts = [
            (GridArt::Auto, tr!("Banner")),
            (GridArt::Cinema, "21:9"),
            (GridArt::Wide, "16:9"),
            (GridArt::Screen, "16:10"),
            (GridArt::Whole, trc!("a picture, not cropped", "Whole")),
        ];
        let art = segments("grid-art", &arts, self.ui.grid_art, false, cx, |this, art, cx| {
            this.ui.grid_art = art;
            this.save_ui();
            cx.notify();
        });
        let open = option_row(tr!("Open details on select"), toggle("grid-open-sw", self.ui.grid_open_on_select, false))
            .id("grid-open")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_open_on_select(!this.ui.grid_open_on_select);
                this.save_ui();
                cx.notify();
            }));
        vec![
            self.look_row("line-2", None, menu_separator().my_0()),
            self.look_row("drawer", None, option_row(tr!("Details drawer"), drawer)),
            self.look_row("art", None, option_row(tr!("Details picture"), art)),
            self.look_row("open", None, open),
            self.group_copies_row(cx),
        ]
    }

    fn density_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let density = [(Density::Comfortable, tr!("Comfortable")), (Density::Compact, tr!("Compact"))];
        let a = theme::appearance();
        let list = self.ui.mode == CollectionMode::List;
        let active = (!list || a.list_row_height.is_none()).then_some(a.density);
        let control = segments("cover-density", &density, active, false, cx, move |this, v, cx| {
            this.set_look(
                |a| {
                    a.density = v;
                    if list {
                        a.list_row_height = None;
                    }
                },
                cx,
            );
            this.relayout_cards(cx);
        });
        self.look_row("density", None, option_row(tr!("Density"), control))
    }

    /// The line under the covers. The grid says apart whether its titles show.
    fn cover_label_row(&mut self, label: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let grid = self.ui.mode == CollectionMode::Grid;
        let mut current = theme::appearance().cover_label;
        if grid && matches!(current, CoverLabel::Title | CoverLabel::Nothing) {
            current = CoverLabel::Playtime;
        }
        let items = label_items().into_iter().filter(|(l, _)| !grid || !matches!(l, CoverLabel::Title | CoverLabel::Nothing));
        let choices = items
            .clone()
            .map(|(l, name)| {
                let pick: Pick = Rc::new(move |this, _, cx| {
                    this.set_look(|a| a.cover_label = l, cx);
                    this.relayout_cards(cx);
                });
                (SharedString::from(name), l == current, pick)
            })
            .collect();
        let name = items.clone().find(|(l, _)| *l == current).map_or("", |(_, name)| name);
        let control = self.look_select(Dropdown::CoverLabel, select_button("cover-label", name), choices, cx);
        self.look_row("cover-label", None, option_row(label, control))
    }

    fn group_copies_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let row = option_row(tr!("Group copies of a game"), toggle("group-copies-sw", self.ui.group_copies, false))
            .id("group-copies")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.set_group_copies(!this.ui.group_copies, cx)));
        self.look_row("group-copies", None, row)
    }

    pub(super) fn set_open_on_select(&mut self, on: bool) {
        self.ui.grid_open_on_select = on;
        self.grid.drawer_closed = !on;
    }
}

fn list_option(id: &'static str, label: &'static str, rows: bool, active: bool) -> Stateful<Div> {
    tile(id, active).when(!active, |d| d.text_color(theme::text_primary())).child(list_sketch(rows, active)).child(label)
}

fn list_sketch(rows: bool, active: bool) -> Div {
    let mark: Hsla = if active { Hsla { a: 0.8, ..theme::accent().into() } } else { theme::ink_a(0.35) };
    let cell = || div().flex_1().rounded(px(1.)).bg(mark);
    let column = if rows {
        div().flex().flex_col().gap(px(3.)).children((0..4).map(|_| div().h(px(3.)).rounded(px(1.)).bg(mark)))
    } else {
        div().flex().flex_col().gap(px(2.)).children((0..2).map(|_| div().flex().flex_1().gap(px(2.)).child(cell()).child(cell())))
    };
    div()
        .flex()
        .gap(px(3.))
        .w(px(64.))
        .h(px(38.))
        .p(px(4.))
        .rounded(px(5.))
        .bg(theme::ink_a(0.06))
        .child(column.w(px(20.)))
        .child(div().flex_1().rounded(px(3.)).bg(theme::ink_a(0.12)))
}
