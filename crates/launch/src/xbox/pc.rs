//! Xbox PC on Linux. The upstream client handles the store and asks
//! Heronite's selected Wine build to run the game's entry point.

use std::path::{Path, PathBuf};
use std::process;

use anyhow::{ensure, Result};
use heronite_data::models::{GameInfo, LocalGameMeta};
use heronite_data::{temps, xbox, DataPaths};
use heronite_i18n::tr;

use crate::env::{build_wrappers, setup_env_vars, setup_wine_env_vars, setup_wrapper_env_vars};
use crate::plan::{Command, LaunchPlan, PlanContext, ProcessPlan, StopSpec};
use crate::probe::{Probe, SystemProbe};
use crate::settings::{GameSettings, WineVersion};
use crate::wine;

pub const PENDING: &str = "pending";
pub const INSTALLED: &str = "installed";
pub const SIGNED_IN: &str = "signed-in";
const RUNNER: &str = "run-xodus";

fn tools(paths: &DataPaths) -> PathBuf {
    let dir = paths.tools_dir();
    std::path::absolute(&dir).unwrap_or(dir)
}

pub fn root(paths: &DataPaths) -> PathBuf {
    tools(paths).join("xbox")
}

pub fn default_prefix(paths: &DataPaths, id: &str) -> String {
    root(paths).join("prefixes").join(id.to_ascii_uppercase()).to_string_lossy().into_owned()
}

pub fn market() -> String {
    ["LC_ALL", "LC_MONETARY", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find_map(|s| {
            let region = s.split_once('_')?.1.split(['.', '@']).next()?;
            (region.len() == 2 && region.bytes().all(|b| b.is_ascii_alphabetic())).then(|| region.to_ascii_uppercase())
        })
        .unwrap_or_else(|| "US".into())
}

/// Only the pair explicitly installed for Heronite. Never resolve an
/// unrelated client of the same name from a game directory or PATH.
fn binaries(paths: &DataPaths) -> Result<PathBuf> {
    let dir = tools(paths).join("xodus");
    ensure!(
        cfg!(target_arch = "x86_64")
            && ["xodus-cli", "xodus-service"].iter().all(|name| {
                let path = dir.join(name);
                path.symlink_metadata().is_ok_and(|m| heronite_platform::fs::is_executable(&path, &m))
            }),
        "{}",
        tr!("Install xodus-cli and xodus-service in {folder}.", folder = dir.display())
    );
    Ok(dir)
}

pub fn client_ready(paths: &DataPaths) -> bool {
    binaries(paths).is_ok()
}

pub fn client(paths: &DataPaths) -> Result<process::Command> {
    let bin = binaries(paths)?.join("xodus-cli");
    let mut cmd = match crate::nixos::runner(&SystemProbe, None, &bin.to_string_lossy()) {
        Some(runner) => {
            let mut cmd = process::Command::new(runner);
            cmd.args(["/usr/bin/env", "PATH=/dev/null"]).arg(bin);
            cmd
        }
        None => {
            let mut cmd = process::Command::new(bin);
            // Upstream optionally runs pkexec to read SMBIOS. Let it take
            // its unprivileged path even on a machine with polkit installed.
            cmd.env("PATH", "/dev/null");
            cmd
        }
    };
    cmd.env("XODUS_LOG", "off").current_dir(root(paths));
    Ok(cmd)
}

pub(crate) fn prepare(paths: &DataPaths) -> Result<()> {
    binaries(paths)?;
    temps::write_atomic(&root(paths).join(RUNNER), include_bytes!("run.sh"), Some(0o700))?;
    Ok(())
}

/// Resolve the same Wine Manager selection for the game and its actions.
pub fn resolve_settings(settings: &GameSettings, builds: &[WineVersion], probe: &dyn Probe) -> Result<GameSettings, String> {
    let valid = |w: &&WineVersion| {
        Path::new(&w.bin).is_absolute()
            && wine::valid_wine(w, probe)
            && w.wineserver.as_ref().is_some_and(|s| Path::new(s).is_absolute() && probe.exists(s))
    };
    let mut available = builds.iter().filter(valid);
    let Some(selected) = available.clone().find(|w| w.bin == settings.wine_version.bin).or_else(|| available.next()) else {
        return Err(tr!("Add Xodus Wine or Proton in Settings → Wine and Proton to play this game.").into());
    };
    Ok(settings.clone().with_xodus(selected.clone()))
}

pub(crate) fn build(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    meta: &LocalGameMeta,
    settings: &GameSettings,
    builds: &[WineVersion],
) -> LaunchPlan {
    let Some(id) = xbox::product_id(meta).filter(|_| cfg!(target_arch = "x86_64") && meta.app_name == game.app_name) else {
        return LaunchPlan::Unavailable(tr!("This game has no launch method").into());
    };
    let state = root(&ctx.paths);
    let record = state.join(INSTALLED).join(format!("{}.json", id.to_ascii_uppercase()));
    let Ok(Some(row)) = xbox::PcRecord::read(&record, id, true) else {
        return LaunchPlan::Unavailable(tr!("The game is not installed").into());
    };
    let dir = row.dir.to_string_lossy();
    if !game.is_installed || game.install.install_path.as_deref() != Some(&dir) || !row.owned() || !xbox::pc_game_files(&row.dir) {
        return LaunchPlan::Unavailable(tr!("The game is not installed").into());
    }
    if !state.join(SIGNED_IN).symlink_metadata().is_ok_and(|m| m.is_file()) {
        return LaunchPlan::Unavailable(tr!("Sign in to Xbox in Stores and apps to play this game.").into());
    }
    let bin = match binaries(&ctx.paths) {
        Ok(bin) => bin,
        Err(e) => return LaunchPlan::Unavailable(e.to_string()),
    };
    let s = match resolve_settings(settings, builds, probe) {
        Ok(s) => s,
        Err(error) => return LaunchPlan::Unavailable(error),
    };
    let selected = &s.wine_version;
    let wine = match wine::prepare(ctx, probe, &s) {
        Ok(wine) if wine.settings.wine_version.bin == selected.bin => wine,
        _ => return LaunchPlan::Unavailable(tr!("Add Xodus Wine or Proton in Settings → Wine and Proton to play this game.").into()),
    };
    let mut env = setup_wrapper_env_vars(&game.app_name, &game.runner);
    env.extend(setup_env_vars(&s, Some(&dir), probe));
    env.extend(setup_wine_env_vars(&s, "0", &ctx.runtime_dir(), probe));
    let wp = build_wrappers(&s, probe, None);
    if let Some(error) = wp.error {
        return LaunchPlan::Unavailable(tr!("Launch aborted: {error}", error));
    }
    let mut args = wp.wrappers;
    args.extend(wine.run.clone());
    let server = selected.wineserver.clone().unwrap();
    let pre_commands = if wine.prefix_missing(probe) { wine.prefix_creation(&env) } else { vec![] };
    let prefix = if selected.kind == "proton" { format!("{}/pfx", s.wine_prefix) } else { s.wine_prefix.clone() };
    args.extend([
        state.join(RUNNER).to_string_lossy().into_owned(),
        bin.to_string_lossy().into_owned(),
        dir.to_string(),
        selected.kind.clone(),
        selected.bin.clone(),
        market(),
        server.clone(),
    ]);
    if let Some(exe) = row.executable {
        args.push(format!("--exe={exe}"));
    }
    let kill = Command { program: server, args: vec!["-k".into()], env: [("WINEPREFIX".into(), prefix)].into(), cwd: None }
        .through(wine.run.clone());
    LaunchPlan::Wine {
        runtime: wine.runtime,
        prefix: s.wine_prefix.clone(),
        process: ProcessPlan {
            command: Command { program: args.remove(0), args, env, cwd: Some(dir.into_owned()) },
            stop: StopSpec { commands: vec![kill], ..Default::default() },
            create_dirs: vec![s.wine_prefix.clone()],
            pre_commands,
            prep: wine.prep_spec(),
            notes: wp.notes,
            ..Default::default()
        },
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use std::fs;
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    use heronite_data::models::InstallInfo;
    use heronite_data::proc::Run;
    use heronite_platform::flatpak;
    use serde_json::json;

    use super::*;
    use crate::plan::{build_plan_with_settings, LaunchOptions, WineRuntime};
    use crate::probe::FakeProbe;
    use crate::wine_tools::{build_tool_command, WineTool};

    fn executable(path: &Path, source: &str) -> String {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        temps::write_atomic(path, format!("#!/bin/sh\nset -eu\n{source}").as_bytes(), Some(0o700)).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn xbox_uses_the_managed_build_and_never_runs_a_partial_or_replaced_install() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path().join("Game files"));
        let ctx = PlanContext::load(&paths);
        let id = "9NKX70BBCDRN";
        let app = "xbox_pc_9nkx70bbcdrn";
        let dir = tmp.path().join("A game wíth $()").join(id.to_ascii_lowercase());
        fs::create_dir_all(&dir).unwrap();
        let game = GameInfo {
            app_name: app.into(),
            runner: "sideload".into(),
            is_installed: true,
            install: InstallInfo { install_path: Some(dir.to_string_lossy().into_owned()), ..Default::default() },
            ..Default::default()
        };
        let mut meta = LocalGameMeta {
            app_name: app.into(),
            runner: "sideload".into(),
            launch_kind: xbox::LAUNCH_KIND.into(),
            source: xbox::SOURCE.into(),
            store_game_id: Some(format!("pc_{id}")),
            ..Default::default()
        };
        meta.extra.insert(xbox::STORE_ID_KEY.into(), json!(id));
        let row = xbox::PcRecord {
            dir: dir.clone(),
            product_id: id.into(),
            reservation: 7,
            installed_at: Some("now".into()),
            executable: Some(r"Bin\game $().exe".into()),
        };
        heronite_data::json_store::write(&root(&paths).join(INSTALLED).join(format!("{id}.json")), &row).unwrap();
        fs::write(dir.join(xbox::PC_CONTAINER), "ready").unwrap();
        fs::write(xbox::pc_marker(&dir, 7), "").unwrap();

        // A real Unix socket and mock children exercise the exact CLI contract.
        let _listener = UnixListener::bind(tmp.path().join("socket")).unwrap();
        fs::write(tmp.path().join("xodus.sock"), "already running").unwrap();
        let bin = tools(&paths).join("xodus");
        executable(
            &bin.join("xodus-service"),
            r#"
test "$PATH" = /dev/null
/bin/ln -s "$FIX/socket" "$XDG_RUNTIME_DIR/xodus.sock"
exec /bin/sleep 10
"#,
        );
        executable(
            &bin.join("xodus-cli"),
            r#"
test "$PATH" = /dev/null
test "$XODUS_LOG" = off
test "$#" = 6
test "$1" = run
test "$2" = "$PWD"
test "$4" = --market
test "$6" = '--exe=Bin\game $().exe'
test -S "$XDG_RUNTIME_DIR/xodus.sock"
exec 9< "$FIX/xodus.sock"
exec "$3" 'game $().exe'
"#,
        );
        let wine = executable(
            &bin.join("bin/wine"),
            r#"
test "$#" = 1
test "$1" = 'game $().exe'
test "$PATH" != /dev/null
test "$(cat <&9)" = "already running"
if [ "$HERONITE_GAME_RUNTIME" = proton ]; then
    test "$WINEPREFIX" = "$STEAM_COMPAT_DATA_PATH/pfx"
    test "$WINEDLLOVERRIDES" = "d3d11=n"
fi
"#,
        );
        let server = executable(
            &bin.join("bin/wineserver"),
            r#"
test "$1" = -w
test -S "$XDG_RUNTIME_DIR/xodus.sock"
echo "$WINEPREFIX" > "$FIX/waited"
"#,
        );
        executable(&bin.join("steam-runtime-launcher-interface-0"), r#"test "$1" = proton; shift; exec "$@""#);
        let proton = bin.join("proton");
        temps::write_atomic(
            &proton,
            br#"#!/usr/bin/env python3
import os, subprocess, sys
assert sys.argv[1] == "run"
assert os.environ["UMU_USE_STEAM"] == "0"
env = dict(os.environ, WINEPREFIX=os.environ["STEAM_COMPAT_DATA_PATH"] + "/pfx", WINEDLLOVERRIDES="d3d11=n")
directory = os.path.dirname(__file__)
launcher = [os.path.join(directory, "steam-runtime-launcher-interface-0"), "proton"]
sys.exit(subprocess.call(launcher + [os.path.join(directory, "bin/wine"), sys.argv[2]], env=env))
"#,
            Some(0o700),
        )
        .unwrap();
        let proton = proton.to_string_lossy().into_owned();
        let probe = FakeProbe::new("/home/u").with_path(&wine).with_path(&server).with_path(&proton);
        let builds = vec![
            WineVersion { bin: proton, kind: "proton".into(), wineserver: Some(server.clone()), ..Default::default() },
            WineVersion { bin: wine, kind: "wine".into(), wineserver: Some(server), ..Default::default() },
        ];
        let mut defaults = GameSettings::default();
        defaults.sandbox.enabled = true;
        assert!(!resolve_settings(&defaults, &builds, &probe).unwrap().sandbox.enabled);
        defaults.sandbox_override = Some(true);
        assert!(resolve_settings(&defaults, &builds, &probe).unwrap().sandbox.enabled);
        let plan = |list: &[WineVersion], choice: &str| {
            let opts = LaunchOptions { xbox_wine: list.to_vec(), ..Default::default() };
            let settings = GameSettings {
                wine_version: WineVersion { bin: choice.into(), ..Default::default() },
                wine_prefix: default_prefix(&paths, id),
                show_fps: true,
                companions: vec![crate::companions::Companion { path: "/games/Helper.exe".into(), delay_secs: 0, enabled: true }],
                ..Default::default()
            };
            build_plan_with_settings(&ctx, &probe, &game, Some(&meta), &settings, &opts)
        };
        assert!(matches!(plan(&builds, ""), LaunchPlan::Unavailable(_)));
        fs::write(root(&paths).join(SIGNED_IN), "").unwrap();
        assert!(matches!(plan(&[], "/usr/bin/wine"), LaunchPlan::Unavailable(_)));
        prepare(&paths).unwrap();
        for (choice, expected) in [("/other/proton", WineRuntime::Proton), (builds[1].bin.as_str(), WineRuntime::Wine)] {
            let LaunchPlan::Wine { process, runtime, prefix } = plan(&builds, choice) else { panic!("expected a Wine plan") };
            assert_eq!(runtime, expected);
            assert_eq!(prefix, default_prefix(&paths, id));
            assert!(process.prep.xodus() && !process.prep.umu);
            assert!(!process.pre_commands.is_empty());
            let helper = &process.companions[0].command;
            // Winecfg can be opened before the first Play creates the directory.
            let settings = process.prep.wine.as_ref().unwrap();
            let tool = build_tool_command(&ctx, &probe, settings, &WineTool::Winecfg).unwrap().command;
            assert!(Path::new(&prefix).is_dir());
            if flatpak::active() {
                let main = process.command.on_host();
                for cmd in process.pre_commands.iter().chain(&process.stop.commands).chain([&tool, &main, helper]) {
                    assert_eq!(cmd.program, "flatpak-spawn");
                    assert_eq!(cmd.args[0], "--host");
                }
                continue;
            }
            assert_eq!(helper.program, settings.wine_version.bin);
            assert_eq!(tool.program, settings.wine_version.bin);
            assert_eq!(helper.env["WINEPREFIX"], prefix);
            if runtime == WineRuntime::Proton {
                let prep = &process.pre_commands[0];
                assert_eq!(prep.program, builds[0].bin);
                assert_eq!(prep.args, ["run", "wineboot", "--init"]);
                assert_eq!(prep.env["STEAM_COMPAT_DATA_PATH"], prefix);
            }
            let target = if runtime == WineRuntime::Proton { format!("{prefix}/pfx") } else { prefix };
            assert_eq!(process.stop.commands[0].env["WINEPREFIX"], target);
            let c = process.command;
            assert_eq!(c.env["DXVK_HUD"], "fps");
            let mut cmd = process::Command::new(c.program);
            cmd.args(c.args).envs(c.env).current_dir(c.cwd.unwrap()).env("XDG_RUNTIME_DIR", tmp.path()).env("FIX", tmp.path());
            let output = Run::new().timeout(Duration::from_secs(8)).run(&mut cmd).unwrap();
            assert!(output.success(), "{output:?}");
            assert_eq!(fs::read_to_string(tmp.path().join("waited")).unwrap().trim(), target);
            assert_eq!(fs::read_to_string(tmp.path().join("xodus.sock")).unwrap(), "already running");
            assert!(fs::read_dir(tmp.path()).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with("heronite-xbox.")));
        }
        fs::write(dir.join(xbox::PC_PARTIAL), "partial").unwrap();
        assert!(matches!(plan(&builds, ""), LaunchPlan::Unavailable(_)));
        fs::remove_file(dir.join(xbox::PC_PARTIAL)).unwrap();
        fs::remove_file(xbox::pc_marker(&dir, 7)).unwrap();
        assert!(matches!(plan(&builds, ""), LaunchPlan::Unavailable(_)));
    }
}
