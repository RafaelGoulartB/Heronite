//! Where RetroArch on Windows keeps its config: beside each registered or
//! PATH executable, then `%APPDATA%` (its documented search order), or what a
//! profile's `-c` names.

use std::path::{Path, PathBuf};

use heronite_launch::emulators::{expand_argv, resolve_profile_template, EmulatorsFile, LaunchVars};
use heronite_launch::probe::Probe;

use super::{same_file, ConfigPaths};
use crate::emulators::Emulator;

impl ConfigPaths {
    pub(super) fn windows(registered: &EmulatorsFile, probe: &dyn Probe) -> Self {
        let appdata = probe.env_var("APPDATA").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join("retroarch.cfg"));
        let mut configs = Vec::new();
        let mut programs: Vec<PathBuf> = Vec::new();
        let mut skipped = Vec::new();
        let known = |programs: &[PathBuf], program: &Path| programs.iter().any(|p| same_file(p) == same_file(program));
        for emulator in &registered.emulators {
            let program = PathBuf::from(&emulator.executable);
            let named = program.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("retroarch.exe"));
            if emulator.launch_kind == "flatpak" || (emulator.definition_id != "retroarch" && !named) {
                continue;
            }
            if !program.is_absolute() || !probe.exists(&emulator.executable) {
                continue;
            }
            // A root (`C:\`) exists but is no program.
            let Some(directory) = program.parent() else { continue };
            // The launcher's rule (`heronite_launch::plan::emulator`), so a
            // relative `-c` is the file RetroArch opens when a game starts.
            let emulator_dir = PathBuf::from(emulator.folder());
            let vars = LaunchVars {
                emulator_dir: Some(emulator_dir.to_string_lossy().into_owned()),
                install_dir: Some(emulator_dir.to_string_lossy().into_owned()),
                ..Default::default()
            };
            // "Open" on the Emulators page starts it without arguments, so
            // the default config is used whatever the profiles pass.
            configs.extend(default_config(directory, appdata.as_deref(), probe));
            for profile in &emulator.profiles {
                let template = resolve_profile_template(emulator, profile);
                let args = expand_argv(&template.arguments, &vars);
                let Some(value) = config_arg(&args) else { continue };
                let working_directory = (!template.in_rom_dir()).then_some(emulator_dir.as_path());
                match value.map_err(str::to_string).and_then(|value| config_override(value, working_directory)) {
                    Ok(path) => configs.push(path),
                    Err(why) => {
                        let name = if profile.name.is_empty() { &profile.id } else { &profile.name };
                        skipped.push((Emulator::RetroArch, format!("{} (profile {name}): {why}", program.display())));
                    }
                }
            }
            if !known(&programs, &program) {
                programs.push(program);
            }
        }
        // `which` tries `retroarch.exe` too on Windows.
        if let Some(program) = probe.which("retroarch").map(PathBuf::from) {
            if let Some(program) = path_program(program, probe).filter(|p| !known(&programs, p)) {
                if let Some(directory) = program.parent() {
                    configs.extend(default_config(directory, appdata.as_deref(), probe));
                    programs.push(program);
                }
            }
        }
        if programs.is_empty() {
            configs.extend(appdata);
        }
        Self { paths: vec![(Emulator::RetroArch, configs)], retroarch_programs: programs, skipped }
    }
}

fn config_arg(argv: &[String]) -> Option<Result<&str, &'static str>> {
    let mut value = None;
    let mut args = argv.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        } else if arg == "-c" || arg == "--config" {
            value = Some(args.next().map(String::as_str).ok_or("RetroArch's config option has no path"));
        } else if let Some(path) = arg.strip_prefix("--config=") {
            value = Some(Ok(path));
        } else if let Some(path) = arg.strip_prefix("-c").filter(|p| !p.is_empty()) {
            value = Some(Ok(path));
        }
    }
    value
}

fn path_program(hit: PathBuf, probe: &dyn Probe) -> Option<PathBuf> {
    let absolute = |p: PathBuf| (p.is_absolute() && probe.exists(&p.to_string_lossy())).then_some(p);
    let hit = absolute(hit)?;
    let dir = hit.parent()?;
    let named = |p: &Path, name: &str| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name));
    if named(dir, "shims") {
        let shim = hit.with_extension("shim");
        let listed = probe
            .read_head(&shim.to_string_lossy(), 64 * 1024)
            .and_then(|b| heronite_platform::scoop::shim_target(&String::from_utf8_lossy(&b)));
        let current = || Some(dir.parent()?.join("apps").join(hit.file_stem()?).join("current").join(hit.file_name()?));
        return listed.and_then(absolute).or_else(|| current().and_then(absolute));
    }
    let chocolatey_root = probe.env_var("ChocolateyInstall").map(|root| Path::new(&root).join("bin"));
    let chocolatey = chocolatey_root.is_some_and(|bin| same_file(&bin) == same_file(dir))
        || (named(dir, "bin") && dir.parent().is_some_and(|root| named(root, "chocolatey")));
    (!chocolatey).then_some(hit)
}

fn default_config(directory: &Path, appdata: Option<&Path>, probe: &dyn Probe) -> Option<PathBuf> {
    let local = directory.join("retroarch.cfg");
    if probe.exists(&local.to_string_lossy()) {
        Some(local)
    } else {
        appdata.map(Path::to_path_buf)
    }
}

fn config_override(value: &str, working_dir: Option<&Path>) -> Result<PathBuf, String> {
    if value.is_empty() || value.contains(['{', '}']) {
        return Err("RetroArch's config path must be a fixed path, not a game-dependent template".into());
    }
    let path = Path::new(value);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(working_dir) = working_dir.filter(|p| p.is_absolute()) {
        working_dir.join(path)
    } else {
        return Err("RetroArch's relative config path needs a fixed absolute working folder; use an absolute config path".into());
    };
    // On Windows a drive without a root (`C:x.cfg`, as typed) replaces the working
    // folder in `join` and is relative to that drive's current folder: the
    // result must have both a drive and a root, which `is_absolute` checks.
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(format!("RetroArch's config path {value} is relative to a drive's current folder; use the full path (C:\\…)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_launch::emulators::{UserEmulator, UserEmulatorProfile};
    use heronite_launch::probe::FakeProbe;
    use std::fs;

    fn emulator(program: &Path, arguments: &str) -> UserEmulator {
        UserEmulator {
            id: program.to_string_lossy().into_owned(),
            definition_id: "retroarch".into(),
            executable: program.to_string_lossy().into_owned(),
            launch_kind: "native".into(),
            profiles: if arguments.is_empty() {
                Vec::new()
            } else {
                vec![UserEmulatorProfile { id: "profile".into(), arguments: arguments.into(), ..Default::default() }]
            },
            ..Default::default()
        }
    }

    fn put(probe: &mut FakeProbe, path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        probe.paths.insert(path.to_string_lossy().into_owned());
    }

    #[test]
    fn installed_and_portable_copies_choose_local_config_before_appdata() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let appdata = home.join("Roaming");
        let mut probe = FakeProbe::new(home.to_str().unwrap()).with_env("APPDATA", appdata.to_str().unwrap());
        let installed = home.join("Program Files/RetroArch/retroarch.exe");
        let portable = home.join("Portable \u{e9}/retroarch.exe");
        let shared = appdata.join("retroarch.cfg");
        let local = portable.with_file_name("retroarch.cfg");
        for path in [&installed, &portable, &shared, &local] {
            put(&mut probe, path, "");
        }
        let registered = EmulatorsFile { emulators: vec![emulator(&portable, ""), emulator(&installed, "")], ..Default::default() };
        let configs = ConfigPaths::windows(&registered, &probe);
        assert_eq!(configs.candidates(Emulator::RetroArch), [local, shared]);
        assert_eq!(configs.retroarch_programs, [portable, installed]);
        assert!(configs.candidates(Emulator::DuckStation).is_empty());
    }
}
