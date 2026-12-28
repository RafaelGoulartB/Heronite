//! Fluffy assigns PAK filenames at install time. Our effective install order
//! is the active layer order at launch, including individual bundle choices.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use heronite_i18n::tr;

use super::loose;
use crate::fsutil::{entries, extension};
use crate::games::{PakLayout, PatchStyle};
use crate::layers::Layer;
use crate::model::{ModEntry, ModSource};

const PATCH: &str = "re_chunk_000.pak.patch_";
const SUB_PATCH: &str = "re_chunk_000.pak.sub_000.pak.patch_";
const DIRECTORY: &str = "pak_mods";

pub(crate) fn automatic(entry: &ModEntry) -> bool {
    entry.install_folder.is_none() && entry.fomod.is_none() && !matches!(entry.source, ModSource::Thunderstore { .. })
}

/// Leave files belonging to plugins, natives and other game subtrees alone.
pub(crate) fn is_pak(rel: &str) -> bool {
    let (folder, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    (folder.is_empty() || folder.eq_ignore_ascii_case(DIRECTORY)) && extension(name) == "pak"
}

fn pak_files(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for (name, dir) in entries(root) {
        if dir && name.eq_ignore_ascii_case(DIRECTORY) {
            for (file, folder) in entries(&root.join(&name)) {
                if !folder && is_pak(&file) {
                    files.push(format!("{name}/{file}"));
                }
            }
        } else if !dir && is_pak(&name) {
            files.push(name);
        }
    }
    files.sort_by_cached_key(|rel| rel.to_lowercase());
    files
}

pub(crate) fn directory_enabled(roots: &[&Path]) -> Result<bool, String> {
    if loose::visible(roots, "dinput8.dll").is_none() {
        return Ok(false);
    }
    // REFramework enables directory loading by default on a fresh install.
    Ok(loose::setting(roots, "IntegrityCheckBypass_LoadPakDirectory")?.unwrap_or(true))
}

fn numbered_stem(stem: &str) -> Option<(usize, &str)> {
    let (prefix, name) = stem.split_once('-')?;
    let digits = prefix.strip_prefix(['x', 'X'])?;
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((digits.parse().ok()?, name))
}

fn patch_index(file: &str, prefix: &str) -> Option<usize> {
    let digits = file.strip_prefix(prefix)?.strip_suffix(".pak")?;
    if digits.len() != 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Per layer, map installed paths to game-relative paths. The stored mods
/// keep their original names even when two options ship the same PAK.
pub(crate) use crate::deployment::Renames;

#[derive(Default)]
pub(crate) struct Setup<'a> {
    pub loose: loose::Layout,
    pub layout: Option<PakLayout>,
    pub force_directory: bool,
    pub enabled: &'a [Layer<'a>],
}

impl crate::deployment::Planner for Setup<'_> {
    fn resolve(&self, game: &Path, roots: &[PathBuf], overwrite: &Path) -> Result<crate::deployment::DeploymentPlan, String> {
        self.plan(game, roots, overwrite)
    }
}

impl Setup<'_> {
    /// Called after removing any stale deployment, so its PAKs do not
    /// count towards the game's patch numbers.
    pub fn plan(&self, game: &Path, layers: &[PathBuf], overwrite: &Path) -> Result<HashMap<usize, Renames>, String> {
        let mut plan = self.pak_renames(game, layers, overwrite)?;
        for (i, (layer, root)) in self.enabled.iter().zip(layers).enumerate() {
            let names = self.loose.renames(layer, root);
            if !names.is_empty() {
                plan.entry(i).or_default().extend(names);
            }
        }
        Ok(plan)
    }

    fn pak_renames(&self, game: &Path, layers: &[PathBuf], overwrite: &Path) -> Result<HashMap<usize, Renames>, String> {
        let Some(layout) = self.layout else { return Ok(HashMap::new()) };
        let mut sources = Vec::new();
        let mut reserved = Vec::new();
        for (i, (layer, root)) in self.enabled.iter().zip(layers).enumerate() {
            let files = pak_files(root);
            if automatic(layer.entry) {
                sources.extend(files.into_iter().map(|file| (i, file)));
            } else {
                reserved.extend(files);
            }
        }
        if sources.is_empty() {
            return Ok(HashMap::new());
        }

        let roots: Vec<_> = std::iter::once(game).chain(layers.iter().map(PathBuf::as_path)).chain([overwrite]).collect();
        let directory = layout.directory && (self.force_directory || directory_enabled(&roots)?);
        reserved.extend(pak_files(game));
        reserved.extend(pak_files(overwrite));
        let existing: Vec<_> = reserved.iter().map(|file| file.to_ascii_lowercase()).collect();
        let sub = match layout.patch {
            PatchStyle::Patch => false,
            PatchStyle::SubPatch => true,
            PatchStyle::Detect => existing.iter().any(|name| name.starts_with("re_chunk_000.pak.sub_000.pak")),
        };
        let prefix = if sub { SUB_PATCH } else { PATCH };
        let first = if directory {
            existing.iter().filter_map(|file| numbered_stem(file.strip_prefix("pak_mods/")?).map(|(n, _)| n + 1)).max().unwrap_or(0)
        } else {
            existing.iter().filter_map(|file| patch_index(file, prefix)).max().unwrap_or(0) + 1
        };

        let mut plan = HashMap::<usize, Renames>::new();
        let limit = if directory { 9999 } else { 999 };
        for (next, (i, source)) in (first..).zip(sources) {
            if next > limit {
                return Err(tr!("No free PAK number for {file}", file = source));
            }
            if fs::metadata(layers[i].join(&source)).map_err(|e| format!("{source}: {e}"))?.len() == 0 {
                return Err(tr!("The PAK file {file} is empty", file = source));
            }
            let target = if directory {
                let file = source.rsplit('/').next().unwrap_or(&source);
                let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
                let name = numbered_stem(stem).map_or(stem, |(_, name)| name);
                format!("{DIRECTORY}/x{next:04}-{name}.pak")
            } else {
                format!("{prefix}{next:03}.pak")
            };
            log::debug!("mods: {}: {source} -> {target}", self.enabled[i].name());
            plan.entry(i).or_default().insert(source, target);
        }
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{conflicts, fluffy, games, install, journal_deploy, order, ModList, ModsRoot};
    use std::sync::atomic::AtomicBool;

    fn put(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn entry(id: &str) -> ModEntry {
        ModEntry { id: id.into(), name: id.into(), enabled: true, ..Default::default() }
    }

    #[test]
    fn wilds_installs_mixed_and_bare_paks_in_active_order() {
        let temp = tempfile::tempdir().unwrap();
        let root = ModsRoot::at(temp.path().join("mods"));
        let dirs = root.game("wilds");
        let game = temp.path().join("game");
        let known = games::find(Some("2246340"), "");
        let mut list = ModList::new("wilds", "Monster Hunter Wilds");
        list.links.mod_root = Some("other/mods".into());
        let profile = games::Profile::of(&list.links, known);
        let ctx = install::InstallCtx { dirs: &dirs, game_dir: Some(&game), profile: &profile };
        let cancel = AtomicBool::new(false);
        put(game.join("re_chunk_000.pak"), "base");
        put(dirs.mod_dir("loader").join("dinput8.dll"), "loader");
        list.mods.push(entry("loader"));

        let src = temp.path().join("bundle");
        put(src.join("Armor/modinfo.ini"), "Name=Armor");
        put(src.join("Armor/Cape.pak"), "bundle");
        put(src.join("Armor/pak_mods/x0042-Helmet.PAK"), "helmet");
        put(src.join("Armor/natives/STM/a.tex"), "loose");
        put(src.join("Other/modinfo.ini"), "Name=Other");
        put(src.join("Other/ignored.pak"), "disabled");
        let detect = |staged: &install::Staged, package: &ModEntry| {
            crate::providers::inspect(crate::providers::Import {
                staged,
                package,
                steam_id: Some("2246340"),
                title: "Monster Hunter Wilds",
            })
            .unwrap()
        };
        let staged = install::stage(&dirs, &install::Source::Folder(src), &cancel).unwrap();
        install::commit(&ctx, &mut list, &staged, detect(&staged, &entry("bundle")), entry("bundle"), None, &cancel).unwrap();
        assert!(fluffy::select_part(&mut list, "bundle", "Armor", true));

        let bare = temp.path().join("Cape.pak");
        put(bare.clone(), "bare");
        let staged = install::stage(&dirs, &install::Source::Archive(bare), &cancel).unwrap();
        install::commit(&ctx, &mut list, &staged, detect(&staged, &entry("bare")), entry("bare"), None, &cancel).unwrap();
        assert!(!install::entry_looks_misplaced(list.get("bare").unwrap(), &dirs, &game, &profile));
        let conflicts = conflicts::compute(&dirs, &list);
        assert!(conflicts.per_mod["bare"].overrides.is_empty());
        let read = |name: &str| fs::read_to_string(game.join(name)).unwrap();
        let deploy = |list: &ModList| {
            let enabled = crate::layers::enabled_layers(list);
            let paths: Vec<_> = enabled.iter().map(|l| l.path(&dirs)).collect();
            let setup = crate::providers::planner(known, Default::default(), &enabled, list.force_pak_mods);
            journal_deploy::deploy_planned(&dirs, &game, &paths, &setup).unwrap()
        };
        let deployed = deploy(&list);
        assert_eq!(read("pak_mods/x0000-Cape.pak"), "bundle");
        assert_eq!(read("pak_mods/x0001-Helmet.pak"), "helmet");
        assert_eq!(read("pak_mods/x0002-Cape.pak"), "bare");
        assert_eq!(read("natives/STM/a.tex"), "loose");
        assert!(!game.join("Cape.pak").exists());
        assert_eq!(pak_files(&game).len(), 4);
        deployed.restore().unwrap();

        let layers = crate::layers::enabled_layers(&list);
        let (bundle, bare) = (layers[1].id(), layers[2].id());
        list.loadouts.push(crate::loadout::Loadout::capture("Bundle first".into(), &list));
        assert!(order::move_layers(&mut list, &[bare], &[bundle], false));
        list.loadouts.push(crate::loadout::Loadout::capture("Bare first".into(), &list));
        crate::store::save(&dirs, &list).unwrap();
        let mut list = crate::store::load(&dirs);
        list.loadouts[0].clone().apply(&mut list);
        let deployed = deploy(&list);
        assert_eq!(read("pak_mods/x0000-Cape.pak"), "bundle");
        assert_eq!(read("pak_mods/x0002-Cape.pak"), "bare");
        deployed.restore().unwrap();

        list.loadouts[1].clone().apply(&mut list);
        let check_order = || {
            assert_eq!(read("pak_mods/x0000-Cape.pak"), "bare");
            assert_eq!(read("pak_mods/x0001-Cape.pak"), "bundle");
            assert_eq!(read("pak_mods/x0002-Helmet.pak"), "helmet");
            assert_eq!(read("natives/STM/a.tex"), "loose");
            assert!(!game.join("Cape.pak").exists());
        };
        let deployed = deploy(&list);
        check_order();
        deployed.restore().unwrap();

        #[cfg(not(windows))]
        if Path::new("/dev/fuse").exists() && crate::tool::fusermount().is_some() && crate::tool::find(temp.path()).is_some() {
            crate::store::save(&dirs, &list).unwrap();
            let req = crate::apply::ApplyRequest {
                root: &root,
                tools_bin: temp.path(),
                game_key: "wilds",
                game_dir: &game,
                home: None,
                known,
                loose: Default::default(),
            };
            let mounted = crate::apply::apply(&req, &mut |_| {}, &cancel).unwrap().unwrap();
            assert!(crate::deploy::is_mounted(&game));
            check_order();
            // REFramework saves its toggle through the live mount. The next
            // launch must read it from overwrite before building lowerdirs.
            let config = game.join("re2_fw_config.txt");
            put(config.clone(), "IntegrityCheckBypass_LoadPakDirectory=false");
            drop(mounted);
            assert!(!config.exists());
            let mounted = crate::apply::apply(&req, &mut |_| {}, &cancel).unwrap().unwrap();
            assert_eq!(read(&format!("{SUB_PATCH}001.pak")), "bare");
            assert_eq!(read(&format!("{SUB_PATCH}002.pak")), "bundle");
            assert_eq!(read(&format!("{SUB_PATCH}003.pak")), "helmet");
            assert!(!game.join("pak_mods/x0000-Cape.pak").exists());
            put(config, "IntegrityCheckBypass_LoadPakDirectory=true");
            drop(mounted);
            let mounted = crate::apply::apply(&req, &mut |_| {}, &cancel).unwrap().unwrap();
            check_order();
            drop(mounted);
            assert!(!dirs.layers().exists());
        }
        assert!(fluffy::select_part(&mut list, "bundle", "Armor", false));
        let deployed = deploy(&list);
        assert_eq!(read("pak_mods/x0000-Cape.pak"), "bare");
        assert_eq!(pak_files(&game).len(), 2);
        deployed.restore().unwrap();
        assert_eq!(pak_files(&game), ["re_chunk_000.pak"]);
        assert_eq!(fs::read_to_string(dirs.mod_dir("bare").join("Cape.pak")).unwrap(), "bare");
    }

    #[test]
    fn re_engine_packages_follow_each_games_directory_setting_and_restore_cleanly() {
        let cancel = AtomicBool::new(false);
        for id in ["2852190", "1375400", "2187220", "3046600", "2638890", "3500390"] {
            let temp = tempfile::tempdir().unwrap();
            let dirs = ModsRoot::at(temp.path().join("mods")).game(id);
            let game = temp.path().join("game");
            let official = game.join(format!("{PATCH}003.pak"));
            put(official.clone(), "update");
            put(game.join("dinput8.dll"), "loader");
            let mut list = ModList::new(id, "Edited title");
            let profile = games::Profile::of(&list.links, games::find(Some(id), ""));
            let directory = matches!(id, "2852190" | "2638890");
            assert_eq!(profile.supports_pak_directory(), directory, "{id}");
            let ctx = install::InstallCtx { dirs: &dirs, game_dir: Some(&game), profile: &profile };
            let src = temp.path().join("package");
            put(src.join("modinfo.ini"), "Name=Test");
            put(src.join("test.pak"), "pack");
            let loose = "natives/STM/test.mesh";
            put(src.join(loose), "mesh");
            let parts = fluffy::discover(&src, "package").unwrap();
            let staged = install::stage(&dirs, &install::Source::Folder(src), &cancel).unwrap();
            install::commit(&ctx, &mut list, &staged, install::Plan::Fluffy(parts), entry("package"), None, &cancel).unwrap();
            let enabled = crate::layers::enabled_layers(&list);
            let paths: Vec<_> = enabled.iter().map(|l| l.path(&dirs)).collect();
            let setup = Setup { layout: profile.paks, enabled: &enabled, ..Default::default() };
            for setting in [true, false] {
                put(game.join("re2_fw_config.txt"), &format!("IntegrityCheckBypass_LoadPakDirectory={setting}"));
                let target = if directory && setting { "pak_mods/x0000-test.pak" } else { "re_chunk_000.pak.patch_004.pak" };
                let deployed = journal_deploy::deploy_planned(&dirs, &game, &paths, &setup).unwrap();
                assert_eq!(fs::read(game.join(target)).unwrap(), b"pack", "{id}");
                assert_eq!(fs::read(game.join(loose)).unwrap(), b"mesh");
                assert!(!game.join("modinfo.ini").exists());
                deployed.restore().unwrap();
                assert!(!game.join(target).exists());
                assert!(!game.join(loose).exists());
                assert_eq!(fs::read(&official).unwrap(), b"update");
            }
        }
    }

    #[test]
    fn directory_support_is_independent_of_patch_style() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("game");
        let layers = [temp.path().join("mod")];
        let mut list = ModList::new("g", "Test");
        list.mods.push(entry("mod"));
        let enabled = crate::layers::enabled_layers(&list);
        put(layers[0].join("foo.pak"), "mod");
        put(game.join("dinput8.dll"), "loader");
        let target = |patch, directory| {
            let layout = Some(PakLayout { patch, directory });
            let setup = Setup { layout, enabled: &enabled, ..Default::default() };
            setup.plan(&game, &layers, &temp.path().join("overwrite")).unwrap()[&0]["foo.pak"].clone()
        };
        assert_eq!(target(PatchStyle::Patch, true), "pak_mods/x0000-foo.pak");
        assert_eq!(target(PatchStyle::SubPatch, false), format!("{SUB_PATCH}001.pak"));
        put(game.join("re2_fw_config.txt"), "IntegrityCheckBypass_LoadPakDirectory=false");
        assert_eq!(target(PatchStyle::Patch, true), format!("{PATCH}001.pak"));
        assert_eq!(target(PatchStyle::Detect, true), format!("{PATCH}001.pak"));
        put(game.join("re_chunk_000.pak.sub_000.pak"), "base");
        assert_eq!(target(PatchStyle::Detect, true), format!("{SUB_PATCH}001.pak"));
    }

    #[test]
    fn force_directory_is_per_game_and_never_edits_the_loader_settings() {
        let temp = tempfile::tempdir().unwrap();
        let root = ModsRoot::at(temp.path().join("mods"));
        let dirs = root.game("wilds");
        let game = temp.path().join("game");
        let config = game.join("re2_fw_config.txt");
        let disabled = "IntegrityCheckBypass_LoadPakDirectory=false";
        put(config.clone(), disabled);
        put(dirs.mod_dir("mod").join("cape.pak"), "cape");
        let mut list: ModList = serde_json::from_str(r#"{"gameKey":"wilds"}"#).unwrap();
        assert!(!list.force_pak_mods);
        list.mods.push(entry("mod"));
        list.force_pak_mods = true;
        crate::store::save(&dirs, &list).unwrap();
        assert!(!crate::store::load(&root.game("other")).force_pak_mods);
        let target = |id| {
            let list = crate::store::load(&dirs);
            let enabled = crate::layers::enabled_layers(&list);
            let layout = games::find(Some(id), "").and_then(|g| g.paks);
            let setup = Setup { loose: Default::default(), layout, enabled: &enabled, force_directory: list.force_pak_mods };
            setup.plan(&game, &[dirs.mod_dir("mod")], &dirs.overwrite()).unwrap()[&0]["cape.pak"].clone()
        };
        assert_eq!(target("2246340"), "pak_mods/x0000-cape.pak");
        put(game.join("dinput8.dll"), "loader");
        assert_eq!(target("2246340"), "pak_mods/x0000-cape.pak");
        assert_eq!(target("1446780"), format!("{PATCH}001.pak"));
        list.force_pak_mods = false;
        crate::store::save(&dirs, &list).unwrap();
        assert_eq!(target("2246340"), format!("{SUB_PATCH}001.pak"));
        assert_eq!(fs::read_to_string(config).unwrap(), disabled);
    }

    #[test]
    fn loader_setting_overrides_game_config_and_existing_numbers_are_reserved() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("game");
        let overwrite = temp.path().join("overwrite");
        let layers = [temp.path().join("custom"), temp.path().join("mod")];
        put(game.join("pak_mods/x0000-existing.pak"), "existing");
        put(game.join(format!("{SUB_PATCH}015.pak")), "official");
        put(game.join(format!("{PATCH}001.pak")), "official");
        put(game.join("re2_fw_config.txt"), "IntegrityCheckBypass_LoadPakDirectory=true");
        put(layers[0].join("pak_mods/x0001-manual.pak"), "manual");
        put(layers[1].join("foo.pak"), "mod");
        put(layers[1].join("reframework/data/private.pak"), "private");
        let mut list = ModList::new("g", "Test");
        list.mods.push(ModEntry { install_folder: Some("pak_mods".into()), ..entry("custom") });
        list.mods.push(entry("mod"));
        let enabled = crate::layers::enabled_layers(&list);
        let plan = |id| {
            let layout = games::find(Some(id), "").and_then(|g| g.paks);
            Setup { loose: Default::default(), layout, enabled: &enabled, force_directory: false }.plan(&game, &layers, &overwrite).unwrap()
        };
        assert_eq!(plan("2246340")[&1]["foo.pak"], format!("{SUB_PATCH}016.pak"));
        put(game.join("DINPUT8.DLL"), "loader");
        let expected = HashMap::from([(1, HashMap::from([("foo.pak".to_string(), "pak_mods/x0002-foo.pak".to_string())]))]);
        for id in ["2246340", "3764200", "3357650", "2054970"] {
            assert_eq!(plan(id), expected);
        }
        put(layers[1].join("re2_fw_config.txt"), "IntegrityCheckBypass_LoadPakDirectory=false");
        assert_eq!(plan("2246340")[&1]["foo.pak"], format!("{SUB_PATCH}016.pak"));
        put(overwrite.join("re2_fw_config.txt"), "LooseFileLoader_Enabled=false\r\nIntegrityCheckBypass_LoadPakDirectory = true\r\n");
        assert_eq!(plan("2246340"), expected);
        put(overwrite.join("re2_fw_config.txt"), "IntegrityCheckBypass_LoadPakDirectory = false\r\n");
        assert_eq!(plan("2246340")[&1]["foo.pak"], format!("{SUB_PATCH}016.pak"));
        assert_eq!(plan("1446780")[&1]["foo.pak"], format!("{PATCH}002.pak"));
        put(game.join(format!("{PATCH}002.pak")), "update");
        assert_eq!(plan("1446780")[&1]["foo.pak"], format!("{PATCH}003.pak"));
        for id in ["21690", "221040", "582010", "990080"] {
            assert!(plan(id).is_empty());
        }
    }
}
