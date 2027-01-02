use super::*;
use heronite_data::console_theme::{CarouselStyle, HintStyle, IdleGames, WorldAxis, WorldStyle};

pub(super) enum Kind {
    Toggle {
        get: fn(&ConsolePrefs) -> bool,
        set: fn(&mut ConsolePrefs, bool),
    },
    Choice {
        names: fn() -> Vec<&'static str>,
        get: fn(&ConsolePrefs) -> usize,
        set: fn(&mut ConsolePrefs, usize),
    },
    Number {
        min: i64,
        max: i64,
        step: i64,
        suffix: &'static str,
        get: fn(&ConsolePrefs) -> i64,
        set: fn(&mut ConsolePrefs, i64),
    },
    /// Typed on the keyboard; `set` says whether it took the text.
    Text {
        get: fn(&ConsolePrefs) -> String,
        set: fn(&mut ConsolePrefs, &str) -> bool,
    },
    File {
        get: fn(&ConsolePrefs) -> String,
        set: fn(&mut ConsolePrefs, &str) -> bool,
    },
}

pub(super) struct Opt {
    pub(super) id: &'static str,
    pub(super) card: Card,
    /// English key; `desc` too ("" = none).
    pub(super) label: &'static str,
    pub(super) desc: &'static str,
    /// The layouts it matters for (empty = all).
    pub(super) on: &'static [Layout],
    pub(super) kind: Kind,
}

macro_rules! tgl {
    ($id:literal, $card:ident, $label:expr, $desc:expr, $on:expr, $($f:ident).+) => {
        Opt {
            id: $id,
            card: Card::$card,
            label: $label,
            desc: $desc,
            on: $on,
            kind: Kind::Toggle { get: |p| p.$($f).+, set: |p, v| p.$($f).+ = v },
        }
    };
}

macro_rules! sel {
    ($id:literal, $card:ident, $label:expr, $desc:expr, $on:expr, $ty:ident, $name:ident, $($f:ident).+) => {
        Opt {
            id: $id,
            card: Card::$card,
            label: $label,
            desc: $desc,
            on: $on,
            kind: Kind::Choice {
                names: || names($ty::ALL, $name),
                get: |p| index($ty::ALL, p.$($f).+),
                set: |p, i| p.$($f).+ = $ty::ALL[i],
            },
        }
    };
}

macro_rules! num {
    ($id:literal, $card:ident, $label:expr, $desc:expr, $min:expr, $max:expr, $step:expr, $suffix:expr, $ty:ty, $($f:ident).+) => {
        Opt {
            id: $id,
            card: Card::$card,
            label: $label,
            desc: $desc,
            on: &[],
            kind: Kind::Number {
                min: $min,
                max: $max,
                step: $step,
                suffix: $suffix,
                get: |p| i64::from(p.$($f).+),
                set: |p, v| p.$($f).+ = v as $ty,
            },
        }
    };
}

/// A colour of `theme.colors`: `#rrggbb`, or empty for the built-in one.
macro_rules! colour {
    ($id:literal, $label:expr, $($f:ident).+) => {
        Opt {
            id: $id,
            card: Card::Colours,
            label: $label,
            desc: n_!("Empty keeps the built-in colour."),
            on: &[],
            kind: Kind::Text {
                get: |p| p.$($f).+.clone(),
                set: |p, s| match normalize_colour(s) {
                    Some(c) => {
                        p.$($f).+ = c;
                        true
                    }
                    None => false,
                },
            },
        }
    };
}

pub(super) const SHELF_LAYOUTS: &[Layout] = &[Layout::Shelves, Layout::Cinema, Layout::Xbox, Layout::Worlds];
pub(super) const LIMITS: [u32; 4] = [10, 20, 40, 0];
/// The screen saver's waits offered, minutes (within `IDLE_MINUTES`).
const IDLE_WAITS: [(u16, &str); 9] = [
    (1, "1 min"),
    (2, "2 min"),
    (3, "3 min"),
    (5, "5 min"),
    (10, "10 min"),
    (15, "15 min"),
    (20, "20 min"),
    (30, "30 min"),
    (60, "60 min"),
];
/// The slideshow's times per picture offered, seconds (within `IDLE_SLIDE_SECS`).
const IDLE_SLIDES: [(u16, &str); 8] =
    [(5, "5 s"), (10, "10 s"), (15, "15 s"), (20, "20 s"), (30, "30 s"), (45, "45 s"), (60, "60 s"), (120, "120 s")];

/// The first of `offered` at least `v` (a time typed into the file shows as the next one offered).
fn at_least(offered: &[(u16, &str)], v: u16) -> usize {
    offered.iter().position(|(o, _)| *o >= v).unwrap_or(offered.len() - 1)
}

pub(super) static OPTS: &[Opt] = &[
    sel!(
        "nav.start_on",
        Navigation,
        n_!("Open on"),
        n_!("Which tab the console starts on."),
        &[],
        StartOn,
        start_on_name,
        theme.nav.start_on
    ),
    sel!("nav.a_button", Navigation, n_!("A on a cover"), n_!("X does the other."), &[], AButton, a_button_name, theme.nav.a_button),
    tgl!("nav.wrap", Navigation, n_!("Wrap around at the ends"), n_!("Right on the last one goes back to the first."), &[], theme.nav.wrap),
    Opt {
        id: "shelf_limit",
        card: Card::Shelves,
        label: n_!("Covers per shelf"),
        desc: "",
        on: SHELF_LAYOUTS,
        kind: Kind::Choice {
            names: || vec!["10", "20", "40", tr!("All")],
            get: |p| LIMITS.iter().position(|l| *l == p.theme.shelf_limit).unwrap_or(1),
            set: |p, i| p.theme.shelf_limit = LIMITS[i],
        },
    },
    tgl!(
        "dim_others",
        Shelves,
        n_!("Dim the other shelves"),
        n_!("The shelves without the focus step back."),
        &[Layout::Shelves, Layout::Cinema, Layout::Worlds],
        theme.dim_others
    ),
    sel!("hero.title", Hero, n_!("Game name"), "", &[], HeroTitle, hero_title_name, theme.hero.title),
    tgl!("hero.facts", Hero, n_!("Store, installed, time played and status"), "", &[], theme.hero.facts),
    tgl!("hero.overview", Hero, n_!("Description"), "", &[], theme.hero.overview),
    sel!(
        "hero.size",
        Hero,
        n_!("Height of the hero"),
        "",
        &[Layout::Shelves, Layout::Spotlight, Layout::Worlds],
        Size3,
        size3_name,
        theme.hero.size
    ),
    sel!("hero.fact_style", Hero, n_!("Facts as"), "", &[], FactStyle, fact_style_name, theme.hero.fact_style),
    sel!("hero.align", Hero, n_!("Position of the game"), "", &[Layout::Cinema], HeroAlign, hero_align_name, theme.hero.align),
    tgl!(
        "hero.stats",
        Hero,
        n_!("Numbers at the right edge"),
        n_!("Time played, last played, size on disk and score."),
        &[Layout::Shelves, Layout::Cinema, Layout::Worlds],
        theme.hero.stats
    ),
    sel!(
        "tiles.shape",
        Covers,
        n_!("Shape"),
        n_!("Landscape uses the game's wide art."),
        &[],
        TileShape,
        tile_shape_name,
        theme.tiles.shape
    ),
    sel!("tiles.fit", Covers, n_!("Cover fit"), n_!("Whole cover fits without cropping."), &[], CoverFit, tile_fit_name, theme.tiles.fit),
    tgl!(
        "tiles.compact_grid",
        Covers,
        n_!("Adaptive grid"),
        n_!("Align at the bottom and ignore Shape."),
        &[Layout::Grid],
        theme.tiles.compact_grid
    ),
    sel!("tiles.size", Covers, n_!("Size"), "", &[], TileSize, tile_size_name, theme.tiles.size),
    sel!("tiles.titles", Covers, n_!("Name below the cover"), "", &[], TileTitles, tile_titles_name, theme.tiles.titles),
    sel!(
        "tiles.badges",
        Covers,
        n_!("Badges"),
        n_!("All adds favourite, downloading and new games."),
        &[],
        Badges,
        badges_name,
        theme.tiles.badges
    ),
    sel!("tiles.corners", Covers, n_!("Corners"), "", &[], Corners, corners_name, theme.tiles.corners),
    sel!("tiles.focus", Covers, n_!("Focus"), "", &[], FocusStyle, focus_name, theme.tiles.focus),
    tgl!("tiles.grey", Covers, n_!("Grey out games that are not installed"), "", &[], theme.tiles.grey_uninstalled),
    tgl!("tiles.header", Covers, n_!("Store above the cover"), "", &[], theme.tiles.header),
    sel!("background.source", Background, n_!("Picture"), "", &[], BackgroundSource, background_name, theme.background.source),
    Opt {
        id: "background.image",
        card: Card::Background,
        label: n_!("Your own picture"),
        desc: n_!("Used when the picture is “Your own picture”."),
        on: &[],
        kind: Kind::File {
            get: |p| p.theme.background.image.clone(),
            // A picture chosen is a picture wanted: it becomes the background.
            set: |p, s| {
                p.theme.background.image = s.trim().to_string();
                if !p.theme.background.image.is_empty() {
                    p.theme.background.source = BackgroundSource::Image;
                }
                true
            },
        },
    },
    num!("background.dim", Background, n_!("Darken"), "", 0, 90, 10, "%", u8, theme.background.dim),
    num!("background.blur", Background, n_!("Blur"), "", 0, 40, 4, " px", u8, theme.background.blur),
    sel!("background.motion", Background, n_!("Motion"), "", &[], BackgroundMotion, bg_motion_name, theme.background.motion),
    tgl!(
        "background.silhouette",
        Background,
        n_!("Controller in the background"),
        n_!("A large, faint controller behind the games."),
        &[],
        theme.background.silhouette
    ),
    sel!("interface.font", Interface, n_!("Font"), "", &[], ConsoleFont, font_name, theme.interface.font),
    num!(
        "interface.scale",
        Interface,
        n_!("Interface size"),
        n_!("For the distance from the couch."),
        80,
        140,
        5,
        "%",
        u16,
        theme.interface.scale
    ),
    sel!("interface.tab_bar", Interface, n_!("Tabs"), "", &[], TabBar, tab_bar_name, theme.interface.tab_bar),
    sel!(
        "interface.headings",
        Interface,
        n_!("Shelf titles"),
        "",
        &[Layout::Shelves, Layout::Cinema, Layout::Xbox, Layout::Worlds],
        Headings,
        headings_name,
        theme.interface.headings
    ),
    sel!("interface.clock", Interface, n_!("Clock"), "", &[], Clock, clock_name, theme.interface.clock),
    tgl!("interface.date", Interface, n_!("Date next to the clock"), "", &[], theme.interface.date),
    Opt {
        id: "interface.label",
        card: Card::Interface,
        label: n_!("Text in the top-left corner"),
        desc: n_!("Empty shows nothing."),
        on: &[],
        kind: Kind::Text {
            get: |p| p.theme.interface.label.clone(),
            set: |p, s| {
                p.theme.interface.label = s.trim().chars().take(24).collect();
                true
            },
        },
    },
    tgl!(
        "interface.status_icons",
        Interface,
        n_!("Status icons"),
        n_!("Controller, Bluetooth, network and battery."),
        &[],
        theme.interface.status_icons
    ),
    tgl!(
        "interface.audio_output_button",
        Interface,
        n_!("Audio output button"),
        n_!("Switch system output with Select or Tab."),
        &[],
        audio_output_button
    ),
    sel!("interface.motion", Interface, n_!("Animations"), "", &[], Motion, motion_name, theme.interface.motion),
    colour!("colors.background", n_!("Background colour"), theme.colors.background),
    colour!("colors.panel", n_!("Panels"), theme.colors.panel),
    colour!("colors.text", n_!("Text"), theme.colors.text),
    colour!("colors.muted", n_!("Secondary text"), theme.colors.muted),
    colour!("colors.focus_text", n_!("Text on the focus colour"), theme.colors.focus_text),
    colour!("colors.on", n_!("“On” switches"), theme.colors.on),
    // The controller's, not the theme's: the overlay and Settings follow them too.
    sel!(
        "controls.glyphs",
        Controls,
        n_!("Buttons drawn as"),
        n_!("Everywhere: console mode, the overlay and Settings."),
        &[],
        Glyphs,
        glyphs_name,
        controller.glyphs
    ),
    sel!(
        "controls.confirm",
        Controls,
        n_!("Confirm button"),
        n_!("Automatic: east on Nintendo controllers (their A), south on the others."),
        &[],
        ConfirmButton,
        confirm_name,
        controller.confirm
    ),
    sel!("controls.hints", Controls, n_!("Hint bar"), "", &[], Hints, hints_name, theme.controls.hints),
    sel!(
        "controls.hint_style",
        Controls,
        n_!("Hints as"),
        n_!("The panel lists the buttons one per row and leaves the screen its room."),
        &[],
        HintStyle,
        hint_style_name,
        theme.controls.hint_style
    ),
    tgl!(
        "controls.colour_glyphs",
        Controls,
        n_!("Coloured buttons"),
        n_!("A green, B red, X blue and Y yellow, when the buttons show letters."),
        &[],
        theme.controls.colour_glyphs
    ),
    tgl!("controls.sounds", Audio, n_!("Navigation sounds"), "", &[], theme.controls.sounds),
    sel!(
        "controls.sound_style",
        Audio,
        n_!("Sound style"),
        n_!("Classic is quick, short ticks. Retro is low notes, like an old game console."),
        &[],
        SoundStyle,
        sound_style_name,
        theme.controls.sound_style
    ),
    num!("controls.sound_volume", Audio, n_!("Sound volume"), "", 10, 100, 10, "%", u8, theme.controls.sound_volume),
    sel!(
        "music.mode",
        Audio,
        n_!("Background music"),
        n_!("Choose local tracks in game options. Playback requires FFmpeg."),
        &[],
        MusicMode,
        music_mode_name,
        music.mode
    ),
    num!("music.volume", Audio, n_!("Music volume"), "", 0, 100, 5, "%", u8, music.volume),
    sel!("game_page", GamePage, n_!("Game page"), "", &[], GamePage, game_page_name, theme.game_page),
    sel!(
        "launch.screen",
        GamePage,
        n_!("Launch screen"),
        n_!("Shown while a game starts, instead of the desktop."),
        &[],
        LaunchScreen,
        launch_screen_name,
        theme.launch.screen
    ),
    tgl!("launch.motion", GamePage, n_!("Launch screen motion"), n_!("The logo rises in as the game starts."), &[], theme.launch.motion),
    sel!("launch.shade", GamePage, n_!("Launch screen shade"), "", &[], LaunchShade, launch_shade_name, theme.launch.shade),
    tgl!(
        "launch.session_card",
        GamePage,
        n_!("Session card"),
        n_!("When a game closes: the time of the session and the total."),
        &[],
        theme.launch.session_card
    ),
    sel!("menu.style", GamePage, n_!("Menu"), "", &[], MenuStyle, menu_style_name, theme.menu.style),
    sel!("menu.side", GamePage, n_!("Side of the menu"), "", &[], Side, side_name, theme.menu.side),
    sel!(
        "layouts.world_axis",
        Layouts,
        n_!("Worlds open with"),
        n_!("Use LT or RT to switch between systems and genres."),
        &[Layout::Worlds],
        WorldAxis,
        world_axis_name,
        theme.layouts.world_axis
    ),
    sel!(
        "layouts.world_style",
        Layouts,
        n_!("World artwork"),
        "",
        &[Layout::Worlds],
        WorldStyle,
        world_style_name,
        theme.layouts.world_style
    ),
    sel!(
        "layouts.grid_panel",
        Layouts,
        n_!("Grid: the focused game"),
        "",
        &[Layout::Grid, Layout::Worlds],
        GridPanel,
        grid_panel_name,
        theme.layouts.grid_panel
    ),
    sel!(
        "layouts.grid_panel_art",
        Layouts,
        n_!("Grid: panel picture"),
        n_!("Wide cover falls back to the background when a game has none."),
        &[Layout::Grid, Layout::Worlds],
        GridPanelArt,
        grid_panel_art_name,
        theme.layouts.grid_panel_art
    ),
    tgl!(
        "layouts.jump_letters",
        Layouts,
        n_!("Grid: jump by letter"),
        n_!("LT and RT go to the next and previous letter."),
        &[Layout::Grid, Layout::Worlds],
        theme.layouts.jump_letters
    ),
    sel!(
        "layouts.wheel_items",
        Layouts,
        n_!("Wheel: items"),
        "",
        &[Layout::Wheel],
        WheelItems,
        wheel_items_name,
        theme.layouts.wheel_items
    ),
    tgl!(
        "layouts.spotlight_cards",
        Layouts,
        n_!("Spotlight: cards"),
        n_!("Time played, time to beat and the journal."),
        &[Layout::Spotlight],
        theme.layouts.spotlight_cards
    ),
    tgl!(
        "layouts.spotlight_sections.media",
        Layouts,
        n_!("Spotlight: media"),
        n_!("The store's trailers and screenshots."),
        &[Layout::Spotlight],
        theme.layouts.spotlight_sections.media
    ),
    tgl!(
        "layouts.spotlight_sections.screenshots",
        Layouts,
        n_!("Spotlight: your screenshots"),
        "",
        &[Layout::Spotlight],
        theme.layouts.spotlight_sections.screenshots
    ),
    tgl!(
        "layouts.spotlight_sections.about",
        Layouts,
        n_!("Spotlight: about the game"),
        "",
        &[Layout::Spotlight],
        theme.layouts.spotlight_sections.about
    ),
    tgl!(
        "layouts.spotlight_sections.achievements",
        Layouts,
        n_!("Spotlight: achievements"),
        "",
        &[Layout::Spotlight],
        theme.layouts.spotlight_sections.achievements
    ),
    tgl!(
        "layouts.spotlight_sections.details",
        Layouts,
        n_!("Spotlight: details"),
        n_!("Developer, size, score and the store pages."),
        &[Layout::Spotlight],
        theme.layouts.spotlight_sections.details
    ),
    tgl!(
        "layouts.spotlight_sections.related",
        Layouts,
        n_!("Spotlight: more like this"),
        "",
        &[Layout::Spotlight],
        theme.layouts.spotlight_sections.related
    ),
    sel!(
        "layouts.spotlight_actions",
        Layouts,
        n_!("Spotlight: buttons"),
        "",
        &[Layout::Spotlight],
        SpotActions,
        spot_actions_name,
        theme.layouts.spotlight_actions
    ),
    tgl!("layouts.carousel_reflect", Layouts, n_!("Carousel: reflection"), "", &[Layout::Carousel], theme.layouts.carousel_reflect),
    sel!(
        "layouts.carousel_style",
        Layouts,
        n_!("Carousel: covers"),
        n_!("Covers across the screen on an arc, turned towards the focused one, its name on a plate under it."),
        &[Layout::Carousel],
        CarouselStyle,
        carousel_style_name,
        theme.layouts.carousel_style
    ),
    tgl!("layouts.xbox_groups", Layouts, n_!("Series X: groups under the tiles"), "", &[Layout::Xbox], theme.layouts.xbox_groups),
    sel!(
        "layouts.dashboard.art",
        Layouts,
        n_!("Dashboard: pictures"),
        n_!("Covers give the tiles their shape."),
        &[Layout::Dashboard],
        DashboardArt,
        dashboard_art_name,
        theme.layouts.dashboard.art
    ),
    tgl!("layouts.dashboard.week", Layouts, n_!("Dashboard: this week"), "", &[Layout::Dashboard], theme.layouts.dashboard.week),
    tgl!("layouts.dashboard.downloads", Layouts, n_!("Dashboard: downloads"), "", &[Layout::Dashboard], theme.layouts.dashboard.downloads),
    tgl!(
        "layouts.dashboard.random",
        Layouts,
        n_!("Dashboard: a pick from the backlog"),
        "",
        &[Layout::Dashboard],
        theme.layouts.dashboard.random
    ),
    tgl!("layouts.dashboard.journal", Layouts, n_!("Dashboard: the journal"), "", &[Layout::Dashboard], theme.layouts.dashboard.journal),
    tgl!(
        "layouts.dashboard.shortcuts",
        Layouts,
        n_!("Dashboard: shortcuts"),
        n_!("Open Emulators or Stores and apps."),
        &[Layout::Dashboard],
        theme.layouts.dashboard.shortcuts
    ),
    sel!("startup.open_in", Startup, n_!("Open the app"), "", &[], OpenIn, open_in_name, open_in),
    tgl!(
        "startup.fullscreen",
        Startup,
        n_!("Open console mode in fullscreen"),
        n_!("Leaving console mode exits fullscreen. F11 switches it anytime."),
        &[],
        fullscreen
    ),
    sel!(
        "startup.auto_console",
        Startup,
        n_!("When a controller connects"),
        n_!("Ask shows a notice in the corner of the screen, even with Heronite in the tray."),
        &[],
        AutoConsole,
        auto_console_name,
        auto_console
    ),
    // `Auto` is not offered: it shows as the system's button.
    Opt {
        id: "startup.console_button",
        card: Card::Startup,
        label: n_!("Button to enter console mode"),
        desc: n_!("Hold it for a second, from any app. Not while a game runs."),
        on: &[],
        kind: Kind::Choice {
            names: || names(&ConsoleButton::CHOICES, console_button_name),
            get: |p| index(&ConsoleButton::CHOICES, p.console_button.resolved()),
            set: |p, i| p.console_button = ConsoleButton::CHOICES[i],
        },
    },
    sel!(
        "startup.idle",
        Startup,
        n_!("Screen saver"),
        n_!("When nothing is pressed for a while. The slideshow keeps OLED screens from showing the same picture for hours."),
        &[],
        Idle,
        idle_name,
        idle
    ),
    Opt {
        id: "startup.idle_after",
        card: Card::Startup,
        label: n_!("Start after"),
        desc: "",
        on: &[],
        kind: Kind::Choice {
            names: || IDLE_WAITS.iter().map(|(_, name)| *name).collect(),
            get: |p| at_least(&IDLE_WAITS, p.idle_minutes),
            set: |p, i| p.idle_minutes = IDLE_WAITS[i].0,
        },
    },
    sel!("startup.idle_games", Startup, n_!("Games in the slideshow"), "", &[], IdleGames, idle_games_name, idle_games),
    Opt {
        id: "startup.idle_slide",
        card: Card::Startup,
        label: n_!("Time per picture"),
        desc: "",
        on: &[],
        kind: Kind::Choice {
            names: || IDLE_SLIDES.iter().map(|(_, name)| *name).collect(),
            get: |p| at_least(&IDLE_SLIDES, p.idle_slide_secs),
            set: |p, i| p.idle_slide_secs = IDLE_SLIDES[i].0,
        },
    },
];

pub(super) fn opt(id: &str) -> Option<&'static Opt> {
    OPTS.iter().find(|o| o.id == id)
}

/// `#rrggbb` from what was typed; empty stays empty; `None` is not a colour.
pub fn normalize_colour(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return Some(String::new());
    }
    let (r, g, b) = parse_hex(s)?;
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}
