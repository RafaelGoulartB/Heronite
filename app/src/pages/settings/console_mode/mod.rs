//! Settings → Console mode, in three views:
//! - Home (`home.rs`): the themes as cards with a picture of each, the
//!   theme in use with a few quick changes beside its picture, and the
//!   startup options of this PC;
//! - the editor (`editor.rs`, a studio in a wide window): every option of
//!   the theme in use in the groups of the console's Customize panel, each
//!   with a ↺ while it differs from the theme it started from, a search
//!   across them, Undo / Redo, and beside them the live picture of the
//!   screen being changed with the theme's name, author, description and
//!   version;
//! - New theme (`editor.rs`): where to start from and a name;
//! - Get more themes (`packages.rs`): the console themes of the Heronite
//!   list, to install; a theme package chosen or dropped is shown there
//!   or on Home before it is installed.
//!
//! The options are the console rows of `console::theme_rows`, drawn here as
//! cards (`form.rs`) and on the TV as one list, so each is written once; the
//! tabs, shelves and menu have their own editors (`editors.rs`, `thumbs.rs`),
//! the colours theirs (`colours.rs`: sets, pickers, contrast), a theme file
//! is looked at before it is imported (`import.rs`) and the pictures are
//! drawn by `preview/`.
//!
//! The state exists only once the section was shown: a user who never opens
//! it reads no `console.json` and no library for it. Every change goes
//! through `console::themes::update`, which saves off the UI thread and
//! updates the console on screen.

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

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::categories::Categories;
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

/// Which of the section's views is on screen.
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
    /// The select whose list is open.
    pub(super) open: Option<String>,
    /// Name, author, description and version of the theme being saved or created.
    pub(super) name: Entity<InputState>,
    pub(super) author: Entity<InputState>,
    pub(super) description: Entity<InputState>,
    pub(super) version: Entity<InputState>,
    /// The saved theme whose details the fields hold (`Some("")`: a theme
    /// not saved yet, so they start empty).
    pub(super) details_of: Option<String>,
    /// The editor's search across every group.
    pub(super) search: Entity<InputState>,
    /// What the editor's picture shows.
    pub(super) screen: Shown,
    /// The colour whose picker is open (a row id: `colors.text`,
    /// `interface.accent`), and the picker.
    pub(super) colour_open: Option<String>,
    pub(super) picker: Option<Entity<crate::ui::colour_picker::ColourPicker>>,
    /// The gallery of themes on Home: its row, which themes it shows, and
    /// whether it should bring the theme in use into view (opened, filtered).
    pub(super) gallery: ScrollHandle,
    pub(super) gallery_filter: home::Gallery,
    pub(super) reveal: bool,
    /// The gallery sliding to another page.
    pub(super) slide: home::SlideCell,
    /// A theme file read and shown before it is imported.
    pub(super) importing: Option<import::Import>,
    /// A console theme package read and shown before it is installed.
    pub(super) installing: Option<packages::Installing>,
    /// Get more themes: the list and its pictures.
    pub(super) online: packages::Online,
    pub(super) view: View,
    /// A theme clicked while the one in use has changes no saved theme
    /// holds: it waits for "Switch anyway".
    pub(super) pending: Option<String>,
    /// The saved theme whose delete waits for a second click.
    pub(super) confirm_delete: Option<String>,
    /// The editor's group of cards (an index of `theme_rows::PANEL`).
    pub(super) group: usize,
    /// New theme: the id of the theme it starts from (`None` = the one in use).
    pub(super) start_from: Option<String>,
    /// The games whose art the pictures use.
    samples: Vec<preview::Sample>,
    /// The pictures' textures, freed while the section is not on screen.
    covers: Option<Covers>,
}

/// The screen of the theme the editor's picture shows.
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
            samples: Vec::new(),
            covers: None,
        }
    }
}

/// A console theme package handed over before the section shows
/// ([`request_package`]).
struct PendingPackage(PathBuf);
impl Global for PendingPackage {}

/// Shows the package at `path` in the installer the next time the section
/// is shown.
pub(super) fn request_package(path: PathBuf, cx: &mut App) {
    cx.set_global(PendingPackage(path));
}

/// The section is on screen: creates the state (once) and reads the saved
/// themes and the library's names for the pickers, off the UI thread; a
/// package handed over goes to the installer.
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
    library_changed(d);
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
pub(super) fn library_changed(d: &mut SettingsPage) {
    let samples = d.storage.library_art().map(|(lib, chains, stages, wide)| preview::samples(lib, chains, stages, wide));
    if let (Some(s), Some(samples)) = (d.console_mode.as_mut(), samples) {
        s.samples = samples;
    }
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
/// shows an error the way the other sections do. The editor's picture turns
/// to the screen the option changes.
pub(super) fn send(d: &mut SettingsPage, outcome: Outcome, window: &mut Window, cx: &mut Context<SettingsPage>) {
    if matches!(&outcome, Outcome::Changed(id, _) if id.as_ref() == "bg-animated") {
        super::appearance::console_apply(d, outcome, window, cx);
        cx.notify();
        return;
    }
    if let (Outcome::Changed(id, _) | Outcome::Activate(id), Some(s)) = (&outcome, d.console_mode.as_mut()) {
        follow(s, id);
    }
    let moved = tab_move(&outcome);
    let tabs_before = d.console_mode.as_ref().map_or(0, |s| s.theme.prefs.theme.tabs.len());
    theme_rows::on_outcome(d, outcome, window, cx);
    if let Some(m) = moved {
        let tabs_after = d.console_mode.as_ref().map_or(0, |s| s.theme.prefs.theme.tabs.len());
        follow_tab(d, m, tabs_before, tabs_after);
    }
    sync_error(d);
    cx.notify();
}

/// Turns the editor's picture to the screen the option `id` changes.
pub(super) fn follow(s: &mut State, id: &str) {
    let tab = id.strip_prefix("tab.").and_then(|r| r.split('.').next()).and_then(|n| n.parse::<usize>().ok());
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
/// the other options as rows. Options that no tab of the theme uses are left
/// out; `hidden` counts them.
pub(super) fn cards(d: &mut SettingsPage, cards: &[Card], window: &mut Window, cx: &mut Context<SettingsPage>) -> (Div, usize) {
    let mut col = div().flex().flex_col().gap(px(12.));
    let mut hidden = 0;
    let theme = d.console_mode.as_ref().map(|s| s.theme.prefs.theme.clone()).unwrap_or_default();
    for c in cards.iter().copied() {
        let body = match c {
            Card::Tabs => editors::tabs(d, window, cx),
            // A list of shelves no screen shows is noise: a line says where they show.
            Card::Shelves if !theme_rows::uses_shelves(&theme) => card_box().py(px(12.)).child(crate::ui::fields::meta_text(tr!(
                "Shelves show in the Shelves, Cinema, Spotlight and Series X layouts; no tab uses one."
            ))),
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

/// Whether the desktop shows the option row `r`: options no tab uses are
/// left out, the focus colour's picker stands for its hex row, and the
/// picture's file matters only while the picture is the theme's own.
pub(super) fn shows(r: &Row, theme: &heronite_data::console_theme::ConsoleTheme) -> bool {
    let own_picture = theme.background.source == heronite_data::console_theme::BackgroundSource::Image;
    theme_rows::applies(&r.id, theme) && r.id.as_ref() != "interface.accent_hex" && (own_picture || r.id.as_ref() != "background.image")
}

/// The window's room for the section's column (the page caps it at 880px).
pub(super) fn column_width(window: &Window) -> f32 {
    room(window).clamp(480., 880.)
}

/// The editor's column is wider: the options and the picture side by side.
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
    rows.retain(|r| !listed(&r.id, "shelf.") && !listed(&r.id, "menu."));
    rows
}

// ---------------------------------------------------------------------------
// Console mode.

pub(super) fn console_rows(d: &SettingsPage) -> Vec<Row> {
    match d.console_mode.as_ref() {
        Some(s) => {
            let mut rows = theme_rows::all_rows(&s.theme.ctx());
            // Appearance is the desktop's; its one switch that plays here too
            // goes with the theme's background.
            let at = rows.iter().position(|r| r.id.as_ref() == "background.motion").map_or(rows.len(), |i| i + 1);
            rows.insert(at, super::appearance::console_animated_row(d));
            group_tabs(rows)
        }
        None => Vec::new(),
    }
}

/// A tab moved up or removed (its rows are named by its place).
#[derive(Clone, Copy)]
enum TabMove {
    Up(usize),
    Remove(usize),
}

fn tab_move(outcome: &Outcome) -> Option<TabMove> {
    let Outcome::Activate(id) = outcome else { return None };
    let (n, what) = id.strip_prefix("tab.")?.split_once('.')?;
    let n = n.parse().ok()?;
    match what {
        "up" => Some(TabMove::Up(n)),
        "remove" => Some(TabMove::Remove(n)),
        _ => None,
    }
}

/// After a tab moved or went away: its group keeps being open (or closed)
/// under its new place, and the focus follows the tab.
fn follow_tab(d: &mut SettingsPage, m: TabMove, before: usize, after: usize) {
    let key = |n: usize| SharedString::from(format!("tab.{n}"));
    let open = d.console.list.open_groups();
    let was = |n: usize| open.contains(&key(n));
    let mut now: std::collections::HashSet<SharedString> = open.iter().filter(|k| !k.starts_with("tab.")).cloned().collect();
    let focus = match m {
        TabMove::Up(n) if n > 0 && after == before => {
            for k in 0..before {
                let from = if k == n - 1 {
                    n
                } else if k == n {
                    n - 1
                } else {
                    k
                };
                if was(from) {
                    now.insert(key(k));
                }
            }
            if n - 1 > 0 {
                format!("tab.{}.up", n - 1)
            } else {
                format!("tab.{}", n - 1)
            }
        }
        TabMove::Remove(n) if after + 1 == before => {
            for k in 0..after {
                if was(if k < n { k } else { k + 1 }) {
                    now.insert(key(k));
                }
            }
            format!("tab.{}", n.min(after.saturating_sub(1)))
        }
        _ => {
            d.console.list.set_open_groups(open);
            return;
        }
    };
    d.console.list.set_open_groups(now);
    let rows = console_rows(d);
    d.console.list.focus_id(&rows, &focus);
}

/// Each tab's rows (`tab.<n>.*`, under their "Tab n" heading) as a group:
/// closed, it shows the tab's name, layout and games in one line.
fn group_tabs(rows: Vec<Row>) -> Vec<Row> {
    let tab_of = |id: &str| id.strip_prefix("tab.").and_then(|r| r.split_once('.')).map(|(n, _)| n.to_string());
    let mut out: Vec<Row> = Vec::with_capacity(rows.len() + 4);
    let mut current: Option<String> = None;
    for r in rows {
        match tab_of(&r.id) {
            Some(n) => {
                if current.as_deref() != Some(n.as_str()) {
                    // The heading before the tab's rows becomes its group.
                    if out.last().is_some_and(|h| h.value == crate::console::list::Value::Header) {
                        out.pop();
                    }
                    let parent = format!("tab.{n}");
                    let number = n.parse::<usize>().map_or(0, |i| i + 1);
                    // "Tab 1 · Installed": the name is in the label, not the summary.
                    let label = match &r.value {
                        crate::console::list::Value::Text(name) if r.id.ends_with(".name") && !name.is_empty() => {
                            format!("{} \u{b7} {name}", tr!("Tab {n}", n = number))
                        }
                        _ => tr!("Tab {n}", n = number),
                    };
                    out.push(Row::group(parent, label));
                    current = Some(n.clone());
                }
                out.push(r.child_of(format!("tab.{n}")));
            }
            None => {
                current = None;
                out.push(r);
            }
        }
    }
    // The group says the tab's name, layout and games.
    for i in 0..out.len() {
        if out[i].parent.is_none() && out[i].id.starts_with("tab.") && i + 1 < out.len() && out[i + 1].parent.as_ref() == Some(&out[i].id) {
            let kids: Vec<String> = out[i + 1..]
                .iter()
                .take_while(|k| k.parent.as_ref() == Some(&out[i].id))
                .filter_map(|k| match &k.value {
                    crate::console::list::Value::Choice { options, index } => options.get(*index).map(|o| o.to_string()),
                    _ => None,
                })
                .collect();
            out[i].summary = Some(kids.join(" \u{b7} ").into());
        }
    }
    out
}

/// X, LT and the moving of a row; whether the press was used.
pub(super) fn console_extra_pad(d: &mut SettingsPage, pad: Pad, cx: &mut Context<SettingsPage>) -> bool {
    let rows = console_rows(d);
    let focused = d.console.list.focused(&rows).map(|r| r.id.to_string());
    let Some(s) = d.console_mode.as_mut() else { return false };
    match theme_rows::extra_pad(&mut s.theme, pad, focused.as_deref()) {
        theme_rows::Extra::Pass => false,
        theme_rows::Extra::Handled => true,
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
