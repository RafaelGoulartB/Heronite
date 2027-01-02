use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{GroupBy, SortMode};
use heronite_i18n::tr;

use heronite_data::ui_state::EXT_SORT_LISTED;

use super::super::data::group_icon;
use super::super::ext_views::ExtOrder;
use super::super::vm::GroupFold;
use super::super::CollectionView;
use super::blocks::{HungList, MORE_W};
use super::render::{control_hover, line_button, list_item, menu_line, option_icon, Density, CHEVRON, LINE_GAP};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{seg_item, seg_track};
use crate::ui::icon;

/// Which row's "More" list is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::collection) enum More {
    Group,
    Sort,
    Filters,
    Manage,
}

const QUICK_GROUPS: [GroupBy; 3] = [GroupBy::None, GroupBy::Status, GroupBy::Store];
pub(super) const QUICK_SORTS: [SortMode; 3] = [SortMode::Title, SortMode::LastPlayed, SortMode::Playtime];

pub(in crate::collection) fn sort_label(mode: SortMode) -> &'static str {
    match mode {
        SortMode::Title => tr!("Title"),
        SortMode::LastPlayed => tr!("Last played"),
        SortMode::Playtime => tr!("Playtime"),
        SortMode::DateAdded => tr!("Date added"),
        SortMode::TimesPlayed => tr!("Times played"),
        SortMode::InstallSize => tr!("Install size"),
        SortMode::ReleaseDate => tr!("Release date"),
        SortMode::SeriesRelease => tr!("Series → release date"),
        SortMode::Rating => tr!("Your rating"),
        SortMode::ProtonDb => tr!("ProtonDB"),
        SortMode::CriticScore => tr!("Critic score"),
        SortMode::RecentActivity => tr!("Recent activity"),
    }
}

/// The name in a segment, where room is short.
pub(super) fn sort_short(mode: SortMode) -> &'static str {
    match mode {
        SortMode::LastPlayed => tr!("Last"),
        SortMode::DateAdded => tr!("Added"),
        SortMode::TimesPlayed => tr!("Sessions"),
        SortMode::InstallSize => tr!("Size"),
        SortMode::ReleaseDate => tr!("Release"),
        SortMode::SeriesRelease => tr!("Series"),
        SortMode::Rating => tr!("Rating"),
        SortMode::CriticScore => tr!("Score"),
        SortMode::RecentActivity => tr!("Activity"),
        other => sort_label(other),
    }
}

pub(in crate::collection) fn sort_icon(mode: SortMode) -> Icon {
    match mode {
        SortMode::Title => Icon::Label,
        SortMode::LastPlayed => Icon::History,
        SortMode::Playtime => Icon::AccessTime,
        SortMode::DateAdded => Icon::Inbox,
        SortMode::TimesPlayed => Icon::Replay,
        SortMode::InstallSize => Icon::FaHardDrive,
        SortMode::ReleaseDate => Icon::Event,
        SortMode::SeriesRelease => Icon::Folder,
        SortMode::Rating => Icon::Star,
        SortMode::ProtonDb => Icon::BrandProtonDb,
        SortMode::CriticScore => Icon::BarChart,
        SortMode::RecentActivity => Icon::Update,
    }
}

pub(in crate::collection) fn sort_direction(mode: SortMode, descending: bool) -> &'static str {
    let (natural, turned) = match mode {
        SortMode::Title | SortMode::SeriesRelease => (tr!("A → Z"), tr!("Z → A")),
        SortMode::LastPlayed | SortMode::RecentActivity => (tr!("Recent first"), tr!("Oldest first")),
        SortMode::Playtime | SortMode::TimesPlayed => (tr!("Most first"), tr!("Least first")),
        SortMode::DateAdded | SortMode::ReleaseDate => (tr!("Newest first"), tr!("Oldest first")),
        SortMode::InstallSize => (tr!("Largest first"), tr!("Smallest first")),
        SortMode::Rating | SortMode::ProtonDb => (tr!("Best first"), tr!("Worst first")),
        SortMode::CriticScore => (tr!("Highest first"), tr!("Lowest first")),
    };
    if descending {
        turned
    } else {
        natural
    }
}

pub(in crate::collection) fn sort_direction_icon(mode: SortMode, descending: bool) -> Icon {
    // Up for A → Z, down for "most / newest first", as the words say.
    if mode.natural_descending() != descending {
        Icon::ArrowDownward
    } else {
        Icon::ArrowUpward
    }
}

fn sort_section(mode: SortMode) -> &'static str {
    match mode {
        SortMode::DateAdded | SortMode::TimesPlayed | SortMode::InstallSize | SortMode::RecentActivity => tr!("Library"),
        _ => tr!("Game info"),
    }
}

pub(in crate::collection) fn group_label(by: GroupBy) -> &'static str {
    match by {
        GroupBy::None => tr!("None"),
        GroupBy::Status => tr!("Status"),
        GroupBy::Category => tr!("Category"),
        GroupBy::Store => tr!("Store"),
        GroupBy::Platform => tr!("System"),
        GroupBy::Emulator => tr!("Emulator"),
        GroupBy::Genre => tr!("Genre"),
        GroupBy::Developer => tr!("Developer"),
        GroupBy::Series => tr!("Series"),
        GroupBy::GameMode => tr!("Game mode"),
        GroupBy::Year => tr!("Release year"),
        GroupBy::Playtime => tr!("Playtime"),
        GroupBy::InstallSize => tr!("Install size"),
        GroupBy::Installed => tr!("Installation"),
        GroupBy::Activity => tr!("Recent activity"),
        GroupBy::Rating => tr!("Your rating"),
        GroupBy::ProtonDb => tr!("ProtonDB"),
    }
}

fn group_short(by: GroupBy) -> &'static str {
    match by {
        GroupBy::Year => tr!("Year"),
        GroupBy::InstallSize => tr!("Size"),
        GroupBy::Activity => tr!("Activity"),
        GroupBy::Rating => tr!("Rating"),
        other => group_label(other),
    }
}

fn group_section(by: GroupBy) -> &'static str {
    match by {
        GroupBy::Category | GroupBy::Platform | GroupBy::Emulator | GroupBy::Installed => tr!("Library"),
        GroupBy::Playtime | GroupBy::InstallSize | GroupBy::Activity => tr!("Activity"),
        _ => tr!("Game info"),
    }
}

impl CollectionView {
    /// Sorts by a built-in field (an extension's sort order picked before
    /// is dropped).
    pub(in crate::collection) fn set_sort(&mut self, mode: SortMode, cx: &mut Context<Self>) {
        self.view_menu.more = None;
        if self.ui.sort != mode || self.ui.ext_sort.is_some() || self.ui.column_sort.is_some() {
            self.ui.set_sort(mode);
            self.save_ui();
            self.refresh_groups();
        }
        cx.notify();
    }

    /// Sorts by an extension's sort order (its id, or "As listed",
    /// [`heronite_data::ui_state::EXT_SORT_LISTED`]).
    pub(in crate::collection) fn set_ext_sort(&mut self, id: &str, cx: &mut Context<Self>) {
        self.view_menu.more = None;
        if self.ui.ext_sort.as_deref() != Some(id) {
            self.ui.set_ext_sort(Some(id));
            self.save_ui();
            self.refresh_groups();
        }
        cx.notify();
    }

    pub(in crate::collection) fn set_group_by(&mut self, by: GroupBy, cx: &mut Context<Self>) {
        self.view_menu.more = None;
        if self.ui.group_by != by {
            self.ui.group_by = by;
            self.save_ui();
            self.refresh_groups();
        }
        cx.notify();
    }

    pub(super) fn toggle_more(&mut self, which: More, cx: &mut Context<Self>) {
        self.view_menu.more = if self.view_menu.more == Some(which) { None } else { Some(which) };
        self.view_menu.select_open = false;
        self.view_menu.more_fits.set(None);
        self.view_menu.more_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub(super) fn vm_group(&self, d: Density, cx: &mut Context<Self>) -> Div {
        let current = self.ui.group_by;
        let hint = current.many_per_game().then(|| tr!("A game with several values shows in each of their groups."));
        let quick = QUICK_GROUPS.into_iter().map(|by| {
            let on = current == by;
            seg_item(("vm-group", by as usize), on)
                .px(px(d.seg_px))
                .text_size(px(d.text))
                .flex_auto()
                .when(on, |s| s.flex_shrink_0())
                .children(group_menu_icon(by).filter(|_| d.side).map(|ic| option_icon(ic, on)))
                .child(div().min_w_0().truncate().child(group_label(by)))
                .when_some(hint.filter(|_| on), |s, hint| s.tooltip(crate::ui::tooltip(hint)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_group_by(by, cx)))
        });
        let quick: Vec<_> = quick.collect();
        let extra = (!QUICK_GROUPS.contains(&current)).then_some(current);
        let more = self.more_segment("vm-group-more", More::Group, extra.map(|by| (group_menu_icon(by), group_short(by).into())), d, cx);
        let more = more.when_some(hint.filter(|_| extra.is_some()), |s, hint| s.tooltip(crate::ui::tooltip(hint)));
        let options = GroupBy::ALL
            .into_iter()
            .filter(|by| !QUICK_GROUPS.contains(by))
            .filter(|by| *by != GroupBy::ProtonDb || self.protondb_library_on())
            .map(|by| MoreOption {
                id: by as usize,
                label: group_label(by).into(),
                icon: group_menu_icon(by).unwrap_or(Icon::Flag),
                section: group_section(by).into(),
                on: current == by,
            });
        let list = (self.view_menu.more == Some(More::Group)).then(|| {
            self.more_list("vm-group-list", options.collect(), d, cx, |this, id, cx| {
                if let Some(by) = GroupBy::ALL.into_iter().find(|b| *b as usize == id) {
                    this.set_group_by(by, cx);
                }
            })
        });
        let fold = GroupFold::primary(&self.groups).map(|action| {
            line_button("vm-fold", d, action.icon(), None)
                .tooltip(crate::ui::tooltip(action.tooltip()))
                .on_click(cx.listener(move |this, _, _, cx| this.fold_groups(action, cx)))
        });
        let controls = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(LINE_GAP))
            .child(div().flex_1().min_w_0().child(seg_track("vm-group", d.row_h).children(quick).child(more)))
            .children(fold)
            .children(list);
        menu_line(d, Icon::ViewAgenda, tr!("Group by"), None, controls)
    }

    pub(super) fn vm_sort(&self, d: Density, cx: &mut Context<Self>) -> Div {
        let current = self.ui.sort;
        let views = self.ext_views.clone();
        let ext = views.order(&self.ui);
        let builtin = ext.is_none() && self.active_column_sort().is_none();
        let quick = QUICK_SORTS.into_iter().map(|mode| {
            let on = current == mode && builtin;
            seg_item(("vm-sort", mode as usize), on)
                .px(px(d.seg_px))
                .text_size(px(d.text))
                .flex_auto()
                .when(on, |s| s.flex_shrink_0())
                .when(d.side && (on || self.view_menu.columns.sort_icons), |s| s.child(option_icon(sort_icon(mode), on)))
                .child(div().min_w_0().truncate().child(sort_short(mode)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_sort(mode, cx)))
        });
        let quick: Vec<_> = quick.collect();
        let extra = if builtin {
            (!QUICK_SORTS.contains(&current)).then(|| (Some(sort_icon(current)), sort_short(current).into()))
        } else {
            let (ic, label) = self.sort_shown();
            Some((Some(ic), label))
        };
        let more = self.more_segment("vm-sort-more", More::Sort, extra, d, cx);
        let mut options: Vec<MoreOption> = SortMode::ALL
            .into_iter()
            .filter(|m| !QUICK_SORTS.contains(m))
            .filter(|m| *m != SortMode::ProtonDb || self.protondb_library_on())
            .map(|m| MoreOption {
                id: m as usize,
                label: sort_label(m).into(),
                icon: sort_icon(m),
                section: sort_section(m).into(),
                on: current == m && builtin,
            })
            .collect();
        // The extensions' orders, under each extension's name: "As listed"
        // while one collection is picked, then their sort orders.
        let ext_id = self.ui.ext_sort.as_deref();
        if let Some(c) = views.listed(&self.ui) {
            options.push(MoreOption {
                id: EXT_LISTED_OPTION,
                label: tr!("As listed").into(),
                icon: Icon::ViewList,
                section: c.ext_name.clone().into(),
                on: matches!(ext, Some(ExtOrder::Listed(_))),
            });
        }
        for (i, s) in views.sorts.iter().enumerate().filter(|(_, s)| s.offered) {
            options.push(MoreOption {
                id: EXT_SORT_OPTIONS + i,
                label: s.label.clone().into(),
                icon: Icon::Extension,
                section: s.ext_name.clone().into(),
                on: ext_id == Some(s.id.as_str()) && ext.is_some(),
            });
        }
        let list = (self.view_menu.more == Some(More::Sort)).then(|| {
            self.more_list("vm-sort-list", options, d, cx, |this, id, cx| {
                if id == EXT_LISTED_OPTION {
                    this.set_ext_sort(EXT_SORT_LISTED, cx);
                } else if let Some(sort) = id.checked_sub(EXT_SORT_OPTIONS).and_then(|i| this.ext_views.sorts.get(i)) {
                    let sort = sort.id.clone();
                    this.set_ext_sort(&sort, cx);
                } else if let Some(mode) = SortMode::ALL.into_iter().find(|m| *m as usize == id) {
                    this.set_sort(mode, cx);
                }
            })
        });
        let (direction_icon, direction) = self.sort_direction_shown();
        let dir =
            line_button("vm-sort-dir", d, direction_icon, None).on_click(cx.listener(|this, _, _, cx| this.toggle_sort_direction(cx)));
        let control = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(LINE_GAP))
            .child(div().flex_1().min_w_0().child(seg_track("vm-sort", d.row_h).children(quick).child(more)))
            .child(dir)
            .children(list);
        menu_line(d, Icon::Sort, tr!("Sort"), Some(direction.into()), control)
    }

    /// "More ▾", or the extra field picked with its icon.
    fn more_segment(
        &self,
        id: &'static str,
        which: More,
        extra: Option<(Option<Icon>, SharedString)>,
        d: Density,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = extra.is_some();
        let open = self.view_menu.more == Some(which);
        let (ic, label) = extra.unwrap_or_else(|| (None, tr!("More").into()));
        seg_item(id, on)
            .px(px(d.seg_px))
            .text_size(px(d.text))
            .flex_auto()
            .when(on, |s| s.flex_shrink_0())
            .when(open && !on, |s| s.bg(control_hover()).text_color(theme::text_bright()))
            .children(ic.filter(|_| d.side).map(|ic| option_icon(ic, on)))
            .child(div().min_w_0().truncate().child(label))
            .child(icon(Icon::ExpandMore, px(CHEVRON), theme::text_muted()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_more(which, cx)))
    }

    /// The fields after the segments, by section, under the row's right end
    /// (above it when the window has no room below).
    fn more_list(
        &self,
        id: &'static str,
        options: Vec<MoreOption>,
        d: Density,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&mut Self, usize, &mut Context<Self>) + Copy + 'static,
    ) -> Div {
        let mut list = div().flex().flex_col().gap(px(2.));
        let mut section: Option<SharedString> = None;
        for o in options {
            if section.as_ref() != Some(&o.section) {
                section = Some(o.section.clone());
                list = list.child(crate::ui::heading::group_label(o.section.clone()).px(px(10.)).pt(px(8.)).pb(px(4.)));
            }
            let pick = o.id;
            list = list.child(
                list_item((id, o.id), o.on)
                    .child(icon(o.icon, px(17.), if o.on { theme::accent() } else { theme::text_muted() }))
                    .child(div().flex_1().min_w_0().truncate().child(o.label))
                    .when(o.on, |d| d.child(icon(Icon::Check, px(15.), theme::accent())))
                    .on_click(cx.listener(move |this, _, _, cx| on_pick(this, pick, cx))),
            );
        }
        self.hung_list(HungList { id, w: MORE_W, below: d.row_h, right: true, foot: None }, list, cx)
    }
}

struct MoreOption {
    id: usize,
    label: SharedString,
    icon: Icon,
    /// The section's title: a group of fields, or an extension's name.
    section: SharedString,
    on: bool,
}

/// [`MoreOption::id`] of "As listed", past the built-in sorts' ids.
const EXT_LISTED_OPTION: usize = 1000;
/// [`MoreOption::id`] of the extensions' first sort order (the others follow).
const EXT_SORT_OPTIONS: usize = 1001;

pub(in crate::collection) fn group_menu_icon(by: GroupBy) -> Option<Icon> {
    match by {
        GroupBy::Status => Some(Icon::Flag),
        GroupBy::ProtonDb => Some(Icon::BrandProtonDb),
        other => group_icon(other),
    }
}

#[cfg(test)]
mod direction_tests {
    use super::{sort_direction, sort_direction_icon, Icon, SortMode};
    use heronite_i18n::tr;

    #[test]
    fn direction_follows_each_fields_natural_order() {
        assert_eq!(sort_direction(SortMode::Title, false), tr!("A → Z"));
        assert_eq!(sort_direction(SortMode::SeriesRelease, false), tr!("A → Z"));
        assert_eq!(sort_direction(SortMode::SeriesRelease, true), tr!("Z → A"));
        assert_eq!(sort_direction(SortMode::Playtime, false), tr!("Most first"));
        assert_eq!(sort_direction(SortMode::Playtime, true), tr!("Least first"));
        assert_eq!(sort_direction(SortMode::InstallSize, false), tr!("Largest first"));
        assert_eq!(sort_direction(SortMode::DateAdded, false), tr!("Newest first"));
        assert_eq!(sort_direction(SortMode::ProtonDb, false), tr!("Best first"));
        assert_eq!(sort_direction(SortMode::ProtonDb, true), tr!("Worst first"));
        for mode in SortMode::ALL {
            let natural = if matches!(mode, SortMode::Title | SortMode::SeriesRelease) { Icon::ArrowUpward } else { Icon::ArrowDownward };
            assert_eq!(sort_direction_icon(mode, false), natural);
            assert_ne!(sort_direction_icon(mode, true), natural);
        }
    }
}
