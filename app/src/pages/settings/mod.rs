//! Settings page (☰ → Settings, Ctrl ,): the ONE place for configuration.

mod about;
mod achievements;
mod advanced;
pub(crate) mod appearance;
mod audio;
mod backup;
mod cloud;
mod console;
mod console_mode;
mod controls;
mod defaults;
pub(crate) mod extensions;
mod hooks;
mod integrations;
mod launchers;
mod library;
pub mod logs;
mod mangohud;
mod metadata;
mod mods;
mod nav_keys;
mod overlay;
mod palette;
mod quick_launch;
mod replay;
mod saves;
mod saves_restore;
mod screenshots;
mod search;
mod section;
mod shortcuts;
mod storage;
pub mod sysinfo;
mod topics;
mod updates;

use topics::{Place, Topic};

pub use advanced::open_folder;
pub use backup::format_time;
pub use launchers::launcher_icon;
pub(crate) use metadata::labels as metadata_labels;
pub use section::Section;

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::base::input::{InputEvent, InputState, MoveDown};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::settings::{self as store, EffectiveSettings};
use heronite_data::Library;
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_sync::cloud::Upload;

use super::{Page, PageCtx, PageEvent};
use crate::dialogs::settings_panel::logic::Section as HSection;
use crate::dialogs::settings_panel::{GlobalView, SettingsPanel};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{close_button, help_text, icon_button, kbd, nav_pill, section_title};
use crate::ui::fields::search_box_with;
use crate::ui::glass::glass_panel;
use crate::ui::{with_scrollbar, SHEET_BAR_INSET};

const FIND_FRAMES: u8 = 30;

const NAV_W: f32 = 264.;
/// Widest the header and the content of a section get, the same for all of
/// them so nothing moves sideways from one to the next.
const COLUMN_W: f32 = super::side_nav::BODY_MAX;
/// Width of the column of icons a narrow window shows instead of the list.
const RAIL_W: f32 = 60.;
const COMPACT_BELOW: f32 = 1000.;

fn window_w(window: &Window) -> f32 {
    f32::from(crate::ui::content_size(window).width)
}

/// The section list is a column of icons (the window is narrow).
fn compact(window: &Window) -> bool {
    window_w(window) < COMPACT_BELOW
}

/// The content's padding on each side.
fn pad_x(window: &Window) -> f32 {
    if compact(window) {
        22.
    } else {
        36.
    }
}

/// The room beside the section list: the window without the sheet's inset
/// and its 1px borders, and the content's padding.
pub(crate) fn room(window: &Window) -> f32 {
    let nav = if compact(window) { RAIL_W } else { NAV_W };
    (window_w(window) - 26. - nav - 2. * pad_x(window)).max(0.)
}

/// The width of a section's content.
fn column_w(window: &Window) -> f32 {
    room(window).min(COLUMN_W)
}

struct PendingSection(Section);
impl Global for PendingSection {}

/// Makes the Settings page open on `section` the next time it is shown
/// (call before navigating to it).
pub fn request_section(section: Section, cx: &mut App) {
    cx.set_global(PendingSection(section));
}

fn take_requested_section(cx: &mut App) -> Option<Section> {
    cx.has_global::<PendingSection>().then(|| cx.remove_global::<PendingSection>().0)
}

pub fn request_console_package(path: std::path::PathBuf, cx: &mut App) {
    request_section(Section::ConsoleMode, cx);
    console_mode::request_package(path, cx);
}

struct Offer {
    settings: EffectiveSettings,
    chain: Vec<ImageRef>,
    library: Option<LibraryOffer>,
}
impl Global for Offer {}

pub struct LibraryOffer {
    pub lib: Arc<Library>,
    pub art: crate::images::ArtChains,
}

/// Called by the Collection right before it shows the Settings page.
pub fn offer(settings: EffectiveSettings, chain: Vec<ImageRef>, library: Option<LibraryOffer>, cx: &mut App) {
    cx.set_global(Offer { settings, chain, library });
}

pub struct SettingsPage {
    ctx: PageCtx,
    settings: EffectiveSettings,
    error: Option<SharedString>,
    appearance: appearance::State,
    screenshots: screenshots::State,
    achievements: achievements::State,
    metadata: metadata::State,
    backup: backup::State,
    saves: saves::State,
    saves_restore: saves_restore::State,
    cloud: cloud::State,
    section: Section,
    topic: Option<Topic>,
    /// The tab each item of the list was left on, for the next visit.
    left_on: HashMap<Section, Place>,
    reveal_section: bool,
    global: Option<Entity<SettingsPanel>>,
    defaults: Option<Entity<SettingsPanel>>,
    /// The section list shows the categories under Game defaults.
    defaults_open: bool,
    /// The window is narrow: the list is a column of icons.
    compact: bool,
    defaults_section: HSection,
    library: library::State,
    launchers: launchers::State,
    integrations: integrations::State,
    audio: audio::State,
    overlay: overlay::State,
    replay: replay::State,
    mangohud: mangohud::State,
    quick_launch: quick_launch::State,
    extensions: extensions::State,
    mods: mods::State,
    storage: storage::State,
    advanced: advanced::State,
    about: about::State,
    logs: logs::State,
    console_mode: Option<console_mode::State>,
    controls: controls::State,
    console: console::ConsoleState,
    nav_scroll: ScrollHandle,
    /// The scroll of the icons a narrow window shows instead of the list.
    rail_scroll: ScrollHandle,
    nav_open: bool,
    nav_search: Entity<InputState>,
    nav_query: String,
    nav_lang: heronite_i18n::Lang,
    nav_focus: FocusHandle,
    /// The list's item the keyboard is on (not its number: the lines under
    /// Game defaults come and go above the rest).
    nav_cursor: Option<search::Pick>,
    nav_bounds: nav_keys::ItemBounds,
    content_scroll: ScrollHandle,
    find_frames: u8,
    find_task: Option<Task<()>>,
}

impl EventEmitter<PageEvent> for SettingsPage {}

impl SettingsPage {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // `HERONITE_DEBUG_PAGE=settings:<section>[:<defaults tab>]`.
        let debug = crate::env::value("HERONITE_DEBUG_PAGE");
        let mut parts = debug.as_deref().unwrap_or("").split(':').skip(1);
        let section = take_requested_section(cx)
            .or_else(|| parts.next().and_then(Section::parse))
            .filter(|s| s.available())
            .unwrap_or(Section::General);
        let defaults_section = match parts.next() {
            Some("start") => HSection::Start,
            Some("graphics") => HSection::Graphics,
            Some("performance") => HSection::Performance,
            _ => HSection::Compatibility,
        };
        let (settings, chain, library) = match cx.has_global::<Offer>().then(|| cx.remove_global::<Offer>()) {
            Some(o) => (o.settings, o.chain, o.library),
            // The Collection has not loaded its library yet: read the file.
            None => (store::load(&ctx.data_paths).unwrap_or_default(), Vec::new(), None),
        };
        let mut storage = storage::State::new(&ctx);
        if let Some(l) = library {
            storage.set_library(l.lib, l.art);
        }
        let appearance = appearance::State::new(&ctx, &settings, chain, window, cx);
        let screenshots = screenshots::State::new(&ctx, &settings, window, cx);
        let achievements = achievements::State::new(window, cx);
        let backup = backup::State::new(&ctx, &settings, window, cx);
        let saves = saves::State::new(&ctx, &settings, window, cx);
        let cloud = cloud::State::new(&ctx, window, cx);
        // `HERONITE_DEBUG_SETTINGS_SEARCH=<text>[!]`: the section list filtered by it (`!`: and Enter).
        let debug_search = crate::env::value("HERONITE_DEBUG_SETTINGS_SEARCH").unwrap_or_default();
        let debug_enter = debug_search.ends_with('!');
        let nav_query = debug_search.trim_end_matches('!').trim().to_string();
        let nav_search = crate::ui::fields::new_input(window, cx, &nav_query, tr!("Search settings"));
        cx.subscribe_in(&nav_search, window, |this, state, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                this.nav_query = state.read(cx).value().trim().to_string();
                this.nav_cursor = None;
                this.nav_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(hit) = search::search(&this.nav_query).first() {
                    this.pick(hit.pick(), window, cx);
                }
            }
            _ => {}
        })
        .detach();
        let mut this = Self {
            settings,
            error: None,
            appearance,
            screenshots,
            achievements,
            metadata: Default::default(),
            backup,
            saves,
            saves_restore: Default::default(),
            cloud,
            library: library::State::new(&ctx),
            launchers: launchers::State::new(cx),
            integrations: integrations::State::new(window, cx),
            audio: audio::State::default(),
            overlay: overlay::State::new(&ctx, cx),
            replay: replay::State::new(&ctx, cx),
            mangohud: mangohud::State::new(window, cx),
            quick_launch: quick_launch::State::new(cx),
            extensions: Default::default(),
            mods: mods::State::new(window, cx),
            storage,
            advanced: advanced::State::default(),
            about: about::State::default(),
            logs: logs::State::default(),
            console_mode: None,
            controls: controls::State::new(cx),
            console: Default::default(),
            nav_scroll: ScrollHandle::new(),
            rail_scroll: ScrollHandle::new(),
            nav_open: false,
            nav_search,
            nav_query,
            nav_lang: heronite_i18n::current(),
            nav_focus: cx.focus_handle(),
            nav_cursor: None,
            nav_bounds: Default::default(),
            content_scroll: ScrollHandle::new(),
            find_frames: 0,
            find_task: None,
            ctx,
            section,
            topic: None,
            left_on: HashMap::new(),
            reveal_section: true,
            global: None,
            defaults: None,
            defaults_open: true,
            compact: false,
            defaults_section,
        };
        this.on_section_shown(window, cx);
        if let Some(hit) = search::search(&this.nav_query).first().filter(|_| debug_enter) {
            this.pick(hit.pick(), window, cx);
        }
        // `HERONITE_DEBUG_SETTINGS_KEYS=down,down,enter`: keystrokes typed in the search, a moment apart.
        if let Some(keys) = crate::env::value("HERONITE_DEBUG_SETTINGS_KEYS") {
            cx.spawn_in(window, async move |this, cx| {
                let pause = || std::time::Duration::from_millis(400);
                cx.background_executor().timer(pause()).await;
                this.update_in(cx, |this, window, cx| this.focus_search(window, cx)).ok();
                for k in keys.split(',').filter(|k| !k.is_empty()) {
                    cx.background_executor().timer(pause()).await;
                    // `lang:<code>` switches the interface language instead.
                    if let Some(lang) = k.strip_prefix("lang:").and_then(|c| heronite_i18n::Lang::ALL.into_iter().find(|l| l.code() == c)) {
                        heronite_i18n::set(lang);
                        cx.update(|window, _| window.refresh()).ok();
                    } else if let Ok(ks) = Keystroke::parse(k) {
                        cx.update(|window, cx| window.dispatch_keystroke(ks, cx)).ok();
                    }
                }
            })
            .detach();
        }
        if let Some(updater) = crate::services::update::get(cx) {
            cx.observe(&updater, |_, _, cx| cx.notify()).detach();
        }
        if crate::env::value("HERONITE_DEBUG_SETTINGS_ACTION").is_some() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(600)).await;
                this.update(cx, |this, cx| this.debug_action(cx)).ok();
            })
            .detach();
        }
        this
    }

    fn debug_action(&mut self, cx: &mut Context<Self>) {
        let Some(action) = crate::env::value("HERONITE_DEBUG_SETTINGS_ACTION") else { return };
        match action.split_once(':').unwrap_or((action.as_str(), "")) {
            ("unhide", app) => self.library_unhide(app.to_string(), cx),
            ("unhide-all", _) => self.library_clear("hidden", cx),
            ("fav-clear", _) => self.library_clear("favourites", cx),
            ("recent-clear", _) => self.library_clear("recent", cx),
            ("max-recent", n) => self.set_max_recent(n.parse().unwrap_or(5), cx),
            ("show-hidden", v) => self.set_show_hidden(v == "on", cx),
            ("clear-cache", _) => self.clear_cache(cx),
            ("gpu-menu", _) => self.advanced.debug_open_gpu_menu(),
            ("gpu-pick", id) => self.set_interface_gpu(heronite_data::interface_gpu::InterfaceGpu::parse(id), cx),
            ("bring-in", id) => self.launchers.debug_bring_in(id, cx),
            ("playnite-zip", path) => launchers::debug_zip(self, path, cx),
            ("ask", which) => {
                if !library::debug_ask(self, which) {
                    self.launchers.debug_ask(which);
                }
                cx.notify();
            }
            (a @ ("backup-now" | "backup-open" | "backup-confirm"), n) => backup::debug_action(self, a, n.parse().unwrap_or(0), cx),
            _ => {}
        }
    }

    /// Called when the page is shown again: lists and flags may have changed
    /// from the Collection (context menu, header).
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        appearance::refresh(self, window, cx);
        if cx.has_global::<Offer>() {
            // Another game may be focused now; the settings are re-read below.
            let offer = cx.remove_global::<Offer>();
            self.appearance.set_chain(offer.chain);
            if let Some(l) = offer.library {
                self.storage.set_library(l.lib, l.art);
                console_mode::library_changed(self, cx);
            }
        }
        // Before the section shows: Library then has no first read to do.
        self.library.reload(&self.ctx, cx);
        if let Some(section) = take_requested_section(cx) {
            self.select(section, window, cx);
        }
        self.logs.refresh(cx);
        if let Some(panel) = &self.defaults {
            panel.update(cx, |p, cx| p.refresh_wine(cx));
        }
        let data_paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(fresh) = cx.background_spawn(async move { store::load(&data_paths) }).await {
                this.update(cx, |this, cx| {
                    this.settings = fresh;
                    this.metadata.settings_changed();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        self.on_section_shown(window, cx);
        cx.notify();
    }

    /// The Collection hid the page: its sections free what only a visible one
    /// needs (`refresh` brings it back when the page is shown).
    pub fn hidden(&mut self, window: &mut Window) {
        controls::hidden(self);
        self.launchers.dismiss();
        self.library.page_hidden();
        self.storage.page_hidden(window);
        console_mode::hidden(self, window);
        self.logs.release();
    }

    /// The Collection reloaded its library while the page is on screen (a
    /// game was uninstalled from Storage): Storage looks again.
    pub fn set_library(&mut self, offer: LibraryOffer, cx: &mut Context<Self>) {
        let changed = self.storage.set_library(offer.lib, offer.art);
        console_mode::library_changed(self, cx);
        if changed {
            metadata::library_changed(self, cx);
        }
        if changed && self.section == Section::Storage {
            storage::State::shown(self, cx);
        }
    }

    /// Records the result of a settings write (any Collection section) and
    /// tells the Collection to reload.
    fn saved(&mut self, result: anyhow::Result<EffectiveSettings>, cx: &mut Context<Self>) {
        match result {
            Ok(s) => {
                self.settings = s;
                self.metadata.settings_changed();
                self.error = None;
                cx.emit(PageEvent::LibraryChanged);
            }
            Err(err) => self.error = Some(format!("{err:#}").into()),
        }
        cx.notify();
    }

    /// Records the background's new look. The Collection draws with it, and
    /// has no reason to read the library again.
    fn background_saved(&mut self, result: anyhow::Result<EffectiveSettings>, cx: &mut Context<Self>) {
        match result {
            Ok(s) => {
                self.settings = s.clone();
                self.error = None;
                cx.emit(PageEvent::BackgroundChanged(Box::new(s)));
            }
            Err(err) => self.error = Some(format!("{err:#}").into()),
        }
        cx.notify();
    }

    /// Drops the questions before a destructive action (Other launchers,
    /// Library); true when one was open.
    fn dismiss_confirms(&mut self) -> bool {
        let launchers = self.launchers.dismiss();
        let library = self.library.dismiss();
        launchers || library
    }

    fn select(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if !section.available() || self.section == section {
            return;
        }
        self.left_on.insert(self.section.home(), Place { section: self.section, topic: self.topic });
        self.section = section;
        self.topic = None;
        self.reveal_section = true;
        self.content_scroll.set_offset(Point::default());
        self.error = None;
        self.dismiss_confirms();
        self.library.tab_left();
        self.on_section_shown(window, cx);
        cx.notify();
    }

    /// Starts the background work a section needs.
    fn on_section_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.section, Section::Overlay | Section::Replay) {
            audio::refresh(self, cx);
        }
        if self.section != Section::Storage {
            self.storage.section_hidden(window);
        }
        if self.section != Section::Logs {
            self.logs.release();
        }
        if self.section != Section::ConsoleMode {
            console_mode::hidden(self, window);
        }
        match self.section {
            Section::Library => self.library.shown(&self.ctx, cx),
            Section::Advanced => self.advanced.measure(&self.ctx, cx),
            Section::About => self.about.load(&self.ctx, cx),
            Section::Hooks => hooks::shown(cx),
            Section::Screenshots => self.screenshots.shown(cx),
            Section::Achievements => achievements::shown(self, cx),
            Section::Controls => controls::shown(self, cx),
            Section::Overlay => overlay::shown(cx),
            Section::Launchers => launchers::shown(self, cx),
            Section::Replay => replay::shown(self, cx),
            Section::MangoHud => mangohud::shown(self, window, cx),
            Section::Saves => saves::State::shown(self, window, cx),
            Section::Storage => storage::State::shown(self, cx),
            Section::Mods => mods::shown(cx),
            Section::Backups => backup::shown(self, cx),
            Section::Cloud => cloud::shown(self, window, cx),
            Section::ConsoleMode => console_mode::shown(self, window, cx),
            Section::Extensions => extensions::shown(self, window, cx),
            Section::Metadata => metadata::shown(self, window, cx),
            _ => {}
        }
    }

    fn panel_for(&mut self, view: GlobalView, window: &mut Window, cx: &mut Context<Self>) -> Entity<SettingsPanel> {
        if self.global.is_none() {
            let data_paths = self.ctx.data_paths.clone();
            let panel = cx.new(|cx| SettingsPanel::new_global(data_paths, view, window, cx));
            cx.observe(&panel, |_, _, cx| cx.notify()).detach();
            self.global = Some(panel);
        }
        self.global.clone().expect("created above")
    }

    /// `body` above the row saying whether it goes to the cloud account
    /// (Backups, Saves, Screenshots).
    fn with_cloud_row(&self, upload: Upload, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        div().flex().flex_col().gap(px(18.)).child(body).child(cloud::link_row(self, upload, cx)).into_any_element()
    }

    /// Body of a Collection section plus the last write error, if any.
    fn collection_section(body: AnyElement, error: Option<SharedString>) -> AnyElement {
        let error = error.map(|e| library::notice_line(e, true));
        div().flex().flex_col().child(body).children(error).into_any_element()
    }

    /// Left column of the sheet: the search and the section pills, with a
    /// scrollbar when the window is too short for all of them.
    fn nav(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let mut col = div()
            .id("settings-nav")
            .track_focus(&self.nav_focus)
            .on_key_down(cx.listener(Self::nav_key))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.nav_scroll)
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            .flex()
            .flex_col()
            .px(px(12.))
            .pb(px(18.));
        // Items are numbered in `nav_items` order: the keyboard cursor is one of them.
        let cursor = self.nav_cursor_shown(window);
        let mut ix = 0;
        let mut next = || {
            ix += 1;
            ix - 1
        };
        let layer = |ix: usize, radius: f32| nav_keys::item_layer(&self.nav_bounds, ix, cursor == Some(ix), px(radius));
        let listed = self.nav_query.is_empty() && self.defaults_listed();
        let pill = |s: Section, ix: usize, cx: &mut Context<Self>| {
            // Open over its categories, the one shown has the tint.
            let on = if self.nav_query.is_empty() { self.section.home() } else { self.section };
            let active = on == s && !(s == Section::GameDefaults && listed);
            let (label, mark) = if self.nav_query.is_empty() { s.item() } else { s.found_as() };
            nav_pill(SharedString::from(format!("settings-nav-{s:?}")), mark, label, active)
                .child(layer(ix, 10.))
                .when(s == Section::GameDefaults && self.section == s && self.nav_query.is_empty(), |d| {
                    let mark = if listed { Icon::ExpandLess } else { Icon::ExpandMore };
                    d.child(div().flex_1()).child(crate::ui::icon(mark, px(16.), theme::text_muted()))
                })
                .on_click(cx.listener(move |this, _, window, cx| this.nav_clicked(search::Pick::Section(s), window, cx)))
        };
        if self.nav_query.is_empty() {
            let mut child = 0;
            for (group, sections) in Section::listed() {
                col = col.child(group_heading(tr(group)));
                child += 1;
                for s in sections {
                    if self.reveal_section && self.section.home() == s {
                        self.nav_scroll.scroll_to_item(child);
                    }
                    col = col.child(pill(s, next(), cx));
                    child += 1;
                    if s == Section::GameDefaults && listed {
                        let lines = self.defaults_lines(|| layer(next(), 9.), cx);
                        child += 1;
                        col = col.child(lines);
                    }
                }
            }
        } else {
            // The matches, best first, without the group captions: each
            // section with the settings found in it. Enter opens the first.
            let hits = search::search(&self.nav_query);
            if !hits.is_empty() {
                col = col.child(group_heading(tr!("Sections")));
            } else {
                col = col.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .text_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .pt(px(32.))
                        .text_size(px(14.))
                        .child(crate::ui::icon(Icon::FaSearch, px(22.), theme::text_dim()))
                        .child(tr!("No settings match"))
                        .child(help_text(tr!("Try another word: the search looks in every category."))),
                );
            }
            // What Enter opens: the cursor's item, else the best match.
            let best = hits.first().map(search::Hit::pick);
            let enter = |ix: usize, pick: search::Pick| cursor.map_or(best == Some(pick), |c| c == ix);
            // Its ↵ (a pill's label does not fill it: a spacer pushes the ↵ right).
            let hint = |d: Stateful<Div>, on: bool, spacer: bool| {
                d.when(on, |d| d.when(spacer, |d| d.child(div().flex_1())).child(kbd("\u{21b5}")))
            };
            for hit in hits {
                let section = hit.section;
                let ix = next();
                let pick = search::Pick::Section(section);
                col = col.child(hint(pill(section, ix, cx), enter(ix, pick), true));
                if hit.settings.is_empty() {
                    continue;
                }
                let mut sub = div().flex().flex_col().ml(px(20.)).mb(px(4.)).pl(px(6.)).border_l_1().border_color(theme::ink_a(0.1));
                for setting in hit.settings {
                    let pick = search::Pick::Setting(section, setting);
                    let ix = next();
                    let row = div()
                        .id(SharedString::from(format!("settings-find-{section:?}-{}", setting.label)))
                        .relative()
                        .child(layer(ix, 10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(10.))
                        .text_size(px(13.))
                        .line_height(px(17.))
                        .text_color(theme::nav_text())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::ink_a(0.05)).text_color(theme::text_bright()))
                        .child(div().flex_1().min_w_0().child(search::shown(setting.label)))
                        .on_click(cx.listener(move |this, _, window, cx| this.nav_clicked(pick, window, cx)));
                    sub = sub.child(hint(row, enter(ix, pick), false));
                }
                col = col.child(sub);
            }
        }
        let list = with_scrollbar(div().flex_1().min_h_0().child(col), "settings-nav-scrollbar", &self.nav_scroll, 2., 0.);
        sidebar(NAV_W).child(div().flex_none().px(px(16.)).pt(px(24.)).pb(px(8.)).child(self.nav_search_box(cx))).child(list)
    }

    /// The section list of a narrow window: the search's button, then an
    /// icon per section (its name under the pointer), a line between groups.
    fn rail(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let cursor = if self.nav_open { None } else { self.nav_cursor_shown(window) };
        let search = div()
            .id("settings-rail-search")
            .flex_none()
            .size(px(40.))
            .rounded(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::ink_a(0.05))
            .cursor_pointer()
            .hover(|s| s.bg(theme::ink_a(0.09)))
            .tooltip(crate::ui::tooltip(tr!("Search settings")))
            .child(crate::ui::icon(Icon::FaSearch, px(15.), theme::nav_text()))
            .on_click(cx.listener(|this, _, window, cx| {
                this.nav_open = true;
                this.focus_search(window, cx);
            }));
        let mut col = div()
            .id("settings-rail")
            .track_focus(&self.nav_focus)
            .on_key_down(cx.listener(Self::nav_key))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.rail_scroll)
            .flex()
            .flex_col()
            .items_center()
            .pb(px(16.));
        let mut ix = 0;
        let mut first = true;
        let mut child = 0;
        for (_, sections) in Section::listed() {
            col = col.child(div().flex_none().w(px(24.)).h(px(1.)).my(px(10.)).when(!first, |d| d.bg(theme::row_separator())));
            first = false;
            child += 1;
            for s in sections {
                let active = self.section.home() == s;
                let (label, mark) = s.item();
                if self.reveal_section && active {
                    self.rail_scroll.scroll_to_item(child);
                }
                child += 1;
                let at = ix;
                ix += 1;
                col = col.child(
                    div()
                        .id(SharedString::from(format!("settings-rail-{s:?}")))
                        .relative()
                        .flex_none()
                        .size(px(40.))
                        .mb(px(2.))
                        .rounded(px(12.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(active, |d| d.bg(theme::accent_tint()))
                        .when(!active, |d| d.hover(|s| s.bg(theme::ink_a(0.05))))
                        .tooltip(crate::ui::tooltip(label))
                        .child(crate::ui::icon(mark, px(18.), if active { theme::accent() } else { theme::nav_text() }))
                        .when(!self.nav_open, |d| d.child(nav_keys::item_layer(&self.nav_bounds, at, cursor == Some(at), px(12.))))
                        .on_click(cx.listener(move |this, _, window, cx| this.nav_clicked(search::Pick::Section(s), window, cx))),
                );
            }
        }
        let list = with_scrollbar(div().flex_1().min_h_0().w_full().child(col), "settings-rail-scrollbar", &self.rail_scroll, 0., 0.);
        sidebar(RAIL_W).items_center().pt(px(18.)).child(search).child(list)
    }

    /// The whole section list over the page of a narrow window, while the
    /// search or the list has the keyboard; a click beside it closes it.
    fn nav_overlay(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.nav_search.read(cx).focus_handle(cx).is_focused(window) {
            self.nav_open = true;
        }
        let keyboard = self.nav_focus.is_focused(window) || self.nav_search.read(cx).focus_handle(cx).is_focused(window);
        if !self.nav_open || !keyboard {
            self.nav_open = false;
            return None;
        }
        let list = crate::ui::glass::glass_menu_surface(theme::R_SHEET).absolute().top_0().bottom_0().left_0().child(self.nav(window, cx));
        let shade = div().id("settings-nav-shade").absolute().inset_0().rounded(px(theme::R_SHEET)).bg(theme::black_a(0.25)).on_click(
            cx.listener(|this, _, window, cx| {
                this.nav_open = false;
                window.focus(&this.nav_focus, cx);
                cx.notify();
            }),
        );
        Some(div().absolute().inset_0().child(shade).child(list))
    }

    /// The search above the section list, with a clear button once something is typed.
    fn nav_search_box(&self, cx: &mut Context<Self>) -> Div {
        let clear = (!self.nav_query.is_empty()).then(|| {
            icon_button("settings-search-clear", Icon::Close, 14., true)
                .on_click(cx.listener(|this, _, window, cx| this.clear_nav_search(window, cx)))
                .into_any_element()
        });
        div()
            .on_action(cx.listener(|this, _: &MoveDown, window, cx| this.nav_enter_list(window, cx)))
            .child(search_box_with(&self.nav_search, clear.unwrap_or_else(|| kbd("Ctrl F").into_any_element())))
    }

    /// Opens what the search found: a section, or a setting (its section and
    /// Game defaults tab, scrolled to it, flashing for a moment).
    fn pick(&mut self, pick: search::Pick, window: &mut Window, cx: &mut Context<Self>) {
        let (section, setting) = match pick {
            // Again on Game defaults: its lines fold or open.
            search::Pick::Section(Section::GameDefaults) if self.section == Section::GameDefaults && self.nav_query.is_empty() => {
                return self.toggle_defaults_list(cx);
            }
            // An item of the list: the tab it was left on, else its first.
            search::Pick::Section(item) if self.nav_query.is_empty() => {
                if self.section.home() != item {
                    let first = item.family().next().unwrap_or(item);
                    let place = self.left_on.get(&item).copied().unwrap_or(Place { section: first, topic: None });
                    self.open_place(place, window, cx);
                }
                (self.section, None)
            }
            search::Pick::Section(section) => (section, None),
            search::Pick::Defaults(tab) => {
                self.show_defaults(tab, window, cx);
                (Section::GameDefaults, None)
            }
            search::Pick::Setting(section, setting) => (section, Some(setting)),
        };
        if self.nav_open {
            self.nav_open = false;
            self.clear_nav_search(window, cx);
            self.nav_cursor = Some(search::Pick::Section(section.home()));
            window.focus(&self.nav_focus, cx);
        }
        self.select(section, window, cx);
        let Some(mut setting) = setting else {
            crate::ui::find::clear();
            self.find_frames = 0;
            return;
        };
        if let Some(topic) = Topic::for_setting(section, setting.label) {
            self.choose_topic(topic, cx);
        }
        if let Some(tab) = setting.tab {
            self.show_defaults(tab, window, cx);
            self.defaults_panel(window, cx).update(cx, |p, _| p.uncover(setting.label));
        }
        if section == Section::Cloud {
            cloud::reveal(self, setting.label);
        }
        if section == Section::Achievements {
            achievements::reveal(self, setting.label);
        }
        if section == Section::Replay {
            setting.label = replay::reveal(self, setting.label, cx);
        }
        if section == Section::MangoHud {
            mangohud::reveal(self, setting.label);
        }
        if section == Section::Metadata {
            metadata::reveal(self, setting.label);
        }
        crate::ui::find::set_target(search::shown(setting.label));
        self.find_frames = FIND_FRAMES;
        self.find_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::ui::find::FLASH).await;
            this.update(cx, |_, cx| {
                crate::ui::find::clear();
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Scrolls the content to the setting picked in the search once it was
    /// drawn (its bounds come from the frame before), a quarter down the view.
    fn scroll_to_found(&mut self, window: &mut Window) {
        if self.find_frames == 0 {
            return;
        }
        let Some(target) = crate::ui::find::target_bounds() else {
            // Not drawn yet (a section that loads first), or not at all.
            self.find_frames -= 1;
            window.request_animation_frame();
            return;
        };
        self.find_frames = 0;
        let view = self.content_scroll.bounds();
        let offset = f32::from(self.content_scroll.offset().y);
        let max = f32::from(self.content_scroll.max_offset().y);
        let top = f32::from(target.top() - view.top()) - offset;
        let y = (top - f32::from(view.size.height) / 4.).clamp(0., max.max(0.));
        self.content_scroll.set_offset(point(px(0.), px(-y)));
        window.request_animation_frame();
    }

    /// Esc in a field of the page (the Collection asks): empties the search
    /// when it has the keyboard and text.
    pub fn search_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let focused = self.nav_search.read(cx).focus_handle(cx).is_focused(window);
        if !focused || self.nav_query.is_empty() {
            return false;
        }
        self.clear_nav_search(window, cx);
        true
    }

    /// Empties the nav's search: every section shows again.
    fn clear_nav_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_search.update(cx, |s, cx| s.set_value("", window, cx));
        self.nav_query.clear();
        self.reveal_section = true;
        self.nav_cursor = None;
        cx.notify();
    }

    /// Ctrl F on the page: the keyboard in the nav's search, its text selected.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_open = compact(window);
        self.nav_search.update(cx, |s, cx| {
            s.select_all(window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// The content of the current section.
    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let section = self.section;
        match section {
            Section::General | Section::Downloads | Section::Advanced => {
                let view = match self.topic {
                    Some(Topic::Paths) => GlobalView::Folders,
                    Some(Topic::Games) => GlobalView::GameBehaviour,
                    Some(Topic::Wine) => GlobalView::Wine,
                    _ => section.global_view().expect("global view"),
                };
                let panel = self.panel_for(view, window, cx);
                panel.update(cx, |p, cx| p.set_global_view(view, cx));
                let mut col = div().flex().flex_col().child(panel);
                if section == Section::Advanced {
                    col = col.child(self.advanced_extras(cx));
                }
                col.into_any_element()
            }
            Section::GameDefaults => self.defaults_view(window, cx),
            Section::Library => self.library_section(window, cx).into_any_element(),
            Section::Storage => storage::render(self, window, cx),
            Section::Mods => mods::render(self, window, cx),
            Section::Controls => controls::render(self, window, cx),
            Section::Overlay => overlay::render(self, window, cx),
            Section::Launchers => launchers::render(self, cx),
            Section::Integrations => integrations::render(self, window, cx),
            Section::Replay => replay::render(self, window, cx),
            Section::MangoHud => mangohud::render(self, window, cx),
            Section::QuickLauncher => quick_launch::render(self, window, cx),
            Section::Extensions => extensions::render(self, window, cx),
            Section::Appearance => Self::collection_section(appearance::render(self, window, cx), self.error.clone()),
            Section::Metadata => Self::collection_section(metadata::render(self, window, cx), self.error.clone()),
            Section::Achievements => achievements::render(self, window, cx),
            Section::Screenshots => {
                let body = screenshots::render(self, window, cx);
                let body = self.with_cloud_row(Upload::Captures, body, cx);
                Self::collection_section(body, self.error.clone())
            }
            Section::Saves => {
                let body = div()
                    .flex()
                    .flex_col()
                    .child(saves::render(self, window, cx))
                    // Restoring needs Ludusavi: the card above says how to get it.
                    .when(!self.saves.missing(), |d| d.child(div().mt(px(12.)).child(saves_restore::render(self, window, cx))))
                    .into_any_element();
                let body = self.with_cloud_row(Upload::Saves, body, cx);
                Self::collection_section(body, self.error.clone())
            }
            Section::Backups => {
                let body = backup::render(self, window, cx);
                let body = self.with_cloud_row(Upload::Backups, body, cx);
                Self::collection_section(body, self.error.clone())
            }
            Section::Cloud => cloud::render(self, window, cx),
            Section::ConsoleMode => console_mode::render(self, window, cx),
            Section::Hooks => hooks::render(cx),
            Section::Logs => self.logs_section(cx),
            Section::About => self.about_section(cx).into_any_element(),
        }
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        self.scroll_to_found(window);
        let lang = heronite_i18n::current();
        if self.nav_lang != lang {
            self.nav_lang = lang;
            self.nav_search.update(cx, |s, cx| s.set_placeholder(tr!("Search settings"), window, cx));
        }
        let section = self.section;
        if self.compact != compact(window) {
            self.compact = compact(window);
            self.reveal_section = true;
        }
        // The console theme editor fills the height and scrolls its parts itself.
        let studio = section == Section::ConsoleMode && console_mode::is_studio(self);
        let body = self.render_body(window, cx);
        let (name, mark) = section.item();
        let heading = match section {
            Section::GameDefaults => self.defaults_title(window, cx),
            _ => section_title(name),
        };
        let title = div()
            .flex()
            .items_center()
            .min_h(px(32.))
            .gap(px(10.))
            .pr(px(44.))
            .child(crate::ui::icon(mark, px(20.), theme::accent()))
            .child(heading.flex_1().min_w_0());
        // The log viewer and the theme editor want the width; the forms read better narrow.
        let max_w = match section {
            Section::Logs => px(1400.),
            Section::ConsoleMode if studio => px(console_mode::STUDIO_MAX_W),
            _ => px(COLUMN_W),
        };
        // On a short window the header leaves the room to the form.
        let height = crate::ui::content_size(window).height;
        let description = (!studio).then(|| help_text(section.blurb()));
        #[cfg(target_os = "linux")]
        let (title, description) = if section == Section::Controls {
            match controls::devices::header(self, window, cx) {
                Some(toolbar) => (toolbar, None),
                None => (title, description),
            }
        } else {
            (title, description)
        };
        let (pinned, inline) = if height < px(640.) { (None, description) } else { (description, None) };
        let tabs = match section {
            Section::MangoHud => mangohud::header(self, window, cx),
            _ => self.topic_bar(cx),
        };
        let header = div().flex_none().w_full().px(px(pad_x(window))).child(
            div()
                .w_full()
                .max_w(max_w)
                .mx_auto()
                .pt(px(14.))
                .pb(px(14.))
                .border_b_1()
                .border_color(theme::row_separator())
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(title)
                .children(pinned)
                .children(tabs.map(|t| t.mt(px(8.)))),
        );
        let above = if section.starts_with_card() { 18. } else { 6. };
        let column =
            div().flex().flex_col().w_full().max_w(max_w).mx_auto().pt(px(above)).children(inline.map(|d| d.py(px(6.)))).child(body);
        let content = if studio {
            div().flex_1().min_w_0().h_full().flex().flex_col().px(px(pad_x(window))).pb(px(18.)).child(column.flex_1().min_h_0())
        } else {
            let page = div()
                .id("page-settings")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.content_scroll)
                .px(px(pad_x(window)))
                .pb(px(32.))
                .child(column);
            with_scrollbar(div().flex_1().min_h_0().w_full().child(page), "settings-scrollbar", &self.content_scroll, 4., SHEET_BAR_INSET)
        };
        let close = close_button("settings-close")
            .absolute()
            .top(px(14.))
            .right(px(20.))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PageEvent::Navigate(Page::Collection))));
        // The sheet floats over the blurred art, inset from the window edges.
        let (nav, overlay) = if compact(window) {
            (self.rail(window, cx), self.nav_overlay(window, cx))
        } else {
            self.nav_open = false;
            (self.nav(window, cx), None)
        };
        // GPUI needs the previous viewport bounds to reveal an item. On first
        // open (and the first switch to the rail), wait for that layout.
        if self.reveal_section {
            let scroll = if self.compact { &self.rail_scroll } else { &self.nav_scroll };
            self.reveal_section = scroll.bounds().size.height == px(0.);
            if self.reveal_section {
                window.request_animation_frame();
            }
        }
        let sheet = glass_panel(theme::R_SHEET)
            .flex()
            .size_full()
            .text_color(theme::text_primary())
            .font_family(theme::font_body())
            .child(nav)
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(content))
            .child(close)
            .children(overlay);
        div().size_full().p(px(12.)).pt(px(2.)).child(sheet).into_any_element()
    }
}

fn sidebar(width: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .h_full()
        .rounded_l(px(theme::r_sheet()))
        .bg(if theme::is_light() { theme::white_a(0.38) } else { theme::black_a(0.16) })
        .border_r_1()
        .border_color(theme::row_separator())
}

fn group_heading(label: &str) -> Div {
    crate::ui::heading::group_label(label.to_owned()).px(px(12.)).pt(px(14.)).pb(px(6.))
}
