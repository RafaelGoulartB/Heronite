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
        // Nix: the cores RetroArch was built with, in the same profile (`bin/retroarch`).
        install_dir.and_then(|d| d.strip_suffix("/bin")).map(|d| join(d, "lib/retroarch/cores")),
        // Flatpak RetroArch: the cores it ships (system or `--user` install) and
        // the ones its updater downloads, in the app's own config.
        Some("/var/lib/flatpak/app/org.libretro.RetroArch/current/active/files/lib/libretro".into()),
        Some(join(&home, ".local/share/flatpak/app/org.libretro.RetroArch/current/active/files/lib/libretro")),
        Some(join(&home, ".var/app/org.libretro.RetroArch/config/retroarch/cores")),
    ])
}

/// `findCorePath`.
pub fn find_core_path(env: &dyn DetectEnv, core: &str, install_dir: Option<&str>) -> Option<String> {
    find_any_core_path(env, &[core], install_dir)
}

/// The first of `cores` (by preference, not by folder) in a core folder: a
/// preferred core anywhere beats a stand-in next to RetroArch, so its saves
/// and states stay the ones in use.
pub fn find_any_core_path(env: &dyn DetectEnv, cores: &[impl AsRef<str>], install_dir: Option<&str>) -> Option<String> {
    if cores.is_empty() {
        return None;
    }
    let dirs = retroarch_core_dirs(env, install_dir);
    cores.iter().find_map(|core| {
        let file = core_file_name(core.as_ref());
        dirs.iter().map(|d| join(d, &file)).find(|full| env.exists(full))
    })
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
        let core_path = find_any_core_path(env, &p.cores, install_dir.as_deref());
        if !p.cores.is_empty() && core_path.is_none() {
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
        let cores = p.definition_profile_id.as_deref().and_then(|pid| def.profiles.iter().find(|d| d.id == pid)).map(|d| &d.cores);
        if let Some(cores) = cores.filter(|c| !c.is_empty()) {
            p.core_path = find_any_core_path(env, cores, install_dir.as_deref());
            any_core |= p.core_path.is_some();
        }
    }
    if any_core {
        profiles.retain(|p| {
            let has_core = p
                .definition_profile_id
                .as_deref()
                .and_then(|pid| def.profiles.iter().find(|d| d.id == pid))
                .is_some_and(|d| !d.cores.is_empty());
            !has_core || p.core_path.is_some()
        });
    }
    profiles
}

/// `(profile id, core)` for each catalog profile of `emulator` that has no
/// core and whose system has one installed.
pub fn missing_cores(env: &dyn DetectEnv, emulator: &UserEmulator) -> Vec<(String, String)> {
    // A Windows RetroArch under Wine cannot load the cores of this system.
    let Some(def) = emulator_definition(&emulator.definition_id).filter(|_| emulator.launch_kind != "wine") else {
        return vec![];
    };
    let install_dir = (emulator.launch_kind != "flatpak" && has_dir(&emulator.executable)).then(|| dirname(&emulator.executable));
    emulator
        .profiles
        .iter()
        .filter(|p| p.core_path.as_deref().is_none_or(|c| c.trim().is_empty()))
        .filter_map(|p| {
            let catalog = def.profiles.iter().find(|d| Some(d.id.as_str()) == p.definition_profile_id.as_deref())?;
            Some((p.id.clone(), find_any_core_path(env, &catalog.cores, install_dir.as_deref())?))
        })
        .collect()
}

/// Gives the profiles of emulator `id` without a core the one installed now
/// (a profile made before its core was, or by a Heronite that knew fewer
/// cores). Writes only when it finds one; returns how many it filled.
pub fn fill_missing_cores(paths: &DataPaths, env: &dyn DetectEnv, id: &str) -> Result<usize> {
    let Some(emulator) = store::get_user_emulator(paths, id)? else {
        return Ok(0);
    };
    let found = missing_cores(env, &emulator);
    if found.is_empty() {
        return Ok(0);
    }
    heronite_data::json_store::update::<heronite_launch::emulators::EmulatorsFile, _>(&paths.emulators(), |file| {
        let mut filled = 0;
        for p in file.emulators.iter_mut().filter(|e| e.id == id).flat_map(|e| e.profiles.iter_mut()) {
            if p.core_path.as_deref().is_none_or(|c| c.trim().is_empty()) {
                if let Some((_, core)) = found.iter().find(|(pid, _)| *pid == p.id) {
                    p.core_path = Some(core.clone());
                    filled += 1;
                }
            }
        }
        Ok(filled)
    })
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
        apply_detected(&mut file.emulators, &current, &detected, &|core| env.exists(core));
        Ok(())
    })?;
    store::list_user_emulators(paths)
}

/// The pure part of `addDetectedEmulators`. A known profile's core is
/// replaced by the detected one unless `core_exists` says it is still there
/// (one the user picked stays).
pub fn apply_detected(
    emulators: &mut Vec<UserEmulator>,
    snapshot: &[UserEmulator],
    detected: &[DetectedEmulator],
    core_exists: &dyn Fn(&str) -> bool,
) {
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
                        Some(fresh) => {
                            let kept = profile.core_path.as_deref().filter(|c| !c.trim().is_empty() && core_exists(c));
                            UserEmulatorProfile {
                                core_path: kept.map(str::to_string).or_else(|| fresh.core_path.clone()),
                                ..profile.clone()
                            }
                        }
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

    #[cfg(unix)]
    #[test]
    fn a_retroarch_from_nix_has_its_cores_in_its_profile() {
        let mut env = Fake::default();
        let core = "/run/current-system/sw/lib/retroarch/cores/snes9x_libretro.so";
        env.files.insert(core.into());
        let find = |dir: &str| find_core_path(&env, "snes9x_libretro", Some(dir));
        assert_eq!(find("/run/current-system/sw/bin").as_deref(), Some(core));
        assert_eq!(find("/run/current-system/sw/games"), None);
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

    /// The cores each profile of `profiles` got, as `(profile, core file)`.
    fn cores_of(profiles: &[DetectedEmulatorProfile]) -> Vec<(String, String)> {
        let file = |c: &str| c.rsplit(['/', '\\']).next().unwrap_or(c).to_string();
        profiles.iter().filter_map(|p| Some((p.id.clone(), file(p.core_path.as_deref()?)))).collect()
    }

    // Issue #667: melonDS DS, Beetle PSX and SwanStation next to RetroArch,
    // none of them the profile's preferred core.
    #[cfg(windows)]
    #[test]
    fn other_cores_of_a_system_stand_in_for_its_preferred_one() {
        let mut env = Fake::default();
        let exe = r"E:\Heronite\Emulation\RetroArch\retroarch.exe";
        for core in ["melondsds_libretro", "mednafen_psx_libretro", "swanstation_libretro", "snes9x_libretro"] {
            env.files.insert(format!(r"E:\Heronite\Emulation\RetroArch\cores\{core}.dll"));
        }
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        let expected =
            [pair("snes", "snes9x_libretro.dll"), pair("nds", "melondsds_libretro.dll"), pair("ps1", "swanstation_libretro.dll")];
        assert_eq!(cores_of(&existing_profiles(&env, "retroarch", exe, "native")), expected);
        let new: Vec<_> = profiles_for_definition(&env, "retroarch", exe, "native")
            .into_iter()
            .map(|p| (p.definition_profile_id.unwrap_or_default(), p.core_path.unwrap_or_default()))
            .collect();
        assert_eq!(
            new,
            [
                pair("snes", r"E:\Heronite\Emulation\RetroArch\cores\snes9x_libretro.dll"),
                pair("nds", r"E:\Heronite\Emulation\RetroArch\cores\melondsds_libretro.dll"),
                pair("ps1", r"E:\Heronite\Emulation\RetroArch\cores\swanstation_libretro.dll"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn other_cores_of_a_system_stand_in_for_its_preferred_one() {
        let mut env = Fake::default();
        let exe = "/emu/RetroArch/retroarch";
        for core in ["melondsds_libretro", "mednafen_psx_libretro", "swanstation_libretro", "snes9x_libretro", "parallel_n64_libretro"] {
            env.files.insert(format!("/emu/RetroArch/cores/{core}.so"));
        }
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            cores_of(&existing_profiles(&env, "retroarch", exe, "native")),
            [
                pair("snes", "snes9x_libretro.so"),
                pair("n64", "parallel_n64_libretro.so"),
                pair("nds", "melondsds_libretro.so"),
                pair("ps1", "swanstation_libretro.so"),
            ]
        );
        let new: Vec<_> = profiles_for_definition(&env, "retroarch", exe, "native")
            .into_iter()
            .map(|p| (p.definition_profile_id.unwrap_or_default(), p.core_path.unwrap_or_default()))
            .collect();
        assert_eq!(
            new,
            [
                pair("snes", "/emu/RetroArch/cores/snes9x_libretro.so"),
                pair("n64", "/emu/RetroArch/cores/parallel_n64_libretro.so"),
                pair("nds", "/emu/RetroArch/cores/melondsds_libretro.so"),
                pair("ps1", "/emu/RetroArch/cores/swanstation_libretro.so"),
            ]
        );
        // The preferred core wins wherever it is, so a profile that had it keeps it.
        env.files.insert("/home/u/.config/retroarch/cores/pcsx_rearmed_libretro.so".into());
        let ps1 = existing_profiles(&env, "retroarch", exe, "native").into_iter().find(|p| p.id == "ps1").unwrap();
        assert_eq!(ps1.core_path.as_deref(), Some("/home/u/.config/retroarch/cores/pcsx_rearmed_libretro.so"));
        assert_eq!(find_any_core_path(&env, &[] as &[&str], Some("/emu/RetroArch")), None);
    }

    // The profiles of issue #667, saved without their cores, get them at the next launch.
    #[cfg(unix)]
    #[test]
    fn a_launch_fills_the_cores_a_profile_is_missing() {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path());
        let profile = |id: &str, core: Option<&str>| UserEmulatorProfile {
            id: id.into(),
            definition_profile_id: Some(id.into()),
            arguments: "-L {CorePath} {ImagePath}".into(),
            core_path: core.map(Into::into),
            ..Default::default()
        };
        let ra = UserEmulator {
            id: "ra".into(),
            definition_id: "retroarch".into(),
            executable: "/emu/RetroArch/retroarch".into(),
            launch_kind: "native".into(),
            profiles: vec![
                profile("snes", Some("/mine/bsnes_libretro.so")),
                profile("nds", None),
                profile("ps1", Some("")),
                profile("gba", None),
                profile("mine", None),
            ],
            ..Default::default()
        };
        let file = heronite_launch::emulators::EmulatorsFile { emulators: vec![ra], ..Default::default() };
        heronite_data::json_store::write(&paths.emulators(), &file).unwrap();
        let mut env = Fake::default();
        for core in ["melondsds_libretro", "mednafen_psx_libretro", "snes9x_libretro"] {
            env.files.insert(format!("/emu/RetroArch/cores/{core}.so"));
        }
        assert_eq!(fill_missing_cores(&paths, &env, "other").unwrap(), 0);
        assert_eq!(fill_missing_cores(&paths, &env, "ra").unwrap(), 2);
        let saved = store::get_user_emulator(&paths, "ra").unwrap().unwrap();
        let cores: Vec<_> = saved.profiles.iter().map(|p| p.core_path.as_deref().unwrap_or("-")).collect();
        assert_eq!(
            cores,
            [
                "/mine/bsnes_libretro.so",
                "/emu/RetroArch/cores/melondsds_libretro.so",
                "/emu/RetroArch/cores/mednafen_psx_libretro.so",
                "-",
                "-"
            ]
        );
        assert_eq!(fill_missing_cores(&paths, &env, "ra").unwrap(), 0, "nothing left to fill");
        let under_wine = UserEmulator { launch_kind: "wine".into(), profiles: vec![profile("nds", None)], ..saved };
        assert!(missing_cores(&env, &under_wine).is_empty());
    }

    #[test]
    fn detecting_again_keeps_a_core_the_user_picked() {
        let profile = |id: &str, core: Option<&str>| UserEmulatorProfile {
            id: id.into(),
            definition_profile_id: Some(id.into()),
            core_path: core.map(Into::into),
            ..Default::default()
        };
        let known = UserEmulator {
            id: "ra".into(),
            definition_id: "retroarch".into(),
            name: "RetroArch".into(),
            executable: "/emu/retroarch".into(),
            launch_kind: "native".into(),
            profiles: vec![
                profile("ps1", Some("/mine/mednafen_psx_hw_libretro.so")),
                profile("nds", None),
                profile("snes", Some("/gone/snes9x_libretro.so")),
            ],
            ..Default::default()
        };
        let fresh = |id: &str, core: &str| DetectedEmulatorProfile {
            id: id.into(),
            name: id.into(),
            platform_name: id.into(),
            core_path: Some(core.into()),
            ..Default::default()
        };
        let detected = DetectedEmulator {
            definition_id: "retroarch".into(),
            name: "RetroArch".into(),
            executable: "/emu/retroarch".into(),
            launch_kind: "native".into(),
            flatpak_id: None,
            profiles: vec![
                fresh("ps1", "/emu/cores/swanstation_libretro.so"),
                fresh("nds", "/emu/cores/melondsds_libretro.so"),
                fresh("snes", "/emu/cores/snes9x_libretro.so"),
            ],
            already_added: true,
            source: "PATH".into(),
        };
        let mut emulators = vec![known.clone()];
        apply_detected(&mut emulators, &[known], &[detected], &|c| c.starts_with("/mine/") || c.starts_with("/emu/"));
        let cores: Vec<_> = emulators[0].profiles.iter().map(|p| p.core_path.as_deref().unwrap_or("")).collect();
        assert_eq!(cores, ["/mine/mednafen_psx_hw_libretro.so", "/emu/cores/melondsds_libretro.so", "/emu/cores/snes9x_libretro.so"]);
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
