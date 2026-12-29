pub mod presets;
pub mod store;

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::appearance::CoverFit;
use crate::json_store;
use crate::paths::AppPaths;

/// Format version written by this app; themes with a higher `format` are refused on import.
pub const FORMAT: u32 = 1;
pub const MAX_TABS: usize = 6;
pub const SCALE_RANGE: (u16, u16) = (80, 140);
pub const DIM_MAX: u8 = 90;
pub const SOUND_VOLUME: (u8, u8) = (10, 100);
pub const BLUR_MAX: u8 = 40;

/// Whether `s` is a valid extension identifier segment: 1..=64 ASCII bytes,
/// starting with `[a-z0-9]`, containing only `[a-z0-9_-]`.
pub fn is_valid_ext_ident(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && (s.as_bytes()[0].is_ascii_lowercase() || s.as_bytes()[0].is_ascii_digit())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Parses `"ext:<ext-id>.<name>"` into `(<ext-id>, <name>)`.
pub fn parse_ext_ref(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix("ext:")?;
    let (ext_id, name) = rest.split_once('.')?;
    (is_valid_ext_ident(ext_id) && is_valid_ext_ident(name)).then_some((ext_id, name))
}

pub fn is_valid_ext_ref(s: &str) -> bool {
    parse_ext_ref(s).is_some()
}

/// Named focus colours (`interface.accent`); anything else must be `#rrggbb`.
pub const ACCENT_NAMES: [&str; 8] = ["white", "game", "ice", "green", "amber", "pink", "violet", "ocean"];

/// Theme choices accept unknown values and fall back to their default.
macro_rules! serde_choice {
    ($name:ident) => {
        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = Value::deserialize(d)?;
                Ok(v.as_str().and_then(Self::parse).unwrap_or_default())
            }
        }
    };
}

serde_choice!(CoverFit);

macro_rules! str_enum {
    ($(#[$m:meta])* pub enum $name:ident { $($(#[$vm:meta])* $var:ident = $s:literal),+ $(,)? } default $def:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vm])* $var),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$var),+];
            pub fn as_str(self) -> &'static str {
                match self { $($name::$var => $s),+ }
            }
            pub fn parse(s: &str) -> Option<Self> {
                match s { $($s => Some($name::$var),)+ _ => None }
            }
        }
        impl Default for $name {
            fn default() -> Self { $name::$def }
        }
        serde_choice!($name);
    };
}

str_enum! {
    pub enum Layout {
        Shelves = "shelves",
        Spotlight = "spotlight",
        Cinema = "cinema",
        Dashboard = "dashboard",
        Grid = "grid",
        Wheel = "wheel",
        Carousel = "carousel",
        Xbox = "xbox",
    } default Shelves
}

str_enum! {
    pub enum StartOn { First = "first", Last = "last" } default First
}
str_enum! {
    pub enum AButton { Details = "details", Play = "play" } default Details
}
str_enum! {
    pub enum HeroTitle { Text = "text", Logo = "logo" } default Text
}
str_enum! {
    pub enum FactStyle { Line = "line", Chips = "chips" } default Line
}
str_enum! {
    pub enum HeroAlign { Left = "left", Center = "center" } default Left
}
str_enum! {
    pub enum Size3 { Small = "small", Medium = "medium", Large = "large" } default Medium
}
str_enum! {
    pub enum TileShape { Portrait = "portrait", Landscape = "landscape", Square = "square" } default Portrait
}
str_enum! {
    pub enum TileSize { Small = "s", Medium = "m", Large = "l", Huge = "xl" } default Medium
}
str_enum! {
    pub enum TileTitles { Never = "never", Focused = "focused", Always = "always", Bar = "bar" } default Never
}
str_enum! {
    pub enum Badges { Off = "off", Running = "running", All = "all" } default Running
}
str_enum! {
    pub enum Corners { Square = "square", Soft = "soft", Round = "round" } default Round
}
str_enum! {
    pub enum FocusStyle { Ring = "ring", Glow = "glow", Lift = "lift", Underline = "underline" } default Ring
}
str_enum! {
    pub enum BackgroundSource {
        Art = "art",
        Cover = "cover",
        Screenshots = "screenshots",
        GameColour = "game-colour",
        Solid = "solid",
        Image = "image",
    } default Art
}
str_enum! {
    pub enum BackgroundMotion { Still = "still", Drift = "drift" } default Still
}
str_enum! {
    pub enum ConsoleFont { Heronite = "heronite", Cabin = "cabin", Rubik = "rubik", System = "system", Mono = "mono" } default Heronite
}
str_enum! {
    /// Legacy `"24h"` and `"12h"` values deserialize via the default (`On`).
    pub enum Clock { On = "on", Off = "off" } default On
}
str_enum! {
    pub enum TabBar {
        Top = "top",
        Bottom = "bottom",
        Title = "title",
        Names = "names",
        Heading = "heading",
    } default Top
}
str_enum! {
    pub enum Headings { Normal = "normal", Spaced = "spaced" } default Normal
}
str_enum! {
    pub enum Motion { Full = "full", Reduced = "reduced", Off = "off" } default Full
}
str_enum! {
    pub enum Glyphs { Auto = "auto", Xbox = "xbox", PlayStation = "playstation", Nintendo = "nintendo", Deck = "deck", Keyboard = "keyboard" } default Auto
}
str_enum! {
    /// `Auto` uses east on Nintendo controllers and south on all others.
    pub enum ConfirmButton { Auto = "auto", South = "south", East = "east" } default Auto
}
str_enum! {
    pub enum SoundStyle { Classic = "classic", Retro = "soft" } default Classic
}
str_enum! {
    pub enum Hints { Always = "always", Auto = "auto", Off = "off" } default Always
}
str_enum! {
    pub enum HintStyle { Bar = "bar", Panel = "panel" } default Bar
}
str_enum! {
    pub enum CarouselStyle { Flat = "flat", Arc = "arc" } default Flat
}
str_enum! {
    pub enum GamePage { Classic = "classic", Hero = "hero", Tabs = "tabs", Sheet = "sheet", Showcase = "showcase" } default Classic
}
str_enum! {
    pub enum MenuStyle { Sidebar = "sidebar", Grid = "grid", Dock = "dock", Rail = "rail" } default Sidebar
}
str_enum! {
    pub enum Side { Left = "left", Right = "right" } default Left
}
str_enum! {
    pub enum GridPanel { Title = "title", Right = "right" } default Title
}
str_enum! {
    pub enum GridPanelArt { Background = "background", Wide = "wide" } default Background
}
str_enum! {
    pub enum DashboardArt { Art = "art", Square = "square", Portrait = "portrait" } default Art
}

impl DashboardArt {
    pub fn shape(self) -> Option<TileShape> {
        match self {
            DashboardArt::Art => None,
            DashboardArt::Square => Some(TileShape::Square),
            DashboardArt::Portrait => Some(TileShape::Portrait),
        }
    }
}

str_enum! {
    pub enum SpotActions { Full = "full", Play = "play" } default Full
}
str_enum! {
    pub enum WheelItems { Name = "name", Logo = "logo" } default Name
}
str_enum! {
    pub enum LaunchScreen { ArtLogo = "art-logo", Logo = "logo", Off = "off" } default ArtLogo
}
str_enum! {
    pub enum LaunchShade { None = "none", Soft = "soft", Dark = "dark" } default Soft
}
str_enum! {
    pub enum AutoConsole { Off = "off", Ask = "ask", On = "on" } default Off
}
str_enum! {
    pub enum ConsoleButton {
        Auto = "auto",
        Off = "off",
        Guide = "guide",
        BackStart = "backStart",
        Bumpers = "bumpers",
    } default Off
}

impl ConsoleButton {
    pub const CHOICES: [ConsoleButton; 4] = [ConsoleButton::Off, ConsoleButton::Guide, ConsoleButton::BackStart, ConsoleButton::Bumpers];

    pub fn resolved(self) -> Self {
        match self {
            ConsoleButton::Auto if cfg!(windows) => ConsoleButton::BackStart,
            ConsoleButton::Auto => ConsoleButton::Guide,
            b => b,
        }
    }
}

str_enum! {
    pub enum OpenIn { Last = "last", Console = "console", Desktop = "desktop" } default Last
}
str_enum! {
    pub enum Idle { Off = "off", Attract = "attract", Dim = "dim" } default Off
}
str_enum! {
    pub enum IdleGames { All = "all", Installed = "installed", Favourites = "favourites" } default All
}

/// Minutes of inactivity before the screen saver starts.
pub const IDLE_MINUTES: (u16, u16) = (1, 60);
/// Seconds each slideshow image stays on screen.
pub const IDLE_SLIDE_SECS: (u16, u16) = (5, 120);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TabSpec {
    pub name: String,
    pub layout: Layout,
    pub source: String,
}

impl Default for TabSpec {
    fn default() -> Self {
        Self { name: String::new(), layout: Layout::Shelves, source: "all".into() }
    }
}

impl TabSpec {
    pub fn new(name: &str, layout: Layout, source: &str) -> Self {
        Self { name: name.into(), layout, source: source.into() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShelfSpec {
    pub kind: String,
    pub on: bool,
    /// Overrides the kind's default display name when non-empty.
    pub title: String,
}

impl Default for ShelfSpec {
    fn default() -> Self {
        Self { kind: String::new(), on: true, title: String::new() }
    }
}

impl ShelfSpec {
    pub fn new(kind: &str, on: bool) -> Self {
        Self { kind: kind.into(), on, title: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NavOptions {
    pub start_on: StartOn,
    pub a_button: AButton,
    pub wrap: bool,
}

impl Default for NavOptions {
    fn default() -> Self {
        Self { start_on: StartOn::First, a_button: AButton::Details, wrap: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HeroOptions {
    pub title: HeroTitle,
    pub facts: bool,
    pub overview: bool,
    pub size: Size3,
    pub fact_style: FactStyle,
    pub align: HeroAlign,
    pub stats: bool,
}

impl Default for HeroOptions {
    fn default() -> Self {
        Self {
            title: HeroTitle::Text,
            facts: true,
            overview: true,
            size: Size3::Medium,
            fact_style: FactStyle::Line,
            align: HeroAlign::Left,
            stats: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TileOptions {
    pub shape: TileShape,
    pub fit: CoverFit,
    pub size: TileSize,
    pub titles: TileTitles,
    pub badges: Badges,
    pub corners: Corners,
    pub focus: FocusStyle,
    pub grey_uninstalled: bool,
    pub header: bool,
}

impl TileOptions {
    pub fn whole_covers(&self) -> bool {
        self.fit == CoverFit::Whole
    }
}

impl Default for TileOptions {
    fn default() -> Self {
        Self {
            shape: TileShape::Portrait,
            fit: CoverFit::default(),
            size: TileSize::Medium,
            titles: TileTitles::Never,
            badges: Badges::Running,
            corners: Corners::Round,
            focus: FocusStyle::Ring,
            grey_uninstalled: false,
            header: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BackgroundOptions {
    pub source: BackgroundSource,
    pub dim: u8,
    pub blur: u8,
    pub motion: BackgroundMotion,
    /// File path or HTTP(S) URL for [`BackgroundSource::Image`].
    pub image: String,
    pub silhouette: bool,
}

impl Default for BackgroundOptions {
    fn default() -> Self {
        Self { source: BackgroundSource::Art, dim: 0, blur: 0, motion: BackgroundMotion::Still, image: String::new(), silhouette: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InterfaceOptions {
    pub accent: String,
    pub font: ConsoleFont,
    pub scale: u16,
    pub clock: Clock,
    pub date: bool,
    pub label: String,
    pub status_icons: bool,
    pub motion: Motion,
    pub tab_bar: TabBar,
    pub headings: Headings,
}

impl Default for InterfaceOptions {
    fn default() -> Self {
        Self {
            accent: "white".into(),
            font: ConsoleFont::Heronite,
            scale: 100,
            clock: Clock::On,
            date: false,
            label: String::new(),
            status_icons: true,
            motion: Motion::Full,
            tab_bar: TabBar::Top,
            headings: Headings::Normal,
        }
    }
}

/// Optional `#rrggbb` overrides (empty keeps the built-in colour). A light
/// `background` switches the whole console to light surfaces and dark text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ColourOptions {
    pub background: String,
    pub panel: String,
    pub text: String,
    pub muted: String,
    pub focus_text: String,
    pub on: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ControlOptions {
    pub hints: Hints,
    pub hint_style: HintStyle,
    pub colour_glyphs: bool,
    pub sounds: bool,
    pub sound_style: SoundStyle,
    pub sound_volume: u8,
}

impl Default for ControlOptions {
    fn default() -> Self {
        Self {
            hints: Hints::Always,
            hint_style: HintStyle::Bar,
            colour_glyphs: false,
            sounds: true,
            sound_style: SoundStyle::Classic,
            sound_volume: SOUND_VOLUME.1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ControllerPrefs {
    pub glyphs: Glyphs,
    pub confirm: ConfirmButton,
    pub desktop: bool,
}

impl Default for ControllerPrefs {
    fn default() -> Self {
        Self { glyphs: Glyphs::Auto, confirm: ConfirmButton::Auto, desktop: true }
    }
}

impl ControllerPrefs {
    fn from_old_theme(value: &Value) -> Self {
        let controls = value.get("theme").and_then(|t| t.get("controls"));
        let glyphs = match controls.and_then(|c| c.get("glyphs")).and_then(Value::as_str).and_then(Glyphs::parse) {
            Some(Glyphs::Keyboard) => Glyphs::Keyboard,
            _ => Glyphs::Auto,
        };
        let east = controls.and_then(|c| c.get("swapAb")).and_then(Value::as_bool).unwrap_or(false);
        Self { glyphs, confirm: if east { ConfirmButton::East } else { ConfirmButton::Auto }, ..Self::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MenuItemSpec {
    pub item: String,
    pub on: bool,
}

impl MenuItemSpec {
    pub fn new(item: &str) -> Self {
        Self { item: item.into(), on: true }
    }
}

impl Default for MenuItemSpec {
    fn default() -> Self {
        Self { item: String::new(), on: true }
    }
}

/// Menu items that cannot be hidden so the user can always reach settings or desktop mode.
pub const MENU_LOCKED: [&str; 2] = ["settings", "desktop"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MenuOptions {
    pub style: MenuStyle,
    pub side: Side,
    pub items: Vec<MenuItemSpec>,
}

impl Default for MenuOptions {
    fn default() -> Self {
        Self { style: MenuStyle::Sidebar, side: Side::Left, items: presets::default_menu() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DashboardWidgets {
    pub week: bool,
    pub downloads: bool,
    pub random: bool,
    pub journal: bool,
    pub shortcuts: bool,
    pub art: DashboardArt,
}

impl Default for DashboardWidgets {
    fn default() -> Self {
        Self { week: true, downloads: true, random: true, journal: true, shortcuts: true, art: DashboardArt::Art }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SpotlightSections {
    pub media: bool,
    pub screenshots: bool,
    pub about: bool,
    pub achievements: bool,
    pub details: bool,
    pub related: bool,
}

impl Default for SpotlightSections {
    fn default() -> Self {
        Self { media: true, screenshots: true, about: true, achievements: true, details: true, related: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LaunchOptions {
    pub screen: LaunchScreen,
    pub motion: bool,
    pub shade: LaunchShade,
    pub session_card: bool,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self { screen: LaunchScreen::ArtLogo, motion: true, shade: LaunchShade::Soft, session_card: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LayoutOptions {
    pub grid_panel: GridPanel,
    pub grid_panel_art: GridPanelArt,
    pub jump_letters: bool,
    pub wheel_items: WheelItems,
    pub spotlight_cards: bool,
    pub spotlight_actions: SpotActions,
    pub spotlight_sections: SpotlightSections,
    pub carousel_reflect: bool,
    pub carousel_style: CarouselStyle,
    pub xbox_groups: bool,
    pub dashboard: DashboardWidgets,
    pub showcase_glass: bool,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            grid_panel: GridPanel::Title,
            grid_panel_art: GridPanelArt::Background,
            jump_letters: false,
            wheel_items: WheelItems::Name,
            spotlight_cards: true,
            spotlight_actions: SpotActions::Full,
            spotlight_sections: SpotlightSections::default(),
            carousel_reflect: false,
            carousel_style: CarouselStyle::Flat,
            xbox_groups: true,
            dashboard: DashboardWidgets::default(),
            showcase_glass: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConsoleTheme {
    pub format: u32,
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub version: String,
    pub tabs: Vec<TabSpec>,
    pub shelves: Vec<ShelfSpec>,
    pub shelf_limit: u32,
    pub dim_others: bool,
    pub nav: NavOptions,
    pub hero: HeroOptions,
    pub tiles: TileOptions,
    pub background: BackgroundOptions,
    pub interface: InterfaceOptions,
    pub colors: ColourOptions,
    pub controls: ControlOptions,
    pub game_page: GamePage,
    pub menu: MenuOptions,
    pub layouts: LayoutOptions,
    pub launch: LaunchOptions,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ext_widgets: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ext_tokens: BTreeMap<String, String>,
    /// Unknown keys preserved across round-trips.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for ConsoleTheme {
    fn default() -> Self {
        presets::classic()
    }
}

/// Parses `#rrggbb`, `rrggbb`, or `#rgb` into RGB bytes.
pub fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    crate::appearance::parse_hex(s)
}

impl ColourOptions {
    /// True when `background` has relative luminance > 0.5.
    pub fn is_light(&self) -> bool {
        parse_hex(&self.background).is_some_and(|c| crate::appearance::luminance(c) > 0.5)
    }
}

/// Lower-case `[a-z0-9-]` slug capped at 48 chars for IDs and filenames.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in crate::fuzzy::fold(name).chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        "theme".into()
    } else {
        out.chars().take(48).collect()
    }
}

impl ConsoleTheme {
    /// Clamps numbers and repairs lists so any theme renders: 1..=MAX_TABS
    /// tabs, no empty names, the locked menu items present.
    pub fn normalized(mut self) -> Self {
        self.format = FORMAT;
        // The id names the theme's file: nothing but `[a-z0-9-]`.
        if !self.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            self.id = slug(&self.id);
        }
        if self.tabs.is_empty() {
            self.tabs = presets::classic().tabs;
        }
        self.tabs.truncate(MAX_TABS);
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if t.name.trim().is_empty() {
                t.name = format!("{}", i + 1);
            }
            if t.source.trim().is_empty() || (t.source.starts_with("ext:") && !is_valid_ext_ref(&t.source)) {
                t.source = "all".into();
            }
        }
        let mut kinds = std::collections::HashSet::new();
        self.shelves.retain(|s| {
            !s.kind.trim().is_empty() && (!s.kind.starts_with("ext:") || is_valid_ext_ref(&s.kind)) && kinds.insert(s.kind.clone())
        });
        self.background.dim = self.background.dim.min(DIM_MAX);
        self.background.blur = self.background.blur.min(BLUR_MAX);
        self.interface.scale = self.interface.scale.clamp(SCALE_RANGE.0, SCALE_RANGE.1);
        self.controls.sound_volume = self.controls.sound_volume.clamp(SOUND_VOLUME.0, SOUND_VOLUME.1);
        let accent = self.interface.accent.trim();
        if !ACCENT_NAMES.contains(&accent) && parse_hex(accent).is_none() {
            self.interface.accent = "white".into();
        }
        self.menu.items.retain(|m| !m.item.trim().is_empty() && (!m.item.starts_with("ext:") || is_valid_ext_ref(&m.item)));
        for locked in MENU_LOCKED {
            match self.menu.items.iter_mut().find(|m| m.item == locked) {
                Some(m) => m.on = true,
                None => self.menu.items.push(MenuItemSpec::new(locked)),
            }
        }
        let mut seen_widgets = std::collections::HashSet::new();
        self.ext_widgets.retain(|w| is_valid_ext_ref(w) && seen_widgets.insert(w.clone()));
        self.ext_tokens.retain(|k, v| {
            !k.is_empty()
                && k.len() <= 64
                && k.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                && is_valid_ext_ref(v)
        });
        self
    }

    pub fn uses(&self, layout: Layout) -> bool {
        self.tabs.iter().any(|t| t.layout == layout)
    }

    /// Refuses themes with `format > FORMAT`; wrong-typed fields fall back to defaults.
    pub fn from_json(text: &str) -> Result<Self> {
        let value: Value = serde_json::from_str(text)?;
        if !value.is_object() {
            anyhow::bail!("not a console theme");
        }
        let format = value.get("format").and_then(Value::as_u64).unwrap_or(1);
        if format > u64::from(FORMAT) {
            anyhow::bail!("this theme needs a newer version of Heronite (theme format {format}, this app reads {FORMAT})");
        }
        let mut theme = lenient::<ConsoleTheme>(value).ok_or_else(|| anyhow::anyhow!("not a console theme"))?;
        // Mirror `upgrade_menu` so a file saved before a new page existed matches the loaded theme.
        for (page, _) in NEW_PAGES {
            add_page(&mut theme, page);
        }
        Ok(theme.normalized())
    }

    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConsolePrefs {
    pub theme: ConsoleTheme,
    pub based_on: String,
    pub auto_console: AutoConsole,
    pub console_button: ConsoleButton,
    pub open_in: OpenIn,
    pub fullscreen: bool,
    pub idle: Idle,
    pub idle_minutes: u16,
    pub idle_games: IdleGames,
    pub idle_slide_secs: u16,
    pub last_tab: usize,
    pub kept_filters: KeptFilters,
    pub controller: ControllerPrefs,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for ConsolePrefs {
    fn default() -> Self {
        Self {
            theme: presets::default_theme(),
            based_on: presets::DEFAULT.into(),
            auto_console: AutoConsole::Off,
            console_button: ConsoleButton::Off,
            open_in: OpenIn::Last,
            fullscreen: true,
            idle: Idle::Off,
            idle_minutes: 5,
            idle_games: IdleGames::All,
            idle_slide_secs: 15,
            last_tab: 0,
            kept_filters: KeptFilters::default(),
            controller: ControllerPrefs::default(),
            extra: Map::from_iter([(MIGRATED.to_string(), Value::from(MIGRATIONS.to_vec()))]),
        }
    }
}

/// Console filter indices persisted across sessions (Status/Category are excluded
/// because those lists can change). `show`: All/Installed/Not installed; `sort`: Title/Last played/Playtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KeptFilters {
    pub show: usize,
    pub sort: usize,
    pub favourites: bool,
    pub carousel: usize,
}

pub const SORT_LAST_PLAYED: usize = 1;
pub const CAROUSEL_INSTALLED: usize = 1;

impl Default for KeptFilters {
    fn default() -> Self {
        Self { show: 0, sort: SORT_LAST_PLAYED, favourites: false, carousel: CAROUSEL_INSTALLED }
    }
}

impl ConsolePrefs {
    pub fn idle_after(&self) -> Duration {
        Duration::from_secs(u64::from(self.idle_minutes.clamp(IDLE_MINUTES.0, IDLE_MINUTES.1)) * 60)
    }

    pub fn idle_slide(&self) -> Duration {
        Duration::from_secs(u64::from(self.idle_slide_secs.clamp(IDLE_SLIDE_SECS.0, IDLE_SLIDE_SECS.1)))
    }

    /// A missing or unreadable file gives the defaults (the Minimal theme).
    pub fn load(paths: &AppPaths) -> Self {
        let value = json_store::read_value(&paths.console_prefs()).unwrap_or(Value::Null);
        if !value.is_object() {
            return Self::default();
        }
        let old = value.get("controller").is_none().then(|| ControllerPrefs::from_old_theme(&value));
        match lenient::<ConsolePrefs>(value) {
            Some(mut p) => {
                p.theme = p.theme.normalized();
                // Before `upgrade_cinema`: it compares with whole presets,
                // which have today's menu and sounds.
                upgrade_menu(&mut p);
                upgrade_sounds(&mut p);
                upgrade_pulse(&mut p);
                upgrade_minimal(&mut p);
                upgrade_cinema(&mut p);
                upgrade_arcade(&mut p);
                upgrade_living_room(&mut p);
                if let Some(old) = old {
                    p.controller = old;
                }
                p
            }
            None => {
                log::warn!("console.json is not readable; using the defaults");
                Self::default()
            }
        }
    }

    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        json_store::write_indented(&paths.console_prefs(), self, b"  ")
    }
}

fn upgrade_pulse(p: &mut ConsolePrefs) {
    let first = [TabSpec::new("Games", Layout::Spotlight, "all"), TabSpec::new("Library", Layout::Grid, "all")];
    let filters = [
        TabSpec::new("All games", Layout::Spotlight, "all"),
        TabSpec::new("Installed", Layout::Spotlight, "installed"),
        TabSpec::new("Favourites", Layout::Spotlight, "favourites"),
        TabSpec::new("Not played yet", Layout::Spotlight, "status:not-played"),
    ];
    let theme = &mut p.theme;
    if theme.id != "pulse" || (theme.tabs != first && theme.tabs != filters) {
        return;
    }
    let now = presets::pulse();
    theme.tabs = now.tabs;
    theme.interface.tab_bar = now.interface.tab_bar;
    theme.layouts.spotlight_cards = now.layouts.spotlight_cards;
    theme.game_page = now.game_page;
    if theme.description == "A console home: icons on top, the game's art and logo, a wide Play button and cards." {
        theme.description = now.description;
    }
    p.kept_filters.sort = SORT_LAST_PLAYED;
    p.last_tab = 0;
}

fn upgrade_cinema(p: &mut ConsolePrefs) {
    let earlier: Vec<ConsoleTheme> = match p.theme.id.as_str() {
        "classic" => vec![presets::classic()],
        "cinema" => vec![presets::first_cinema(), presets::second_cinema(), presets::five_tab_cinema()],
        _ => return,
    };
    // The five-tab Cinema once set A to play: that is the user's to choose
    // (`nav.aButton`), so it is compared without it and goes back to the default.
    let mut seen = p.theme.clone();
    seen.nav.a_button = AButton::default();
    if earlier.into_iter().any(|t| seen == t.normalized()) {
        p.theme = presets::cinema();
        p.based_on = p.theme.id.clone();
    }
}

const MIGRATED: &str = "migrated";
/// Once-only migrations: prefs that start from the defaults are already on today's presets.
const MIGRATIONS: [&str; 6] =
    ["minimal-showcase", "arcade-covers", "living-room-badges", "classic-sounds", "software-menu", "recomps-menu"];

fn first_time(p: &mut ConsolePrefs, name: &str) -> bool {
    let done = p.extra.entry(MIGRATED).or_insert_with(|| Value::Array(Vec::new()));
    let Value::Array(list) = done else {
        *done = Value::Array(vec![Value::from(name)]);
        return true;
    };
    if list.iter().any(|v| v.as_str() == Some(name)) {
        return false;
    }
    list.push(Value::from(name));
    true
}

fn upgrade_minimal(p: &mut ConsolePrefs) {
    if !first_time(p, "minimal-showcase") {
        return;
    }
    if p.theme.id == "minimal" && p.theme.game_page == GamePage::Sheet {
        p.theme.game_page = presets::minimal().game_page;
    }
}

fn upgrade_arcade(p: &mut ConsolePrefs) {
    if !first_time(p, "arcade-covers") {
        return;
    }
    if p.theme.id == "arcade" && p.theme.layouts.wheel_items == WheelItems::Logo {
        p.theme.layouts.wheel_items = presets::arcade().layouts.wheel_items;
        if p.theme.description == "A wheel of logos over the art, in neon colours, like an arcade cabinet." {
            p.theme.description = presets::arcade().description;
        }
    }
}

fn upgrade_living_room(p: &mut ConsolePrefs) {
    if !first_time(p, "living-room-badges") {
        return;
    }
    if p.theme.id == "living-room" && p.theme.tiles.badges == Badges::All {
        p.theme.tiles.badges = presets::living_room().tiles.badges;
    }
}

fn upgrade_sounds(p: &mut ConsolePrefs) {
    if !first_time(p, "classic-sounds") {
        return;
    }
    p.theme.controls.sounds = true;
    p.theme.controls.sound_style = SoundStyle::Classic;
}

/// The pages that joined the menu after its first version, the oldest first, and their migration.
const NEW_PAGES: [(&str, &str); 2] = [("software", "software-menu"), ("recomps", "recomps-menu")];

fn upgrade_menu(p: &mut ConsolePrefs) {
    for (page, migration) in NEW_PAGES {
        if first_time(p, migration) {
            add_page(&mut p.theme, page);
        }
    }
}

/// Puts `page` after Emulators: the place of each one of [`NEW_PAGES`] in
/// [`presets::default_menu`] when they are added in their order. A menu
/// without Emulators was written by hand and is left as it is.
fn add_page(theme: &mut ConsoleTheme, page: &str) {
    let items = &mut theme.menu.items;
    if items.iter().any(|m| m.item == page) {
        return;
    }
    if let Some(at) = items.iter().position(|m| m.item == "emulators") {
        items.insert(at + 1, MenuItemSpec::new(page));
    }
}

fn lenient<T: DeserializeOwned>(value: Value) -> Option<T> {
    if let Ok(t) = serde_json::from_value(value.clone()) {
        return Some(t);
    }
    let Value::Object(map) = value else { return None };
    let mut root = Map::new();
    keep_readable::<T>(&mut root, &[], map);
    serde_json::from_value(Value::Object(root)).ok()
}

fn keep_readable<T: DeserializeOwned>(root: &mut Map<String, Value>, path: &[String], map: Map<String, Value>) {
    let reads = |root: &Map<String, Value>| serde_json::from_value::<T>(Value::Object(root.clone())).is_ok();
    for (key, value) in map {
        let mut at = path.to_vec();
        at.push(key);
        set_at(root, &at, value.clone());
        if reads(root) {
            continue;
        }
        if let Value::Object(inner) = value {
            set_at(root, &at, Value::Object(Map::new()));
            if reads(root) {
                keep_readable::<T>(root, &at, inner);
                continue;
            }
        }
        log::warn!("console theme: {} is not readable, using the default", at.join("."));
        remove_at(root, &at);
    }
}

fn set_at(root: &mut Map<String, Value>, path: &[String], value: Value) {
    let (last, parents) = path.split_last().expect("a path has a key");
    let mut map = root;
    for p in parents {
        map = json_store::object_in(map, p.clone());
    }
    map.insert(last.clone(), value);
}

fn remove_at(root: &mut Map<String, Value>, path: &[String]) {
    let (last, parents) = path.split_last().expect("a path has a key");
    let mut map = root;
    for p in parents {
        let Some(next) = map.get_mut(p).and_then(Value::as_object_mut) else { return };
        map = next;
    }
    map.remove(last);
}

#[cfg(test)]
mod tests;
