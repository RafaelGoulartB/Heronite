//! Opening and closing a client.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use heronite_data::clients::prefix_of;
use heronite_data::proc::{Cancel, Run};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::net::{Net, SystemNet};
use heronite_launch::procs::{Procs, SystemProcs};
use heronite_launch::settings::{load_client_settings, GameSettings};
use heronite_launch::wine_tools::{alongside_command, kill_prefix_command, run_exe_command, UMU_NSENTER};
use heronite_launch::{Command, PlanContext, Probe, SystemProbe};

use crate::{find_exe, spawn, Client, Place, Status};

/// How long closing the client may take.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(20);

/// What the client is started with.
fn open_args(client: Client) -> Vec<String> {
    client.wine_open_args().iter().map(|a| (*a).to_string()).collect()
}

/// The client's prefix and the settings it runs with.
fn setup_of(paths: &DataPaths, client: Client, home: &str, probe: &dyn Probe) -> Result<(PathBuf, PlanContext, GameSettings), String> {
    let prefix = prefix_of(paths, client, home).ok_or_else(|| not_set_up(client))?;
    let ctx = PlanContext::load(paths);
    let mut settings = load_client_settings(paths, client.config_app(), &ctx.global, probe);
    heronite_launch::shared_folders::add_store_folder(&mut settings, &ctx.global.defaults, client.id(), home, &|f| probe.exists(f));
    Ok((prefix, ctx, settings))
}

fn not_set_up(client: Client) -> String {
    tr!("{client} is not set up. Set it up in Stores and apps → {client}.", client = client.name())
}

#[cfg(test)]
fn command_with(paths: &DataPaths, client: Client, home: &str, probe: &dyn Probe, procs: &dyn Procs) -> Result<Command, String> {
    prepare_open(paths, client, home, probe, procs, None)
}

fn prepare_open(
    paths: &DataPaths,
    client: Client,
    home: &str,
    probe: &dyn Probe,
    procs: &dyn Procs,
    net: Option<&dyn Net>,
) -> Result<Command, String> {
    let (prefix, ctx, settings) = setup_of(paths, client, home, probe)?;
    let exe = find_exe(client, &Place::Prefix(prefix.clone())).ok_or_else(|| {
        tr!("{client} is not installed in its prefix yet. Set it up in Stores and apps → {client}.", client = client.name())
    })?;
    if settings.sandbox.enabled {
        return Err(tr!("The sandbox does not run {client}. Turn it off in Stores and apps → {client}.", client = client.name()));
    }
    let exe = exe.to_string_lossy().into_owned();
    if running_in(procs, client, &prefix).0 {
        return alongside_command(&ctx, probe, client.config_app(), "sideload", &settings, &exe, true);
    }
    if let Some(net) = net {
        // Opening has no cancel action.
        spawn::ensure_umu(&ctx, probe, net, &settings, &Cancel::new(), true, || {
            log::info!("{}: downloading the umu runtime", client.name());
        })?;
    }
    let mut command = run_exe_command(&ctx, probe, &settings, &exe, &open_args(client))?.command;
    // Its games, started later, join this container.
    command.env.insert(UMU_NSENTER.into(), "1".into());
    command.env.insert("PROTON_VERB".into(), "run".into());
    Ok(command)
}

pub fn open(paths: &DataPaths, client: Client, home: &str) -> Result<std::process::Child, String> {
    if crate::native() {
        return crate::native::open(client, &Place::machine());
    }
    // Where it installs games, set before it reads its settings.
    if prefix_of(paths, client, home).is_some_and(|prefix| !running_in(&SystemProcs, client, &prefix).0) {
        crate::games_folder::apply(paths, client, home);
    }
    let command = prepare_open(paths, client, home, &SystemProbe, &SystemProcs, Some(&SystemNet))?;
    let mut cmd = spawn::std_command(&command);
    // Not `proc::guard`: the client outlives the app.
    heronite_platform::process::new_group(cmd.stdin(Stdio::null()));
    let log_file = spawn::log_path(paths, &format!("{}.log", client.id()));
    let log = spawn::create_log(&log_file).ok();
    let (out, err) = match log {
        Some(mut file) => {
            let _ = writeln!(file, "$ {}", command.display());
            match file.try_clone() {
                Ok(second) => (Stdio::from(file), Stdio::from(second)),
                Err(_) => (Stdio::from(file), Stdio::null()),
            }
        }
        None => (Stdio::null(), Stdio::null()),
    };
    cmd.stdout(out).stderr(err);
    let child =
        heronite_data::proc::spawn(&mut cmd).map_err(|e| tr!("Could not start {client}: {error}", client = client.name(), error = e))?;
    spawn::log_launch(client, "opened", &command, &log_file);
    Ok(child)
}

pub fn running(client: Client, status: &Status) -> (bool, bool) {
    running_with(&SystemProcs, client, status)
}

/// Whether one of the client's games runs (see [`running`]).
pub fn game_running(client: Client, status: &Status) -> bool {
    running(client, status).1
}

fn running_with(procs: &dyn Procs, client: Client, status: &Status) -> (bool, bool) {
    match (&status.prefix, &status.exe) {
        (Some(prefix), _) => running_in(procs, client, prefix),
        (None, Some(exe)) => {
            let folders: Vec<PathBuf> = status.games.iter().filter_map(|g| g.folder.clone()).collect();
            crate::native::running(procs, client, exe, &folders)
        }
        (None, None) => (false, false),
    }
}

/// `(the client's main program runs, a program that is not the client's runs)` in `prefix`.
fn running_in(procs: &dyn Procs, client: Client, prefix: &Path) -> (bool, bool) {
    let programs = procs.prefix_programs(&prefix.to_string_lossy(), None);
    let main = programs.iter().any(|p| p.name == client.main_program());
    let game = programs.iter().any(|p| !client.programs().contains(&p.name.as_str()));
    (main, game)
}

/// Closes the client and everything running in its prefix (`wineserver -k`), waiting for it (a few seconds).
pub fn close(paths: &DataPaths, client: Client, home: &str) -> Result<(), String> {
    if crate::native() {
        return crate::native::close_here(&SystemProcs, client, CLOSE_TIMEOUT);
    }
    let (_, ctx, settings) = setup_of(paths, client, home, &SystemProbe)?;
    let command = kill_prefix_command(&ctx, &SystemProbe, &settings)?;
    let out = Run::new()
        .timeout(CLOSE_TIMEOUT)
        .no_capture()
        .run(&mut spawn::std_command(&command))
        .map_err(|e| tr!("Could not close {client}: {error}", client = client.name(), error = e))?;
    // The server exits with an error when there is none to stop: the
    // client is closed all the same.
    if out.timed_out {
        return Err(tr!("{client} did not close in time", client = client.name()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_launch::probe::FakeProbe;
    use heronite_launch::procs::FakeProcs;
    use serde_json::json;

    const PROTON: &str = "/p/GE/proton";

    struct Rig {
        dir: tempfile::TempDir,
        paths: DataPaths,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let paths = DataPaths::at(dir.path());
            Self { dir, paths }
        }

        fn prefix(&self) -> PathBuf {
            self.dir.path().join("prefix")
        }

        fn set_up(&self, client: Client, extra: serde_json::Value) {
            let app = client.config_app();
            let mut section = json!({"winePrefix": self.prefix(), "wineVersion": {"bin": PROTON, "name": "GE-Proton", "type": "proton"}});
            section.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            std::fs::create_dir_all(self.paths.games_config_dir()).unwrap();
            std::fs::write(self.paths.game_config(app), json!({ app: section, "version": "v0" }).to_string()).unwrap();
        }

        fn install(&self, client: Client) -> PathBuf {
            let exe = client.exe_candidates()[0].split('/').fold(self.prefix().join("drive_c"), |p, part| p.join(part));
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&exe, "MZ").unwrap();
            exe
        }

        fn umu(&self) -> String {
            PlanContext::load(&self.paths).runtime_dir() + "/umu/umu_run.py"
        }

        fn probe(&self, exe: &Path) -> FakeProbe {
            FakeProbe::new("/home/u").with_path(PROTON).with_path(&self.umu()).with_path(&exe.to_string_lossy())
        }
    }

    #[test]
    fn the_client_is_started_with_its_wine_and_asked_to_keep_its_container() {
        let rig = Rig::new();
        std::fs::write(rig.paths.global_config(), r#"{"defaultSettings":{"heroniteSandbox":{"enabled":true,"network":true}}}"#).unwrap();
        rig.set_up(Client::BattleNet, json!({"heroniteSandbox": {"network": false}}));
        let exe = rig.install(Client::BattleNet);
        let command = command_with(&rig.paths, Client::BattleNet, "/home/u", &rig.probe(&exe), &FakeProcs::new()).unwrap();
        let exe = exe.to_string_lossy().into_owned();
        assert_eq!(command.program, rig.umu());
        assert_eq!(command.args, [exe.as_str(), "--in-process-gpu"]);
        assert_eq!(command.env["PROTON_VERB"], "run");
        assert_eq!(command.env[UMU_NSENTER], "1");
        assert_eq!(command.env["WINEPREFIX"], rig.prefix().to_string_lossy());
        assert_eq!(command.cwd.as_deref(), Some(Path::new(&exe).parent().unwrap().to_str().unwrap()));

        rig.set_up(Client::BattleNet, json!({"heroniteSandbox": {"enabled": true}}));
        let launch = command_with(&rig.paths, Client::BattleNet, "/home/u", &rig.probe(Path::new(&exe)), &FakeProcs::new());
        if heronite_launch::sandbox::supported() {
            assert!(launch.unwrap_err().contains("The sandbox does not run Battle.net"));
        } else {
            assert_eq!(launch.unwrap().program, rig.umu());
        }

        rig.set_up(Client::Rockstar, json!({}));
        let exe = rig.install(Client::Rockstar);
        let command = command_with(&rig.paths, Client::Rockstar, "/home/u", &rig.probe(&exe), &FakeProcs::new()).unwrap();
        assert_eq!(command.args, [exe.to_string_lossy().as_ref()]);
    }
}
