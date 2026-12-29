mod age;
mod blocks;
mod choices;
mod ext;
pub(super) mod organize;
mod render;
mod views;

use std::collections::HashMap;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::*;
use heronite_data::categories::UNCATEGORIZED;
use heronite_data::collection::{
    collect_facet_options, collect_name_options, contains_name, language_facet_label, runs_offline, FacetKind, FacetOption, FACET_KINDS,
};
use heronite_data::protondb::ProtonDbTier;
use heronite_data::status::{resolve_status_id, status_label};
use heronite_data::{InstallFilter, Library};
use heronite_i18n::tr;

pub(super) use choices::Pick;
use choices::{Choice, Kind, Row, Section};

use super::data::parse_hex;
use super::header::Menu;
use super::view_filters::{category_label, Only};
use super::CollectionView;
use crate::theme;

pub(super) struct ViewMenu {
    input: Entity<InputState>,
    query: String,
    focused: bool,
    /// Results row picked by Enter (moved with ↑ ↓ or the pointer).
    highlight: usize,
    /// Where the pointer was when that row was last set without it: it takes
    /// the highlight only once it moves from there, for some compositors tell
    /// of a still pointer again at each frame.
    pointer: Point<Pixels>,
    /// The placeholder is the one for a box with tokens.
    with_tokens: bool,
    /// Name box of "Save view", while it is open.
    naming: Option<(Entity<InputState>, Subscription)>,
    /// The name typed matches a saved view: the next Save replaces it.
    replacing: bool,
    select_open: bool,
    /// The Views section lists the views to rename, update, move or delete.
    editing: bool,
    more: Option<organize::More>,
    /// "Ages up to" was picked in Filter by's "More" (it also shows while it filters).
    ages_open: bool,
    /// Height that list may take on the roomier side of the element it opens
    /// from, measured while it is open (`CollectionView::hung_list`).
    more_fits: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    more_scroll: ScrollHandle,
    /// The scroll of the menu's lines or of the results.
    body_scroll: ScrollHandle,
    /// The scroll of the filters in the search box, and how many it had: the
    /// box shows its end, where one types, when that changes.
    tokens_scroll: ScrollHandle,
    tokens_seen: std::cell::Cell<usize>,
    /// The result the arrow keys went to is to be brought into view.
    reveal: std::rc::Rc<std::cell::Cell<bool>>,
    /// Name box of the view being renamed (its index).
    renaming: Option<(usize, Entity<InputState>, Subscription)>,
    /// Height the menu may take below the header, in logical px.
    room: f32,
    /// Small window: a denser panel (see `render::Density`).
    compact: bool,
    /// Room for the names of the controls beside them.
    side: bool,
    columns: render::Columns,
    /// `HERONITE_DEBUG_DROPDOWN=view:<text>`: typed on the next frame.
    pub debug_query: Option<String>,
    cats_all: bool,
    cats_cut: std::rc::Rc<std::cell::Cell<Option<blocks::RowsCut>>>,
    _sub: Subscription,
}

impl ViewMenu {
    pub(super) fn new(window: &mut Window, cx: &mut Context<CollectionView>) -> Self {
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_placeholder(tr!("Filter by genre, studio, store, status…"), window, cx);
            s
        });
        let sub = cx.subscribe_in(&input, window, |this, state, ev: &InputEvent, window, cx| {
            let menu = &mut this.view_menu;
            match ev {
                InputEvent::Change => {
                    let value = state.read(cx).value().to_string();
                    if value != menu.query {
                        menu.query = value;
                        menu.set_highlight(0, window);
                        menu.to_top();
                    }
                }
                InputEvent::Focus => menu.focused = true,
                InputEvent::Blur => menu.focused = false,
                InputEvent::PressEnter { .. } => {}
            }
            cx.notify();
        });
        Self {
            input,
            query: String::new(),
            focused: false,
            highlight: 0,
            pointer: Default::default(),
            with_tokens: false,
            naming: None,
            replacing: false,
            select_open: false,
            editing: false,
            more: None,
            ages_open: false,
            more_fits: Default::default(),
            more_scroll: ScrollHandle::new(),
            body_scroll: ScrollHandle::new(),
            tokens_scroll: ScrollHandle::new(),
            tokens_seen: Default::default(),
            reveal: Default::default(),
            renaming: None,
            room: 600.,
            compact: false,
            side: true,
            columns: render::Columns::DEFAULT,
            debug_query: None,
            cats_all: false,
            cats_cut: Default::default(),
            _sub: sub,
        }
    }

    pub(super) fn set_editing(&mut self, on: bool) {
        self.editing = on;
    }

    pub(super) fn set_select_open(&mut self, on: bool) {
        self.select_open = on;
    }

    /// Opens one of the menu's lists (`HERONITE_DEBUG_DROPDOWN`).
    pub(super) fn set_more(&mut self, which: organize::More) {
        self.more = Some(which);
    }

    /// Typing (or naming a view) keeps the menu open when the pointer leaves.
    pub(super) fn holds_open(&self) -> bool {
        self.focused || !self.query.is_empty() || self.naming.is_some() || self.editing || self.list_open()
    }

    /// The presets' list or a "More" list is open over the menu.
    fn list_open(&self) -> bool {
        self.select_open || self.more.is_some()
    }

    /// Lights result `n`, wherever the pointer is.
    fn set_highlight(&mut self, n: usize, window: &Window) {
        self.highlight = n;
        self.pointer = window.mouse_position();
    }

    /// The search box and the first line, or the first result, in view.
    fn to_top(&self) {
        self.tokens_scroll.scroll_to_bottom();
        self.body_scroll.set_offset(point(px(0.), px(0.)));
    }

    fn close_list(&mut self) {
        self.select_open = false;
        self.more = None;
    }
}

impl CollectionView {
    /// Every value of each kind, with counts over the whole library.
    fn view_sections(&self) -> Vec<Section> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let ui = &self.ui;
        let count = |f: &dyn Fn(&heronite_data::CollectionGame) -> bool| lib.games.iter().filter(|g| f(g)).count();
        let only =
            |o: Only, n: Option<usize>| Choice { pick: Pick::Only(o), label: o.label().into(), count: n, on: self.only_on(o), color: None };
        let mut out = vec![Section {
            kind: Kind::Only,
            choices: vec![
                only(Only::Favourites, Some(count(&|g| g.favourite))),
                only(Only::Updates, None),
                only(Only::Offline, Some(count(&|g| runs_offline(g)))),
                Choice { pick: Pick::Hidden, label: tr!("Show hidden games").into(), count: None, on: ui.show_hidden, color: None },
            ],
        }];
        let mut by_status: HashMap<String, usize> = HashMap::new();
        for g in &lib.games {
            *by_status.entry(resolve_status_id(g.status_raw.as_deref(), &lib.statuses)).or_default() += 1;
        }
        out.push(Section {
            kind: Kind::Status,
            choices: lib
                .statuses
                .iter()
                .map(|s| Choice {
                    pick: Pick::Status(s.id.clone()),
                    label: status_label(&s.name).to_string(),
                    count: Some(by_status.get(&s.id).copied().unwrap_or(0)),
                    on: ui.statuses.contains(&s.id),
                    color: Some(theme::status_color_of(s)),
                })
                .collect(),
        });
        if !self.smart_groups.is_empty() {
            out.push(Section {
                kind: Kind::Group,
                choices: self
                    .smart_groups
                    .groups
                    .iter()
                    .map(|g| Choice {
                        pick: Pick::Group(g.id.clone()),
                        label: g.name.clone(),
                        count: Some(self.group_count(g)),
                        on: ui.smart_groups.contains(&g.id),
                        color: Some(super::smart_groups::group_colour(g)),
                    })
                    .collect(),
            });
        }
        if !self.categories.is_empty() {
            let names = self.categories.names().map(str::to_owned).chain([UNCATEGORIZED.to_owned()]);
            out.push(Section {
                kind: Kind::Category,
                choices: names
                    .map(|name| {
                        let one = std::iter::once(name.clone()).collect();
                        Choice {
                            label: category_label(&name),
                            count: Some(count(&|g| self.categories.matches(&one, &g.runner, &g.app_name))),
                            on: ui.categories.contains(&name),
                            color: (name != UNCATEGORIZED).then(|| self.manual_colour(&name)),
                            pick: Pick::Category(name),
                        }
                    })
                    .collect(),
            });
        }
        let options = collect_facet_options(&lib.games);
        let (systems, emulators) =
            (collect_name_options(&lib.games, &self.game_extras.systems), collect_name_options(&lib.games, &self.game_extras.emulators));
        let choice = |pick: Pick, o: &FacetOption, on: bool| Choice { pick, label: o.value.clone(), count: Some(o.count), on, color: None };
        for kind in Kind::ALL {
            let mut choices: Vec<Choice> = match kind {
                Kind::Facet(facet) => options
                    .get(facet)
                    .iter()
                    .map(|o| {
                        let mut c = choice(Pick::Facet(facet, o.value.clone()), o, ui.facet_filters.contains(facet, &o.value));
                        c.label = match facet {
                            FacetKind::Custom => lib.custom_fields.filter_label(&o.value),
                            FacetKind::Language => language_facet_label(&o.value).to_owned(),
                            _ => c.label,
                        };
                        c
                    })
                    .collect(),
                Kind::System => {
                    systems.iter().map(|o| choice(Pick::System(o.value.clone()), o, contains_name(&ui.systems, &o.value))).collect()
                }
                Kind::Emulator => {
                    emulators.iter().map(|o| choice(Pick::Emulator(o.value.clone()), o, contains_name(&ui.emulators, &o.value))).collect()
                }
                Kind::Only | Kind::Status | Kind::Group | Kind::Category | Kind::ProtonDb | Kind::Ext => continue,
            };
            choices.sort_by_key(|c| std::cmp::Reverse(c.count));
            out.push(Section { kind, choices });
        }
        if self.protondb_library_on() {
            let choices = super::organize::protondb_counts(lib, &self.organize())
                .map(|(tier, count)| {
                    let value = tier.map_or("unrated", ProtonDbTier::as_str);
                    Choice {
                        pick: Pick::ProtonDb(value.to_owned()),
                        label: tier.map_or_else(|| tr!("No ProtonDB rating"), ProtonDbTier::label).into(),
                        count: Some(count),
                        on: contains_name(&ui.protondb, value),
                        color: tier.map(|t| parse_hex(t.color_hex())),
                    }
                })
                .collect();
            out.push(Section { kind: Kind::ProtonDb, choices });
        }
        let ext = self.ext_choices();
        if !ext.is_empty() {
            out.push(Section { kind: Kind::Ext, choices: ext });
        }
        out
    }

    /// What the running extensions offer, as the search finds it: their
    /// collections, the switch of each filter and each choice of the others.
    fn ext_choices(&self) -> Vec<Choice> {
        let (views, ui) = (&self.ext_views, &self.ui);
        let mut out: Vec<Choice> = views
            .collections
            .iter()
            .filter(|c| c.offered)
            .map(|c| Choice {
                pick: Pick::Group(c.id.clone()),
                label: c.label.clone(),
                count: Some(c.count),
                on: ui.smart_groups.contains(&c.id),
                color: None,
            })
            .collect();
        for f in views.filters.iter().filter(|f| f.offered) {
            let picked = ui.ext_filters.get(&f.id);
            out.extend(f.choices.iter().map(|c| Choice {
                pick: Pick::ExtFilter(f.id.clone(), Some(c.value.clone())),
                label: f.pick_label(&c.value),
                count: Some(c.count),
                on: picked == Some(&c.value),
                color: None,
            }));
        }
        out
    }

    /// The search box's results, kind by kind (empty while nothing is typed).
    fn view_results(&self) -> Vec<choices::Found> {
        if self.view_menu.query.trim().is_empty() {
            return Vec::new();
        }
        choices::find(self.view_sections(), &self.view_menu.query)
    }

    fn view_rows(&self) -> Vec<Row> {
        self.view_results().into_iter().flat_map(|f| f.rows).collect()
    }

    pub(super) fn view_tokens(&self) -> Vec<(Option<&'static str>, Choice)> {
        let ui = &self.ui;
        let token = |pick: Pick, label: String, color: Option<Rgba>| Choice { pick, label, count: None, on: true, color };
        let mut out = Vec::new();
        match ui.install_filter {
            InstallFilter::All => {}
            f => out.push((
                None,
                token(Pick::Show(f), if f == InstallFilter::Installed { tr!("Installed") } else { tr!("Not installed") }.into(), None),
            )),
        }
        for o in Only::ALL.into_iter().filter(|o| self.only_on(*o)) {
            out.push((Some(tr!("Only")), token(Pick::Only(o), o.label().into(), None)));
        }
        if ui.show_hidden {
            out.push((None, token(Pick::Hidden, tr!("Hidden shown").into(), None)));
        }
        let statuses = self.lib.as_deref().map(|l| l.statuses.as_slice()).unwrap_or(&[]);
        for id in &ui.statuses {
            let st = statuses.iter().find(|s| &s.id == id);
            let label = st.map_or_else(|| id.clone(), |s| status_label(&s.name).to_string());
            out.push((Some(tr!("Status")), token(Pick::Status(id.clone()), label, st.map(theme::status_color_of))));
        }
        if let Some(max) = ui.age.max {
            let label = if ui.age.unrated { tr!("Up to {max}, and unrated", max) } else { tr!("Up to {max}", max) };
            out.push((Some(tr!("Ages")), token(Pick::Age(ui.age), label, None)));
        }
        for id in &ui.smart_groups {
            if let Some(g) = self.smart_groups.get(id) {
                out.push((
                    Some(tr!("Category")),
                    token(Pick::Group(id.clone()), g.name.clone(), Some(super::smart_groups::group_colour(g))),
                ));
            } else if let Some(c) = self.ext_views.collection(id) {
                out.push((Some(tr!("Extension")), token(Pick::Group(id.clone()), c.label.clone(), None)));
            }
        }
        for (id, value) in &ui.ext_filters {
            if let Some(f) = self.ext_views.filter(id) {
                out.push((Some(tr!("Extension")), token(Pick::ExtFilter(id.clone(), None), f.pick_label(value), None)));
            }
        }
        for name in &ui.categories {
            let colour = (name != UNCATEGORIZED).then(|| self.manual_colour(name));
            out.push((Some(tr!("Category")), token(Pick::Category(name.clone()), category_label(name), colour)));
        }
        for kind in FACET_KINDS {
            for value in ui.facet_filters.get(kind) {
                // A custom field's value says which field it is of.
                let (label, text) = match (kind, &self.lib) {
                    (FacetKind::Custom, Some(lib)) => (None, lib.custom_fields.filter_label(value)),
                    (FacetKind::Language, _) => (Some(kind.label()), language_facet_label(value).to_owned()),
                    _ => (Some(kind.label()), value.clone()),
                };
                out.push((label, token(Pick::Facet(kind, value.clone()), text, None)));
            }
        }
        for name in &ui.systems {
            out.push((Some(Kind::System.label()), token(Pick::System(name.clone()), name.clone(), None)));
        }
        for name in &ui.emulators {
            out.push((Some(Kind::Emulator.label()), token(Pick::Emulator(name.clone()), name.clone(), None)));
        }
        for value in &ui.protondb {
            let tier = ProtonDbTier::parse(value);
            let label = tier.map_or_else(|| tr!("No ProtonDB rating"), ProtonDbTier::label);
            let color = tier.map(|t| parse_hex(t.color_hex()));
            out.push((Some(Kind::ProtonDb.label()), token(Pick::ProtonDb(value.clone()), label.into(), color)));
        }
        out
    }

    /// Switches one filter on or off.
    pub(in crate::collection) fn apply_pick(&mut self, pick: &Pick, cx: &mut Context<Self>) {
        match pick {
            Pick::Show(f) => {
                let next = if self.ui.install_filter == *f { InstallFilter::All } else { *f };
                self.set_install_filter(next, cx);
            }
            Pick::Only(o) => self.set_only(*o, !self.only_on(*o), cx),
            Pick::Hidden => self.set_show_hidden(!self.ui.show_hidden, cx),
            Pick::Status(id) => {
                self.ui.toggle_status(id);
                self.save_ui();
                self.refresh_groups();
            }
            Pick::Category(name) => self.toggle_category_filter(name, cx),
            Pick::Group(id) => self.toggle_smart_group_filter(id, cx),
            Pick::ExtFilter(id, value) => self.toggle_ext_filter(id, value.as_deref(), cx),
            Pick::Facet(kind, value) => self.toggle_facet(kind.as_str(), value),
            Pick::System(name) => {
                self.ui.toggle_system(name);
                self.save_ui();
                self.refresh_groups();
            }
            Pick::Emulator(name) => {
                self.ui.toggle_emulator(name);
                self.save_ui();
                self.refresh_groups();
            }
            Pick::ProtonDb(value) => {
                self.ui.toggle_protondb(value);
                self.save_ui();
                self.refresh_groups();
            }
            Pick::Age(age) => {
                self.ui.age = if self.ui.age == *age && age.is_active() { Default::default() } else { *age };
                self.save_ui();
                self.refresh_groups();
            }
        }
        cx.notify();
    }

    fn activate_row(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            Row::Choice(c) => {
                self.apply_pick(&c.pick, cx);
                self.set_view_query("", window, cx);
            }
            Row::All { kind, .. } => {
                let text = choices::scoped_query(kind, &self.view_menu.query);
                self.set_view_query(&text, window, cx);
            }
        }
    }

    /// Puts `text` in the search box and gives it the keyboard.
    fn set_view_query(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.view_menu.input.update(cx, |s, cx| {
            s.set_value(text.to_string(), window, cx);
            s.focus(window, cx);
        });
        self.view_menu.query = text.to_string();
        self.view_menu.set_highlight(0, window);
        // The input tells of no change made here.
        self.view_menu.to_top();
        cx.notify();
    }

    /// The tune button was clicked: typing goes to the search box.
    pub(super) fn focus_view_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view_menu.input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub(in crate::collection) fn reset_view_filters(&mut self, cx: &mut Context<Self>) {
        self.ui.clear_filters();
        self.save_ui();
        self.refresh_groups();
        self.set_show_hidden(false, cx);
        cx.notify();
    }

    /// Games shown with every filter but the install one: (all, installed).
    fn show_counts(&self) -> (usize, usize) {
        let Some(lib) = self.lib.as_deref() else { return (0, 0) };
        let query = heronite_data::ViewQuery { install: InstallFilter::All, ..super::data::view_query(&self.ui, &self.search) };
        let games =
            heronite_data::collection::filter_games_organized(&lib.games, &query, &|g| self.keeps_game(g, &lib.statuses), &self.organize());
        (games.len(), games.iter().filter(|g| g.installed).count())
    }

    /// A removed status no longer filters, nor does it in the saved views.
    pub(super) fn prune_status_filter(&mut self, lib: &Library) {
        if self.ui.prune_statuses(|id| lib.statuses.iter().any(|s| s.id == id)) {
            self.save_ui();
        }
    }

    pub(super) fn sync_view_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewport = crate::ui::content_size(window);
        self.view_menu.room = (f32::from(viewport.height) - f32::from(theme::HEADER_H) - 24.).max(240.);
        self.view_menu.compact = f32::from(viewport.height) < 900. || f32::from(viewport.width) < 1200.;
        if self.open_menu == Some(Menu::View) {
            let columns = render::Columns::measured(self.filter_by_kinds(), window);
            self.view_menu.columns = columns;
            self.view_menu.side = f32::from(viewport.width) >= columns.width(16.) + 24.;
        }
        if let Some(text) = self.view_menu.debug_query.take() {
            self.set_view_query(&text, window, cx);
        }
        if self.open_menu != Some(Menu::View) {
            if !self.view_menu.query.is_empty() {
                self.view_menu.input.update(cx, |s, cx| s.set_value("", window, cx));
                self.view_menu.query.clear();
            }
            self.view_menu.naming = None;
            self.view_menu.editing = false;
            self.view_menu.renaming = None;
            self.view_menu.select_open = false;
            self.view_menu.more = None;
            self.view_menu.ages_open = false;
            self.view_menu.to_top();
        }
        let with_tokens = self.filters_on() > 0 || self.ui.show_hidden;
        if with_tokens != self.view_menu.with_tokens {
            self.view_menu.with_tokens = with_tokens;
            let text = if with_tokens { tr!("Add a filter…") } else { tr!("Filter by genre, studio, store, status…") };
            self.view_menu.input.update(cx, |s, cx| s.set_placeholder(text, window, cx));
        }
    }

    /// Keys of the open View menu, before the focused input sees them.
    pub(super) fn view_menu_key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.open_menu != Some(Menu::View) || ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform {
            return false;
        }
        let menu = &self.view_menu;
        match ks.key.as_str() {
            "escape" => {
                if menu.more.is_some() {
                    self.view_menu.more = None;
                } else if menu.select_open {
                    self.view_menu.select_open = false;
                } else if menu.naming.is_some() || menu.renaming.is_some() {
                    self.cancel_view_naming(cx);
                } else if menu.editing {
                    self.view_menu.editing = false;
                } else if !menu.query.is_empty() {
                    self.set_view_query("", window, cx);
                } else {
                    self.open_menu = None;
                    window.focus(&self.focus_handle, cx);
                }
                cx.notify();
                true
            }
            "up" | "down" if menu.focused && !menu.query.is_empty() => {
                let n = self.view_rows().len();
                if n > 0 {
                    let h = self.view_menu.highlight.min(n - 1);
                    self.view_menu.set_highlight(if ks.key == "up" { (h + n - 1) % n } else { (h + 1) % n }, window);
                    self.view_menu.reveal.set(true);
                    cx.notify();
                }
                true
            }
            "enter" if menu.focused && !menu.query.is_empty() => {
                let rows = self.view_rows();
                if let Some(row) = rows.get(self.view_menu.highlight.min(rows.len().saturating_sub(1))).cloned() {
                    self.activate_row(row, window, cx);
                }
                true
            }
            // The empty box: Backspace takes the last token off.
            "backspace" if menu.focused && menu.query.is_empty() => {
                self.view_menu.tokens_scroll.scroll_to_bottom();
                if let Some((_, last)) = self.view_tokens().pop() {
                    self.apply_pick(&last.pick, cx);
                }
                true
            }
            _ => false,
        }
    }
}
