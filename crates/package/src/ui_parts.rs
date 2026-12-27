//! The parts of Heronite's own interface that an extension
//! (`[[contributes.hide]]`) or a theme (`[interface] hide`) may hide. One
//! list, so both are checked against the same words and the app asks one
//! question ("is this hidden?") whoever hid it.
//!
//! Hiding is a matter of looks, not a lock: a hidden Play button does not
//! stop a launch from elsewhere (an extension that must, vetoes it with
//! `[permissions.launch] veto`).
//!
//! It also holds the names of Heronite's pages ([`Route`]), which an
//! extension's `[[contributes.nav_tabs]]` and a theme's `[interface] tabs`
//! put in the header as tabs, which `app.navigate` opens, and which an
//! extension's page may take the place of (`[[contributes.nav_pages]]
//! replaces`).

/// What kind of part an id names, for the words that describe it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Something done to a game, hidden everywhere it is offered.
    Action,
    /// A ☰ menu row that opens a page, and the page's entry in the palette.
    Navigation,
    /// A piece of a screen: the header, the game page, a cover.
    Screen,
}

macro_rules! parts {
    ($($variant:ident = $id:literal, $group:ident, $label:literal;)*) => {
        /// A part of the interface that can be hidden. Its [`UiPart::id`] is
        /// the word manifests use; ids under `game.`, `card.`, `view.` and
        /// `status.` are a theme layout's widget ids too.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum UiPart {
            $($variant,)*
        }

        impl UiPart {
            /// Every part, in the order manifests and errors list them.
            pub const ALL: &'static [UiPart] = &[$(UiPart::$variant,)*];

            pub fn id(self) -> &'static str {
                match self {
                    $(UiPart::$variant => $id,)*
                }
            }

            pub fn group(self) -> Group {
                match self {
                    $(UiPart::$variant => Group::$group,)*
                }
            }

            /// English words for the part, for what the installer and
            /// `ext check` say ("Hides parts of Heronite: Play, …"). The app
            /// translates its own.
            pub fn label(self) -> &'static str {
                match self {
                    $(UiPart::$variant => $label,)*
                }
            }
        }
    };
}

parts! {
    Play = "action.play", Action, "Play";
    Install = "action.install", Action, "Install";
    Uninstall = "action.uninstall", Action, "Uninstall";
    NavDownloads = "nav.downloads", Navigation, "the Downloads page";
    NavStats = "nav.stats", Navigation, "the Statistics page";
    NavWine = "nav.wine", Navigation, "the Wine Manager page";
    NavEmulators = "nav.emulators", Navigation, "the Emulators page";
    NavRecomps = "nav.recomps", Navigation, "the Recomps page";
    NavStores = "nav.stores", Navigation, "the store pages";
    NavSoftware = "nav.software", Navigation, "the Software page";
    FilterButton = "view.filter_button", Screen, "the filter button";
    QuickToolbar = "view.quick_toolbar", Screen, "the quick toolbar";
    FilterChips = "view.filter_chips", Screen, "the filter chips";
    ModeSwitch = "view.mode_switch", Screen, "the view switch";
    StatusPills = "status.pills", Screen, "the status pills";
    StatusPicker = "game.status_picker", Screen, "a game's status picker";
    ActionButtons = "game.action_buttons", Screen, "a game's favourite and settings buttons";
    Rating = "game.rating", Screen, "a game's rating";
    QuickFacts = "game.quick_facts", Screen, "a game's quick facts";
    LeftOff = "game.left_off", Screen, "where you left off";
    Copies = "game.copies", Screen, "a game's copies";
    Overview = "game.overview", Screen, "a game's overview";
    Screenshots = "game.screenshots", Screen, "a game's screenshots";
    Media = "game.media", Screen, "a game's store media";
    Details = "game.details", Screen, "a game's details";
    Dlc = "game.dlc", Screen, "a game's DLC";
    Hltb = "game.hltb", Screen, "How Long To Beat";
    Achievements = "game.achievements", Screen, "a game's achievements";
    Timeline = "game.timeline", Screen, "a game's timeline";
    Related = "game.related", Screen, "related games";
    Links = "game.links", Screen, "a game's links";
    CardTitle = "card.title", Screen, "titles under covers";
    CardCaption = "card.caption", Screen, "captions under covers";
    CardStoreBadges = "card.store_badges", Screen, "store badges on covers";
    CardCategoryBadges = "card.category_badges", Screen, "category badges on covers";
    CardFavouriteStar = "card.favourite_star", Screen, "the favourite badge on covers";
    CardStatusDot = "card.status_dot", Screen, "the status dot on covers";
    CardCopiesBadge = "card.copies_badge", Screen, "the copies badge on covers";
}

/// Parts that stay whoever asks: without them nobody could find what is
/// hidden and show it again, or leave the app. Hiding one is a manifest
/// error, not an unknown word.
pub const NEVER_HIDDEN: &[&str] = &[
    "nav.menu_button",
    "nav.collection",
    "nav.settings",
    "nav.extensions",
    "nav.addons",
    "nav.themes",
    "search.box",
    "window.controls",
    "header.bar",
    "library.panel",
    "library.body",
];

impl UiPart {
    pub fn parse(id: &str) -> Option<UiPart> {
        UiPart::ALL.iter().copied().find(|p| p.id() == id)
    }

    /// The part's bit in a set of hidden parts (at most 64 parts).
    pub fn bit(self) -> u64 {
        1 << (self as u32)
    }

    /// The part a theme layout's widget id names, if one does.
    pub fn of_widget(widget: &str) -> Option<UiPart> {
        match widget.split_once('.') {
            Some(("game" | "card" | "view" | "status", _)) => UiPart::parse(widget),
            _ => None,
        }
    }
}

/// Checks a manifest's word for a part: the part, or what to tell its author.
pub fn check(id: &str) -> Result<UiPart, String> {
    if let Some(part) = UiPart::parse(id) {
        return Ok(part);
    }
    if NEVER_HIDDEN.contains(&id) {
        return Err(format!(
            "\"{id}\" cannot be hidden: the ☰ button, the search box, the window's controls, Settings, Extensions and Add-ons, and the Collection always stay, so the user can find what is hidden and show it again"
        ));
    }
    let all: Vec<&str> = UiPart::ALL.iter().map(|p| p.id()).collect();
    Err(format!("\"{id}\" is not a part Heronite can hide; one of: {}", all.join(", ")))
}

/// What the parts are, in words: "Play, Install, the Downloads page".
pub fn describe(parts: &[UiPart]) -> String {
    let mut sorted = parts.to_vec();
    sorted.sort();
    sorted.dedup();
    sorted.iter().map(|p| p.label()).collect::<Vec<_>>().join(", ")
}

macro_rules! routes {
    ($($variant:ident = $id:literal;)*) => {
        /// A page of Heronite, by the name a header tab (`route = "downloads"`)
        /// and `app.navigate` use. An extension's own page is
        /// `ext:<extension id>/<page id>`, which is not one of these.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Route {
            $($variant,)*
        }

        impl Route {
            /// Every page, in the order errors list them.
            pub const ALL: &'static [Route] = &[$(Route::$variant,)*];

            pub fn id(self) -> &'static str {
                match self {
                    $(Route::$variant => $id,)*
                }
            }
        }
    };
}

routes! {
    Collection = "collection";
    Downloads = "downloads";
    Stats = "stats";
    Wine = "wine";
    Emulators = "emulators";
    Recomps = "recomps";
    Software = "software";
    Epic = "epic";
    Gog = "gog";
    Amazon = "amazon";
    Itch = "itch";
    Steam = "steam";
    Xbox = "xbox";
    BattleNet = "battlenet";
    Ea = "ea";
    Ubisoft = "ubisoft";
    Rockstar = "rockstar";
    Settings = "settings";
}

impl Route {
    pub fn parse(id: &str) -> Option<Route> {
        Route::ALL.iter().copied().find(|r| r.id() == id)
    }

    /// English words for the page, for what the installer and `ext check`
    /// say ("Replaces pages of Heronite: Statistics"). The app has its own
    /// translated titles.
    pub fn label(self) -> &'static str {
        match self {
            Route::Collection => "Collection",
            Route::Downloads => "Downloads",
            Route::Stats => "Statistics",
            Route::Wine => "Wine Manager",
            Route::Emulators => "Emulators",
            Route::Recomps => "Recomps",
            Route::Software => "Software",
            Route::Epic => "Epic Games",
            Route::Gog => "GOG",
            Route::Amazon => "Amazon Games",
            Route::Itch => "itch.io",
            Route::Steam => "Steam",
            Route::Xbox => "Xbox",
            Route::BattleNet => "Battle.net",
            Route::Ea => "EA app",
            Route::Ubisoft => "Ubisoft Connect",
            Route::Rockstar => "Rockstar Games",
            Route::Settings => "Settings",
        }
    }

    /// The part that hides the page from the ☰ menu (`nav.stats`; every
    /// store page is `nav.stores`); none for the Collection and Settings.
    pub fn part(self) -> Option<UiPart> {
        match self {
            Route::Collection | Route::Settings => None,
            Route::Downloads => Some(UiPart::NavDownloads),
            Route::Stats => Some(UiPart::NavStats),
            Route::Wine => Some(UiPart::NavWine),
            Route::Emulators => Some(UiPart::NavEmulators),
            Route::Recomps => Some(UiPart::NavRecomps),
            Route::Software => Some(UiPart::NavSoftware),
            Route::Epic
            | Route::Gog
            | Route::Amazon
            | Route::Itch
            | Route::Steam
            | Route::Xbox
            | Route::BattleNet
            | Route::Ea
            | Route::Ubisoft
            | Route::Rockstar => Some(UiPart::NavStores),
        }
    }

    /// Whether an extension's page may take its place: every page but the
    /// Collection and Settings, which the user must always reach (the
    /// library, and the settings that turn the extension off).
    pub fn replaceable(self) -> bool {
        !matches!(self, Route::Collection | Route::Settings)
    }
}

/// The pages an extension's page may replace, for errors.
pub fn replaceable_routes() -> String {
    Route::ALL.iter().filter(|r| r.replaceable()).map(|r| r.id()).collect::<Vec<_>>().join(", ")
}

/// Checks a manifest's word for the page of Heronite an extension's page
/// replaces (`replaces = "stats"`): the page, or what to tell its author.
pub fn check_replace(id: &str) -> Result<Route, String> {
    match Route::parse(id) {
        Some(route) if route.replaceable() => Ok(route),
        Some(route) => Err(format!(
            "\"{}\" cannot be replaced: the Collection and Settings always stay Heronite's own, so the user can reach the library and the settings that turn the extension off",
            route.id()
        )),
        None if id.starts_with(EXT_ROUTE_PREFIX) => {
            Err(format!("\"{id}\" is an extension's page; only a page of Heronite can be replaced, one of: {}", replaceable_routes()))
        }
        None => Err(format!("\"{id}\" is not a page of Heronite an extension can replace; one of: {}", replaceable_routes())),
    }
}

/// What the pages are, in words: "Downloads, Statistics".
pub fn describe_routes(routes: &[Route]) -> String {
    let mut sorted = routes.to_vec();
    sorted.sort();
    sorted.dedup();
    sorted.iter().map(|r| r.label()).collect::<Vec<_>>().join(", ")
}

/// The prefix of an extension's own page in a route.
pub const EXT_ROUTE_PREFIX: &str = "ext:";

/// The pages a tab may name, for errors: every route but the Collection.
pub fn tab_routes() -> String {
    Route::ALL.iter().filter(|r| **r != Route::Collection).map(|r| r.id()).collect::<Vec<_>>().join(", ")
}

/// Checks a manifest's word for a header tab's page of Heronite: the page,
/// or what to tell its author. `ext:` routes are the caller's to check (a
/// theme cannot name one; an extension only its own).
pub fn check_tab(id: &str) -> Result<Route, String> {
    match Route::parse(id) {
        Some(Route::Collection) => Err(
            "\"collection\" needs no tab: whenever the header shows tabs, Heronite puts the Collection's first by itself, so the user can always get back"
                .to_owned(),
        ),
        Some(route) => Ok(route),
        None => Err(format!("\"{id}\" is not a page of Heronite; one of: {}", tab_routes())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_fit_in_a_set() {
        assert!(UiPart::ALL.len() <= 64);
        for &p in UiPart::ALL {
            assert_eq!(UiPart::parse(p.id()), Some(p));
            assert_eq!(check(p.id()), Ok(p));
        }
        let bits: u64 = UiPart::ALL.iter().fold(0, |acc, p| {
            assert_eq!(acc & p.bit(), 0, "{} shares a bit", p.id());
            acc | p.bit()
        });
        assert_eq!(bits.count_ones() as usize, UiPart::ALL.len());
    }

    #[test]
    fn the_floor_is_refused_in_its_own_words() {
        for id in NEVER_HIDDEN {
            assert!(UiPart::parse(id).is_none());
            let e = check(id).unwrap_err();
            assert!(e.contains("cannot be hidden"), "{e}");
        }
    }

    #[test]
    fn an_unknown_word_lists_what_is_allowed() {
        let e = check("action.delete").unwrap_err();
        assert!(e.contains("not a part Heronite can hide"), "{e}");
        assert!(e.contains("action.play") && e.contains("card.copies_badge"), "{e}");
    }

    #[test]
    fn widgets_map_to_parts_only_under_their_prefixes() {
        assert_eq!(UiPart::of_widget("game.overview"), Some(UiPart::Overview));
        assert_eq!(UiPart::of_widget("card.title"), Some(UiPart::CardTitle));
        assert_eq!(UiPart::of_widget("status.pills"), Some(UiPart::StatusPills));
        assert_eq!(UiPart::of_widget("action.play"), None);
        assert_eq!(UiPart::of_widget("game.cover"), None);
    }

    #[test]
    fn description_is_in_list_order_without_repeats() {
        assert_eq!(describe(&[UiPart::NavDownloads, UiPart::Play, UiPart::Play]), "Play, the Downloads page");
    }

    #[test]
    fn tab_routes_name_every_page_but_the_collection() {
        for &r in Route::ALL {
            assert_eq!(Route::parse(r.id()), Some(r));
        }
        assert_eq!(check_tab("downloads"), Ok(Route::Downloads));
        assert_eq!(check_tab("settings"), Ok(Route::Settings));
        let e = check_tab("collection").unwrap_err();
        assert!(e.contains("needs no tab") && e.contains("first by itself"), "{e}");
        let e = check_tab("library").unwrap_err();
        assert!(e.contains("\"library\" is not a page of Heronite; one of: downloads, stats,"), "{e}");
        assert!(e.ends_with("rockstar, settings") && !e.contains("collection"), "{e}");
        assert!(check_tab("ext:x/y").is_err(), "an extension's page is the caller's to check");
    }

    #[test]
    fn every_page_but_the_collection_and_settings_can_be_replaced() {
        assert_eq!(check_replace("stats"), Ok(Route::Stats));
        assert_eq!(check_replace("rockstar"), Ok(Route::Rockstar));
        for id in ["collection", "settings"] {
            let e = check_replace(id).unwrap_err();
            assert!(e.contains("cannot be replaced") && e.contains("turn the extension off"), "{e}");
        }
        let e = check_replace("ext:other/board").unwrap_err();
        assert!(e.contains("is an extension's page") && e.contains("downloads, stats,"), "{e}");
        let e = check_replace("library").unwrap_err();
        assert!(e.contains("\"library\" is not a page of Heronite an extension can replace; one of: downloads, stats,"), "{e}");
        assert!(e.ends_with("ubisoft, rockstar") && !e.contains("collection") && !e.contains("settings"), "{e}");
    }

    #[test]
    fn a_replaced_page_is_named_by_its_title_and_hidden_by_its_nav_part() {
        assert_eq!(describe_routes(&[Route::Stats, Route::Downloads, Route::Stats]), "Downloads, Statistics");
        assert_eq!(Route::Stats.part(), Some(UiPart::NavStats));
        assert_eq!(Route::Steam.part(), Some(UiPart::NavStores));
        assert_eq!(Route::Settings.part(), None);
    }
}
