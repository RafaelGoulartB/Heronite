//! Emulator detection (PATH, Flatpak, libretro cores): port of
//! `emulation/detect.ts` plus `addDetectedEmulators` of `emulation/index.ts`.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::Result;
use heronite_data::DataPaths;
use heronite_launch::emulators::{UserEmulator, UserEmulatorProfile};
use heronite_launch::probe::{Probe, SystemProbe};

use crate::catalog::{emulator_definition, emulator_definitions, EmulatorDefinition};
use crate::pathutil::{dirname, has_dir, join, join_all, unique};
use crate::store::{self, upsert_emulator_in};
use crate::types::{DetectedEmulator, DetectedEmulatorProfile, UpsertUserEmulatorArgs};

/// What detection needs from the machine (replaceable in tests).
pub trait DetectEnv {
    /// Absolute path of `name` on `$PATH`.
    fn which(&self, name: &str) -> Option<String>;
    /// `flatpak info <id>` succeeds.
    fn flatpak_installed(&self, id: &str) -> bool;
    fn exists(&self, path: &str) -> bool;
    /// File names in a directory (empty when unreadable).
    fn read_dir(&self, dir: &str) -> Vec<String>;
    fn home(&self) -> String;
    /// A variable of the environment, `None` when unset or empty
    /// (`ProgramFiles`, `LOCALAPPDATA`... on Windows).
    fn var(&self, _key: &str) -> Option<String> {
        None
    }
    /// Windows: the roots of the fixed and removable drives (`D:\`), none
    /// on other systems or when unknown.
    fn fixed_drives(&self) -> Vec<String> {
        vec![]
    }
}

/// The real machine (read-only; `flatpak info` is the only process it spawns).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemEnv;

impl DetectEnv for SystemEnv {
    fn which(&self, name: &str) -> Option<String> {
        let found = SystemProbe.which(name)?;
        Some(scoop_shim_target(&found).unwrap_or(found))
    }

    fn flatpak_installed(&self, id: &str) -> bool {
        if cfg!(windows) {
            return false;
        }
        let mut info = Command::new("flatpak");
        info.args(["info", id]);
        // Inside Heronite's own Flatpak the host knows its Flatpaks.
        let Ok(mut child) = heronite_platform::flatpak::host(info).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn read_dir(&self, dir: &str) -> Vec<String> {
        std::fs::read_dir(dir)
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default()
    }

    fn home(&self) -> String {
        SystemProbe.home()
    }

    fn var(&self, key: &str) -> Option<String> {
        std::env::var(key).ok().filter(|v| !v.is_empty())
    }

    fn fixed_drives(&self) -> Vec<String> {
        heronite_platform::fs::fixed_drives().iter().map(|d| d.to_string_lossy().into_owned()).collect()
    }
}

/// The program a Scoop shim (`scoop\shims\<name>.exe`) starts: the `path`
/// line of the `<name>.shim` next to it.
pub(crate) fn scoop_shim_target(exe: &str) -> Option<String> {
    let shim = Path::new(exe).with_extension("shim");
    let text = std::fs::read_to_string(shim).ok()?;
    let line = text.lines().find_map(|l| l.trim().strip_prefix("path"))?;
    let target = line.trim_start().strip_prefix('=')?.trim().trim_matches('"');
    Path::new(target).is_file().then(|| target.to_string())
}

/// Where Scoop keeps its apps: the user's (`%SCOOP%`, else `~\scoop`) and
/// the global one (`%SCOOP_GLOBAL%`, else `%ProgramData%\scoop`).
pub(crate) fn scoop_apps(env: &dyn DetectEnv) -> Vec<String> {
    let user = env.var("SCOOP").unwrap_or_else(|| join(&env.home(), "scoop"));
    let global = env.var("SCOOP_GLOBAL").or_else(|| env.var("ProgramData").map(|d| join(&d, "scoop")));
    unique([Some(join(&user, "apps")), global.map(|g| join(&g, "apps"))])
}

/// The system drive's root (`C:\`).
pub(crate) fn system_drive(env: &dyn DetectEnv) -> String {
    format!("{}\\", env.var("SystemDrive").unwrap_or_else(|| "C:".into()))
}

/// Windows: the drives to look for emulators and ROMs on: the system drive
/// first, then the other fixed and removable drives, each once.
pub(crate) fn drives(env: &dyn DetectEnv) -> Vec<String> {
    let mut all = vec![system_drive(env)];
    for drive in env.fixed_drives() {
        if !all.iter().any(|d| d.eq_ignore_ascii_case(&drive)) && env.exists(&drive) {
            all.push(drive);
        }
    }
    all
}

fn core_file_name(core: &str) -> String {
    let (ext, other) = if cfg!(windows) { (".dll", ".so") } else { (".so", ".dll") };
    if core.ends_with(ext) {
        return core.to_string();
    }
    format!("{}{ext}", core.strip_suffix(other).filter(|_| cfg!(windows)).unwrap_or(core))
}

/// `retroArchCoreDirs`.
pub fn retroarch_core_dirs(env: &dyn DetectEnv, install_dir: Option<&str>) -> Vec<String> {
    let home = env.home();
    if cfg!(windows) {
        // RetroArch keeps its cores next to it; the installer's folder and
        // Scoop's when the executable is elsewhere (a shortcut, `$PATH`).
        let mut dirs = vec![install_dir.map(|d| join(d, "cores"))];
        dirs.extend(drives(env).iter().map(|drive| Some(join_all(drive, &["RetroArch-Win64", "cores"]))));
        dirs.extend(scoop_apps(env).iter().map(|apps| Some(join_all(apps, &["retroarch", "current", "cores"]))));
        dirs.push(env.var("APPDATA").map(|d| join_all(&d, &["RetroArch", "cores"])));
        return unique(dirs);
    }
    unique([
        install_dir.map(|d| join(d, "cores")),
        Some(join(&home, ".config/retroarch/cores")),
        Some(join(&home, ".local/share/flatpak/exports/share/libretro/cores")),
        Some("/usr/lib/libretro".into()),
        Some("/usr/lib64/libretro".into()),
        Some("/usr/lib/x86_64-linux-gnu/libretro".into()),
        Some("/usr/share/libretro/cores".into()),
        // Flatpak RetroArch: the cores it ships (system or `--user` install) and
        // the ones its updater downloads, in the app's own config.
        Some("/var/lib/flatpak/app/org.libretro.RetroArch/current/active/files/lib/libretro".into()),
        Some(join(&home, ".local/share/flatpak/app/org.libretro.RetroArch/current/active/files/lib/libretro")),
        Some(join(&home, ".var/app/org.libretro.RetroArch/config/retroarch/cores")),
    ])
}

/// `findCorePath`.
pub fn find_core_path(env: &dyn DetectEnv, core: &str, install_dir: Option<&str>) -> Option<String> {
    let file = core_file_name(core);
    retroarch_core_dirs(env, install_dir).into_iter().map(|d| join(&d, &file)).find(|full| env.exists(full))
}

/// `existingProfiles` / `attachDetectedCores`: the catalog profiles usable
/// with this install (core-based ones only when the core file exists).
pub fn existing_profiles(env: &dyn DetectEnv, definition_id: &str, executable: &str, launch_kind: &str) -> Vec<DetectedEmulatorProfile> {
    let Some(def) = emulator_definition(definition_id) else {
        return vec![];
    };
    let install_dir = (launch_kind != "flatpak").then(|| dirname(executable));
    let mut out = Vec::new();
    for p in &def.profiles {
        let core_path = p.core.as_deref().and_then(|c| find_core_path(env, c, install_dir.as_deref()));
        if p.core.is_some() && core_path.is_none() {
            continue;
        }
        out.push(DetectedEmulatorProfile {
            id: p.id.clone(),
            name: p.name.clone(),
            platform_name: p.platform_name.clone(),
            core_path,
            ..Default::default()
        });
    }
    out
}

/// The profiles a new emulator of `definition_id` starts with: the catalog's,
/// with RetroArch cores resolved next to `executable`.
pub fn profiles_for_definition(env: &dyn DetectEnv, definition_id: &str, executable: &str, launch_kind: &str) -> Vec<UserEmulatorProfile> {
    let mut profiles = store::default_profiles(definition_id, None);
    let Some(def) = emulator_definition(definition_id) else {
        return profiles;
    };
    let install_dir = (launch_kind != "flatpak" && has_dir(executable)).then(|| dirname(executable));
    let mut any_core = false;
    for p in &mut profiles {
        let core =
            p.definition_profile_id.as_deref().and_then(|pid| def.profiles.iter().find(|d| d.id == pid)).and_then(|d| d.core.as_deref());
        if let Some(core) = core {
            p.core_path = find_core_path(env, core, install_dir.as_deref());
            any_core |= p.core_path.is_some();
        }
    }
    if any_core {
        profiles.retain(|p| {
            let has_core = p
                .definition_profile_id
                .as_deref()
                .and_then(|pid| def.profiles.iter().find(|d| d.id == pid))
                .is_some_and(|d| d.core.is_some());
            !has_core || p.core_path.is_some()
        });
    }
    profiles
}

pub(crate) fn windows_install(env: &dyn DetectEnv, def: &EmulatorDefinition) -> Option<(String, String)> {
    let installs = windows_install_bases(env).into_iter().map(|(base, label)| (base, None, label));
    let scoop = scoop_apps(env).into_iter().map(|apps| (apps, Some("current"), "Scoop".to_string()));
    for (base, sub, label) in installs.chain(scoop) {
        for folder in &def.install_folders {
            // Scoop names its apps in lower case.
            let folder = if sub.is_some() { folder.to_lowercase() } else { folder.clone() };
            for bin in &def.binaries {
                let path = join_all(&base, &[&folder, sub.unwrap_or(""), bin]);
                if env.exists(&path) {
                    return Some((path, label));
                }
            }
        }
    }
    None
}

/// Windows: a program winget installed: its links (`%LOCALAPPDATA%\Microsoft\WinGet\Links`, and
/// `%ProgramFiles%\WinGet\Links` for every user), then the folders of the package `package_id`
/// (`...\WinGet\Packages\<Id>_<source>`), a few levels down, for one of `binaries`.
pub(crate) fn winget_install(env: &dyn DetectEnv, binaries: &[String], package_id: Option<&str>) -> Option<String> {
    let local = env.var("LOCALAPPDATA").map(|l| join_all(&l, &["Microsoft", "WinGet"]));
    let machine = env.var("ProgramFiles").map(|p| join(&p, "WinGet"));
    let roots: Vec<String> = [local, machine].into_iter().flatten().collect();
    for root in &roots {
        let links = join(root, "Links");
        if let Some(found) = binaries.iter().map(|b| join(&links, b)).find(|p| env.exists(p)) {
            return Some(found);
        }
    }
    let prefix = format!("{}_", package_id?.to_ascii_lowercase());
    for root in &roots {
        let packages = join(root, "Packages");
        let mut names = env.read_dir(&packages);
        names.sort();
        for name in names.iter().filter(|n| n.to_ascii_lowercase().starts_with(&prefix)) {
            if let Some(found) = find_below(env, &join(&packages, name), binaries, 3) {
                return Some(found);
            }
        }
    }
    None
}

/// One of `binaries` in `dir` or up to `depth` folders below it (letter case aside), the
/// shallowest first.
fn find_below(env: &dyn DetectEnv, dir: &str, binaries: &[String], depth: usize) -> Option<String> {
    let mut names = env.read_dir(dir);
    names.sort();
    for bin in binaries {
        if let Some(name) = names.iter().find(|n| n.eq_ignore_ascii_case(bin)) {
            return Some(join(dir, name));
        }
    }
    if depth == 0 {
        return None;
    }
    names.iter().find_map(|n| find_below(env, &join(dir, n), binaries, depth - 1))
}

/// Windows: where programs are installed, with the name shown for it:
/// Program Files, Program Files (x86), `%LOCALAPPDATA%\Programs`,
/// `%LOCALAPPDATA%`, `%APPDATA%` and the root of each drive ([`drives`]).
pub(crate) fn windows_install_bases(env: &dyn DetectEnv) -> Vec<(String, String)> {
    let local = env.var("LOCALAPPDATA");
    let mut bases = vec![
        (env.var("ProgramFiles"), "Program Files".to_string()),
        (env.var("ProgramFiles(x86)"), "Program Files (x86)".to_string()),
        (local.as_deref().map(|d| join(d, "Programs")), r"AppData\Local\Programs".to_string()),
        (local, r"AppData\Local".to_string()),
        (env.var("APPDATA"), r"AppData\Roaming".to_string()),
    ];
    bases.extend(drives(env).into_iter().map(|drive| (Some(drive.clone()), drive)));
    bases.into_iter().filter_map(|(base, label)| base.map(|b| (b, label))).collect()
}

/// `detectEmulators`: `$PATH`, then Flatpak on Linux, the usual install
/// folders on Windows.
pub fn detect_emulators(env: &dyn DetectEnv, existing: &[UserEmulator]) -> Vec<DetectedEmulator> {
    let mut found = Vec::new();
    for def in emulator_definitions() {
        if def.id == "custom" {
            continue;
        }
        if let Some(d) = detect_one(env, def, existing) {
            found.push(d);
        }
    }
    found
}

fn detect_one(env: &dyn DetectEnv, def: &EmulatorDefinition, existing: &[UserEmulator]) -> Option<DetectedEmulator> {
    let mut executable: Option<String> = def.binaries.iter().find_map(|b| env.which(b));
    let mut source = "PATH".to_string();
    let mut launch_kind = "native";
    let mut flatpak_id: Option<String> = None;
    if executable.is_none() && cfg!(windows) {
        if let Some((path, found_in)) = windows_install(env, def) {
            executable = Some(path);
            source = found_in;
        } else if let Some(path) = winget_install(env, &def.binaries, crate::install::sources::sources(&def.id).and_then(|s| s.winget)) {
            executable = Some(path);
            source = "winget".into();
        }
    }
    if executable.is_none() && !cfg!(windows) {
        if let Some(id) = def.flatpak_id.as_deref() {
            if env.flatpak_installed(id) {
                executable = Some("flatpak".into());
                launch_kind = "flatpak";
                flatpak_id = Some(id.to_string());
            }
        }
    }
    let executable = executable?;
    let profiles = existing_profiles(env, &def.id, &executable, launch_kind);
    if profiles.is_empty() {
        return None;
    }
    let already_added = existing.iter().any(|e| {
        e.definition_id == def.id
            && e.executable == executable
            && e.flatpak_id.clone().unwrap_or_default() == flatpak_id.clone().unwrap_or_default()
    });
    Some(DetectedEmulator {
        definition_id: def.id.clone(),
        name: def.name.clone(),
        executable,
        launch_kind: launch_kind.into(),
        flatpak_id,
        profiles,
        already_added,
        source: if launch_kind == "flatpak" { "Flatpak".into() } else { source },
    })
}

/// `addDetectedEmulators`: registers every detected emulator that is not
/// yet known (and refreshes the core paths of known ones).
pub fn add_detected_emulators(paths: &DataPaths, env: &dyn DetectEnv) -> Result<Vec<UserEmulator>> {
    let current = store::list_user_emulators(paths)?;
    let detected = detect_emulators(env, &current);
    heronite_data::json_store::update::<heronite_launch::emulators::EmulatorsFile, _>(&paths.emulators(), |file| {
        apply_detected(&mut file.emulators, &current, &detected);
        Ok(())
    })?;
    store::list_user_emulators(paths)
}

/// The pure part of `addDetectedEmulators`.
pub fn apply_detected(emulators: &mut Vec<UserEmulator>, snapshot: &[UserEmulator], detected: &[DetectedEmulator]) {
    for item in detected {
        let existing = snapshot.iter().find(|e| {
            e.definition_id == item.definition_id
                && e.executable == item.executable
                && e.flatpak_id.clone().unwrap_or_default() == item.flatpak_id.clone().unwrap_or_default()
        });
        let def = emulator_definition(&item.definition_id);
        let incoming: Vec<UserEmulatorProfile> = item
            .profiles
            .iter()
            .map(|p| {
                let cat = def.and_then(|d| d.profiles.iter().find(|c| c.id == p.id));
                UserEmulatorProfile {
                    id: p.id.clone(),
                    definition_profile_id: Some(p.id.clone()),
                    name: p.name.clone(),
                    platform_id: p.platform_id.clone().or_else(|| cat.map(|c| c.platform_id.clone())),
                    platform_name: Some(p.platform_name.clone()),
                    arguments: p.arguments.clone().or_else(|| cat.map(|c| c.arguments.clone())).unwrap_or_else(|| "{ImagePath}".into()),
                    extensions: p.extensions.clone().or_else(|| cat.map(|c| c.extensions.clone())).unwrap_or_default(),
                    core_path: p.core_path.clone(),
                    folder_indicator: cat.and_then(|c| c.folder_indicator.clone()),
                    rom_glob: cat.and_then(|c| c.rom_glob.clone()),
                    playlist_extensions: cat.and_then(|c| c.playlist_extensions.clone()),
                    working_dir: cat.and_then(|c| c.working_dir.clone()),
                    extra: Default::default(),
                }
            })
            .collect();
        let profiles = match existing {
            Some(ex) => {
                let mut merged: Vec<UserEmulatorProfile> = ex
                    .profiles
                    .iter()
                    .map(|profile| match incoming.iter().find(|i| i.definition_profile_id == profile.definition_profile_id) {
                        Some(fresh) => UserEmulatorProfile { core_path: fresh.core_path.clone(), ..profile.clone() },
                        None => profile.clone(),
                    })
                    .collect();
                merged.extend(
                    incoming.iter().filter(|i| !ex.profiles.iter().any(|p| p.definition_profile_id == i.definition_profile_id)).cloned(),
                );
                merged
            }
            None => incoming,
        };
        upsert_emulator_in(
            emulators,
            UpsertUserEmulatorArgs {
                id: existing.map(|e| e.id.clone()),
                definition_id: item.definition_id.clone(),
                name: existing.map(|e| e.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| item.name.clone()),
                executable: item.executable.clone(),
                install_dir: None,
                launch_kind: item.launch_kind.clone(),
                flatpak_id: item.flatpak_id.clone(),
                playnite_id: None,
                profiles: Some(profiles),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct Fake {
        bins: HashMap<String, String>,
        flatpaks: HashSet<String>,
        files: HashSet<String>,
        dirs: HashMap<String, Vec<String>>,
        vars: HashMap<String, String>,
        fixed: Vec<String>,
    }

    impl DetectEnv for Fake {
        fn which(&self, name: &str) -> Option<String> {
            self.bins.get(name).cloned()
        }
        fn flatpak_installed(&self, id: &str) -> bool {
            self.flatpaks.contains(id)
        }
        fn exists(&self, path: &str) -> bool {
            self.files.contains(path) || self.dirs.contains_key(path)
        }
        fn read_dir(&self, dir: &str) -> Vec<String> {
            self.dirs.get(dir).cloned().unwrap_or_default()
        }
        fn home(&self) -> String {
            "/home/u".into()
        }
        fn var(&self, key: &str) -> Option<String> {
            self.vars.get(key).cloned()
        }
        fn fixed_drives(&self) -> Vec<String> {
            self.fixed.clone()
        }
    }

    #[cfg(unix)]
    #[test]
    fn detects_path_flatpak_and_cores() {
        let mut env = Fake::default();
        env.bins.insert("pcsx2-qt".into(), "/usr/bin/pcsx2-qt".into());
        env.flatpaks.insert("org.libretro.RetroArch".into());
        env.flatpaks.insert("org.DolphinEmu.dolphin-emu".into());
        env.files.insert("/var/lib/flatpak/app/org.libretro.RetroArch/current/active/files/lib/libretro/snes9x_libretro.so".into());
        env.files.insert("/usr/lib/libretro/pcsx_rearmed_libretro.so".into());
        let existing = vec![UserEmulator { definition_id: "pcsx2".into(), executable: "/usr/bin/pcsx2-qt".into(), ..Default::default() }];
        let found = detect_emulators(&env, &existing);
        let ids: Vec<_> = found.iter().map(|d| d.definition_id.as_str()).collect();
        assert_eq!(ids, ["dolphin", "pcsx2", "retroarch"]);
        let pcsx2 = &found[1];
        assert!(pcsx2.already_added);
        assert_eq!(pcsx2.launch_kind, "native");
        let dolphin = &found[0];
        assert_eq!(dolphin.executable, "flatpak");
        assert_eq!(dolphin.flatpak_id.as_deref(), Some("org.DolphinEmu.dolphin-emu"));
        assert!(!dolphin.already_added);
        let ra = &found[2];
        let profile_ids: Vec<_> = ra.profiles.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(profile_ids, ["snes", "ps1"]);
        assert_eq!(
            ra.profiles[0].core_path.as_deref(),
            Some("/var/lib/flatpak/app/org.libretro.RetroArch/current/active/files/lib/libretro/snes9x_libretro.so")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_installs_and_cores_are_found_on_every_drive() {
        let mut env = Fake { fixed: [r"C:\", r"D:\", r"E:\"].map(String::from).to_vec(), ..Default::default() };
        for root in [r"C:\", r"D:\"] {
            env.dirs.insert(root.into(), vec![]);
        }
        env.files.insert(r"D:\PCSX2\pcsx2-qt.exe".into());
        env.files.insert(r"C:\DuckStation\duckstation-qt.exe".into());
        env.files.insert(r"D:\DuckStation\duckstation-qt.exe".into());
        env.files.insert(r"E:\Cemu\Cemu.exe".into());
        env.files.insert(r"D:\RetroArch-Win64\retroarch.exe".into());
        env.files.insert(r"D:\RetroArch-Win64\cores\snes9x_libretro.dll".into());
        let found: Vec<(String, String)> = detect_emulators(&env, &[]).into_iter().map(|d| (d.executable, d.source)).collect();
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            found,
            [
                pair(r"D:\PCSX2\pcsx2-qt.exe", r"D:\"),
                pair(r"C:\DuckStation\duckstation-qt.exe", r"C:\"),
                pair(r"D:\RetroArch-Win64\retroarch.exe", r"D:\"),
            ]
        );
        assert_eq!(retroarch_core_dirs(&env, None)[..2], [r"C:\RetroArch-Win64\cores", r"D:\RetroArch-Win64\cores"]);
        assert_eq!(find_core_path(&env, "snes9x_libretro", None).as_deref(), Some(r"D:\RetroArch-Win64\cores\snes9x_libretro.dll"));
    }

    #[test]
    fn winget_links_and_package_folders() {
        let mut env = Fake::default();
        let local = r"C:\Users\u\AppData\Local";
        env.vars.insert("LOCALAPPDATA".into(), local.into());
        let winget = join_all(local, &["Microsoft", "WinGet"]);
        let bins = ["pcsx2-qt.exe".to_string()];
        assert_eq!(winget_install(&env, &bins, Some("PCSX2Team.PCSX2")), None);
        let packages = join(&winget, "Packages");
        let package = join(&packages, "PCSX2Team.PCSX2_Microsoft.Winget.Source_8wekyb3d8bbwe");
        env.dirs.insert(packages.clone(), vec!["Other_x".into(), "PCSX2Team.PCSX2_Microsoft.Winget.Source_8wekyb3d8bbwe".into()]);
        env.dirs.insert(package.clone(), vec!["PCSX2 2.4".into()]);
        env.dirs.insert(join(&package, "PCSX2 2.4"), vec!["PCSX2-QT.EXE".into(), "resources".into()]);
        assert_eq!(winget_install(&env, &bins, Some("pcsx2team.pcsx2")), Some(join_all(&package, &["PCSX2 2.4", "PCSX2-QT.EXE"])));
        assert_eq!(winget_install(&env, &bins, None), None);
        let link = join_all(&winget, &["Links", "pcsx2-qt.exe"]);
        env.files.insert(link.clone());
        assert_eq!(winget_install(&env, &bins, None), Some(link));
    }

    #[cfg(windows)]
    #[test]
    fn a_scoop_shim_leads_to_its_program() {
        let d = tempfile::tempdir().unwrap();
        let program = d.path().join(r"apps\pcsx2\current\pcsx2-qt.exe");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "x").unwrap();
        let shims = d.path().join("shims");
        std::fs::create_dir_all(&shims).unwrap();
        std::fs::write(shims.join("pcsx2-qt.exe"), "x").unwrap();
        std::fs::write(shims.join("pcsx2-qt.shim"), format!("path = \"{}\"\r\n", program.display())).unwrap();
        let shim = shims.join("pcsx2-qt.exe").to_string_lossy().into_owned();
        assert_eq!(scoop_shim_target(&shim).as_deref(), program.to_str());
        assert_eq!(scoop_shim_target(program.to_str().unwrap()), None);
        std::fs::remove_file(&program).unwrap();
        assert_eq!(scoop_shim_target(&shim), None);
    }
}
