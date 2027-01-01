//! This app's own UI state, kept in `AppPaths::ui_state()`.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};

use crate::age_rating::AgeFilter;
use crate::collection::{contains_name, same_names, toggle_name, FacetFilters, FacetKind, InstallFilter, SortMode, FACET_KINDS};
use crate::console_theme::{AutoConsole, ConfirmButton, ConsoleButton, ControllerPrefs, Glyphs, OpenIn};
use crate::json_store;
use crate::organize::GroupBy;
use crate::paths::AppPaths;
use crate::table::{Column, ListColumns};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CollectionMode {
    Focus,
    #[default]
    Grid,
    List,
}

impl CollectionMode {
    pub fn from_grid(grid: bool) -> Self {
        if grid {
            Self::Grid
        } else {
            Self::Focus
        }
    }

    /// Grid and List share the full-width library and the game's drawer.
    pub fn uses_drawer(self) -> bool {
        self != Self::Focus
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiState {
    pub install_filter: InstallFilter,
    pub facet_filters: FacetFilters,
    /// Facet kinds of `facetFilters` this version does not know, kept as read.
    pub unknown_facets: Map<String, Value>,
    pub sort: SortMode,
    /// An order picked in a List column with no equivalent in the Sort menu.
    pub column_sort: Option<Column>,
    pub sort_descending: bool,
    pub only: OnlyFilters,
    pub age: AgeFilter,
    pub categories: BTreeSet<String>,
    /// Ids of the selected completion statuses. Empty: all games.
    pub statuses: BTreeSet<String>,
    /// Ids of the picked smart groups, and of the extensions' collections
    /// (`ext:<extension id>.<collection id>`).
    pub smart_groups: BTreeSet<String>,
    pub systems: Vec<String>,
    pub emulators: Vec<String>,
    pub protondb: Vec<String>,
    /// The extensions' filters that are on (`[[contributes.filters]]`):
    /// the value picked of each (`"true"` for a switch), by
    /// `ext:<extension id>.<filter id>`.
    pub ext_filters: BTreeMap<String, String>,
    /// An extension's sort order in place of [`Self::sort`]
    /// (`ext:<extension id>.<sort id>`, or [`EXT_SORT_LISTED`]); `sort` is
    /// the order again once it is gone.
    pub ext_sort: Option<String>,
    /// The extension's sort order "As listed" took the place of, back once
    /// it ends ([`Self::sort_as_listed`]); `None`: the built-in sort.
    pub ext_sort_before_listed: Option<String>,
    /// Colour and pin of each manual category, by name (`categoryLooks`).
    pub category_looks: BTreeMap<String, CategoryLook>,
    pub saved_views: Vec<SavedView>,
    pub views_seeded: bool,
    pub sidebar_hidden: bool,
    /// Ids of the collapsed status groups (`ungrouped` for "Other").
    pub collapsed_groups: BTreeSet<String>,
    pub focused_game: Option<String>,
    pub group_by: GroupBy,
    pub show_hidden: bool,
    pub group_copies: bool,
    /// The app was left in console mode (it reopens in it).
    pub console_mode: bool,
    /// Ids of the command palette items run lately, most recent first.
    pub palette_recent: Vec<String>,
    /// The ☰ menu's pages and actions the user pinned to the header's tabs,
    /// in top bar order: page routes (`downloads`, `stats`,
    /// `ext:<extension id>/<page id>`), `stores` for the store pages, and
    /// the actions' (`add-game`, `add-folder`, `console`, `palette`).
    pub pinned_tabs: Vec<String>,
    pub mode: CollectionMode,
    pub list_columns: ListColumns,
    /// Smallest cover width of the grid, in logical px ([`GRID_COVER_W`]).
    pub grid_cover_w: f32,
    pub grid_label: GridLabel,
    pub grid_open_on_select: bool,
    /// Fixed grid column count (`2..=16`), or `None` to fit by cover width.
    pub grid_columns: Option<u8>,
    pub grid_gap: GridGap,
    /// Where a row of the grid that has room left puts its covers.
    pub grid_align: GridAlign,
    pub grid_art: GridArt,
    /// None inherits the theme or extension. An explicit Push overrides both.
    pub grid_drawer_mode: Option<DrawerMode>,
    /// User ordering and visibility overrides for extension UI slots, by slot id.
    pub ext_slots: BTreeMap<String, ExtSlotPrefs>,
    pub focus_list: bool,
    pub focus_cover_size: FocusCoverSize,
    /// The focus panel shows the Journal instead of the Timeline.
    pub journal_view: bool,
    pub detail_rows_hidden: BTreeSet<String>,
    pub list_column_w: Option<f32>,
    pub grid_drawer_w: Option<f32>,
    pub view_before_theme: ViewBeforeTheme,
    pub console_open_in: OpenIn,
    pub console_auto: AutoConsole,
    pub console_button: ConsoleButton,
    pub console_fullscreen: bool,
    pub controller: ControllerPrefs,
}

/// A view a desktop theme set when it was turned on: the user's value
/// before, and the theme's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplacedView<T> {
    pub before: T,
    pub theme: T,
}

/// The views the desktop theme in use set with its `[start]`
/// ([`UiState::view_before_theme`]); `None`: it left that one alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewBeforeTheme {
    pub mode: Option<ReplacedView<CollectionMode>>,
    pub focus_list: Option<ReplacedView<bool>>,
}

impl ViewBeforeTheme {
    fn from_value(v: Option<&Value>) -> Self {
        let mode = v.and_then(|v| v.get("gridView")).and_then(|o| {
            let read = |value: &Value| match value.as_str() {
                Some("list") => Some(CollectionMode::List),
                _ => value.as_bool().map(CollectionMode::from_grid),
            };
            Some(ReplacedView { before: read(o.get("before")?)?, theme: read(o.get("theme")?)? })
        });
        let focus_list = v
            .and_then(|v| v.get("focusList"))
            .and_then(|o| Some(ReplacedView { before: o.get("before")?.as_bool()?, theme: o.get("theme")?.as_bool()? }));
        Self { mode, focus_list }
    }

    fn to_value(self) -> Value {
        let encode = |mode: CollectionMode| if mode == CollectionMode::List { json!("list") } else { json!(mode == CollectionMode::Grid) };
        let grid = self.mode.map(|r| json!({"before": encode(r.before), "theme": encode(r.theme)}));
        let rows = self.focus_list.map(|r| json!({"before": r.before, "theme": r.theme}));
        json!({"gridView": grid, "focusList": rows})
    }
}

/// Range and default of [`UiState::grid_cover_w`].
pub const DETAIL_ROWS_HIDDEN_DEFAULT: &[&str] = &["ageRating"];

pub const GRID_COVER_W: (f32, f32, f32) = (110., 240., 150.);

/// Valid range of fixed grid column counts (`2..=16`).
pub const GRID_COLUMNS: (u8, u8) = (2, 16);

/// Spacing between cards in the Collection grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GridGap {
    Tight,
    #[default]
    Normal,
    Loose,
}

impl GridGap {
    pub const ALL: [GridGap; 3] = [Self::Tight, Self::Normal, Self::Loose];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tight => "tight",
            Self::Normal => "normal",
            Self::Loose => "loose",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.as_str() == value)
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Where a row of the grid puts its covers when they do not fill it (a
/// short last row, or a library smaller than one row).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridAlign {
    #[default]
    Start,
    Centre,
}

impl GridAlign {
    pub const ALL: [GridAlign; 2] = [Self::Start, Self::Centre];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Centre => "centre",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == value)
    }
}

/// The shape of the picture at the top of the grid's game details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridArt {
    /// A low banner, lower on a short window.
    #[default]
    Auto,
    /// 21:9.
    Cinema,
    /// 16:9.
    Wide,
    /// 16:10.
    Screen,
    /// Each picture in its own shape, never cropped.
    Whole,
}

impl GridArt {
    pub const ALL: [GridArt; 5] = [Self::Auto, Self::Cinema, Self::Wide, Self::Screen, Self::Whole];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cinema => "21:9",
            Self::Wide => "16:9",
            Self::Screen => "16:10",
            Self::Whole => "whole",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == value)
    }

    /// Width / height; `None` for the ones that depend on the window or the picture.
    pub fn aspect(self) -> Option<f32> {
        match self {
            Self::Auto | Self::Whole => None,
            Self::Cinema => Some(21. / 9.),
            Self::Wide => Some(16. / 9.),
            Self::Screen => Some(16. / 10.),
        }
    }
}

/// How the grid's game drawer shares space with the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DrawerMode {
    #[default]
    Reflow,
    Overlay,
    /// A compact card under the grid with the game's actions and play history.
    Bar,
}

impl DrawerMode {
    pub const ALL: [DrawerMode; 3] = [Self::Reflow, Self::Overlay, Self::Bar];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reflow => "reflow",
            Self::Overlay => "overlay",
            Self::Bar => "bar",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == value)
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn deserialize_clamped_columns<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<u8>, D::Error> {
    let raw = Option::<u64>::deserialize(d)?;
    Ok(raw.map(clamp_grid_columns_u64))
}

fn clamp_grid_columns_u64(n: u64) -> u8 {
    n.clamp(u64::from(GRID_COLUMNS.0), u64::from(GRID_COLUMNS.1)) as u8
}

/// Effective grid column, spacing and drawer policy (combining theme defaults
/// and user overrides).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GridPolicy {
    /// Fixed column count, clamped to `2..=16` when `Some`.
    #[serde(deserialize_with = "deserialize_clamped_columns", skip_serializing_if = "Option::is_none")]
    pub columns: Option<u8>,
    #[serde(skip_serializing_if = "GridGap::is_default")]
    pub gap: GridGap,
    #[serde(skip_serializing_if = "DrawerMode::is_default")]
    pub drawer: DrawerMode,
}

impl GridPolicy {
    pub fn clamp_columns(columns: u8) -> u8 {
        columns.clamp(GRID_COLUMNS.0, GRID_COLUMNS.1)
    }

    pub fn new(columns: Option<u8>, gap: GridGap, drawer: DrawerMode) -> Self {
        Self { columns: columns.map(Self::clamp_columns), gap, drawer }
    }

    pub fn normalized(self) -> Self {
        Self { columns: self.columns.map(Self::clamp_columns), ..self }
    }
}

/// User ordering and visibility overrides for extension widgets in one UI slot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExtSlotPrefs {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
}

impl ExtSlotPrefs {
    pub fn is_empty(&self) -> bool {
        self.order.is_empty() && self.hidden.is_empty()
    }

    fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let strings = |key: &str| -> Vec<String> {
            obj.get(key)
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(|item| item.as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned)).collect())
                .unwrap_or_default()
        };
        let prefs = Self { order: strings("order"), hidden: strings("hidden") };
        (!prefs.is_empty()).then_some(prefs)
    }

    fn to_value(&self) -> Value {
        let mut obj = Map::new();
        if !self.order.is_empty() {
            obj.insert("order".into(), json!(self.order));
        }
        if !self.hidden.is_empty() {
            obj.insert("hidden".into(), json!(self.hidden));
        }
        Value::Object(obj)
    }
}

/// What the grid shows under each cover: the title, the info line of
/// Settings → Appearance → "Under the cover" (playtime, last played,
/// status...), both or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridLabel {
    Nothing,
    Title,
    #[default]
    Info,
    TitleInfo,
}

impl GridLabel {
    pub const ALL: [GridLabel; 4] = [Self::Nothing, Self::Title, Self::Info, Self::TitleInfo];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nothing => "none",
            Self::Title => "title",
            Self::Info => "info",
            Self::TitleInfo => "titleInfo",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.as_str() == value)
    }

    pub fn title(self) -> bool {
        matches!(self, Self::Title | Self::TitleInfo)
    }

    pub fn info(self) -> bool {
        matches!(self, Self::Info | Self::TitleInfo)
    }
}

/// Size of the Focus list's covers: Medium is the list's own width
/// (`theme::CARD_W`); Small fits a cover more on each row, Large one less.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusCoverSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl FocusCoverSize {
    pub const ALL: [FocusCoverSize; 3] = [Self::Small, Self::Medium, Self::Large];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.as_str() == value)
    }
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            install_filter: InstallFilter::All,
            facet_filters: FacetFilters::default(),
            unknown_facets: Map::new(),
            sort: SortMode::Title,
            column_sort: None,
            sort_descending: false,
            only: OnlyFilters::default(),
            age: AgeFilter::default(),
            categories: BTreeSet::new(),
            statuses: BTreeSet::new(),
            smart_groups: BTreeSet::new(),
            systems: Vec::new(),
            emulators: Vec::new(),
            protondb: Vec::new(),
            ext_filters: BTreeMap::new(),
            ext_sort: None,
            ext_sort_before_listed: None,
            category_looks: BTreeMap::new(),
            saved_views: Vec::new(),
            views_seeded: false,
            sidebar_hidden: false,
            collapsed_groups: BTreeSet::new(),
            focused_game: None,
            group_by: GroupBy::Status,
            show_hidden: false,
            group_copies: true,
            console_mode: false,
            palette_recent: Vec::new(),
            pinned_tabs: Vec::new(),
            mode: CollectionMode::default(),
            list_columns: ListColumns::default(),
            grid_cover_w: GRID_COVER_W.2,
            grid_label: GridLabel::default(),
            grid_open_on_select: true,
            grid_columns: None,
            grid_gap: GridGap::default(),
            grid_align: GridAlign::default(),
            grid_art: GridArt::default(),
            grid_drawer_mode: None,
            ext_slots: BTreeMap::new(),
            focus_list: false,
            focus_cover_size: FocusCoverSize::default(),
            journal_view: false,
            detail_rows_hidden: DETAIL_ROWS_HIDDEN_DEFAULT.iter().map(|k| (*k).to_owned()).collect(),
            list_column_w: None,
            grid_drawer_w: None,
            view_before_theme: ViewBeforeTheme::default(),
            console_open_in: OpenIn::default(),
            console_auto: AutoConsole::default(),
            console_button: ConsoleButton::default(),
            console_fullscreen: true,
            controller: ControllerPrefs::default(),
        }
    }
}

impl UiState {
    /// Parses the stored document leniently.
    pub fn from_value(value: &Value) -> Self {
        let mut state = Self::default();
        state.apply_view(&ViewFilters::from_value(value));
        if let Some(list) = value.get("savedViews").and_then(Value::as_array) {
            state.saved_views = list
                .iter()
                .filter_map(|v| {
                    let name = v.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
                    Some(SavedView { name: name.to_owned(), filters: ViewFilters::from_value(v), extra: SavedView::extra_of(v) })
                })
                .collect();
        }
        if let Some(looks) = value.get(CATEGORY_LOOKS).and_then(Value::as_object) {
            state.category_looks = looks
                .iter()
                .filter(|(name, _)| !name.trim().is_empty())
                .filter_map(|(name, v)| Some((name.clone(), CategoryLook::from_value(v).filter(|l| !l.is_plain())?)))
                .collect();
        }
        if state.ext_sort.as_deref() == Some(EXT_SORT_LISTED) {
            state.ext_sort_before_listed = value.get(EXT_SORT_BEFORE_LISTED_KEY).and_then(Value::as_str).map(str::to_owned);
        }
        let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
        state.views_seeded = flag("viewsSeeded");
        state.sidebar_hidden = value.get("sidebarHidden").and_then(Value::as_bool).unwrap_or(false);
        if let Some(list) = value.get("collapsedGroups").and_then(Value::as_array) {
            state.collapsed_groups = list.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
        }
        state.focused_game = value.get("focusedGame").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        state.show_hidden = value.get("showHidden").and_then(Value::as_bool).unwrap_or(false);
        state.group_copies = value.get("groupCopies").and_then(Value::as_bool).unwrap_or(true);
        state.console_mode = value.get("consoleMode").and_then(Value::as_bool).unwrap_or(false);
        if let Some(list) = value.get("paletteRecent").and_then(Value::as_array) {
            state.palette_recent = list.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
        }
        if let Some(list) = value.get(PINNED_TABS_KEY).and_then(Value::as_array) {
            for route in list.iter().filter_map(Value::as_str).filter(|r| !r.trim().is_empty()) {
                if !state.pinned_tabs.iter().any(|r| r == route) {
                    state.pinned_tabs.push(route.to_owned());
                }
            }
        }
        state.mode = if flag("listView") {
            CollectionMode::List
        } else {
            CollectionMode::from_grid(value.get("gridView").and_then(Value::as_bool).unwrap_or(true))
        };
        if let Some(columns) = value.get("listColumns") {
            state.list_columns = ListColumns::from_value(columns);
        }
        if let Some(w) = value.get("gridCoverWidth").and_then(Value::as_f64).filter(|w| w.is_finite()) {
            state.grid_cover_w = (w as f32).clamp(GRID_COVER_W.0, GRID_COVER_W.1);
        }
        // `gridTitles` came first: the info line always showed, the title on request.
        state.grid_label = match value.get("gridLabel").and_then(Value::as_str).and_then(GridLabel::parse) {
            Some(label) => label,
            None if flag("gridTitles") => GridLabel::TitleInfo,
            None => GridLabel::Info,
        };
        state.grid_open_on_select = value.get("gridOpenOnSelect").and_then(Value::as_bool).unwrap_or(true);
        state.grid_columns = value.get(GRID_COLUMNS_KEY).and_then(Value::as_u64).map(clamp_grid_columns_u64);
        state.grid_gap = value.get(GRID_GAP_KEY).and_then(Value::as_str).and_then(GridGap::parse).unwrap_or_default();
        state.grid_align = value.get(GRID_ALIGN_KEY).and_then(Value::as_str).and_then(GridAlign::parse).unwrap_or_default();
        state.grid_art = value.get(GRID_ART_KEY).and_then(Value::as_str).and_then(GridArt::parse).unwrap_or_default();
        state.grid_drawer_mode = value.get(GRID_DRAWER_MODE_KEY).and_then(Value::as_str).and_then(DrawerMode::parse);
        if let Some(slots) = value.get(EXT_SLOTS_KEY).and_then(Value::as_object) {
            state.ext_slots = slots
                .iter()
                .filter(|(slot, _)| !slot.trim().is_empty())
                .filter_map(|(slot, v)| Some((slot.clone(), ExtSlotPrefs::from_value(v)?)))
                .collect();
        }
        state.focus_list = flag("focusList");
        state.focus_cover_size = value.get("focusCoverSize").and_then(Value::as_str).and_then(FocusCoverSize::parse).unwrap_or_default();
        state.journal_view = flag("journalView");
        if let Some(list) = value.get("detailRowsHidden").and_then(Value::as_array) {
            state.detail_rows_hidden = list.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
        }
        let width = |key: &str| value.get(key).and_then(Value::as_f64).filter(|w| w.is_finite() && *w > 0.).map(|w| w as f32);
        state.list_column_w = width("listColumnWidth");
        state.grid_drawer_w = width("gridDrawerWidth");
        state.view_before_theme = ViewBeforeTheme::from_value(value.get("viewBeforeTheme"));
        state.console_open_in = value.get(CONSOLE_OPEN_IN).and_then(Value::as_str).and_then(OpenIn::parse).unwrap_or_default();
        state.console_auto = value.get(CONSOLE_AUTO).and_then(Value::as_str).and_then(AutoConsole::parse).unwrap_or_default();
        state.console_button = value.get(CONSOLE_BUTTON).and_then(Value::as_str).and_then(ConsoleButton::parse).unwrap_or_default();
        state.console_fullscreen = value.get(CONSOLE_FULLSCREEN).and_then(Value::as_bool).unwrap_or(true);
        let controller = value.get(CONTROLLER);
        state.controller = ControllerPrefs {
            glyphs: controller.and_then(|c| c.get("glyphs")).and_then(Value::as_str).and_then(Glyphs::parse).unwrap_or_default(),
            confirm: controller.and_then(|c| c.get("confirm")).and_then(Value::as_str).and_then(ConfirmButton::parse).unwrap_or_default(),
            desktop: controller.and_then(|c| c.get("desktop")).and_then(Value::as_bool).unwrap_or(true),
        };
        state
    }

    pub fn to_value(&self) -> Value {
        let mut doc = json!({
            "savedViews": self.saved_views.iter().map(SavedView::to_value).collect::<Vec<_>>(),
            "viewsSeeded": self.views_seeded,
            "sidebarHidden": self.sidebar_hidden,
            "collapsedGroups": self.collapsed_groups,
            "focusedGame": self.focused_game,
            "showHidden": self.show_hidden,
            "groupCopies": self.group_copies,
            "consoleMode": self.console_mode,
            "paletteRecent": self.palette_recent,
            "gridView": self.mode.uses_drawer(),
            "listView": self.mode == CollectionMode::List,
            "listColumns": self.list_columns,
            "gridCoverWidth": self.grid_cover_w,
            "gridLabel": self.grid_label.as_str(),
            "gridOpenOnSelect": self.grid_open_on_select,
            "focusList": self.focus_list,
            "focusCoverSize": self.focus_cover_size.as_str(),
            "journalView": self.journal_view,
            "detailRowsHidden": self.detail_rows_hidden,
            "listColumnWidth": self.list_column_w,
            "gridDrawerWidth": self.grid_drawer_w,
            "viewBeforeTheme": self.view_before_theme.to_value(),
        });
        if let (Value::Object(doc), Value::Object(view)) = (&mut doc, self.view_filters().to_value()) {
            doc.extend(view);
        }
        let looks: Map<String, Value> =
            self.category_looks.iter().filter(|(_, l)| !l.is_plain()).map(|(name, l)| (name.clone(), l.to_value())).collect();
        if !looks.is_empty() {
            doc[CATEGORY_LOOKS] = Value::Object(looks);
        }
        if let Some(cols) = self.grid_columns {
            doc[GRID_COLUMNS_KEY] = json!(GridPolicy::clamp_columns(cols));
        }
        if self.grid_gap != GridGap::default() {
            doc[GRID_GAP_KEY] = json!(self.grid_gap.as_str());
        }
        if self.grid_align != GridAlign::default() {
            doc[GRID_ALIGN_KEY] = json!(self.grid_align.as_str());
        }
        if self.grid_art != GridArt::default() {
            doc[GRID_ART_KEY] = json!(self.grid_art.as_str());
        }
        if let Some(mode) = self.grid_drawer_mode {
            doc[GRID_DRAWER_MODE_KEY] = json!(mode.as_str());
        }
        let ext_slots: Map<String, Value> = self
            .ext_slots
            .iter()
            .filter(|(slot, prefs)| !slot.trim().is_empty() && !prefs.is_empty())
            .map(|(slot, prefs)| (slot.clone(), prefs.to_value()))
            .collect();
        if !ext_slots.is_empty() {
            doc[EXT_SLOTS_KEY] = Value::Object(ext_slots);
        }
        if let Some(before) = &self.ext_sort_before_listed {
            doc[EXT_SORT_BEFORE_LISTED_KEY] = json!(before);
        }
        if !self.pinned_tabs.is_empty() {
            doc[PINNED_TABS_KEY] = json!(self.pinned_tabs);
        }
        doc
    }

    /// Pins the page of `route` to the header's tabs (at the end), or takes
    /// its pin away; whether it is pinned now.
    pub fn toggle_pinned_tab(&mut self, route: &str) -> bool {
        if let Some(i) = self.pinned_tabs.iter().position(|r| r == route) {
            self.pinned_tabs.remove(i);
            false
        } else {
            self.pinned_tabs.push(route.to_owned());
            true
        }
    }

    /// Moves a pin into the target's position, shifting the pins in between.
    pub fn move_pinned_tab(&mut self, route: &str, target: &str) -> bool {
        let index = |key: &str| self.pinned_tabs.iter().position(|r| r == key);
        let (Some(from), Some(to)) = (index(route), index(target)) else { return false };
        if from == to {
            return false;
        }
        let pin = self.pinned_tabs.remove(from);
        self.pinned_tabs.insert(to, pin);
        true
    }

    /// Grid layout policy derived from this state's grid preferences.
    pub fn grid_policy(&self) -> GridPolicy {
        GridPolicy::new(self.grid_columns, self.grid_gap, self.grid_drawer_mode.unwrap_or_default())
    }

    /// Apply a desktop theme's `[start]` defaults. Each omitted option
    /// restores the user's previous choice, unless they changed it since.
    pub fn start_theme(&mut self, mode: Option<CollectionMode>, rows: Option<bool>) {
        let earlier = std::mem::take(&mut self.view_before_theme);
        fn replace<T: Copy + Eq>(now: &mut T, previous: Option<ReplacedView<T>>, theme: Option<T>) -> Option<ReplacedView<T>> {
            if let Some(r) = previous.filter(|r| *now == r.theme) {
                *now = r.before;
            }
            theme.map(|theme| ReplacedView { before: std::mem::replace(now, theme), theme })
        }
        self.view_before_theme = ViewBeforeTheme {
            mode: replace(&mut self.mode, earlier.mode, mode),
            focus_list: replace(&mut self.focus_list, earlier.focus_list, rows),
        };
    }

    /// Loads the state; a missing or unreadable file gives the defaults.
    pub fn load(paths: &AppPaths) -> Self {
        match json_store::read_value(&paths.ui_state()) {
            Ok(value) if value.is_object() => Self::from_value(&value),
            _ => Self::default(),
        }
    }

    /// Writes the state atomically (creating the folder if needed). Keys of
    /// the file this struct does not model are kept.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        let Value::Object(known) = self.to_value() else { unreachable!("to_value builds an object") };
        json_store::update_value(&paths.ui_state(), |doc| {
            if !doc.is_object() {
                *doc = Value::Object(Default::default());
            }
            let obj = doc.as_object_mut().expect("object");
            // Not written when no group is picked (see `ViewFilters::to_value`):
            // the groups picked before would come back on the next start.
            for key in [
                SMART_GROUPS_KEY,
                SYSTEMS_KEY,
                EMULATORS_KEY,
                PROTONDB_KEY,
                EXT_FILTERS_KEY,
                EXT_SORT_KEY,
                COLUMN_SORT_KEY,
                STORE_OWNER_KEY,
            ] {
                if !known.contains_key(key) {
                    obj.remove(key);
                }
            }
            // Likewise: optional keys return to absent when reset to default.
            for optional in [
                CATEGORY_LOOKS,
                GRID_COLUMNS_KEY,
                GRID_GAP_KEY,
                GRID_ALIGN_KEY,
                GRID_ART_KEY,
                GRID_DRAWER_MODE_KEY,
                EXT_SLOTS_KEY,
                EXT_SORT_BEFORE_LISTED_KEY,
                PINNED_TABS_KEY,
            ] {
                if !known.contains_key(optional) {
                    obj.remove(optional);
                }
            }
            for (k, v) in known {
                obj.insert(k, v);
            }
            Ok(())
        })
    }

    /// `toggleGroup`; returns whether the group is now collapsed.
    pub fn toggle_group(&mut self, id: &str) -> bool {
        if !self.collapsed_groups.remove(id) {
            self.collapsed_groups.insert(id.to_owned());
            true
        } else {
            false
        }
    }

    pub fn toggle_facet(&mut self, kind: FacetKind, value: &str) {
        self.facet_filters = self.facet_filters.toggled(kind, value);
    }

    /// Follows a rename, merge (`to`) or removal (`None`) of names in the
    /// filters on screen and in the saved views. True when one changed.
    pub fn rename_facet_values(&mut self, kinds: &[FacetKind], from: &[String], to: Option<&str>) -> bool {
        let mut changed = false;
        for kind in kinds {
            changed |= self.facet_filters.rename_values(*kind, from, to);
            for view in &mut self.saved_views {
                changed |= view.filters.facet_filters.rename_values(*kind, from, to);
            }
        }
        changed
    }

    /// Drops the values `gone` accepts from the filters on screen and from the
    /// saved views. True when one was there.
    pub fn forget_facet_values(&mut self, kind: FacetKind, gone: &dyn Fn(&str) -> bool) -> bool {
        let mut changed = self.facet_filters.forget_values(kind, gone);
        for view in &mut self.saved_views {
            changed |= view.filters.facet_filters.forget_values(kind, gone);
        }
        changed
    }

    /// Drops the statuses `keep` rejects (removed ones) from the filter on
    /// screen and from the saved views. True when one changed.
    pub fn prune_statuses(&mut self, keep: impl Fn(&str) -> bool) -> bool {
        let before = self.statuses.len();
        self.statuses.retain(|id| keep(id));
        let mut changed = self.statuses.len() != before;
        for view in &mut self.saved_views {
            let before = view.filters.statuses.len();
            view.filters.statuses.retain(|id| keep(id));
            changed |= view.filters.statuses.len() != before;
        }
        changed
    }

    /// [`prune_statuses`](Self::prune_statuses) for categories. Their looks
    /// stay (a category that is back, from a sync or an unreadable file,
    /// keeps its colour); [`forget_category`](Self::forget_category) drops one.
    pub fn prune_categories(&mut self, keep: impl Fn(&str) -> bool) -> bool {
        let before = self.categories.len();
        self.categories.retain(|name| keep(name));
        let mut changed = self.categories.len() != before;
        for view in &mut self.saved_views {
            let before = view.filters.categories.len();
            view.filters.categories.retain(|name| keep(name));
            changed |= view.filters.categories.len() != before;
        }
        changed
    }

    /// Follows a category rename (or merge) in the filter on screen and in
    /// the saved views. True when one changed.
    pub fn rename_category(&mut self, old: &str, new: &str) -> bool {
        let rename = |set: &mut BTreeSet<String>| {
            let had = set.remove(old);
            if had {
                set.insert(new.to_owned());
            }
            had
        };
        let mut changed = rename(&mut self.categories);
        for view in &mut self.saved_views {
            changed |= rename(&mut view.filters.categories);
        }
        // A merge keeps the colour of the category merged into (the merged
        // one's when it has none), and its pin when either was pinned.
        if let Some(look) = self.category_looks.remove(old) {
            match self.category_looks.get_mut(new) {
                Some(into) => {
                    into.pinned |= look.pinned;
                    if into.colour.is_none() {
                        into.colour = look.colour;
                    }
                }
                None => {
                    self.category_looks.insert(new.to_owned(), look);
                }
            }
            changed = true;
        }
        changed
    }

    /// The user removed the category `name`: its look goes too.
    pub fn forget_category(&mut self, name: &str) -> bool {
        self.category_looks.remove(name).is_some()
    }

    /// The look of the manual category `name` (plain when it has none).
    pub fn category_look(&self, name: &str) -> CategoryLook {
        self.category_looks.get(name).cloned().unwrap_or_default()
    }

    /// Changes the look of `name`; a plain look is dropped (its unknown
    /// keys are kept).
    pub fn set_category_look(&mut self, name: &str, f: impl FnOnce(&mut CategoryLook)) {
        let mut look = self.category_look(name);
        f(&mut look);
        if look.is_plain() {
            self.category_looks.remove(name);
        } else {
            self.category_looks.insert(name.to_owned(), look);
        }
    }

    pub fn clear_facets(&mut self) {
        self.facet_filters = FacetFilters::default();
        self.unknown_facets.clear();
    }

    /// Selects or clears one category of the filter.
    pub fn toggle_category(&mut self, name: &str) {
        if !self.categories.remove(name) {
            self.categories.insert(name.to_owned());
        }
    }

    /// Drops the smart groups `keep` rejects (removed ones) from the filter
    /// on screen and from the saved views. True when one changed.
    pub fn prune_smart_groups(&mut self, keep: impl Fn(&str) -> bool) -> bool {
        let before = self.smart_groups.len();
        self.smart_groups.retain(|id| keep(id));
        let mut changed = self.smart_groups.len() != before;
        for view in &mut self.saved_views {
            let before = view.filters.smart_groups.len();
            view.filters.smart_groups.retain(|id| keep(id));
            changed |= view.filters.smart_groups.len() != before;
        }
        changed
    }

    /// Drops the extensions' filters `keep` rejects (`(id, value)`: one of
    /// an extension that is gone, or a value it no longer has) and the
    /// extension's sort order `keep_sort` rejects, from the filters on
    /// screen and from the saved views. True when one changed.
    pub fn prune_ext(&mut self, keep: impl Fn(&str, &str) -> bool, keep_sort: impl Fn(&str) -> bool) -> bool {
        let mut changed = false;
        if self.ext_sort_before_listed.as_deref().is_some_and(|id| !keep_sort(id)) {
            self.ext_sort_before_listed = None;
            changed = true;
        }
        let views = std::iter::once((&mut self.ext_filters, &mut self.ext_sort))
            .chain(self.saved_views.iter_mut().map(|v| (&mut v.filters.ext_filters, &mut v.filters.ext_sort)));
        for (filters, sort) in views {
            let before = filters.len();
            filters.retain(|id, value| keep(id, value));
            changed |= filters.len() != before;
            if sort.as_deref().is_some_and(|id| !keep_sort(id)) {
                *sort = None;
                changed = true;
            }
        }
        changed
    }

    /// A public sort id, if one exists. Custom fields and extension names
    /// stay private when a theme or another extension reads the desktop view.
    pub fn builtin_sort(&self) -> Option<SortMode> {
        (self.ext_sort.is_none() && self.column_sort.is_none()).then_some(self.sort)
    }

    /// Shared by the Sort menu, header, palette and desktop integrations.
    pub fn set_sort(&mut self, sort: SortMode) {
        self.set_ext_sort(None);
        self.column_sort = None;
        self.sort = sort;
    }

    /// A header click starts a new order in its natural direction or reverses it.
    pub fn sort_by_column(&mut self, field: Column) {
        if !field.sortable() {
            return;
        }
        let same = self.ext_sort.is_none()
            && match field.sort_mode() {
                Some(mode) => self.column_sort.is_none() && self.sort == mode,
                None => self.column_sort.as_ref() == Some(&field),
            };
        self.sort_descending = same && !self.sort_descending;
        self.set_sort(field.sort_mode().unwrap_or(SortMode::Title));
        if field.sort_mode().is_none() {
            self.column_sort = Some(field);
        }
    }

    pub fn forget_column(&mut self, id: &str) -> bool {
        let field = Column::Custom(id.to_owned());
        let before = self.list_columns.0.len();
        self.list_columns.0.retain(|c| c.field != field);
        let mut changed = self.list_columns.0.len() != before;
        if self.list_columns.0.is_empty() {
            self.list_columns = ListColumns::default();
        }
        for sort in std::iter::once(&mut self.column_sort).chain(self.saved_views.iter_mut().map(|v| &mut v.filters.column_sort)) {
            if sort.as_ref() == Some(&field) {
                *sort = None;
                changed = true;
            }
        }
        changed
    }

    /// Sets the extension's sort order `id` (`None`: the built-in sort,
    /// [`Self::sort`]). "As listed" keeps the one it takes the place of
    /// ([`Self::sort_as_listed`]); another forgets it.
    pub fn set_ext_sort(&mut self, id: Option<&str>) {
        if id == Some(EXT_SORT_LISTED) {
            self.sort_as_listed();
        } else {
            if id.is_some() {
                self.column_sort = None;
            }
            self.ext_sort = id.map(str::to_owned);
            self.ext_sort_before_listed = None;
        }
    }

    /// Sorts "As listed" ([`EXT_SORT_LISTED`]), keeping the extension's sort
    /// order it takes the place of for [`Self::end_sort_as_listed`].
    pub fn sort_as_listed(&mut self) {
        if self.ext_sort.as_deref() != Some(EXT_SORT_LISTED) {
            self.ext_sort_before_listed = self.ext_sort.replace(EXT_SORT_LISTED.to_owned());
        }
    }

    /// Ends "As listed": the sort it took the place of is back.
    pub fn end_sort_as_listed(&mut self) {
        if self.ext_sort.as_deref() == Some(EXT_SORT_LISTED) {
            self.ext_sort = self.ext_sort_before_listed.take();
        }
    }

    /// Sets the value an extension's filter `id` picks (`None`: any).
    pub fn set_ext_filter(&mut self, id: &str, value: Option<&str>) {
        match value {
            Some(v) => self.ext_filters.insert(id.to_owned(), v.to_owned()),
            None => self.ext_filters.remove(id),
        };
    }

    /// Selects or clears one smart group of the filter.
    pub fn toggle_smart_group(&mut self, id: &str) {
        if !self.smart_groups.remove(id) {
            self.smart_groups.insert(id.to_owned());
        }
    }

    /// Selects or clears one completion status of the filter.
    pub fn toggle_status(&mut self, id: &str) {
        if !self.statuses.remove(id) {
            self.statuses.insert(id.to_owned());
        }
    }

    /// Selects or clears one system of the filter (any spelling of it).
    pub fn toggle_system(&mut self, name: &str) {
        toggle_name(&mut self.systems, name);
    }

    /// Selects or clears one emulator of the filter (any spelling of it).
    pub fn toggle_emulator(&mut self, name: &str) {
        toggle_name(&mut self.emulators, name);
    }

    pub fn toggle_protondb(&mut self, value: &str) {
        toggle_name(&mut self.protondb, value);
    }

    /// Everything a view stores: the filters, the sort, the grouping and
    /// "Show hidden games".
    pub fn view_filters(&self) -> ViewFilters {
        ViewFilters {
            install_filter: self.install_filter,
            sort: self.sort,
            column_sort: self.column_sort.clone(),
            sort_descending: self.sort_descending,
            only: self.only,
            age: self.age,
            facet_filters: self.facet_filters.clone(),
            unknown_facets: self.unknown_facets.clone(),
            categories: self.categories.clone(),
            statuses: self.statuses.clone(),
            smart_groups: self.smart_groups.clone(),
            systems: self.systems.clone(),
            emulators: self.emulators.clone(),
            protondb: self.protondb.clone(),
            ext_filters: self.ext_filters.clone(),
            ext_sort: self.ext_sort.clone(),
            group_by: Some(self.group_by),
            show_hidden: Some(self.show_hidden),
        }
    }

    /// Sets what `view` stores (a view saved without the grouping or
    /// "Show hidden games" leaves them as they are).
    pub fn apply_view(&mut self, view: &ViewFilters) {
        self.install_filter = view.install_filter;
        self.sort = view.sort;
        self.column_sort = view.column_sort.clone();
        self.sort_descending = view.sort_descending;
        self.only = view.only;
        self.age = view.age;
        self.facet_filters = view.facet_filters.clone();
        self.unknown_facets = view.unknown_facets.clone();
        self.categories = view.categories.clone();
        self.statuses = view.statuses.clone();
        self.smart_groups = view.smart_groups.clone();
        self.systems = view.systems.clone();
        self.emulators = view.emulators.clone();
        self.protondb = view.protondb.clone();
        self.ext_filters = view.ext_filters.clone();
        self.ext_sort = view.ext_sort.clone();
        self.ext_sort_before_listed = None;
        if let Some(by) = view.group_by {
            self.group_by = by;
        }
        if let Some(on) = view.show_hidden {
            self.show_hidden = on;
        }
    }

    /// Whether the Collection shows exactly `view` now.
    pub fn shows_view(&self, view: &ViewFilters) -> bool {
        self.install_filter == view.install_filter
            && self.sort == view.sort
            && self.column_sort == view.column_sort
            && self.sort_descending == view.sort_descending
            && self.only == view.only
            && self.age == view.age
            && self.categories == view.categories
            && self.statuses == view.statuses
            && self.smart_groups == view.smart_groups
            && self.ext_filters == view.ext_filters
            && self.ext_sort == view.ext_sort
            && same_names(&self.systems, &view.systems)
            && same_names(&self.emulators, &view.emulators)
            && same_names(&self.protondb, &view.protondb)
            && self.facet_filters.same_as(&view.facet_filters)
            && view.group_by.is_none_or(|by| by == self.group_by)
            && view.show_hidden.is_none_or(|on| on == self.show_hidden)
    }

    /// Filters that hide games (install, "Only" switches, categories,
    /// statuses, smart groups and the extensions' collections, systems,
    /// emulators, ProtonDB ratings, facet values and the extensions' filters),
    /// counted one per value.
    pub fn active_filters(&self) -> usize {
        usize::from(self.install_filter != InstallFilter::All)
            + usize::from(self.only.favourites)
            + usize::from(self.only.updates)
            + usize::from(self.only.offline)
            + usize::from(self.age.is_active())
            + self.categories.len()
            + self.statuses.len()
            + self.smart_groups.len()
            + self.systems.len()
            + self.emulators.len()
            + self.protondb.len()
            + self.facet_filters.len()
            + self.ext_filters.len()
    }

    /// Clears every filter of [`active_filters`](Self::active_filters); the sort stays.
    pub fn clear_filters(&mut self) {
        self.install_filter = InstallFilter::All;
        self.only = OnlyFilters::default();
        self.age = AgeFilter::default();
        self.facet_filters = FacetFilters::default();
        self.unknown_facets.clear();
        self.categories.clear();
        self.statuses.clear();
        self.smart_groups.clear();
        self.systems.clear();
        self.emulators.clear();
        self.protondb.clear();
        self.ext_filters.clear();
    }
}

/// What a view of the View menu sets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ViewFilters {
    pub install_filter: InstallFilter,
    pub sort: SortMode,
    /// An order picked in a List column with no equivalent in the Sort menu.
    pub column_sort: Option<Column>,
    pub sort_descending: bool,
    pub only: OnlyFilters,
    pub age: AgeFilter,
    pub facet_filters: FacetFilters,
    pub unknown_facets: Map<String, Value>,
    pub categories: BTreeSet<String>,
    pub statuses: BTreeSet<String>,
    pub smart_groups: BTreeSet<String>,
    pub systems: Vec<String>,
    pub emulators: Vec<String>,
    pub protondb: Vec<String>,
    pub ext_filters: BTreeMap<String, String>,
    pub ext_sort: Option<String>,
    /// `None`: the view leaves it as it is.
    pub group_by: Option<GroupBy>,
    /// `None`: the view leaves it as it is.
    pub show_hidden: Option<bool>,
}

impl ViewFilters {
    /// Reads the keys [`UiState`] stores them under, leniently. A facet kind
    /// may hold one value (as Heronite stored it) or a list.
    pub fn from_value(value: &Value) -> Self {
        let mut v = Self::default();
        if let Some(f) = value.get("installFilter").and_then(Value::as_str).and_then(InstallFilter::parse) {
            v.install_filter = f;
        }
        if let Some(sort) = value.get("sort").and_then(Value::as_str).and_then(SortMode::parse) {
            v.sort = sort;
        }
        if let Some(obj) = value.get("facetFilters").and_then(Value::as_object) {
            v.unknown_facets = obj.iter().filter(|(k, _)| FacetKind::parse(k).is_none()).map(|(k, v)| (k.clone(), v.clone())).collect();
            for kind in FACET_KINDS {
                let values: Vec<&str> = match obj.get(kind.as_str()) {
                    Some(Value::String(s)) => vec![s.as_str()],
                    Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
                    _ => Vec::new(),
                };
                for value in values.into_iter().filter(|s| !s.trim().is_empty()) {
                    if !v.facet_filters.contains(kind, value) {
                        v.facet_filters = v.facet_filters.toggled(kind, value);
                    }
                }
            }
        }
        if v.facet_filters.store.len() == 1 {
            v.facet_filters.store_owner = value.get(STORE_OWNER_KEY).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        }
        let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
        v.column_sort = value.get(COLUMN_SORT_KEY).and_then(Column::extra_sort);
        v.sort_descending = flag("sortDescending");
        v.only = OnlyFilters { favourites: flag("onlyFavourites"), updates: flag("onlyUpdates"), offline: flag("onlyOffline") };
        v.age =
            AgeFilter { max: value.get("ageUpTo").and_then(Value::as_u64).and_then(|a| u8::try_from(a).ok()), unrated: flag("ageUnrated") };
        let names = |key: &str| -> BTreeSet<String> {
            value
                .get(key)
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)).collect())
                .unwrap_or_default()
        };
        v.categories = names("categories");
        v.statuses = names("statuses");
        v.smart_groups = names(SMART_GROUPS_KEY);
        // In the order stored, one per spelling (like facet values).
        let picked = |key: &str| -> Vec<String> {
            let mut out = Vec::new();
            for name in value.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                if !contains_name(&out, name) {
                    toggle_name(&mut out, name);
                }
            }
            out
        };
        v.systems = picked(SYSTEMS_KEY);
        v.emulators = picked(EMULATORS_KEY);
        v.protondb = picked(PROTONDB_KEY);
        if let Some(obj) = value.get(EXT_FILTERS_KEY).and_then(Value::as_object) {
            v.ext_filters = obj
                .iter()
                .filter_map(|(id, picked)| Some((id.clone(), picked.as_str().filter(|s| !s.is_empty())?.to_owned())))
                .filter(|(id, _)| !id.is_empty())
                .collect();
        }
        v.ext_sort = value.get(EXT_SORT_KEY).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        // `groupByStatus` is how the grouping was stored when it was a toggle.
        v.group_by = value
            .get("groupBy")
            .and_then(Value::as_str)
            .and_then(GroupBy::parse)
            .or_else(|| value.get("groupByStatus").and_then(Value::as_bool).map(|on| if on { GroupBy::Status } else { GroupBy::None }));
        v.show_hidden = value.get("showHidden").and_then(Value::as_bool);
        v
    }

    pub fn to_value(&self) -> Value {
        // Every kind, as `from_value` reads them, so a new one cannot be forgotten here.
        let mut facets = self.unknown_facets.clone();
        facets.extend(FACET_KINDS.iter().map(|kind| (kind.as_str().to_owned(), json!(self.facet_filters.get(*kind)))));
        let mut doc = json!({
            "installFilter": self.install_filter,
            "facetFilters": facets,
            "sort": self.sort,
            "sortDescending": self.sort_descending,
            "onlyFavourites": self.only.favourites,
            "onlyUpdates": self.only.updates,
            "onlyOffline": self.only.offline,
            "ageUpTo": self.age.max,
            "ageUnrated": self.age.unrated,
            "categories": self.categories,
            "statuses": self.statuses,
            "groupBy": self.group_by.map(GroupBy::as_str),
            "showHidden": self.show_hidden,
        });
        // Only once one is picked: files of users without them stay as they were.
        if !self.smart_groups.is_empty() {
            doc[SMART_GROUPS_KEY] = json!(self.smart_groups);
        }
        if !self.systems.is_empty() {
            doc[SYSTEMS_KEY] = json!(self.systems);
        }
        if !self.emulators.is_empty() {
            doc[EMULATORS_KEY] = json!(self.emulators);
        }
        if !self.protondb.is_empty() {
            doc[PROTONDB_KEY] = json!(self.protondb);
        }
        if !self.ext_filters.is_empty() {
            doc[EXT_FILTERS_KEY] = json!(self.ext_filters);
        }
        if let Some(owner) = &self.facet_filters.store_owner {
            doc[STORE_OWNER_KEY] = json!(owner);
        }
        if let Some(column) = &self.column_sort {
            doc[COLUMN_SORT_KEY] = json!(column);
        }
        if let Some(sort) = &self.ext_sort {
            doc[EXT_SORT_KEY] = json!(sort);
        }
        doc
    }
}

const SMART_GROUPS_KEY: &str = "smartGroups";
const SYSTEMS_KEY: &str = "systems";
const EMULATORS_KEY: &str = "emulators";
const PROTONDB_KEY: &str = "protonDb";
const EXT_FILTERS_KEY: &str = "extFilters";
const STORE_OWNER_KEY: &str = "storeOwner";
const COLUMN_SORT_KEY: &str = "columnSort";
const EXT_SORT_KEY: &str = "extSort";
const EXT_SORT_BEFORE_LISTED_KEY: &str = "extSortBeforeListed";
/// [`UiState::ext_sort`] of "As listed": the order of the list of the one
/// extension's collection picked.
pub const EXT_SORT_LISTED: &str = "listed";
const CATEGORY_LOOKS: &str = "categoryLooks";
const GRID_COLUMNS_KEY: &str = "gridColumns";
const GRID_GAP_KEY: &str = "gridGap";
const GRID_ALIGN_KEY: &str = "gridAlign";
const GRID_ART_KEY: &str = "gridArt";
const GRID_DRAWER_MODE_KEY: &str = "gridDrawerMode";
const EXT_SLOTS_KEY: &str = "extSlots";
const PINNED_TABS_KEY: &str = "pinnedTabs";

/// How a manual category shows: its colour (`None`: the one its place in
/// the list picks) and whether it is pinned to the Collection header.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CategoryLook {
    pub colour: Option<String>,
    pub pinned: bool,
    /// Keys a newer version wrote, kept as read.
    pub extra: Map<String, Value>,
}

impl CategoryLook {
    /// A look as `categoryLooks` keeps it; `None` for one that is not an object.
    pub fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let colour = obj.get("colour").and_then(Value::as_str).filter(|c| crate::smart_groups::is_hex_colour(c)).map(str::to_owned);
        let pinned = obj.get("pinned").and_then(Value::as_bool).unwrap_or(false);
        let extra = obj.iter().filter(|(k, _)| !matches!(k.as_str(), "colour" | "pinned")).map(|(k, v)| (k.clone(), v.clone())).collect();
        Some(Self { colour, pinned, extra })
    }

    pub fn to_value(&self) -> Value {
        let mut obj = self.extra.clone();
        if let Some(c) = &self.colour {
            obj.insert("colour".into(), json!(c));
        }
        if self.pinned {
            obj.insert("pinned".into(), json!(true));
        }
        Value::Object(obj)
    }

    /// Nothing to keep: no colour, not pinned, no unknown keys.
    pub fn is_plain(&self) -> bool {
        self.colour.is_none() && !self.pinned && self.extra.is_empty()
    }
}

/// A view the user saved from the View menu.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedView {
    pub name: String,
    pub filters: ViewFilters,
    pub extra: Map<String, Value>,
}

const VIEW_KEYS: [&str; 23] = [
    "name",
    "installFilter",
    "facetFilters",
    "sort",
    COLUMN_SORT_KEY,
    "sortDescending",
    "onlyFavourites",
    "onlyUpdates",
    "onlyOffline",
    "ageUpTo",
    "ageUnrated",
    "categories",
    "statuses",
    SMART_GROUPS_KEY,
    SYSTEMS_KEY,
    EMULATORS_KEY,
    PROTONDB_KEY,
    EXT_FILTERS_KEY,
    STORE_OWNER_KEY,
    EXT_SORT_KEY,
    "groupBy",
    "groupByStatus",
    "showHidden",
];

impl SavedView {
    pub fn new(name: impl Into<String>, filters: ViewFilters) -> Self {
        Self { name: name.into(), filters, extra: Map::new() }
    }

    fn extra_of(value: &Value) -> Map<String, Value> {
        let Some(obj) = value.as_object() else { return Map::new() };
        obj.iter().filter(|(k, _)| !VIEW_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    fn to_value(&self) -> Value {
        let mut obj = self.extra.clone();
        if let Value::Object(known) = self.filters.to_value() {
            obj.extend(known);
        }
        obj.insert("name".into(), Value::String(self.name.clone()));
        Value::Object(obj)
    }
}

/// The View menu's "Only" switches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OnlyFilters {
    pub favourites: bool,
    pub updates: bool,
    pub offline: bool,
}

impl OnlyFilters {
    pub fn is_active(&self) -> bool {
        self.favourites || self.updates || self.offline
    }
}

const CONSOLE_OPEN_IN: &str = "consoleOpenIn";
const CONSOLE_AUTO: &str = "consoleAuto";
const CONSOLE_FULLSCREEN: &str = "consoleFullscreen";
const CONSOLE_BUTTON: &str = "consoleButton";
const CONTROLLER: &str = "controller";

fn set_mirror(paths: &AppPaths, key: &str, value: Option<Value>) -> Result<()> {
    json_store::update_value(&paths.ui_state(), |doc| {
        if !doc.is_object() {
            *doc = Value::Object(Default::default());
        }
        let obj = doc.as_object_mut().expect("object");
        match value {
            Some(v) => obj.insert(key.to_owned(), v),
            None => obj.remove(key),
        };
        Ok(())
    })
}

/// Mirrors console.json's `openIn` into the UI state (the file is only
/// touched when the value differs from the default or is being reset).
pub fn set_console_open_in(paths: &AppPaths, value: OpenIn) -> Result<()> {
    set_mirror(paths, CONSOLE_OPEN_IN, (value != OpenIn::default()).then(|| value.as_str().into()))
}

/// Mirrors console.json's `autoConsole` into the UI state.
pub fn set_console_auto(paths: &AppPaths, value: AutoConsole) -> Result<()> {
    set_mirror(paths, CONSOLE_AUTO, (value != AutoConsole::default()).then(|| value.as_str().into()))
}

/// Mirrors console.json's `consoleButton` into the UI state.
pub fn set_console_button(paths: &AppPaths, value: ConsoleButton) -> Result<()> {
    set_mirror(paths, CONSOLE_BUTTON, (value != ConsoleButton::default()).then(|| value.as_str().into()))
}

/// Mirrors console.json's `controller` into the UI state (stored only when
/// not automatic).
pub fn set_controller(paths: &AppPaths, value: ControllerPrefs) -> Result<()> {
    set_mirror(
        paths,
        CONTROLLER,
        (value != ControllerPrefs::default())
            .then(|| json!({ "glyphs": value.glyphs.as_str(), "confirm": value.confirm.as_str(), "desktop": value.desktop })),
    )
}

/// Mirrors console.json's `fullscreen` into the UI state (stored only when off).
pub fn set_console_fullscreen(paths: &AppPaths, value: bool) -> Result<()> {
    set_mirror(paths, CONSOLE_FULLSCREEN, (!value).then_some(Value::Bool(false)))
}

/// Key of a notice the user dismissed with "Got it" ("Add game"'s store note).
pub const DISMISSED_NOTES: &str = "dismissedNotes";

/// The notice `id` was dismissed. Kept outside [`UiState`] so a copy of the
/// state held elsewhere does not write it back ([`UiState::save`] keeps keys
/// it does not model).
pub fn note_dismissed(paths: &AppPaths, id: &str) -> bool {
    json_store::read_value(&paths.ui_state())
        .ok()
        .and_then(|doc| doc.get(DISMISSED_NOTES)?.as_array().map(|list| list.iter().any(|v| v.as_str() == Some(id))))
        .unwrap_or(false)
}

/// Remembers that the notice `id` was dismissed.
pub fn dismiss_note(paths: &AppPaths, id: &str) -> Result<()> {
    json_store::update_value(&paths.ui_state(), |doc| {
        if !doc.is_object() {
            *doc = Value::Object(Default::default());
        }
        let obj = doc.as_object_mut().expect("object");
        let list = obj.entry(DISMISSED_NOTES).or_insert_with(|| json!([]));
        if !list.is_array() {
            *list = json!([]);
        }
        let list = list.as_array_mut().expect("array");
        if !list.iter().any(|v| v.as_str() == Some(id)) {
            list.push(Value::String(id.to_owned()));
        }
        Ok(())
    })
}

/// Key of the width the user dragged the game settings to.
const GAME_SETTINGS_WIDTH: &str = "gameSettingsWidth";

/// The width of the game settings, when not the default. Kept outside
/// [`UiState`] like [`DISMISSED_NOTES`].
pub fn game_settings_width(paths: &AppPaths) -> Option<f32> {
    let width = json_store::read_value(&paths.ui_state()).ok()?.get(GAME_SETTINGS_WIDTH)?.as_f64()? as f32;
    (width.is_finite() && width > 0.).then_some(width)
}

pub fn set_game_settings_width(paths: &AppPaths, width: Option<f32>) -> Result<()> {
    set_mirror(paths, GAME_SETTINGS_WIDTH, width.map(|w| w.round().into()))
}

/// Key of the main window's last placement ([`WindowPlacement`]).
pub const WINDOW: &str = "window";

/// Where the main window was and whether it was maximized, so it reopens the
/// same way. In the system's px (the interface zoom left out), so changing
/// the zoom does not resize the window it reopens. The position and size are
/// the window's own while maximized (the ones restoring it goes back to).
#[derive(Debug, Clone, PartialEq)]
pub struct WindowPlacement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    pub screen: Option<String>,
}

impl WindowPlacement {
    fn from_value(value: &Value) -> Option<Self> {
        let num = |k: &str| value.get(k)?.as_f64().map(|n| n as f32).filter(|n| n.is_finite());
        let p = Self {
            x: num("x")?,
            y: num("y")?,
            width: num("width")?,
            height: num("height")?,
            maximized: value.get("maximized").and_then(Value::as_bool).unwrap_or(false),
            screen: value.get("screen").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned),
        };
        (p.width >= 1. && p.height >= 1.).then_some(p)
    }

    fn to_value(&self) -> Value {
        let mut v = json!({
            "x": self.x.round(),
            "y": self.y.round(),
            "width": self.width.round(),
            "height": self.height.round(),
            "maximized": self.maximized,
        });
        if let Some(screen) = &self.screen {
            v["screen"] = Value::String(screen.clone());
        }
        v
    }
}

/// The main window's last placement, if one was saved and is readable. Kept
/// outside [`UiState`] like [`DISMISSED_NOTES`], so a copy of the state held
/// elsewhere does not write an old one back.
pub fn window_placement(paths: &AppPaths) -> Option<WindowPlacement> {
    WindowPlacement::from_value(json_store::read_value(&paths.ui_state()).ok()?.get(WINDOW)?)
}

/// Remembers the main window's placement.
pub fn set_window_placement(paths: &AppPaths, placement: &WindowPlacement) -> Result<()> {
    json_store::update_value(&paths.ui_state(), |doc| {
        if !doc.is_object() {
            *doc = Value::Object(Default::default());
        }
        doc.as_object_mut().expect("object").insert(WINDOW.to_owned(), placement.to_value());
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view_with(name: &str, categories: &[&str], statuses: &[&str]) -> SavedView {
        let filters = ViewFilters {
            categories: categories.iter().map(|s| s.to_string()).collect(),
            statuses: statuses.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        SavedView::new(name, filters)
    }

    #[test]
    fn a_store_page_keeps_its_owner_until_the_store_filter_is_edited() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        let mut state = UiState::default();
        state.toggle_facet(FacetKind::Store, "Games");
        state.facet_filters.store_owner = Some("first-store".into());
        state.saved_views.push(SavedView::new("First", state.view_filters()));
        state.save(&paths).unwrap();
        let mut restored = UiState::load(&paths);
        assert_eq!(restored.facet_filters, state.facet_filters);
        assert_eq!(restored.saved_views[0].filters.facet_filters, state.facet_filters);
        restored.toggle_facet(FacetKind::Genre, "RPG");
        assert_eq!(restored.facet_filters.store_owner.as_deref(), Some("first-store"));
        restored.toggle_facet(FacetKind::Store, "Games");
        restored.toggle_facet(FacetKind::Store, "Games");
        restored.save(&paths).unwrap();
        assert!(UiState::load(&paths).facet_filters.store_owner.is_none());
    }

    #[test]
    fn protondb_selections_round_trip_and_disappear_when_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        let mut state = UiState { sort: SortMode::ProtonDb, group_by: GroupBy::ProtonDb, ..Default::default() };
        assert!(state.view_filters().to_value().get("protonDb").is_none());
        state.toggle_protondb("gold");
        state.toggle_protondb("unrated");
        assert_eq!(state.active_filters(), 2);
        let view = state.view_filters();
        assert_eq!(ViewFilters::from_value(&view.to_value()), view);
        state.saved_views.push(SavedView::new("Compatibility", view.clone()));
        state.save(&paths).unwrap();
        let doc = json_store::read_value(&paths.ui_state()).unwrap();
        assert_eq!(doc["protonDb"], json!(["gold", "unrated"]));
        assert_eq!(doc["savedViews"][0]["protonDb"], doc["protonDb"]);
        let mut loaded = UiState::load(&paths);
        assert_eq!(loaded, state);
        loaded.toggle_protondb("GOLD");
        assert_eq!(loaded.protondb, ["unrated"]);
        assert!(!loaded.shows_view(&view));
        loaded.apply_view(&view);
        assert!(loaded.shows_view(&view));
        loaded.clear_filters();
        assert_eq!(loaded.active_filters(), 0);
        loaded.saved_views[0].filters.protondb.clear();
        loaded.save(&paths).unwrap();
        let doc = json_store::read_value(&paths.ui_state()).unwrap();
        assert!(doc.get("protonDb").is_none());
        assert!(doc["savedViews"][0].get("protonDb").is_none());
        assert_eq!(UiState::load(&paths), loaded);
    }

    #[test]
    fn renaming_a_category_follows_into_saved_views_and_merges() {
        let mut ui = UiState::default();
        ui.categories.insert("Old".into());
        ui.saved_views = vec![view_with("A", &["Old", "New"], &[]), view_with("B", &["Other"], &[])];
        assert!(ui.rename_category("Old", "New"));
        assert_eq!(ui.categories.iter().collect::<Vec<_>>(), ["New"]);
        assert_eq!(ui.saved_views[0].filters.categories.iter().collect::<Vec<_>>(), ["New"]);
        assert_eq!(ui.saved_views[1].filters.categories.iter().collect::<Vec<_>>(), ["Other"]);
        assert!(!ui.rename_category("Old", "New"));
    }

    fn app_paths(dir: &std::path::Path) -> AppPaths {
        AppPaths { config: dir.join("cfg"), cache: dir.join("cache") }
    }

    #[test]
    fn defaults_when_missing_or_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        assert_eq!(UiState::load(&paths), UiState::default());
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(paths.ui_state(), "{not json").unwrap();
        assert_eq!(UiState::load(&paths), UiState::default());
        std::fs::write(paths.ui_state(), r#"{"sort":"bogus","installFilter":7,"collapsedGroups":"x","facetFilters":{"genre":""}}"#)
            .unwrap();
        assert_eq!(UiState::load(&paths), UiState::default());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        let mut state = UiState {
            install_filter: InstallFilter::Installed,
            sort: SortMode::ReleaseDate,
            sidebar_hidden: true,
            focused_game: Some("sideload_steam_400".into()),
            group_by: GroupBy::Year,
            show_hidden: true,
            console_mode: true,
            palette_recent: vec!["go:downloads".into(), "game:sideload_steam_400:primary".into()],
            sort_descending: true,
            only: OnlyFilters { favourites: true, updates: false, offline: true },
            age: AgeFilter { max: Some(12), unrated: true },
            mode: CollectionMode::Focus,
            grid_cover_w: 180.,
            grid_label: GridLabel::Title,
            grid_open_on_select: false,
            focus_list: true,
            focus_cover_size: FocusCoverSize::Large,
            list_column_w: Some(560.),
            ..Default::default()
        };
        assert!(state.toggle_pinned_tab("downloads"));
        assert!(state.toggle_pinned_tab("stores"));
        assert!(state.toggle_pinned_tab("stats"));
        assert!(state.move_pinned_tab("stats", "downloads"));
        assert_eq!(state.pinned_tabs, ["stats", "downloads", "stores"]);
        assert!(state.move_pinned_tab("downloads", "stores"));
        assert_eq!(state.pinned_tabs, ["stats", "stores", "downloads"]);
        assert!(!state.toggle_pinned_tab("stores"));
        assert!(!state.move_pinned_tab("downloads", "stores"));
        assert!(!state.move_pinned_tab("stats", "stats"));
        state.toggle_category("RPG");
        state.toggle_category(crate::categories::UNCATEGORIZED);
        state.toggle_category("Gone");
        state.toggle_category("Gone");
        state.toggle_facet(FacetKind::Genre, "RPG");
        assert!(state.toggle_group("beaten"));
        assert!(state.toggle_group("ungrouped"));
        assert!(!state.toggle_group("beaten"));
        state.save(&paths).unwrap();
        let loaded = UiState::load(&paths);
        assert_eq!(loaded, state);
        assert_eq!(loaded.facet_filters.genre, ["RPG"]);
        assert_eq!(loaded.collapsed_groups.iter().collect::<Vec<_>>(), ["ungrouped"]);
        let on_disk = json_store::read_value(&paths.ui_state()).unwrap();
        assert_eq!(on_disk["sort"], "releaseDate");
        assert_eq!((on_disk["ageUpTo"].as_u64(), on_disk["ageUnrated"].as_bool()), (Some(12), Some(true)));
        assert_eq!(on_disk["groupBy"], "year");
        assert_eq!(on_disk["installFilter"], "installed");
        assert_eq!(on_disk["showHidden"], true);
        assert_eq!(on_disk["consoleMode"], true);
        assert_eq!(on_disk["onlyOffline"], true);
        assert_eq!(on_disk["gridView"], false);
        assert_eq!(on_disk["focusList"], true);
        assert_eq!(on_disk["listColumnWidth"], 560.);
        assert_eq!(on_disk["gridDrawerWidth"], Value::Null);
        assert_eq!(on_disk["categories"], json!([crate::categories::UNCATEGORIZED, "RPG"]));
        assert_eq!(on_disk["pinnedTabs"], json!(["stats", "downloads"]));
        state.clear_facets();
        assert!(!state.facet_filters.is_active());
    }

    #[test]
    fn the_extensions_filters_and_sort_are_kept_in_views_and_pruned_when_they_are_gone() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        let mut state = UiState::default();
        state.toggle_smart_group("ext:cap.plan");
        state.set_ext_filter("ext:cap.handheld", Some("verified"));
        state.set_ext_filter("ext:cap.coop", Some("true"));
        state.ext_sort = Some("ext:cap.hours".into());
        assert_eq!(state.active_filters(), 3, "the collection and the two filters");
        state.saved_views = vec![SavedView::new("Handheld", state.view_filters())];
        state.save(&paths).unwrap();
        let loaded = UiState::load(&paths);
        assert_eq!(loaded, state);
        assert!(loaded.shows_view(&loaded.saved_views[0].filters));
        let on_disk = json_store::read_value(&paths.ui_state()).unwrap();
        assert_eq!(on_disk["smartGroups"], json!(["ext:cap.plan"]));
        assert_eq!(on_disk["extFilters"], json!({ "ext:cap.coop": "true", "ext:cap.handheld": "verified" }));
        assert_eq!(on_disk["extSort"], "ext:cap.hours");

        // The extension is gone: what named it goes, on screen and in the views.
        assert!(state.prune_ext(|id, _| !id.starts_with("ext:cap."), |id| !id.starts_with("ext:cap.")));
        assert!(state.ext_filters.is_empty() && state.ext_sort.is_none());
        assert!(state.saved_views[0].filters.ext_filters.is_empty() && state.saved_views[0].filters.ext_sort.is_none());
        assert!(!state.prune_ext(|_, _| false, |_| false), "nothing more to drop");
        state.save(&paths).unwrap();
        let on_disk = json_store::read_value(&paths.ui_state()).unwrap();
        assert!(on_disk.get("extFilters").is_none() && on_disk.get("extSort").is_none(), "absent again once none is on");

        state.set_ext_filter("ext:cap.coop", Some("true"));
        state.clear_filters();
        assert!(state.ext_filters.is_empty(), "Reset clears them with the other filters");
    }

    #[test]
    fn as_listed_gives_back_the_sort_it_took_the_place_of() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        let mut state = UiState::default();
        state.set_ext_sort(Some("ext:cap.hours"));
        state.sort_as_listed();
        state.sort_as_listed();
        assert_eq!(state.ext_sort.as_deref(), Some(EXT_SORT_LISTED));
        assert_eq!(state.ext_sort_before_listed.as_deref(), Some("ext:cap.hours"), "as listed again keeps it");
        state.save(&paths).unwrap();
        let mut loaded = UiState::load(&paths);
        assert_eq!(loaded, state, "kept across restarts");
        loaded.end_sort_as_listed();
        assert_eq!((loaded.ext_sort.as_deref(), loaded.ext_sort_before_listed.as_deref()), (Some("ext:cap.hours"), None));
        loaded.save(&paths).unwrap();
        assert!(json_store::read_value(&paths.ui_state()).unwrap().get("extSortBeforeListed").is_none(), "absent again");

        let mut state = UiState::default();
        state.sort_as_listed();
        state.end_sort_as_listed();
        assert!(state.ext_sort.is_none(), "the built-in sort is back");

        state.set_ext_sort(Some("ext:cap.hours"));
        state.sort_as_listed();
        state.set_ext_sort(Some("ext:cap.other"));
        assert!(state.ext_sort_before_listed.is_none(), "another sort picked forgets it");
        state.sort_as_listed();
        state.apply_view(&ViewFilters::default());
        assert!(state.ext_sort_before_listed.is_none(), "so does a view");

        state.set_ext_sort(Some("ext:cap.hours"));
        state.sort_as_listed();
        assert!(state.prune_ext(|_, _| true, |id| !id.starts_with("ext:cap.")), "its extension is gone");
        assert_eq!((state.ext_sort.as_deref(), state.ext_sort_before_listed.as_deref()), (Some(EXT_SORT_LISTED), None));
    }

    #[test]
    fn console_start_options_are_mirrored_and_never_written_back_by_save() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        assert_eq!(UiState::load(&paths).console_open_in, OpenIn::Last);
        assert_eq!(UiState::load(&paths).console_auto, AutoConsole::Off);
        assert!(UiState::load(&paths).console_fullscreen);
        set_console_open_in(&paths, OpenIn::Console).unwrap();
        set_console_auto(&paths, AutoConsole::Ask).unwrap();
        set_console_fullscreen(&paths, false).unwrap();
        assert_eq!(UiState::load(&paths).console_button, ConsoleButton::Off);
        set_console_button(&paths, ConsoleButton::Bumpers).unwrap();
        assert_eq!(UiState::load(&paths).controller, ControllerPrefs::default());
        let east = ControllerPrefs { glyphs: Glyphs::PlayStation, confirm: ConfirmButton::East, desktop: false };
        set_controller(&paths, east).unwrap();
        let stale = UiState::default();
        let loaded = UiState::load(&paths);
        assert_eq!((loaded.console_open_in, loaded.console_auto), (OpenIn::Console, AutoConsole::Ask));
        assert!(!loaded.console_fullscreen);
        assert_eq!(loaded.console_button, ConsoleButton::Bumpers);
        assert_eq!(loaded.controller, east);
        stale.save(&paths).unwrap();
        assert_eq!(UiState::load(&paths).console_open_in, OpenIn::Console);
        set_console_open_in(&paths, OpenIn::Last).unwrap();
        set_console_auto(&paths, AutoConsole::Off).unwrap();
        set_console_fullscreen(&paths, true).unwrap();
        set_console_button(&paths, ConsoleButton::Off).unwrap();
        set_controller(&paths, ControllerPrefs::default()).unwrap();
        let on_disk = json_store::read_value(&paths.ui_state()).unwrap();
        assert!(on_disk.get(CONSOLE_OPEN_IN).is_none() && on_disk.get(CONSOLE_AUTO).is_none());
        assert!(on_disk.get(CONSOLE_FULLSCREEN).is_none() && on_disk.get(CONSOLE_BUTTON).is_none());
        assert!(on_disk.get(CONTROLLER).is_none());
    }

    #[test]
    fn presets_from_before_game_modes_load_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        std::fs::create_dir_all(&paths.config).unwrap();
        let facets = json!({
            "series": [], "developer": ["Valve"], "publisher": [], "genre": ["Puzzle", "Shooter"],
            "platform": [], "store": ["Steam"], "theme": ["Sci-fi"], "feature": ["Co-op"]
        });
        let old = json!({
            "installFilter": "installed",
            "facetFilters": facets,
            "sort": "playtime",
            "groupBy": "genre",
            "savedViews": [{ "name": "Valve", "installFilter": "all", "facetFilters": facets, "sort": "title", "groupBy": "developer", "showHidden": false }],
        });
        std::fs::write(paths.ui_state(), serde_json::to_string(&old).unwrap()).unwrap();

        let state = UiState::load(&paths);
        assert_eq!(state.facet_filters.developer, ["Valve"]);
        assert_eq!(state.facet_filters.genre, ["Puzzle", "Shooter"]);
        assert_eq!(state.facet_filters.feature, ["Co-op"]);
        assert!(state.facet_filters.game_mode.is_empty());
        assert!(state.unknown_facets.is_empty(), "no old kind is mistaken for an unknown one");
        assert_eq!(state.group_by, GroupBy::Genre);
        let view = &state.saved_views[0];
        assert_eq!(view.filters.facet_filters, state.facet_filters);
        assert_eq!(view.filters.group_by, Some(GroupBy::Developer));
        assert!(view.extra.is_empty());

        state.save(&paths).unwrap();
        let on_disk = json_store::read_value(&paths.ui_state()).unwrap();
        for (kind, values) in facets.as_object().unwrap() {
            assert_eq!(&on_disk["facetFilters"][kind], values, "{kind}");
            assert_eq!(&on_disk["savedViews"][0]["facetFilters"][kind], values, "{kind}");
        }
        assert_eq!(on_disk["facetFilters"]["gameMode"], json!([]));
        assert_eq!(on_disk["groupBy"], "genre");
        assert_eq!(on_disk["savedViews"][0]["groupBy"], "developer");
        assert_eq!(UiState::load(&paths), state);
    }

    #[test]
    fn supported_language_ids_round_trip_in_current_and_saved_views() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        std::fs::create_dir_all(&paths.config).unwrap();
        let old = json!({
            "facetFilters": { "genre": ["RPG"], "custom": ["mode:favourite"] },
            "savedViews": [{ "name": "Before languages", "facetFilters": { "genre": ["RPG"] } }],
        });
        std::fs::write(paths.ui_state(), serde_json::to_string(&old).unwrap()).unwrap();
        let mut state = UiState::load(&paths);
        assert!(state.facet_filters.language.is_empty());
        assert!(state.saved_views[0].filters.facet_filters.language.is_empty());
        assert_eq!(state.facet_filters.custom, ["mode:favourite"]);
        state.toggle_facet(FacetKind::Language, "japanese");
        state.toggle_facet(FacetKind::Language, "tchinese");
        state.saved_views.push(SavedView::new("With languages", state.view_filters()));
        state.save(&paths).unwrap();
        let loaded = UiState::load(&paths);
        assert_eq!(loaded.facet_filters.language, ["japanese", "tchinese"]);
        assert_eq!(loaded.facet_filters.custom, ["mode:favourite"]);
        assert!(loaded.saved_views[0].filters.facet_filters.language.is_empty());
        assert_eq!(loaded.saved_views[1].filters.facet_filters.language, ["japanese", "tchinese"]);
        assert_eq!(json_store::read_value(&paths.ui_state()).unwrap()["facetFilters"]["language"], json!(["japanese", "tchinese"]));
        assert_eq!(loaded, state);
    }

    #[test]
    fn the_last_pinned_tab_stays_unpinned() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        let mut state = UiState::default();
        assert!(state.toggle_pinned_tab("downloads"));
        state.save(&paths).unwrap();
        let mut state = UiState::load(&paths);
        assert_eq!(state.pinned_tabs, ["downloads"]);
        assert!(!state.toggle_pinned_tab("downloads"));
        state.save(&paths).unwrap();
        assert_eq!(UiState::load(&paths), state);
    }

    #[test]
    fn unknown_facet_kinds_and_view_keys_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        std::fs::create_dir_all(&paths.config).unwrap();
        let newer = json!({
            "facetFilters": { "gameMode": ["Co-operative"], "perspective": ["First person"] },
            "savedViews": [{
                "name": "Future",
                "facetFilters": { "genre": ["RPG"], "perspective": ["Isometric"] },
                "thenSortBy": "rating",
            }],
        });
        std::fs::write(paths.ui_state(), serde_json::to_string(&newer).unwrap()).unwrap();

        let mut state = UiState::load(&paths);
        assert_eq!(state.facet_filters.game_mode, ["Co-operative"]);
        state.toggle_facet(FacetKind::GameMode, "Split screen");
        state.saved_views[0].name = "Renamed".into();
        state.save(&paths).unwrap();

        let on_disk = json_store::read_value(&paths.ui_state()).unwrap();
        assert_eq!(on_disk["facetFilters"]["perspective"], json!(["First person"]));
        assert_eq!(on_disk["facetFilters"]["gameMode"], json!(["Co-operative", "Split screen"]));
        let view = &on_disk["savedViews"][0];
        assert_eq!(view["name"], "Renamed");
        assert_eq!(view["facetFilters"]["perspective"], json!(["Isometric"]));
        assert_eq!(view["facetFilters"]["genre"], json!(["RPG"]));
        assert_eq!(view["thenSortBy"], "rating");
    }

    #[test]
    fn grid_policy_and_ext_slots_round_trip_and_stay_absent_when_default() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        let default = UiState::default();
        default.save(&paths).unwrap();
        let on_disk = json_store::read_value(&paths.ui_state()).unwrap();
        for key in [GRID_COLUMNS_KEY, GRID_GAP_KEY, GRID_ALIGN_KEY, GRID_ART_KEY, GRID_DRAWER_MODE_KEY, EXT_SLOTS_KEY] {
            assert!(on_disk.get(key).is_none(), "{key} must be omitted when default");
        }
        assert_eq!(default.grid_policy(), GridPolicy::default());

        assert_eq!(UiState::from_value(&json!({ "gridColumns": 1 })).grid_columns, Some(2));
        assert_eq!(UiState::from_value(&json!({ "gridColumns": 99 })).grid_columns, Some(16));
        assert_eq!(UiState::from_value(&json!({ "gridColumns": "six" })).grid_columns, None);
        assert_eq!(UiState::from_value(&json!({ "gridGap": "huge", "gridDrawerMode": "slide" })).grid_policy(), GridPolicy::default());
        let policy: GridPolicy = serde_json::from_str(r#"{"columns":1,"gap":"tight","drawer":"overlay"}"#).unwrap();
        assert_eq!(policy, GridPolicy { columns: Some(2), gap: GridGap::Tight, drawer: DrawerMode::Overlay });
        let policy_hi: GridPolicy = serde_json::from_str(r#"{"columns":40}"#).unwrap();
        assert_eq!(policy_hi, GridPolicy { columns: Some(16), gap: GridGap::Normal, drawer: DrawerMode::Reflow });
        assert_eq!(serde_json::to_string(&GridPolicy::default()).unwrap(), "{}");

        let mut state = UiState {
            grid_columns: Some(6),
            grid_gap: GridGap::Loose,
            grid_align: GridAlign::Centre,
            grid_art: GridArt::Screen,
            grid_drawer_mode: Some(DrawerMode::Overlay),
            ext_slots: BTreeMap::from([(
                "focus_panels".into(),
                ExtSlotPrefs { order: vec!["ext:aniki.stats".into(), "ext:hltb.extra".into()], hidden: vec!["ext:noise.card".into()] },
            )]),
            ..Default::default()
        };
        state.save(&paths).unwrap();
        let loaded = UiState::load(&paths);
        assert_eq!(loaded, state);
        assert_eq!(loaded.grid_policy(), GridPolicy { columns: Some(6), gap: GridGap::Loose, drawer: DrawerMode::Overlay });

        state.grid_columns = None;
        state.grid_gap = GridGap::Normal;
        state.grid_align = GridAlign::Start;
        state.grid_art = GridArt::Auto;
        state.grid_drawer_mode = None;
        state.ext_slots.clear();
        state.save(&paths).unwrap();
        let on_disk = json_store::read_value(&paths.ui_state()).unwrap();
        for key in [GRID_COLUMNS_KEY, GRID_GAP_KEY, GRID_ALIGN_KEY, GRID_ART_KEY, GRID_DRAWER_MODE_KEY, EXT_SLOTS_KEY] {
            assert!(on_disk.get(key).is_none(), "{key} removed when reset to default");
        }
    }

    #[test]
    fn explicit_push_survives_reload_until_reset() {
        let dir = tempfile::tempdir().unwrap();
        let paths = app_paths(dir.path());
        let mut state = UiState::from_value(&json!({"gridDrawerMode": "unknown"}));
        assert_eq!(state.grid_drawer_mode, None);
        for mode in DrawerMode::ALL {
            state.grid_drawer_mode = Some(mode);
            state.save(&paths).unwrap();
            assert_eq!(UiState::load(&paths).grid_drawer_mode, Some(mode));
        }
        state.grid_drawer_mode = None;
        state.save(&paths).unwrap();
        assert_eq!(UiState::load(&paths).grid_drawer_mode, None);
    }

    #[test]
    fn every_drawer_mode_reads_back_by_its_name() {
        for mode in DrawerMode::ALL {
            assert_eq!(DrawerMode::parse(mode.as_str()), Some(mode));
        }
        let policy: GridPolicy = serde_json::from_str(r#"{"drawer":"bar"}"#).unwrap();
        assert_eq!(policy.drawer, DrawerMode::Bar);
    }
}
