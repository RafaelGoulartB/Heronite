mod colours;
mod editor;
mod editors;
mod form;
mod home;
mod import;
mod packages;
mod preview;
mod thumbs;

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::categories::Categories;
use heronite_data::console_theme::{Layout, TabSpec};
use heronite_data::organize::Organize;
use heronite_data::paths::AppPaths;
use heronite_data::{DataPaths, Library};
use heronite_i18n::tr;

use super::SettingsPage;
use crate::console::browser::PickKind;
use crate::console::layers::{self, HasLayer};
use crate::console::list::{Outcome, Row};
use crate::console::theme_rows::{self, Card, Facts, Host, ThemeState};
use crate::console::{Hint, Layer, Pad};
use crate::services::widgets::Covers;
use crate::ui::controls::{caption, card, card_box};
use crate::ui::fields::new_input;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum View {
    Home,
    Editor,
    Create,
    Online,
}

pub struct State {
    pub(super) theme: ThemeState,
    pub(super) fields: HashMap<String, form::Field>,
    pub(super) open: Option<String>,
    pub(super) name: Entity<InputState>,
    pub(super) author: Entity<InputState>,
    pub(super) description: Entity<InputState>,
    pub(super) version: Entity<InputState>,
    pub(super) details_of: Option<String>,
    pub(super) search: Entity<InputState>,
    pub(super) screen: Shown,
    pub(super) colour_open: Option<String>,
    pub(super) picker: Option<Entity<crate::ui::colour_picker::ColourPicker>>,
    pub(super) gallery: ScrollHandle,
    pub(super) gallery_filter: home::Gallery,
    pub(super) reveal: bool,
    pub(super) slide: home::SlideCell,
    pub(super) importing: Option<import::Import>,
    pub(super) installing: Option<packages::Installing>,
    pub(super) online: packages::Online,
    pub(super) view: View,
    pub(super) pending: Option<String>,
    pub(super) confirm_delete: Option<String>,
    pub(super) group: usize,
    pub(super) start_from: Option<String>,
    samples: preview::Samples,
    sample_task: Option<Task<()>>,
    covers: Option<Covers>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Shown {
    Tab(usize),
    GamePage,
    Menu,
}

impl State {
    fn new(app: &AppPaths, window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let search = new_input(window, cx, "", tr!("Find an option"));
        cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            theme: ThemeState::new(app),
            fields: HashMap::new(),
            open: None,
            name: new_input(window, cx, "", tr!("Name of the theme")),
            author: new_input(window, cx, "", tr!("Author")),
            description: new_input(window, cx, "", tr!("What it looks like, in a sentence")),
            version: new_input(window, cx, "", "1.0"),
            details_of: None,
            search,
            screen: Shown::Tab(0),
            colour_open: None,
            picker: None,
            gallery: ScrollHandle::new(),
            gallery_filter: home::Gallery::All,
            reveal: true,
            slide: Default::default(),
            importing: None,
            installing: None,
            online: packages::Online::default(),
            view: View::Home,
            pending: None,
            confirm_delete: None,
            group: 0,
            start_from: None,
            samples: preview::Samples::default(),
            sample_task: None,
            covers: None,
        }
    }
}

struct PendingPackage(PathBuf);
impl Global for PendingPackage {}

/// Shows the package at `path` in the installer the next time the section
/// is shown.
pub(super) fn request_package(path: PathBuf, cx: &mut App) {
    cx.set_global(PendingPackage(path));
}

pub(super) fn shown(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    create(d, window, cx);
    if cx.has_global::<PendingPackage>() {
        let PendingPackage(path) = cx.remove_global::<PendingPackage>();
        if let Some(s) = d.console_mode.as_mut() {
            s.view = View::Home;
        }
        packages::read(d, path, cx);
    }
}

fn create(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    if d.console_mode.is_some() {
        return;
    }
    let mut state = State::new(&d.ctx.app, window, cx);
    // Console mode draws its own list: the pictures are for the desktop page.
    if !crate::console::active() {
        state.covers = Some(Covers::new(&d.ctx.data_paths, &d.ctx.app, cx, |p: &mut SettingsPage| {
            p.console_mode.as_mut().and_then(|s| s.covers.as_mut()).expect("made before any picture is drawn")
        }));
    }
    // `HERONITE_DEBUG_CONSOLE_SETTINGS=editor[:<group>]|search:<text>|colour:<row id>|create|pending:<theme id>|import:<file>|install:<package>|online`
    // opens that view (screenshots).
    let debug = crate::env::value("HERONITE_DEBUG_CONSOLE_SETTINGS");
    let debug = debug.as_deref().map(|v| v.split_once(':').unwrap_or((v, "")));
    match debug {
        Some(("create", _)) => state.view = View::Create,
        Some(("pending", id)) => state.pending = Some(id.to_string()),
        _ => {}
    }
    d.console_mode = Some(state);
    match debug {
        Some(("editor" | "search" | "colour", arg)) => {
            editor::open(d, window, cx);
            if let Some(s) = d.console_mode.as_mut() {
                match debug.map(|(k, _)| k) {
                    Some("search") => s.search.update(cx, |i, cx| i.set_value(arg, window, cx)),
                    Some("colour") => s.group = 3,
                    _ => s.group = arg.parse().unwrap_or(0),
                }
            }
            if let Some(("colour", id)) = debug {
                colours::open_picker(d, id, window, cx);
            }
        }
        Some(("import", file)) => import::read(d, PathBuf::from(file), cx),
        Some(("install", file)) => packages::read(d, PathBuf::from(file), cx),
        Some(("online", _)) => packages::open_online(d, cx),
        _ => {}
    }
    library_changed(d, cx);
    theme_rows::load_saved(d, cx);
    let paths = d.ctx.data_paths.clone();
    cx.spawn(async move |this, cx| {
        let facts = cx.background_spawn(async move { facts_of(&paths) }).await;
        this.update(cx, |d, cx| {
            if let Some(s) = d.console_mode.as_mut() {
                s.theme.data.facts = facts;
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// The Collection handed over its library: the pictures pick their games again.
pub(super) fn library_changed(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    let Some(s) = d.console_mode.as_mut().filter(|s| s.covers.is_some()) else { return };
    let Some((lib, art)) = d.storage.library_art() else { return };
    // Replacing the task prevents a slower, older library from winning.
    s.sample_task = Some(cx.spawn(async move |this, cx| {
        let samples = cx.background_spawn(async move { preview::samples(&lib, &art) }).await;
        this.update(cx, |d, cx| {
            if let Some(s) = d.console_mode.as_mut() {
                s.samples = samples;
                cx.notify();
            }
        })
        .ok();
    }));
}

/// The section left the screen: the pictures' textures are freed (they load
/// again from the disk cache).
pub(super) fn hidden(d: &mut SettingsPage, window: &mut Window) {
    if let Some(covers) = d.console_mode.as_mut().and_then(|s| s.covers.as_mut()) {
        covers.release(window);
    }
}

/// The statuses, categories (both kinds), platforms, stores and genres of the library.
fn facts_of(paths: &DataPaths) -> Facts {
    let Ok(lib) = Library::load(paths) else { return Facts::default() };
    let extras = crate::collection::organize::system_extras(&lib);
    let org = Organize { extras: Some(&extras), ..Default::default() };
    Facts::build(&lib, &Categories::load(paths), &heronite_data::smart_groups::SmartGroups::load(paths), |g| org.platform(g))
}

impl HasLayer for SettingsPage {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.console.layer
    }
}

impl Host for SettingsPage {
    fn app(&self) -> AppPaths {
        self.ctx.app.clone()
    }

    fn data(&self) -> heronite_data::paths::DataPaths {
        self.ctx.data_paths.clone()
    }

    fn theme_state(&mut self) -> Option<&mut ThemeState> {
        self.console_mode.as_mut().map(|s| &mut s.theme)
    }

    fn preview_shelves(&mut self) {
        let Some(s) = self.console_mode.as_mut() else { return };
        let current = match s.screen {
            Shown::Tab(i) => Some(i),
            _ => None,
        };
        if let Some(tab) = theme_rows::shelf_preview_tab(&s.theme.ctx(), current) {
            s.screen = Shown::Tab(tab);
        }
    }

    fn open_osk(
        &mut self,
        title: &str,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        layers::open_osk(&mut self.console.layer, title, initial, window, cx, done);
    }

    fn open_browser(
        &mut self,
        title: &str,
        kind: PickKind,
        start: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        picked: impl Fn(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        layers::open_browser(&mut self.console.layer, title, kind, start.as_deref(), window, cx, picked);
    }

    fn open_playlist(
        &mut self,
        title: String,
        playlist: heronite_data::console_theme::MusicPlaylist,
        window: &mut Window,
        cx: &mut Context<Self>,
        changed: impl Fn(&mut Self, heronite_data::console_theme::MusicPlaylist, &mut Context<Self>) + 'static,
    ) {
        use crate::console::music_playlist::{PlaylistChanged, PlaylistEditor};
        let editor = cx.new(|_| PlaylistEditor::new(title, playlist));
        let sub = cx.subscribe_in(&editor, window, move |this, _, ev: &PlaylistChanged, _, cx| {
            changed(this, ev.0.clone(), cx);
            cx.notify();
        });
        self.console.layer.open(&editor, sub);
    }

    fn open_sheet(
        &mut self,
        title: &str,
        message: Option<String>,
        rows: Vec<Row>,
        window: &mut Window,
        cx: &mut Context<Self>,
        chosen: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static,
    ) {
        layers::open_sheet(&mut self.console.layer, title.to_string(), message, rows, window, cx, chosen);
    }

    fn start_options_changed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(crate::pages::PageEvent::ConsoleStartOptionsChanged);
    }
}

/// Runs an outcome of a row (a click on the desktop, a press on the TV) and
/// shows an error the way the other sections do.
pub(super) fn send(d: &mut SettingsPage, outcome: Outcome, window: &mut Window, cx: &mut Context<SettingsPage>) {
    if matches!(&outcome, Outcome::Changed(id, _) if matches!(id.as_ref(), "bg-animated" | "covers-animated")) {
        super::appearance::console_apply(d, outcome, window, cx);
        cx.notify();
        return;
    }
    if let (Outcome::Changed(id, _) | Outcome::Activate(id), Some(s)) = (&outcome, d.console_mode.as_mut()) {
        follow(s, id);
    }
    let moved = theme_rows::tab_move(&outcome);
    let tabs_before = d.console_mode.as_ref().map_or(0, |s| s.theme.prefs.theme.tabs.len());
    theme_rows::on_outcome(d, outcome, window, cx);
    if let Some(m) = moved {
        let tabs_after = d.console_mode.as_ref().map_or(0, |s| s.theme.prefs.theme.tabs.len());
        let rows = console_rows(d);
        theme_rows::follow_tab(&mut d.console.list, &rows, m, tabs_before, tabs_after);
    }
    sync_error(d);
    cx.notify();
}

/// Turns the editor's picture to the screen the option `id` changes.
pub(super) fn follow(s: &mut State, id: &str) {
    if id == "tiles.compact_grid" {
        let tabs = &s.theme.prefs.theme.tabs;
        let grid = |t: &TabSpec| t.layout == Layout::Grid;
        if matches!(s.screen, Shown::Tab(i) if tabs.get(i).is_some_and(grid)) {
            return;
        }
        if let Some(i) = tabs.iter().position(grid) {
            s.screen = Shown::Tab(i);
        }
        return;
    }
    let tab = id
        .strip_prefix("tab.")
        .and_then(|r| r.split('.').next())
        .or_else(|| id.strip_prefix("shelf.")?.split_once('.').map(|(n, _)| n))
        .and_then(|n| n.parse().ok());
    s.screen = match (tab, id) {
        (Some(i), _) => Shown::Tab(i),
        (_, "game_page") => Shown::GamePage,
        (_, "menu.style" | "menu.side") => Shown::Menu,
        _ if id.starts_with("menu.") => Shown::Menu,
        _ if matches!(s.screen, Shown::Tab(_)) => s.screen,
        _ => Shown::Tab(0),
    };
}

/// The editor is on screen: it lays itself out to the window's height, with
/// its own scrolling parts.
pub(super) fn is_studio(d: &SettingsPage) -> bool {
    d.console_mode.as_ref().is_some_and(|s| s.view == View::Editor)
}

fn sync_error(d: &mut SettingsPage) {
    if let Some((text, true)) = d.console_mode.as_ref().and_then(|s| s.theme.notice.clone()) {
        d.error = Some(text.into());
    }
}

// ---------------------------------------------------------------------------
// Desktop.

pub(super) fn render(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> AnyElement {
    let Some(view) = d.console_mode.as_ref().map(|s| s.view) else {
        return div().into_any_element();
    };
    let body = match view {
        View::Home => home::render(d, window, cx),
        View::Editor => return editor::render(d, window, cx).into_any_element(),
        View::Create => editor::render_create(d, window, cx),
        View::Online => packages::render_online(d, window, cx),
    };
    SettingsPage::collection_section(body.into_any_element(), d.error.clone())
}

/// The cards of `cards` as the desktop draws them: the editors of the lists,
/// the other options as rows.
pub(super) fn cards(d: &mut SettingsPage, cards: &[Card], window: &mut Window, cx: &mut Context<SettingsPage>) -> (Div, usize) {
    let mut col = div().flex().flex_col().gap(px(12.));
    let mut hidden = 0;
    let theme = d.console_mode.as_ref().map(|s| s.theme.prefs.theme.clone()).unwrap_or_default();
    for c in cards.iter().copied() {
        let body = match c {
            Card::Tabs => editors::tabs(d, window, cx),
            // A list of shelves no screen shows is noise: a line says where they show.
            Card::Shelves if !theme_rows::uses_shelves(&theme) => {
                card_box().py(px(12.)).child(crate::ui::fields::meta_text(tr!("No tab uses a layout with shelves.")))
            }
            Card::Shelves => editors::shelves(d, window, cx),
            Card::Menu => editors::menu(d, cx),
            Card::Colours => colours::card(d, window, cx),
            _ => {
                let rows = card_rows(d, c);
                let total = rows.len();
                let rows: Vec<Row> = rows.into_iter().filter(|r| shows(r, &theme)).collect();
                hidden += total - rows.len();
                if rows.is_empty() {
                    continue;
                }
                let els: Vec<AnyElement> = rows.iter().map(|r| form::option_row(d, r, window, cx)).collect();
                card(els)
            }
        };
        col = col.child(div().flex().flex_col().gap(px(6.)).child(caption(c.title())).child(body));
    }
    (col, hidden)
}

pub(super) fn shows(r: &Row, theme: &heronite_data::console_theme::ConsoleTheme) -> bool {
    let own_picture = theme.background.source == heronite_data::console_theme::BackgroundSource::Image;
    theme_rows::applies(&r.id, theme) && r.id.as_ref() != "interface.accent_hex" && (own_picture || r.id.as_ref() != "background.image")
}

/// The window's room for the section's column (the page caps it at 880px).
pub(super) fn column_width(window: &Window) -> f32 {
    room(window).clamp(480., 880.)
}

pub(super) const STUDIO_MAX_W: f32 = 1720.;

/// The window's room for the editor's column.
pub(super) fn studio_width(window: &Window) -> f32 {
    room(window).clamp(480., STUDIO_MAX_W)
}

fn room(window: &Window) -> f32 {
    super::room(window)
}

/// The options of `card`, without the lists the editors draw.
pub(super) fn card_rows(d: &SettingsPage, card: Card) -> Vec<Row> {
    let Some(s) = d.console_mode.as_ref() else { return Vec::new() };
    let mut rows = theme_rows::rows(card, &s.theme.ctx());
    rows.retain(|r| {
        !matches!(r.value, crate::console::list::Value::Action | crate::console::list::Value::Header | crate::console::list::Value::Info(_))
    });
    let listed = |id: &str, prefix: &str| id.strip_prefix(prefix).is_some_and(|n| n.parse::<usize>().is_ok());
    rows.retain(|r| !r.id.starts_with("shelf.") && !listed(&r.id, "menu."));
    rows
}

// ---------------------------------------------------------------------------
// Console mode.

pub(super) fn console_rows(d: &SettingsPage) -> Vec<Row> {
    match d.console_mode.as_ref() {
        Some(s) => {
            let mut rows = theme_rows::all_rows(&s.theme.ctx());
            // Appearance is the desktop's; its switches that play here too go
            // with the theme's background.
            let at = rows.iter().position(|r| r.id.as_ref() == "background.motion").map_or(rows.len(), |i| i + 1);
            rows.insert(at, super::appearance::console_animated_row(d));
            rows.insert(at + 1, super::appearance::console_animated_covers_row(d));
            theme_rows::group_tabs(rows)
        }
        None => Vec::new(),
    }
}

/// X, LT and the moving of a row; whether the press was used.
pub(super) fn console_extra_pad(d: &mut SettingsPage, pad: Pad, window: &mut Window, cx: &mut Context<SettingsPage>) -> bool {
    let rows = console_rows(d);
    let focused = d.console.list.focused(&rows).map(|r| r.id.to_string());
    let Some(s) = d.console_mode.as_mut() else { return false };
    match theme_rows::extra_pad(&mut s.theme, pad, focused.as_deref()) {
        theme_rows::Extra::Pass => false,
        theme_rows::Extra::Handled => true,
        theme_rows::Extra::Rename(id) => {
            theme_rows::on_outcome(d, Outcome::Activate(id.into()), window, cx);
            true
        }
        theme_rows::Extra::Run(cmd, delta) => {
            if theme_rows::change(d, &cmd, cx) && delta != 0 {
                d.console.list.focus = d.console.list.focus.saturating_add_signed(delta as isize);
            }
            true
        }
    }
}

pub(super) fn console_hints(d: &SettingsPage) -> Vec<Hint> {
    let Some(s) = d.console_mode.as_ref() else { return Vec::new() };
    let rows = console_rows(d);
    let focused = d.console.list.focused(&rows).map(|r| r.id.to_string());
    let extra = theme_rows::extra_hints(&s.theme, focused.as_deref());
    if s.theme.moving {
        return extra;
    }
    // What the focused row takes (a tab's group opens with A), then X / LT.
    let mut h = d.console.list.hints(&rows);
    h.extend(extra);
    h
}
