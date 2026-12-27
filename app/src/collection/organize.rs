use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use heronite_data::install_size::{parse_store_size, rom_bytes, SizeCache};
use heronite_data::models::LocalGameMeta;
use heronite_data::organize::{GameExtras, Organize};
use heronite_data::protondb::{ProtonDbRatings, ProtonDbTier};
use heronite_data::{CollectionGame, DataPaths, Library};
use heronite_emulation::store::resolve_template;
use heronite_launch::emulators::{UserEmulator, UserEmulatorProfile};
use heronite_launch::settings::GlobalSettings;
use heronite_launch::steam::SteamLocator;
use heronite_launch::SystemProbe;
use heronite_metadata::platforms::{by_id, by_name, resolve, Platform};

pub(super) fn game_extras(lib: &Library, paths: &DataPaths, cache: &Path) -> GameExtras {
    let added = heronite_data::added::sync(paths, &lib.games);
    let systems = Systems::load(&lib.paths);
    let locator = std::cell::OnceCell::new();
    let walked = SizeCache::load(cache);
    let protondb = ProtonDbRatings::load(paths, heronite_data::source_prefs::protondb_library_on(&lib.settings.metadata));
    let mut extras = GameExtras { added, protondb, ..Default::default() };
    for g in &lib.games {
        systems.add_game(g, &mut extras);
        if !g.installed {
            continue;
        }
        let steam = || Some(locator.get_or_init(|| SteamLocator::detect(&GlobalSettings::load(paths), &SystemProbe)));
        if let Some(bytes) = size_of(g, steam, &walked).filter(|b| *b > 0) {
            extras.sizes.insert(g.key.clone(), bytes);
        }
    }
    extras
}

/// The filter and smart category menus share tier order, including empty tiers and unrated games.
pub(crate) fn protondb_counts(lib: &Library, org: &Organize) -> impl Iterator<Item = (Option<ProtonDbTier>, usize)> {
    let mut counts = HashMap::new();
    for game in &lib.games {
        *counts.entry(org.protondb(game)).or_default() += 1;
    }
    ProtonDbTier::ALL.into_iter().map(Some).chain([None]).map(move |tier| (tier, counts.get(&tier).copied().unwrap_or(0)))
}

pub(crate) fn system_extras(lib: &Library) -> GameExtras {
    let systems = Systems::load(&lib.paths);
    let mut extras = GameExtras::default();
    for g in &lib.games {
        systems.add_game(g, &mut extras);
    }
    extras
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedSystem {
    id: String,
    name: String,
}

impl ResolvedSystem {
    fn new(id: &str, name: &str) -> Self {
        Self { id: id.into(), name: name.into() }
    }

    fn other() -> Self {
        Self::new("other", "Other")
    }
}

struct Systems {
    names: HashMap<String, String>,
    profiles: HashMap<String, HashMap<String, ResolvedSystem>>,
    emulators: HashMap<String, String>,
}

impl Systems {
    fn load(paths: &DataPaths) -> Self {
        Self::new(heronite_emulation::store::list_user_emulators(paths).unwrap_or_default())
    }

    fn new(emulators: Vec<UserEmulator>) -> Self {
        let mut systems = Self { names: system_names(), profiles: HashMap::new(), emulators: HashMap::new() };
        let mut seen_emulators = HashSet::new();
        for e in emulators.into_iter().filter(|e| !e.id.trim().is_empty()) {
            // A duplicate instance or profile id makes an exact link ambiguous,
            // even if one of the entries has no useful system.
            if !seen_emulators.insert(e.id.clone()) {
                systems.profiles.remove(&e.id);
                systems.emulators.remove(&e.id);
                continue;
            }
            if let Some(name) = non_empty(Some(&e.name)) {
                systems.emulators.insert(e.id.clone(), name.to_owned());
            }
            let mut seen_profiles = HashSet::new();
            let mut profiles = HashMap::new();
            for p in e.profiles.iter().filter(|p| !p.id.trim().is_empty()) {
                if !seen_profiles.insert(p.id.clone()) {
                    profiles.remove(&p.id);
                    continue;
                }
                if let Some(system) = systems.profile_system(&e, p) {
                    profiles.insert(p.id.clone(), system);
                }
            }
            systems.profiles.insert(e.id, profiles);
        }
        systems
    }

    // The catalog's name, else the platform table's (`sega_cd` has no
    // emulator in the catalog but a profile can still name it).
    fn platform_system(&self, p: &Platform) -> ResolvedSystem {
        ResolvedSystem::new(p.id, self.names.get(p.id).map_or(p.name, String::as_str))
    }

    fn recognized(&self, id: &str) -> Option<ResolvedSystem> {
        let name = self.names.get(id).map(String::as_str).or_else(|| by_id(id).map(|p| p.name))?;
        Some(ResolvedSystem::new(id, name))
    }

    fn profile_system(&self, emulator: &UserEmulator, profile: &UserEmulatorProfile) -> Option<ResolvedSystem> {
        // Like the import template, fill unset fields from this profile's
        // exact catalog definition, if it has one.
        let template = resolve_template(emulator, profile);
        if let Some(id) = concrete_id(template.platform_id.as_deref()) {
            return self.recognized(id).or_else(|| {
                // An opaque id is informative only with its own configured
                // name, not the unrelated catalog default's label.
                non_empty(profile.platform_name.as_deref()).map(|name| ResolvedSystem::new(id, name))
            });
        }
        // Older hand-made profiles can have a recognised name but no platform id.
        if let Some(p) = template.platform_name.as_deref().and_then(by_name) {
            return Some(self.platform_system(p));
        }
        // A system the app does not know, named by the user (`My Arcade`).
        let name = non_empty(profile.platform_name.as_deref())?;
        (!name.eq_ignore_ascii_case("other")).then(|| ResolvedSystem::new("other", name))
    }

    fn add_game(&self, g: &CollectionGame, extras: &mut GameExtras) {
        if g.launch_kind.as_deref() != Some("emulator") && !is_listed_system(g) {
            return;
        }
        let record = g.metadata.as_deref().map_or(&[][..], |m| m.platforms.as_slice());
        let system = g.meta.as_deref().map_or_else(ResolvedSystem::other, |meta| self.system_of(meta, record));
        extras.systems.insert(g.key.clone(), system.name);
        extras.system_ids.insert(g.key.clone(), system.id);
        if let Some(emulator) = g.meta.as_deref().and_then(|meta| self.emulator_of(meta)) {
            extras.emulators.insert(g.key.clone(), emulator.to_owned());
        }
    }

    fn system_of(&self, meta: &LocalGameMeta, record: &[String]) -> ResolvedSystem {
        let linked = meta.emulator_id.as_deref().zip(meta.emulator_profile_id.as_deref()).and_then(|(e, p)| self.profiles.get(e)?.get(p));
        if let Some(system) = linked {
            return system.clone();
        }
        if let Some(system) = concrete_id(meta.platform_id.as_deref()).and_then(|id| self.recognized(id)) {
            return system;
        }
        resolve(meta, record).map_or_else(ResolvedSystem::other, |p| self.platform_system(p))
    }

    fn emulator_of<'a>(&'a self, meta: &'a LocalGameMeta) -> Option<&'a str> {
        let live = meta.emulator_id.as_deref().and_then(|id| self.emulators.get(id)).map(String::as_str);
        live.or_else(|| non_empty(meta.emulator_name.as_deref()))
    }
}

/// A game a store extension lists for a system Heronite does not start it on (a PlayStation game): its
/// overlay names the system (`platformId`) as an emulated game's does.
pub(super) fn is_listed_system(g: &CollectionGame) -> bool {
    g.meta.as_deref().is_some_and(|m| m.source.starts_with("ext:") && concrete_id(m.platform_id.as_deref()).is_some())
}

fn concrete_id(id: Option<&str>) -> Option<&str> {
    id.filter(|id| !id.trim().is_empty() && *id != "other")
}

/// `text` trimmed, `None` when blank.
fn non_empty(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

/// Platform id → name, from the emulator catalog.
pub(crate) fn system_names() -> HashMap<String, String> {
    heronite_emulation::catalog::emulator_definitions()
        .iter()
        .flat_map(|d| d.profiles.iter())
        .map(|p| (p.platform_id.clone(), p.platform_name.clone()))
        .collect()
}

fn size_of<'a>(g: &CollectionGame, steam: impl FnOnce() -> Option<&'a SteamLocator>, walked: &SizeCache) -> Option<u64> {
    if let Some(bytes) = g.install_size().and_then(parse_store_size) {
        return Some(bytes);
    }
    let meta = g.meta.as_deref();
    if g.launch_kind.as_deref() == Some("emulator") {
        let roms: Vec<PathBuf> = meta
            .and_then(|m| m.selected_rom_path.as_deref())
            .into_iter()
            .chain(meta.and_then(|m| m.roms.as_ref()).into_iter().flatten().map(|r| r.path.as_str()))
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .collect();
        return Some(rom_bytes(&roms));
    }
    if g.launch_kind.as_deref() == Some("steam-uri") {
        return g.steam_app_id.as_deref().and_then(|id| steam()?.size_on_disk(id));
    }
    let dir = [g.install_path(), g.game.install.install_path.as_deref()]
        .into_iter()
        .flatten()
        .map(|p| Path::new(p.trim()))
        .find(|p| p.is_absolute())?;
    walked.get(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::models::{LocalGameMeta, LocalGameRom};
    use serde_json::json;

    #[test]
    fn protondb_menus_keep_empty_tiers_in_order_and_count_unrated_last() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        heronite_data::json_store::write(
            &paths.sideload_library(),
            &json!({"games": [
                {"runner":"sideload","app_name":"rated","title":"Rated"},
                {"runner":"sideload","app_name":"missing","title":"Missing"}
            ]}),
        )
        .unwrap();
        heronite_data::json_store::write(
            &paths.local_meta(),
            &json!({"games":{"rated":{"appName":"rated","runner":"sideload","steamAppId":"42"}}}),
        )
        .unwrap();
        let lib = Library::load(&paths).unwrap();
        let extras = GameExtras { protondb: ProtonDbRatings::from_map([(42, ProtonDbTier::Gold)].into()), ..Default::default() };
        let org = Organize { extras: Some(&extras), ..Default::default() };
        let (tiers, counts): (Vec<_>, Vec<_>) = protondb_counts(&lib, &org).unzip();
        assert_eq!(tiers[..7], ProtonDbTier::ALL.map(Some));
        assert_eq!(tiers[7], None);
        assert_eq!(counts, [0, 0, 1, 0, 0, 0, 0, 1]);
    }

    fn rom(platform_id: &str, path: &str) -> LocalGameMeta {
        LocalGameMeta {
            platform_id: Some(platform_id.into()),
            emulator_name: Some("Ymir".into()),
            roms: Some(vec![LocalGameRom { name: None, path: path.into(), extra: Default::default() }]),
            ..Default::default()
        }
    }

    #[test]
    fn platforms_resolve_from_the_id_then_the_record() {
        let systems = Systems::new(vec![]);
        for (id, record, want) in [
            ("other", "Sega Saturn", ResolvedSystem::new("sega_saturn", "Sega Saturn")),
            ("other", "", ResolvedSystem::other()),
            ("sega_saturn", "", ResolvedSystem::new("sega_saturn", "Sega Saturn")),
            ("sega_cd", "", ResolvedSystem::new("sega_cd", "Sega CD")),
            ("other", "Super Nintendo Entertainment System", ResolvedSystem::new("nintendo_super_nes", "Super Nintendo")),
        ] {
            let record: Vec<String> = [record].iter().filter(|r| !r.is_empty()).map(|r| r.to_string()).collect();
            assert_eq!(systems.system_of(&rom(id, "/games/roms/x.chd"), &record), want, "{id} {record:?}");
        }
    }

    fn profile(id: &str, platform_id: Option<&str>, name: &str) -> UserEmulatorProfile {
        UserEmulatorProfile {
            id: id.into(),
            platform_id: platform_id.map(str::to_owned),
            platform_name: Some(name.into()),
            ..Default::default()
        }
    }

    fn player(id: &str, profiles: Vec<UserEmulatorProfile>) -> UserEmulator {
        UserEmulator { id: id.into(), name: "My Player".into(), definition_id: "custom".into(), profiles, ..Default::default() }
    }

    fn linked_rom(snapshot: Option<&str>, path: &str, emulator: Option<&str>, profile: Option<&str>) -> LocalGameMeta {
        LocalGameMeta {
            platform_id: snapshot.map(str::to_owned),
            emulator_name: Some("My Player".into()),
            emulator_id: emulator.map(str::to_owned),
            emulator_profile_id: profile.map(str::to_owned),
            ..rom("other", path)
        }
    }

    fn conflicting_platforms() -> Vec<String> {
        ["Sega Saturn", "PlayStation", "Windows"].map(str::to_owned).to_vec()
    }

    #[test]
    fn unresolved_snapshots_follow_the_exact_instance_and_profile() {
        let systems = Systems::new(vec![
            player(
                "one",
                vec![profile("first", Some("sony_playstation2"), "PlayStation 2"), profile("custom", Some("sega_saturn"), "Other")],
            ),
            player("two", vec![profile("custom", Some("other"), "PlayStation")]),
            player("three", vec![profile("custom", None, "ps2")]),
            player("four", vec![profile("custom", Some(" "), "ps2")]),
        ]);
        let record = conflicting_platforms();
        for snapshot in [None, Some(""), Some("  "), Some("other"), Some("unrecognized-id")] {
            for (emulator, id, name) in [
                ("one", "sega_saturn", "Sega Saturn"),
                ("two", "sony_playstation", "PlayStation"),
                ("three", "sony_playstation2", "PlayStation 2"),
                ("four", "sony_playstation2", "PlayStation 2"),
            ] {
                let meta = linked_rom(snapshot, "/roms/dreamcast/x.chd", Some(emulator), Some("custom"));
                assert_eq!(systems.system_of(&meta, &record), ResolvedSystem::new(id, name));
            }
        }
    }

    #[test]
    fn unset_catalog_profile_fields_use_that_profiles_import_template() {
        let systems = Systems::new(vec![UserEmulator {
            id: "one".into(),
            definition_id: "dolphin".into(),
            profiles: vec![
                UserEmulatorProfile { id: "first".into(), definition_profile_id: Some("gamecube".into()), ..Default::default() },
                UserEmulatorProfile { id: "second".into(), definition_profile_id: Some("wii".into()), ..Default::default() },
            ],
            ..Default::default()
        }]);
        let record = conflicting_platforms();
        let mut meta = linked_rom(None, "/roms/saturn/Example.chd", Some("one"), Some("second"));
        assert_eq!(systems.system_of(&meta, &record), ResolvedSystem::new("nintendo_wii", "Nintendo Wii"));
        meta.emulator_profile_id = Some("wii".into());
        assert_eq!(systems.system_of(&meta, &record), ResolvedSystem::new("sega_saturn", "Sega Saturn"));
    }

    #[test]
    fn the_linked_profile_wins_over_a_stale_snapshot_and_other_hints() {
        let systems = Systems::new(vec![player(
            "one",
            vec![profile("custom", Some("sony_playstation"), "PlayStation"), profile("detect", Some("other"), "Other")],
        )]);
        let record = conflicting_platforms();
        for id in ["sega_saturn", "nintendo_super_nes", "other", "unrecognized-id"] {
            let meta = linked_rom(Some(id), "/roms/ps2/x.chd", Some("one"), Some("custom"));
            assert_eq!(systems.system_of(&meta, &record), ResolvedSystem::new("sony_playstation", "PlayStation"));
        }
        for (emulator, profile) in [("one", "detect"), ("one", "deleted"), ("deleted", "custom")] {
            for (id, expected) in [("sega_saturn", "Sega Saturn"), ("nintendo_super_nes", "Super Nintendo")] {
                let meta = linked_rom(Some(id), "/roms/ps2/x.chd", Some(emulator), Some(profile));
                assert_eq!(systems.system_of(&meta, &record), ResolvedSystem::new(id, expected));
            }
        }
    }

    #[test]
    fn editing_a_profiles_system_moves_its_games() {
        let record = conflicting_platforms();
        let meta = linked_rom(Some("sony_playstation"), "/roms/Example.chd", Some("one"), Some("custom"));
        for (id, name, expected) in [
            (Some("sony_playstation"), "PlayStation", ResolvedSystem::new("sony_playstation", "PlayStation")),
            (Some("sony_playstation2"), "PlayStation 2", ResolvedSystem::new("sony_playstation2", "PlayStation 2")),
            (Some("sega_saturn"), "Sega Saturn", ResolvedSystem::new("sega_saturn", "Sega Saturn")),
            (Some("custom:pico8"), "PICO-8", ResolvedSystem::new("custom:pico8", "PICO-8")),
            (Some("other"), "Other", ResolvedSystem::new("sony_playstation", "PlayStation")),
        ] {
            let systems = Systems::new(vec![player("one", vec![profile("custom", id, name)])]);
            assert_eq!(systems.system_of(&meta, &record), expected, "{id:?}");
        }
    }

    #[test]
    fn systems_the_app_does_not_know_keep_their_configured_names() {
        let systems = Systems::new(vec![player(
            "one",
            vec![
                profile("pico8", Some("custom:pico8"), "PICO-8"),
                profile("gbc", Some("custom:gameboycolor"), " Game Boy Color "),
                profile("legacy", Some("other"), "My Arcade"),
                profile("unset", None, "  My Arcade "),
                profile("known", Some("other"), "Sega Saturn"),
                profile("named-other", Some("other"), "OTHER"),
            ],
        )]);
        let record = conflicting_platforms();
        for (profile, expected) in [
            ("pico8", ResolvedSystem::new("custom:pico8", "PICO-8")),
            ("gbc", ResolvedSystem::new("custom:gameboycolor", "Game Boy Color")),
            ("legacy", ResolvedSystem::new("other", "My Arcade")),
            ("unset", ResolvedSystem::new("other", "My Arcade")),
            ("known", ResolvedSystem::new("sega_saturn", "Sega Saturn")),
            ("named-other", ResolvedSystem::new("nintendo_gameboy", "Game Boy")),
        ] {
            let meta = linked_rom(Some("other"), "/roms/Example.gbc", Some("one"), Some(profile));
            assert_eq!(systems.system_of(&meta, &record), expected, "{profile}");
        }
    }

    #[test]
    fn named_opaque_profiles_keep_both_the_id_and_configured_label() {
        let systems = Systems::new(vec![
            player(
                "one",
                vec![
                    profile("gbc", Some("nintendo_gameboycolor"), "Game Boy Color"),
                    profile("custom", Some("future-console"), "  My Console  "),
                    profile("named-other", Some("future-other"), "Other"),
                ],
            ),
            player("two", vec![profile("gbc", Some("another-console"), "Another Console")]),
        ]);
        let record = conflicting_platforms();
        for snapshot in [None, Some(""), Some("  "), Some("other"), Some("nintendo_gameboycolor"), Some("future-console")] {
            for (emulator, profile, id, name) in [
                ("one", "gbc", "nintendo_gameboycolor", "Game Boy Color"),
                ("one", "custom", "future-console", "My Console"),
                ("one", "named-other", "future-other", "Other"),
                ("two", "gbc", "another-console", "Another Console"),
            ] {
                let meta = linked_rom(snapshot, "/roms/Example.gbc", Some(emulator), Some(profile));
                assert_eq!(systems.system_of(&meta, &record), ResolvedSystem::new(id, name));
            }
        }
        let concrete = linked_rom(Some("nintendo_gameboy"), "/roms/Example.gbc", Some("one"), Some("gbc"));
        assert_eq!(systems.system_of(&concrete, &record), ResolvedSystem::new("nintendo_gameboycolor", "Game Boy Color"));
    }

    #[test]
    fn emulator_names_follow_the_live_emulator_else_the_import() {
        let named = |id: &str, name: &str| UserEmulator { name: name.into(), ..player(id, vec![]) };
        let systems = Systems::new(vec![
            named("renamed", "  RetroArch (Flatpak) "),
            named("blank", "  "),
            named("duplicate", "First"),
            named("duplicate", "Second"),
        ]);
        let meta = |emulator: Option<&str>, imported: Option<&str>| LocalGameMeta {
            emulator_id: emulator.map(str::to_owned),
            emulator_name: imported.map(str::to_owned),
            ..Default::default()
        };
        for (emulator, imported, expected) in [
            (Some("renamed"), Some("RetroArch"), Some("RetroArch (Flatpak)")),
            (Some("renamed"), None, Some("RetroArch (Flatpak)")),
            (Some("blank"), Some(" DuckStation "), Some("DuckStation")),
            (Some("duplicate"), Some("Imported"), Some("Imported")),
            (Some("deleted"), Some("Ymir"), Some("Ymir")),
            (None, Some("Ymir"), Some("Ymir")),
            (Some("deleted"), Some("  "), None),
            (None, None, None),
        ] {
            assert_eq!(systems.emulator_of(&meta(emulator, imported)), expected, "{emulator:?} {imported:?}");
        }
    }

    #[test]
    fn the_extras_name_the_emulators_of_emulated_games_only() {
        use heronite_data::json_store;
        use heronite_emulation::store::{insert_user_emulator, replace_user_emulator};

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let mut emulator = insert_user_emulator(&paths, player("player", vec![profile("custom", Some("other"), "Other")])).unwrap();
        json_store::write(
            &paths.sideload_library(),
            &json!({"games": [
                {"runner":"sideload","app_name":"linked","title":"Linked"},
                {"runner":"sideload","app_name":"gone","title":"Gone"},
                {"runner":"sideload","app_name":"native","title":"Native"}
            ]}),
        )
        .unwrap();
        json_store::write(
            &paths.local_meta(),
            &json!({"games": {
                "linked": {"appName":"linked","runner":"sideload","launchKind":"emulator","source":"emulator",
                    "emulatorId":"player","emulatorProfileId":"custom","emulatorName":"Old Name","selectedRomPath":"/roms/A.chd"},
                "gone": {"appName":"gone","runner":"sideload","launchKind":"emulator","source":"emulator",
                    "emulatorId":"deleted","emulatorProfileId":"custom","emulatorName":"Ymir","selectedRomPath":"/roms/B.chd"},
                "native": {"appName":"native","runner":"sideload","launchKind":"executable",
                    "emulatorId":"player","emulatorProfileId":"custom","emulatorName":"My Player"}
            }}),
        )
        .unwrap();
        let reload = |linked: &str| {
            let lib = Library::load(&paths).unwrap();
            let collection = game_extras(&lib, &paths, dir.path());
            assert_eq!(collection.emulators, system_extras(&lib).emulators);
            assert_eq!(
                collection.emulators,
                HashMap::from([("sideload_linked".into(), linked.into()), ("sideload_gone".into(), "Ymir".into())])
            );
        };
        reload("My Player");
        emulator.name = "RetroArch".into();
        replace_user_emulator(&paths, emulator).unwrap();
        reload("RetroArch");
        std::fs::remove_file(paths.emulators()).unwrap();
        reload("Old Name");
    }

    #[test]
    fn a_saved_profile_reclassifies_the_library_without_changing_the_game_snapshot() {
        use heronite_data::json_store;
        use heronite_emulation::store::{insert_user_emulator, replace_user_emulator};
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let mut emulator = insert_user_emulator(&paths, player("player", vec![profile("custom", Some("other"), "Other")])).unwrap();
        json_store::write(
            &paths.sideload_library(),
            &json!({"games": [
                {"runner":"sideload","app_name":"example","title":"Example"},
                {"runner":"sideload","app_name":"hint","title":"Hint"},
                {"runner":"sideload","app_name":"native","title":"Native"},
                {"runner":"sideload","app_name":"future","title":"Future"}
            ]}),
        )
        .unwrap();
        json_store::write(
            &paths.local_meta(),
            &json!({"games": {
                "example": {"appName":"example","runner":"sideload","launchKind":"emulator","source":"emulator",
                    "emulatorId":"player","emulatorProfileId":"custom","emulatorName":"My Player","platformId":"other",
                    "selectedRomPath":"/roms/Example.chd","saveStateKeys":{"slot":"saved"}},
                "hint": {"appName":"hint","runner":"sideload","launchKind":"emulator","source":"emulator",
                    "emulatorId":"player","emulatorProfileId":"missing","platformId":"other","selectedRomPath":"/roms/Hint.gba"},
                "native": {"appName":"native","runner":"sideload","launchKind":"executable",
                    "emulatorId":"player","emulatorProfileId":"custom","platformId":"other"},
                "future": {"appName":"future","runner":"sideload","launchKind":"emulator","source":"emulator",
                    "emulatorId":"player","emulatorProfileId":"custom","platformId":"future-console"}
            }}),
        )
        .unwrap();
        json_store::write(
            &paths.metadata(),
            &json!({"games":{"sideload:example":{"appName":"example","runner":"sideload","platforms":conflicting_platforms()}}}),
        )
        .unwrap();
        let files = [paths.sideload_library(), paths.local_meta(), paths.metadata()];
        let before = files.each_ref().map(|path| fs::read(path).unwrap());

        let reload = |expected_id: &str, expected_name: &str| {
            let lib = Library::load(&paths).unwrap();
            let collection = game_extras(&lib, &paths, dir.path());
            let settings = system_extras(&lib);
            assert_eq!(collection.systems, settings.systems);
            assert_eq!(collection.system_ids, settings.system_ids);
            assert_eq!(
                collection.systems,
                HashMap::from([
                    ("sideload_example".into(), expected_name.into()),
                    ("sideload_hint".into(), "Game Boy Advance".into()),
                    ("sideload_future".into(), expected_name.into()),
                ])
            );
            assert_eq!(
                collection.system_ids,
                HashMap::from([
                    ("sideload_example".into(), expected_id.into()),
                    ("sideload_hint".into(), "nintendo_gameboyadvance".into()),
                    ("sideload_future".into(), expected_id.into()),
                ])
            );
            assert_eq!(files.each_ref().map(|path| fs::read(path).unwrap()), before);
        };

        reload("other", "Other");
        for (id, name) in [
            ("sega_saturn", "Sega Saturn"),
            ("sony_playstation", "PlayStation"),
            ("sony_playstation2", "PlayStation 2"),
            ("custom:pico8", "PICO-8"),
        ] {
            emulator.profiles[0].platform_id = Some(id.into());
            emulator.profiles[0].platform_name = Some(name.into());
            emulator = replace_user_emulator(&paths, emulator).unwrap();
            assert_eq!((emulator.id.as_str(), emulator.profiles[0].id.as_str()), ("player", "custom"));
            reload(id, name);
        }
        fs::remove_file(paths.emulators()).unwrap();
        reload("other", "Other");
        fs::write(paths.emulators(), "not JSON").unwrap();
        reload("other", "Other");
    }
}
