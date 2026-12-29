//! Command palette (Ctrl K): one box to reach pages, actions and games.
//!
//! * `matching` (`heronite_data::fuzzy`): folded fuzzy scoring. `sources`: what can be found.
//!   `rank`: query -> grouped results (pure, unit tested). `view`: the overlay.
//! * This file is the glue with [`CollectionView`]: opening and closing, the
//!   keys (palette navigation while open, global shortcuts while closed) and
//!   running what was chosen through the existing code paths.
//! * What it offers comes from the app's own lists, so new features show up
//!   without touching the palette: a game's actions from `game_actions.rs`
//!   (the context menu's list), the pages' commands from
//!   `pages/commands.rs`, the View menu from the Collection's state.
//! * Items run are kept (ids, most recent first) in the UI state: they fill
//!   the "Recent" group and rank first inside their tier.
//! * Keys are taken with a keystroke interceptor, i.e. before any input
//!   (search box, palette box) sees them, so Ctrl K, Ctrl 1..6, Ctrl `,`,
//!   Ctrl N and F5 work wherever the focus is (not over a dialog, also a
//!   page's own), and the arrows, Tab, Enter and Esc drive the list while
//!   the palette is open.
//! * The running extensions' searches (`ext_search.rs`) are entries too;
//!   typing one's keyword and a space lists what its `onSearch` answers.
//!
//! Debug: `HERONITE_DEBUG_PALETTE=<query>` opens it with that query (`-` for
//! none); `HERONITE_DEBUG_PALETTE=<query>@pages|actions|games` also picks the
//! filter, and `HERONITE_DEBUG_PALETTE_KEYS=down,right,...` feeds it keys.

mod ext_search;
mod ext_views;
mod games;
pub(crate) mod launcher;
mod random;
mod rank;
mod sources;
mod view;

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::{collect_facet_options, collect_name_options};
// The matching is shared with the Collection's search.
use heronite_data::fuzzy as matching;
use heronite_i18n::tr;

pub(crate) use self::games::library_entries;
use self::sources::ViewCmd;
pub(crate) use self::sources::{Act, Entry, GameBits};
pub(crate) use self::view::{Mode, PaletteEvent, PaletteView, Setup};
use super::game_actions::GameAction;
use super::CollectionView;
use crate::pages::Page;

const HISTORY: usize = 20;

/// Puts `id` first in a palette history (ids, most recent first).
pub(crate) fn remember(recent: &mut Vec<String>, id: &str) {
    recent.retain(|r| r != id);
    recent.insert(0, id.to_string());
    recent.truncate(HISTORY);
}

pub(crate) fn global_entries(cx: &App) -> Vec<Entry> {
    let mut v = sources::static_entries();
    let signed_in = crate::services::downloads_started(cx).map(|s| s.read(cx).account().logged_in);
    if let Some(e) = v.iter_mut().find(|e| e.act == Act::EpicUpdates) {
        if let Some(reason) = crate::pages::store_reading::disabled_reason(heronite_data::store_libraries::Source::Epic, cx) {
            e.disable(reason);
        } else if signed_in == Some(false) {
            e.disable(tr!("Sign in to Epic Games first"));
        }
    }
    let waiting = cx.has_global::<crate::dialogs::metadata_wizard::HubGlobal>()
        && !crate::dialogs::metadata_wizard::hub(cx).read(cx).queue.is_empty();
    if let Some(e) = v.iter_mut().find(|e| e.act == Act::ReviewMatches).filter(|_| !waiting) {
        e.disable(tr!("No game waits for review"));
    }
    v.extend(sources::ext_command_entries());
    v
}

/// Palette state of the Collection.
#[derive(Default)]
pub(super) struct Host {
    view: Option<Entity<PaletteView>>,
    sub: Option<Subscription>,
    _keys: Option<Subscription>,
    debug_done: bool,
    /// The last random picks, most recent first (`random.rs`).
    random_recent: std::collections::VecDeque<String>,
}

impl Host {
    pub fn new(window: &Window, cx: &mut Context<CollectionView>) -> Host {
        let weak = cx.entity().downgrade();
        let handle = window.window_handle();
        let keys = cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle() != handle {
                return;
            }
            let Some(view) = weak.upgrade() else { return };
            if view.update(cx, |this, cx| this.palette_key(&ev.keystroke, window, cx)) {
                cx.stop_propagation();
            }
        });
        Host { _keys: Some(keys), ..Host::default() }
    }
}

impl CollectionView {
    /// Opens the palette (the ☰ menu offers it too).
    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mark_onboarding(crate::dialogs::onboarding::Step::Palette);
        self.open_palette_with("", window, cx);
    }

    pub(super) fn modal_open(&self, cx: &App) -> bool {
        self.dialog.is_some() || self.shots.is_open() || self.page_modal(cx)
    }

    fn open_palette_with(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<PaletteView>> {
        if self.modal_open(cx) {
            return None;
        }
        if let Some(v) = self.palette.view.clone() {
            return Some(v);
        }
        self.open_menu = None;
        self.context_menu = None;
        // The extensions' searches are the window's palette's only (console
        // mode has none, the quick launcher offers none).
        let searches = Rc::new(ext_search::current());
        let mut entries = self.palette_entries(cx);
        entries.extend(searches.iter().map(ext_search::entry));
        let entries = Rc::new(entries);
        let recent = Rc::new(self.ui.palette_recent.clone());
        let setup = Setup { entries, recent, art: self.art.clone(), data_paths: self.data_paths.clone(), mode: Mode::InApp, searches };
        let view = cx.new(|cx| PaletteView::new(setup, query, window, cx));
        self.palette.sub = Some(cx.subscribe_in(&view, window, Self::on_palette_event));
        self.palette.view = Some(view.clone());
        cx.notify();
        Some(view)
    }

    pub(super) fn open_palette_on_game(&mut self, key: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let Some(view) = self.open_palette_with("", window, cx) else { return };
        let items = self.game_actions(&game, cx);
        let entries = sources::action_entries(key, &game.title, &items, false);
        view.update(cx, |p, cx| p.show_game(game.title.clone().into(), entries, window, cx));
    }

    pub(super) fn palette_open(&self) -> bool {
        self.palette.view.is_some()
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.palette.view.take() {
            // Its covers live in this window's atlas, which outlives the view.
            view.update(cx, |p, _| p.release_covers(window));
            self.palette.sub = None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn on_palette_event(&mut self, view: &Entity<PaletteView>, ev: &PaletteEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PaletteEvent::Close => self.close_palette(window, cx),
            PaletteEvent::Run { act: Act::Random(scope), id } => {
                self.remember_palette_item(id);
                self.palette_random(scope.clone(), view, window, cx);
            }
            PaletteEvent::Run { act: Act::ExtSearch { keyword }, id } => {
                self.remember_palette_item(id);
                view.update(cx, |p, cx| p.enter_search(keyword, window, cx));
            }
            // An answer of a search is not kept in the history: it is not there to choose again.
            PaletteEvent::Run { act: act @ Act::ExtResult { .. }, .. } => {
                self.close_palette(window, cx);
                self.run_palette_act(act.clone(), window, cx);
            }
            PaletteEvent::Run { act, id } => {
                self.remember_palette_item(id);
                self.close_palette(window, cx);
                self.run_palette_act(act.clone(), window, cx);
            }
            PaletteEvent::OpenGame(key) => {
                let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
                let items = self.game_actions(&game, cx);
                let entries = sources::action_entries(key, &game.title, &items, false);
                view.update(cx, |p, cx| p.show_game(game.title.clone().into(), entries, window, cx));
            }
        }
    }

    /// Puts `id` first in the history (saved with the UI state).
    fn remember_palette_item(&mut self, id: &str) {
        remember(&mut self.ui.palette_recent, id);
        self.save_ui();
    }

    pub(crate) fn run_from_launcher(&mut self, act: Act, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // A dialog is up, or console mode is on (Ctrl K is not there either):
        // the window comes up and nothing runs under them.
        if self.modal_open(cx) || crate::console::active() {
            window.activate_window();
            return;
        }
        self.remember_palette_item(id);
        // Favourites and hiding, from the launcher, leave the window's page
        // and selection as they are.
        if let Act::Game(key, action @ (GameAction::Favourite | GameAction::Hide)) = &act {
            self.run_game_action(key, action, window, cx);
            return;
        }
        if self.lib.is_some() {
            self.close_palette(window, cx);
            self.run_palette_act(act, window, cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..200 {
                if this.update(cx, |this, _| this.lib.is_some()).unwrap_or(true) {
                    break;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
            }
            this.update_in(cx, |this, window, cx| {
                if this.modal_open(cx) {
                    return;
                }
                this.close_palette(window, cx);
                this.run_palette_act(act, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// An item the quick launcher ran by itself, kept in the history.
    pub(crate) fn remember_launcher_item(&mut self, id: &str) {
        self.remember_palette_item(id);
    }

    /// Ids run lately in the palette, most recent first.
    pub(crate) fn palette_history(&self) -> Vec<String> {
        self.ui.palette_recent.clone()
    }

    fn palette_entries(&mut self, cx: &mut Context<Self>) -> Vec<sources::Entry> {
        let mut v = global_entries(cx);
        // The game selected in the Collection: its actions, by name (those
        // of the copy its card acts on, as its context menu).
        let selected = self.selected.clone().filter(|_| self.page == Page::Collection);
        if let Some(game) = selected.and_then(|k| self.acting_copy(&k)) {
            let items = self.game_actions(&game, cx);
            v.extend(sources::action_entries(&game.key, &game.title, &items, true));
        }
        v.extend(self.page_commands(cx).iter().map(|(page, c)| sources::page_entry(*page, c)));
        let Some(lib) = self.lib.clone() else { return v };
        v.extend(self.random_entries());
        if self.has_group_headers() {
            v.extend(sources::fold_entries(&self.groups));
        }
        let smart: Vec<(String, String)> = self.smart_groups.groups.iter().map(|g| (g.id.clone(), g.name.clone())).collect();
        v.extend(sources::view_entries(
            &self.ui,
            &collect_facet_options(&lib.games),
            &lib.custom_fields,
            &self.categories,
            &smart,
            self.protondb_library_on(),
        ));
        v.extend(ext_views::entries(&self.ui, &self.ext_views));
        let (systems, emulators) = (&self.game_extras.systems, &self.game_extras.emulators);
        v.extend(sources::emulated_filter_entries(
            &self.ui,
            &collect_name_options(&lib.games, systems),
            &collect_name_options(&lib.games, emulators),
        ));
        let playing = &self.playing;
        v.extend(games::library_entries(&lib, &|app_name| playing.contains_key(app_name)));
        v
    }

    /// Every keystroke of the window, before anything else sees it.
    fn palette_key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if crate::ui::input_context_menu_open(window, cx) {
            return false;
        }
        // F11: fullscreen on / off, in both modes (`--fullscreen` starts there).
        let plain = !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform && !ks.modifiers.shift;
        if ks.key == "f11" && plain {
            window.toggle_fullscreen();
            return true;
        }
        // Ctrl + / Ctrl − / Ctrl 0: the interface scale, in both modes.
        if let Some(percent) = crate::system::ui_scale::shortcut(ks) {
            self.set_ui_scale(percent, cx);
            return true;
        }
        if crate::console::active() {
            return self.console_key(ks, window, cx);
        }
        let m = &ks.modifiers;
        let key = ks.key.as_str();
        let ctrl = m.control && !m.alt && !m.platform && !m.shift;
        if let Some(view) = self.palette.view.clone() {
            if ctrl && key == "k" {
                self.close_palette(window, cx);
                return true;
            }
            return view.update(cx, |p, cx| p.key(ks, window, cx));
        }
        // Closed: global shortcuts, unless something modal is up.
        if self.modal_open(cx) {
            return false;
        }
        if self.view_mode_key(ks, window, cx) || self.view_menu_key(ks, window, cx) {
            return true;
        }
        if ctrl {
            match key {
                "k" => {
                    self.open_palette(window, cx);
                }
                "1" => self.navigate(Page::Collection, window, cx),
                "2" => self.navigate(Page::Downloads, window, cx),
                "3" => self.navigate(Page::WineManager, window, cx),
                "4" => self.navigate(Page::Epic, window, cx),
                "5" => self.navigate(Page::Emulators, window, cx),
                "6" => self.navigate(Page::Statistics, window, cx),
                "," => self.navigate(Page::Settings, window, cx),
                "n" => {
                    self.open_add_game(window, cx);
                }
                _ => return false,
            }
            return true;
        }
        if key == "f5" && !m.control && !m.alt && !m.platform && !m.shift {
            self.refresh_all(cx);
            return true;
        }
        false
    }

    fn run_palette_act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::Go(page) => self.navigate(page, window, cx),
            Act::Section(section) => self.open_settings_section(section, window, cx),
            Act::AddGame => {
                self.open_add_game(window, cx);
            }
            Act::ScanFolder => {
                self.open_scan_folder(window, cx);
            }
            Act::InstallScript => self.open_install_script(None, window, cx),
            Act::Refresh => self.refresh_all(cx),
            Act::ScanRoms => self.open_scan_roms(Default::default(), window, cx),
            Act::EpicUpdates => {
                let svc = crate::services::downloads(cx);
                if svc.read(cx).account().logged_in {
                    svc.update(cx, |s, cx| s.refresh_library(cx));
                } else {
                    self.show_toast(tr!("Sign in to Epic Games first (\u{2630} \u{203a} Epic Games)"), true, cx);
                }
            }
            Act::OpenLogs => {
                let dir = heronite_launch::log_writer::LogPaths::for_data(&self.data_paths).base;
                if dir.is_dir() {
                    self.open_in_file_manager(&dir, cx);
                } else {
                    self.show_toast(tr!("There is no logs folder yet: it appears when a game is launched"), true, cx);
                }
            }
            Act::Console => self.set_console(true, window, cx),
            Act::YearReview => self.open_year_review(window, cx),
            Act::Onboarding => self.open_onboarding(cx),
            Act::Shortcuts => self.open_shortcuts(cx),
            Act::ReleaseNotes => self.open_release_notes(None, window, cx),
            Act::ManageStatuses => self.open_manage_statuses(window, cx),
            Act::ManageFields => self.open_manage_fields(None, window, cx),
            Act::CustomFields => self.open_custom_fields(None, window, cx),
            Act::MergeVersions => self.open_merge_versions(cx),
            Act::UpdateMetadata => {
                self.open_metadata_update(true, window, cx);
            }
            Act::ReviewMatches => self.open_review(Default::default(), window, cx),
            Act::GetMoreSources => self.open_sources(crate::dialogs::extensions::SourcesRequest::Gallery { pick: None }, window, cx),
            Act::GetMoreThemes => self.open_themes(crate::services::themes::ThemesRequest::Gallery { pick: None }, window, cx),
            // The quit question needs the window: ask once this update ended.
            Act::Quit => cx.defer(crate::system::request_quit),
            Act::View(cmd) => self.run_view_cmd(cmd, window, cx),
            Act::PageCmd { page, id, navigate } => self.run_page_command(page, &id, navigate, window, cx),
            Act::SelectGame(key) => self.palette_select(&key, window, cx),
            Act::Game(key, action) => {
                // The selected card's actions may be another copy's: its card stays selected.
                let of_selected = self.selected.as_deref().and_then(|s| self.acting_copy(s)).is_some_and(|g| g.key == key);
                if !of_selected {
                    self.palette_select(&key, window, cx);
                }
                self.run_game_action(&key, &action, window, cx);
            }
            // The view handles it (second level); nothing to run here.
            Act::GameActions(_) => {}
            // Run with the palette open (`on_palette_event`).
            Act::Random(_) => {}
            Act::ExtCommand { ext_id, command } => self.run_ext_command_for_user(ext_id, command, cx),
            // Run with the palette open (`on_palette_event`).
            Act::ExtSearch { .. } => {}
            // As the user chose it, with the item's own `args` (no `gameKey`).
            Act::ExtResult { ext_id, command, args } => self.invoke_ext_command(ext_id, command, args.0, cx),
        }
    }

    /// The View menu's controls, shown on the Collection.
    fn run_view_cmd(&mut self, cmd: ViewCmd, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Collection {
            self.navigate(Page::Collection, window, cx);
        }
        match cmd {
            ViewCmd::Sort(mode) => self.set_sort(mode, cx),
            ViewCmd::Show(filter) => self.set_install_filter(filter, cx),
            ViewCmd::Group(by) => self.set_group_by(by, cx),
            // Keep the same group at the top, just like a click in the View menu.
            ViewCmd::Fold(action) => return self.fold_groups(action, cx),
            ViewCmd::Mode(mode) => self.set_mode(mode, cx),
            ViewCmd::Columns => self.open_list_columns(window, cx),
            ViewCmd::FocusList => {
                self.set_mode(super::CollectionMode::Focus, cx);
                self.set_focus_list(!self.ui.focus_list, cx);
            }
            ViewCmd::ShowHidden => self.set_show_hidden(!self.ui.show_hidden, cx),
            ViewCmd::ClearFilters => {
                self.ui.clear_facets();
                self.ui.categories.clear();
                self.ui.smart_groups.clear();
                self.ui.statuses.clear();
                self.ui.systems.clear();
                self.ui.emulators.clear();
                self.ui.protondb.clear();
                self.ui.ext_filters.clear();
                self.save_ui();
                self.refresh_groups();
            }
            ViewCmd::Facet(kind, value) => self.toggle_facet(kind.as_str(), &value),
            ViewCmd::System(name) => self.apply_pick(&crate::collection::view_menu::Pick::System(name), cx),
            ViewCmd::Emulator(name) => self.apply_pick(&crate::collection::view_menu::Pick::Emulator(name), cx),
            ViewCmd::SortDirection => self.toggle_sort_direction(cx),
            ViewCmd::Only(only, on) => self.set_only(only, on, cx),
            ViewCmd::Category(name) => self.toggle_category_filter(&name, cx),
            ViewCmd::SmartCategory(id) => self.toggle_smart_group_filter(&id, cx),
            ViewCmd::ManageCategories => self.open_manage_categories(window, cx),
            ViewCmd::NewSmartCategory => self.open_group_editor(None, None, window, cx),
            ViewCmd::ExtFilter(id, value) => self.toggle_ext_filter(&id, value.as_deref(), cx),
            ViewCmd::ExtSort(id) => self.set_ext_sort(&id, cx),
        }
        self.reveal_selected();
        cx.notify();
    }

    fn open_in_file_manager(&mut self, dir: &std::path::Path, cx: &mut Context<Self>) {
        if let Err(err) = heronite_platform::shell::open(dir) {
            self.show_toast(format!("{err}"), true, cx);
        }
    }

    /// Focuses `key` in the Collection (leaving the page that is shown).
    fn palette_select(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Collection {
            self.navigate(Page::Collection, window, cx);
        }
        if self.lib.as_ref().is_some_and(|l| l.get(key).is_some()) {
            self.select(key.to_string().into(), true);
            self.reveal_selected();
        }
        cx.notify();
    }

    pub(super) fn drive_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.view.is_some() && self.modal_open(cx) {
            self.close_palette(window, cx);
        }
        if self.palette.debug_done || self.lib.is_none() {
            return;
        }
        self.palette.debug_done = true;
        let Some(spec) = crate::env::value("HERONITE_DEBUG_PALETTE") else { return };
        let (query, filter) = spec.split_once('@').unwrap_or((spec.as_str(), ""));
        let query = if query == "-" { "" } else { query };
        if let Some(view) = self.open_palette_with(query, window, cx) {
            let n = match filter {
                "pages" => 1,
                "actions" => 2,
                "games" => 3,
                _ => 0,
            };
            for _ in 0..n {
                view.update(cx, |p, cx| p.cycle_filter(false, cx));
            }
            // `HERONITE_DEBUG_PALETTE_KEYS=down,down,tab`: keys fed to the
            // palette, once its events are subscribed (the next cycle).
            if let Some(keys) = crate::env::value("HERONITE_DEBUG_PALETTE_KEYS") {
                cx.defer_in(window, move |this, window, cx| {
                    for k in keys.split(',').filter(|k| !k.is_empty()) {
                        if let Ok(ks) = Keystroke::parse(k) {
                            this.palette_key(&ks, window, cx);
                        }
                    }
                });
            }
        }
    }

    pub(super) fn render_palette(&self) -> Option<AnyView> {
        self.palette.view.clone().map(Into::into)
    }
}
