//! The parts of Heronite's own interface that an extension
//! (`[[contributes.hide]]`) or a theme (`[interface] hide`) may hide. One
//! list, so both are checked against the same words and the app asks one
//! question ("is this hidden?") whoever hid it.
//!
//! Hiding is a matter of looks, not a lock: a hidden Play button does not
//! stop a launch from elsewhere (an extension that must, vetoes it with
//! `[permissions.launch] veto`).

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
    NavStores = "nav.stores", Navigation, "the store pages";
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
    Hltb = "game.hltb", Screen, "How Long To Beat";
    Achievements = "game.achievements", Screen, "a game's achievements";
    Timeline = "game.timeline", Screen, "a game's timeline";
    Related = "game.related", Screen, "related games";
    Links = "game.links", Screen, "a game's links";
    CardTitle = "card.title", Screen, "titles under covers";
    CardCaption = "card.caption", Screen, "captions under covers";
    CardStoreBadges = "card.store_badges", Screen, "store badges on covers";
    CardCategoryBadges = "card.category_badges", Screen, "category badges on covers";
    CardFavouriteStar = "card.favourite_star", Screen, "the favourite star on covers";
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
}
