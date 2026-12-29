//! What a launch calls: applies the enabled mods to the game's folder (a
//! FUSE or kernel overlay on Linux, the files put in place on Windows),
//! lists their plugins and tells which environment the game needs.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use heronite_i18n::{tr, trn};

use crate::bethesda_ini::{self, IniGuard};
use crate::fluffy::game_build;
use crate::games::{KnownGame, Profile};
use crate::model::Progress;
use crate::paths::{GameDirs, ModsRoot};
use crate::plugins::{self, PluginsGuard, UserHome};
use crate::store;

pub struct ApplyRequest<'a> {
    pub root: &'a ModsRoot,
    /// `<data>/tools/bin`: where `fuse-overlayfs` is kept or downloaded to.
    pub tools_bin: &'a Path,
    pub game_key: &'a str,
    pub game_dir: &'a Path,
    /// Where the game keeps its user's files (`Plugins.txt`, `*Custom.ini`):
    /// its Wine prefix, or on Windows the user's own folders.
    pub home: Option<UserHome<'a>>,
    pub loose: crate::fluffy::loose::Layout,
    pub known: Option<&'static KnownGame>,
}

#[derive(Debug)]
enum Deployment {
    #[cfg(not(windows))]
    Mount(crate::deploy::Mount),
    #[cfg_attr(not(windows), allow(dead_code))]
    Files(crate::journal_deploy::Deployed),
}

impl Deployment {
    fn game_dir(&self) -> &Path {
        match self {
            #[cfg(not(windows))]
            Deployment::Mount(m) => m.game_dir(),
            Deployment::Files(d) => d.game_dir(),
        }
    }
}

/// Mods in effect.
#[derive(Debug)]
pub struct Applied {
    /// Variables to add to the game's environment (`WINEDLLOVERRIDES`; none
    /// on Windows); merge the value with the launch's own through
    /// [`merge_dll_overrides`].
    pub env: Vec<(String, String)>,
    /// One English line for the game's log.
    pub summary: String,
    // Fields drop in this order: the user's files go back before the mods
    // leave the game folder.
    _plugins: Option<PluginsGuard>,
    _ini: Option<IniGuard>,
    deployment: Option<Deployment>,
}

impl Applied {
    #[cfg(target_os = "linux")]
    pub fn launch_layers(&self) -> Option<&Path> {
        match self.deployment.as_ref()? {
            Deployment::Mount(mount) => mount.launch_layers(),
            Deployment::Files(_) => None,
        }
    }

    pub fn game_dir(&self) -> Option<&Path> {
        self.deployment.as_ref().map(Deployment::game_dir)
    }
}

/// `Ok(None)`: the game has no mods to apply (no `mods.json`, "Play with
/// mods" off, or nothing enabled).
pub fn apply(req: &ApplyRequest, progress: &mut dyn FnMut(Progress), cancel: &AtomicBool) -> Result<Option<Applied>, String> {
    let dirs = req.root.game(req.game_key);
    if !dirs.list_file().is_file() {
        return Ok(None);
    }
    let list = store::load(&dirs);
    if !list.active {
        return Ok(None);
    }
    let failed = |e: String| tr!("Mods could not be applied: {error}", error = e);

    let enabled = crate::layers::enabled_layers(&list);
    let mut layers: Vec<PathBuf> = Vec::new();
    let mut missing: Vec<&str> = Vec::new();
    for layer in &enabled {
        let dir = layer.path(&dirs);
        if dir.is_dir() {
            layers.push(dir);
        } else {
            log::warn!("mods: the folder of {} is missing ({})", layer.name(), dir.display());
            missing.push(if layer.name().trim().is_empty() { layer.entry.id.as_str() } else { layer.name() });
        }
    }
    // A game whose saves expect its mods must not start without some of them.
    if !missing.is_empty() {
        let names = missing.join(", ");
        return Err(failed(trn!(
            missing.len(),
            "{n} enabled mod is missing its files: {names}. Reinstall or remove it in Mods.",
            "{n} enabled mods are missing their files: {names}. Reinstall or remove them in Mods.",
            names
        )));
    }
    if layers.is_empty() {
        return Ok(None);
    }

    #[cfg(not(windows))]
    let overlay = if list.deployment_backend == crate::DeploymentBackend::KernelOverlayfs {
        PathBuf::new()
    } else {
        let support = crate::tool::support(req.tools_bin);
        if support.fusermount.is_none() || !support.dev_fuse {
            return Err(failed(support.problem().unwrap_or_default()));
        }
        crate::tool::ensure(req.tools_bin, progress, cancel).map_err(failed)?
    };
    #[cfg(windows)]
    let _ = (progress, cancel);
    // Before mounting: the game's own folders, not the mods'.
    let exe_dirs = crate::install::exe_dirs(req.game_dir);
    let build = req.known.and_then(|game| game_build::snapshot(game, &dirs, req.game_dir));

    // Before mounting too: old games are ordered by the time of the game's own
    // plugins, and once the mods are over the folder theirs would count.
    let mut summary = String::new();
    let profile = Profile::of(&list.links, req.known);
    let planner = crate::providers::planner(req.known, req.loose, &enabled, list.force_pak_mods);
    let spec = profile.plugins;
    let mut guard = None;
    if let (Some(spec), Some(home)) = (spec, req.home) {
        match plugins::write(home, &spec, &dirs, &list, req.game_dir) {
            Ok(Some(g)) => {
                summary.push_str(&format!("; Plugins.txt: {} plugins", g.count()));
                guard = Some(g);
            }
            Ok(None) => summary.push_str("; Plugins.txt: no user folder yet"),
            Err(e) => {
                log::warn!("mods: Plugins.txt: {e}");
                summary.push_str(&format!("; Plugins.txt failed: {e}"));
            }
        }
    }
    let mut ini = None;
    if let Some(home) = req.home {
        match bethesda_ini::ensure_loose_files(home, req.known) {
            Ok(Some(g)) => {
                summary.push_str(&format!("; {}: loose files on", g.file().file_name().unwrap_or_default().to_string_lossy()));
                ini = Some(g);
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!("mods: loose files setting: {e}");
                summary.push_str(&format!("; loose files setting failed: {e}"));
            }
        }
    }
    #[cfg(not(windows))]
    let (deployment, how) = {
        let mount =
            crate::deploy::mount_planned(&overlay, &dirs, req.game_dir, &layers, &planner, list.deployment_backend).map_err(failed)?;
        let how = format!("mounted over {} with {}", mount.game_dir().display(), list.deployment_backend.label());
        (Deployment::Mount(mount), how)
    };
    #[cfg(windows)]
    let (deployment, how) = deploy_files(&dirs, req.game_dir, &layers, &planner).map_err(failed)?;
    if let Some(build) = build {
        game_build::record(&dirs, &build);
    }
    let enabled_mods = enabled.iter().map(|layer| &layer.entry.id).collect::<std::collections::HashSet<_>>().len();
    let mut summary = format!("Mods: {} of {} enabled, {how}{summary}", enabled_mods, list.mods.len());

    // Looked at again now, not only at install: mods installed before a DLL
    // was known as a proxy get their override too.
    let mut dlls: Vec<String> = enabled.iter().flat_map(|layer| layer.dll_overrides().iter().map(|d| d.to_lowercase())).collect();
    dlls.extend(layers.iter().flat_map(|l| crate::install::proxy_dlls(l, &exe_dirs)));
    dlls.sort();
    dlls.dedup();
    let env = dll_env(&dlls);
    if !dlls.is_empty() {
        let label = if env.is_empty() { "proxy DLLs (loaded from the game folder)" } else { "DLL overrides" };
        summary.push_str(&format!("; {label}: {}", dlls.join(", ")));
    }
    Ok(Some(Applied { env, summary, _plugins: guard, _ini: ini, deployment: Some(deployment) }))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn deploy_files(
    dirs: &GameDirs,
    game_dir: &Path,
    layers: &[PathBuf],
    planner: &dyn crate::deployment::Planner,
) -> Result<(Deployment, String), String> {
    let deployed = crate::journal_deploy::deploy_planned(dirs, game_dir, layers, planner)?;
    let s = deployed.summary();
    let how = format!(
        "{} files put into {} ({} linked, {} copied, {} game files set aside until the game ends)",
        s.files,
        deployed.game_dir().display(),
        s.linked,
        s.copied,
        s.replaced
    );
    Ok((Deployment::Files(deployed), how))
}

/// Wine and Proton prefer their own build of a DLL unless told otherwise;
/// Windows loads the one in the game's folder first by itself (none of the
/// proxy names is a KnownDLL), so it needs no variable.
fn dll_env(dlls: &[String]) -> Vec<(String, String)> {
    if dlls.is_empty() || cfg!(windows) {
        Vec::new()
    } else {
        vec![("WINEDLLOVERRIDES".to_string(), merge_dll_overrides(None, dlls))]
    }
}

/// `existing` (a `WINEDLLOVERRIDES` value, `a,b=n,b;c=d`) with `add` set to
/// `n,b` (native, then built-in): the other entries stay, the DLLs in `add`
/// are taken out of the entries that named them and listed last.
pub fn merge_dll_overrides(existing: Option<&str>, add: &[String]) -> String {
    let ours: Vec<String> = add.iter().map(|d| d.to_lowercase()).collect();
    let mut parts: Vec<String> = Vec::new();
    for entry in existing.unwrap_or_default().split(';').map(str::trim).filter(|e| !e.is_empty()) {
        let Some((modules, mode)) = entry.split_once('=') else {
            parts.push(entry.to_string());
            continue;
        };
        let kept: Vec<&str> = modules.split(',').map(str::trim).filter(|m| !m.is_empty() && !ours.contains(&m.to_lowercase())).collect();
        if !kept.is_empty() {
            parts.push(format!("{}={mode}", kept.join(",")));
        }
    }
    let mut seen = Vec::new();
    for dll in &ours {
        if !seen.contains(dll) {
            parts.push(format!("{dll}=n,b"));
            seen.push(dll.clone());
        }
    }
    parts.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::find;
    use crate::model::{ModEntry, ModList};
    use crate::tool;
    use std::fs;

    fn can_mount() -> bool {
        Path::new("/dev/fuse").exists() && tool::fusermount().is_some() && tool::find(Path::new("/nonexistent")).is_some()
    }

    fn put(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn game(t: &Path) -> PathBuf {
        let game = t.join("game");
        put(game.join("Data/Skyrim.esm"), "game");
        put(game.join("Data/base.txt"), "game");
        game
    }

    #[test]
    fn mounts_lists_plugins_and_cleans_up() {
        if !can_mount() {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let root = ModsRoot::at(t.path().join("mods"));
        let dirs = root.game("g");
        let game = game(t.path());
        put(dirs.mod_dir("a").join("Data/Mod.esp"), "mod");
        put(dirs.mod_dir("a").join("Data/base.txt"), "mod");
        put(dirs.mod_dir("a").join("winhttp.dll"), "dll");
        let mut list = ModList::new("g", "Skyrim");
        list.mods.push(ModEntry {
            id: "a".into(),
            enabled: true,
            plugins: vec!["Mod.esp".into()],
            dll_overrides: vec!["winhttp".into()],
            ..Default::default()
        });
        store::save(&dirs, &list).unwrap();
        let prefix = t.path().join("prefix");
        let appdata = prefix.join("drive_c/users/steamuser/AppData/Local/Skyrim Special Edition");
        fs::create_dir_all(&appdata).unwrap();
        fs::write(appdata.join("Plugins.txt"), "*Mine.esp\r\n").unwrap();

        let known = find(Some("489830"), "");
        let req = ApplyRequest {
            root: &root,
            tools_bin: t.path(),
            game_key: "g",
            game_dir: &game,
            home: Some(UserHome::Prefix(&prefix)),
            known,
            loose: Default::default(),
        };
        let applied = apply(&req, &mut |_| {}, &AtomicBool::new(false)).unwrap().unwrap();
        assert_eq!(applied.env, [("WINEDLLOVERRIDES".to_string(), "winhttp=n,b".to_string())]);
        assert!(applied.summary.starts_with("Mods: 1 of 1 enabled, mounted over "), "{}", applied.summary);
        assert!(applied.summary.contains("Plugins.txt: 1 plugins"), "{}", applied.summary);
        assert_eq!(fs::read_to_string(game.join("Data/base.txt")).unwrap(), "mod");
        assert!(game.join("Data/Mod.esp").exists() && game.join("winhttp.dll").exists());
        assert!(fs::read_to_string(appdata.join("Plugins.txt")).unwrap().contains("*Mod.esp"));
        drop(applied);
        assert!(!game.join("Data/Mod.esp").exists());
        assert_eq!(fs::read_to_string(game.join("Data/base.txt")).unwrap(), "game");
        assert_eq!(fs::read_to_string(appdata.join("Plugins.txt")).unwrap(), "*Mine.esp\r\n");
    }

    #[test]
    fn legacy_mods_deploy_with_fluffy_options_and_survive_pausing_the_group() {
        use crate::fluffy::{self, Part};
        use crate::order;

        let t = tempfile::tempdir().unwrap();
        let root = ModsRoot::at(t.path().join("mods"));
        let dirs = root.game("rise");
        let game = t.path().join("game");
        put(game.join("MonsterHunterRise.exe"), "fixture executable");
        put(game.join("natives/STM/data.bin"), "base game");
        put(
            dirs.list_file(),
            r#"{"format":1,"gameKey":"rise","title":"Monster Hunter Rise","active":true,"mods":[
                {"id":"framework","name":"Framework","enabled":true,"source":{"kind":"file"},"dllOverrides":["dinput8"]},
                {"id":"old-loose","name":"Old loose mod","enabled":true,"source":{"kind":"file"}},
                {"id":"disabled","name":"Disabled old mod","enabled":false,"source":{"kind":"file"}}
            ]}"#,
        );
        put(dirs.mod_dir("framework").join("dinput8.dll"), "legacy proxy");
        put(dirs.mod_dir("framework").join("reframework/autorun/existing.lua"), "legacy script");
        put(dirs.mod_dir("old-loose").join("natives/STM/data.bin"), "legacy loose file");
        put(dirs.mod_dir("disabled").join("disabled.txt"), "must stay disabled");
        let mut list = store::load(&dirs);
        assert_eq!(list.enabled().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["framework", "old-loose"]);
        list.mods.push(ModEntry {
            id: "colors".into(),
            name: "Colors".into(),
            enabled: true,
            components: Some(vec![
                Part { key: "blue".into(), name: "Blue".into(), bundle: Some("Colors".into()), enabled: true, ..Default::default() },
                Part { key: "red".into(), name: "Red".into(), bundle: Some("Colors".into()), ..Default::default() },
                Part {
                    key: "patch".into(),
                    name: "Patch".into(),
                    bundle: Some("Colors".into()),
                    enabled: true,
                    priority: 1,
                    ..Default::default()
                },
            ]),
            ..Default::default()
        });
        let layer = |index| fluffy::part_dir(&dirs.mod_dir("colors"), index).join("files");
        put(layer(0).join("natives/STM/data.bin"), "selected Fluffy option");
        put(layer(1).join("natives/STM/data.bin"), "unselected Fluffy option");
        put(layer(1).join("unselected.txt"), "must stay disabled");
        put(dirs.mod_dir("old-loose").join("natives/STM/details.bin"), "legacy details");
        put(layer(2).join("natives/STM/details.bin"), "Fluffy patch");
        store::save(&dirs, &list).unwrap();
        let read = |path: &str| fs::read_to_string(game.join(path)).unwrap();
        let assert_restored = || {
            assert_eq!(read("natives/STM/data.bin"), "base game");
            assert!(!game.join("dinput8.dll").exists());
            assert!(!game.join("reframework").exists());
        };
        let assert_deployed = |winner| {
            assert_eq!(read("natives/STM/data.bin"), winner);
            assert_eq!(read("dinput8.dll"), "legacy proxy");
            assert_eq!(read("reframework/autorun/existing.lua"), "legacy script");
            assert!(!game.join("disabled.txt").exists());
            assert!(!game.join("unselected.txt").exists());
        };
        let group = crate::catalog::installed_mods(&list).into_iter().find(|group| group.name() == "Colors").unwrap();
        let mut paused = list.clone();
        paused.paused_groups.insert(group.id());
        let mut interleaved = list.clone();
        let blue = crate::layers::layers(list.get("colors").unwrap()).next().unwrap().id();
        let loose = crate::layers::layers(list.get("old-loose").unwrap()).next().unwrap().id();
        assert!(order::move_layers(&mut interleaved, std::slice::from_ref(&loose), std::slice::from_ref(&blue), true));
        let conflicts = crate::conflicts::compute(&dirs, &interleaved);
        let colors = &conflicts.per_group[&group.id()];
        assert_eq!(colors.overrides, [("old-loose".into(), 1)]);
        assert_eq!(colors.overridden_by, [("old-loose".into(), 1)]);
        assert_eq!(conflicts.per_mod["old-loose"].overrides, [("colors".into(), 1)]);
        assert_eq!(conflicts.per_mod["old-loose"].overridden_by, [("colors".into(), 1)]);
        let patch = crate::layers::layers(list.get("colors").unwrap()).last().unwrap().id();
        let layer = &conflicts.per_layer[&loose];
        assert_eq!(layer.overrides, [(blue, 1)]);
        assert_eq!(layer.overridden_by, [(patch, 1)]);
        assert!(!layer.fully_overridden);
        let states = [
            (&list, "selected Fluffy option", "Fluffy patch"),
            (&paused, "legacy loose file", "legacy details"),
            (&interleaved, "legacy loose file", "Fluffy patch"),
        ];
        for (list, winner, details) in states {
            let paths: Vec<_> = crate::layers::enabled_layers(list).into_iter().map(|layer| layer.path(&dirs)).collect();
            let deployed = crate::journal_deploy::deploy(&dirs, &game, &paths).unwrap();
            assert_deployed(winner);
            assert_eq!(read("natives/STM/details.bin"), details);
            deployed.restore().unwrap();
            assert_restored();
        }

        #[cfg(not(windows))]
        if can_mount() {
            let req = ApplyRequest {
                root: &root,
                tools_bin: t.path(),
                game_key: "rise",
                game_dir: &game,
                home: None,
                loose: Default::default(),
                known: find(Some("1446780"), ""),
            };
            for (list, winner, details) in states {
                store::save(&dirs, list).unwrap();
                let mounted = apply(&req, &mut |_| {}, &AtomicBool::new(false)).unwrap().unwrap();
                assert_eq!(mounted.env, [("WINEDLLOVERRIDES".into(), "dinput8=n,b".into())]);
                assert_deployed(winner);
                assert_eq!(read("natives/STM/details.bin"), details);
                drop(mounted);
                assert_restored();
            }
        }
    }
}
