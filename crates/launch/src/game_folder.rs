//! The folder a program must run from to be the game, for a game that goes on after the process
//! Heronite started is gone (see `crate::runtime`).

use std::path::{Component, Path};

use heronite_data::models::GameInfo;

use crate::plan::LaunchPlan;
use crate::probe::Probe;

/// Ubisoft Connect's loader beside a game's program: the program closes, and Ubisoft Connect starts
/// it again.
const UBISOFT_LOADERS: &[&str] = &[
    "uplay_r1_loader.dll",
    "uplay_r1_loader64.dll",
    "uplay_r2_loader.dll",
    "uplay_r2_loader64.dll",
    "upc_r1_loader.dll",
    "upc_r1_loader64.dll",
    "upc_r2_loader.dll",
    "upc_r2_loader64.dll",
];

/// Names of folders that hold many games or programs, not one.
const SHARED: &[&str] = &[
    "applications",
    "apps",
    "bin",
    "common",
    "desktop",
    "documents",
    "downloads",
    "emulators",
    "games",
    "jogos",
    "opt",
    "program files",
    "program files (x86)",
    "programs",
    "roms",
    "sbin",
    "system32",
    "windows",
];

/// Whether `folder` may hold other games too: one of [`SHARED`], the home folder, or right under a
/// drive's root.
fn is_shared(folder: &str, home: &str) -> bool {
    generic(folder, home, false)
}

/// A recorded installation (or the user's folder) can be directly under a drive root.
pub(crate) fn generic_install(folder: &str, home: &str) -> bool {
    generic(folder, home, true)
}

fn generic(folder: &str, home: &str, explicit: bool) -> bool {
    let normal = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
    let (folder, home) = (normal(folder), normal(home));
    let depth = folder.split('/').filter(|part| !part.is_empty() && !part.ends_with(':')).count();
    let name = folder.rsplit('/').next().unwrap_or_default();
    let drive = explicit && folder.as_bytes().get(1) == Some(&b':');
    depth == 0
        || (depth < 2 && !drive)
        || folder == home
        || SHARED.contains(&name)
        || ["/usr/", "/bin/", "/nix/"].iter().any(|root| folder.starts_with(root))
}

fn is_named_bin(folder: &str) -> bool {
    folder.rsplit(['/', '\\']).next().is_some_and(|name| name.eq_ignore_ascii_case("bin"))
}

fn parent(path: &str) -> Option<String> {
    let at = path.rfind(['/', '\\'])?;
    (at > 0).then(|| path[..at].to_string())
}

/// Names the game's folder in a plan that starts the game itself.
pub(crate) fn attach(plan: &mut LaunchPlan, probe: &dyn Probe, game: &GameInfo) {
    let Some(process) = plan.process_mut() else { return };
    // Something else starts the game (legendary only names it): the hand-off says how it is found.
    if process.handoff.is_some() && !process.ask_legendary {
        return;
    }
    let installed = game.install.install_path.as_deref().filter(|p| !p.is_empty() && game.runner != "sideload").map(str::to_string);
    let program = process.game_program.clone().or_else(|| {
        let program = &process.command.program;
        program.to_ascii_lowercase().ends_with(".exe").then(|| program.clone())
    });
    let beside = program.as_deref().filter(|p| Path::new(p).is_absolute() || p.starts_with('/') || p.contains(":\\")).and_then(parent);
    let folder = installed.or_else(|| beside.clone().filter(|f| !is_shared(f, &probe.home())));
    let of_program = || {
        let program =
            game.install.executable.as_deref().filter(|p| Path::new(p).components().any(|c| matches!(c, Component::Normal(_))))?;
        parent(&crate::env::join(folder.as_deref()?, &program.replace('\\', "/")))
    };
    let has_loader = |dir: &String| {
        let files = probe.list_dir(dir);
        files.iter().any(|f| UBISOFT_LOADERS.iter().any(|loader| f.eq_ignore_ascii_case(loader)))
    };
    process.reopened_by_store = [folder.clone(), beside.clone(), of_program()].iter().flatten().any(has_loader);
    // A `bin` with the loader in it is the game's, unlike most folders of that name.
    let folder = folder.or_else(|| {
        let bin = beside.filter(|dir| process.reopened_by_store && is_named_bin(dir))?;
        parent(&bin).filter(|f| !is_shared(f, &probe.home())).or(Some(bin))
    });
    process.game_folder = folder.filter(|f| probe.exists(f));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::ProcessPlan;
    use crate::probe::FakeProbe;

    #[test]
    fn folders_that_hold_other_games_are_not_one_games() {
        for folder in
            ["/home/u", "/home/u/Downloads", "/home/u/Games/", "/usr/bin", "/mnt", "/opt", "D:\\Games", "D:\\", "C:\\Program Files (x86)"]
        {
            assert!(is_shared(folder, "/home/u"), "{folder}");
        }
        for folder in ["/home/u/Games/Celeste", "/mnt/data/Celeste", "D:\\Games\\Hades", "C:\\Program Files\\Hades", "/opt/celeste/data"] {
            assert!(!is_shared(folder, "/home/u"), "{folder}");
        }
    }

    #[test]
    fn an_explicit_install_can_be_right_under_a_drive_root() {
        for path in [r"D:\Overwatch", r"E:\Hades", "d:/Celeste/"] {
            assert!(!generic_install(path, ""));
            assert!(is_shared(path, ""));
        }
        for path in [r"D:\", r"D:\Games", "C:/Users/Rafa", "/", "/home", "/usr/bin", "/tmp"] {
            assert!(generic_install(path, r"c:\users\rafa"), "{path}");
        }
    }

    fn attached(program: &str, runner: &str, installed: Option<&str>, edit: impl FnOnce(&mut ProcessPlan)) -> ProcessPlan {
        let probe = ["/games/AC/ACS.exe", "/games/AC/uplay_r1_loader64.dll", "/games/Hades/x64/Hades.exe", "/home/u/Downloads/tiny.exe"]
            .into_iter()
            .chain(["/fc3/bin/farcry3.exe", "/fc3/bin/uplay_r1_loader64.dll", "/fc3", "/fc3/bin"])
            .chain(["/games/FC3/bin/farcry3.exe", "/games/FC3/bin/uplay_r1_loader64.dll", "/games/FC3", "/games/FC3/bin"])
            .chain(["/games/AC", "/games/Hades", "/games/Hades/x64", "/home/u/Downloads"])
            .fold(FakeProbe::new("/home/u"), |probe, path| probe.with_path(path));
        let mut process = ProcessPlan { game_program: Some(program.into()), ..Default::default() };
        edit(&mut process);
        let mut plan = LaunchPlan::Native(process);
        let mut game = GameInfo { runner: runner.into(), ..Default::default() };
        game.install.install_path = installed.map(str::to_string);
        attach(&mut plan, &probe, &game);
        plan.process().unwrap().clone()
    }

    #[test]
    fn a_game_is_looked_for_in_its_own_folder_alone() {
        let folder = |p: ProcessPlan| p.game_folder;
        assert_eq!(folder(attached("/games/Hades/x64/Hades.exe", "gog", Some("/games/Hades"), |_| {})).as_deref(), Some("/games/Hades"));
        assert_eq!(folder(attached("/games/Hades/x64/Hades.exe", "sideload", None, |_| {})).as_deref(), Some("/games/Hades/x64"));
        assert_eq!(folder(attached("/home/u/Downloads/tiny.exe", "sideload", None, |_| {})), None);
        let asked = attached("/games/Hades/x64/Hades.exe", "sideload", None, |p| p.handoff = Some(Default::default()));
        assert_eq!(folder(asked), None, "another launcher is asked for it");
    }

    #[test]
    fn a_game_with_ubisofts_loader_is_started_again_by_its_store() {
        assert!(attached("/games/AC/ACS.exe", "sideload", None, |_| {}).reopened_by_store);
        assert!(attached("/usr/bin/legendary", "legendary", Some("/games/AC"), |_| {}).reopened_by_store);
        assert!(!attached("/games/Hades/x64/Hades.exe", "sideload", None, |_| {}).reopened_by_store);
        let far_cry = attached("/games/FC3/bin/farcry3.exe", "sideload", None, |_| {});
        assert_eq!((far_cry.reopened_by_store, far_cry.game_folder.as_deref()), (true, Some("/games/FC3")));
        let at_the_root = attached("/fc3/bin/farcry3.exe", "sideload", None, |_| {});
        assert_eq!(at_the_root.game_folder.as_deref(), Some("/fc3/bin"));
    }
}
