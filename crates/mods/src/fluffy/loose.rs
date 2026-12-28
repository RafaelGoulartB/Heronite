//! Store-specific loose-file paths and loader checks for the active layers.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use heronite_data::CollectionGame;

use super::paks::{self, Renames};
use super::Layer;
use crate::fsutil::{find_ci, walk_files};
use crate::games::KnownGame;
use crate::paths::GameDirs;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Original,
    RiseGamePass,
    RequiemEpic,
}

impl Layout {
    /// A Steam link or a Windows executable alone does not identify the store.
    pub fn for_game(known: Option<&KnownGame>, game: &CollectionGame) -> Self {
        Self::for_store(known, game.is_xbox(), game.runner == "legendary")
    }

    fn for_store(known: Option<&KnownGame>, xbox: bool, epic: bool) -> Self {
        match known {
            Some(g) if xbox && g.steam_app_ids.contains(&"1446780") => Self::RiseGamePass,
            Some(g) if epic && g.steam_app_ids.contains(&"3764200") => Self::RequiemEpic,
            _ => Self::Original,
        }
    }

    fn target(self, rel: &str) -> Option<String> {
        let (folder, file) = natives(rel)?.split_once('/')?;
        if !folder.eq_ignore_ascii_case("STM") {
            return None;
        }
        match self {
            Self::Original => None,
            Self::RequiemEpic => Some(format!("natives/EGS/{file}")),
            Self::RiseGamePass => {
                if let Some((stem, "28")) = file.rsplit_once('.') {
                    if stem.to_ascii_lowercase().ends_with(".tex") {
                        return Some(format!("natives/MSG/{stem}.143221028"));
                    }
                }
                Some(format!("natives/MSG/{file}"))
            }
        }
    }

    /// Visit (source, destination, regular file) for both conflict reporting
    /// and deployment. Defer conversion candidates until we know whether the
    /// archive already ships a store-specific copy.
    pub(crate) fn walk(self, layer: &Layer<'_>, root: &Path, mut visit: impl FnMut(&str, &str, bool)) {
        let convert = self != Self::Original && paks::automatic(layer.entry);
        let mut taken = HashSet::new();
        let mut candidates = Vec::new();
        walk_files(root, &mut |rel, meta| {
            if convert && meta.is_file() {
                if let Some(target) = self.target(rel) {
                    candidates.push((rel.to_owned(), target));
                    return;
                }
                if natives(rel).is_some() {
                    taken.insert(rel.to_lowercase());
                }
            }
            visit(rel, rel, meta.is_file());
        });
        candidates.sort();
        for (source, target) in candidates {
            if taken.insert(target.to_lowercase()) {
                visit(&source, &target, true);
            } else {
                visit(&source, &source, true);
            }
        }
    }

    pub(crate) fn renames(self, layer: &Layer<'_>, root: &Path) -> Renames {
        let mut names = Renames::new();
        if self != Self::Original && paks::automatic(layer.entry) {
            self.walk(layer, root, |source, target, _| {
                if source != target {
                    names.insert(source.to_owned(), target.to_owned());
                }
            });
        }
        names
    }
}

pub(crate) fn natives(rel: &str) -> Option<&str> {
    let (root, rest) = rel.split_once('/')?;
    let pak = rest.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pak"));
    (root.eq_ignore_ascii_case("natives") && !pak).then_some(rest)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    MissingFramework,
    Disabled,
    Unconfirmed,
    WorldPlugin,
}

pub(crate) fn needs_loader(game: &KnownGame, rel: &str) -> bool {
    if game.paks.is_some() {
        return natives(rel).is_some();
    }
    if game.steam_app_ids.contains(&"582010") {
        let path = rel.to_ascii_lowercase();
        return path.starts_with("nativepc/plugins/") && path.ends_with(".dll");
    }
    false
}

// Same precedence as the game sees: overwrite, highest layer first, game.
pub(crate) fn visible(roots: &[&Path], name: &str) -> Option<PathBuf> {
    roots.iter().rev().find_map(|root| {
        let mut dir = root.to_path_buf();
        let mut parts = name.split('/').peekable();
        while let Some(part) = parts.next() {
            let (file, folder) = find_ci(&dir, part)?;
            if folder != parts.peek().is_some() {
                return None;
            }
            dir.push(file);
        }
        Some(dir)
    })
}

pub(super) fn setting(roots: &[&Path], key: &str) -> Result<Option<bool>, String> {
    let Some(config) = visible(roots, "re2_fw_config.txt") else { return Ok(None) };
    let mut bytes = Vec::new();
    fs::File::open(&config).and_then(|f| f.take(1024 * 1024).read_to_end(&mut bytes)).map_err(|e| format!("{}: {e}", config.display()))?;
    for line in String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').lines() {
        let Some((name, value)) = line.split_once('=') else { continue };
        if name.trim().eq_ignore_ascii_case(key) {
            return Ok(Some(value.trim().eq_ignore_ascii_case("true") || value.trim() == "1"));
        }
    }
    Ok(None)
}

pub(crate) fn warning(game: &KnownGame, dir: &Path, dirs: &GameDirs, layers: &[Layer<'_>]) -> Option<Warning> {
    let paths: Vec<_> = layers.iter().map(|layer| layer.path(dirs)).chain([dirs.overwrite()]).collect();
    let roots: Vec<_> = std::iter::once(dir).chain(paths.iter().map(PathBuf::as_path)).collect();
    if game.steam_app_ids.contains(&"582010") {
        return visible(&roots, "loader.dll").is_none().then_some(Warning::WorldPlugin);
    }
    if visible(&roots, "dinput8.dll").is_none() {
        return Some(Warning::MissingFramework);
    }
    // FirstNatives predates Wilds and the newer RE Engine games.
    if game
        .steam_app_ids
        .iter()
        .any(|id| matches!(*id, "1446780" | "2050650" | "883710" | "952060" | "418370" | "1196590" | "601150" | "1364780"))
        && visible(&roots, "reframework/plugins/FirstNatives.dll").is_some()
    {
        return None;
    }
    match setting(&roots, "LooseFileLoader_Enabled") {
        Ok(Some(true)) => None,
        Ok(Some(false)) => Some(Warning::Disabled),
        Ok(None) | Err(_) => Some(Warning::Unconfirmed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{conflicts, fluffy, games, journal_deploy, ModEntry, ModList, ModsRoot};

    fn put(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn entry(id: &str) -> ModEntry {
        ModEntry { id: id.into(), name: id.into(), enabled: true, ..Default::default() }
    }

    #[test]
    fn only_convert_the_matching_store_and_game() {
        for (id, xbox, epic) in [
            ("1446780", Layout::RiseGamePass, Layout::Original),
            ("3764200", Layout::Original, Layout::RequiemEpic),
            ("2246340", Layout::Original, Layout::Original),
            ("582010", Layout::Original, Layout::Original),
        ] {
            let game = games::find(Some(id), "");
            assert_eq!(Layout::for_store(game, false, false), Layout::Original);
            assert_eq!(Layout::for_store(game, true, false), xbox);
            assert_eq!(Layout::for_store(game, false, true), epic);
        }
        for layout in [Layout::RiseGamePass, Layout::RequiemEpic] {
            for rel in
                ["other/natives/STM/a.tex.28", "natives/STM/a.PAK", "natives/MSG/a.tex.28", "nativePC/armor.tex.28", "reframework/a.tex.28"]
            {
                assert_eq!(layout.target(rel), None);
            }
        }
        assert_eq!(Layout::RiseGamePass.target("NATIVES/stm/A.TEX.28").unwrap(), "natives/MSG/A.TEX.143221028");
        assert_eq!(Layout::RiseGamePass.target("natives/STM/a.tex.28.bak").unwrap(), "natives/MSG/a.tex.28.bak");
    }

    #[test]
    fn conversions_follow_the_layer_order_and_preserve_sources_on_both_backends() {
        for (id, loose, target) in [
            ("1446780", Layout::RiseGamePass, "natives/MSG/pl/a.tex.143221028"),
            ("3764200", Layout::RequiemEpic, "natives/EGS/pl/a.tex.28"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let game = temp.path().join("game");
            let root = ModsRoot::at(temp.path().join("mods"));
            let dirs = root.game(id);
            let known = games::find(Some(id), "");
            let mut list = ModList::new(id, "Test");
            list.mods.extend([entry("native"), entry("steam")]);
            let source = "natives/STM/pl/a.tex.28";
            put(game.join("game.exe"), "game");
            put(dirs.mod_dir("native").join(target), "native");
            put(dirs.mod_dir("steam").join(source), "converted");
            let found = conflicts::compute_for(&dirs, &list, known, loose, Some(&game));
            assert!(found.per_mod["native"].fully_overridden);
            assert!(!conflicts::compute(&dirs, &list).per_mod["native"].fully_overridden);
            let enabled = fluffy::enabled_layers(&list);
            let paths: Vec<_> = enabled.iter().map(|layer| layer.path(&dirs)).collect();
            let setup = paks::Setup { layout: known.unwrap().paks, loose, enabled: &enabled, force_directory: false };
            let check = || {
                assert_eq!(fs::read(game.join(target)).unwrap(), b"converted");
                assert!(!game.join(source).exists());
            };
            let deployed = journal_deploy::deploy_with_paks(&dirs, &game, &paths, &setup).unwrap();
            check();
            deployed.restore().unwrap();
            assert!(!game.join(target).exists());

            // A mixed archive still gets its normal PAK number.
            put(dirs.mod_dir("steam").join("mixed.pak"), "pak");
            let plan = setup.plan(&game, &paths, &dirs.overwrite()).unwrap();
            assert_eq!(plan[&1][source], target);
            assert!(plan[&1]["mixed.pak"].ends_with(".patch_001.pak"));

            #[cfg(not(windows))]
            if Path::new("/dev/fuse").exists() && crate::tool::fusermount().is_some() && crate::tool::find(temp.path()).is_some() {
                crate::store::save(&dirs, &list).unwrap();
                let req = crate::apply::ApplyRequest {
                    root: &root,
                    tools_bin: temp.path(),
                    game_key: id,
                    game_dir: &game,
                    home: None,
                    known,
                    loose,
                };
                let mounted = crate::apply::apply(&req, &mut |_| {}, &std::sync::atomic::AtomicBool::new(false)).unwrap().unwrap();
                check();
                assert_eq!(fs::read(game.join(&plan[&1]["mixed.pak"])).unwrap(), b"pak");
                drop(mounted);
                assert!(!game.join(target).exists());
            }
            assert_eq!(fs::read(dirs.mod_dir("steam").join(source)).unwrap(), b"converted");
            assert!(!dirs.mod_dir("steam").join(target).exists());
            assert_eq!(fs::read(dirs.mod_dir("native").join(target)).unwrap(), b"native");

            put(dirs.mod_dir("steam").join(target), "bundled");
            assert!(!setup.plan(&game, &paths, &dirs.overwrite()).unwrap()[&1].contains_key(source));
            put(dirs.mod_dir("steam").join("natives/STM/pl/b.mesh"), "second");
            assert_eq!(loose.renames(&enabled[1], &paths[1]).len(), 1);
            list.mods[1].install_folder = Some(".".into());
            assert!(loose.renames(&fluffy::enabled_layers(&list)[1], &paths[1]).is_empty());
        }
    }

    #[test]
    fn wilds_checks_effective_loose_loader_independently_of_pak_loading() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("game");
        let dirs = ModsRoot::at(temp.path().join("mods")).game("wilds");
        let mut list = ModList::new("wilds", "Monster Hunter Wilds");
        list.mods.extend([entry("pak"), entry("armor"), entry("loader")]);
        list.force_pak_mods = true;
        let check = |list: &ModList, id| {
            conflicts::compute_for(&dirs, list, games::find(Some(id), ""), Layout::Original, Some(&game)).loader_warning
        };
        let wilds = "2246340";
        put(game.join("game.exe"), "game");
        put(dirs.mod_dir("pak").join("hat.pak"), "pak");
        put(dirs.mod_dir("armor").join("reframework/autorun/mod.lua"), "script");
        assert_eq!(check(&list, wilds), None);
        put(dirs.mod_dir("armor").join("Natives/STM/test.mesh"), "mesh");
        assert_eq!(check(&list, wilds), Some(Warning::MissingFramework));
        list.mods[1].enabled = false;
        assert_eq!(check(&list, wilds), None);
        list.mods[1].enabled = true;
        list.active = false;
        assert_eq!(check(&list, wilds), None);
        list.active = true;

        let loader = dirs.mod_dir("loader");
        put(loader.join("DINPUT8.DLL"), "loader");
        put(game.join("re2_fw_config.txt"), "IntegrityCheckBypass_LoadPakDirectory=true");
        assert_eq!(check(&list, wilds), Some(Warning::Unconfirmed));
        put(game.join("re2_fw_config.txt"), "LooseFileLoader_Enabled=true");
        assert_eq!(check(&list, wilds), None);
        put(loader.join("re2_fw_config.txt"), "LooseFileLoader_Enabled=false");
        put(loader.join("reframework/plugins/FirstNatives.dll"), "plugin");
        assert_eq!(check(&list, wilds), Some(Warning::Disabled));
        assert_eq!(check(&list, "1446780"), None);
        put(
            dirs.overwrite().join("RE2_FW_CONFIG.TXT"),
            "\u{feff}loosefileloader_enabled = 1\r\nIntegrityCheckBypass_LoadPakDirectory=false",
        );
        assert_eq!(check(&list, wilds), None);
        list.mods[2].enabled = false;
        assert_eq!(check(&list, wilds), Some(Warning::MissingFramework));
    }

    #[test]
    fn world_only_checks_nativepc_plugin_dlls() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("game");
        let dirs = ModsRoot::at(temp.path().join("mods")).game("world");
        let mut list = ModList::new("world", "Monster Hunter: World");
        list.mods.push(entry("armor"));
        let check = || conflicts::compute_for(&dirs, &list, games::find(Some("582010"), ""), Layout::Original, Some(&game)).loader_warning;
        put(game.join("MonsterHunterWorld.exe"), "game");
        put(dirs.mod_dir("armor").join("nativePC/pl/test.tex"), "tex");
        put(dirs.mod_dir("armor").join("natives/STM/test.mesh"), "unrelated");
        assert_eq!(check(), None);
        put(dirs.mod_dir("armor").join("nativePC/plugins/Armor.DLL"), "plugin");
        assert_eq!(check(), Some(Warning::WorldPlugin));
        put(game.join("loader.dll"), "loader");
        assert_eq!(check(), None);
    }
}
