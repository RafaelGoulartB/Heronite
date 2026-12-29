use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::{AppliedMods, GameMods};
use heronite_mods::apply::{self, ApplyRequest};
use heronite_mods::games;
use heronite_mods::plugins::UserHome;
use heronite_mods::{deployment, install, store, ModsRoot, Progress};

use super::facts;

/// What the launcher asks for the mods of a game it starts.
pub struct ModsLaunch {
    paths: DataPaths,
}

impl ModsLaunch {
    pub fn new(paths: DataPaths) -> Self {
        Self { paths }
    }
}

impl GameMods for ModsLaunch {
    fn apply(&self, app_name: &str, runner: &str, status: &mut dyn FnMut(&str)) -> Result<Option<AppliedMods>, String> {
        // An extension's veto comes first: nothing is put in place for a launch it stops.
        let hook = crate::services::extensions::before_launch(runner, app_name)?;
        let mods = if super::available() { apply_to(&self.paths, &format!("{runner}_{app_name}"), status)? } else { None };
        Ok(with_extension_env(mods, hook.env))
    }

    fn release(&self, app_name: &str, runner: &str) {
        if super::available() {
            release_of(&self.paths, &format!("{runner}_{app_name}"));
        }
    }
}

/// `mods` with the variables the extensions added to the game's process.
fn with_extension_env(mods: Option<AppliedMods>, env: Vec<(String, String)>) -> Option<AppliedMods> {
    if env.is_empty() {
        return mods;
    }
    let names = env.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ");
    Some(match mods {
        Some(mut applied) => {
            applied.env.extend(env);
            applied
        }
        None => AppliedMods {
            command_prefix: Vec::new(),
            env,
            summary: format!("Extensions added to the environment: {names}"),
            guard: Box::new(()),
        },
    })
}

/// Takes away the mods a game kept when the app that applied them quit before the game ended (an overlay on Linux, the files in its folder on Windows).
fn release_of(paths: &DataPaths, game_key: &str) {
    let root = ModsRoot::default_for(paths);
    let dirs = root.game(game_key);
    if !dirs.list_file().is_file() {
        return;
    }
    let Ok(game) = facts::find_game(paths, game_key) else { return };
    if let Some(dir) = facts::game_dir(paths, &game, &store::load(&dirs).links) {
        deployment::release(&root, &dir);
    }
}

fn apply_to(paths: &DataPaths, game_key: &str, status: &mut dyn FnMut(&str)) -> Result<Option<AppliedMods>, String> {
    let root = ModsRoot::default_for(paths);
    let dirs = root.game(game_key);
    // Most games have no mods: a file check, nothing else.
    if !dirs.list_file().is_file() {
        return Ok(None);
    }
    let list = store::load(&dirs);
    if !list.applies() {
        return Ok(None);
    }
    status(tr!("Applying mods…"));
    let game = facts::find_game(paths, game_key)?;
    let found = facts::resolve(paths, &game, &list.links);
    let game_dir = found.dir.ok_or_else(|| {
        tr!("The folder of {game} was not found on this computer, so its mods cannot be applied", game = game.title.clone())
    })?;
    #[cfg(target_os = "linux")]
    if found.through_steam && list.deployment_backend == heronite_mods::DeploymentBackend::KernelOverlayfs {
        let app_id = game.steam_app_id.as_deref().unwrap_or_default();
        super::steam::require_kernel_wrapper(paths, app_id, game_key)?;
    }
    let tools_bin = paths.root.join("tools/bin");
    // Windows: the user's own folders (Documents may be OneDrive's).
    let (local_app_data, documents) = (dirs::data_local_dir().unwrap_or_default(), dirs::document_dir().unwrap_or_default());
    let home = if cfg!(windows) {
        Some(UserHome::Native { local_app_data: &local_app_data, documents: &documents })
    } else {
        found.prefix.as_deref().filter(|_| !found.native).map(UserHome::Prefix)
    };
    let known = games::find(game.steam_app_id.as_deref(), &game.title);
    let request = ApplyRequest {
        root: &root,
        tools_bin: &tools_bin,
        game_key,
        game_dir: &game_dir,
        home,
        known,
        loose: heronite_mods::fluffy::loose::Layout::for_game(known, &game),
    };
    // Progress only comes while fuse-overlayfs downloads (first use).
    let mut downloading = false;
    let mut progress = |_: Progress| {
        if !std::mem::replace(&mut downloading, true) {
            status(tr!("Downloading fuse-overlayfs…"));
        }
    };
    let applied = apply::apply(&request, &mut progress, &AtomicBool::new(false))?;
    let Some(applied) = applied else { return Ok(None) };
    #[cfg(target_os = "linux")]
    let command_prefix = if let Some(layers) = applied.launch_layers() { super::steam::overlay_prefix(layers, false)? } else { Vec::new() };
    #[cfg(not(target_os = "linux"))]
    let command_prefix = Vec::new();
    Ok(Some(AppliedMods { command_prefix, env: applied.env.clone(), summary: applied.summary.clone(), guard: Box::new(applied) }))
}

/// At start, off the UI thread: sweeps what an install that never finished left in each game's folder and, with `unmount_stale`, takes away the mods a crash left applied (those of the games in `running` stay).
pub fn startup(paths: &DataPaths, running: &[String], unmount_stale: bool) {
    if !super::available() {
        return;
    }
    let root = ModsRoot::default_for(paths);
    for entry in std::fs::read_dir(root.path()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_dir() && entry.path() != root.cache_dir() {
            install::sweep(&root.game(&name));
        }
    }
    if unmount_stale {
        deployment::cleanup_stale(&root, &folders_of(paths, running));
    }
}

/// The folders of the games that are running (their mounts are in use).
fn folders_of(paths: &DataPaths, running: &[String]) -> Vec<PathBuf> {
    if running.is_empty() {
        return Vec::new();
    }
    let Ok(library) = heronite_data::Library::load_with(paths, true) else { return Vec::new() };
    let root = ModsRoot::default_for(paths);
    library
        .games
        .iter()
        .filter(|g| running.contains(&g.app_name))
        .filter_map(|g| facts::game_dir(paths, g, &store::load(&root.game(&g.key)).links))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_mods::{ModEntry, ModList};

    fn paths(t: &tempfile::TempDir) -> DataPaths {
        DataPaths { root: t.path().to_path_buf() }
    }

    #[test]
    fn a_game_without_mods_is_left_alone() {
        let t = tempfile::tempdir().unwrap();
        let mut said = Vec::new();
        let r = apply_to(&paths(&t), "legendary_x", &mut |s| said.push(s.to_string()));
        assert!(matches!(r, Ok(None)));
        assert!(said.is_empty());
    }

    #[test]
    fn mods_that_are_off_or_not_played_with_are_not_applied() {
        let t = tempfile::tempdir().unwrap();
        let p = paths(&t);
        let root = ModsRoot::default_for(&p);
        let mut list = ModList::new("legendary_x", "X");
        list.mods.push(ModEntry { id: "a".into(), enabled: false, ..Default::default() });
        store::save(&root.game("legendary_x"), &list).unwrap();
        assert!(matches!(apply_to(&p, "legendary_x", &mut |_| {}), Ok(None)));
        list.mods[0].enabled = true;
        list.active = false;
        store::save(&root.game("legendary_x"), &list).unwrap();
        assert!(matches!(apply_to(&p, "legendary_x", &mut |_| {}), Ok(None)));
    }

    #[test]
    fn mods_that_apply_to_an_unknown_game_stop_the_launch() {
        let t = tempfile::tempdir().unwrap();
        let p = paths(&t);
        let root = ModsRoot::default_for(&p);
        let mut list = ModList::new("legendary_x", "X");
        list.mods.push(ModEntry { id: "a".into(), enabled: true, ..Default::default() });
        store::save(&root.game("legendary_x"), &list).unwrap();
        let mut said = Vec::new();
        let r = apply_to(&p, "legendary_x", &mut |s| said.push(s.to_string()));
        assert!(r.is_err());
        assert_eq!(said, vec!["Applying mods…".to_string()]);
    }
}
