//! The System of an emulator profile, as the emulator dialogs pick it (Scan
//! ROMs' quick add, a profile in the emulator editor, desktop and console):
//! every system the app knows, under its maker and by the name the Collection
//! and Smart Categories give it, "Detect automatically", and a name of the
//! user's own for a system the list does not have (`PICO-8`).
//!
//! A profile keeps its System as `platformId` and `platformName`
//! ([`SystemSelection::from_profile`], [`SystemSelection::apply_to`]); the
//! Collection reads them back in `collection::organize`.

use gpui_kit::SharedString;
use heronite_emulation::store::resolve_template;
use heronite_i18n::tr;
use heronite_launch::emulators::{UserEmulator, UserEmulatorProfile};
use heronite_metadata::platforms::{by_id, by_name, normalize, PLATFORMS};

use crate::collection::organize::system_names;
use crate::ui::fields::SelectOption;

/// A system of the picker's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemOption {
    /// Its platform id (`sony_playstation2`).
    pub id: &'static str,
    /// As the Collection names it (`PlayStation 2`).
    pub name: String,
    /// Its maker's heading (`Sony`).
    pub group: &'static str,
    /// What the search box also finds it by: its id, its names and short
    /// names (`ps2`), separated by spaces.
    pub keywords: String,
}

/// The makers the list is grouped by, in order: an index of [`group_label`].
fn group_of(id: &str) -> usize {
    match id {
        _ if id.starts_with("nintendo_") => 0,
        _ if id.starts_with("sony_") => 1,
        _ if id.starts_with("sega_") => 2,
        _ if id.starts_with("microsoft_xbox") => 3,
        _ if id.starts_with("atari_") => 4,
        "pc" | "pc_dos" | "pc_windows" | "microsoft_msx" => 6,
        _ if ["commodore_", "amstrad_", "sinclair_"].iter().any(|p| id.starts_with(p)) => 6,
        _ => 5,
    }
}

/// Brand names stay as they are in every language.
fn group_label(group: usize) -> &'static str {
    match group {
        0 => "Nintendo",
        1 => "Sony",
        2 => "Sega",
        3 => "Microsoft",
        4 => "Atari",
        5 => tr!("Other consoles & arcade"),
        _ => tr!("Computers"),
    }
}

/// Every system the app knows, grouped by maker (the platform table's order
/// within each), named as the Collection names it: the emulator catalog's
/// name, else the platform table's.
pub fn known_systems() -> Vec<SystemOption> {
    let names = system_names();
    let mut out: Vec<(usize, SystemOption)> = PLATFORMS
        .iter()
        .map(|p| {
            let name = names.get(p.id).cloned().unwrap_or_else(|| p.name.to_owned());
            let mut keywords = vec![p.id, name.as_str(), p.name];
            keywords.extend(p.aliases());
            let keywords = keywords.join(" ");
            let group = group_of(p.id);
            (group, SystemOption { id: p.id, name, group: group_label(group), keywords })
        })
        .collect();
    // Stable: each group keeps the table's order.
    out.sort_by_key(|(group, _)| *group);
    out.into_iter().map(|(_, o)| o).collect()
}

/// The name the Collection gives the system `id` (`None`: not one the app
/// knows).
pub fn display_name(id: &str) -> Option<String> {
    system_names().remove(id).or_else(|| by_id(id).map(|p| p.name.to_owned()))
}

/// The platform id of a system the user names that the app does not know:
/// `PICO-8` → `custom:pico8` (`other` for a name of no letters or digits).
pub fn custom_platform_id(name: &str) -> String {
    let key = normalize(name);
    if key.is_empty() {
        "other".into()
    } else {
        format!("custom:{key}")
    }
}

/// The known system `name` spells out exactly (its id, its name or the
/// Collection's name, any case and punctuation): not a short name, so `Game
/// Boy Color` stays the user's own rather than becoming Game Boy.
fn known_by_exact_name(name: &str) -> Option<&'static str> {
    let key = normalize(name);
    let names = system_names();
    PLATFORMS
        .iter()
        .find(|p| normalize(p.id) == key || normalize(p.name) == key || names.get(p.id).is_some_and(|n| normalize(n) == key))
        .map(|p| p.id)
}

fn non_empty(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

fn is_other(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("other")
}

/// The System a profile is set to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SystemSelection {
    /// None: the Collection works it out for each game (ROM, folder, record).
    #[default]
    Auto,
    /// One of [`known_systems`], by id.
    Known(&'static str),
    /// A system the app does not know, by the user's name for it.
    Custom(String),
}

impl SystemSelection {
    /// The System `profile` is set to, read as the Collection reads it (a
    /// catalog profile's unset fields are its catalog definition's, given
    /// its `emulator`).
    pub fn from_profile(emulator: Option<&UserEmulator>, profile: &UserEmulatorProfile) -> Self {
        let (id, name) = match emulator {
            Some(e) => {
                let t = resolve_template(e, profile);
                (t.platform_id, t.platform_name)
            }
            None => (profile.platform_id.clone(), profile.platform_name.clone()),
        };
        let name = non_empty(name.as_deref());
        match non_empty(id.as_deref()).filter(|id| !is_other(id)) {
            Some(id) => match by_id(id) {
                Some(p) => Self::Known(p.id),
                // An opaque id (`custom:pico8`) is its configured name.
                None => name.map_or(Self::Auto, |n| Self::Custom(n.to_owned())),
            },
            // Older profiles name their system without an id.
            None => match name {
                Some(n) => match by_name(n) {
                    Some(p) => Self::Known(p.id),
                    None if is_other(n) => Self::Auto,
                    None => Self::Custom(n.to_owned()),
                },
                None => Self::Auto,
            },
        }
    }

    /// Sets `profile`'s `platformId` and `platformName` to this System. A
    /// custom name that spells out a known system is that system; one left
    /// as it was keeps the id it had.
    pub fn apply_to(&self, profile: &mut UserEmulatorProfile) {
        let (id, name) = match self {
            Self::Auto => ("other".to_owned(), "Other".to_owned()),
            Self::Known(id) => ((*id).to_owned(), display_name(id).unwrap_or_else(|| (*id).to_owned())),
            Self::Custom(name) => {
                let name = name.trim();
                if name.is_empty() || is_other(name) {
                    return Self::Auto.apply_to(profile);
                }
                if let Some(id) = known_by_exact_name(name) {
                    return Self::Known(id).apply_to(profile);
                }
                let unchanged = non_empty(profile.platform_name.as_deref()) == Some(name);
                let opaque = non_empty(profile.platform_id.as_deref()).filter(|id| !is_other(id) && by_id(id).is_none());
                match opaque.filter(|_| unchanged) {
                    Some(id) => (id.to_owned(), name.to_owned()),
                    None => (custom_platform_id(name), name.to_owned()),
                }
            }
        };
        profile.platform_id = Some(id);
        profile.platform_name = Some(name);
    }

    /// How the closed picker reads.
    pub fn label(&self) -> String {
        match self {
            Self::Auto => tr!("Detect automatically").to_owned(),
            Self::Known(id) => display_name(id).unwrap_or_else(|| (*id).to_owned()),
            // Picked, not named yet: the picker still reads "Custom…".
            Self::Custom(name) if name.trim().is_empty() => tr!("Custom…").to_owned(),
            Self::Custom(name) => name.trim().to_owned(),
        }
    }

    /// This selection, with a custom one named `name` (what its name field
    /// reads now).
    pub fn named(&self, name: &str) -> Self {
        match self {
            Self::Custom(_) => Self::Custom(name.trim().to_owned()),
            other => other.clone(),
        }
    }
}

/// What the entry at `index` of [`build_select_options`] picks: `None` for
/// "Custom…", whose name the caller asks for.
pub fn selection_at(index: usize) -> Option<SystemSelection> {
    match index {
        0 => Some(SystemSelection::Auto),
        i => known_systems().get(i - 1).map(|o| SystemSelection::Known(o.id)),
    }
}

/// What picking the entry at `index` of [`build_select_options`] selects,
/// given the text searched for (`search`) and the custom name typed so far
/// (`name`); with the text to put in the custom name field, when it changes.
/// "Custom…" picked while searching for a system the list lacks takes that
/// text as its name, unless one is typed already.
pub fn pick(index: usize, search: &str, name: &str) -> (SystemSelection, Option<String>) {
    if let Some(selection) = selection_at(index) {
        return (selection, None);
    }
    let (search, name) = (search.trim(), name.trim());
    if name.is_empty() && !search.is_empty() {
        (SystemSelection::Custom(search.to_owned()), Some(search.to_owned()))
    } else {
        (SystemSelection::Custom(name.to_owned()), None)
    }
}

/// The index of `selection` in [`build_select_options`] (and in
/// [`choice_labels`]).
pub fn index_of(selection: &SystemSelection) -> usize {
    match selection {
        SystemSelection::Auto => 0,
        SystemSelection::Known(id) => known_systems().iter().position(|o| o.id == *id).map_or(0, |i| i + 1),
        SystemSelection::Custom(_) => custom_index(),
    }
}

/// The entries of [`build_select_options`] as console mode's ◀ ▶ choice
/// names them.
pub fn choice_labels() -> Vec<SharedString> {
    let mut labels = vec![SharedString::from(tr!("Detect automatically"))];
    labels.extend(known_systems().into_iter().map(|o| SharedString::from(o.name)));
    labels.push(tr!("Custom…").into());
    labels
}

/// The index of "Custom…" in [`build_select_options`].
pub fn custom_index() -> usize {
    PLATFORMS.len() + 1
}

/// The closed picker's label and its menu for `select_menu_field`: `0`
/// "Detect automatically", `1..=N` [`known_systems`], last "Custom…" (kept
/// whatever is searched, so a system the list lacks can still be named).
pub fn build_select_options(selected: &SystemSelection) -> (String, Vec<SelectOption>) {
    let mut options = vec![SelectOption {
        label: tr!("Detect automatically").into(),
        selected: *selected == SystemSelection::Auto,
        ..Default::default()
    }];
    options.extend(known_systems().into_iter().map(|o| SelectOption {
        selected: *selected == SystemSelection::Known(o.id),
        label: o.name.into(),
        group: Some(o.group.into()),
        keywords: Some(o.keywords.into()),
        ..Default::default()
    }));
    let (custom, note) = match selected {
        SystemSelection::Custom(name) => (true, Some(name.trim()).filter(|n| !n.is_empty()).map(|n| SharedString::from(n.to_owned()))),
        _ => (false, None),
    };
    options.push(SelectOption {
        label: tr!("Custom…").into(),
        selected: custom,
        group: Some(tr!("Custom").into()),
        note,
        always_match: true,
        ..Default::default()
    });
    (selected.label(), options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn profile(platform_id: Option<&str>, platform_name: Option<&str>) -> UserEmulatorProfile {
        UserEmulatorProfile {
            id: "custom".into(),
            platform_id: platform_id.map(str::to_owned),
            platform_name: platform_name.map(str::to_owned),
            ..Default::default()
        }
    }

    fn applied(selection: SystemSelection, mut p: UserEmulatorProfile) -> (Option<String>, Option<String>) {
        selection.apply_to(&mut p);
        (p.platform_id, p.platform_name)
    }

    fn pair(id: &str, name: &str) -> (Option<String>, Option<String>) {
        (Some(id.into()), Some(name.into()))
    }

    #[test]
    fn every_known_platform_is_listed_once_under_its_maker_by_its_collection_name() {
        let systems = known_systems();
        assert_eq!(systems.len(), PLATFORMS.len());
        assert_eq!(systems.iter().map(|o| o.id).collect::<HashSet<_>>().len(), PLATFORMS.len());
        let names = system_names();
        for o in &systems {
            let expected = names.get(o.id).cloned().unwrap_or_else(|| by_id(o.id).unwrap().name.to_owned());
            assert_eq!(o.name, expected, "{}", o.id);
            assert_eq!(display_name(o.id).as_deref(), Some(o.name.as_str()));
        }
        // Each maker's systems sit together, in the makers' order.
        let groups: Vec<_> = systems.iter().map(|o| o.group).collect();
        let mut order: Vec<&str> = groups.clone();
        order.dedup();
        assert_eq!(order, ["Nintendo", "Sony", "Sega", "Microsoft", "Atari", tr!("Other consoles & arcade"), tr!("Computers")]);
        let group = |id: &str| systems.iter().find(|o| o.id == id).unwrap().group;
        assert_eq!(group("nintendo_super_nes"), "Nintendo");
        assert_eq!(group("sony_playstation2"), "Sony");
        assert_eq!(group("sega_dreamcast"), "Sega");
        assert_eq!(group("microsoft_xbox360"), "Microsoft");
        assert_eq!(group("atari_lynx"), "Atari");
        assert_eq!(group("arcade"), tr!("Other consoles & arcade"));
        assert_eq!(group("nec_turbografx_16"), tr!("Other consoles & arcade"));
        assert_eq!(group("microsoft_msx"), tr!("Computers"));
        assert_eq!(group("commodore_amiga"), tr!("Computers"));
        assert_eq!(group("pc_dos"), tr!("Computers"));
        // Within a maker, the table's order.
        let nintendo: Vec<_> = PLATFORMS.iter().filter(|p| p.id.starts_with("nintendo_")).map(|p| p.id).collect();
        assert_eq!(systems.iter().filter(|o| o.group == "Nintendo").map(|o| o.id).collect::<Vec<_>>(), nintendo);
    }

    #[test]
    fn the_names_match_the_collections_and_short_names_are_keywords() {
        assert_eq!(display_name("nintendo_super_nes").as_deref(), Some("Super Nintendo"));
        assert_eq!(display_name("sega_cd").as_deref(), Some("Sega CD"));
        assert_eq!(display_name("custom:pico8"), None);
        let systems = known_systems();
        let keywords = |id: &str| systems.iter().find(|o| o.id == id).unwrap().keywords.clone();
        for (id, short) in [
            ("sony_playstation2", "ps2"),
            ("nintendo_super_nes", "snes"),
            ("sega_genesis", "md"),
            ("nec_turbografx_16", "tg16"),
            ("sega_dreamcast", "dc"),
            ("nintendo_64", "n64"),
        ] {
            assert!(keywords(id).split(' ').any(|k| k == short), "{id}: {short}");
            assert!(keywords(id).contains(id));
        }
        // The table's own name is found even where the Collection's differs.
        assert!(keywords("nintendo_super_nes").contains("Super Nintendo Entertainment System"));
    }

    #[test]
    fn custom_ids_are_normalized_names() {
        assert_eq!(custom_platform_id("PICO-8"), "custom:pico8");
        assert_eq!(custom_platform_id("  My Arcade "), "custom:myarcade");
        assert_eq!(custom_platform_id("Game Boy Color"), "custom:gameboycolor");
        assert_eq!(custom_platform_id(" -- "), "other");
        assert_eq!(custom_platform_id(""), "other");
    }

    #[test]
    fn a_profile_reads_as_the_collection_reads_it() {
        use SystemSelection::*;
        for (id, name, expected) in [
            (Some("sony_playstation2"), Some("PlayStation 2"), Known("sony_playstation2")),
            // The id wins over a stale label.
            (Some("sega_saturn"), Some("Other"), Known("sega_saturn")),
            (Some("custom:pico8"), Some("  PICO-8 "), Custom("PICO-8".into())),
            (Some("nintendo_gameboycolor"), Some("Game Boy Color"), Custom("Game Boy Color".into())),
            (Some("custom:pico8"), Some("  "), Auto),
            (Some("custom:pico8"), None, Auto),
            (Some("other"), Some("Sega Saturn"), Known("sega_saturn")),
            (None, Some("ps2"), Known("sony_playstation2")),
            (Some(" "), Some("My Arcade"), Custom("My Arcade".into())),
            (Some("other"), Some("  My Arcade  "), Custom("My Arcade".into())),
            (Some("other"), Some("Other"), Auto),
            (Some("other"), Some("OTHER"), Auto),
            (Some("other"), None, Auto),
            (None, None, Auto),
        ] {
            assert_eq!(SystemSelection::from_profile(None, &profile(id, name)), expected, "{id:?} {name:?}");
        }
    }

    #[test]
    fn a_catalog_profile_reads_its_definitions_unset_fields() {
        let emulator = UserEmulator { id: "one".into(), definition_id: "dolphin".into(), ..Default::default() };
        let wii = UserEmulatorProfile { id: "first".into(), definition_profile_id: Some("wii".into()), ..Default::default() };
        assert_eq!(SystemSelection::from_profile(Some(&emulator), &wii), SystemSelection::Known("nintendo_wii"));
        assert_eq!(SystemSelection::from_profile(None, &wii), SystemSelection::Auto);
        // Set to detect: stays so, the catalog's system notwithstanding.
        let mut auto = wii.clone();
        SystemSelection::Auto.apply_to(&mut auto);
        assert_eq!(SystemSelection::from_profile(Some(&emulator), &auto), SystemSelection::Auto);
        let resolved = resolve_template(&emulator, &auto);
        assert_eq!((resolved.platform_id.as_deref(), resolved.platform_name.as_deref()), (Some("other"), Some("Other")));
    }

    #[test]
    fn applying_writes_the_id_and_the_collections_name() {
        use SystemSelection::*;
        let before = || profile(Some("sega_saturn"), Some("Sega Saturn"));
        assert_eq!(applied(Auto, before()), pair("other", "Other"));
        assert_eq!(applied(Known("sony_playstation2"), before()), pair("sony_playstation2", "PlayStation 2"));
        assert_eq!(applied(Known("nintendo_super_nes"), before()), pair("nintendo_super_nes", "Super Nintendo"));
        assert_eq!(applied(Custom("  PICO-8 ".into()), before()), pair("custom:pico8", "PICO-8"));
        for blank in ["", "  ", "other", " Other "] {
            assert_eq!(applied(Custom(blank.into()), before()), pair("other", "Other"), "{blank:?}");
        }
        // A name spelling out a known system is that system; a short name or
        // a near one is the user's own.
        assert_eq!(applied(Custom("playstation 2".into()), before()), pair("sony_playstation2", "PlayStation 2"));
        assert_eq!(applied(Custom("Super Nintendo".into()), before()), pair("nintendo_super_nes", "Super Nintendo"));
        assert_eq!(applied(Custom("Game Boy Color".into()), before()), pair("custom:gameboycolor", "Game Boy Color"));
        // An unchanged name keeps its opaque id; a renamed one gets its own.
        let gbc = || profile(Some("nintendo_gameboycolor"), Some("Game Boy Color"));
        assert_eq!(applied(Custom("Game Boy Color".into()), gbc()), pair("nintendo_gameboycolor", "Game Boy Color"));
        assert_eq!(applied(Custom("GBC".into()), gbc()), pair("custom:gbc", "GBC"));
        assert_eq!(applied(Custom("My Arcade".into()), profile(Some("other"), Some("My Arcade"))), pair("custom:myarcade", "My Arcade"));
    }

    #[test]
    fn every_selection_round_trips_through_a_profile() {
        use SystemSelection::*;
        let mut all = vec![Auto, Custom("PICO-8".into()), Custom("Game Boy Color".into()), Custom("My Arcade".into())];
        all.extend(known_systems().into_iter().map(|o| Known(o.id)));
        for selection in all {
            let mut p = profile(Some("other"), Some("Other"));
            selection.apply_to(&mut p);
            assert_eq!(SystemSelection::from_profile(None, &p), selection);
            let name = if selection == Auto { "Other".to_owned() } else { selection.label() };
            assert_eq!(p.platform_name, Some(name));
        }
    }

    #[test]
    fn the_menu_lists_auto_the_systems_and_custom_last() {
        let systems = known_systems();
        let (label, options) = build_select_options(&SystemSelection::Auto);
        assert_eq!(label, tr!("Detect automatically"));
        assert_eq!(options.len(), systems.len() + 2);
        assert_eq!(custom_index(), options.len() - 1);
        assert!(options[0].selected);
        assert_eq!(options.iter().filter(|o| o.selected).count(), 1);
        for (i, o) in systems.iter().enumerate() {
            assert_eq!(options[i + 1].label.as_ref(), o.name);
            assert_eq!(options[i + 1].group.as_deref(), Some(o.group));
            assert_eq!(selection_at(i + 1), Some(SystemSelection::Known(o.id)));
        }
        assert_eq!(selection_at(0), Some(SystemSelection::Auto));
        assert_eq!(selection_at(custom_index()), None);
        let custom = &options[custom_index()];
        assert_eq!(custom.label.as_ref(), tr!("Custom…"));
        assert!(custom.always_match && !custom.selected);

        let (label, options) = build_select_options(&SystemSelection::Known("sony_playstation2"));
        assert_eq!(label, "PlayStation 2");
        let selected: Vec<_> = options.iter().filter(|o| o.selected).map(|o| o.label.to_string()).collect();
        assert_eq!(selected, ["PlayStation 2"]);

        let (label, options) = build_select_options(&SystemSelection::Custom(" PICO-8 ".into()));
        assert_eq!(label, "PICO-8");
        assert!(options[custom_index()].selected);
        assert_eq!(options[custom_index()].note.as_deref(), Some("PICO-8"));
        assert_eq!(options.iter().filter(|o| o.selected).count(), 1);

        // "Custom…" picked before a name is typed: the select still reads it.
        for blank in ["", "   "] {
            let (label, options) = build_select_options(&SystemSelection::Custom(blank.into()));
            assert_eq!(label, tr!("Custom…"));
            assert!(options[custom_index()].selected);
            assert_eq!(options[custom_index()].note, None);
        }
    }

    #[test]
    fn the_console_choice_lists_the_menus_entries() {
        use SystemSelection::*;
        let (_, options) = build_select_options(&Auto);
        let labels = choice_labels();
        assert_eq!(labels.len(), options.len());
        assert!(labels.iter().zip(&options).all(|(l, o)| *l == o.label));
        for (i, _) in labels.iter().enumerate() {
            let selection = selection_at(i).unwrap_or(Custom("PICO-8".into()));
            assert_eq!(index_of(&selection), i);
        }
        assert_eq!(index_of(&Custom(String::new())), custom_index());
    }

    #[test]
    fn picking_custom_names_it_after_the_search() {
        use SystemSelection::*;
        assert_eq!(pick(0, "pico", ""), (Auto, None));
        assert_eq!(pick(1, "", "PICO-8"), (selection_at(1).unwrap(), None));
        let custom = custom_index();
        assert_eq!(pick(custom, "  PICO-8 ", ""), (Custom("PICO-8".into()), Some("PICO-8".into())));
        // A name typed already stays.
        assert_eq!(pick(custom, "pico", " My Arcade "), (Custom("My Arcade".into()), None));
        assert_eq!(pick(custom, "  ", ""), (Custom(String::new()), None));
        assert_eq!(Custom("old".into()).named(" New "), Custom("New".into()));
        assert_eq!(Known("sega_saturn").named("New"), Known("sega_saturn"));
        assert_eq!(Auto.named("New"), Auto);
    }

    #[test]
    fn searching_finds_short_names_and_always_offers_custom() {
        let (_, options) = build_select_options(&SystemSelection::Auto);
        let found = |query: &str| options.iter().filter(|o| o.matches(query)).map(|o| o.label.to_string()).collect::<Vec<_>>();
        let ps2 = found("ps2");
        assert!(ps2.contains(&"PlayStation 2".to_owned()), "{ps2:?}");
        assert!(!ps2.contains(&"PlayStation".to_owned()) && !ps2.contains(&"PlayStation 3".to_owned()), "{ps2:?}");
        assert_eq!(ps2.last().map(String::as_str), Some(tr!("Custom…")));
        assert!(found("snes").contains(&"Super Nintendo".to_owned()));
        assert!(found("tg16").contains(&display_name("nec_turbografx_16").unwrap()));
        assert!(found("md").contains(&display_name("sega_genesis").unwrap()));
        assert!(found("sony").contains(&"PlayStation".to_owned()), "by the maker's heading");
        // A system the list lacks: only "Custom…" is left to pick.
        assert_eq!(found("pico-8"), [tr!("Custom…")]);
        assert_eq!(found("").len(), options.len());
    }
}
