//! What the palette can find: pages, actions (global, Collection view,
//! page commands, the selected game's) and games. Entries are built once
//! when the palette opens (titles folded for matching); a keystroke only
//! ranks them (see [`super::view`]).

use gpui_kit::SharedString;
use heronite_data::categories::{Categories, UNCATEGORIZED};
use heronite_data::collection::{contains_name, FacetOption, FacetOptions, FACET_KINDS};
use heronite_data::ui_state::UiState;
use heronite_data::{FacetKind, GroupBy, InstallFilter, SortMode};
use heronite_i18n::{tr, trn};

use super::matching::{fold, Haystack};
use super::random::RandomScope;
use crate::collection::game_actions::{GameAction, GameActionItem};
use crate::collection::view_filters::{category_label, Only};
use crate::icons::Icon;
use crate::pages::commands::PageCommand;
use crate::pages::settings::Section;
use crate::pages::Page;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Page,
    Action,
    Game,
}

/// What choosing an entry does (the Collection runs it, see `palette/mod.rs`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Act {
    Go(Page),
    /// Settings, opened on this section.
    Section(Section),
    AddGame,
    /// "Add games from a folder".
    ScanFolder,
    /// Install a game from an install script file.
    InstallScript,
    Refresh,
    ScanRoms,
    EpicUpdates,
    OpenLogs,
    /// Console mode (controller, TV layout).
    Console,
    /// Statistics, Year in review of this year.
    YearReview,
    /// "Getting started".
    Onboarding,
    /// The keyboard shortcuts (`?`).
    Shortcuts,
    ManageStatuses,
    /// The library fields manager (genres, companies...).
    ManageFields,
    /// "Update metadata" (the selection's games, else the games on screen).
    UpdateMetadata,
    /// "Review matches" on every game waiting for review.
    ReviewMatches,
    /// "Get more sources": the gallery of extensions.
    GetMoreSources,
    /// "Get more themes": the gallery of community desktop themes.
    GetMoreThemes,
    Quit,
    /// Sort, filters and grouping of the Collection list.
    View(ViewCmd),
    /// A command of a page (`pages/commands.rs`).
    PageCmd {
        page: Page,
        id: String,
        navigate: bool,
    },
    SelectGame(String),
    /// Picks a game at random among these and lists it (`random.rs`).
    Random(RandomScope),
    /// An action of the game under the key (`game_actions.rs`).
    Game(String, GameAction),
    /// Lists every action of the game (the palette's second level).
    GameActions(String),
    /// A command contributed by an installed general extension (`palette.commands`).
    ExtCommand {
        ext_id: String,
        command: String,
    },
}

impl Act {
    /// The game it is about (a game or one of its actions).
    pub(crate) fn game(&self) -> Option<&str> {
        match self {
            Act::SelectGame(k) | Act::Game(k, _) | Act::GameActions(k) => Some(k),
            _ => None,
        }
    }
}

/// The Collection's View menu, as commands.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ViewCmd {
    Sort(SortMode),
    Show(InstallFilter),
    Group(GroupBy),
    /// Focus (list + details) or the grid.
    GridView,
    /// The Focus list as rows or as covers (in the grid, Focus with it).
    FocusList,
    ShowHidden,
    ClearFilters,
    /// Selects (or, when it is the active one, clears) a facet value.
    Facet(FacetKind, String),
    /// Selects or clears a system of emulated games.
    System(String),
    /// Selects or clears an emulator of emulated games.
    Emulator(String),
    SortDirection,
    /// Turns one "Only" switch on or off.
    Only(Only, bool),
    /// Selects or clears a category of the filter.
    Category(String),
    /// Selects or clears a smart category (its id) of the filter.
    SmartCategory(String),
    ManageCategories,
    NewSmartCategory,
}

/// What the preview pane shows of a game, besides [`GameBits`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GameCard {
    pub title: SharedString,
    /// The store or source ("Steam", "GOG").
    pub source: SharedString,
    /// "84h", or "Not Played".
    pub playtime: SharedString,
    /// "3 days ago"; `None` = never played.
    pub last_played: Option<SharedString>,
    /// The status shown (its name) and its slug (its colour).
    pub status: Option<(SharedString, String)>,
}

/// What a game entry can do besides being selected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GameBits {
    pub key: String,
    pub installed: bool,
    pub has_folder: bool,
    /// Running now (its main action is Stop).
    pub playing: bool,
    pub favourite: bool,
    pub hidden: bool,
    /// ISO timestamp (sorts as text); `None` = never played.
    pub last_played: Option<String>,
    /// It has a store page (`details_url`): the quick launcher offers it.
    pub store_page: bool,
    /// Its status (`CompletionStatus::id`), which the quick launcher's
    /// status choices leave out.
    pub status_id: String,
    /// The preview pane's facts (`None` in tests).
    pub card: Option<std::rc::Rc<GameCard>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub kind: Kind,
    pub act: Act,
    /// Stable id, kept in the palette's history.
    pub id: SharedString,
    pub title: SharedString,
    pub subtitle: SharedString,
    pub icon: Icon,
    pub shortcut: Option<&'static str>,
    /// Only listed when something is typed or the Pages filter is on
    /// (the Settings sections).
    pub secondary: bool,
    /// Never listed without a query (the facet values: there can be
    /// hundreds).
    pub search_only: bool,
    /// Why it cannot run now (listed dimmed with this text).
    pub disabled: Option<SharedString>,
    /// An action of the game selected in the Collection.
    pub context: bool,
    pub game: Option<GameBits>,
    // Folded search texts.
    pub f_title: String,
    pub f_alt: String,
    pub f_keywords: String,
}

impl Entry {
    pub(super) fn haystack(&self) -> Haystack<'_> {
        Haystack { title: &self.f_title, alt: &self.f_alt, keywords: &self.f_keywords }
    }

    pub(super) fn new(kind: Kind, act: Act, id: impl Into<SharedString>, title: &str, subtitle: &str, icon: Icon, keywords: &str) -> Entry {
        Entry {
            kind,
            act,
            id: id.into(),
            title: title.to_string().into(),
            subtitle: subtitle.to_string().into(),
            icon,
            shortcut: None,
            secondary: false,
            search_only: false,
            disabled: None,
            context: false,
            game: None,
            f_title: fold(title),
            f_alt: String::new(),
            f_keywords: fold(keywords),
        }
    }

    fn shortcut(mut self, s: &'static str) -> Entry {
        self.shortcut = Some(s);
        self
    }

    pub(super) fn disable(&mut self, reason: impl Into<SharedString>) {
        self.disabled = Some(reason.into());
    }

    /// The game this entry is about (a game or one of its actions).
    pub(crate) fn game_key(&self) -> Option<&str> {
        self.act.game()
    }
}

/// Settings sections the palette opens directly: (section, one-line help).
fn section_help(s: Section) -> &'static str {
    match s {
        Section::General if !heronite_platform::supported(heronite_platform::Feature::Wine) => tr!("Folders, tray and shortcuts"),
        Section::General => tr!("Folders, tray, Wine and Proton lookup"),
        Section::Appearance => tr!("Page background, blur, covers"),
        Section::QuickLauncher => tr!("Shortcut that opens the launcher from anywhere"),
        Section::ConsoleMode => tr!("Themes, tabs, covers and controls of the TV mode"),
        Section::Advanced => tr!("Folders, cache, copy settings"),
        Section::GameDefaults => tr!("Values new games start with"),
        Section::Downloads => tr!("Store downloads and updates"),
        Section::Library => tr!("Hidden games, favourites, recent games"),
        Section::Launchers if cfg!(windows) => tr!("Bring in games from Heroic and Playnite"),
        Section::Launchers => tr!("Bring in games from Heroic, Lutris, Bottles and Faugus"),
        Section::Integrations => tr!("Sunshine or Apollo, so Moonlight can start your games"),
        Section::Storage if !heronite_platform::supported(heronite_platform::Feature::Wine) => {
            tr!("Disk space of games, store tools, caches")
        }
        Section::Storage => tr!("Disk space of games, prefixes, Proton, caches"),
        Section::Mods => tr!("Nexus Mods account, mod links, applying mods"),
        Section::Controls => tr!("What every controller button does, and changing them"),
        Section::Overlay => crate::overlay::labels::palette_help(),
        Section::Replay => tr!("Last seconds of a game, saved with Guide + X"),
        Section::Metadata => tr!("Sources of details and pictures, their order and keys"),
        Section::Extensions => tr!("Installed extensions, permissions and settings"),
        Section::Achievements => tr!("RetroAchievements account, Steam key, notifications"),
        Section::Screenshots => tr!("Folder, capture shortcut, preview cache"),
        Section::Saves => tr!("Ludusavi save backups and restoring them"),
        Section::Backups => tr!("Scheduled copy of the data folder"),
        Section::Cloud => tr!("Sync, backups, saves and screenshots in your account"),
        Section::Logs => tr!("Logs of this app and your games"),
        Section::About => tr!("Version, data folders, system"),
    }
}

/// English page names, so a page's commands are found by either language.
fn page_name_en(p: Page) -> &'static str {
    match p {
        Page::Collection => "collection",
        Page::Downloads => "downloads",
        Page::WineManager => "wine manager",
        Page::Epic => "epic games",
        Page::Gog => "gog",
        Page::Amazon => "amazon games",
        Page::Itch => "itch.io",
        Page::Steam => "steam",
        Page::Xbox => "xbox microsoft store",
        Page::Offers => "offers free games",
        Page::BattleNet => "battle.net",
        Page::Ea => "ea app",
        Page::Ubisoft => "ubisoft connect",
        Page::Rockstar => "rockstar games",
        Page::Emulators => "emulators",
        Page::Statistics => "statistics",
        Page::Settings => "settings",
        Page::Ext(_) => "extension",
    }
}

/// Pages and global actions: the same list on every open.
pub(super) fn static_entries() -> Vec<Entry> {
    let mut v = Vec::new();
    let page = |p: Page, sub: &str, shortcut: &'static str, kw: &str| {
        let e = Entry::new(Kind::Page, Act::Go(p), format!("go:{p:?}"), p.title(), sub, p.icon(), &format!("{} {kw}", page_name_en(p)));
        if shortcut.is_empty() {
            e
        } else {
            e.shortcut(shortcut)
        }
    };
    v.push(page(Page::Collection, tr!("Your games"), "Ctrl 1", "library home games list biblioteca inicio jogos lista"));
    v.push(page(
        Page::Downloads,
        tr!("Installs and updates of every store"),
        "Ctrl 2",
        "queue install update epic gog amazon fila instalar atualizar baixar",
    ));
    v.push(page(
        Page::WineManager,
        tr!("Download and manage Proton / Wine"),
        "Ctrl 3",
        "proton wine runner compatibility executor compatibilidade",
    ));
    v.push(page(Page::Epic, tr!("Account and library"), "Ctrl 4", "epic games store account login legendary loja conta entrar biblioteca"));
    v.push(page(Page::Gog, tr!("Account and library"), "", "gog galaxy store account login gogdl loja conta entrar biblioteca"));
    v.push(page(Page::Amazon, tr!("Account and library"), "", "amazon prime gaming store account login nile loja conta entrar biblioteca"));
    v.push(page(
        Page::Itch,
        tr!("Account and library"),
        "",
        "itch itchio indie store account login butler api key loja conta entrar biblioteca",
    ));
    v.push(page(Page::Steam, tr!("Your Steam library"), "", "steam valve store library import loja biblioteca importar"));
    v.push(page(Page::Xbox, tr!("Microsoft Store and PC Game Pass games"), "", "xbox microsoft store game pass gamepass loja jogos"));
    v.push(page(
        Page::Offers,
        tr!("Free games to claim"),
        "",
        "offers free games claim deals epic steam gog itch ofertas gratis promocoes angebot loja jogos tienda juegos",
    ));
    // On Windows the clients run as they are.
    let native = cfg!(windows);
    let blizzard = if native { tr!("Blizzard games") } else { tr!("Blizzard games, under Wine") };
    let ea = if native { tr!("EA games") } else { tr!("EA games, under Wine") };
    let ubisoft = if native { tr!("Ubisoft games") } else { tr!("Ubisoft games, under Wine") };
    let rockstar = if native { tr!("Rockstar games") } else { tr!("Rockstar games, under Wine") };
    v.push(page(Page::BattleNet, blizzard, "", "battle.net battlenet blizzard wow overwatch diablo loja"));
    v.push(page(Page::Ea, ea, "", "ea app origin electronic arts loja"));
    v.push(page(Page::Ubisoft, ubisoft, "", "ubisoft connect uplay loja"));
    v.push(page(Page::Rockstar, rockstar, "", "rockstar social club gta red dead loja"));
    v.push(page(Page::Emulators, tr!("Emulators and ROM folders"), "Ctrl 5", "emulator rom retro console emulador emuladores"));
    v.push(page(
        Page::Statistics,
        tr!("Play time and habits"),
        "Ctrl 6",
        "stats playtime hours activity chart most played estatisticas tempo de jogo horas atividade grafico mais jogados",
    ));
    v.push(page(Page::Settings, tr!("Global settings"), "Ctrl ,", "preferences options config preferencias opcoes configuracoes ajustes"));
    v.retain(|e| !matches!(e.act, Act::Go(p) if !p.available()));
    for s in Section::ALL.into_iter().filter(|s| s.available()) {
        let mut e = Entry::new(
            Kind::Page,
            Act::Section(s),
            format!("section:{s:?}"),
            &tr!("Settings \u{203a} {section}", section = s.label()),
            section_help(s),
            Page::Settings.icon(),
            &format!("preferences options config preferencias opcoes configuracoes {}", s.keywords()),
        );
        e.secondary = true;
        v.push(e);
    }
    let action = |a: Act, id: &str, title: &str, sub: &str, icon: Icon, kw: &str| {
        Entry::new(Kind::Action, a, format!("act:{id}"), title, sub, icon, kw)
    };
    v.push(
        action(
            Act::AddGame,
            "add-game",
            tr!("Add game\u{2026}"),
            tr!("Sideload a program, browser game or ROM"),
            Icon::Add,
            "new sideload import novo adicionar manual importar",
        )
        .shortcut("Ctrl N"),
    );
    v.push(action(
        Act::ScanFolder,
        "scan-folder",
        tr!("Add games from a folder\u{2026}"),
        tr!("Find the games in a folder and add them at once"),
        Icon::FolderOpen,
        "scan folder import many bulk escanear pasta importar varios jogos",
    ));
    // Install scripts set games up in a Wine prefix: where Wine is (as Add game does).
    if heronite_platform::supported(heronite_platform::Feature::Wine) {
        v.push(action(
            Act::InstallScript,
            "install-script",
            tr!("Install from script\u{2026}"),
            tr!("Install a game from a YAML install script"),
            Icon::Description,
            "yaml yml script installer instalar roteiro wine setup",
        ));
    }
    v.push(
        action(
            Act::Refresh,
            "refresh",
            tr!("Refresh library and scan ROMs"),
            tr!("Reload the library and import new ROMs"),
            Icon::Refresh,
            "reload update rescan recarregar atualizar escanear",
        )
        .shortcut("F5"),
    );
    v.push(action(
        Act::ScanRoms,
        "scan-roms",
        tr!("Scan ROMs\u{2026}"),
        tr!("Add games from a ROM folder"),
        Icon::FolderOpen,
        "emulation import folder emulacao importar pasta escanear",
    ));
    v.push(action(
        Act::EpicUpdates,
        "epic-updates",
        tr!("Check for Epic updates"),
        tr!("Refresh the Epic library and look for updates"),
        Icon::Update,
        "epic games legendary upgrade atualizacoes verificar",
    ));
    v.push(action(
        Act::OpenLogs,
        "logs",
        tr!("Open logs folder"),
        tr!("App, runner and game logs"),
        Icon::Description,
        "log folder directory debug pasta registros depurar",
    ));
    v.push(action(
        Act::YearReview,
        "year-review",
        tr!("Year in review"),
        tr!("Your year in games, as stories"),
        Icon::BarChart,
        "wrapped recap retrospective statistics stats year summary retrospectiva resumo ano estatisticas",
    ));
    v.push(action(
        Act::Onboarding,
        "onboarding",
        tr!("Getting started"),
        tr!("What Heronite does, step by step"),
        Icon::Lightbulb,
        "onboarding tour tips help checklist welcome first steps primeiros passos ajuda dicas boas-vindas",
    ));
    v.push(action(
        Act::Shortcuts,
        "shortcuts",
        tr!("Keyboard shortcuts"),
        tr!("Every shortcut, and where it works (?)"),
        Icon::Terminal,
        "keyboard shortcuts keys hotkeys help atalhos teclado teclas ajuda",
    ));
    v.push(action(
        Act::ManageStatuses,
        "statuses",
        tr!("Manage statuses\u{2026}"),
        tr!("Add, rename and order the statuses"),
        Icon::Flag,
        "status playing beaten completed custom jogando zerado completo personalizado renomear",
    ));
    v.push(action(
        Act::ManageFields,
        "fields",
        tr!("Library fields…"),
        tr!("Merge, rename or remove genres, companies and more"),
        Icon::CallMerge,
        "fields names duplicates merge rename genres companies developers publishers series themes features platforms clean campos nomes duplicados mesclar renomear generos empresas plataformas limpar",
    ));
    v.push(action(
        Act::UpdateMetadata,
        "update-metadata",
        tr!("Update metadata\u{2026}"),
        tr!("Fill or refresh the details and pictures of many games"),
        Icon::CloudDownload,
        "metadata details covers pictures bulk download fill refresh igdb steamgriddb metadados detalhes capas baixar atualizar",
    ));
    v.push(action(
        Act::ReviewMatches,
        "review-matches",
        tr!("Review matches"),
        tr!("Say which game it is where the sources were not sure"),
        Icon::TravelExplore,
        "review matches match fix queue unsure attention metadata revisar correspondencias jogo fila metadados",
    ));
    v.push(action(
        Act::GetMoreSources,
        "get-more-sources",
        tr!("Get more sources"),
        tr!("Install metadata sources made by the community"),
        Icon::Add,
        "extensions sources metadata gallery install community plugins add extensoes fontes metadados galeria instalar comunidade",
    ));
    v.push(action(
        Act::GetMoreThemes,
        "get-more-themes",
        tr!("Get more themes"),
        tr!("Install desktop themes made by the community"),
        Icon::Palette,
        "themes appearance skin layout gallery install community custom temas aparencia visual galeria instalar comunidade",
    ));
    v.push(action(
        Act::Console,
        "console",
        tr!("Console mode"),
        tr!("Controller-first TV layout"),
        Icon::Tv,
        "controller gamepad tv big picture couch controle sala modo console",
    ));
    v.push(action(Act::Quit, "quit", tr!("Quit"), tr!("Close Heronite"), Icon::Logout, "exit close sair fechar encerrar"));
    v
}

fn facet_label(k: FacetKind) -> &'static str {
    match k {
        FacetKind::Series => tr!("Series"),
        FacetKind::Developer => tr!("Developer"),
        FacetKind::Publisher => tr!("Publisher"),
        FacetKind::Genre => tr!("Genre"),
        FacetKind::Platform => tr!("Platform"),
        FacetKind::Store => tr!("Store"),
        FacetKind::Theme => tr!("Theme"),
        FacetKind::Feature => tr!("Feature"),
        FacetKind::GameMode => tr!("Game mode"),
        FacetKind::Tag => tr!("Steam tag"),
    }
}

/// What the facet filters are also found by, in both languages.
fn facet_keywords(k: FacetKind) -> &'static str {
    match k {
        FacetKind::Series => "series serie",
        FacetKind::Developer => "developer desenvolvedora desenvolvedor",
        FacetKind::Publisher => "publisher publicadora editora",
        FacetKind::Genre => "genre genero",
        FacetKind::Platform => "platform plataforma",
        FacetKind::Store => "store source manual loja origem manualmente",
        FacetKind::Theme => "theme tema",
        FacetKind::Feature => "feature mode recurso modo",
        FacetKind::GameMode => "game mode modes co-op coop multiplayer split screen modo jogo multijogador cooperativo",
        FacetKind::Tag => "steam tag tags user tags popular etiqueta etiquetas marcador marcadores schlagwort",
    }
}

/// The Collection's View menu (sort, show, grouping, hidden games, facet
/// filters, categories of both kinds) as commands, for the state in `ui`.
/// `smart`: the smart categories, `(id, name)`.
pub(super) fn view_entries(ui: &UiState, facets: &FacetOptions, categories: &Categories, smart: &[(String, String)]) -> Vec<Entry> {
    let mut v = Vec::new();
    let cmd = |c: ViewCmd, id: String, title: &str, sub: &str, icon: Icon, kw: &str| {
        Entry::new(Kind::Action, Act::View(c), id, title, sub, icon, kw)
    };
    for (mode, id, title) in [
        (SortMode::Title, "title", tr!("Sort by title")),
        (SortMode::LastPlayed, "last-played", tr!("Sort by last played")),
        (SortMode::Playtime, "playtime", tr!("Sort by playtime")),
        (SortMode::DateAdded, "date-added", tr!("Sort by date added")),
        (SortMode::TimesPlayed, "times-played", tr!("Sort by times played")),
        (SortMode::InstallSize, "install-size", tr!("Sort by install size")),
        (SortMode::ReleaseDate, "release-date", tr!("Sort by release date")),
        (SortMode::Rating, "rating", tr!("Sort by your rating")),
        (SortMode::CriticScore, "critic-score", tr!("Sort by critic score")),
    ] {
        let mut e = cmd(
            ViewCmd::Sort(mode),
            format!("view:sort:{id}"),
            title,
            tr!("Order of the Collection list"),
            Icon::Tune,
            "order view list sort ordenar visualizacao lista",
        );
        if ui.sort == mode {
            e.disable(tr!("Current order"));
        }
        v.push(e);
    }
    v.push(cmd(
        ViewCmd::SortDirection,
        "view:sort:direction".into(),
        if ui.sort_descending { tr!("Sort ascending") } else { tr!("Sort descending") },
        tr!("Order of the Collection list"),
        if ui.sort_descending { Icon::ArrowUpward } else { Icon::ArrowDownward },
        "order reverse direction ascending descending ordem inverter crescente decrescente",
    ));
    for (only, on_title, off_title, kw) in [
        (
            Only::Favourites,
            tr!("Show favourites only"),
            tr!("Stop showing favourites only"),
            "favourite favorite star favoritos estrela somente apenas",
        ),
        (
            Only::Updates,
            tr!("Show games with an update only"),
            tr!("Stop showing games with an update only"),
            "update updates pending atualizacao atualizacoes somente apenas",
        ),
        (
            Only::Offline,
            tr!("Show games that run offline only"),
            tr!("Stop showing games that run offline only"),
            "offline internet connection sem conexao somente apenas",
        ),
    ] {
        let on = match only {
            Only::Favourites => ui.only.favourites,
            Only::Updates => ui.only.updates,
            Only::Offline => ui.only.offline,
        };
        v.push(cmd(
            ViewCmd::Only(only, !on),
            format!("view:only:{only:?}"),
            if on { off_title } else { on_title },
            tr!("Collection list"),
            Icon::Tune,
            &format!("filter view filtro visualizacao {kw}"),
        ));
    }
    if !categories.is_empty() {
        for name in categories.names().map(str::to_owned).chain([UNCATEGORIZED.to_owned()]) {
            let label = category_label(&name);
            let title = if ui.categories.contains(&name) {
                tr!("Remove filter Category: {value}", value = label)
            } else {
                tr!("Filter Category: {value}", value = label)
            };
            v.push(cmd(
                ViewCmd::Category(name.clone()),
                format!("view:category:{name}"),
                &title,
                tr!("Collection list"),
                Icon::Label,
                "category categories filter categoria categorias filtro",
            ));
        }
    }
    for (id, name) in smart {
        let title = if ui.smart_groups.contains(id) {
            tr!("Remove filter Category: {value}", value = name.as_str())
        } else {
            tr!("Filter Category: {value}", value = name.as_str())
        };
        v.push(cmd(
            ViewCmd::SmartCategory(id.clone()),
            format!("view:smart:{id}"),
            &title,
            tr!("Smart category"),
            Icon::AutoAwesome,
            "category categories smart rules filter categoria categorias inteligente regras filtro",
        ));
    }
    v.push(cmd(
        ViewCmd::ManageCategories,
        "view:categories".into(),
        tr!("Manage categories…"),
        tr!("Add, rename or remove categories"),
        Icon::Label,
        "category categories tags groups new categoria categorias grupos nova",
    ));
    v.push(cmd(
        ViewCmd::NewSmartCategory,
        "view:smart-new".into(),
        tr!("New smart category…"),
        tr!("Games join and leave it as they match its rules"),
        Icon::AutoAwesome,
        "category smart rules group new categoria inteligente regras grupo nova",
    ));
    for (f, id, title) in [
        (InstallFilter::All, "all", tr!("Show all games")),
        (InstallFilter::Installed, "installed", tr!("Show installed games only")),
        (InstallFilter::Uninstalled, "uninstalled", tr!("Show games not installed only")),
    ] {
        let mut e = cmd(
            ViewCmd::Show(f),
            format!("view:show:{id}"),
            title,
            tr!("Collection list"),
            Icon::Tune,
            "filter view installed filtro visualizacao instalados mostrar",
        );
        if ui.install_filter == f {
            e.disable(tr!("Shown now"));
        }
        v.push(e);
    }
    for (by, title) in [
        (GroupBy::Status, tr!("Group by status")),
        (GroupBy::Category, tr!("Group by category")),
        (GroupBy::Store, tr!("Group by store")),
        (GroupBy::Platform, tr!("Group by system")),
        (GroupBy::Emulator, tr!("Group by emulator")),
        (GroupBy::Genre, tr!("Group by genre")),
        (GroupBy::Developer, tr!("Group by developer")),
        (GroupBy::Series, tr!("Group by series")),
        (GroupBy::GameMode, tr!("Group by game mode")),
        (GroupBy::Year, tr!("Group by release year")),
        (GroupBy::Playtime, tr!("Group by playtime")),
        (GroupBy::InstallSize, tr!("Group by install size")),
        (GroupBy::Installed, tr!("Group by installation")),
        (GroupBy::None, tr!("Stop grouping")),
    ] {
        let mut e = cmd(
            ViewCmd::Group(by),
            format!("view:group:{}", by.as_str()),
            title,
            tr!("Collection list"),
            if by == GroupBy::Status { Icon::Flag } else { super::super::data::group_icon(by).unwrap_or(Icon::Tune) },
            // "platform": the system grouping's old name, still its saved key.
            match by {
                GroupBy::Platform => "view groups sections agrupar grupos secoes platform plataforma sistema",
                GroupBy::Emulator => "view groups sections agrupar grupos secoes emulador",
                GroupBy::Installed => "view groups sections agrupar grupos secoes installed not installed instalados instalacao",
                _ => "view groups sections agrupar grupos secoes",
            },
        );
        if ui.group_by == by {
            e.disable(tr!("Grouped like this now"));
        }
        v.push(e);
    }
    let (grid, grid_sub, grid_icon) = if ui.grid_view {
        (tr!("Show as list with details"), tr!("The list next to the selected game's page"), Icon::ViewSidebar)
    } else {
        (tr!("Show as grid"), tr!("Covers across the window, the game in a side panel"), Icon::GridView)
    };
    v.push(cmd(
        ViewCmd::GridView,
        "view:grid".into(),
        grid,
        grid_sub,
        grid_icon,
        "view grid layout covers focus list mode visualizacao grade capas lista modo foco",
    ));
    let (list, list_icon) =
        if ui.focus_list { (tr!("Show the list as covers"), Icon::ViewCovers) } else { (tr!("Show the list as rows"), Icon::ViewList) };
    v.push(cmd(
        ViewCmd::FocusList,
        "view:focus-list".into(),
        list,
        tr!("The list next to the selected game's page"),
        list_icon,
        "view list rows lines covers compact focus lista linhas capas compacta foco",
    ));
    let hidden = if ui.show_hidden { tr!("Stop showing hidden games") } else { tr!("Show hidden games") };
    v.push(cmd(
        ViewCmd::ShowHidden,
        "view:hidden".into(),
        hidden,
        tr!("Collection list"),
        Icon::Visibility,
        "view hidden unhide ocultos mostrar ocultar",
    ));
    let mut clear = cmd(
        ViewCmd::ClearFilters,
        "view:clear".into(),
        tr!("Clear filters"),
        tr!("Category, series, developer, publisher, genre, theme, feature, platform"),
        Icon::Close,
        "reset filters facets limpar filtros redefinir",
    );
    if !ui.facet_filters.is_active()
        && ui.categories.is_empty()
        && ui.statuses.is_empty()
        && ui.smart_groups.is_empty()
        && ui.systems.is_empty()
        && ui.emulators.is_empty()
    {
        clear.disable(tr!("No filter is active"));
    }
    v.push(clear);
    for kind in FACET_KINDS {
        let label = facet_label(kind);
        for o in facets.get(kind) {
            let on = ui.facet_filters.contains(kind, &o.value);
            let title = if on {
                tr!("Remove filter {kind}: {value}", kind = label, value = o.value)
            } else {
                tr!("Filter {kind}: {value}", kind = label, value = o.value)
            };
            let sub = trn!(o.count, "{n} game", "{n} games");
            let id = format!("view:facet:{}:{}", kind.as_str(), o.value);
            let mut e = cmd(
                ViewCmd::Facet(kind, o.value.clone()),
                id,
                &title,
                &sub,
                Icon::Tune,
                &format!("filter filtro {}", facet_keywords(kind)),
            );
            e.search_only = true;
            v.push(e);
        }
    }
    v
}

/// The View menu's System and Emulator filters as commands, found only by
/// typing like the facet values of [`view_entries`].
pub(super) fn emulated_filter_entries(ui: &UiState, systems: &[FacetOption], emulators: &[FacetOption]) -> Vec<Entry> {
    let fields: [(&str, &str, &[FacetOption], &[String], fn(String) -> ViewCmd, &str); 2] = [
        ("system", tr!("System"), systems, &ui.systems, ViewCmd::System, "system sistema console emulated emulado"),
        ("emulator", tr!("Emulator"), emulators, &ui.emulators, ViewCmd::Emulator, "emulator emulador emulated emulado"),
    ];
    let mut v = Vec::new();
    for (key, label, options, picked, make, keywords) in fields {
        for o in options {
            let title = if contains_name(picked, &o.value) {
                tr!("Remove filter {kind}: {value}", kind = label, value = o.value)
            } else {
                tr!("Filter {kind}: {value}", kind = label, value = o.value)
            };
            let sub = trn!(o.count, "{n} game", "{n} games");
            let id = format!("view:{key}:{}", o.value);
            let mut e = Entry::new(
                Kind::Action,
                Act::View(make(o.value.clone())),
                id,
                &title,
                &sub,
                Icon::Tune,
                &format!("filter filtro {keywords}"),
            );
            e.search_only = true;
            v.push(e);
        }
    }
    v
}

/// One entry for every command contributed by an installed enabled general
/// extension (`contributes.commands` in `extension.toml`).
pub(super) fn ext_command_entries() -> Vec<Entry> {
    let mut out = Vec::new();
    for m in crate::ui::hui::cached_manifests() {
        for cmd in &m.contributes.commands {
            // Switched off in Settings → Extensions → UI & Activity.
            let (slot, item) = crate::ui::hui::contribution_slot(crate::ui::hui::Contribution::Command, &m.id, &cmd.id);
            if crate::ui::hui::slots::is_hidden(slot, &item) {
                continue;
            }
            let ic = cmd.icon.as_deref().map(crate::ui::hui::ext_icon).unwrap_or(Icon::Extension);
            let id = format!("ext:{}:{}", m.id, cmd.id);
            let kw = format!("{} {} extension", m.name, cmd.id);
            out.push(Entry::new(
                Kind::Action,
                Act::ExtCommand { ext_id: m.id.clone(), command: cmd.id.clone() },
                id,
                &cmd.label,
                &m.name,
                ic,
                &kw,
            ));
        }
    }
    out
}

/// A page's palette command.
pub(super) fn page_entry(page: Page, c: &PageCommand) -> Entry {
    let act = Act::PageCmd { page, id: c.id.clone(), navigate: c.navigate };
    let mut e = Entry::new(
        Kind::Action,
        act,
        format!("page:{page:?}:{}", c.id),
        &c.title,
        &c.subtitle,
        c.icon,
        &format!("{} {} {}", page.title(), page_name_en(page), c.keywords),
    );
    if let Some(why) = &c.disabled {
        e.disable(why.clone());
    }
    e
}

/// Library facts the palette needs of one game.
pub(super) struct GameRow<'a> {
    pub key: &'a str,
    pub title: &'a str,
    /// The store's own title when it differs (alternative name).
    pub store_title: &'a str,
    pub source: &'a str,
    pub playtime: &'a str,
    pub installed: bool,
    pub has_folder: bool,
    pub playing: bool,
    pub favourite: bool,
    pub hidden: bool,
    pub last_played: Option<&'a str>,
}

pub(super) fn game_entry(g: &GameRow) -> Entry {
    let sub = if g.playing { tr!("{source} \u{b7} Playing now", source = g.source) } else { format!("{} \u{b7} {}", g.source, g.playtime) };
    let mut e =
        Entry::new(Kind::Game, Act::SelectGame(g.key.to_string()), format!("game:{}", g.key), g.title, &sub, Icon::SportsEsports, "");
    if !g.store_title.is_empty() && g.store_title != g.title {
        e.f_alt = fold(g.store_title);
    }
    e.game = Some(GameBits {
        key: g.key.to_string(),
        installed: g.installed,
        has_folder: g.has_folder,
        playing: g.playing,
        favourite: g.favourite,
        hidden: g.hidden,
        last_played: g.last_played.map(str::to_string),
        ..Default::default()
    });
    e
}

/// Verb entries of a game: "Play X" (or "Stop X" / "Install X"),
/// "X settings", "Open X folder", favourites, hide, log and "All actions".
/// Only the ones that make sense for its state.
pub(super) fn game_verbs(title: &str, bits: &GameBits) -> Vec<Entry> {
    let mut v = Vec::new();
    let mk = |act: GameAction, id: &str, text: String, sub: &str, icon: Icon| {
        let mut e = Entry::new(Kind::Game, Act::Game(bits.key.clone(), act), format!("game:{}:{id}", bits.key), &text, sub, icon, "");
        e.game = Some(bits.clone());
        e
    };
    v.push(if bits.playing {
        mk(GameAction::Primary, "primary", tr!("Stop {title}", title), tr!("Close the running game"), Icon::Stop)
    } else if bits.installed {
        mk(GameAction::Primary, "primary", tr!("Play {title}", title), tr!("Launch the game"), Icon::PlayArrow)
    } else {
        mk(GameAction::Primary, "primary", tr!("Install {title}", title), tr!("Install the game"), Icon::Download)
    });
    if bits.installed && !bits.playing {
        let what = if heronite_platform::supported(heronite_platform::Feature::Wine) {
            tr!("Wine, launch options, art\u{2026}")
        } else {
            tr!("Launch options, art\u{2026}")
        };
        v.push(mk(GameAction::Settings, "settings", tr!("{title} settings", title), what, Icon::Tune));
    }
    if bits.has_folder {
        v.push(mk(
            GameAction::OpenFolder,
            "folder",
            tr!("Open {title} folder", title),
            tr!("Install folder in the file manager"),
            Icon::FolderOpen,
        ));
    }
    v.push(if bits.favourite {
        mk(GameAction::Favourite, "fav", tr!("Remove {title} from favourites", title), tr!("Favourites"), Icon::Favorite)
    } else {
        mk(GameAction::Favourite, "fav", tr!("Add {title} to favourites", title), tr!("Favourites"), Icon::FavoriteBorder)
    });
    v.push(if bits.hidden {
        mk(GameAction::Hide, "hide", tr!("Unhide {title}", title), tr!("Show it in the Collection again"), Icon::Visibility)
    } else {
        mk(GameAction::Hide, "hide", tr!("Hide {title}", title), tr!("Leave it out of the Collection"), Icon::VisibilityOff)
    });
    v.push(mk(GameAction::Log, "log", tr!("{title} log", title), tr!("Last launch log"), Icon::Description));
    let mut all = Entry::new(
        Kind::Game,
        Act::GameActions(bits.key.clone()),
        format!("game:{}:actions", bits.key),
        &tr!("All actions for {title}\u{2026}", title),
        tr!("Status, uninstall, shortcuts\u{2026}"),
        Icon::Menu,
        "",
    );
    all.game = Some(bits.clone());
    v.push(all);
    v
}

/// "Show X in Heronite": the game selected in the Collection (the quick
/// launcher's Shift Enter). Without the game's bits, so it is never played.
pub(super) fn show_in_app_entry(title: &str, bits: &GameBits) -> Entry {
    Entry::new(
        Kind::Game,
        Act::SelectGame(bits.key.clone()),
        format!("game:{}:show", bits.key),
        &tr!("Show {title} in Heronite", title),
        tr!("Select it in the Collection"),
        Icon::OpenInNew,
        "",
    )
}

/// The verbs listed under the best game match (the rest are reached by
/// typing them, or through "All actions").
pub(super) fn is_main_verb(e: &Entry) -> bool {
    matches!(e.act, Act::Game(_, GameAction::Primary | GameAction::Settings | GameAction::OpenFolder) | Act::GameActions(_))
}

/// Entries of a game's action list. `context` marks the actions of the game
/// selected in the Collection, listed among the other actions (the title
/// says the action, the subtitle the game).
pub(super) fn action_entries(key: &str, game_title: &str, items: &[GameActionItem], context: bool) -> Vec<Entry> {
    let mut v: Vec<Entry> = items
        .iter()
        .map(|a| {
            // On the game's own list its name is the caption already.
            let sub = if context { game_title } else { "" };
            let mut e = Entry::new(
                Kind::Action,
                Act::Game(key.to_string(), a.action.clone()),
                format!("game:{key}:{}", a.id),
                &a.label,
                sub,
                a.icon,
                a.keywords,
            );
            e.context = context;
            e
        })
        .collect();
    if context {
        let mut all = Entry::new(
            Kind::Action,
            Act::GameActions(key.to_string()),
            format!("game:{key}:actions"),
            tr!("All actions\u{2026}"),
            game_title,
            Icon::Menu,
            "menu more mais acoes",
        );
        all.context = true;
        v.push(all);
    }
    v
}

/// A status entry of a game's action list.
pub(super) fn is_status(e: &Entry) -> bool {
    matches!(e.act, Act::Game(_, GameAction::Status(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row<'a>(key: &'a str, title: &'a str, last: Option<&'a str>, installed: bool) -> GameRow<'a> {
        GameRow {
            key,
            title,
            store_title: "",
            source: "Steam",
            playtime: "1h",
            installed,
            has_folder: installed,
            playing: false,
            favourite: false,
            hidden: false,
            last_played: last,
        }
    }

    // The Linux page and section list: other systems hide what they lack (`Feature`).
    #[cfg(target_os = "linux")]
    #[test]
    fn static_entries_list_every_page_section_and_action() {
        let v = static_entries();
        let pages: Vec<_> = v.iter().filter(|e| e.kind == Kind::Page && !e.secondary).map(|e| e.title.to_string()).collect();
        assert_eq!(
            pages,
            [
                "Collection",
                "Downloads",
                "Wine Manager",
                "Epic Games",
                "GOG",
                "Amazon Games",
                "itch.io",
                "Steam",
                "Offers",
                "Battle.net",
                "EA app",
                "Ubisoft Connect",
                "Rockstar Games",
                "Emulators",
                "Statistics",
                "Settings"
            ]
        );
        let sections = v.iter().filter(|e| matches!(e.act, Act::Section(_))).count();
        assert_eq!(sections, Section::ALL.len());
        assert!(v.iter().filter(|e| matches!(e.act, Act::Section(_))).all(|e| e.secondary));
        for a in [
            Act::AddGame,
            Act::ScanFolder,
            Act::InstallScript,
            Act::Refresh,
            Act::ScanRoms,
            Act::EpicUpdates,
            Act::OpenLogs,
            Act::YearReview,
            Act::ManageStatuses,
            Act::ManageFields,
            Act::UpdateMetadata,
            Act::ReviewMatches,
            Act::GetMoreSources,
            Act::Console,
            Act::Quit,
        ] {
            assert!(v.iter().any(|e| e.act == a && e.kind == Kind::Action), "{a:?}");
        }
    }

    // The Linux page and section list: other systems hide what they lack (`Feature`).
    #[cfg(target_os = "linux")]
    #[test]
    fn ids_are_unique_and_stable() {
        let v = static_entries();
        let mut ids: Vec<_> = v.iter().map(|e| e.id.to_string()).collect();
        assert!(ids.contains(&"go:Downloads".to_string()));
        assert!(ids.contains(&"section:Appearance".to_string()));
        assert!(ids.contains(&"act:quit".to_string()));
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), v.len());
    }

    // The Linux page and section list: other systems hide what they lack (`Feature`).
    #[cfg(target_os = "linux")]
    #[test]
    fn shortcuts_shown_are_the_ones_that_exist() {
        let v = static_entries();
        let sc = |a: Act| v.iter().find(|e| e.act == a).and_then(|e| e.shortcut);
        assert_eq!(sc(Act::Go(Page::Collection)), Some("Ctrl 1"));
        assert_eq!(sc(Act::Go(Page::Emulators)), Some("Ctrl 5"));
        assert_eq!(sc(Act::Go(Page::Statistics)), Some("Ctrl 6"));
        assert_eq!(sc(Act::Go(Page::Settings)), Some("Ctrl ,"));
        assert_eq!(sc(Act::AddGame), Some("Ctrl N"));
        assert_eq!(sc(Act::Refresh), Some("F5"));
    }

    #[test]
    fn game_entries_fold_titles_and_keep_the_store_title_as_alt() {
        let mut r = row("steam_1", "Pok\u{e9}mon Legends", None, true);
        r.store_title = "POKEMON LEGENDS: ARCEUS";
        let e = game_entry(&r);
        assert_eq!(e.f_title, "pokemon legends");
        assert_eq!(e.f_alt, "pokemon legends: arceus");
        assert_eq!(e.act, Act::SelectGame("steam_1".into()));
        assert_eq!(e.id.as_ref(), "game:steam_1");
        assert_eq!(e.subtitle.as_ref(), "Steam \u{b7} 1h");
    }

    fn titles(v: &[Entry]) -> Vec<String> {
        v.iter().map(|e| e.title.to_string()).collect()
    }

    #[test]
    fn verbs_depend_on_the_game_state() {
        let installed = GameBits { key: "k".into(), installed: true, has_folder: true, ..Default::default() };
        let v = game_verbs("Control", &installed);
        assert_eq!(
            titles(&v),
            [
                "Play Control",
                "Control settings",
                "Open Control folder",
                "Add Control to favourites",
                "Hide Control",
                "Control log",
                "All actions for Control\u{2026}"
            ]
        );
        assert_eq!(v[0].act, Act::Game("k".into(), GameAction::Primary));
        assert_eq!(v[1].act, Act::Game("k".into(), GameAction::Settings));
        assert_eq!(v[2].act, Act::Game("k".into(), GameAction::OpenFolder));
        assert_eq!(v[6].act, Act::GameActions("k".into()));

        let not = GameBits { key: "k".into(), ..Default::default() };
        let v = game_verbs("Control", &not);
        assert_eq!(v[0].title.as_ref(), "Install Control");
        assert!(!titles(&v).iter().any(|t| t.contains("settings") || t.contains("folder")));
    }

    #[test]
    fn a_running_game_offers_stop_not_play() {
        let running = GameBits { key: "k".into(), installed: true, has_folder: true, playing: true, ..Default::default() };
        let v = game_verbs("Control", &running);
        assert_eq!(v[0].title.as_ref(), "Stop Control");
        assert!(!titles(&v).iter().any(|t| t.starts_with("Play ") || t.ends_with(" settings")));
        let e = game_entry(&GameRow { playing: true, ..row("k", "Control", None, true) });
        assert!(e.subtitle.contains("Playing now"));
    }

    #[test]
    fn view_entries_follow_the_ui_state() {
        let ui = UiState { sort: SortMode::Playtime, group_by: GroupBy::Status, ..Default::default() };
        let v = view_entries(&ui, &FacetOptions::default(), &Categories::default(), &[]);
        let get = |id: &str| v.iter().find(|e| e.id.as_ref() == id).unwrap();
        assert!(get("view:sort:playtime").disabled.is_some());
        assert!(get("view:sort:title").disabled.is_none());
        assert!(get("view:show:all").disabled.is_some());
        assert!(get("view:group:status").disabled.is_some());
        assert_eq!(get("view:group:none").title.as_ref(), "Stop grouping");
        assert_eq!(get("view:group:platform").title.as_ref(), "Group by system");
        assert!(get("view:group:platform").f_keywords.contains("platform"), "still found by its old name");
        assert_eq!(get("view:group:emulator").title.as_ref(), "Group by emulator");
        assert!(get("view:sort:release-date").disabled.is_none());
        assert_eq!(get("view:hidden").title.as_ref(), "Show hidden games");
        assert_eq!(get("view:focus-list").title.as_ref(), "Show the list as rows");
        assert!(get("view:clear").disabled.is_some());
        assert_eq!(get("view:sort:direction").title.as_ref(), "Sort descending");
        assert_eq!(get("view:only:Favourites").act, Act::View(ViewCmd::Only(Only::Favourites, true)));
        assert!(!v.iter().any(|e| e.id.starts_with("view:category:")), "no categories, no category filters");
        assert!(get("view:smart-new").disabled.is_none(), "a smart category can always be made");

        let ui = UiState { smart_groups: ["g1".to_owned()].into(), ..Default::default() };
        let smart = [("g1".to_owned(), "Unplayed".to_owned()), ("g2".to_owned(), "Short".to_owned())];
        let v = view_entries(&ui, &FacetOptions::default(), &Categories::default(), &smart);
        let get = |id: &str| v.iter().find(|e| e.id.as_ref() == id).unwrap();
        assert_eq!(get("view:smart:g1").title.as_ref(), "Remove filter Category: Unplayed");
        assert_eq!(get("view:smart:g2").act, Act::View(ViewCmd::SmartCategory("g2".into())));
        assert!(get("view:clear").disabled.is_none(), "a smart category filters");
    }

    #[test]
    fn system_and_emulator_filters_are_commands() {
        let option = |value: &str, count| FacetOption { value: value.into(), count };
        let ui = UiState { systems: vec!["playstation".into()], ..Default::default() };
        let v = emulated_filter_entries(&ui, &[option("PlayStation", 2), option("Sega Saturn", 1)], &[option("RetroArch", 3)]);
        let get = |id: &str| v.iter().find(|e| e.id.as_ref() == id).unwrap();
        assert_eq!(get("view:system:PlayStation").title.as_ref(), "Remove filter System: PlayStation");
        assert_eq!(get("view:system:Sega Saturn").title.as_ref(), "Filter System: Sega Saturn");
        assert_eq!(get("view:emulator:RetroArch").act, Act::View(ViewCmd::Emulator("RetroArch".into())));
        assert_eq!(get("view:emulator:RetroArch").subtitle.as_ref(), "3 games");
        assert!(v.iter().all(|e| e.search_only));
        let clear = view_entries(&ui, &FacetOptions::default(), &Categories::default(), &[]);
        assert!(clear.iter().find(|e| e.id.as_ref() == "view:clear").unwrap().disabled.is_none(), "a system filters");
    }

    #[test]
    fn page_commands_carry_their_page_and_reason() {
        let c = PageCommand::new("pause", "Pause downloads", "Control", Icon::Pause)
            .keywords("hold")
            .disabled(Some("Nothing is downloading"))
            .stay();
        let e = page_entry(Page::Downloads, &c);
        assert_eq!(e.act, Act::PageCmd { page: Page::Downloads, id: "pause".into(), navigate: false });
        assert_eq!(e.id.as_ref(), "page:Downloads:pause");
        assert_eq!(e.disabled.as_deref(), Some("Nothing is downloading"));
        assert!(e.f_keywords.contains("downloads") && e.f_keywords.contains("hold"));
    }

    #[test]
    fn context_actions_end_with_all_actions() {
        let items = [
            GameActionItem::new(GameAction::Primary, "primary", "Play", Icon::PlayArrow, "launch"),
            GameActionItem::new(GameAction::Favourite, "fav", "Add to favourites", Icon::FavoriteBorder, ""),
        ];
        let v = action_entries("k", "Control", &items, true);
        assert_eq!(titles(&v), ["Play", "Add to favourites", "All actions\u{2026}"]);
        assert!(v.iter().all(|e| e.context && e.subtitle.as_ref() == "Control"));
        assert_eq!(v[1].id.as_ref(), "game:k:fav");
        assert_eq!(action_entries("k", "Control", &items, false).len(), 2);
    }
}
