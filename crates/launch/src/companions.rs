//! "Programs alongside the game" (`heroniteCompanions`, a Heronite key of the game's settings):
//! programs started a while after the game and closed with it, such as trainers and mod tools.

use std::time::Duration;

use heronite_data::models::GameInfo;
use serde_json::{json, Value};

use crate::emulators::node_dirname;
use crate::native::{detect_executable_kind, ExecutableKind};
use crate::plan::{Command, CompanionPlan, LaunchPlan, PlanContext, WineRuntime};
use crate::probe::Probe;
use crate::scripts::game_env;
use crate::settings::GameSettings;
use crate::wine_tools::{alongside_command, UMU_NSENTER};

pub const KEY: &str = "heroniteCompanions";
/// Longest wait before a program starts, in seconds.
pub const MAX_DELAY_SECS: u32 = 600;

/// One program of the setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Companion {
    pub path: String,
    /// Seconds after the game started, `0..=MAX_DELAY_SECS`.
    pub delay_secs: u32,
    /// Off: kept in the list, with its delay, but not started with the game (`"enabled": false`; a
    /// program without the key is on).
    pub enabled: bool,
}

/// The programs of the setting (`[{"path": "...", "delay": 10}]`), in order, those turned off
/// included; entries without a path are skipped.
pub fn parse(v: Option<&Value>) -> Vec<Companion> {
    let Some(Value::Array(list)) = v else { return Vec::new() };
    list.iter()
        .filter_map(|item| {
            let path = item.get("path")?.as_str()?.trim();
            if path.is_empty() {
                return None;
            }
            let delay = item.get("delay").and_then(Value::as_u64).unwrap_or(0).min(MAX_DELAY_SECS as u64) as u32;
            let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            Some(Companion { path: path.to_string(), delay_secs: delay, enabled })
        })
        .collect()
}

/// The programs that start with the game: [`parse`] without those turned off.
pub fn parse_enabled(v: Option<&Value>) -> Vec<Companion> {
    parse(v).into_iter().filter(|c| c.enabled).collect()
}

/// The setting's value; `enabled` is written only for a program turned off,
/// so a list without one reads the same in older versions.
pub fn to_value(list: &[Companion]) -> Value {
    Value::Array(
        list.iter()
            .map(|c| match c.enabled {
                true => json!({ "path": c.path, "delay": c.delay_secs }),
                false => json!({ "path": c.path, "delay": c.delay_secs, "enabled": false }),
            })
            .collect(),
    )
}

/// `path` started as it is, from its folder, and told about the game.
pub(crate) fn direct_command(probe: &dyn Probe, game: &GameInfo, settings: &GameSettings, path: &str) -> Command {
    let cmd = Command { program: path.to_string(), args: vec![], env: game_env(game, settings, &[]), cwd: Some(node_dirname(path)) };
    crate::nixos::wrap(probe, Some(settings), cmd)
}

/// Adds the game's programs and its AntiMicroX profiles (see [`crate::antimicrox`]) to a plan that
/// spawns a process.
pub fn attach(plan: &mut LaunchPlan, ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, settings: &GameSettings) {
    let umu_game = matches!(plan, LaunchPlan::Wine { runtime: WineRuntime::Umu, .. });
    let Some(process) = plan.process_mut() else { return };
    crate::antimicrox::attach(process, probe, game, settings);
    if settings.companions.is_empty() {
        return;
    }
    // A game in a Wine prefix (Windows games, `.exe` emulators, Epic through Wine).
    let in_prefix = process.prep.wine.is_some();
    // An Xbox game can fall back to another installed Xodus build.
    let settings = process.prep.wine.as_ref().filter(|s| s.xodus).unwrap_or(settings);
    let mut joins_container = false;
    for c in &settings.companions {
        let command = match detect_executable_kind(&c.path, probe) {
            ExecutableKind::Windows if !cfg!(windows) => {
                match alongside_command(ctx, probe, &game.app_name, &game.runner, settings, &c.path, in_prefix) {
                    Ok(cmd) => {
                        joins_container |= cmd.env.contains_key(UMU_NSENTER);
                        if settings.xodus {
                            cmd.on_host()
                        } else {
                            cmd
                        }
                    }
                    Err(e) => {
                        process.notes.push(format!("{} will not start alongside the game: {e}", c.path));
                        continue;
                    }
                }
            }
            _ => direct_command(probe, game, settings, &c.path),
        };
        process.companions.push(CompanionPlan {
            path: c.path.clone(),
            command,
            delay: Duration::from_secs(c.delay_secs.into()),
            ..Default::default()
        });
    }
    // In the sandbox the programs join the game's sandbox instead: umu's way into the container
    // needs the session bus, which the sandbox hides.
    if let Some(process) = plan.process_mut().filter(|p| p.sandboxed) {
        for c in &mut process.companions {
            c.command.env.remove(UMU_NSENTER);
        }
        return;
    }
    // Legendary runs umu itself as a wrapper and passes its environment on.
    if joins_container && (umu_game || matches!(plan, LaunchPlan::Legendary { .. })) {
        if let Some(process) = plan.process_mut() {
            process.command.env.insert(UMU_NSENTER.into(), "1".into());
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::plan::{build_plan_with_settings, LaunchOptions};
    use crate::probe::FakeProbe;
    use heronite_data::DataPaths;

    fn game(platform: &str, exe: &str) -> GameInfo {
        serde_json::from_value(json!({
            "runner": "sideload", "app_name": "g1", "title": "Game One", "is_installed": true,
            "install": {"executable": exe, "platform": platform, "install_path": "/games/one"}
        }))
        .unwrap()
    }

    #[test]
    fn a_program_turned_off_is_kept_but_not_started() {
        let v = json!([{"path": "/t/a.exe", "delay": 10, "enabled": false}, {"path": "/t/b.exe"}, {"path": " "}]);
        let all = parse(Some(&v));
        assert_eq!(
            all,
            [
                Companion { path: "/t/a.exe".into(), delay_secs: 10, enabled: false },
                Companion { path: "/t/b.exe".into(), delay_secs: 0, enabled: true },
            ]
        );
        assert_eq!(parse_enabled(Some(&v)), all[1..]);
        // Written back as it was read, `enabled` only for the one turned off.
        assert_eq!(to_value(&all), json!([{"path": "/t/a.exe", "delay": 10, "enabled": false}, {"path": "/t/b.exe", "delay": 0}]));
    }

    fn plan_for(settings: serde_json::Value, game: &GameInfo, probe: &FakeProbe) -> LaunchPlan {
        let dir = tempfile::tempdir().unwrap();
        let ctx = PlanContext::load(&DataPaths::at(dir.path()));
        let s = GameSettings::from_map(settings.as_object().unwrap(), "/home/u");
        build_plan_with_settings(&ctx, probe, game, None, &s, &LaunchOptions::default())
    }

    #[cfg(unix)]
    #[test]
    fn a_trainer_joins_the_container_of_a_game_run_through_umu() {
        let probe = FakeProbe::new("/home/u")
            .with_file("/games/one/game.exe", b"MZ")
            .with_file("/t/trainer.exe", b"MZ")
            .with_file("/t/tool.sh", b"#!/bin/sh\n")
            .with_file("/p/GE/proton", b"#!/usr/bin/env python3\n")
            .with_bin("umu-run", "/usr/bin/umu-run")
            .with_path("/pfx");
        let settings = json!({
            "wineVersion": {"bin": "/p/GE/proton", "name": "GE", "type": "proton"}, "winePrefix": "/pfx",
            KEY: [{"path": "/t/trainer.exe", "delay": 10}, {"path": "/t/tool.sh"}]
        });
        let plan = plan_for(settings, &game("Windows", "/games/one/game.exe"), &probe);
        let LaunchPlan::Wine { runtime: WineRuntime::Umu, process, .. } = &plan else { panic!("{plan:?}") };
        assert_eq!(process.command.env.get(UMU_NSENTER).map(String::as_str), Some("1"), "the game starts the container service");
        let [trainer, tool] = &process.companions[..] else { panic!("{:?}", process.companions) };
        assert_eq!(trainer.delay, Duration::from_secs(10));
        assert_eq!(trainer.command.program, "/usr/bin/umu-run");
        assert_eq!(trainer.command.args, ["/t/trainer.exe"]);
        assert_eq!(trainer.command.env["PROTON_VERB"], "runinprefix");
        assert_eq!(trainer.command.env[UMU_NSENTER], "1");
        assert_eq!(trainer.command.env["WINEPREFIX"], "/pfx");
        assert_eq!(trainer.command.env["GAMEID"], process.command.env["GAMEID"]);
        assert_eq!(trainer.command.cwd.as_deref(), Some("/t"));
        assert_eq!(tool.command.program, "/t/tool.sh");
        assert_eq!(tool.command.env["HEROIC_GAME_PREFIX"], "/pfx");
        assert!(!tool.command.env.contains_key("SCRIPT_TYPE"));
    }

    #[test]
    fn a_program_turned_off_does_not_start_with_the_game() {
        let probe = FakeProbe::new("/home/u").with_file("/games/one/game.sh", b"#!/bin/sh\n").with_file("/t/tool.sh", b"#!/bin/sh\n");
        let settings = json!({ KEY: [{"path": "/t/off.sh", "delay": 5, "enabled": false}, {"path": "/t/tool.sh"}] });
        let plan = plan_for(settings, &game("linux", "/games/one/game.sh"), &probe);
        let process = plan.process().unwrap_or_else(|| panic!("{plan:?}"));
        let paths: Vec<&str> = process.companions.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["/t/tool.sh"]);
    }
}
