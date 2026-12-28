//! How the popular modded games lay out their mods: the folder loose mod
//! files go to, Bethesda's plugin list, BepInEx, and the game's names on
//! Nexus Mods and Thunderstore.

use crate::fluffy::loose::Layout;
use crate::model::GameLinks;
use crate::support::{Block, Fit, Step};

/// How a game loads mods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Bethesda's engines: mods go into `Data`, plugins are listed in
    /// `Plugins.txt`, script extenders go next to the executable.
    Bethesda,
    /// Unity games modded through BepInEx (Thunderstore's games): r2modman's
    /// layout, `BepInEx/plugins/<Namespace-Name>`.
    BepInEx,
    Generic,
}

/// Bethesda's `Plugins.txt`, in `%LOCALAPPDATA%/<folder>` of the prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginsSpec {
    /// Folder names under `AppData/Local`, the first that exists wins (the
    /// Steam, GOG and Epic builds use different ones).
    pub appdata_folders: &'static [&'static str],
    /// `*Name.esp` marks an active plugin (Skyrim SE, Fallout 4, Starfield);
    /// older games list only the active plugins, without the star.
    pub star_format: bool,
    /// Masters the game loads by itself: never written to the list.
    pub implicit: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownGame {
    pub name: &'static str,
    pub steam_app_ids: &'static [&'static str],
    /// Other titles the game is sold under (store titles), compared after
    /// [`normalize_title`].
    pub titles: &'static [&'static str],
    pub nexus_domain: Option<&'static str>,
    pub thunderstore: Option<&'static str>,
    pub kind: Kind,
    /// Folder (relative to the game folder) loose mod files go to; `""` =
    /// the game folder.
    pub mod_root: &'static str,
    pub plugins: Option<PluginsSpec>,
    /// Names (folders or files, any case) that belong to the game's tree even
    /// when the installed game lacks them (Control's `data_pc`): an archive
    /// with one at its top keeps it, and a wrapper around it goes.
    pub markers: &'static [&'static str],
    /// Loose files by extension (without the dot) and the folder they go to,
    /// relative to the game folder (Cyberpunk's `archive` -> `archive/pc/mod`).
    pub loose: &'static [(&'static str, &'static str)],
    /// What to expect of the game's mods here ([`crate::support`]).
    pub fit: Fit,
    /// Opt into Fluffy package metadata independently of how files are loaded.
    pub(crate) fluffy: bool,
    pub(crate) loader: LooseLoader,
    pub(crate) paks: Option<PakLayout>,
}

const SKYRIM_SE_MASTERS: &[&str] = &["Skyrim.esm", "Update.esm", "Dawnguard.esm", "HearthFires.esm", "Dragonborn.esm"];
const FALLOUT4_MASTERS: &[&str] = &[
    "Fallout4.esm",
    "DLCRobot.esm",
    "DLCworkshop01.esm",
    "DLCCoast.esm",
    "DLCworkshop02.esm",
    "DLCworkshop03.esm",
    "DLCNukaWorld.esm",
    "DLCUltraHighResolution.esm",
];

const fn bethesda(
    name: &'static str,
    steam_app_ids: &'static [&'static str],
    titles: &'static [&'static str],
    nexus: &'static str,
    plugins: PluginsSpec,
) -> KnownGame {
    KnownGame {
        name,
        steam_app_ids,
        titles,
        nexus_domain: Some(nexus),
        thunderstore: None,
        kind: Kind::Bethesda,
        mod_root: "Data",
        plugins: Some(plugins),
        fluffy: false,
        loader: LooseLoader::None,
        paks: None,
        markers: &[],
        loose: &[],
        fit: Fit::Steps(Step::ScriptExtender),
    }
}

const fn bepinex(
    name: &'static str,
    steam_app_ids: &'static [&'static str],
    community: &'static str,
    nexus: Option<&'static str>,
) -> KnownGame {
    KnownGame {
        name,
        steam_app_ids,
        titles: &[],
        nexus_domain: nexus,
        thunderstore: Some(community),
        kind: Kind::BepInEx,
        mod_root: "BepInEx/plugins",
        plugins: None,
        fluffy: false,
        loader: LooseLoader::None,
        paks: None,
        markers: &[],
        loose: &[],
        fit: Fit::Folder,
    }
}

const fn generic(name: &'static str, steam_app_ids: &'static [&'static str], nexus: &'static str, mod_root: &'static str) -> KnownGame {
    KnownGame {
        name,
        steam_app_ids,
        titles: &[],
        nexus_domain: Some(nexus),
        thunderstore: None,
        kind: Kind::Generic,
        mod_root,
        plugins: None,
        fluffy: false,
        loader: LooseLoader::None,
        paks: None,
        markers: &[],
        loose: &[],
        fit: Fit::Folder,
    }
}

const fn with_markers(game: KnownGame, markers: &'static [&'static str]) -> KnownGame {
    KnownGame { markers, ..game }
}

const fn with_fit(game: KnownGame, fit: Fit) -> KnownGame {
    KnownGame { fit, ..game }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LooseLoader {
    None,
    World,
    ReFramework { first_natives: bool, conversion: Layout },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PatchStyle {
    Patch,
    SubPatch,
    /// Use sub_000 only on builds that ship it (Dragon's Dogma 2).
    Detect,
}

/// The fallback patch naming scheme is independent of REFramework's
/// ability to load numbered files from pak_mods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PakLayout {
    pub patch: PatchStyle,
    pub directory: bool,
}

const PATCH: PakLayout = PakLayout { patch: PatchStyle::Patch, directory: false };
const PATCH_WITH_DIRECTORY: PakLayout = PakLayout { directory: true, ..PATCH };
const SUB_PATCH: PakLayout = PakLayout { patch: PatchStyle::SubPatch, directory: true };
const DETECT_PATCH: PakLayout = PakLayout { patch: PatchStyle::Detect, directory: true };

const FRAMEWORK: LooseLoader = LooseLoader::ReFramework { first_natives: false, conversion: Layout::Original };
const FIRST_NATIVES: LooseLoader = LooseLoader::ReFramework { first_natives: true, conversion: Layout::Original };

const fn re_engine(
    name: &'static str,
    ids: &'static [&'static str],
    nexus: &'static str,
    paks: PakLayout,
    loader: LooseLoader,
) -> KnownGame {
    KnownGame {
        markers: &["natives", "reframework", "pak_mods"],
        fit: Fit::Steps(Step::ReFramework),
        fluffy: true,
        loader,
        paks: Some(paks),
        ..generic(name, ids, nexus, "")
    }
}

pub const KNOWN: &[KnownGame] = &[
    bethesda(
        "Skyrim Special Edition",
        &["489830"],
        &["The Elder Scrolls V: Skyrim Special Edition", "The Elder Scrolls V: Skyrim Anniversary Edition", "Skyrim Anniversary Edition"],
        "skyrimspecialedition",
        PluginsSpec {
            appdata_folders: &["Skyrim Special Edition", "Skyrim Special Edition GOG", "Skyrim Special Edition EPIC"],
            star_format: true,
            implicit: SKYRIM_SE_MASTERS,
        },
    ),
    bethesda(
        "Skyrim",
        &["72850"],
        &["The Elder Scrolls V: Skyrim"],
        "skyrim",
        PluginsSpec { appdata_folders: &["Skyrim"], star_format: false, implicit: &["Skyrim.esm", "Update.esm"] },
    ),
    bethesda(
        "Enderal: Forgotten Stories (Special Edition)",
        &["976620"],
        &["Enderal Special Edition"],
        "enderalspecialedition",
        PluginsSpec { appdata_folders: &["Enderal Special Edition"], star_format: true, implicit: SKYRIM_SE_MASTERS },
    ),
    bethesda(
        "Fallout 4",
        &["377160"],
        &["Fallout 4: Game of the Year Edition", "Fallout 4 GOTY"],
        "fallout4",
        PluginsSpec { appdata_folders: &["Fallout4"], star_format: true, implicit: FALLOUT4_MASTERS },
    ),
    bethesda(
        "Fallout: New Vegas",
        &["22380", "22490"],
        &["Fallout New Vegas", "Fallout: New Vegas Ultimate Edition"],
        "newvegas",
        PluginsSpec { appdata_folders: &["FalloutNV"], star_format: false, implicit: &["FalloutNV.esm"] },
    ),
    bethesda(
        "Fallout 3",
        &["22300", "22370"],
        &["Fallout 3: Game of the Year Edition", "Fallout 3 GOTY"],
        "fallout3",
        PluginsSpec { appdata_folders: &["Fallout3"], star_format: false, implicit: &["Fallout3.esm"] },
    ),
    bethesda(
        "The Elder Scrolls IV: Oblivion",
        &["22330"],
        &["Oblivion", "The Elder Scrolls IV: Oblivion Game of the Year Edition Deluxe"],
        "oblivion",
        PluginsSpec { appdata_folders: &["Oblivion"], star_format: false, implicit: &["Oblivion.esm"] },
    ),
    bethesda(
        "Starfield",
        &["1716740"],
        &[],
        "starfield",
        PluginsSpec {
            appdata_folders: &["Starfield"],
            star_format: true,
            implicit: &[
                "Starfield.esm",
                "Constellation.esm",
                "OldMars.esm",
                "BlueprintShips-Starfield.esm",
                "SFBGS003.esm",
                "SFBGS004.esm",
                "SFBGS006.esm",
                "SFBGS007.esm",
                "SFBGS008.esm",
                "ShatteredSpace.esm",
            ],
        },
    ),
    KnownGame {
        name: "The Elder Scrolls III: Morrowind",
        steam_app_ids: &["22320"],
        titles: &["Morrowind", "The Elder Scrolls III: Morrowind Game of the Year Edition"],
        nexus_domain: Some("morrowind"),
        thunderstore: None,
        kind: Kind::Generic,
        mod_root: "Data Files",
        plugins: None,
        fluffy: false,
        loader: LooseLoader::None,
        paks: None,
        markers: &[],
        loose: &[],
        fit: Fit::Steps(Step::PluginList),
    },
    with_fit(generic("The Elder Scrolls IV: Oblivion Remastered", &["2623190"], "oblivionremastered", ""), Fit::Steps(Step::PluginList)),
    KnownGame {
        loose: &[("archive", "archive/pc/mod"), ("xl", "archive/pc/mod")],
        fit: Fit::Steps(Step::RedMod),
        ..with_markers(generic("Cyberpunk 2077", &["1091500"], "cyberpunk2077", ""), &["archive", "r6", "red4ext", "bin", "engine", "mods"])
    },
    with_markers(generic("Control", &["870780"], "control", ""), &["data_pc"]),
    with_fit(
        with_markers(generic("The Witcher 3: Wild Hunt", &["292030"], "witcher3", "Mods"), &["bin", "dlc", "mods"]),
        Fit::Steps(Step::ScriptMerger),
    ),
    with_fit(generic("Baldur's Gate 3", &["1086940"], "baldursgate3", ""), Fit::Blocked(Block::OutsideFolder)),
    with_fit(generic("Stardew Valley", &["413150"], "stardewvalley", "Mods"), Fit::Steps(Step::Smapi)),
    with_fit(generic("Elden Ring", &["1245620"], "eldenring", "Game"), Fit::Steps(Step::ModEngine)),
    with_fit(generic("Dark Souls III", &["374320"], "darksouls3", "Game"), Fit::Steps(Step::ModEngine)),
    generic("Sekiro: Shadows Die Twice", &["814380"], "sekiro", ""),
    KnownGame {
        titles: &["Monster Hunter World: Iceborne"],
        markers: &["nativePC"],
        fluffy: true,
        loader: LooseLoader::World,
        ..generic("Monster Hunter: World", &["582010"], "monsterhunterworld", "")
    },
    re_engine(
        "Monster Hunter Rise",
        &["1446780"],
        "monsterhunterrise",
        PATCH,
        LooseLoader::ReFramework { first_natives: true, conversion: Layout::RiseGamePass },
    ),
    re_engine("Monster Hunter Wilds", &["2246340"], "monsterhunterwilds", SUB_PATCH, FRAMEWORK),
    KnownGame {
        titles: &["Monster Hunter Stories 3"],
        ..re_engine(
            "Monster Hunter Stories 3: Twisted Reflection",
            &["2852190"],
            "monsterhunterstories3twistedreflection",
            PATCH_WITH_DIRECTORY,
            FRAMEWORK,
        )
    },
    generic("Mount & Blade II: Bannerlord", &["261550"], "mountandblade2bannerlord", "Modules"),
    generic("Mount & Blade: Warband", &["48700"], "mbwarband", "Modules"),
    generic("Kingdom Come: Deliverance", &["379430"], "kingdomcomedeliverance", "Mods"),
    generic("Kingdom Come: Deliverance II", &["1771300"], "kingdomcomedeliverance2", "Mods"),
    generic("Hogwarts Legacy", &["990080"], "hogwartslegacy", ""),
    generic("Palworld", &["1623730"], "palworld", ""),
    generic("No Man's Sky", &["275850"], "nomanssky", "GAMEDATA/MODS"),
    generic("RimWorld", &["294100"], "rimworld", "Mods"),
    generic("Kenshi", &["233860"], "kenshi", "mods"),
    with_fit(generic("Dragon Age: Origins", &["17450", "47810"], "dragonage", ""), Fit::Blocked(Block::OutsideFolder)),
    with_fit(generic("Mass Effect Legendary Edition", &["1328670"], "masseffectlegendaryedition", ""), Fit::Blocked(Block::OwnTool)),
    with_fit(
        generic("Divinity: Original Sin 2", &["435150"], "divinityoriginalsin2definitiveedition", ""),
        Fit::Blocked(Block::OutsideFolder),
    ),
    generic("Darkest Dungeon", &["262060"], "darkestdungeon", "mods"),
    generic("Subnautica", &["264710"], "subnautica", ""),
    re_engine("Resident Evil 4", &["2050650"], "residentevil42023", PATCH, FIRST_NATIVES),
    re_engine("Resident Evil 2", &["883710"], "residentevil22019", PATCH, FIRST_NATIVES),
    re_engine("Resident Evil 3", &["952060"], "residentevil32020", PATCH, FIRST_NATIVES),
    KnownGame { fluffy: true, ..generic("Resident Evil 5", &["21690"], "residentevil5goldedition", "") },
    KnownGame { fluffy: true, ..generic("Resident Evil 6", &["221040"], "residentevil6", "") },
    re_engine("Resident Evil 7 Biohazard", &["418370"], "residentevil7", PATCH, FIRST_NATIVES),
    re_engine("Resident Evil Village", &["1196590"], "residentevilvillage", PATCH, FIRST_NATIVES),
    re_engine(
        "Resident Evil Requiem",
        &["3764200"],
        "residentevilrequiem",
        SUB_PATCH,
        LooseLoader::ReFramework { first_natives: false, conversion: Layout::RequiemEpic },
    ),
    re_engine("Devil May Cry 5", &["601150"], "devilmaycry5", PATCH, FIRST_NATIVES),
    re_engine("Dragon's Dogma 2", &["2054970"], "dragonsdogma2", DETECT_PATCH, FRAMEWORK),
    re_engine("Street Fighter 6", &["1364780"], "streetfighter6", PATCH, FIRST_NATIVES),
    re_engine("Dead Rising Deluxe Remaster", &["2527390"], "deadrisingdeluxeremaster", PATCH, FRAMEWORK),
    re_engine("Kunitsu-Gami: Path of the Goddess", &["2510710"], "kunitsugamipathofthegoddess", PATCH, FRAMEWORK),
    re_engine("Pragmata", &["3357650"], "pragmata", SUB_PATCH, FRAMEWORK),
    KnownGame {
        // Let the Nexus catalog lookup resolve this game when available.
        nexus_domain: None,
        ..re_engine("Ghosts 'n Goblins Resurrection", &["1375400"], "", PATCH, FRAMEWORK)
    },
    re_engine("Apollo Justice: Ace Attorney Trilogy", &["2187220"], "apollojusticeaceattorneytrilogy", PATCH, FRAMEWORK),
    KnownGame {
        titles: &["Onimusha 2"],
        ..re_engine("Onimusha 2: Samurai's Destiny", &["3046600"], "onimusha2samuraisdestiny", PATCH, FRAMEWORK)
    },
    KnownGame {
        titles: &["Onimusha 5"],
        ..re_engine("Onimusha: Way of the Sword", &["2638890"], "onimushawayofthesword", PATCH_WITH_DIRECTORY, FRAMEWORK)
    },
    re_engine("Mega Man Star Force Legacy Collection", &["3500390"], "megamanstarforcelegacycollection", PATCH, FRAMEWORK),
    generic("Starbound", &["211820"], "starbound", "mods"),
    bepinex("Lethal Company", &["1966720"], "lethal-company", Some("lethalcompany")),
    bepinex("Risk of Rain 2", &["632360"], "riskofrain2", Some("riskofrain2")),
    bepinex("Valheim", &["892970"], "valheim", Some("valheim")),
    bepinex("Content Warning", &["2881650"], "content-warning", None),
    bepinex("R.E.P.O.", &["3241660"], "repo", None),
    bepinex("PEAK", &["3527290"], "peak", None),
    bepinex("Dyson Sphere Program", &["1366540"], "dyson-sphere-program", Some("dysonsphereprogram")),
    bepinex("Inscryption", &["1092790"], "inscryption", None),
    bepinex("Sun Haven", &["1432860"], "sun-haven", None),
    bepinex("Muck", &["1625450"], "muck", None),
    bepinex("Lethal League Blaze", &["553310"], "lethal-league-blaze", None),
    bepinex("ULTRAKILL", &["1229490"], "ultrakill", None),
    // Hades II is modded through Hell2Modding / ReturnOfModding, not BepInEx.
    KnownGame { thunderstore: Some("hades-ii"), nexus_domain: None, ..generic("Hades II", &["1145350"], "", "") },
];

/// Lower case, letters and digits only, `&` = `and`, without "the" and the
/// usual edition words: titles from stores and mod sites compare equal.
pub fn normalize_title(title: &str) -> String {
    let lower = title.to_lowercase().replace('&', " and ").replace(['™', '®'], "");
    let words: Vec<String> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect();
    // Not "special" or "anniversary": those tell one Skyrim from another.
    const NOISE: &[&str] = &[
        "the",
        "edition",
        "goty",
        "game",
        "of",
        "year",
        "definitive",
        "enhanced",
        "complete",
        "remastered",
        "deluxe",
        "ultimate",
        "digital",
        "standard",
        "gold",
    ];
    let kept: Vec<&str> = words.iter().map(String::as_str).filter(|w| !NOISE.contains(w)).collect();
    if kept.is_empty() {
        words.concat()
    } else {
        kept.concat()
    }
}

/// The known game with this Steam app id, else with this title.
pub fn find(steam_app_id: Option<&str>, title: &str) -> Option<&'static KnownGame> {
    if let Some(id) = steam_app_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(g) = KNOWN.iter().find(|g| g.steam_app_ids.contains(&id)) {
            return Some(g);
        }
    }
    let t = normalize_title(title);
    if t.is_empty() {
        return None;
    }
    KNOWN.iter().find(|g| normalize_title(g.name) == t || g.titles.iter().any(|x| normalize_title(x) == t))
}

pub fn by_nexus_domain(domain: &str) -> Option<&'static KnownGame> {
    KNOWN.iter().find(|g| g.nexus_domain.is_some_and(|d| d.eq_ignore_ascii_case(domain)))
}

pub fn by_thunderstore(community: &str) -> Option<&'static KnownGame> {
    KNOWN.iter().find(|g| g.thunderstore.is_some_and(|c| c.eq_ignore_ascii_case(community)))
}

/// How the mods of one Collection game are laid out: the known game's
/// table entry with the user's choices of the manager on top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub(crate) paks: Option<PakLayout>,
    pub kind: Kind,
    /// Relative to the game folder, `/`-separated, `""` = the game folder.
    pub mod_root: String,
    pub plugins: Option<PluginsSpec>,
    /// [`KnownGame::markers`], empty for a game that is not in the table.
    pub markers: &'static [&'static str],
    /// [`KnownGame::loose`].
    pub loose: &'static [(&'static str, &'static str)],
}

impl Profile {
    pub fn supports_pak_directory(&self) -> bool {
        self.paks.is_some_and(|p| p.directory)
    }

    /// `known` from [`find`]; a game linked to a Thunderstore community and
    /// not in the table is a BepInEx game.
    pub fn of(links: &GameLinks, known: Option<&'static KnownGame>) -> Profile {
        let kind = match known {
            Some(k) => k.kind,
            None if links.thunderstore.is_some() => Kind::BepInEx,
            None => Kind::Generic,
        };
        let default_root = match (known, kind) {
            (Some(k), _) => k.mod_root,
            (None, Kind::BepInEx) => "BepInEx/plugins",
            _ => "",
        };
        let mod_root = links.mod_root.as_deref().unwrap_or(default_root).trim_matches('/');
        let mod_root = if mod_root == "." { String::new() } else { mod_root.to_string() };
        Profile {
            paks: known.and_then(|k| k.paks),
            kind,
            mod_root,
            plugins: known.and_then(|k| k.plugins),
            markers: known.map_or(&[], |k| k.markers),
            loose: known.map_or(&[], |k| k.loose),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_by_steam_id_then_title() {
        assert_eq!(find(Some("489830"), "whatever").map(|g| g.name), Some("Skyrim Special Edition"));
        assert_eq!(find(None, "The Elder Scrolls V: Skyrim Special Edition").map(|g| g.name), Some("Skyrim Special Edition"));
        assert_eq!(find(None, "Fallout 4 GOTY").map(|g| g.name), Some("Fallout 4"));
        assert_eq!(find(None, "Cyberpunk 2077™").map(|g| g.nexus_domain), Some(Some("cyberpunk2077")));
        assert_eq!(find(None, "Lethal Company").map(|g| g.thunderstore), Some(Some("lethal-company")));
        assert!(find(None, "Some Indie Game").is_none());
        assert!(find(None, "").is_none());
    }

    #[test]
    fn re_engine_profiles_resolve_from_steam_store_titles_and_nexus() {
        for (id, title, domain) in [
            ("2852190", "Monster Hunter Stories 3: Twisted Reflection", Some("monsterhunterstories3twistedreflection")),
            ("1375400", "Ghosts’n Goblins Resurrection", None),
            ("2187220", "Apollo Justice: Ace Attorney Trilogy", Some("apollojusticeaceattorneytrilogy")),
            ("3046600", "Onimusha 2: Samurai’s Destiny", Some("onimusha2samuraisdestiny")),
            ("2638890", "Onimusha: Way of the Sword", Some("onimushawayofthesword")),
            ("3500390", "Mega Man Star Force™ Legacy Collection", Some("megamanstarforcelegacycollection")),
        ] {
            let game = find(Some(id), "Edited title").unwrap();
            assert_eq!(find(None, title), Some(game));
            assert_eq!(game.nexus_domain, domain);
            if let Some(domain) = domain {
                assert_eq!(by_nexus_domain(domain), Some(game));
            }
            assert!(crate::fluffy::supported(Some(id), "Edited title"));
            assert!(crate::fluffy::supported(None, title));
            assert_eq!(game.fit, Fit::Steps(Step::ReFramework));
            assert!(game.markers.contains(&"natives"));
            assert!(crate::fluffy::loose::needs_loader(game, "natives/STM/test.mesh"));
        }
        assert_eq!(find(None, "Monster Hunter Stories 3"), find(Some("2852190"), ""));
        assert_eq!(find(None, "Onimusha 5"), find(Some("2638890"), ""));
        assert!(!crate::fluffy::supported(Some("3470630"), "Monster Hunter Stories 3"));
    }

    #[test]
    fn markers_and_folders_of_the_games() {
        let control = find(Some("870780"), "");
        assert_eq!(control.map(|g| (g.name, g.nexus_domain, g.markers)), Some(("Control", Some("control"), &["data_pc"][..])));
        assert_eq!(Profile::of(&GameLinks::default(), control).mod_root, "");
        for id in ["2050650", "883710", "952060", "1196590", "1446780"] {
            assert!(find(Some(id), "").is_some_and(|g| g.markers.contains(&"natives")), "{id}");
        }
        assert_eq!(Profile::of(&GameLinks::default(), find(Some("1245620"), "")).mod_root, "Game");
        assert_eq!(Profile::of(&GameLinks::default(), find(Some("374320"), "")).mod_root, "Game");
        let hades = find(Some("1145350"), "");
        assert_eq!(Profile::of(&GameLinks::default(), hades).kind, Kind::Generic);
        assert_eq!(by_thunderstore("hades-ii").map(|g| g.name), Some("Hades II"));
        assert!(Profile::of(&GameLinks::default(), find(Some("1091500"), "")).loose.contains(&("archive", "archive/pc/mod")));
    }
}
