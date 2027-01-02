mod achievements;
mod actions;
mod add_game;
mod age_rows;
mod backdrop;
mod boot;
mod card;
pub(crate) mod category_badges;
mod category_kinds;
mod clients;
mod console;
mod context_menu;
mod copies;
mod cover_player;
mod data;
mod debug;
pub(crate) mod desktop_actions;
mod desktop_pad;
mod desktop_script;
mod desktop_workflows;
mod dlc;
mod dock;
mod downloads_pill;
mod emulation;
mod epic;
mod ext_game_flows;
mod ext_glue;
mod ext_keys;
mod ext_picks;
mod ext_regions;
mod ext_views;
mod extras;
mod family_art;
mod ffmpeg_pill;
mod focus;
pub use focus::description_preview;
mod focus_left;
mod folder_size;
pub(crate) mod game_actions;
mod game_facts;
mod game_panels;
mod grid;
mod grid_bar;
mod grid_drawer;
mod grid_policy;
mod header;
mod hltb_ui;
mod home;
use heronite_data::rich_text::html;
mod install_options;
mod journal;
mod keys;
mod launch_options;
mod launch_problem;
mod launch_progress;
mod launchers;
mod library_sync;
pub(crate) mod links;
mod list;
mod list_heights;
mod list_row;
mod list_view;
mod live_covers;
mod live_stage;
mod load;
mod look;
mod metadata_menu;
mod metadata_pill;
mod metadata_review;
mod metadata_ui;
mod mods;
mod nav;
mod nav_menu;
mod nav_tabs;
mod onboarding;
mod open_links;
pub(crate) mod organize;
pub(crate) mod palette;
mod pumps;
mod rating;
mod recomps;
mod render_focus;
mod replays;
mod reshade_menu;
mod resize;
mod screenshot_viewer;
mod screenshots;
mod script_install;
mod scroll;
mod section_menus;
mod selection;
mod sideload_uninstall;
#[cfg(test)]
pub(crate) use sideload_uninstall::can_uninstall_local as can_uninstall_local_for_tests;
mod smart_groups;
mod steam_copy;
mod steam_installs;
mod steam_pill;
mod store_badges;
pub(crate) mod store_media;
mod system_glue;
mod table;
mod theme_controls;
mod theme_layout;
mod timeline;
mod timeline_achievements;
mod toolbar;
mod update_pill;
mod user_actions;
mod view_filters;
mod view_menu;
mod view_mode;
mod view_options;
mod welcome;
pub(crate) mod whole_cover;
pub(crate) use console::launch_screen::covers as launch_screen_covers;
pub(crate) use console::now_playing::note as note_launch_event;
pub(crate) use console::session_card::remember as remember_session_end;
pub use load::{discard_preload, preload_library};
pub(crate) use open_links::open_install_folder_of;
pub use screenshots::screenshots_global;
pub mod stage;
mod stage_preview;
mod vm;
pub(crate) use vm::GroupFold;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::hltb::WikiCache;
use heronite_data::ui_state::{CollectionMode, UiState};
use heronite_data::{AppPaths, DataPaths, Library};

use crate::images::ImageStore;
use crate::runtime::GameRuntime;
use crate::theme;
use header::Menu;
use scroll::WheelScroll;
use vm::{FocusVm, GroupVm, ListItem};

/// The button a toast offers.
#[derive(Clone)]
enum ToastAction {
    Undo,
    /// Opens the log of the game under this key.
    ViewLog(String),
    /// Shows the install from a script that just ended.
    ScriptInstall,
    /// Puts back the journal note just deleted (game key, the note).
    RestoreNote(String, Box<heronite_data::journal::Entry>),
    /// Puts back the "where I left off" line just cleared (game key, the line).
    RestoreLeftOff(String, Box<heronite_data::journal::LeftOff>),
    /// Opens the Mods manager of this game (key).
    OpenMods(String),
    ReviewDuplicates,
    LaunchProblem(std::sync::Arc<crate::diagnosis::Report>),
    ShowAgeRatings,
    UndoMetadata,
    /// Puts back the look a reset of the view options changed.
    UndoLook(Box<view_options::LookState>),
    /// Puts back the copies as they were before a link (Merge).
    UndoCopies(std::sync::Arc<heronite_data::copies::CopiesFile>),
    /// Opens the Extensions window (they are off for this run).
    OpenExtensions,
    /// Opens the Recomps page, where the new versions are.
    OpenRecomps,
    /// Runs a command of an extension (`ui.notify`'s `action`), as its palette entry does; `label` is the extension's.
    ExtCommand {
        ext_id: String,
        label: String,
        command: String,
        args: serde_json::Value,
    },
}

pub struct CollectionView {
    started: Instant,
    first_frame_logged: bool,
    last_desktop_view: Option<heronite_ext::desktop::DesktopView>,
    workflows: desktop_workflows::Pending,
    /// `HERONITE_DEBUG_DESKTOP` was started (`desktop_script.rs`).
    desktop_script_started: bool,
    data_paths: DataPaths,
    app_paths: AppPaths,
    lib: Option<Arc<Library>>,
    wiki: Arc<WikiCache>,
    /// Games whose HowLongToBeat times were looked up this session.
    hltb_tried: std::collections::HashSet<String>,
    ui: UiState,
    ui_dirty: bool,
    ext_grid: crate::services::extensions::GridProposal,
    /// The window is black for an extension's boot moment (`boot.rs`).
    boot_cover: Option<boot::BootCover>,
    /// An extension's `overlay` surface over everything (`boot.rs`).
    ext_overlay: Option<Entity<crate::ui::hui::HuiSurfaceView>>,
    ext_overlay_sub: Option<Subscription>,
    ui_save: Option<Task<()>>,
    /// Custom categories (`games.customCategories`), loaded with the library.
    categories: heronite_data::categories::Categories,
    /// Smart groups (`local_library/groups.json`), loaded with the library.
    smart_groups: heronite_data::smart_groups::SmartGroups,
    group_today: std::cell::Cell<Option<chrono::NaiveDate>>,
    group_members: std::cell::RefCell<std::collections::HashMap<String, std::rc::Rc<std::collections::HashSet<String>>>>,
    /// The running extensions' collections, filters and sort orders, as last
    /// gathered (`ext_views.rs`), and what from.
    ext_views: std::rc::Rc<ext_views::ExtViews>,
    ext_views_from: ext_views::BuiltFrom,
    /// What the installed extensions contribute, for keeping the user's
    /// picks of it (`ext_picks.rs`); `None` while extensions are off for the
    /// run or still being read: no pick is dropped then.
    ext_contributed: Option<ext_picks::Contributed>,
    /// A fingerprint of what [`Self::ext_contributed`] was read from.
    ext_picks_from: Option<u64>,
    /// Dates added, sizes and systems the extra sorts and groups read (`organize.rs`).
    game_extras: Arc<heronite_data::organize::GameExtras>,
    /// The actions users added to their games, by game key, loaded with the library.
    user_actions: std::collections::HashMap<String, Vec<heronite_data::game_actions::Action>>,
    /// Games whose Play asks how to play (`game_actions::load_ask_on_play`).
    ask_on_play: std::collections::HashSet<String>,
    /// How each game's own Play shows and what Play starts (`game_actions::load_play`).
    play_setups: HashMap<String, heronite_data::game_actions::PlaySetup>,
    last_play_choice: HashMap<String, Option<String>>,
    /// Games with an update waiting (app names), for "Only with updates".
    update_apps: std::collections::HashSet<String>,
    search: String,
    search_input: Entity<InputState>,
    open_menu: Option<Menu>,
    nav_flyout: nav_menu::NavFlyout,
    /// What of it is pointed at; 0 while it is closed.
    nav_flyout_parts: u8,
    nav_flyout_close: Option<Task<()>>,
    /// The flyout whose row the pointer just reached, open once it rests there.
    nav_flyout_pending: Option<(nav_menu::NavFlyout, Task<()>)>,
    /// Pending hover-intent open of a header menu.
    menu_open: Option<Task<()>>,
    menu_close: Option<Task<()>>,
    /// Hovered parts of the open header menu (`ui::dropdown::PART_*`).
    menu_parts: u8,
    toolbar: toolbar::State,
    /// The widths the header's tabs are fitted in (`nav_tabs`).
    nav_tab_room: nav_tabs::Room,
    /// Smooth mouse-wheel scrolling of the game list.
    wheel: WheelScroll,
    /// The View menu's search box, typed text and saved-view name box.
    view_menu: view_menu::ViewMenu,
    refreshing: bool,
    /// A reload was asked for while one ran: load again when it ends.
    reload_again: bool,
    /// The library's files as last looked at, when they changed since it was
    /// read without asking for another read (see `spawn_disk_watch`).
    disk_seen: Option<heronite_data::LibraryStamp>,
    runtime: Arc<GameRuntime>,
    /// app_name -> started tracking (Launching/Running).
    playing: HashMap<String, bool>,
    /// app_name -> the step of a launch that has not started the game yet.
    preparing: HashMap<String, launch_progress::LaunchStep>,
    toast: Option<(SharedString, bool)>,
    toast_action: Option<ToastAction>,
    context_menu: Option<context_menu::ContextMenuState>,
    focus_handle: FocusHandle,
    dialog: Option<AnyView>,
    /// Controller hook of the open dialog (console mode).
    dialog_hook: Option<crate::console::PadHook>,
    /// `HERONITE_DEBUG_DIALOG` (opened on the first render with a window).
    pending_debug_dialog: Option<String>,
    dialog_sub: Option<Subscription>,
    epic: epic::EpicState,
    extras: extras::Extras,
    welcome: welcome::Welcome,
    onboarding: onboarding::OnboardingGlue,
    /// Rating, save backup, Linux facts and timeline of the focused game.
    facts: game_facts::Facts,
    /// The rating control's pointer and typing (`rating.rs`).
    rating: rating::RatingUi,
    journal: journal::JournalUi,
    focus_scroll: ScrollHandle,
    /// The Mods manager, FOMOD wizard and game picker (`mods.rs`).
    mods: mods::ModsUi,
    shots: screenshots::Shots,
    /// "Store media" of the focused game (`store_media/`).
    media: store_media::StoreMediaUi,
    toast_task: Option<Task<()>>,
    images: ImageStore,
    /// Computes cover, stage and cover-family image chains on demand from `lib`.
    art: crate::images::ArtChains,
    /// Last stage texture shown, kept while the next one loads.
    shown_stage: Option<(SharedString, Arc<RenderImage>)>,
    /// The picture the one behind the Collection is fading in over, and since when.
    stage_before: Option<(Arc<RenderImage>, Instant)>,
    /// The background as a slider moves (`stage_preview.rs`).
    stage_preview: stage_preview::StagePreview,
    /// The background playing, when it moves (`live_stage.rs`).
    live: live_stage::LiveStage,
    live_covers: live_covers::LiveCovers,
    shown_glass: Option<(SharedString, Arc<RenderImage>)>,
    groups: Vec<GroupVm>,
    items: Vec<ListItem>,
    columns: usize,
    card_w: f32,
    grid: grid::GridUi,
    table: table::TableState,
    /// Settings → Appearance applied to the Collection (`look.rs`).
    look: look::LookState,
    /// The picture behind the Collection with no game selected (`home.rs`).
    home: home::HomeState,
    resizing: Option<(resize::Panel, f32)>,
    theme_resizing: Option<(f32, f32)>,
    list_state: ListState,
    /// The heights the list gives the rows it has not drawn (`list_heights.rs`).
    row_heights: list_heights::RowHeights,
    stuck_group: Option<usize>,
    selected: Option<SharedString>,
    /// Several games picked at once (`selection.rs`, the dock in `dock.rs`).
    sel: selection::Selection,
    /// The counts of the selection's Metadata menu (`metadata_menu.rs`).
    meta_menu: metadata_menu::MetaMenu,
    metadata_idle_opened: bool,
    hovered: Option<list_view::CardSpot>,
    leaving: Option<list_view::CardSpot>,
    focus: Option<FocusVm>,
    scrim: stage::Scrim,
    blur_px: f32,
    saturation: f32,
    rolloff: f32,
    stage_enabled: bool,
    /// The view menu's sections and sliders (`view_options.rs`).
    view_look: view_options::LookMenu,
    grey_uninstalled: bool,
    cover_aspect: f32,
    card_shape: heronite_data::settings::CoverAspect,
    card_aspect: f32,
    /// Page shown (☰ menu); the Collection itself is `Page::Collection`.
    page: crate::pages::Page,
    pages: nav::Pages,
    /// Command palette (Ctrl K), see `palette/mod.rs`.
    palette: palette::Host,
    console: console::ConsoleUi,
    /// The controller outside console mode (`desktop_pad.rs`).
    desktop_pad: desktop_pad::DesktopPad,
    lang: heronite_i18n::Lang,
    date_locale: heronite_data::text::DateLocale,
    theme_tabs: HashMap<String, String>,
    theme_state: theme_controls::State,
    theme_logo: Option<theme_layout::LogoChain>,
    /// Cached evaluated/measured `layouts/card.xml` plans for the active theme.
    theme_card_cache: theme_layout::CardPlanCache,
    _health_activation: Subscription,
    _hooks_activation: Subscription,
    /// The watch on Steam's libraries (`steam_installs.rs`), with the idle jobs.
    steam_watch: Option<crate::services::steam_watch::SteamWatch>,
    steam_recheck: Option<Instant>,
}

impl CollectionView {
    pub fn new(started: Instant, opening: WindowBounds, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list_state = ListState::new(0, ListAlignment::Top, px(500.));
        let weak = cx.entity().downgrade();
        list_state.set_scroll_handler(move |_, _, cx| {
            // The sticky header overlay depends on the scroll position.
            if let Some(view) = weak.upgrade() {
                view.update(cx, |_, cx| cx.notify());
            }
        });
        let data_paths = DataPaths::detect();
        let app_paths = AppPaths::for_data(&data_paths);
        let mut ui = UiState::load(&app_paths);
        // A switch left on stays off until the PIN is typed, in the file too
        // (Settings and the quick launcher read it).
        if ui.show_hidden && !crate::services::hidden_lock::open(&app_paths) {
            ui.show_hidden = false;
            if let Err(err) = ui.save(&app_paths) {
                log::warn!("saving ui state: {err:#}");
            }
        }
        let drawer_closed = ui.mode == CollectionMode::List || !ui.grid_open_on_select;
        // Interface / Collection-art appearance (this app's own file, tiny).
        crate::theme::set_appearance(heronite_data::appearance::Appearance::load(&app_paths));
        // The file may have changed while the app was in the tray.
        crate::system::ui_scale::sync(cx);
        // The file written from outside (a theme script following the
        // wallpaper): every window redraws in the new look.
        let mut appearance_file = crate::system::appearance_file::watch(&app_paths);
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(a) = appearance_file.next().await {
                if a == crate::theme::appearance() {
                    continue;
                }
                crate::theme::set_appearance(a);
                let applied = this.update(cx, |_, cx| {
                    crate::system::ui_scale::sync(cx);
                    crate::services::achievements::get(cx).update(cx, |s, cx| s.sync_live(cx));
                    cx.refresh_windows();
                });
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Theme "System": the desktop's light or dark style, now and when it changes.
        crate::theme::set_system_appearance(window.appearance());
        cx.observe_window_appearance(window, |_, window, cx| {
            if crate::theme::set_system_appearance(window.appearance()) {
                cx.notify();
            }
        })
        .detach();
        // "From the desktop": its accent and window colour, now and when they
        // change.
        let uses_desktop = {
            let a = crate::theme::appearance();
            a.accent == heronite_data::appearance::Accent::Desktop || a.solid_desktop
        };
        let wait = if uses_desktop { std::time::Duration::from_millis(300) } else { std::time::Duration::ZERO };
        let (first, mut desktop) = crate::system::desktop_colours::watch(wait);
        if let Some(c) = first {
            crate::theme::set_desktop_colours(c);
        }
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(c) = desktop.next().await {
                if crate::theme::set_desktop_colours(c) && this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (images, image_rx) = ImageStore::new(data_paths.images_cache_dir(), &app_paths);
        Self::spawn_image_pump(image_rx, cx);

        let (runtime, events) = crate::system::attach_runtime(&data_paths, cx);
        Self::spawn_launch_events(events, cx);

        // Results of the post-game work (toasts, saved captures).
        if let Some(session) = crate::services::session::get(cx) {
            cx.subscribe(&session, |this, _, ev: &crate::services::session::SessionEvent, cx| this.on_session_event(ev, cx)).detach();
        }
        // Captures converted to WebP in the background (renamed files).
        if let Some(compression) = crate::services::compression::get(cx) {
            cx.subscribe(&compression, |this, _, ev, cx| this.on_compression_event(ev, cx)).detach();
        }
        // Installs from a script that end while their dialog is closed.
        let script_install = crate::services::script_install::get(cx);
        cx.subscribe(&script_install, |this, _, ev, cx| this.on_script_install_event(ev, cx)).detach();
        // The focused game's achievements and the Timeline's days.
        let achievements = crate::services::achievements::get(cx);
        cx.observe(&achievements, |_, _, cx| cx.notify()).detach();
        // The update pill, its "What's new" and the ☰ Settings row.
        if let Some(updater) = crate::services::update::get(cx) {
            cx.observe(&updater, |_, _, cx| cx.notify()).detach();
        }
        // Background install-folder health checks (missing / incomplete / offline drive).
        let health = crate::services::install_health(cx);
        cx.subscribe(&health, |_, _, _: &crate::services::install_health::InstallHealthEvent, cx| cx.notify()).detach();
        let health_activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.playing.is_empty() && !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS") {
                this.scan_install_health(true, cx);
                this.recheck_steam_installs(cx);
                this.recheck_launcher_installs(cx);
            }
        });

        let hooks_activation = cx.observe_window_activation(window, |_, window, cx| {
            crate::services::hooks::window_active(window.is_window_active(), cx);
        });

        let search_input = Self::new_search_input(window, cx);
        let view_menu = view_menu::ViewMenu::new(window, cx);
        let onboarding = onboarding::OnboardingGlue::load(&app_paths);
        let mut this = Self {
            started,
            first_frame_logged: false,
            last_desktop_view: None,
            workflows: desktop_workflows::Pending::default(),
            desktop_script_started: false,
            data_paths,
            app_paths,
            lib: None,
            wiki: Arc::new(WikiCache::default()),
            hltb_tried: Default::default(),
            ui,
            ui_dirty: false,
            ext_grid: Default::default(),
            boot_cover: None,
            ext_overlay: None,
            ext_overlay_sub: None,
            ui_save: None,
            categories: Default::default(),
            smart_groups: Default::default(),
            group_today: Default::default(),
            group_members: Default::default(),
            ext_views: Default::default(),
            ext_views_from: Default::default(),
            ext_contributed: None,
            ext_picks_from: None,
            game_extras: Default::default(),
            user_actions: Default::default(),
            last_play_choice: HashMap::new(),
            ask_on_play: Default::default(),
            play_setups: Default::default(),
            update_apps: Default::default(),
            search: String::new(),
            search_input,
            open_menu: None,
            nav_flyout: Default::default(),
            nav_flyout_parts: 0,
            nav_flyout_close: None,
            nav_flyout_pending: None,
            toolbar: toolbar::State::default(),
            nav_tab_room: nav_tabs::Room::default(),
            menu_open: None,
            menu_close: None,
            menu_parts: 0,
            wheel: WheelScroll::default(),
            view_menu,
            refreshing: false,
            reload_again: false,
            disk_seen: None,
            runtime,
            playing: HashMap::new(),
            preparing: HashMap::new(),
            toast: None,
            toast_action: None,
            toast_task: None,
            context_menu: None,
            focus_handle: cx.focus_handle(),
            dialog: None,
            dialog_hook: None,
            pending_debug_dialog: None,
            dialog_sub: None,
            epic: Default::default(),
            extras: Default::default(),
            welcome: Default::default(),
            onboarding,
            facts: Default::default(),
            rating: Default::default(),
            journal: Default::default(),
            focus_scroll: ScrollHandle::new(),
            mods: Default::default(),
            shots: Default::default(),
            media: Default::default(),
            images,
            art: Default::default(),
            shown_stage: None,
            stage_before: None,
            stage_preview: Default::default(),
            live: Default::default(),
            live_covers: Default::default(),
            shown_glass: None,
            groups: Vec::new(),
            items: Vec::new(),
            columns: 3,
            card_w: theme::CARD_W,
            table: Default::default(),
            grid: grid::GridUi { drawer_closed, ..Default::default() },
            look: look::LookState::new(opening),
            home: Default::default(),
            resizing: None,
            theme_resizing: None,
            list_state,
            row_heights: Default::default(),
            stuck_group: None,
            selected: None,
            sel: Default::default(),
            meta_menu: Default::default(),
            metadata_idle_opened: false,
            hovered: None,
            leaving: None,
            focus: None,
            scrim: stage::Scrim { dim: 0.14, scrim: 1. },
            blur_px: 6.,
            saturation: 0.94,
            rolloff: heronite_images::backdrop_rolloff(0.14),
            stage_enabled: true,
            view_look: Default::default(),
            grey_uninstalled: false,
            cover_aspect: 1.5,
            card_shape: heronite_data::settings::CoverAspect::Steam,
            card_aspect: 1.5,
            page: crate::pages::Page::Collection,
            pages: nav::Pages::default(),
            palette: palette::Host::new(window, cx),
            console: Default::default(),
            desktop_pad: Default::default(),
            lang: heronite_i18n::current(),
            date_locale: heronite_data::text::DateLocale::current(),
            theme_tabs: HashMap::new(),
            theme_state: theme_controls::State::default(),
            theme_logo: None,
            theme_card_cache: Default::default(),
            _health_activation: health_activation,
            _hooks_activation: hooks_activation,
            steam_watch: None,
            steam_recheck: None,
        };
        this.apply_start_view();
        window.focus(&this.focus_handle, cx);
        this.console_init(window, cx);
        if let Some(page) = crate::env::value("HERONITE_DEBUG_PAGE").and_then(|p| crate::pages::Page::from_debug(&p)) {
            this.navigate(page, window, cx);
        }
        this.spawn_load(cx);
        this.start_idle_jobs(cx);
        this.watch_launcher_imports(cx);
        this.watch_clients(cx);
        let libraries = crate::services::store_libraries::get(cx);
        cx.subscribe(&libraries, |this, _, _: &crate::services::store_libraries::GamesRemoved, cx| this.reload(cx)).detach();
        this.watch_recomps(cx);
        this.watch_library_sync(cx);
        this.init_metadata(window, cx);
        this.init_themes(window, cx);
        this.init_extensions(window, cx);
        // Before the first frame: a boot moment covers the window from it.
        this.start_boot_moment(cx);
        this.init_mods(window, cx);
        this.spawn_disk_watch(cx);
        this.spawn_debug_browse(cx);
        this
    }
}

impl CollectionView {
    fn render_toast(&self, cx: &mut Context<Self>) -> Option<Div> {
        let metadata_undo = cx.has_global::<crate::dialogs::metadata_update::hub::HubGlobal>()
            && crate::dialogs::metadata_update::hub::hub(cx).read(cx).can_undo();
        let action = self.toast_action.clone().filter(|_| self.toast.is_some()).filter(|a| match a {
            ToastAction::Undo => self.sel.can_undo(),
            ToastAction::UndoMetadata => metadata_undo,
            // A desktop window: console mode has its own Extensions screen.
            ToastAction::OpenExtensions => !crate::console::active(),
            // No pointer in console mode: the toast is only its text there.
            ToastAction::ExtCommand { .. } => !crate::console::active(),
            _ => true,
        });
        self.toast.clone().or_else(|| self.workflow_notice(cx)).map(|(text, error)| {
            div().absolute().bottom(px(84.)).left_0().right_0().flex().justify_center().child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .max_w(px(620.))
                    .px(px(16.))
                    .py(px(10.))
                    .when(action.is_some(), |d| d.py(px(6.)).pr(px(6.)))
                    .rounded(px(10.))
                    .bg(theme::toast_fill())
                    .border_1()
                    .border_color(if error { theme::danger().into() } else { theme::ink_a(0.12) })
                    .text_size(px(13.33))
                    .text_color(theme::ink_a(0.92))
                    // A long text wraps instead of pushing the button out.
                    .child(div().flex_1().min_w_0().child(text))
                    .children(action.map(|action| {
                        div()
                            .id("toast-action")
                            .occlude()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .h(px(30.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .bg(theme::accent_tint())
                            .text_color(theme::accent())
                            .font_weight(theme::W_BOLD)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::accent_tint_border()))
                            .child(SharedString::from(
                                match &action {
                                    ToastAction::Undo
                                    | ToastAction::RestoreNote(..)
                                    | ToastAction::RestoreLeftOff(..)
                                    | ToastAction::ShowAgeRatings
                                    | ToastAction::UndoMetadata
                                    | ToastAction::UndoLook(_)
                                    | ToastAction::UndoCopies(_) => {
                                        heronite_i18n::tr!("Undo")
                                    }
                                    ToastAction::ViewLog(_) => heronite_i18n::tr!("View log"),
                                    ToastAction::ScriptInstall => heronite_i18n::tr!("Details"),
                                    ToastAction::OpenMods(_) => heronite_i18n::tr!("Open"),
                                    ToastAction::ReviewDuplicates => heronite_i18n::tr!("Review"),
                                    ToastAction::LaunchProblem(r) if r.opens_by_itself() => {
                                        heronite_i18n::tr!("How to fix")
                                    }
                                    ToastAction::LaunchProblem(_) => heronite_i18n::tr!("Details"),
                                    ToastAction::OpenExtensions => heronite_i18n::tr!("Extensions"),
                                    ToastAction::OpenRecomps => heronite_i18n::tr!("Open"),
                                    ToastAction::ExtCommand { label, .. } => label.as_str(),
                                }
                                .to_owned(),
                            ))
                            .when(matches!(action, ToastAction::Undo | ToastAction::UndoCopies(_)), |d| {
                                d.child(crate::ui::controls::kbd("Ctrl Z"))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                match &action {
                                    ToastAction::OpenMods(key) => {
                                        this.toast = None;
                                        this.open_mods(key, window, cx);
                                    }
                                    ToastAction::Undo => {
                                        this.undo_batch(cx);
                                    }
                                    ToastAction::ViewLog(key) => {
                                        this.toast = None;
                                        this.open_game_log(key, cx);
                                    }
                                    ToastAction::ScriptInstall => {
                                        this.toast = None;
                                        this.show_script_install(window, cx);
                                    }
                                    ToastAction::ReviewDuplicates => {
                                        this.toast = None;
                                        this.open_settings_section(crate::pages::settings::Section::Launchers, window, cx);
                                    }
                                    ToastAction::LaunchProblem(report) => {
                                        this.toast = None;
                                        this.open_launch_problem(report.clone(), cx);
                                    }
                                    ToastAction::RestoreNote(key, entry) => {
                                        this.toast = None;
                                        this.journal_restore(key.clone(), (**entry).clone(), cx);
                                    }
                                    ToastAction::RestoreLeftOff(key, left) => {
                                        this.toast = None;
                                        this.journal_restore_left_off(key.clone(), (**left).clone(), cx);
                                    }
                                    ToastAction::ShowAgeRatings => this.set_age_ratings_shown(true, cx),
                                    ToastAction::UndoCopies(before) => {
                                        this.toast = None;
                                        this.undo_copies(before, cx);
                                    }
                                    ToastAction::UndoLook(before) => {
                                        this.toast = None;
                                        this.undo_look(before, cx);
                                    }
                                    ToastAction::UndoMetadata => {
                                        this.toast = None;
                                        crate::dialogs::metadata_update::hub::hub(cx).update(cx, |h, cx| h.undo(cx));
                                    }
                                    ToastAction::ExtCommand { ext_id, command, args, .. } => {
                                        this.toast = None;
                                        this.invoke_ext_command(ext_id.clone(), command.clone(), args.clone(), cx);
                                    }
                                    ToastAction::OpenRecomps => {
                                        this.toast = None;
                                        this.navigate(crate::pages::Page::Recomps, window, cx);
                                    }
                                    ToastAction::OpenExtensions => {
                                        this.toast = None;
                                        this.open_extensions_manager(
                                            crate::dialogs::extensions_manager::ExtensionsModalTab::Installed,
                                            window,
                                            cx,
                                        );
                                    }
                                }
                                cx.notify();
                            }))
                    })),
            )
        })
    }

    /// Rebuilds what was precomputed in another language after a switch.
    fn sync_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lang = heronite_i18n::current();
        let date_locale = heronite_data::text::DateLocale::current();
        if self.lang == lang && self.date_locale == date_locale {
            return;
        }
        self.lang = lang;
        self.date_locale = date_locale;
        self.refresh_groups();
        self.pages.language_changed();
        self.search_input.update(cx, |s, cx| s.set_placeholder(heronite_i18n::tr!("Search games"), window, cx));
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // An extension's overlay (an intro) takes every key.
        if self.dismiss_ext_overlay(cx) {
            cx.stop_propagation();
            return;
        }
        // Dismiss the section menu before Esc clears a selection or closes the game drawer.
        if ev.keystroke.key == "escape" && self.list_free() && self.facts.titles.open.take().is_some() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if ev.keystroke.key != "escape" {
            if let Some(dialog) = self.dialog.clone() {
                if crate::dialogs::handle_key(&dialog, ev, window, cx) {
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if self.shortcuts_key(ev, window, cx) {
            return;
        }
        if self.view_mode_shortcut(ev, window, cx)
            || self.shots_key(ev, cx)
            || self.search_key(ev, window, cx)
            || self.selection_key(ev, window, cx)
            || self.table_key(ev, window, cx)
            || self.list_key(ev, window, cx)
            || self.grid_key(ev, window, cx)
            // An extension's shortcut: only a key Heronite left (`ext_keys`).
            || self.ext_key(ev, window, cx)
        {
            cx.notify();
            return;
        }
        if ev.keystroke.key == "escape" {
            if let Some(dialog) = self.dialog.clone() {
                if crate::dialogs::handle_escape(&dialog, window, cx) {
                    if window.focused(cx).is_none() {
                        window.focus(&self.focus_handle, cx);
                    }
                } else {
                    self.dialog = None;
                    self.dialog_sub = None;
                    window.focus(&self.focus_handle, cx);
                }
            } else if self.context_menu.is_some() {
                self.context_menu = None;
            } else if self.open_menu.is_some() {
                if !self.display_menu_escape(window, cx) {
                    self.open_menu = None;
                }
            } else if self.palette_open() {
                // The palette answers Esc itself.
            } else if self.page != crate::pages::Page::Collection {
                self.page_escape(window, cx);
            } else {
                // Heronite clears the selected game on Esc.
                self.focus = None;
                self.selected = None;
                crate::services::extensions::selection_cleared();
            }
            cx.notify();
        }
    }
}

impl Render for CollectionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.boot_cover_active() {
            return self.render_boot_cover(cx);
        }
        self.ensure_hltb_for_focus(cx);
        let main = self.render_desktop(window, cx);
        self.schedule_ui_save(cx);
        crate::ui::hui::widgets::finish_desktop_frame(cx);
        self.with_ext_overlay(main)
    }
}

impl Drop for CollectionView {
    fn drop(&mut self) {
        if self.ui_dirty {
            self.save_ui();
        }
    }
}

impl CollectionView {
    fn render_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let _timer = RenderTimer(Instant::now());
        // Before any colour is read: console mode, Statistics and the
        // screenshots' viewer stay dark.
        let media = self.shots.view.is_some();
        theme::set_dark_only(crate::console::active() || self.page == crate::pages::Page::Statistics || media);
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            log::info!("first render after {:?}", self.started.elapsed());
            crate::system::start_guard::first_frame(cx);
        }
        self.desktop_script(window, cx);
        self.images.drop_evicted(window);
        self.open_pending_debug_dialog(window, cx);
        self.open_whats_new(window, cx);
        self.start_debug_keys(window, cx);
        self.drive_epic(window, cx);
        self.sync_extras(window, cx);
        self.sync_ext_views(cx);
        self.sync_view_menu(window, cx);
        self.sync_onboarding(window, cx);
        self.sync_language(window, cx);
        self.sync_display_menu(cx);
        self.sync_look(cx);
        self.theme_state.sync(theme::pack::epoch());
        self.sync_facts(cx);
        self.sync_journal(window, cx);
        self.sync_shots(window, cx);
        self.sync_store_media(window, cx);
        self.sync_live_stage(window, cx);
        self.sync_live_covers(window, cx);
        self.drive_palette(window, cx);
        crate::ui::glass::set_backdrop(self.glass_image(window));
        self.sync_nav_meta(cx);
        self.sync_desktop_pad(window, cx);
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        // The views' area: a floating window with client-side decorations
        // loses its frame (`ui::content_bounds`).
        let area = crate::ui::content_size(window);
        let vw = f32::from(area.width);
        let vh = f32::from(area.height);
        let scale = window.scale_factor();
        if self.lib.is_some() && window.is_visible() {
            self.sync_auto_view(vw, window, cx);
        }
        self.sync_desktop_view(cx);
        // A custom shell or another page can show widgets without the stock header.
        crate::ui::hui::pictures::sync_library(self.lib.as_ref(), &self.art, cx);
        crate::ui::hui::slots::seed_prefs(&self.ui.ext_slots);
        let shared = crate::ui::hui::slots::prefs();
        if self.ui.ext_slots != shared {
            self.ui.ext_slots = shared;
        }
        let page_el = self.render_page(window, cx);
        let on_page = page_el.is_some();
        let (mut list_w, mut columns) = self.list_layout(vw);
        // The desktop theme's shell gives the library its own width (skipped
        // while another page is on screen).
        let shell = if on_page { None } else { self.theme_shell(vw, vh, scale) };
        if let Some(sh) = &shell {
            if let Some(s) = sh.slots.get("library.body") {
                (list_w, columns) = self.list_layout(s.w);
            } else if let Some(s) = sh.slots.get("library.panel").filter(|_| !self.ui.mode.uses_drawer()) {
                (list_w, columns) = self.fit_theme_list(s.w);
            }
        }
        if columns != self.columns {
            self.columns = columns;
            self.rebuild_items();
        }
        if std::mem::take(&mut self.grid.reveal) {
            self.reveal_selected();
        }

        if !on_page {
            self.sync_row_heights(list_w, window);
            self.open_at_selected(window);
        }
        let stage_el = match self.stage_image(window, cx) {
            Some(art) => stage::stage(Some(art), self.scrim, crate::theme::appearance().collection_opacity / 100.),
            None if self.stage_enabled && self.stage_is_solid() => stage::solid(self.scrim),
            None => stage::stage(None, self.scrim, 1.),
        };
        // Solid panels put an opaque veil under a page: the picture and its
        // full-window gradients would be drawn for nothing in every frame.
        // They stay in the tree, or their fade would start again after it.
        let covered = on_page && theme::page_backdrop().a >= 1.;
        // Under a page only the stage shows: the library side is not built
        // (every frame of the page would build and throw it away).
        let library = if on_page {
            None
        } else if let Some(sh) = shell {
            Some(div().absolute().inset_0().flex().flex_col().child(self.render_theme_shell(sh, list_w, vw, vh, scale, window, cx)))
        } else {
            // The grid keeps the search as wide as next to the list.
            let header_w = if self.ui.mode.uses_drawer() { theme::LIST_COL_W.min(vw * 0.35) } else { list_w };
            let header = self.render_header(header_w, window, cx);
            let regions = self.desktop_regions(vh, cx);
            // A new setup without games gets the welcome across the whole width.
            let body = if self.lib.as_ref().is_some_and(|lib| lib.games.is_empty()) {
                self.render_welcome(vw, vh - 42., cx)
            } else if let Some(err) = self.lib.is_none().then(|| self.welcome.load_error.clone()).flatten() {
                self.render_load_error(err, cx)
            } else if self.ui.mode.uses_drawer() {
                self.render_grid_body(list_w, vw, vh, scale, cx)
            } else {
                self.render_split_body(list_w, vw, vh, scale, cx)
            };
            Some(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .child(header)
                    .children(regions.toolbar)
                    .child(div().flex().flex_1().min_h_0().child(body))
                    .children(regions.footer),
            )
        };
        let toast = self.render_toast(cx);
        let dock = if on_page { None } else { self.render_dock(window, cx) };

        div()
            .id("collection")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key_down(ev, window, cx)))
            // Before the search field's own Esc, ↓ and Enter (`keys.rs`).
            .capture_action(cx.listener(Self::search_escape))
            .capture_action(cx.listener(Self::search_down))
            .capture_action(cx.listener(Self::search_enter))
            // Capture phase: runs before children, so a clicked input (search,
            // dialog fields) takes focus right after; clicks elsewhere blur it.
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus_handle, cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.drop_external_paths(paths, window, cx)))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme::page_bg())
            .font_family(theme::font_body())
            .text_color(theme::text_bright())
            // The desktop theme's backdrop under the stage, its vignette over it.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .when(covered, |d| d.invisible())
                    .children(stage::theme_gradient())
                    .child(stage_el)
                    .children(stage::vignette()),
            )
            .children(page_el)
            .children(library)
            .children(self.compare_badge())
            .children(dock)
            .children(toast)
            .children(self.render_context_menu(window, cx))
            .children(self.dialog.clone())
            .children(self.render_drop_target())
            .children(self.render_gallery(window, cx))
            .children(self.render_viewer(window, cx))
            .children(self.render_palette())
            .children(self.render_desktop_pointer())
            .into_any_element()
    }
}

/// The desktop theme's `layouts/shell.xml` evaluated for this frame.
struct ThemeShell {
    values: heronite_themes::layout::Values,
    drawn: theme_layout::Drawn,
    root: heronite_themes::LayoutNode,
    contents: theme_layout::Contents,
    slots: HashMap<String, theme_layout::Slot>,
    /// The library's column, when the user can drag its width.
    library: Option<theme_layout::LibraryColumn>,
}

impl CollectionView {
    fn init_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::services::themes::ThemeEvent;
        let themes = crate::services::themes(cx);
        if let Some(notice) = themes.read(cx).crash_notice().map(str::to_owned) {
            self.show_toast(notice, true, cx);
        }
        cx.subscribe_in(&themes, window, |this, _, ev: &ThemeEvent, window, cx| match ev {
            ThemeEvent::Changed => cx.notify(),
            ThemeEvent::OpenDialog(request) => {
                this.dialog = None;
                this.dialog_sub = None;
                this.open_themes(request.clone(), window, cx);
            }
            ThemeEvent::Notice(msg) => this.show_toast(msg.clone(), false, cx),
            ThemeEvent::Start(start) => this.start_theme(*start, cx),
        })
        .detach();
    }

    /// Themes modal (installed themes & options, community gallery, or package installer).
    pub(super) fn open_themes(&mut self, request: crate::services::themes::ThemesRequest, window: &mut Window, cx: &mut Context<Self>) {
        use crate::dialogs::themes::ThemesDialog;
        use crate::services::themes::ThemesRequest;
        let view = match request {
            ThemesRequest::Manage => cx.new(|cx| ThemesDialog::manage(window, cx)),
            ThemesRequest::Gallery { pick } => cx.new(|cx| ThemesDialog::gallery(pick, window, cx)),
            ThemesRequest::File(path) => cx.new(|cx| ThemesDialog::file(path, window, cx)),
            ThemesRequest::Repo(address) => cx.new(|cx| ThemesDialog::repo(&address, window, cx)),
        };
        self.open_dialog(view, cx);
    }

    /// Extensions manager modal (installed extensions, browse gallery, confirm install, lists, settings).
    pub(super) fn open_extensions_manager(
        &mut self,
        tab: crate::dialogs::extensions_manager::ExtensionsModalTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::dialogs::extensions_manager::ExtensionsManagerDialog;
        let view = cx.new(|cx| ExtensionsManagerDialog::open(tab, window, cx));
        self.open_dialog(view, cx);
    }

    fn theme_shell(&mut self, vw: f32, vh: f32, scale: f32) -> Option<ThemeShell> {
        use heronite_themes::LayoutTarget;
        if !self.lib.as_ref().is_some_and(|lib| !lib.games.is_empty()) {
            return None;
        }
        let (drawn, tree) = theme_layout::layout_of(LayoutTarget::Shell)?;
        let drawn = match &self.focus {
            Some(f) => drawn.for_game(&f.key),
            None => drawn,
        };
        let mut values = self.theme_values(&tree, self.focus.as_ref());
        let has_cover = self.focus.as_ref().is_some_and(|f| self.theme_has_cover(&tree, f, scale));
        let (root, contents, library) = self.theme_state.resolve_layout(&tree, &mut values, &mut self.theme_tabs, |values, tabs| {
            let mut ctx = drawn.eval_ctx((vw, vh), vw);
            ctx.values = Some(values);
            ctx.is_grid = self.ui.mode.uses_drawer();
            ctx.game_selected = self.focus.is_some();
            if let Some(f) = &self.focus {
                ctx.game_installed = f.installed;
                ctx.game_playing = f.playing;
                ctx.game_favourite = f.favourite;
                ctx.game_has_hero = self.art.has_stage(&f.key);
                ctx.game_has_cover = has_cover;
            }
            let mut root = tree.evaluate(&ctx);
            // The native and themed library share the user's column width.
            let library = if self.ui.mode.uses_drawer() {
                theme_layout::grid_body(&mut root);
                None
            } else {
                theme_layout::size_library_column(&mut root, self.ui.list_column_w, resize::list_max_width(vw))
            };
            let contents = theme_layout::collect(&root, LayoutTarget::Shell, tabs);
            contents.usable_shell().then_some((root, contents, library))
        })?;
        let slots = theme_layout::measure(&root, vw, LayoutTarget::Shell, &self.theme_tabs);
        Some(ThemeShell { values, drawn, root, contents, slots, library })
    }

    fn fit_theme_list(&mut self, w: f32) -> (f32, usize) {
        use heronite_data::ui_state::FocusCoverSize;
        let w = w.max(theme::LIST_COL_W_SM);
        let m = self.list_metrics();
        if self.ui.focus_list {
            self.card_w = w - m.pad_l - m.pad_r + 2. * list_view::ROW_INSET;
            return (w, 1);
        }
        let room = w - m.pad_l - m.pad_r;
        let widen = self.card_widen();
        let base = (((room + m.gap_x) / (theme::CARD_W * widen + m.gap_x)).floor() as usize).max(1);
        let cols = match self.ui.focus_cover_size {
            FocusCoverSize::Small => base + 1,
            FocusCoverSize::Medium => base,
            FocusCoverSize::Large => base.saturating_sub(1).max(1),
        };
        self.card_w = ((room - m.gap_x * (cols - 1) as f32) / cols as f32).floor().max(40.);
        (w, cols)
    }

    /// The list and the Focus page side by side, with the list's edge to drag.
    fn render_split_body(&mut self, list_w: f32, vw: f32, vh: f32, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let list_column = self.render_list_column(list_w, list_view::ListSurface::Default, cx);
        let focus_panel = self.render_focus_page(vw - list_w, vw, vh, scale, cx);
        let edge = self.resize_handle(resize::Panel::List, vw, cx);
        div()
            .relative()
            .size_full()
            .flex()
            .child(list_column)
            .child(div().flex_1().min_w_0().h_full().child(focus_panel))
            .child(edge)
            .into_any_element()
    }

    fn render_focus_page(&mut self, panel_w: f32, vw: f32, vh: f32, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        match theme_layout::layout_of(heronite_themes::LayoutTarget::Focus) {
            Some((drawn, tree)) => self.render_theme_focus(&drawn, &tree, panel_w, vw, vh, scale, cx),
            None => self.render_focus_panel(vw, vh, vw - panel_w, scale, cx),
        }
    }

    #[allow(clippy::too_many_arguments, reason = "the frame's sizes, as `render_desktop` has them")]
    fn render_theme_shell(
        &mut self,
        sh: ThemeShell,
        list_w: f32,
        vw: f32,
        vh: f32,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let grid = self.ui.mode.uses_drawer();
        let mut regions = self.theme_regions(&sh, vh, cx);
        let mut widgets: HashMap<&str, AnyElement> = HashMap::with_capacity(sh.contents.widgets.len());
        for id in &sh.contents.widgets {
            let w = sh.slots.get(id).map_or(vw, |s| s.w);
            let el = match id.as_str() {
                "header.bar" => {
                    // The grid keeps the search as wide as next to the list.
                    let header_w = if grid { theme::LIST_COL_W.min(vw * 0.35) } else { list_w };
                    let header = self.render_header(header_w, window, cx).w_full();
                    Some(regions.with_header(header, &sh.contents))
                }
                "ext.region.toolbar" => regions.toolbar.take(),
                "ext.region.footer" => regions.footer.take(),
                "library.panel" => {
                    let surface = if sh.slots.get("library.panel").is_some_and(|s| s.in_glass) {
                        list_view::ListSurface::ThemedGlass
                    } else {
                        list_view::ListSurface::ThemedSolid
                    };
                    Some(div().flex().flex_1().min_h_0().min_w_0().child(self.render_list_column(list_w, surface, cx)).into_any_element())
                }
                "focus.panel" => {
                    let page = self.render_focus_page(w, vw, vh, scale, cx);
                    Some(div().flex().flex_col().flex_1().size_full().min_w_0().min_h_0().child(page).into_any_element())
                }
                "library.body" => {
                    let body = if grid {
                        self.render_grid_body(list_w, w, vh, scale, cx)
                    } else {
                        self.render_split_body(list_w, w, vh, scale, cx)
                    };
                    Some(div().flex().flex_1().size_full().min_w_0().min_h_0().child(body).into_any_element())
                }
                other => self.header_widget(other, w, window, cx),
            };
            if let Some(el) = el {
                widgets.insert(id.as_str(), el);
            }
        }
        let mut images = HashMap::new();
        for spec in &sh.contents.images {
            if let heronite_themes::layout::ImageSourceSpec::Theme(rel) = spec {
                if let Some(src) = self.theme_picture(&sh.drawn, rel, vw, vh.max(200.), scale) {
                    images.insert(spec.clone(), src);
                }
            }
        }
        let on_tab = self.theme_tab_picker(cx);
        let mut r = theme_layout::Renderer::new(&sh.drawn, heronite_themes::LayoutTarget::Shell, &self.theme_tabs);
        r.library_edge = sh.library.map(|col| (self.theme_list_handle(col, vw, cx).size_full().into_any_element(), col));
        r.on_tab = Some(on_tab);
        r.on_action = Some(self.theme_button_handler(cx));
        r.values = Some(&sh.values);
        r.widgets = widgets;
        r.images = images;
        r.cover_aspect = self.cover_aspect;
        r.id_prefix = "shell".into();
        regions.around_shell(r.render(&sh.root))
    }
}

struct RenderTimer(Instant);

impl Drop for RenderTimer {
    fn drop(&mut self) {
        let took = self.0.elapsed();
        if took > std::time::Duration::from_millis(16) {
            log::info!("slow render: {took:?}");
        } else {
            log::debug!("render {took:?}");
        }
    }
}
