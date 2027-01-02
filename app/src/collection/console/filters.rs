use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Layout, TabSpec, SORT_SERIES_RELEASE};
use heronite_data::CollectionGame;
use heronite_i18n::{n_, tr};

use super::super::view_filters::Only;
use super::super::CollectionView;
use super::choices::Pick;
use super::layouts::{self, Filters, SHOW};
use super::ConsoleUi;
use crate::console::kit::{self, u};
use crate::console::osk::{Osk, OskEvent};
use crate::console::pointer::{self, Clickable};
use crate::console::{hint, look, motion, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// The labels of the Grid's `SHOW`, short enough for a third of the panel.
const SHOW_LABELS: [&str; 3] = [n_!("All"), n_!("Installed"), n_!("Not installed")];

pub(super) enum Scope {
    Shelf,
    WorldSearch,
}

pub(super) enum Results {
    Search,
    /// View all and a search from the Worlds picker both open a temporary
    /// grid over the current tab, leaving the library as it was.
    Scoped {
        origin: TabSpec,
        scope: Scope,
        previous_search: String,
        previous_grid: Box<layouts::GridNav>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Item {
    Series,
    Search,
    Shelf,
    Show,
    Favourites,
    Pick(Pick),
}

#[derive(Default)]
pub(super) struct FiltersNav {
    focus: usize,
    /// An optional main row above the Library controls. Search still opens on the text field.
    row: Option<TabSpec>,
    // Cancel a search opened from the picker if no filter was changed.
    preview: bool,
    scroll: ScrollHandle,
    /// The focus moved: bring it into view on the next render.
    reveal: bool,
}

pub(super) fn filters_own_list(layout: Layout) -> bool {
    matches!(layout, Layout::Grid | Layout::Wheel)
}

fn target_for(tab: usize, spec: TabSpec, tabs: &[TabSpec], scoped: bool) -> (usize, TabSpec) {
    if scoped || spec.layout == Layout::Worlds {
        return (tab, TabSpec { layout: Layout::Grid, ..spec });
    }
    if filters_own_list(spec.layout) {
        return (tab, spec);
    }
    match tabs.iter().position(|t| t.layout == Layout::Grid) {
        Some(i) => (i, tabs[i].clone()),
        None => (tabs.len(), TabSpec { layout: Layout::Grid, ..spec }),
    }
}

impl ConsoleUi {
    /// A search from the Worlds picker follows edits to its tab. View all
    /// follows the shelf, even for a simple filter such as Installed.
    pub(super) fn follows_tab_sort(&self, tab: usize) -> bool {
        tab != self.tab || !matches!(self.results, Some(Results::Scoped { scope: Scope::Shelf, .. }))
    }

    pub(super) fn results_origin_changed(&self, tabs: &[TabSpec], rows: &[heronite_data::console_theme::ShelfSpec]) -> bool {
        let Some(Results::Scoped { origin, .. }) = &self.results else { return false };
        let computed = self.tab_navs.get(self.tab).and_then(|nav| nav.grid.filters.shelf.as_ref());
        tabs.get(self.tab).is_none_or(|tab| tab.name != origin.name || tab.layout != origin.layout || tab.source != origin.source)
            || computed.is_some_and(|(kind, _)| {
                !rows.iter().any(|s| s.on && (s.kind == kind.as_ref() || (s.kind == "statuses" && kind.starts_with("status:"))))
            })
    }

    pub(super) fn close_filters(&mut self) {
        if self.filters.take().is_some_and(|panel| panel.preview) {
            self.close_results();
        }
    }

    pub(super) fn close_results(&mut self) {
        if let Some(Results::Scoped { previous_search, previous_grid, .. }) = self.results.take() {
            self.search = previous_search;
            if let Some(nav) = self.tab_navs.get_mut(self.tab) {
                nav.grid = *previous_grid;
            }
        }
    }
}

impl CollectionView {
    pub(super) fn viewing_scoped_grid(&self) -> bool {
        matches!(self.console.results, Some(Results::Scoped { .. }))
    }

    pub(super) fn filters_target(&self) -> (usize, TabSpec) {
        let (tab, spec) = self.console_tab_spec();
        target_for(tab, spec, &look::theme().tabs, self.viewing_scoped_grid())
    }

    pub(super) fn open_scoped_grid(&mut self, origin: TabSpec, scope: Scope, filters: Filters) {
        let previous_grid = Box::new(std::mem::take(&mut self.tab_nav(self.console.tab).grid));
        self.console.results =
            Some(Results::Scoped { origin, scope, previous_grid, previous_search: std::mem::take(&mut self.console.search) });
        self.tab_nav(self.console.tab).grid.filters = filters;
    }

    /// Opens the panel with the search field focused.
    pub(super) fn open_console_filters(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let (tab, spec) = self.console_tab_spec();
        let row = (self.console.results.is_none() && self.console.tab_navs.get(tab).is_some_and(|n| n.can_sort_row(spec.layout)))
            .then(|| spec.clone());
        let preview = spec.layout == Layout::Worlds && !self.console.worlds.open() && self.console.results.is_none();
        if preview {
            let filters = self.console.world_filters(&spec);
            self.open_scoped_grid(spec, Scope::WorldSearch, filters);
        }
        self.console.filters = Some(FiltersNav { focus: usize::from(row.is_some()), row, preview, ..Default::default() });
        cx.notify();
    }

    /// The filters changed: the target grid from its first game, in sight.
    pub(super) fn console_show_filtered(&mut self) {
        if let Some(panel) = &mut self.console.filters {
            panel.preview = false;
            if panel.row.take().is_some() {
                panel.focus = panel.focus.saturating_sub(1);
            }
        }
        let (target, _) = self.filters_target();
        let nav = &mut self.tab_nav(target).grid;
        nav.index = 0;
        nav.toolbar = None;
        nav.restart = true;
        self.tab_nav(target).wheel.restart_list();
        if self.console.worlds.open() && !self.viewing_scoped_grid() {
            self.console.worlds.show_games();
        } else if target >= look::theme().tabs.len() {
            self.console.results = Some(Results::Search);
        } else if target != self.console.tab {
            self.console.tab = target;
            self.console.tab_dir = 1.;
        }
    }

    fn target_filters(&self, target: usize) -> Filters {
        self.console.tab_navs.get(target).map_or_else(|| Filters::from_kept(&self.console.kept_filters), |n| n.grid.filters.clone())
    }

    fn filter_items(&self) -> Vec<Item> {
        let (target, spec) = self.filters_target();
        let f = self.target_filters(target);
        let mut v = Vec::new();
        if self.console.filters.as_ref().is_some_and(|panel| panel.row.is_some()) {
            v.push(Item::Series);
        }
        v.push(Item::Search);
        if f.shelf.is_some() {
            v.push(Item::Shelf);
        }
        v.extend([Item::Show, Item::Favourites, Item::Pick(Pick::Sort)]);
        v.extend(Pick::FILTERS.into_iter().filter(|p| self.pick_shown(*p, &f, &spec.source)).map(Item::Pick));
        v
    }

    fn focused_filter(&self) -> Option<Item> {
        let items = self.filter_items();
        self.console.filters.as_ref().map(|n| items[n.focus.min(items.len() - 1)])
    }

    /// `false` closes the panel.
    pub(super) fn filters_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let items = self.filter_items();
        let Some(nav) = self.console.filters.as_mut() else { return false };
        let i = nav.focus.min(items.len() - 1);
        match pad {
            Pad::B | Pad::Y | Pad::Start => return false,
            // The right stick and Page Up / Down step the focus too.
            Pad::Up | Pad::Down | Pad::ScrollUp | Pad::ScrollDown => {
                nav.focus = layouts::step(i, items.len(), pad.dir(), false);
                // A hover does not scroll the rows under the pointer.
                nav.reveal = !pointer::hovering();
                return true;
            }
            Pad::A if items[i] == Item::Search => {
                self.filters_keyboard(window, cx);
                return true;
            }
            Pad::Left | Pad::Right | Pad::A | Pad::X if items[i] == Item::Series => {
                let Some(spec) = nav.row.as_ref() else { return true };
                let on = self.console.kept_filters.series_in(spec);
                let next = pad == Pad::Right || (pad == Pad::A && !on);
                if on != next {
                    let spec = spec.clone();
                    self.tab_nav(self.console.tab).row_focus = self.console.art_want.clone();
                    self.keep_console_filters(|k| k.set_series_in(&spec, next));
                }
                return true;
            }
            _ => {}
        }
        let (target, spec) = self.filters_target();
        if let (Pad::A, Item::Pick(p)) = (pad, items[i]) {
            self.open_pick(p, target, &spec.source, |this, _| this.console_show_filtered(), window, cx);
            return true;
        }
        let before = (self.tab_nav(target).grid.filters.clone(), self.console.search.clone());
        if pad == Pad::X {
            self.console.search.clear();
        }
        let mut f = before.0.clone();
        match (pad, items[i]) {
            (Pad::X, _) => {
                let tab_sort = f.tab_sort;
                f = Filters { tab_sort, ..Filters::default() };
                f.sort = tab_sort.unwrap_or(f.sort);
            }
            (Pad::A, Item::Shelf) => f.clear_shelf(),
            // ◀ ▶ stop at the ends; A goes round.
            (Pad::Left | Pad::Right, Item::Show) => f.show = layouts::step(f.show, SHOW.len(), pad.dir(), false),
            (Pad::A, Item::Show) => f.show = (f.show + 1) % SHOW.len(),
            (Pad::Left | Pad::Right | Pad::A, Item::Favourites) => f.favourites = !f.favourites,
            (Pad::Left | Pad::Right, Item::Pick(p)) => self.step_pick(p, &mut f, &spec.source, pad.dir()),
            _ => return true,
        }
        if (&f, &self.console.search) != (&before.0, &before.1) {
            self.tab_nav(target).grid.filters = f;
            self.keep_grid_filters(target, (before.0.show, before.0.favourites));
            self.console_show_filtered();
        }
        true
    }

    /// The on-screen keyboard over the panel for the search.
    fn filters_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let osk = cx.new(|_| Osk::new(tr!("Search games"), &self.console.search));
        let sub = cx.subscribe_in(&osk, window, |this, _, ev: &OskEvent, _, cx| {
            if let OskEvent::Done(text) = ev {
                let text = text.trim().to_string();
                if text != this.console.search {
                    this.console.search = text;
                    this.console_show_filtered();
                }
            }
            this.close_console_overlay(cx);
        });
        self.open_console_overlay(&osk, sub, cx);
    }

    pub(super) fn filters_type(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &ks.modifiers;
        if self.console.overlay.is_some() || self.focused_filter() != Some(Item::Search) || m.control || m.alt || m.platform {
            return false;
        }
        match ks.key.as_str() {
            "backspace" if !self.console.search.is_empty() => {
                self.console.search.pop();
            }
            "space" => self.console.search.push(' '),
            "backspace" | "enter" | "escape" | "tab" => return false,
            _ => match ks.key_char.as_deref() {
                Some(s) if !s.is_empty() && s.chars().all(|c| !c.is_control()) => self.console.search.push_str(s),
                _ => return false,
            },
        }
        self.console_show_filtered();
        cx.notify();
        true
    }

    pub(super) fn filters_hints(&self) -> Vec<Hint> {
        let mut h = match self.focused_filter() {
            Some(Item::Series) => return vec![hint(Btn::A, tr!("Change")), hint(Btn::X, tr!("Turn off")), hint(Btn::B, tr!("Done"))],
            Some(Item::Search) => vec![hint(Btn::A, tr!("Type"))],
            Some(Item::Shelf) => vec![hint(Btn::A, tr!("Clear"))],
            Some(Item::Favourites) => vec![hint(Btn::A, tr!("Change"))],
            Some(Item::Pick(_)) => vec![hint(Btn::A, tr!("Choose")), hint(Btn::LeftRight, tr!("Change"))],
            _ => vec![hint(Btn::LeftRight, tr!("Change"))],
        };
        h.push(hint(Btn::X, tr!("Reset all")));
        h.push(hint(Btn::B, tr!("Done")));
        h
    }

    pub(super) fn render_console_filters(&mut self) -> Option<AnyElement> {
        let focus = self.focused_filter()?;
        let lib = self.lib.clone()?;
        let (target, spec) = self.filters_target();
        // What each "Show" choice lists: a game with copies once, by a copy it keeps.
        let f = self.tab_nav(target).grid.filters.clone();
        let games = self.grid_copies(target, &spec.source, &f, true);
        let count = |f: &dyn Fn(&CollectionGame) -> bool| {
            self.collapse_copies(&lib, games.iter().map(|g| g.as_ref()).filter(|g| f(g)).collect::<Vec<&CollectionGame>>()).len()
        };
        let counts = [count(&|_| true), count(&|g| g.installed), count(&|g| !g.installed)];
        let shown = self.grid_keys(target, &spec).len();
        let tally = tr!("{shown} of {total} games", shown, total = counts[0]);
        let search = self.console.search.clone();

        let tint = |on: bool| -> Hsla {
            if on {
                theme::console_on_focus().into()
            } else {
                theme::text_muted().into()
            }
        };
        let items = self.filter_items();
        // A click on an item: ↑ ↓ to it, then `then`.
        let at = items.iter().position(|i| *i == focus).unwrap_or(0);
        let to = |item: Item, then: &[Pad]| -> Vec<Pad> {
            let Some(j) = items.iter().position(|i| *i == item) else { return Vec::new() };
            let mut pads = pointer::along(at, j, Pad::Up, Pad::Down);
            pads.extend_from_slice(then);
            pads
        };
        let field =
            kit::row_base(focus == Item::Search)
                .on_hover_pads(to(Item::Search, &[]))
                .on_pads(to(Item::Search, &[Pad::A]))
                .when(focus != Item::Search, |d| d.bg(kit::ink(0.07)))
                .child(div().relative().child(icon(Icon::FaSearch, u(18.), tint(focus == Item::Search))))
                .child(
                    div().relative().flex_1().min_w_0().truncate().text_size(u(17.)).when(search.is_empty(), |d| d.opacity(0.6)).child(
                        if search.is_empty() { SharedString::from(tr!("Search games")) } else { format!("{search}\u{2502}").into() },
                    ),
                );
        let show: Vec<(SharedString, Option<usize>)> =
            SHOW_LABELS.iter().zip(counts).map(|(l, n)| (SharedString::from(heronite_i18n::tr(l)), Some(n))).collect();
        let row = |item: Item, label: &str, ic: Icon, value: AnyElement| {
            let on = focus == item;
            kit::row_base(on)
                .on_hover_pads(to(item, &[]))
                .on_pads(to(item, &[Pad::A]))
                .child(div().relative().child(icon(ic, u(20.), tint(on))))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .when(item != Item::Series, |d| d.truncate())
                        .text_size(u(17.))
                        .child(label.to_string()),
                )
                .child(div().relative().child(value))
                .into_any_element()
        };
        // A filter with a list: `‹ value ›`, faded while it lets every game through.
        let pick_row = |p: Pick| {
            let item = Item::Pick(p);
            let on = focus == item;
            let values = self.pick_values(p, &spec.source, &f);
            let i = self.pick_index(p, &f, &values);
            let value = kit::choice_clickable(
                self.pick_text(p, &f, &values),
                on,
                // A name picked that the games no longer have: ◀ clears it.
                i > 0 || p.active(&f),
                i + 1 < values.len(),
                120.,
                to(item, &[Pad::Left]),
                to(item, &[Pad::Right]),
            )
            .when(!on && p != Pick::Sort && !p.active(&f), |d| d.opacity(0.6));
            row(item, p.label(), p.icon(), value.into_any_element())
        };

        // The body's children, and where each item is among them (for the scroll).
        let mut children: Vec<AnyElement> = Vec::new();
        let mut places: Vec<(Item, usize)> = Vec::new();
        if let Some(tab) = self.console.filters.as_ref().and_then(|panel| panel.row.as_ref()) {
            places.push((Item::Series, children.len()));
            children.push(kit::caption(format!("{} · {}", super::tab_label(tab), tr!("Sort"))).truncate().into_any_element());
            children.push(row(
                Item::Series,
                heronite_i18n::tr(layouts::SORT[SORT_SERIES_RELEASE].1),
                Icon::ViewList,
                kit::toggle_pill(self.console.kept_filters.series_in(tab), focus == Item::Series).into_any_element(),
            ));
            // The game count and the controls below it belong to the search target, which can be a different tab.
            let target_name = if target < look::theme().tabs.len() { super::tab_label(&spec) } else { tr!("Library").into() };
            children.push(kit::caption(format!("{target_name} · {tally}")).truncate().into_any_element());
        }
        places.push((Item::Search, children.len()));
        children.push(field.into_any_element());
        if let Some((_, title)) = &f.shelf {
            places.push((Item::Shelf, children.len()));
            children.push(row(
                Item::Shelf,
                title,
                Icon::ViewList,
                icon(Icon::Close, u(18.), tint(focus == Item::Shelf)).into_any_element(),
            ));
        }
        places.push((Item::Show, children.len()));
        children.push(kit::caption(tr!("Show")).into_any_element());
        children.push(
            segments(&show, f.show, focus == Item::Show, |k| to(Item::Show, &pointer::along(f.show, k, Pad::Left, Pad::Right)))
                .on_hover_pads(to(Item::Show, &[]))
                .into_any_element(),
        );
        places.push((Item::Favourites, children.len()));
        children.push(row(
            Item::Favourites,
            tr!("Favourites only"),
            Only::Favourites.icon(),
            kit::toggle_pill(f.favourites, focus == Item::Favourites).into_any_element(),
        ));
        places.push((Item::Pick(Pick::Sort), children.len()));
        children.push(pick_row(Pick::Sort));
        let filters: Vec<Pick> = items.iter().filter_map(|i| if let Item::Pick(p) = i { Some(*p) } else { None }).skip(1).collect();
        if !filters.is_empty() {
            // The first filter brings its caption into view with it.
            places.push((Item::Pick(filters[0]), children.len()));
            children.push(kit::caption(tr!("Filter by")).into_any_element());
        }
        for p in filters.iter().copied() {
            if places.iter().all(|(i, _)| *i != Item::Pick(p)) {
                places.push((Item::Pick(p), children.len()));
            }
            children.push(pick_row(p));
        }
        let nav = self.console.filters.as_mut()?;
        if std::mem::take(&mut nav.reveal) {
            if let Some((_, child)) = places.iter().find(|(i, _)| *i == focus) {
                nav.scroll.scroll_to_item(*child);
            }
        }
        let body = div()
            .id("console-filters-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&nav.scroll)
            .flex()
            .flex_col()
            .gap(u(6.))
            // Room for the focus pill's edge and glow, which the scroll clips.
            .p(u(4.))
            .children(children);
        let head = div()
            .flex()
            .flex_none()
            .items_end()
            .justify_between()
            .gap(u(12.))
            .px(u(12.))
            .child(kit::title(tr!("Filters"), 30.))
            .when(nav.row.is_none(), |head| {
                head.child(div().pb(u(3.)).flex_none().text_size(u(15.)).text_color(theme::text_muted()).child(tally))
            });
        let panel = div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(u(470.))
            .flex()
            .flex_col()
            .gap(u(10.))
            .px(u(14.))
            .pt(u(26.))
            .pb(u(64.))
            .bg(theme::console_sidebar())
            .border_l_1()
            .border_color(kit::ink(0.08))
            .shadow(kit::shadow(0.5, 0., 40.))
            .eats_clicks()
            .child(head)
            .child(body);
        // A click beside the panel closes it.
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_pads([Pad::B])
                .child(motion::enter("console-filters", panel, 280, 40., 0.))
                .into_any_element(),
        )
    }
}

fn segments(options: &[(SharedString, Option<usize>)], current: usize, focused: bool, click: impl Fn(usize) -> Vec<Pad>) -> Div {
    div().flex().gap(u(4.)).p(u(4.)).rounded(u(16.)).bg(kit::ink(0.06)).children(options.iter().enumerate().map(|(i, (label, count))| {
        let on = i == current;
        let lit = on && focused;
        let color: Hsla = if lit {
            theme::console_on_focus().into()
        } else if on {
            kit::strong()
        } else {
            theme::text_muted().into()
        };
        div()
            .on_pads(click(i))
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(u(6.))
            .h(u(46.))
            .px(u(8.))
            .rounded(u(12.))
            .when(lit, |d| d.child(kit::focus_pill(12.)))
            .when(on && !focused, |d| d.bg(kit::ink(0.14)))
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .truncate()
                    .text_size(u(15.))
                    .font_weight(if on { theme::W_BOLD } else { theme::W_REGULAR })
                    .text_color(color)
                    .child(label.clone()),
            )
            .children(count.map(|n| {
                div().relative().flex_none().text_size(u(13.)).text_color(Hsla { a: color.a * 0.65, ..color }).child(n.to_string())
            }))
    }))
}

#[cfg(test)]
mod tests {
    use super::{target_for, ConsoleUi, Layout, Results, Scope, TabSpec};

    #[test]
    fn a_picker_search_is_temporary_even_if_the_panel_closes_unchanged() {
        for preview in [true, false] {
            let mut ui = ConsoleUi::default();
            ui.tab_navs.push(Default::default());
            ui.tab_navs[0].grid.index = 4;
            ui.results = Some(Results::Scoped {
                origin: TabSpec::new("Worlds", Layout::Worlds, "installed"),
                scope: Scope::WorldSearch,
                previous_search: "other tab".into(),
                previous_grid: Box::new(std::mem::take(&mut ui.tab_navs[0].grid)),
            });
            assert!(ui.follows_tab_sort(0));
            ui.filters = Some(super::FiltersNav { preview, ..Default::default() });
            ui.search = "picker only".into();
            ui.close_filters();
            assert!(ui.filters.is_none());
            assert_eq!(ui.results.is_none(), preview);
            if !preview {
                assert_eq!(ui.search, "picker only");
                ui.close_results();
            }
            assert_eq!(ui.search, "other tab");
            assert_eq!(ui.tab_navs[0].grid.index, 4);
        }
    }

    #[test]
    fn temporary_results_restore_search_grid_and_saved_filters_on_exit() {
        let origin = TabSpec::new("Collection", Layout::Shelves, "favourites");
        let mut console = ConsoleUi::default();
        console.tab_navs.push(Default::default());
        console.kept_filters.show = 2;
        console.kept_filters.sort = heronite_data::console_theme::SORT_SERIES_RELEASE;
        console.tab_navs[0].grid.filters = super::Filters::from_kept(&console.kept_filters);
        console.tab_navs[0].grid.index = 9;
        console.tab_navs[0].grid.filters.favourites = true;
        console.results = Some(Results::Scoped {
            scope: Scope::Shelf,
            previous_grid: Box::new(std::mem::take(&mut console.tab_navs[0].grid)),
            origin: origin.clone(),
            previous_search: "library query".into(),
        });
        assert!(!console.follows_tab_sort(0));
        assert!(console.follows_tab_sort(1));
        console.search = "shelf query".into();
        assert!(!console.results_origin_changed(std::slice::from_ref(&origin), &[]));
        console.tab_navs[0].grid.filters.shelf = Some(("recent".into(), "Recent".into()));
        assert!(console.results_origin_changed(std::slice::from_ref(&origin), &[]));
        let enabled = [heronite_data::console_theme::ShelfSpec::new("recent", true)];
        assert!(!console.results_origin_changed(std::slice::from_ref(&origin), &enabled));
        let mut customized = origin.clone();
        customized.shelves = Some(enabled.to_vec());
        assert!(!console.results_origin_changed(&[customized], &enabled));
        console.tab_navs[0].grid.filters.shelf = Some(("status:played".into(), "Played".into()));
        let statuses = [heronite_data::console_theme::ShelfSpec::new("statuses", true)];
        assert!(!console.results_origin_changed(&[origin], &statuses));
        assert!(console.results_origin_changed(&[TabSpec::new("Collection", Layout::Shelves, "installed")], &enabled));
        assert!(console.results_origin_changed(&[], &enabled));
        console.close_results();
        assert_eq!(console.search, "library query");
        assert_eq!(console.kept_filters.show, 2);
        assert_eq!(console.kept_filters.sort, heronite_data::console_theme::SORT_SERIES_RELEASE);
        assert_eq!(console.tab_navs[0].grid.filters.sort, console.kept_filters.sort);
        assert_eq!(console.tab_navs[0].grid.index, 9);
        assert!(console.tab_navs[0].grid.filters.favourites);
        assert!(console.results.is_none());
    }

    #[test]
    fn every_layout_routes_the_sort_picker_to_its_existing_game_list() {
        let library = TabSpec::new("Library", Layout::Grid, "all");
        for &layout in Layout::ALL {
            let tab = TabSpec::new("Favourites", layout, "favourites");
            let tabs = [tab.clone(), library.clone()];
            let (i, target) = target_for(0, tab.clone(), &tabs, false);
            match layout {
                Layout::Grid | Layout::Wheel => assert_eq!((i, target), (0, tab)),
                Layout::Worlds => assert_eq!((i, target.layout, target.source), (0, Layout::Grid, tab.source)),
                Layout::Cinema | Layout::Carousel | Layout::Shelves | Layout::Xbox | Layout::Dashboard | Layout::Spotlight => {
                    assert_eq!((i, target), (1, library.clone()));
                    let (i, results) = target_for(0, tab.clone(), &tabs[..1], false);
                    assert_eq!((i, results.layout, results.source), (1, Layout::Grid, tab.source));
                }
            }
        }
    }

    #[test]
    fn view_all_keeps_the_origin_even_with_an_unrelated_grid_tab() {
        for layout in [Layout::Cinema, Layout::Shelves] {
            let source = TabSpec::new("PS2", layout, "platform:PlayStation 2");
            let library = TabSpec::new("Library", Layout::Grid, "installed");
            let tabs = [source.clone(), library.clone()];
            for theme in [&tabs[..], &tabs[..1]] {
                let (i, grid) = target_for(0, source.clone(), theme, true);
                assert_eq!((i, grid.layout, grid.source), (0, Layout::Grid, source.source.clone()));
            }
            assert_eq!(target_for(0, source.clone(), &tabs, false), (1, library));
            assert_eq!(target_for(0, source, &tabs[..1], false).0, 1);
        }
    }
}
