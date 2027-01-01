#![cfg(unix)]

use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_data::models::GameInfo;
use heronite_data::DataPaths;
use heronite_launch::procs::{Procs, SystemProcs};
use heronite_launch::settings::GameSettings;
use heronite_launch::steam::SteamLocator;
use heronite_launch::{
    build_plan_with_settings, LaunchEvent, LaunchOptions, LaunchRequest, Launcher, LauncherConfig, PlanContext, SystemSpawner,
};
use serde_json::json;

fn home() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").expect("HOME"))
}

fn proton() -> Option<String> {
    std::env::var("HERONITE_REAL_PROTON").ok().filter(|p| std::path::Path::new(p).join("proton").exists())
}

fn windows_pid(prefix: &str, name: &str) -> Option<u32> {
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let argv0 = String::from_utf8_lossy(cmd.split(|b| *b == 0).next()?).to_lowercase().replace('/', "\\");
        let env = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        let in_prefix = env.split(|b| *b == 0).any(|kv| kv.starts_with(format!("WINEPREFIX={prefix}").as_bytes()));
        (argv0.ends_with(&format!("\\{name}")) && in_prefix).then_some(pid)
    })
}

fn in_prefix(prefix: &str) -> usize {
    let Ok(dir) = std::fs::read_dir("/proc") else { return 0 };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            let env = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
            env.split(|b| *b == 0).any(|kv| kv.starts_with(format!("WINEPREFIX={prefix}").as_bytes()))
        })
        .count()
}

fn wait_for(what: &str, secs: u64, log: &std::path::Path, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("timed out waiting for {what}:\n{}", std::fs::read_to_string(log).unwrap_or_default());
}

fn shmem_kib() -> u64 {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    info.lines().find_map(|l| l.strip_prefix("Shmem:")).and_then(|v| v.split_whitespace().next()?.parse().ok()).unwrap_or(0)
}

fn sees(pid: u32, path: &std::path::Path) -> bool {
    std::path::Path::new(&format!("/proc/{pid}/root")).join(path.strip_prefix("/").unwrap()).exists()
}

fn run(proton: &str, umu: bool) {
    // Keep the manual test self-contained. Writing under the user's real
    // home can be forbidden by a managed development environment and would
    // weaken the very host-home isolation this test checks.
    let dir = tempfile::Builder::new().prefix("heronite-sandbox-test").tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let umu_dir = paths.tools_dir().join("runtimes");
    std::fs::create_dir_all(&umu_dir).unwrap();
    std::os::unix::fs::symlink(home().join(".local/share/heronite/tools/runtimes/umu"), umu_dir.join("umu")).unwrap();
    let secret = dir.path().join("heronite-sandbox-test-secret");
    std::fs::write(&secret, "secret").unwrap();

    let prefix = dir.path().join("pfx").to_string_lossy().into_owned();
    let trainer = format!("{proton}/files/lib/wine/x86_64-windows/taskmgr.exe");
    let settings = json!({
        "wineVersion": {"bin": format!("{proton}/proton"), "name": "Proton", "type": "proton"},
        "winePrefix": prefix, "disableUMU": !umu,
        "heroniteCompanions": [{"path": trainer, "delay": 3}],
        "heroniteSandbox": {"enabled": true}
    });
    let settings = GameSettings::from_map(settings.as_object().unwrap(), &home().to_string_lossy());
    let game: GameInfo = serde_json::from_value(json!({
        "runner": "sideload", "app_name": "notepad", "title": "Notepad", "is_installed": true,
        "install": {"executable": "notepad", "platform": "Windows"}
    }))
    .unwrap();
    let ctx = PlanContext::load(&paths);
    let plan = build_plan_with_settings(&ctx, &heronite_launch::SystemProbe, &game, None, &settings, &LaunchOptions::default());
    let process = plan.process().unwrap_or_else(|| panic!("{plan:?}"));
    assert!(process.sandboxed, "{plan:?}");
    assert!(matches!(plan, heronite_launch::LaunchPlan::Wine { runtime: heronite_launch::WineRuntime::Proton, .. }), "{plan:?}");
    eprintln!("[umu={umu}] notes: {:?}", process.notes);

    let (tx, rx) = channel();
    let procs: Arc<dyn Procs> = Arc::new(SystemProcs);
    let steam =
        SteamLocator { home: dir.path().into(), steam_path: dir.path().join("steam"), system_roots: vec![], platform_roots: vec![] };
    let launcher =
        Launcher::new(paths.clone(), steam, Arc::new(SystemSpawner::new(procs.clone())), procs.clone(), LauncherConfig::default(), tx);
    let shmem_before = shmem_kib();
    let started = Instant::now();
    launcher.launch(LaunchRequest { app_name: "notepad".into(), runner: "sideload".into(), title: "Notepad".into(), plan }).unwrap();

    let log_file = paths.root.join("logs/games/notepad_sideload/launch.log");
    wait_for("the game", 240, &log_file, || windows_pid(&prefix, "notepad.exe").is_some());
    eprintln!("[umu={umu}] game up after {:?}", started.elapsed());
    let grown = shmem_kib().saturating_sub(shmem_before) / 1024;
    eprintln!("[umu={umu}] shared memory grew by {grown} MiB");
    if std::env::var("HERONITE_TMP_INSPECT").is_ok() {
        eprintln!("INSPECT");
        std::thread::sleep(Duration::from_secs(90));
    }
    assert!(grown < 200, "the sandbox holds {grown} MiB in memory");
    let game_pid = windows_pid(&prefix, "notepad.exe").unwrap();
    let own = procs.user_ns(std::process::id()).unwrap();
    assert_ne!(procs.user_ns(game_pid).unwrap(), own, "the game runs in the sandbox");
    assert!(!sees(game_pid, &secret), "the real home is hidden");
    assert!(sees(game_pid, std::path::Path::new(&prefix)), "the prefix is there");
    let net = std::fs::read_to_string(format!("/proc/{game_pid}/net/dev")).unwrap();
    let interfaces: Vec<&str> = net.lines().skip(2).filter_map(|l| l.split(':').next()).map(str::trim).collect();
    assert_eq!(interfaces, ["lo"], "no network");

    // Some hosts can run the game but not short-lived GUI companions (for
    // example, with no usable graphics device). Keep the core namespace and
    // filesystem checks independently runnable on those machines.
    if std::env::var_os("HERONITE_SKIP_PROTON_AUXILIARY").is_some() {
        assert!(launcher.stop("notepad"));
        loop {
            match rx.recv_timeout(Duration::from_secs(60)).expect("an event") {
                LaunchEvent::Exited { .. } => break,
                LaunchEvent::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
        wait_for("the sandbox to be empty", 20, &log_file, || in_prefix(&prefix) == 0);
        let _ = std::fs::remove_file(&secret);
        return;
    }

    wait_for("the program alongside", 60, &log_file, || windows_pid(&prefix, "taskmgr.exe").is_some());
    eprintln!("[umu={umu}] program alongside up after {:?}", started.elapsed());
    let trainer_pid = windows_pid(&prefix, "taskmgr.exe").unwrap();
    let mnt = |pid: u32| std::fs::read_link(format!("/proc/{pid}/ns/net")).unwrap();
    assert_eq!(mnt(trainer_pid), mnt(game_pid), "it joined the game's sandbox");
    let mut tool = run_tool(&ctx, &settings, &prefix);
    wait_for("winecfg beside the game", 60, &log_file, || windows_pid(&prefix, "winecfg.exe").is_some());
    assert_eq!(mnt(windows_pid(&prefix, "winecfg.exe").unwrap()), mnt(game_pid), "winecfg joined the game's sandbox");
    let _ = tool.kill();
    let _ = tool.wait();
    eprintln!("[umu={umu}] winecfg joined the game's sandbox");
    std::thread::sleep(Duration::from_secs(2));
    assert!(launcher.is_running("notepad"));

    let stopped = Instant::now();
    assert!(launcher.stop("notepad"));
    loop {
        match rx.recv_timeout(Duration::from_secs(60)).expect("an event") {
            LaunchEvent::Exited { .. } => break,
            LaunchEvent::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
    eprintln!("[umu={umu}] stopped after {:?}", stopped.elapsed());
    wait_for("the sandbox to be empty", 20, &log_file, || in_prefix(&prefix) == 0);
    let log = std::fs::read_to_string(&log_file).unwrap_or_default();
    assert!(log.contains("heronite-sandbox"), "{log}");

    let mut tool = run_tool(&ctx, &settings, &prefix);
    wait_for("winecfg alone", 120, &log_file, || windows_pid(&prefix, "winecfg.exe").is_some());
    let alone = windows_pid(&prefix, "winecfg.exe").unwrap();
    assert_ne!(procs.user_ns(alone).unwrap(), own, "winecfg runs in a sandbox");
    assert!(!sees(alone, &secret), "the real home is hidden from it too");
    eprintln!("[umu={umu}] winecfg alone in its own sandbox");
    unsafe { libc::kill(alone as i32, libc::SIGTERM) };
    let _ = tool.wait();
    wait_for("the tool's sandbox to be empty", 30, &log_file, || in_prefix(&prefix) == 0);
    let _ = std::fs::remove_file(&secret);
}

fn run_tool(ctx: &PlanContext, settings: &GameSettings, prefix: &str) -> std::process::Child {
    use heronite_launch::wine_tools::{build_tool_command, WineTool};
    let built = build_tool_command(ctx, &heronite_launch::SystemProbe, settings, &WineTool::Winecfg).unwrap();
    let c = heronite_launch::sandbox::into_running(built.command, prefix, None).unwrap();
    std::process::Command::new(&c.program)
        .args(&c.args)
        .envs(&c.env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[cfg(target_os = "linux")]
#[test]
fn native_linux_game_checks_allowed_and_denied_paths() {
    use heronite_launch::{build_plan_with_settings, LaunchOptions, PlanContext, SystemProbe};

    let dir = tempfile::Builder::new().prefix("heronite-native-sandbox-test").tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let game_dir = dir.path().join("game");
    let ro = dir.path().join("custom-ro");
    let rw = dir.path().join("custom-rw");
    let denied = ro.join("custom-denied");
    let single_file = dir.path().join("single-file.txt");
    let data = dir.path().join("data");
    for path in [&game_dir, &ro, &rw, &denied] {
        std::fs::create_dir_all(path).unwrap();
    }
    std::fs::write(game_dir.join("readable.txt"), "game-readable").unwrap();
    std::fs::write(ro.join("readable.txt"), "custom-ro-readable").unwrap();
    std::fs::write(denied.join("secret.txt"), "denied").unwrap();
    std::fs::write(&single_file, "readable-file").unwrap();
    let host_secret = dir.path().join("host-secret.txt");
    std::fs::write(&host_secret, "host-secret").unwrap();

    let script = game_dir.join("check-sandbox.sh");
    std::fs::write(
        &script,
        r#"#!/bin/sh
set -eu
[ "$(cat readable.txt)" = game-readable ]
if touch should-not-write.txt 2>/dev/null; then exit 11; fi
[ "$(cat "$TEST_RO/readable.txt")" = custom-ro-readable ]
if touch "$TEST_RO/should-not-write.txt" 2>/dev/null; then exit 12; fi
touch "$TEST_RW/write-allowed.txt"
[ "$(cat "$TEST_FILE")" = readable-file ]
if printf 'unexpected' >> "$TEST_FILE" 2>/dev/null; then exit 13; fi
[ ! -e "$TEST_DENIED/secret.txt" ]
[ ! -e "$TEST_HOST_PATH" ]
mkdir -p "$HOME/state-test"
touch "$HOME/state-test/write-allowed.txt"
[ -z "${TEST_API_TOKEN-}" ]
if grep -aq 'TEST_API_TOKEN=' /proc/1/environ; then exit 14; fi
[ "$DBUS_SESSION_BUS_ADDRESS" = unix:path=/dev/null/bus ]
echo SANDBOX_MATRIX_OK
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let game: GameInfo = serde_json::from_value(json!({
        "runner": "sideload", "app_name": "native-sandbox-matrix", "title": "Sandbox matrix", "is_installed": true,
        "install": { "executable": script, "install_path": game_dir, "platform": "Linux" }
    }))
    .unwrap();
    let settings = json!({
        "heroniteSandbox": { "enabled": true },
        "heroniteSandboxFilesystem": {
            "defaults": { "gameInstallation": "readOnly" },
            "additionalPaths": [
                { "path": ro, "access": "readOnly" },
                { "path": rw, "access": "readWrite" },
                { "path": denied, "access": "denied" },
                { "path": single_file, "access": "readOnly" }
            ]
        },
        "enviromentOptions": [
            { "key": "TEST_RO", "value": ro },
            { "key": "TEST_RW", "value": rw },
            { "key": "TEST_DENIED", "value": denied },
            { "key": "TEST_HOST_PATH", "value": host_secret },
            { "key": "TEST_FILE", "value": single_file },
            { "key": "TEST_API_TOKEN", "value": "sensitive-test-value" },
            { "key": "DBUS_SESSION_BUS_ADDRESS", "value": "unix:path=/run/user/1000/bus" }
        ]
    });
    let settings = GameSettings::from_map(settings.as_object().unwrap(), &home().to_string_lossy());
    let context = PlanContext::load(&DataPaths::at(data));
    let plan = build_plan_with_settings(&context, &SystemProbe, &game, None, &settings, &LaunchOptions::default());
    let process = plan.process().unwrap_or_else(|| panic!("{plan:?}"));
    assert!(process.sandboxed, "{plan:?}");
    let command = &process.command;
    let output = std::process::Command::new(&command.program)
        .args(&command.args)
        .envs(&command.env)
        .current_dir(command.cwd.as_deref().unwrap())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("SANDBOX_MATRIX_OK"));
    assert!(rw.join("write-allowed.txt").is_file());
    assert!(!game_dir.join("should-not-write.txt").exists());
    assert!(!ro.join("should-not-write.txt").exists());
    assert_eq!(std::fs::read_to_string(single_file).unwrap(), "readable-file");
    assert_eq!(std::fs::read_to_string(denied.join("secret.txt")).unwrap(), "denied");
}

#[test]
#[ignore]
fn a_game_in_the_sandbox_sees_only_what_it_is_given() {
    let Some(proton) = proton() else { panic!("set HERONITE_REAL_PROTON to a Proton folder") };
    let only = std::env::var("HERONITE_REAL_UMU").ok();
    for umu in [true, false] {
        if only.as_deref().is_none_or(|o| o == umu.to_string()) {
            run(&proton, umu);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn system_home_resolves_steam_links_and_keeps_prefix_helpers_writable() {
    use heronite_launch::probe::{FakeProbe, Probe};
    use heronite_launch::sandbox::{prelude, Owner, Request};
    use heronite_launch::SystemProbe;
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let library = dir.path().join("library");
    let prefix = home.join("Games/prefix");
    let game = prefix.join("drive_c/Game");
    let sdk = home.join("Steam/sdk64");
    for folder in [home.join(".steam"), sdk.clone(), library.join("prefix/drive_c/Game/tools")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    symlink(&sdk, home.join(".steam/sdk64")).unwrap();
    symlink(&library, home.join("Games")).unwrap();
    std::fs::write(sdk.join("client"), "steam").unwrap();
    let mut probe = FakeProbe::new(home.to_str().unwrap());
    probe.bwrap = SystemProbe.bwrap();
    let ctx = PlanContext::load(&DataPaths::at(dir.path().join("data")));
    let config = json!({
        "heroniteSandbox": {"enabled": true, "systemHome": true},
        "heroniteCompanions": [{"path": game.join("tools/helper.exe")}],
        "winePrefix": prefix
    });
    let s = GameSettings::from_map(config.as_object().unwrap(), home.to_str().unwrap());
    let env = [("STEAM_COMPAT_CLIENT_INSTALL_PATH".into(), home.join("Steam").to_str().unwrap().into())].into();
    let req = Request { folder: game.to_str(), env: Some(&env), ..Default::default() };
    let args = prelude(&ctx, &probe, &s, Owner::Prefix(&s.wine_prefix), &req).unwrap().unwrap();
    let result = std::process::Command::new(&args[0])
        .args(&args[1..])
        .args([
            "/bin/sh",
            "-ec",
            r#"
            test "$(cat "$HOME/.steam/sdk64/client")" = steam
            touch "$HOME/Games/prefix/drive_c/Game/state"
            touch "$HOME/Games/prefix/drive_c/Game/tools/state"
        "#,
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(game.join("state").is_file());
    assert!(game.join("tools/state").is_file());
}

#[cfg(target_os = "linux")]
#[test]
fn restrictions_follow_the_home_mount_when_home_is_a_symlink() {
    use heronite_launch::probe::{FakeProbe, Probe};
    use heronite_launch::sandbox::{prelude, Owner, Request};
    use heronite_launch::SystemProbe;
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home/user");
    let real = dir.path().join("var/home/user");
    for folder in ["Game", ".config", "Backup"] {
        std::fs::create_dir_all(real.join(folder)).unwrap();
        std::fs::write(real.join(folder).join("file"), "private").unwrap();
    }
    symlink(real.parent().unwrap(), home.parent().unwrap()).unwrap();
    let ctx = PlanContext::load(&DataPaths::at(dir.path().join("data")));
    let library = dir.path().join("library");
    symlink(real.join("Game"), &library).unwrap();
    for dir in ["secret", "readonly"] {
        std::fs::create_dir_all(real.join("Game").join(dir)).unwrap();
        std::fs::write(real.join("Game").join(dir).join("file"), "data").unwrap();
    }
    for (system, user, game) in [
        (true, &home, home.join("Game")),
        (true, &home, real.join("Game")),
        (true, &real, home.join("Game")),
        (false, &home, home.join("Game")),
        (false, &home, library.clone()),
    ] {
        let mut probe = FakeProbe::new(user.to_str().unwrap());
        probe.bwrap = SystemProbe.bwrap();
        probe.bins.insert("bash".into(), SystemProbe.which("bash").unwrap());
        let config = json!({
            "heroniteSandbox": {"enabled": true, "systemHome": system, "gameFolder": !system},
            "heroniteSandboxFilesystem": {
                "defaults": {"gameConfig": "denied"},
                "additionalPaths": [
                    {"path": home.join("Backup"), "access": "denied"},
                    {"path": real.join("Game/secret"), "access": "denied"},
                    {"path": real.join("Game/readonly"), "access": "readOnly"}
                ]
            }
        });
        let s = GameSettings::from_map(config.as_object().unwrap(), user.to_str().unwrap());
        let req = Request { folder: game.to_str(), ..Default::default() };
        let args = prelude(&ctx, &probe, &s, Owner::Game("test"), &req).unwrap().unwrap();
        let result = std::process::Command::new(&args[0])
            .args(&args[1..])
            .current_dir(&game)
            .env("GAME", &game)
            .env("SYSTEM_HOME", system.to_string())
            .args([
                "/bin/sh",
                "-ec",
                r#"
                test -f ./file
                for g in . "$GAME"; do
                    test -f "$g/file"
                    test ! -e "$g/secret/file"
                    test -f "$g/readonly/file"
                    if touch "$g/readonly/write" 2>/dev/null; then exit 14; fi
                done
                if [ "$SYSTEM_HOME" = true ]; then
                    test -f "$HOME/Game/file"
                    if touch "$HOME/Game/write" 2>/dev/null; then exit 15; fi
                else
                    touch "$GAME/write"
                fi
                test ! -e "$HOME/.config/file"
                test ! -e "$HOME/Backup/file"
                touch "$HOME/writable"
            "#,
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{user:?} {game:?} system={system}: {:?} {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
    }
    assert!(real.join("writable").is_file());
}
