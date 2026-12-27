use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::FacetKind;
use heronite_i18n::tr;

use heronite_data::categories::UNCATEGORIZED;

use super::super::view_filters::{category_label, Only};
use super::super::CollectionView;
use super::choices::{self, Kind};
use super::organize::More;
use super::render::{
    control, control_hover, count_label, dot, line_button, list_item, menu_line, option_icon, pill, pills_line, quiet_pill, CHEVRON,
    LINE_GAP, PILL_GAP,
};
use super::Pick;
use crate::icons::Icon;
use crate::theme;
use crate::ui::dropdown::{menu_panel, menu_separator};
use crate::ui::icon;

/// Kinds with a pill of their own in "Filter by"; the others are in its "More" list.
const FILTER_BY: [Kind; 3] = [Kind::Facet(FacetKind::Genre), Kind::Facet(FacetKind::Store), Kind::Status];
/// The same in a library with emulated games.
const FILTER_BY_EMULATED: [Kind; 4] = [Kind::System, Kind::Facet(FacetKind::Genre), Kind::Facet(FacetKind::Store), Kind::Status];

pub(super) const CATEGORY_ROWS: usize = 5;
const CHIP_GAP: f32 = PILL_GAP;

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
    pub(super) fn vm_categories(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        let entries = self.category_entries();
        let chip = |id: ElementId, on: bool| pill(id, d, on);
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
        let filtering = self.ui.active_filters() > picked;
        // With none yet, the first is one click away instead.
        let manage = (!entries.is_empty()).then(|| {
            line_button("vm-cats-manage", d, Icon::Edit, None)
                .tooltip(crate::ui::tooltip(tr!("Manage categories…")))
                .on_click(cx.listener(|this, _, window, cx| this.open_manage_categories(window, cx)))
        });
        let action = |id: &'static str, ic: Icon, label: &'static str, tip: &'static str| {
            quiet_pill(id, d)
                .child(icon(ic, px(14.), theme::text_dim()))
                .child(div().min_w_0().truncate().child(label))
                .tooltip(crate::ui::tooltip(tip))
        };
        let smart_tip = tr!("Smart category: games join and leave it as they match its rules.");
        let new = entries.is_empty().then(|| {
            let tip = tr!("Sort games your own way: pick them by hand, or let a smart category gather them by its rules.");
            action("vm-cats-new", Icon::Add, tr!("New category"), tip)
                .on_click(cx.listener(|this, _, window, cx| this.open_manage_categories(window, cx)))
        });
        let smart = if filtering {
            Some(
                action("vm-cats-save", Icon::AutoAwesome, tr!("Save filters as smart category…"), smart_tip)
                    .on_click(cx.listener(|this, _, window, cx| this.save_filters_as_group(window, cx))),
            )
        } else {
            entries.is_empty().then(|| {
                action("vm-cats-new-smart", Icon::AutoAwesome, tr!("New smart category…"), smart_tip)
                    .on_click(cx.listener(|this, _, window, cx| this.open_group_editor(None, None, window, cx)))
            })
        };
        let actions = (new.is_some() || smart.is_some()).then(|| div().flex().flex_wrap().gap(px(CHIP_GAP)).children(new).children(smart));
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
        let chips = pills_line(d).flex_col().children(wrap).children(picked_after).children(more).children(actions);
        let control = div().flex().gap(px(LINE_GAP)).child(chips.flex_1().min_w_0()).children(manage);
        menu_line(d, Icon::Label, tr!("Categories"), None, control)
    }

    /// "Include hidden", at the end of the Show line.
    pub(super) fn vm_include_hidden(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.ui.show_hidden;
        let tip = if on { tr!("Leave hidden games out") } else { tr!("Include hidden") };
        line_button("vm-hidden", self.vm_density(), if on { Icon::Visibility } else { Icon::VisibilityOff }, Some(on))
            .tooltip(crate::ui::tooltip(tip))
            .on_click(cx.listener(|this, _, _, cx| this.apply_pick(&Pick::Hidden, cx)))
    }

    /// The "Only" switches, one pill each (accent while on).
    pub(super) fn vm_only(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        let kinds = [(Only::Favourites, Icon::Star), (Only::Updates, Icon::Update), (Only::Offline, Icon::WifiOff)];
        let pills = kinds.into_iter().map(|(o, ic)| {
            let on = self.only_on(o);
            pill(("vm-only", o as usize), d, on)
                .child(option_icon(ic, on))
                .child(o.label())
                .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&Pick::Only(o), cx)))
        });
        menu_line(d, Icon::Checklist, tr!("Only"), None, pills_line(d).children(pills))
    }

    pub(super) fn filter_by_kinds(&self) -> &'static [Kind] {
        if self.game_extras.systems.is_empty() {
            &FILTER_BY
        } else {
            &FILTER_BY_EMULATED
        }
    }

    pub(super) fn vm_filter_by(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        let pills = self.filter_by_kinds().iter().copied().enumerate().map(|(i, kind)| {
            pill(("vm-filter-by", i), d, false).child(option_icon(kind.icon(), false)).child(kind.label()).on_click(cx.listener(
                move |this, _, window, cx| {
                    let text = choices::scoped_query(kind, "");
                    this.set_view_query(&text, window, cx);
                },
            ))
        });
        let pills: Vec<_> = pills.collect();
        let open = self.view_menu.more == Some(More::Filters);
        let more = pill("vm-filter-more", d, false)
            .when(open, |s| s.bg(control_hover()))
            .child(tr!("More"))
            .child(icon(Icon::ExpandMore, px(CHEVRON), theme::text_muted()))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_more(More::Filters, cx)));
        let list = open.then(|| self.vm_filter_more_list(cx));
        let ages = (self.view_menu.ages_open || self.ui.age.is_active()).then(|| self.vm_age(cx));
        let pills = pills_line(d).children(pills).child(div().relative().flex_none().child(more).children(list));
        div().flex().flex_col().gap(px(d.gap)).child(menu_line(d, Icon::Tune, tr!("Filter by"), None, pills)).children(ages)
    }

    fn vm_filter_more_list(&self, cx: &mut Context<Self>) -> Div {
        let pills = self.filter_by_kinds();
        let kinds = Kind::ALL
            .into_iter()
            .filter(|k| !matches!(k, Kind::Only | Kind::Group | Kind::Category | Kind::Ext) && !pills.contains(k))
            .filter(|k| *k != Kind::ProtonDb || self.protondb_library_on());
        let mut list = div().flex().flex_col().gap(px(2.));
        for (i, kind) in kinds.enumerate() {
            list = list.child(
                list_item(("vm-filter-kind", i), false)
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
            list_item("vm-filter-ages", ages_on)
                .child(icon(Icon::Shield, px(16.), theme::text_muted()))
                .child(div().flex_1().child(tr!("Ages up to")))
                .when(ages_on, |d| d.child(icon(Icon::Check, px(15.), theme::accent())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_menu.more = None;
                    this.view_menu.ages_open = !ages_on;
                    if ages_on {
                        let age = heronite_data::age_rating::AgeFilter { max: None, ..this.ui.age };
                        this.apply_pick(&Pick::Age(age), cx);
                    }
                    cx.notify();
                })),
        );
        let d = self.vm_density();
        self.hung_list(HungList { id: "vm-filter-more-list", w: MORE_W, below: d.pill_h, right: d.side, foot: None }, list, cx)
    }

    /// A list of `items` (a column of menu rows) under the element it opens
    /// from, lined up with its right or left edge. When the window has no
    /// room under that element the list opens above it; when it fits on
    /// neither side it takes the roomier one and scrolls.
    pub(super) fn hung_list(&self, list: HungList, items: Div, cx: &mut Context<Self>) -> Div {
        let HungList { id, w, below, right, foot } = list;
        let foot_h = foot.as_ref().map_or(0., |(_, h)| *h);
        let fits = self.view_menu.more_fits.clone();
        let cap = fits.get().unwrap_or(self.view_menu.room).min(self.view_menu.room).max(MORE_MIN_H);
        let scroll = &self.view_menu.more_scroll;
        let rows_h = (cap - MORE_PANEL_EDGES - foot_h).max(40.);
        let items = items.id((id, 0usize)).max_h(px(rows_h)).overflow_y_scroll().track_scroll(scroll);
        let items = crate::ui::with_scrollbar(div().child(items), "vm-more-scrollbar", scroll, 0., 0.);
        let panel = div()
            .id(id)
            // The gap to the element, on whichever side the list opens.
            .py(px(MORE_GAP))
            .occlude()
            // The rows scroll inside the panel, whose glass layers stay put.
            .child(menu_panel(w).w(px(w)).child(items).children(foot.map(|(foot, _)| foot)));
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
            .px(px(10.))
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
                list_item("vm-manage-statuses", false)
                    .child(icon(Icon::Flag, px(16.), theme::text_muted()))
                    .child(tr!("Statuses…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this);
                        this.open_manage_statuses(window, cx);
                    })),
            );
            list = list.child(
                list_item("vm-manage-categories", false)
                    .child(icon(Icon::Label, px(16.), theme::text_muted()))
                    .child(tr!("Manage categories…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this);
                        this.open_manage_categories(window, cx);
                    })),
            );
            list = list.child(
                list_item("vm-manage-fields", false)
                    .child(icon(Icon::CallMerge, px(16.), theme::text_muted()))
                    .child(tr!("Library fields…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this);
                        this.open_manage_fields(None, window, cx);
                    })),
            );
            list = list.child(
                list_item("vm-custom-fields", false)
                    .child(icon(Icon::ListAlt, px(16.), theme::text_muted()))
                    .child(tr!("Custom fields…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this);
                        this.open_custom_fields(None, window, cx);
                    })),
            );
            let versions = self.lib.as_ref().map_or(0, |l| l.copies.versions.len());
            if versions > 0 && self.ui.group_copies {
                list = list.child(
                    list_item("vm-manage-versions", false)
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
                    list_item("vm-manage-presets", false)
                        .child(icon(Icon::Edit, px(16.), theme::text_muted()))
                        .child(tr!("Edit presets…"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.view_menu.more = None;
                            // The results of a search are in the presets' place.
                            this.set_view_query("", window, cx);
                            this.view_menu.editing = true;
                            cx.notify();
                        })),
                );
            }
            popover("vm-manage-list", list, |el| el.bottom(relative(1.)).right_0().pb(px(4.)))
        });
        div().relative().child(button).children(list)
    }
}

/// Where a list hangs (`CollectionView::hung_list`).
pub(super) struct HungList {
    pub(super) id: &'static str,
    pub(super) w: f32,
    /// Height of the element it opens from.
    pub(super) below: f32,
    /// Lined up with the element's right edge, not the left one.
    pub(super) right: bool,
    /// What stays under the rows that scroll, and its height.
    pub(super) foot: Option<(Div, f32)>,
}

/// Width of a "More" list.
pub(super) const MORE_W: f32 = 240.;
/// Height of a "More" list's panel around its rows: its padding and border.
const MORE_PANEL_EDGES: f32 = 14.;
/// Space between a "More" list and the element it opens from.
const MORE_GAP: f32 = 4.;
/// Space a "More" list keeps from the window's edge.
const MORE_MARGIN: f32 = 8.;
/// A "More" list is never cut shorter than this, however small the window.
const MORE_MIN_H: f32 = 120.;

/// A list floating over the menu.
fn popover(id: &'static str, list: Div, place: impl FnOnce(Stateful<Div>) -> Stateful<Div>) -> Deferred {
    deferred(place(div().id(id).absolute().occlude()).child(list)).with_priority(40)
}
