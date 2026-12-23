//! Adding the emulator once it is installed, exactly as if the user had added it: the catalog's
//! profiles, RetroArch's cores where they are; never a second copy of one already configured.

use std::path::Path;

use anyhow::Result;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::emulators::UserEmulator;

use super::system::Os;
use super::{download, Installed};
use crate::catalog::emulator_definition;
use crate::detect::{self, DetectEnv};
use crate::discover::is_configured;
use crate::store;

/// What the install left on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// A program at this path.
    Executable(String),
    /// A Flatpak with this id.
    Flatpak(String),
    /// A package manager put it somewhere: look for it (`winget`: the package's id).
    Search { winget: Option<String> },
}

/// Where a package manager put the emulator `definition_id`: `PATH`, then on Windows winget's and
/// the usual folders (Program Files, Scoop's apps...).
pub(crate) fn find_installed(env: &dyn DetectEnv, definition_id: &str, os: Os, winget: Option<&str>) -> Option<String> {
    let def = emulator_definition(definition_id)?;
    if let Some(found) = def.binaries.iter().find_map(|b| env.which(b)) {
        return Some(found);
    }
    if os != Os::Windows {
        return None;
    }
    // The `PATH` of this process predates the install: winget's links are looked for directly.
    detect::winget_install(env, &def.binaries, winget).or_else(|| detect::windows_install(env, def).map(|(path, _)| path))
}

/// Registers what `found` names as an emulator of `definition_id`.
pub(crate) fn register(paths: &DataPaths, env: &dyn DetectEnv, definition_id: &str, found: Found, os: Os) -> Result<Installed> {
    let (executable, flatpak_id) = match found {
        Found::Executable(path) => (path, None),
        Found::Flatpak(id) => ("flatpak".to_string(), Some(id)),
        Found::Search { winget } => match find_installed(env, definition_id, os, winget.as_deref()) {
            Some(path) => (path, None),
            None => {
                return Ok(Installed {
                    emulator: None,
                    already_added: false,
                    note: Some(tr!("It was installed, but Heronite could not find it: use Detect emulators.").into()),
                })
            }
        },
    };
    let existing = store::list_user_emulators(paths)?;
    let note = |e: &UserEmulator| retroarch_note(definition_id, e);
    if is_configured(&existing, &executable, flatpak_id.as_deref()) {
        let same = existing.iter().find(|e| match &flatpak_id {
            Some(id) => e.launch_kind == "flatpak" && e.flatpak_id.as_deref() == Some(id),
            None => e.launch_kind != "flatpak" && same_file(&e.executable, &executable),
        });
        if let Some(e) = same {
            return Ok(Installed { note: note(e), emulator: Some(e.clone()), already_added: true });
        }
    }
    if flatpak_id.is_none() {
        if let Some(moved) = moved_build(env, definition_id, &existing, &executable) {
            let saved = store::replace_user_emulator(paths, moved)?;
            return Ok(Installed { note: note(&saved), emulator: Some(saved), already_added: true });
        }
    }
    let launch_kind = if flatpak_id.is_some() { "flatpak" } else { "native" };
    let emulator = UserEmulator {
        definition_id: definition_id.into(),
        name: emulator_definition(definition_id).map(|d| d.name.clone()).unwrap_or_else(|| definition_id.into()),
        profiles: detect::profiles_for_definition(env, definition_id, &executable, launch_kind),
        executable,
        launch_kind: launch_kind.into(),
        flatpak_id,
        ..Default::default()
    };
    let added = store::insert_user_emulator(paths, emulator)?;
    Ok(Installed { note: note(&added), emulator: Some(added), already_added: false })
}

/// The emulator already configured from the downloaded build `executable` replaced, now running
/// the new program. A newer archive may keep it elsewhere in the folder (`app/Cemu_2.7/Cemu.exe`
/// after `app/Cemu_2.6/Cemu.exe`): the emulator follows it and keeps its settings and games,
/// where adding a second one would leave the first pointing at nothing.
fn moved_build(env: &dyn DetectEnv, definition_id: &str, existing: &[UserEmulator], executable: &str) -> Option<UserEmulator> {
    let folder = managed_folder(executable)?;
    let old = existing.iter().find(|e| {
        e.definition_id == definition_id
            && e.launch_kind != "flatpak"
            && managed_folder(&e.executable).as_ref() == Some(&folder)
            && !env.exists(&e.executable)
    })?;
    let mut next = old.clone();
    next.executable = executable.to_string();
    // A folder of the build that is gone would start it nowhere.
    if next.install_dir.as_deref().is_some_and(|d| !d.is_empty() && !env.exists(d)) {
        next.install_dir = None;
    }
    Some(next)
}

fn same_file(a: &str, b: &str) -> bool {
    a == b || std::fs::canonicalize(a).ok().is_some_and(|x| std::fs::canonicalize(b).ok().is_some_and(|y| x == y))
}

/// RetroArch without cores runs nothing yet: they are downloaded inside it.
fn retroarch_note(definition_id: &str, e: &UserEmulator) -> Option<String> {
    (definition_id == "retroarch" && e.profiles.iter().all(|p| p.core_path.is_none()))
        .then(|| tr!("RetroArch has no cores yet: download them in RetroArch, under Online Updater → Core Downloader.").to_string())
}

/// How far above a program its build's folder is looked for: `app` and the folders an archive
/// may nest its program in ([`download::find_program`] goes as deep).
const FOLDER_DEPTH: usize = 10;

/// The folder of the build Heronite downloaded that `executable` runs from: the nearest folder
/// above it with Heronite's record, the program being the file beside the record or inside the
/// unpacked `app` folder. The user picks where downloads go, and may pick again later, so a
/// build is known by its record and not by where it is.
pub(crate) fn managed_folder(executable: &str) -> Option<std::path::PathBuf> {
    let program = Path::new(executable);
    if !program.is_absolute() {
        return None;
    }
    let folder = program.ancestors().skip(1).take(FOLDER_DEPTH).find(|dir| {
        // Without files, the build was removed and the folder is only the user's.
        download::read_record(dir).is_some_and(|r| r.files.is_none_or(|files| !files.is_empty()))
    })?;
    let mut inside = program.strip_prefix(folder).ok()?.components();
    let first = inside.next()?;
    let ours = inside.next().is_none() || first.as_os_str() == download::APP_DIR;
    ours.then(|| folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct Env {
        bins: HashMap<String, String>,
        files: HashSet<String>,
    }

    impl DetectEnv for Env {
        fn which(&self, name: &str) -> Option<String> {
            self.bins.get(name).cloned()
        }
        fn flatpak_installed(&self, _: &str) -> bool {
            false
        }
        fn exists(&self, path: &str) -> bool {
            self.files.contains(path)
        }
        fn read_dir(&self, _: &str) -> Vec<String> {
            vec![]
        }
        fn home(&self) -> String {
            "/home/u".into()
        }
    }

    #[test]
    fn a_download_is_added_with_the_catalogs_profiles_once() {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path());
        let downloads = d.path().join("Applications");
        download::mark_as_build(&downloads.join("pcsx2"));
        let exe = downloads.join("pcsx2/PCSX2.AppImage").to_string_lossy().into_owned();
        let first = register(&paths, &Env::default(), "pcsx2", Found::Executable(exe.clone()), Os::Linux).unwrap();
        let e = first.emulator.unwrap();
        assert!(!first.already_added && first.note.is_none());
        assert_eq!((e.name.as_str(), e.executable.as_str(), e.launch_kind.as_str()), ("PCSX2", exe.as_str(), "native"));
        assert_eq!(e.profiles[0].definition_profile_id.as_deref(), Some("ps2"));
        let again = register(&paths, &Env::default(), "pcsx2", Found::Executable(exe), Os::Linux).unwrap();
        assert!(again.already_added);
        assert_eq!(again.emulator.unwrap().id, e.id);
        assert_eq!(store::list_user_emulators(&paths).unwrap().len(), 1);
        assert_eq!(managed_folder(&e.executable), Some(downloads.join("pcsx2")));
        assert_eq!(managed_folder("/usr/bin/pcsx2-qt"), None);
    }

    #[test]
    fn a_build_is_known_by_its_record_wherever_it_is() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("cemu");
        let at = |rest: &str| folder.join(rest).to_string_lossy().into_owned();
        // No record: a folder like any other.
        assert_eq!(managed_folder(&at("Cemu.AppImage")), None);
        download::mark_as_build(&folder);
        assert_eq!(managed_folder(&at("Cemu.AppImage")), Some(folder.clone()));
        assert_eq!(managed_folder(&at("app/Cemu_2.6/bin/Cemu")), Some(folder.clone()));
        // Something else the user keeps in the folder is not the build.
        assert_eq!(managed_folder(&at("mine/Cemu")), None);
        assert_eq!(managed_folder("Cemu.AppImage"), None);
    }

    #[test]
    fn an_update_that_moves_the_program_keeps_the_emulator() {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path());
        download::mark_as_build(&d.path().join("cemu"));
        let build = |version: &str| d.path().join("cemu/app").join(version).join("Cemu").to_string_lossy().into_owned();
        let (old, new) = (build("Cemu_2.6"), build("Cemu_2.7"));
        let first = register(&paths, &Env::default(), "cemu", Found::Executable(old.clone()), Os::Linux).unwrap().emulator.unwrap();
        // The update replaced the folder: only the new program is there.
        let env = Env { files: [new.clone()].into(), ..Default::default() };
        let updated = register(&paths, &env, "cemu", Found::Executable(new.clone()), Os::Linux).unwrap();
        assert!(updated.already_added);
        let all = store::list_user_emulators(&paths).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].id.as_str(), all[0].executable.as_str()), (first.id.as_str(), new.as_str()));
        // An old build that is still there is another emulator: a second one is added beside it.
        let env = Env { files: [new.clone(), old.clone()].into(), ..Default::default() };
        let other = register(&paths, &env, "cemu", Found::Executable(old), Os::Linux).unwrap();
        assert!(!other.already_added);
        assert_eq!(store::list_user_emulators(&paths).unwrap().len(), 2);
    }

    #[test]
    fn a_flatpak_keeps_its_own_id_and_is_not_added_twice() {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path());
        let a = register(&paths, &Env::default(), "dolphin", Found::Flatpak("org.DolphinEmu.dolphin-emu".into()), Os::Linux).unwrap();
        let e = a.emulator.unwrap();
        assert_eq!(
            (e.executable.as_str(), e.launch_kind.as_str(), e.flatpak_id.as_deref()),
            ("flatpak", "flatpak", Some("org.DolphinEmu.dolphin-emu"))
        );
        let b = register(&paths, &Env::default(), "dolphin", Found::Flatpak("org.DolphinEmu.dolphin-emu".into()), Os::Linux).unwrap();
        assert!(b.already_added);
        // Another id of the same emulator is another install.
        let c = register(&paths, &Env::default(), "dolphin", Found::Flatpak("org.other.Dolphin".into()), Os::Linux).unwrap();
        assert!(!c.already_added);
        assert_eq!(store::list_user_emulators(&paths).unwrap().len(), 2);
    }

    #[test]
    fn a_package_is_looked_for_and_retroarch_says_where_its_cores_come_from() {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path());
        let lost = register(&paths, &Env::default(), "pcsx2", Found::Search { winget: None }, Os::Linux).unwrap();
        assert!(lost.emulator.is_none() && lost.note.unwrap().contains("Detect emulators"));
        let mut env = Env::default();
        let bin = emulator_definition("retroarch").unwrap().binaries[0].clone();
        env.bins.insert(bin, "/usr/bin/retroarch".into());
        let ra = register(&paths, &env, "retroarch", Found::Search { winget: None }, Os::Linux).unwrap();
        assert_eq!(ra.emulator.as_ref().unwrap().executable, "/usr/bin/retroarch");
        assert!(!ra.emulator.unwrap().profiles.is_empty(), "registered even without cores");
        assert!(ra.note.unwrap().contains("Core Downloader"));
    }
}
