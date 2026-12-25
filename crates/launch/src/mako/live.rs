//! Changing MAKO's settings while a game runs (the in-game overlay).
//!
//! With `MAKO_ENV=1` MAKO reads its settings once. From a file (`MAKO_CONFIG`) it reads them again
//! whenever the file changes, so games start with one of their own in `<data>/tools/mako/live`:
//! Heronite writes it for the games it starts ([`prepare`]), and [`launcher_in`] for Steam's.

use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::Mutex;

use heronite_data::DataPaths;
use serde_json::{json, Value};
use toml::Value as Toml;

use super::{Mako, Quality};
use crate::plan::Command;

/// The name of the only profile of the file (`MAKO_PROFILE`).
const PROFILE: &str = "Heronite";
const SCRIPT: &str = include_str!("mako-launch.sh");

/// One change at a time: two would write the same temporary file.
static WRITE: Mutex<()> = Mutex::new(());

/// The `mako-launch` of ours Steam's launch options name, in the MAKO folder `dir`: MAKO's own with
/// the settings in a file.
pub fn launcher_in(dir: &Path) -> PathBuf {
    dir.join("bin/mako-launch")
}

/// Where the settings files of the running games are.
fn folder(dir: &Path) -> PathBuf {
    dir.join("live")
}

/// Puts [`launcher_in`] in place (again when it is an older one).
pub(super) fn write_launcher(dir: &Path) -> Result<(), String> {
    let file = launcher_in(dir);
    let runs = |f: &Path| std::fs::metadata(f).is_ok_and(|m| heronite_platform::fs::is_executable(f, &m));
    if runs(&file) && std::fs::read_to_string(&file).is_ok_and(|t| t == SCRIPT) {
        return Ok(());
    }
    let fail = |e: std::io::Error| format!("writing {}: {e}", file.display());
    // Made executable before it takes the name a game may be starting through.
    let new = file.with_extension("new");
    std::fs::create_dir_all(dir.join("bin")).map_err(fail)?;
    std::fs::write(&new, SCRIPT).map_err(fail)?;
    heronite_platform::fs::make_executable(&new).map_err(fail)?;
    std::fs::rename(&new, &file).map_err(fail)
}

/// Right before a game starts: moves MAKO's settings from the variables to a file. When that fails
/// the game keeps the variables, and its settings stay as they are until it ends.
pub(crate) fn prepare(cmd: &mut Command, paths: &DataPaths, app_name: &str) {
    if !cmd.env.contains_key("MAKO_ENV") {
        return;
    }
    let dir = super::dir(paths);
    let name: String = app_name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let file = folder(&dir).join(format!("{name}.toml"));
    let mut script = Process::new(launcher_in(&dir));
    script.arg("--heronite-config").arg(&file).envs(cmd.env.iter().filter(|(k, _)| k.starts_with("MAKO_")));
    match script.output() {
        Ok(out) if out.status.success() => {
            cmd.env.remove("MAKO_ENV");
            cmd.env.insert("MAKO_CONFIG".into(), file.to_string_lossy().into_owned());
            cmd.env.insert("MAKO_PROFILE".into(), PROFILE.into());
        }
        Ok(out) => log::warn!("MAKO settings file for {app_name}: {}", String::from_utf8_lossy(&out.stderr).trim()),
        Err(e) => log::warn!("MAKO settings file for {app_name}: {e}"),
    }
}

/// Whether `file` (a running game's `MAKO_CONFIG`) is one of ours, not the user's own.
pub fn is_ours(paths: &DataPaths, file: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let ours = real(&folder(&super::dir(paths)));
    ours.is_some() && file.parent().and_then(real) == ours && std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file())
}

fn load(file: &Path) -> Result<toml::Table, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    text.parse().map_err(|e| format!("{}: {e}", file.display()))
}

fn profile(conf: &mut toml::Table) -> Option<&mut toml::Table> {
    conf.get_mut("profile")?.as_array_mut()?.first_mut()?.as_table_mut()
}

/// The settings a running game has now. `enabled` is whether it generates frames; HDR is not in the
/// file (it is decided when the game starts).
pub fn read(file: &Path) -> Result<Mako, String> {
    let mut conf = load(file)?;
    let p = profile(&mut conf).ok_or_else(|| format!("{}: no profile", file.display()))?;
    let d = Mako::default();
    let flag = |key: &str, default: bool| p.get(key).and_then(Toml::as_bool).unwrap_or(default);
    let number = |key: &str, default: u32| p.get(key).and_then(Toml::as_integer).and_then(|n| u32::try_from(n).ok()).unwrap_or(default);
    let flow = p.get("flow_scale").and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)));
    Ok(Mako {
        enabled: flag("frame_generation_enabled", true),
        adaptive: flag("adaptive", d.adaptive),
        multiplier: number("multiplier", d.multiplier),
        target_fps: number("target_fps", d.target_fps),
        max_multiplier: number("adaptive_max_multiplier", d.max_multiplier),
        quality: Quality::parse(p.get("mako_fg_mode").and_then(Toml::as_str).unwrap_or("")),
        flow_scale: flow.map_or(d.flow_scale, |f| (f * 100.).round() as u32),
        hdr: false,
        overlay: flag("overlay", d.overlay),
    })
}

/// Gives the running game the settings `m` (not HDR): MAKO reads the file again within a moment.
/// What else is in the file stays.
pub fn write(file: &Path, m: &Mako) -> Result<(), String> {
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut conf = load(file)?;
    let p = profile(&mut conf).ok_or_else(|| format!("{}: no profile", file.display()))?;
    let mut set = |key: &str, v: Toml| {
        p.insert(key.to_string(), v);
    };
    set("frame_generation_enabled", Toml::Boolean(m.enabled));
    set("adaptive", Toml::Boolean(m.adaptive));
    set("multiplier", Toml::Integer(m.multiplier.into()));
    set("target_fps", Toml::Integer(m.target_fps.into()));
    set("adaptive_max_multiplier", Toml::Integer(m.max_multiplier.into()));
    set("mako_fg_mode", Toml::String(m.quality.id().into()));
    set("flow_scale", Toml::Float(f64::from(m.flow_scale) / 100.));
    set("overlay", Toml::Boolean(m.overlay));
    crate::tools::write_atomic(file, &conf.to_string())
}

/// The game's settings (`heroniteMako*`) that keep what [`read`] gives for its next start. Not
/// whether it generates frames: paused, MAKO would not start with the game again.
pub fn to_settings(m: &Mako) -> Vec<(String, Value)> {
    [
        (super::KEY_ADAPTIVE, json!(m.adaptive)),
        (super::KEY_MULTIPLIER, json!(m.multiplier)),
        (super::KEY_TARGET_FPS, json!(m.target_fps)),
        (super::KEY_MAX_MULTIPLIER, json!(m.max_multiplier)),
        (super::KEY_QUALITY, json!(m.quality.id())),
        (super::KEY_FLOW_SCALE, json!(m.flow_scale)),
        (super::KEY_OVERLAY, json!(m.overlay)),
    ]
    .map(|(k, v)| (k.to_string(), v))
    .into()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;

    fn setup() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("my data"));
        write_launcher(&super::super::dir(&paths)).unwrap();
        (dir, paths)
    }

    fn started(paths: &DataPaths, m: &Mako, extra: &[(&str, &str)]) -> Command {
        let mut env = super::super::env_for(m, paths);
        env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let mut cmd = Command { program: "x".into(), args: vec![], env, cwd: None };
        prepare(&mut cmd, paths, "game/1");
        cmd
    }

    #[test]
    fn a_game_starts_with_its_settings_in_a_file_the_overlay_changes() {
        let (_dir, paths) = setup();
        let m =
            Mako { enabled: true, adaptive: true, target_fps: 144, quality: Quality::ExtraPerformance, flow_scale: 65, ..Mako::default() };
        // A variable of the user's own is kept, and stays through a change.
        let cmd = started(&paths, &m, &[("MAKO_OVERLAY_POSITION", "top-right"), ("MAKO_NO_FP16", "1")]);
        assert!(!cmd.env.contains_key("MAKO_ENV"), "with it MAKO never reads the file");
        assert_eq!(cmd.env["MAKO_PROFILE"], "Heronite");
        let file = PathBuf::from(&cmd.env["MAKO_CONFIG"]);
        assert!(is_ours(&paths, &file));
        assert_eq!(read(&file).unwrap(), m);
        let now = Mako { enabled: false, adaptive: false, multiplier: 4, flow_scale: 100, overlay: true, ..m };
        write(&file, &now).unwrap();
        assert_eq!(read(&file).unwrap(), now);
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("overlay_position = \"top-right\"") && text.contains("allow_fp16 = false"), "{text}");
        assert!(text.contains("version = 2") && text.contains("name = \"Heronite\""), "{text}");
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1, "nothing left behind");
    }

    #[test]
    fn a_value_without_a_place_in_the_file_leaves_the_variables() {
        let (_dir, paths) = setup();
        for bad in [("MAKO_GPU", "it's"), ("MAKO_BASE_FPS_CAP", "60; rm")] {
            let cmd = started(&paths, &Mako::default(), &[bad]);
            assert_eq!(cmd.env["MAKO_ENV"], "1");
            assert!(!cmd.env.contains_key("MAKO_CONFIG"));
        }
        let mut none = Command { program: "x".into(), args: vec![], env: Default::default(), cwd: None };
        prepare(&mut none, &paths, "g");
        assert!(none.env.is_empty(), "a game without MAKO");
    }

    #[test]
    fn only_files_of_ours_are_changed() {
        let (dir, paths) = setup();
        let ours = super::super::dir(&paths).join("live");
        fs::create_dir_all(&ours).unwrap();
        let theirs = dir.path().join("conf.toml");
        fs::write(&theirs, "").unwrap();
        std::os::unix::fs::symlink(&theirs, ours.join("link.toml")).unwrap();
        assert!(!is_ours(&paths, &theirs) && !is_ours(&paths, &ours.join("link.toml")) && !is_ours(&paths, &ours.join("none.toml")));
    }

    #[test]
    fn steams_launch_options_start_makos_launcher_with_the_file() {
        let (_dir, paths) = setup();
        let dir = super::super::dir(&paths);
        let real = super::super::launcher(&paths);
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "#!/bin/sh\necho \"${MAKO_ENV-no}|$MAKO_CONFIG|$MAKO_PROFILE|$*\"\n").unwrap();
        heronite_platform::fs::make_executable(&real).unwrap();
        let run = |extra: &[(&str, &str)]| {
            let m = Mako { multiplier: 3, ..Mako::default() };
            let mut p = Process::new(launcher_in(&dir));
            p.args(["game", "a b"]).envs(super::super::env_for(&m, &paths)).env("SteamGameId", "620").envs(extra.iter().copied());
            String::from_utf8(p.output().unwrap().stdout).unwrap()
        };
        let file = dir.join("live/steam-620.toml");
        assert_eq!(run(&[]).trim(), format!("no|{}|Heronite|game a b", file.display()));
        assert_eq!(read(&file).unwrap(), Mako { enabled: true, multiplier: 3, ..Mako::default() });
        assert_eq!(run(&[("MAKO_GPU", "it's")]).trim(), "1|||game a b", "started as before");
    }
}
