use crate::ui::input_widget::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{InstallFilter, SortMode};
use heronite_i18n::tr;

use super::super::header::Menu;
use super::super::view_mode::text_width;
use super::super::CollectionView;
use super::blocks::HungList;
use super::choices::{self, Kind, Row};
use super::organize::{sort_direction, sort_short, QUICK_SORTS};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{seg_item, seg_track, tick};
use crate::ui::dropdown::{menu_item, menu_separator, press_catcher};
use crate::ui::heading::group_label;
use crate::ui::{icon, tooltip};

#[derive(Clone, Copy)]
pub(super) struct Density {
    /// The names of the controls are beside them, not over them.
    pub(super) side: bool,
    names_w: f32,
    pub(super) w: f32,
    pub(super) pad: f32,
    pub(super) gap: f32,
    /// Between a section's title and its content.
    pub(super) head_gap: f32,
    /// Height of the Presets select, the segments and the sort direction.
    pub(super) row_h: f32,
    pub(super) seg_px: f32,
    pub(super) text: f32,
    pub(super) pill_h: f32,
    pub(super) pill_px: f32,
}

impl Density {
    const ROOMY: Density = Density {
        side: true,
        names_w: 0.,
        w: 0.,
        pad: 14.,
        gap: 11.,
        head_gap: 6.,
        row_h: 34.,
        seg_px: 9.,
        text: 13.,
        pill_h: 30.,
        pill_px: 11.,
    };
    const COMPACT: Density = Density {
        side: true,
        names_w: 0.,
        w: 0.,
        pad: 12.,
        gap: 9.,
        head_gap: 6.,
        row_h: 32.,
        seg_px: 9.,
        text: 13.,
        pill_h: 28.,
        pill_px: 10.,
    };
    /// A window with no room for the names beside the controls.
    const NARROW: Density = Density {
        side: false,
        names_w: 0.,
        w: 372.,
        pad: 12.,
        gap: 10.,
        head_gap: 5.,
        row_h: 32.,
        seg_px: 6.,
        text: 12.5,
        pill_h: 28.,
        pill_px: 10.,
    };
}

/// The controls' column, more where the sorts or the filters need it.
const CONTROLS_W: f32 = 372.;
/// Between the two columns.
const COLUMN_GAP: f32 = 14.;
/// Between a control and the round button after it.
pub(super) const LINE_GAP: f32 = 8.;
/// Between two pills.
pub(super) const PILL_GAP: f32 = 7.;
/// The icon of an option and the room after it.
pub(super) const OPTION_ICON: f32 = 14.;
pub(super) const OPTION_GAP: f32 = 6.;
/// The arrow of an option with a list.
pub(super) const CHEVRON: f32 = 16.;
const NAME: f32 = 14.5;
const NAME_ICON: f32 = 17.;
const NAME_GAP: f32 = 11.;
const NAME_PAD: f32 = 4.;

/// What a name says under it.
const NOTE: f32 = 11.5;

/// Three lines of filters in the search box.
const QUERY_MAX_H: f32 = 3. * 26. + 2. * 6. + 14.;

/// The two columns of the menu, in the language in use.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Columns {
    names: f32,
    controls: f32,
    /// The sorts have room for their icons; else only the one in use has it.
    pub(super) sort_icons: bool,
}

impl Columns {
    pub(super) const DEFAULT: Self = Self { names: 120., controls: CONTROLS_W, sort_icons: true };

    /// The names take the longest one, or note of the Sort line, and its
    /// icon; the controls, what the sorts or the filters (`kinds`) need on
    /// one line.
    pub(super) fn measured(kinds: &[Kind], window: &Window) -> Self {
        let names = [
            tr!("Presets"),
            tr!("Show"),
            tr!("Only"),
            tr!("Categories"),
            tr!("Filter by"),
            tr!("Ages up to"),
            tr!("Sort"),
            tr!("Group by"),
        ];
        let names = names.into_iter().map(|n| text_width(n, NAME, window));
        let notes = SortMode::ALL.into_iter().flat_map(|m| [sort_direction(m, false), sort_direction(m, true)]);
        let names = names.chain(notes.map(|n| text_width(n, NOTE, window))).fold(0., f32::max).min(150.);
        const MOST: f32 = 460.;
        let d = Density::ROOMY;
        let option = |name: &'static str, pad: f32| text_width(name, d.text, window) + OPTION_ICON + OPTION_GAP + 2. * pad;
        let sort = |m: SortMode| option(sort_short(m), d.seg_px);
        let extra = SortMode::ALL.into_iter().filter(|m| !QUICK_SORTS.contains(m)).map(sort).fold(0., f32::max) + CHEVRON + OPTION_GAP;
        let sorts = QUICK_SORTS.into_iter().map(sort).sum::<f32>() + extra + 12. + LINE_GAP + d.row_h;
        let more = text_width(tr!("More"), d.text, window) + OPTION_GAP + CHEVRON + 2. * d.pill_px + 2.;
        let filters = kinds.iter().map(|k| option(k.label(), d.pill_px) + 2. + PILL_GAP).sum::<f32>() + more;
        Self {
            names: NAME_PAD + NAME_ICON + NAME_GAP + names,
            controls: sorts.max(filters).clamp(CONTROLS_W, MOST).ceil(),
            sort_icons: sorts <= MOST,
        }
    }

    /// The menu with its names beside the controls.
    pub(super) fn width(self, pad: f32) -> f32 {
        self.names + COLUMN_GAP + self.controls + 2. * pad
    }
}

/// The actions listed after the views in their select.
#[derive(Clone, Copy)]
enum ViewAction {
    Save,
    Edit,
}

impl CollectionView {
    pub(super) fn vm_density(&self) -> Density {
        let d = match (self.view_menu.side, self.view_menu.compact) {
            (false, _) => return Density::NARROW,
            // Leave room for the group actions above the footer on a 640 × 480 window.
            (true, true) if self.view_menu.room < 460. => Density { pad: 10., gap: 5., row_h: 30., ..Density::COMPACT },
            (true, true) => Density::COMPACT,
            (true, false) => Density::ROOMY,
        };
        let columns = self.view_menu.columns;
        Density { names_w: columns.names, w: columns.width(d.pad), ..d }
    }

    pub(in crate::collection) fn view_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let searching = !self.view_menu.query.trim().is_empty();
        let d = self.vm_density();
        let body = div()
            .id("vm-body")
            .flex()
            .flex_col()
            .gap(px(d.gap))
            .p(px(d.pad))
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.view_menu.body_scroll)
            .children(searching.then(|| self.vm_results(cx)))
            .when(!searching, |el| {
                el.child(self.vm_views(cx))
                    .child(menu_separator().my_0().flex_none())
                    .child(self.vm_show(cx))
                    .child(self.vm_only(cx))
                    .child(self.vm_categories(cx))
                    .child(self.vm_filter_by(cx))
                    .children(self.vm_extensions(cx))
                    .child(menu_separator().my_0().flex_none())
                    .child(self.vm_sort(d, cx))
                    .child(self.vm_group(d, cx))
            });
        let close_list = cx.listener(|this, _: &(), _, cx| {
            this.view_menu.close_list();
            cx.notify();
        });
        crate::ui::glass::glass_panel(theme::R_POPOVER)
            .flex()
            .flex_col()
            .w(px(d.w))
            .max_h(px(self.view_menu.room))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // An open list closes first.
                if this.open_menu == Some(Menu::View) && !this.view_menu.list_open() {
                    this.open_menu = None;
                    cx.notify();
                }
            }))
            .child(self.vm_query_box(cx))
            .child(crate::ui::with_scrollbar(
                div().flex().flex_col().min_h_0().child(body),
                "vm-scrollbar",
                &self.view_menu.body_scroll,
                3.,
                8.,
            ))
            .child(self.vm_footer(cx))
            .children(self.view_menu.list_open().then(|| press_catcher("vm-list-catcher", move |w, cx| close_list(&(), w, cx))))
            .into_any_element()
    }

    fn vm_query_box(&self, cx: &mut Context<Self>) -> Div {
        let tokens = self.view_tokens();
        let menu = &self.view_menu;
        // A filter taken off leaves the others where they are.
        if menu.tokens_seen.replace(tokens.len()) < tokens.len() {
            menu.tokens_scroll.scroll_to_bottom();
        }
        let tokens = tokens.into_iter().enumerate().map(|(i, (kind, c))| {
            let pick = c.pick.clone();
            div()
                .id(("vm-tok", i))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .h(px(26.))
                .pl(px(9.))
                .pr(px(5.))
                .max_w(px(260.))
                .rounded(px(8.))
                .bg(theme::accent_tint())
                .text_size(px(12.5))
                .text_color(theme::text_bright())
                .cursor_pointer()
                .hover(|s| s.bg(theme::accent_tint_border()))
                .children(c.color.map(dot))
                .children(kind.map(|k| div().flex_none().text_color(theme::text_muted()).child(format!("{}:", k.to_lowercase()))))
                .child(div().min_w_0().truncate().child(c.label))
                .child(icon(Icon::Close, px(12.), theme::ink_a(0.7)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.apply_pick(&pick, cx);
                    this.focus_view_search(window, cx);
                }))
        });
        let query = div()
            .id("vm-query")
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .min_h(px(if self.view_menu.compact { 38. } else { 44. }))
            // Many filters: three lines of them, and the others scroll.
            .max_h(px(QUERY_MAX_H))
            .overflow_y_scroll()
            .track_scroll(&menu.tokens_scroll)
            .px(px(10.))
            .py(px(6.))
            .rounded(px(theme::r_input()))
            .bg(theme::input_fill())
            .border_1()
            .border_color(if self.view_menu.focused { theme::input_border_focus() } else { theme::input_border() })
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| this.focus_view_search(window, cx)))
            .child(icon(Icon::FaSearch, px(13.), theme::text_dim()))
            .children(tokens)
            .child(
                div().flex_1().min_w(px(120.)).text_size(px(14.)).text_color(theme::text_bright()).child(Input::new(&self.view_menu.input)),
            );
        let area = div().flex().flex_col().flex_none().m(px(self.vm_density().pad)).mb_0().child(query);
        crate::ui::with_scrollbar(area, "vm-query-scrollbar", &menu.tokens_scroll, 4., 8.)
    }

    fn vm_results(&self, cx: &mut Context<Self>) -> Div {
        let found = self.view_results();
        let mut list = div().flex().flex_col();
        if found.is_empty() {
            let q = self.view_menu.query.trim().to_string();
            list = list.child(
                div()
                    .py(px(18.))
                    .text_center()
                    .text_size(px(13.))
                    .text_color(theme::text_dim())
                    .child(tr!("No filter matches “{query}”", query = q).to_string()),
            );
            list = list.child(div().flex().justify_center().child(self.vm_results_close(cx)));
        }
        let highlight = self.view_menu.highlight;
        let mut n = 0;
        for (i, f) in found.into_iter().enumerate() {
            list = list
                .child(group_label(f.kind.label()).px(px(10.)).pt(px(8.)).pb(px(4.)).when(i == 0, |d| d.child(self.vm_results_close(cx))));
            for row in f.rows {
                let lit = n == highlight;
                list = list.child(self.vm_result_row(n, row, lit, cx));
                n += 1;
            }
        }
        if matches!(choices::parse_query(&self.view_menu.query).0, Some(Kind::Category | Kind::Group)) {
            list = list.child(
                plain_row("vm-manage-cats", false)
                    .hover(|s| s.bg(theme::menu_item_hover()))
                    .child(icon(Icon::Label, px(15.), theme::text_muted()))
                    .child(tr!("Manage categories…"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_manage_categories(window, cx))),
            );
        }
        list
    }

    /// X of the results: empties the box and goes back to the menu.
    fn vm_results_close(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("vm-results-close")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(22.))
            .my(px(-4.))
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.bg(theme::ink_a(0.1)))
            .child(icon(Icon::Close, px(14.), theme::text_muted()))
            .on_click(cx.listener(|this, _, window, cx| this.set_view_query("", window, cx)))
    }

    fn vm_result_row(&self, n: usize, row: Row, lit: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let el = plain_row(("vm-row", n), lit);
        let el = match &row {
            Row::Choice(c) => el
                .child(tick(c.on))
                .children(c.color.map(dot))
                .child(div().flex_1().min_w_0().truncate().when(c.on, |d| d.text_color(theme::text_bright())).child(c.label.clone()))
                .children(c.count.map(count_label))
                .when(c.count == Some(0) && !c.on, |d| d.opacity(0.45)),
            Row::All { kind, matches } => el.text_color(theme::accent()).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(tr!("All {n} in {kind}…", n = matches, kind = kind.label().to_lowercase()).to_string()),
            ),
        };
        el.when(lit, |el| el.child(self.reveal_probe(n == 0)))
            .when(!lit, |el| {
                el.on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                    if ev.position != this.view_menu.pointer {
                        this.view_menu.highlight = n;
                        cx.notify();
                    }
                }))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.view_menu.highlight = n;
                this.activate_row(row.clone(), window, cx);
            }))
    }

    /// Covers the result Enter would pick: the arrow keys bring it into view,
    /// the `first` one with the name of its group.
    fn reveal_probe(&self, first: bool) -> impl IntoElement {
        let (scroll, reveal) = (self.view_menu.body_scroll.clone(), self.view_menu.reveal.clone());
        canvas(
            move |row, window, _| {
                if !reveal.replace(false) {
                    return;
                }
                const MARGIN: Pixels = px(12.);
                let (view, at) = (scroll.bounds(), scroll.offset());
                let y = if first {
                    px(0.)
                } else if row.top() < view.top() + MARGIN {
                    at.y + view.top() + MARGIN - row.top()
                } else if row.bottom() > view.bottom() - MARGIN {
                    at.y - (row.bottom() - view.bottom() + MARGIN)
                } else {
                    return;
                };
                scroll.set_offset(point(at.x, y.min(px(0.))));
                window.request_animation_frame();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn vm_views(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        if !self.view_menu.editing {
            let (presets, naming) = self.vm_views_select(d, cx);
            return menu_line(d, Icon::Bookmark, tr!("Presets"), None, div().flex().flex_col().gap(px(8.)).child(presets).children(naming));
        }
        let done = div()
            .id("vm-views-done")
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(theme::accent())
            .hover(|s| s.text_color(theme::text_bright()))
            .child(tr!("Done"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.view_menu.editing = false;
                this.view_menu.renaming = None;
                cx.notify();
            }));
        let head = line_name(d, Icon::Bookmark, tr!("Presets"), None).child(div().flex_1()).child(done);
        div().flex().flex_col().gap(px(d.head_gap)).child(head).child(self.vm_views_edit(cx))
    }

    fn vm_views_select(&self, d: Density, cx: &mut Context<Self>) -> (Div, Option<Div>) {
        let cards = self.view_cards();
        let current = self.current_view();
        let open = self.view_menu.select_open;
        let trigger = div()
            .id("vm-views-select")
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(d.row_h))
            .pl(px(14.))
            .pr(px(10.))
            .rounded(px(theme::r_input()))
            .bg(theme::input_fill())
            .border_1()
            .border_color(if open { theme::input_border_focus() } else { theme::input_border() })
            .cursor_pointer()
            .text_size(px(14.))
            .text_color(theme::text_primary())
            .children(current.map(|i| dot(cards[i].color)))
            .child(div().flex_1().min_w_0().truncate().child(match current {
                Some(i) => SharedString::from(cards[i].name.clone()),
                None => tr!("Custom").into(),
            }))
            .child(icon(Icon::ExpandMore, px(18.), theme::text_muted()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.view_menu.select_open = !this.view_menu.select_open;
                this.view_menu.more = None;
                this.view_menu.more_fits.set(None);
                this.view_menu.more_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }));
        let list = open.then(|| self.vm_views_list(&cards, current, cx));
        let replacing = self.view_menu.replacing;
        let naming = self.view_menu.naming.as_ref().map(|(input, _)| {
            let row = name_row(input)
                .child(
                    crate::ui::controls::button_sm(
                        "vm-view-save",
                        if replacing { crate::ui::controls::ButtonKind::Danger } else { crate::ui::controls::ButtonKind::Primary },
                        if replacing { tr!("Replace") } else { tr!("Save") },
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.save_named_view(window, cx))),
                )
                .child(
                    icon_button("vm-view-cancel", Icon::Close, true).on_click(cx.listener(|this, _, _, cx| this.cancel_view_naming(cx))),
                );
            let note = replacing.then(|| {
                div()
                    .px(px(12.))
                    .text_size(px(12.))
                    .text_color(theme::danger_text())
                    .child(tr!("A view with this name exists. Replace it with the current filters, or type another name."))
            });
            div().flex().flex_col().gap(px(6.)).child(row).children(note)
        });
        (div().relative().child(trigger).children(list), naming)
    }

    /// The open list of the presets select, as wide as it: the presets
    /// scroll when there are many, what is done with them stays in view.
    fn vm_views_list(&self, cards: &[super::views::ViewCard], current: Option<usize>, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        let mut list = div().flex().flex_col().gap(px(2.));
        for (i, v) in cards.iter().enumerate() {
            let on = current == Some(i);
            let filters = v.filters.clone();
            list = list.child(
                list_item(("vm-view-opt", i), on)
                    .child(dot(v.color))
                    .child(div().flex_1().min_w_0().truncate().child(v.name.clone()))
                    .when(on, |d| d.child(icon(Icon::Check, px(15.), theme::accent())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view_menu.select_open = false;
                        this.apply_view_filters(&filters, cx);
                    })),
            );
        }
        let mut actions = Vec::new();
        if current.is_none() {
            actions.push((ViewAction::Save, Icon::Add, tr!("Save as preset…")));
        }
        if !cards.is_empty() {
            actions.push((ViewAction::Edit, Icon::Edit, tr!("Edit presets…")));
        }
        let mut foot = div().flex().flex_col().gap(px(2.)).when(!cards.is_empty() && !actions.is_empty(), |d| d.child(menu_separator()));
        let foot_h = 10. + LIST_ROW_H * actions.len() as f32;
        for (i, (action, ic, label)) in actions.into_iter().enumerate() {
            foot = foot.child(
                list_item(("vm-view-action", i), false)
                    .child(icon(ic, px(16.), theme::text_muted()))
                    .child(div().flex_1().child(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view_menu.select_open = false;
                        match action {
                            ViewAction::Save => this.start_naming_view(window, cx),
                            ViewAction::Edit => this.view_menu.editing = true,
                        }
                        cx.notify();
                    })),
            );
        }
        let w = if d.side { self.view_menu.columns.controls } else { d.w - 2. * d.pad };
        self.hung_list(HungList { id: "vm-views-list", w, below: d.row_h, right: false, foot: Some((foot, foot_h)) }, list, cx)
    }

    /// One row per view: rename, store the current state, move, delete.
    fn vm_views_edit(&self, cx: &mut Context<Self>) -> Div {
        let len = self.ui.saved_views.len();
        let renaming = self.view_menu.renaming.as_ref().map(|(i, input, _)| (*i, input.clone()));
        let rows = self.view_cards().into_iter().enumerate().map(|(i, v)| {
            let row = div()
                .id(("vm-view-row", i))
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(40.))
                .pl(px(10.))
                .pr(px(4.))
                .rounded(px(theme::r_item()))
                .hover(|s| s.bg(theme::menu_item_hover()))
                .child(dot(v.color));
            match &renaming {
                Some((r, input)) if *r == i => row.child(name_row(input).flex_1()).child(
                    icon_button(("vm-view-ok", i), Icon::Check, true)
                        .on_click(cx.listener(|this, _, window, cx| this.commit_view_rename(window, cx))),
                ),
                _ => row
                    .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).text_color(theme::text_primary()).child(v.name))
                    .child(
                        icon_button(("vm-view-up", i), Icon::ArrowUpward, i > 0)
                            .tooltip(tooltip(tr!("Move up")))
                            .on_click(cx.listener(move |this, _, _, cx| this.move_view(i, true, cx))),
                    )
                    .child(
                        icon_button(("vm-view-down", i), Icon::ArrowDownward, i + 1 < len)
                            .tooltip(tooltip(tr!("Move down")))
                            .on_click(cx.listener(move |this, _, _, cx| this.move_view(i, false, cx))),
                    )
                    .child(
                        icon_button(("vm-view-update", i), Icon::Refresh, true)
                            .tooltip(tooltip(tr!("Store the current filters, sort and grouping in this preset")))
                            .on_click(cx.listener(move |this, _, _, cx| this.update_view(i, cx))),
                    )
                    .child(
                        icon_button(("vm-view-rename", i), Icon::Edit, true)
                            .tooltip(tooltip(tr!("Rename")))
                            .on_click(cx.listener(move |this, _, window, cx| this.start_renaming_view(i, window, cx))),
                    )
                    .child(
                        icon_button(("vm-view-del", i), Icon::DeleteOutline, true)
                            .tooltip(tooltip(tr!("Delete")))
                            .on_click(cx.listener(move |this, _, _, cx| this.delete_view(i, cx))),
                    ),
            }
        });
        let missing = self.missing_default_views().len();
        let restore = (missing > 0).then(|| {
            div()
                .id("vm-views-restore")
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(4.))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(theme::accent())
                .hover(|s| s.text_color(theme::text_bright()))
                .child(icon(Icon::Replay, px(14.), theme::accent()))
                .child(tr!("Restore default presets"))
                .on_click(cx.listener(|this, _, _, cx| this.restore_default_views(cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p(px(4.))
                    .rounded(px(theme::r_card()))
                    .bg(theme::card_fill())
                    .border_1()
                    .border_color(theme::card_border())
                    .children(rows)
                    .when(len == 0, |d| d.child(hint_text(tr!("No presets. Save one from the current filters.")).p(px(8.)))),
            )
            .children(restore)
    }

    fn vm_show(&self, cx: &mut Context<Self>) -> Div {
        let (all, installed) = self.show_counts();
        let items = [
            (InstallFilter::All, super::super::header::install_label(InstallFilter::All), all),
            (InstallFilter::Installed, super::super::header::install_label(InstallFilter::Installed), installed),
            (InstallFilter::Uninstalled, super::super::header::install_label(InstallFilter::Uninstalled), all - installed),
        ];
        let d = self.vm_density();
        let segments = items.into_iter().map(|(f, label, n)| {
            let on = self.ui.install_filter == f;
            seg_item(("vm-show", f as usize), on)
                .flex_auto()
                .px(px(d.seg_px))
                .text_size(px(d.text))
                .child(div().min_w_0().truncate().child(label))
                .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(n.to_string()))
                .on_click(cx.listener(move |this, _, _, cx| this.set_install_filter(f, cx)))
        });
        let track = seg_track("vm-show", d.row_h).children(segments);
        let control =
            div().flex().items_center().gap(px(LINE_GAP)).child(div().flex_1().min_w_0().child(track)).child(self.vm_include_hidden(cx));
        menu_line(d, Icon::Visibility, tr!("Show"), None, control)
    }

    fn vm_footer(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        // A game in several groups (genres, game modes...) counts once.
        let shown = distinct(self.groups.iter().flat_map(|g| g.cards.iter().map(|c| &c.key)));
        let total = self.lib.as_deref().map_or(0, |l| l.games.len());
        let filtered = self.filters_on() > 0 || self.ui.show_hidden;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .px(px(d.pad + NAME_PAD))
            .py(px(if self.view_menu.compact { 8. } else { 10. }))
            .border_t_1()
            .border_color(theme::row_separator())
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child(div().flex_1().child(tr!("{shown} of {total} games", shown, total).to_string()))
            .child(self.vm_manage_button(cx))
            .when(filtered, |d| {
                d.child(
                    div()
                        .id("vm-reset")
                        .cursor_pointer()
                        .text_color(theme::accent())
                        .hover(|s| s.text_color(theme::text_bright()))
                        .child(tr!("Reset all"))
                        .on_click(cx.listener(|this, _, _, cx| this.reset_view_filters(cx))),
                )
            })
    }
}

/// The look of the panel's pills and small buttons: a Glass button's.
pub(super) fn control<E: Styled>(el: E) -> E {
    el.rounded_full().bg(theme::button_fill()).border_1().border_color(theme::button_border())
}

pub(super) fn control_hover() -> Hsla {
    theme::button_fill_hover()
}

/// A round button at the end of a line, as tall as its control. `on`: whether
/// it is, for one that switches something; `None` for one that does something.
pub(super) fn line_button(id: &'static str, d: Density, ic: Icon, on: Option<bool>) -> Stateful<Div> {
    let ink: Hsla = match on {
        Some(true) => theme::accent().into(),
        Some(false) => theme::text_muted().into(),
        None => theme::text_primary().into(),
    };
    let lit = on == Some(true);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(d.row_h))
        .map(control)
        .cursor_pointer()
        .when(lit, |s| s.bg(theme::accent_tint()).border_color(theme::accent_tint_border()))
        .when(!lit, |s| s.hover(|s| s.bg(control_hover())))
        .child(icon(ic, px(16.), ink))
}

/// The icon and the name of a line of the menu, drawn like a row of the ☰
/// menu, with a quiet `note` under the name.
pub(super) fn line_name(d: Density, ic: Icon, name: impl Into<SharedString>, note: Option<SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(NAME_GAP))
        .min_h(px(if d.side { d.row_h } else { 22. }))
        .pl(px(NAME_PAD))
        .child(icon(ic, px(NAME_ICON), theme::text_muted()))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().truncate().text_size(px(NAME)).line_height(px(18.)).text_color(theme::text_primary()).child(name.into()))
                .children(note.map(|n| div().truncate().text_size(px(NOTE)).line_height(px(13.)).text_color(theme::text_muted()).child(n))),
        )
}

/// A line of the menu: its [`line_name`], then `control`, which goes under
/// the name in a narrow window.
pub(super) fn menu_line(d: Density, ic: Icon, name: impl Into<SharedString>, note: Option<SharedString>, control: impl IntoElement) -> Div {
    let name = line_name(d, ic, name, note);
    let control = div().flex_1().min_w_0().child(control);
    if d.side {
        div().flex().items_start().gap(px(COLUMN_GAP)).child(name.w(px(d.names_w))).child(control)
    } else {
        div().flex().flex_col().gap(px(d.head_gap)).child(name).child(control)
    }
}

/// The icon of an option: brighter with the option in use.
pub(super) fn option_icon(ic: Icon, on: bool) -> Svg {
    icon(ic, px(OPTION_ICON), if on { theme::accent() } else { theme::text_muted() })
}

/// The pills of a line, the first ones level with its name.
pub(super) fn pills_line(d: Density) -> Div {
    div().flex().flex_wrap().gap(px(PILL_GAP)).when(d.side, |el| el.py(px((d.row_h - d.pill_h) / 2.)))
}

/// About the height of a [`list_item`] and the gap after it.
const LIST_ROW_H: f32 = 40.;

/// A row of a list opened from the menu, as big as the menu's names.
pub(super) fn list_item(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    menu_item(id, on).text_size(px(14.5))
}

fn hint_text(text: &'static str) -> Div {
    div().text_size(px(13.)).text_color(theme::text_muted()).child(text)
}

/// Rounded name box of a view, followed by the caller's buttons.
fn name_row(input: &Entity<gpui_kit::base::input::InputState>) -> Div {
    div().flex().items_center().gap(px(6.)).child(
        div()
            .flex()
            .flex_1()
            .items_center()
            .h(theme::TOOL_BTN)
            .px(px(12.))
            .rounded_full()
            .bg(theme::search_fill_hover())
            .border_1()
            .border_color(theme::input_border_focus())
            .text_size(px(13.5))
            .child(div().flex_1().child(Input::new(input))),
    )
}

/// 28px round icon button; `enabled: false` greys it out and ignores clicks.
fn icon_button(id: impl Into<ElementId>, ic: Icon, enabled: bool) -> Stateful<Div> {
    let b = div().id(id).flex().flex_none().items_center().justify_center().size(px(28.)).rounded_full();
    if enabled {
        b.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.1))).child(icon(ic, px(16.), theme::text_muted()))
    } else {
        b.opacity(0.3).child(icon(ic, px(16.), theme::text_muted()))
    }
}

/// The shape of a [`pill`], without its colours.
fn pill_shape(id: impl Into<ElementId>, d: Density) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(OPTION_GAP))
        .h(px(d.pill_h))
        .px(px(d.pill_px))
        .max_w_full()
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .text_size(px(d.text))
}

/// Pill of the Only and Filter by rows; `on` while it filters.
pub(super) fn pill(id: impl Into<ElementId>, d: Density, on: bool) -> Stateful<Div> {
    let el = pill_shape(id, d).map(control);
    if on {
        el.bg(theme::accent_tint()).border_color(theme::accent_tint_border()).text_color(theme::text_bright())
    } else {
        el.hover(|s| s.bg(control_hover())).text_color(theme::text_primary())
    }
}

/// A pill that adds something, quieter than the filters around it.
pub(super) fn quiet_pill(id: impl Into<ElementId>, d: Density) -> Stateful<Div> {
    pill_shape(id, d)
        .border_color(theme::ink_a(0.08))
        .text_color(theme::text_muted())
        .hover(|s| s.bg(control_hover()).text_color(theme::text_primary()))
}

/// Results row (its tick, label, count); `lit`: picked by Enter. The pointer
/// moves `lit`, so that only one row is ever lit.
fn plain_row(id: impl Into<ElementId>, lit: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .w_full()
        .px(px(10.))
        .py(px(7.))
        .rounded(px(theme::r_item()))
        .text_size(px(14.))
        .text_color(theme::text_primary())
        .cursor_pointer()
        .when(lit, |d| d.bg(theme::menu_item_hover()))
}

pub(super) fn count_label(n: usize) -> Div {
    div().flex_none().text_size(px(12.)).text_color(theme::text_dim()).child(n.to_string())
}

pub(super) fn dot(color: Rgba) -> Div {
    div().flex_none().size(px(8.)).rounded_full().bg(color)
}

fn distinct<T: std::hash::Hash + Eq>(items: impl Iterator<Item = T>) -> usize {
    items.collect::<std::collections::HashSet<_>>().len()
}
