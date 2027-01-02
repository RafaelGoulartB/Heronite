//! The one answer to "is this part of the interface hidden?": what the
//! active theme's `[interface] hide` and the running extensions'
//! `[[contributes.hide]]` hide, less what the user showed again in Settings →
//! Extensions → UI & Activity.
//!
//! The set is built when one of its inputs changes (the extensions, their
//! published data, the user's switches, the theme), never while drawing:
//! a question is one atomic load. [`epoch`] changes with the set, for caches
//! of what is drawn from it (the card plans).
//!
//! Safe mode needs nothing of its own: no extension runs and no theme is
//! active, so nothing is hidden.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use heronite_data::appearance::{Section, Sections};
use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::manifest::Manifest;
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use heronite_package::ui_parts::UiPart;
use heronite_themes::ExtThemeData;

use crate::pages::Page;
use crate::ui::hui::{self, contribution_slot, Contribution, ExtWhenGame};

/// What the theme hides, then what the extensions hide; [`BITS`] is both.
static THEME_BITS: AtomicU64 = AtomicU64::new(0);
static EXT_BITS: AtomicU64 = AtomicU64::new(0);
static BITS: AtomicU64 = AtomicU64::new(0);
static EPOCH: AtomicU64 = AtomicU64::new(0);

/// The parts `manifests` hide while their `when` holds against their own
/// global data in `snapshot`, less those the user switched off in `prefs`
/// (the `ui.hide` slot). Only running extensions are in `manifests`.
pub fn ext_bits(manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot, prefs: &BTreeMap<String, ExtSlotPrefs>) -> u64 {
    let off = prefs.get(contribution_slot(Contribution::Hide, "", "").0);
    let mut data: Option<ExtThemeData> = None;
    let mut bits = 0;
    for m in manifests {
        for h in &m.contributes.hide {
            let Some(part) = h.part() else { continue };
            let item = contribution_slot(Contribution::Hide, &m.id, &h.target).1;
            if off.is_some_and(|p| p.hidden.contains(&item)) {
                continue;
            }
            if let Some(expr) = &h.when {
                let data = data.get_or_insert_with(|| ExtThemeData {
                    installed: std::sync::Arc::new(snapshot.installed_ids.clone()),
                    global: snapshot.global.clone(),
                    ..ExtThemeData::default()
                });
                if !hui::eval_ext_when(expr, &m.id, Some(data), ExtWhenGame::default()) {
                    continue;
                }
            }
            bits |= part.bit();
        }
    }
    bits
}

fn bits_of(parts: &[UiPart]) -> u64 {
    parts.iter().fold(0, |acc, p| acc | p.bit())
}

fn publish() {
    let now = THEME_BITS.load(Ordering::Acquire) | EXT_BITS.load(Ordering::Acquire);
    if BITS.swap(now, Ordering::AcqRel) != now {
        EPOCH.fetch_add(1, Ordering::AcqRel);
    }
}

/// Builds the extensions' share again from what the UI cache and the slot
/// prefs hold now: after the extensions or their data changed, or a switch.
pub fn rebuild_ext() {
    let bits = ext_bits(&hui::cached_manifests(), &hui::cached_snapshot(), &hui::slots::prefs());
    EXT_BITS.store(bits, Ordering::Release);
    publish();
}

/// Sets the theme's share: what the active theme hides (none for none).
pub fn set_theme(parts: &[UiPart]) {
    THEME_BITS.store(Hidden::of(parts).0, Ordering::Release);
    publish();
}

/// Changes whenever the set does.
pub fn epoch() -> u64 {
    EPOCH.load(Ordering::Acquire)
}

/// A set of hidden parts; the app's is [`now`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hidden(u64);

impl Hidden {
    pub fn of(parts: &[UiPart]) -> Self {
        Self(bits_of(parts))
    }

    pub fn any(self) -> bool {
        self.0 != 0
    }

    pub fn has(self, part: UiPart) -> bool {
        self.0 & part.bit() != 0
    }

    /// Whether a theme layout's widget `id` names a hidden part.
    pub fn widget(self, id: &str) -> bool {
        self.any() && UiPart::of_widget(id).is_some_and(|p| self.has(p))
    }

    /// Whether a game's main button is hidden: Play when it is installed,
    /// Install when it is not.
    pub fn primary(self, installed: bool) -> bool {
        self.has(if installed { UiPart::Play } else { UiPart::Install })
    }

    pub fn page(self, page: Page) -> bool {
        page_part(page).is_some_and(|p| self.has(p))
    }

    /// `sections` with the hidden ones off.
    pub fn sections(self, mut sections: Sections) -> Sections {
        if !self.any() {
            return sections;
        }
        for s in Section::ALL {
            if sections.shown(*s) && self.has(section_part(*s)) {
                sections = sections.toggled(*s);
            }
        }
        sections
    }
}

/// What is hidden now: one atomic load.
pub fn now() -> Hidden {
    Hidden(BITS.load(Ordering::Relaxed))
}

/// Whether anything at all is hidden: lets a long list skip its checks.
pub fn any() -> bool {
    now().any()
}

pub fn hidden(part: UiPart) -> bool {
    now().has(part)
}

/// Whether a theme layout's widget `id` names a hidden part.
pub fn widget_hidden(id: &str) -> bool {
    now().widget(id)
}

/// Whether a game's main button is hidden: Play when it is installed,
/// Install when it is not. Stop and the progress of what runs stay.
pub fn primary_hidden(installed: bool) -> bool {
    now().primary(installed)
}

/// The part that hides `page` from the ☰ menu, the palette and console mode.
pub fn page_part(page: Page) -> Option<UiPart> {
    match page {
        Page::Downloads => Some(UiPart::NavDownloads),
        Page::Statistics => Some(UiPart::NavStats),
        Page::WineManager => Some(UiPart::NavWine),
        Page::Emulators => Some(UiPart::NavEmulators),
        Page::Recomps => Some(UiPart::NavRecomps),
        Page::Software => Some(UiPart::NavSoftware),
        p if crate::pages::stores::is_store_page(p) => Some(UiPart::NavStores),
        _ => None,
    }
}

pub fn page_hidden(page: Page) -> bool {
    now().page(page)
}

/// The part's name in the user's language (Settings → Extensions → UI & Activity).
pub fn label(part: UiPart) -> &'static str {
    match part {
        UiPart::Play => tr!("Play"),
        UiPart::Install => tr!("Install"),
        UiPart::Uninstall => tr!("Uninstall"),
        UiPart::NavDownloads => tr!("Downloads"),
        UiPart::NavStats => tr!("Statistics"),
        UiPart::NavWine => tr!("Wine Manager"),
        UiPart::NavEmulators => tr!("Emulators"),
        UiPart::NavRecomps => tr!("Recomps"),
        UiPart::NavStores => crate::pages::stores::title(),
        UiPart::NavSoftware => tr!("Software"),
        UiPart::FilterButton => tr!("Filter button"),
        UiPart::QuickToolbar => tr!("Quick toolbar"),
        UiPart::FilterChips => tr!("Filter chips"),
        UiPart::ModeSwitch => tr!("View switch"),
        UiPart::StatusPills => tr!("Status pills"),
        UiPart::StatusPicker => tr!("Status picker"),
        UiPart::ActionButtons => tr!("Favourite and settings buttons"),
        UiPart::Rating => tr!("Rating"),
        UiPart::QuickFacts => tr!("Quick facts"),
        UiPart::LeftOff => tr!("Where I left off"),
        UiPart::Copies => tr!("Copies"),
        UiPart::Overview => tr!("Overview"),
        UiPart::Screenshots => tr!("Screenshots"),
        UiPart::Media => tr!("Store media"),
        UiPart::Details => tr!("Details"),
        UiPart::Dlc => tr!("DLC"),
        UiPart::Hltb => tr!("How Long To Beat"),
        UiPart::Achievements => tr!("Achievements"),
        UiPart::Timeline => tr!("Timeline"),
        UiPart::Related => tr!("Related games"),
        UiPart::Links => tr!("Links"),
        UiPart::CardTitle => tr!("Titles under covers"),
        UiPart::CardCaption => tr!("Captions under covers"),
        UiPart::CardStoreBadges => tr!("Store badges on covers"),
        UiPart::CardCategoryBadges => tr!("Category badges on covers"),
        UiPart::CardFavouriteStar => tr!("Favourite badge on covers"),
        UiPart::CardStatusDot => tr!("Status dot on covers"),
        UiPart::CardCopiesBadge => tr!("Copies badge on covers"),
    }
}

/// The part a game-page section is.
fn section_part(s: Section) -> UiPart {
    match s {
        Section::Screenshots => UiPart::Screenshots,
        Section::Overview => UiPart::Overview,
        Section::Details => UiPart::Details,
        Section::Dlc => UiPart::Dlc,
        Section::Hltb => UiPart::Hltb,
        Section::Achievements => UiPart::Achievements,
        Section::Timeline => UiPart::Timeline,
        Section::Related => UiPart::Related,
        Section::Media => UiPart::Media,
        Section::Links => UiPart::Links,
    }
}

/// `sections` with the hidden ones off, for the game page and the drawer.
pub fn sections(sections: Sections) -> Sections {
    now().sections(sections)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str, hides: &str) -> Arc<Manifest> {
        let text = format!("api = 1\nid = \"{id}\"\nname = \"X\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n{hides}");
        Arc::new(heronite_ext::manifest::parse(&text).unwrap())
    }

    fn snapshot(values: &[(&str, serde_json::Value)]) -> ExtSnapshot {
        let mut s = ExtSnapshot::default();
        for (k, v) in values {
            s.installed_ids.insert(k.split('.').next().unwrap().to_owned());
            std::sync::Arc::make_mut(&mut s.global).insert((*k).to_owned(), v.clone());
        }
        s
    }

    fn switched_off(items: &[&str]) -> BTreeMap<String, ExtSlotPrefs> {
        let slot = contribution_slot(Contribution::Hide, "", "").0.to_owned();
        BTreeMap::from([(slot, ExtSlotPrefs { hidden: items.iter().map(|s| (*s).to_owned()).collect(), ..Default::default() })])
    }

    const PLAY_AND_DOWNLOADS: &str =
        "[[contributes.hide]]\ntarget = \"action.play\"\n[[contributes.hide]]\ntarget = \"nav.downloads\"\nwhen = \"data.viewer\"\n";

    #[test]
    fn a_running_extension_hides_its_parts_while_its_when_holds() {
        let m = [manifest("viewer", PLAY_AND_DOWNLOADS)];
        let none = BTreeMap::new();
        assert_eq!(ext_bits(&m, &snapshot(&[]), &none), UiPart::Play.bit(), "no data yet: when is false");
        let on = snapshot(&[("viewer.viewer", serde_json::json!(true))]);
        assert_eq!(ext_bits(&m, &on, &none), UiPart::Play.bit() | UiPart::NavDownloads.bit());
        let other = snapshot(&[("someone.viewer", serde_json::json!(true))]);
        assert_eq!(ext_bits(&m, &other, &none), UiPart::Play.bit(), "only its own data counts");
    }

    #[test]
    fn the_users_switch_shows_a_part_again() {
        let m = [manifest("viewer", PLAY_AND_DOWNLOADS), manifest("lean", "[[contributes.hide]]\ntarget = \"action.play\"\n")];
        let on = snapshot(&[("viewer.viewer", serde_json::json!(true))]);
        let off = switched_off(&["ext:viewer.action.play"]);
        assert_eq!(ext_bits(&m, &on, &off), UiPart::Play.bit() | UiPart::NavDownloads.bit(), "the other extension still hides Play");
        let off = switched_off(&["ext:viewer.action.play", "ext:lean.action.play", "ext:viewer.nav.downloads"]);
        assert_eq!(ext_bits(&m, &on, &off), 0);
    }

    #[test]
    fn an_extension_that_is_not_running_hides_nothing() {
        // Turned off, removed, stopped or in safe mode: not among the manifests.
        assert_eq!(ext_bits(&[], &snapshot(&[("viewer.viewer", serde_json::json!(true))]), &BTreeMap::new()), 0);
    }

    #[test]
    fn the_set_answers_for_widgets_pages_and_sections() {
        let set = Hidden::of(&[UiPart::Overview, UiPart::CardTitle, UiPart::NavStores, UiPart::Install]);
        assert!(set.widget("game.overview") && set.widget("card.title"));
        assert!(!set.widget("game.details") && !set.widget("search.box") && !set.widget("action.install"));
        assert!(set.primary(false) && !set.primary(true));
        assert!(set.page(Page::Epic) && set.page(Page::Steam) && !set.page(Page::Downloads) && !set.page(Page::Settings));
        let shown = set.sections(Sections::DEFAULT);
        assert!(!shown.shown(Section::Overview) && shown.shown(Section::Details));
        assert!(!shown.shown(Section::Media), "what the user turned off stays off");
        assert_eq!(Hidden::default().sections(Sections::DEFAULT), Sections::DEFAULT);
        assert!(!Hidden::default().any() && !Hidden::default().widget("game.overview"));
    }

    #[test]
    fn the_theme_and_the_extensions_add_up_and_a_change_moves_the_epoch() {
        // The only test that touches the app's set; it leaves it empty.
        let before = epoch();
        set_theme(&[UiPart::CardCaption]);
        assert_ne!(epoch(), before);
        let same = epoch();
        set_theme(&[UiPart::CardCaption]);
        assert_eq!(epoch(), same, "an unchanged set keeps its epoch");
        EXT_BITS.store(UiPart::CardStatusDot.bit(), Ordering::Release);
        publish();
        assert_eq!(now(), Hidden::of(&[UiPart::CardCaption, UiPart::CardStatusDot]));
        set_theme(&[]);
        EXT_BITS.store(0, Ordering::Release);
        publish();
        assert!(!any());
    }
}
