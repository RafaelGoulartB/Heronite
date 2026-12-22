use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::FacetKind;
use heronite_i18n::{tr, trc};

use heronite_data::categories::UNCATEGORIZED;

use super::super::view_filters::{category_label, Only};
use super::super::CollectionView;
use super::choices::{self, Kind};
use super::organize::More;
use super::render::{check, control, control_hover, count_label, dot, hint_text, pill, section_head};
use super::Pick;
use crate::icons::Icon;
use crate::theme;
use crate::ui::dropdown::{menu_item, menu_panel, menu_separator};
use crate::ui::icon;

/// Kinds with a pill of their own in "Filter by"; the others are in its "More" list.
const FILTER_BY: [Kind; 3] = [Kind::Facet(FacetKind::Genre), Kind::Facet(FacetKind::Store), Kind::Status];
/// The same in a library with emulated games.
const FILTER_BY_EMULATED: [Kind; 4] = [Kind::System, Kind::Facet(FacetKind::Genre), Kind::Facet(FacetKind::Store), Kind::Status];

pub(super) const CATEGORY_ROWS: usize = 5;
const CHIP_GAP: f32 = 6.;

/// The end of the first rows of a wrapping row of chips.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RowsCut {
    height: f32,
    /// Chips in them (the first ones, in order).
    shown: usize,
}

fn rows_cut(bounds: &[Bounds<Pixels>], rows: usize) -> Option<RowsCut> {
    if rows == 0 {
        return None;
    }
    let first = bounds.iter().map(|b| f32::from(b.top())).reduce(f32::min)?;
    let mut tops: Vec<f32> = Vec::new();
    for b in bounds {
        let top = f32::from(b.top());
        if !tops.iter().any(|t| (t - top).abs() < 1.) {
            tops.push(top);
        }
    }
    if tops.len() <= rows {
        return None;
    }
    tops.sort_by(f32::total_cmp);
    let last = tops[rows - 1];
    let in_rows = |b: &&Bounds<Pixels>| f32::from(b.top()) < last + 1.;
    let bottom = bounds.iter().filter(in_rows).map(|b| f32::from(b.bottom())).reduce(f32::max)?;
    Some(RowsCut { height: bottom - first, shown: bounds.iter().filter(in_rows).count() })
}

impl CollectionView {
    /// A block's title: a short bold word and a line to the panel's edge.
    pub(super) fn vm_block_head(&self, label: &'static str) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(4.))
            .text_size(px(12.5))
            .font_weight(theme::W_BOLD)
            .text_color(theme::text_primary())
            .child(label)
            .child(div().flex_1().h(px(1.)).bg(theme::ink_a(0.08)))
    }

    pub(super) fn vm_categories(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        let entries = self.category_entries();
        let manage = div()
            .id("vm-cats-manage")
            .cursor_pointer()
            .text_color(theme::accent())
            .hover(|s| s.text_color(theme::text_bright()))
            .child(tr!("Manage…"))
            .on_click(cx.listener(|this, _, window, cx| this.open_manage_categories(window, cx)));
        let chip = |id: ElementId, on: bool| {
            pill(id, d).when(on, |s| s.bg(theme::accent_tint()).border_color(theme::accent_tint_border()).text_color(theme::text_bright()))
        };
        // Chip `i`: a category of `entries`, or "Uncategorized" after them.
        let uncategorized = !self.categories.is_empty();
        let count = entries.len() + usize::from(uncategorized);
        let picks: Vec<bool> = entries
            .iter()
            .map(|c| self.category_on(&c.r))
            .chain(uncategorized.then(|| self.ui.categories.contains(UNCATEGORIZED)))
            .collect();
        let make = |i: usize, id: ElementId| -> Stateful<Div> {
            let Some(c) = entries.get(i) else {
                return chip(id, picks[i])
                    .child(icon(Icon::Label, px(13.), theme::text_muted()))
                    .child(category_label(UNCATEGORIZED))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_category_filter(UNCATEGORIZED, cx)));
            };
            let r = c.r.clone();
            chip(id, picks[i])
                .child(if c.smart() {
                    icon(Icon::AutoAwesome, px(13.), c.colour).into_any_element()
                } else {
                    dot(c.colour).into_any_element()
                })
                .child(div().min_w_0().truncate().child(c.name.clone()))
                .child(count_label(self.category_count(&c.r)))
                .when(c.smart(), |el| {
                    el.tooltip(crate::ui::tooltip(tr!("Smart category: games join and leave it as they match its rules.")))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_category_ref(&r, cx)))
        };
        let chips: Vec<Stateful<Div>> =
            (0..count).map(|i| make(i, if i < entries.len() { ("vm-cat", i).into() } else { "vm-cat-none".into() })).collect();
        // A smart category's rules cannot read what an extension publishes.
        let picked = self.ui.categories.len() + self.ui.smart_groups.len() + self.ui.ext_filters.len();
        let save = (self.ui.active_filters() > picked).then(|| {
            div()
                .id("vm-cats-save")
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(4.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(theme::accent())
                .hover(|s| s.text_color(theme::text_bright()))
                .child(icon(Icon::AutoAwesome, px(13.), theme::accent()))
                .child(tr!("Save filters as smart category…"))
                .on_click(cx.listener(|this, _, window, cx| this.save_filters_as_group(window, cx)))
        });
        let measured = self.view_menu.cats_cut.clone();
        let cut = measured.get();
        let all = self.view_menu.cats_all;
        let folded = cut.filter(|_| !all);
        let wrap = (count > 0).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(px(CHIP_GAP))
                .children(chips)
                .on_children_prepainted(move |bounds, window, _| {
                    let rows = rows_cut(&bounds, CATEGORY_ROWS);
                    if measured.get() != rows {
                        measured.set(rows);
                        window.request_animation_frame();
                    }
                })
                .when_some(folded, |el, c| el.max_h(px(c.height)).overflow_hidden())
        });
        let cut_picks: Vec<usize> = folded.map(|c| (c.shown..count).filter(|i| picks[*i]).collect()).unwrap_or_default();
        let picked_after = (!cut_picks.is_empty())
            .then(|| div().flex().flex_wrap().gap(px(CHIP_GAP)).children(cut_picks.into_iter().map(|i| make(i, ("vm-cat-cut", i).into()))));
        let more = cut.is_some().then(|| {
            div()
                .id("vm-cats-more")
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(4.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(theme::accent())
                .hover(|s| s.text_color(theme::text_bright()))
                .child(if all { tr!("Show fewer").to_string() } else { tr!("Show all ({count})", count = count) })
                .child(
                    icon(Icon::ExpandMore, px(14.), theme::accent())
                        .when(all, |i| i.with_transformation(Transformation::rotate(percentage(0.5)))),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.view_menu.cats_all = !this.view_menu.cats_all;
                    cx.notify();
                }))
        });
        let empty = entries.is_empty().then(|| {
            hint_text(tr!("Sort games your own way: pick them by hand, or let a smart category gather them by its rules.")).px(px(4.))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(d.head_gap))
            .child(section_head(tr!("Categories")).child(manage))
            .children(empty)
            .children(wrap)
            .children(picked_after)
            .children(more)
            .children(save)
    }

    /// "Include hidden", in the Show row's title.
    pub(super) fn vm_include_hidden(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.ui.show_hidden;
        div()
            .id("vm-hidden")
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(if on { theme::text_bright() } else { theme::text_muted().into() })
            .hover(|s| s.text_color(theme::text_bright()))
            .child(check(on).size(px(15.)))
            .child(tr!("Include hidden"))
            .on_click(cx.listener(|this, _, _, cx| this.apply_pick(&Pick::Hidden, cx)))
    }

    /// The "Only" switches, one pill each (accent while on).
    pub(super) fn vm_only(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        let pills =
            [(Only::Favourites, Icon::Star), (Only::Updates, Icon::Update), (Only::Offline, Icon::WifiOff)].into_iter().map(|(o, ic)| {
                let on = self.only_on(o);
                pill(("vm-only", o as usize), d)
                    .when(on, |s| s.bg(theme::accent_tint()).border_color(theme::accent_tint_border()).text_color(theme::text_bright()))
                    .child(icon(ic, px(14.), if on { theme::accent() } else { theme::text_muted() }))
                    .child(o.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&Pick::Only(o), cx)))
            });
        div()
            .flex()
            .flex_col()
            .gap(px(d.head_gap))
            .child(section_head(tr!("Only")))
            .child(div().flex().flex_wrap().gap(px(6.)).children(pills))
    }

    fn filter_by_kinds(&self) -> &'static [Kind] {
        if self.game_extras.systems.is_empty() {
            &FILTER_BY
        } else {
            &FILTER_BY_EMULATED
        }
    }

    pub(super) fn vm_filter_by(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        let pills = self.filter_by_kinds().iter().copied().enumerate().map(|(i, kind)| {
            pill(("vm-filter-by", i), d).child(icon(kind.icon(), px(14.), theme::text_muted())).child(kind.label()).on_click(cx.listener(
                move |this, _, window, cx| {
                    let text = choices::scoped_query(kind, "");
                    this.set_view_query(&text, window, cx);
                },
            ))
        });
        let pills: Vec<_> = pills.collect();
        let open = self.view_menu.more == Some(More::Filters);
        let more = pill("vm-filter-more", d)
            .when(open, |s| s.bg(control_hover()))
            .text_color(theme::accent())
            .child(tr!("More"))
            .child(icon(Icon::ExpandMore, px(15.), theme::accent()))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_more(More::Filters, cx)));
        let list = open.then(|| self.vm_filter_more_list(cx));
        let ages = (self.view_menu.ages_open || self.ui.age.is_active()).then(|| self.vm_age(cx));
        div()
            .flex()
            .flex_col()
            .gap(px(d.head_gap))
            .child(section_head(tr!("Filter by")))
            .child(div().flex().flex_wrap().gap(px(6.)).children(pills).child(div().relative().flex_none().child(more).children(list)))
            .children(ages)
    }

    fn vm_filter_more_list(&self, cx: &mut Context<Self>) -> Div {
        let pills = self.filter_by_kinds();
        let kinds =
            Kind::ALL.into_iter().filter(|k| !matches!(k, Kind::Only | Kind::Group | Kind::Category | Kind::Ext) && !pills.contains(k));
        let mut list = div().flex().flex_col().gap(px(2.));
        for (i, kind) in kinds.enumerate() {
            list = list.child(
                menu_item(("vm-filter-kind", i), false)
                    .child(icon(kind.icon(), px(16.), theme::text_muted()))
                    .child(div().flex_1().child(kind.label()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view_menu.more = None;
                        let text = choices::scoped_query(kind, "");
                        this.set_view_query(&text, window, cx);
                    })),
            );
        }
        let ages_on = self.view_menu.ages_open || self.ui.age.is_active();
        list = list.child(menu_separator()).child(
            menu_item("vm-filter-ages", ages_on)
                .child(icon(Icon::AccountCircle, px(16.), theme::text_muted()))
                .child(div().flex_1().child(tr!("Ages up to")))
                .when(ages_on, |d| d.child(icon(Icon::Check, px(15.), theme::accent())))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.view_menu.more = None;
                    this.view_menu.ages_open = true;
                    cx.notify();
                })),
        );
        self.hung_list("vm-filter-more-list", list, self.vm_density().pill_h, false, cx)
    }

    /// A "More" list of `items` (a column of menu rows) under the element it
    /// opens from (`below` px tall), lined up with its right or left edge.
    /// When the window has no room under that element the list opens above
    /// it; when it fits on neither side it takes the roomier one and scrolls.
    pub(super) fn hung_list(&self, id: &'static str, items: Div, below: f32, right: bool, cx: &mut Context<Self>) -> Div {
        let fits = self.view_menu.more_fits.clone();
        let cap = fits.get().unwrap_or(self.view_menu.room).min(self.view_menu.room).max(MORE_MIN_H);
        let scroll = &self.view_menu.more_scroll;
        let items = items.id((id, 0usize)).max_h(px(cap - MORE_PANEL_EDGES)).overflow_y_scroll().track_scroll(scroll);
        let items = crate::ui::with_scrollbar(div().child(items), "vm-more-scrollbar", scroll, 0., 0.);
        let panel = div()
            .id(id)
            // The gap to the element, on whichever side the list opens.
            .py(px(MORE_GAP))
            .occlude()
            .on_hover(cx.listener(|this, hovered: &bool, _, _| this.view_menu.more_hovered = *hovered))
            // The rows scroll inside the panel, whose glass layers stay put.
            .child(menu_panel(MORE_W).w(px(MORE_W)).child(items));
        let (corner, spot) = if right { (Anchor::TopRight, div().right_0()) } else { (Anchor::TopLeft, div().left_0()) };
        // `anchored` flips the list to end at the spot (the element's top)
        // when it does not fit below the element.
        let list = anchored().anchor(corner).offset(point(px(0.), px(below))).child(panel);
        // The height the list may take on the roomier side of the element.
        let view = cx.entity_id();
        let measure = canvas(
            move |bounds, window, cx| {
                let top = f32::from(bounds.origin.y);
                let window_h = f32::from(window.viewport_size().height);
                let room = |space: f32| (space - 2. * MORE_GAP - MORE_MARGIN).floor();
                let h = room(window_h - top - below).max(room(top));
                if fits.replace(Some(h)) != Some(h) {
                    cx.notify(view);
                }
            },
            |_, _, _, _| {},
        );
        spot.absolute().top_0().child(measure).child(deferred(list).with_priority(40))
    }

    pub(super) fn vm_manage_button(&self, cx: &mut Context<Self>) -> Div {
        let open = self.view_menu.more == Some(More::Manage);
        let button = div()
            .id("vm-manage")
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(26.))
            .px(px(9.))
            .rounded_full()
            .map(control)
            .when(open, |s| s.bg(control_hover()))
            .cursor_pointer()
            .hover(|s| s.bg(control_hover()))
            .text_color(theme::text_primary())
            .child(icon(Icon::Settings, px(14.), theme::text_muted()))
            .child(tr!("Manage"))
            .child(icon(Icon::ExpandMore, px(14.), theme::text_dim()))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_more(More::Manage, cx)));
        let list = open.then(|| {
            let close = |this: &mut Self| {
                this.view_menu.more = None;
                this.open_menu = None;
            };
            let mut list = menu_panel(220.).w(px(220.)).child(
                menu_item("vm-manage-statuses", false)
                    .child(icon(Icon::Flag, px(16.), theme::text_muted()))
                    .child(tr!("Statuses…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this);
                        this.open_manage_statuses(window, cx);
                    })),
            );
            list = list.child(
                menu_item("vm-manage-categories", false)
                    .child(icon(Icon::Label, px(16.), theme::text_muted()))
                    .child(tr!("Manage categories…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this);
                        this.open_manage_categories(window, cx);
                    })),
            );
            list = list.child(
                menu_item("vm-manage-fields", false)
                    .child(icon(Icon::CallMerge, px(16.), theme::text_muted()))
                    .child(tr!("Library fields…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this);
                        this.open_manage_fields(None, window, cx);
                    })),
            );
            let versions = self.lib.as_ref().map_or(0, |l| l.copies.versions.len());
            if versions > 0 && self.ui.group_copies {
                list = list.child(
                    menu_item("vm-manage-versions", false)
                        .child(icon(Icon::SportsEsports, px(16.), theme::text_muted()))
                        .child(div().flex_1().child(tr!("Group ROM versions…")))
                        .child(count_label(versions))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            close(this);
                            this.open_merge_versions(cx);
                        })),
                );
            }
            if !self.ui.saved_views.is_empty() {
                list = list.child(
                    menu_item("vm-manage-presets", false)
                        .child(icon(Icon::Edit, px(16.), theme::text_muted()))
                        .child(tr!("Edit presets…"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_menu.more = None;
                            this.view_menu.editing = true;
                            cx.notify();
                        })),
                );
            }
            popover("vm-manage-list", list, |el| el.bottom(relative(1.)).right_0().pb(px(4.)), cx)
        });
        div().relative().child(button).children(list)
    }
}

/// Width of a "More" list.
const MORE_W: f32 = 240.;
/// Height of a "More" list's panel around its rows: its padding and border.
const MORE_PANEL_EDGES: f32 = 14.;
/// Space between a "More" list and the element it opens from.
const MORE_GAP: f32 = 4.;
/// Space a "More" list keeps from the window's edge.
const MORE_MARGIN: f32 = 8.;
/// A "More" list is never cut shorter than this, however small the window.
const MORE_MIN_H: f32 = 120.;

/// A list floating over the menu: a click in it is not outside the menu.
fn popover(id: &'static str, list: Div, place: impl FnOnce(Stateful<Div>) -> Stateful<Div>, cx: &mut Context<CollectionView>) -> Deferred {
    let el = div().id(id).absolute().occlude().on_hover(cx.listener(|this, hovered: &bool, _, _| this.view_menu.more_hovered = *hovered));
    deferred(place(el).child(list)).with_priority(40)
}

/// The word over the "Filter" block.
pub(super) fn filter_block() -> &'static str {
    trc!("view menu block", "Filter")
}

/// The word over the "Organize" block.
pub(super) fn organize_block() -> &'static str {
    trc!("view menu block", "Organize")
}
