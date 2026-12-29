use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;

use heronite_data::models::{GameInfo, InstallInfo};
use heronite_data::DataPaths;
use heronite_launch::cloud::{Mode, Outcome};
use heronite_launch::net::FakeNet;
use heronite_launch::plan::{LaunchOptions, PlanContext};
use heronite_launch::prepare::CloudSync;
use heronite_launch::procs::SystemProcs;
use heronite_launch::runtime::PrepServices;
use heronite_launch::settings::{GameSettings, GlobalSettings};
use heronite_launch::steam::SteamLocator;
use heronite_launch::{
    build_plan_with_settings, LaunchEvent, LaunchPlan, LaunchRequest, Launcher, LauncherConfig, SystemProbe, SystemSpawner,
};
use serde_json::json;

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

struct LoggingCloud(PathBuf);
impl CloudSync for LoggingCloud {
    fn sync(&self, app: &str, saves: &heronite_launch::plan::CloudSaves, mode: Mode, _: &dyn Fn() -> bool) -> anyhow::Result<Outcome> {
        let path = &saves.path;
        use std::io::Write;
        let mut f = fs::OpenOptions::new().create(true).append(true).open(&self.0).unwrap();
        writeln!(f, "cloud {app} {mode:?} {path}").unwrap();
        Ok(Outcome::Verified)
    }
}

struct Rig {
    root: PathBuf,
    _dir: tempfile::TempDir,
    paths: DataPaths,
    plan: LaunchPlan,
    log: PathBuf,
}

fn rig(skip_version_check: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let paths = DataPaths::at(root.join("heroic"));
    let log = root.join("calls.log");
    let prefix = root.join("pfx");
    let install = root.join("games/Control");
    fs::create_dir_all(&install).unwrap();

    let wine = root.join("w/bin/wine");
    script(
        &wine,
        &format!(
            r#"printf '%s\n' "wine $* prefix=$WINEPREFIX" >> "{log}"
if [ "$1" = wineboot ] && [ "$2" = --init ]; then
  mkdir -p "$WINEPREFIX/drive_c/windows/system32" "$WINEPREFIX/drive_c/windows/syswow64" "$WINEPREFIX/dosdevices"
  touch "$WINEPREFIX/system.reg" "$WINEPREFIX/user.reg" "$WINEPREFIX/userdef.reg" "$WINEPREFIX/.update-timestamp"
fi"#,
            log = log.display()
        ),
    );
    script(&root.join("w/bin/wineserver"), &format!("printf '%s\\n' \"wineserver $*\" >> \"{}\"", log.display()));
    let legendary = root.join("lg/legendary");
    script(&legendary, &format!("printf '%s\\n' \"legendary $*\" >> \"{}\"; sleep 0.2", log.display()));

    let release = paths.tools_dir().join("dxvk/dxvk-9");
    for d in ["x32", "x64"] {
        fs::create_dir_all(release.join(d)).unwrap();
        fs::write(release.join(d).join("d3d11.dll"), d).unwrap();
    }
    fs::write(paths.tools_dir().join("dxvk/latest_dxvk"), "dxvk-9").unwrap();

    let mut defaults = serde_json::Map::new();
    defaults.insert("altLegendaryBin".into(), json!(legendary.to_str().unwrap()));
    let mut ctx = PlanContext::load(&paths);
    ctx.global = GlobalSettings::from_defaults(defaults);
    ctx.ui_language = Some("en".into());

    let settings = GameSettings::from_map(
        json!({
            "wineVersion": {"bin": wine.to_str().unwrap(), "name": "Wine", "type": "wine"},
            "winePrefix": prefix.to_str().unwrap(),
            "autoInstallDxvk": true,
            "autoSyncSaves": true,
            "savesPath": "/saves/Control",
        })
        .as_object()
        .unwrap(),
        root.to_str().unwrap(),
    );
    let game = GameInfo {
        runner: "legendary".into(),
        app_name: "Calluna".into(),
        title: "Control".into(),
        is_installed: true,
        install: InstallInfo {
            install_path: Some(install.to_string_lossy().into_owned()),
            platform: Some("Windows".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let offline = LaunchOptions { offline: true, ..Default::default() };
    let plan = build_plan_with_settings(&ctx, &SystemProbe, &game, None, &settings, &offline);
    assert!(plan.process().unwrap().prep.cloud_saves.is_none());
    let opts = LaunchOptions { skip_version_check, ..Default::default() };
    let plan = build_plan_with_settings(&ctx, &SystemProbe, &game, None, &settings, &opts);
    assert!(matches!(plan, LaunchPlan::Legendary { .. }), "{plan:?}");
    Rig { root, _dir: dir, paths, plan, log }
}

fn run(r: &Rig) -> (Vec<LaunchEvent>, Vec<String>) {
    let (tx, rx) = channel();
    let home = r.root.join("home");
    let steam = SteamLocator {
        home: home.clone(),
        steam_path: home.join(".steam/steam"),
        system_roots: vec![],
        platform_roots: vec![home.join(".steam/steam")],
    };
    let cfg = LauncherConfig { poll_interval: Duration::from_millis(10), min_session_seconds: 0, ..Default::default() };
    let procs = Arc::new(SystemProcs);
    let launcher = Launcher::new(r.paths.clone(), steam, Arc::new(SystemSpawner::new(procs.clone())), procs, cfg, tx);
    launcher.set_prep_services(PrepServices {
        probe: Arc::new(SystemProbe),
        net: Arc::new(FakeNet::online()),
        cloud: Some(Arc::new(LoggingCloud(r.log.clone()))),
        gpu_registry: Arc::new(heronite_launch::gpu::preference::FakeRegistry::default()),
    });
    launcher
        .launch(LaunchRequest { app_name: "Calluna".into(), runner: "legendary".into(), title: "Control".into(), plan: r.plan.clone() })
        .unwrap();
    let mut events = Vec::new();
    loop {
        let ev = rx.recv_timeout(Duration::from_secs(20)).expect("launch events");
        let done = matches!(ev, LaunchEvent::Exited { .. } | LaunchEvent::Error { .. });
        events.push(ev);
        if done {
            break;
        }
    }
    let log = fs::read_to_string(&r.log).unwrap_or_default().lines().map(str::to_string).collect();
    (events, log)
}

#[test]
fn an_epic_launch_prepares_everything_in_heroics_order() {
    let r = rig(false);
    let (events, log) = run(&r);
    assert!(matches!(events.last(), Some(LaunchEvent::Exited { .. })), "{events:?}");

    let kinds: Vec<&str> = log
        .iter()
        .map(|l| {
            if l.starts_with("cloud") {
                if l.contains("BeforePlay") {
                    "saves-down"
                } else {
                    "saves-up"
                }
            } else if l.starts_with("wine wineboot") {
                "prefix"
            } else if l.starts_with("wine reg add HKEY_CLASSES_ROOT") {
                "epic-setup"
            } else if l.starts_with("wine reg add") {
                "override"
            } else if l.starts_with("legendary") {
                "game"
            } else if l.starts_with("wineserver") {
                "wineserver"
            } else {
                "?"
            }
        })
        .collect();
    assert_eq!(kinds, ["prefix", "wineserver", "saves-down", "epic-setup", "override", "game", "saves-up"], "{log:#?}");
    assert_eq!(fs::read_to_string(r.root.join("pfx/installed_games")).unwrap(), r#"["Calluna"]"#);
    assert_eq!(log[2], "cloud Calluna BeforePlay /saves/Control".to_string());
    assert!(log.last().unwrap().contains("AfterPlay"));

    let pfx = r.root.join("pfx");
    assert_eq!(fs::read_to_string(pfx.join("current_dxvk")).unwrap(), "dxvk-9");
    assert!(pfx.join("drive_c/windows/system32/d3d11.dll").exists());
    assert!(pfx.join("drive_c/windows/syswow64/d3d11.dll").exists());

    let game = log.iter().find(|l| l.starts_with("legendary")).unwrap();
    assert!(game.starts_with("legendary launch Calluna"), "{game}");
    assert!(game.contains("--wine ") && !game.contains("--skip-version-check"), "{game}");

    let messages: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            LaunchEvent::Status { message, .. } | LaunchEvent::Preparing { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        messages,
        [
            "Preparing prefix...",
            "Checking cloud saves...",
            "Installing Redistributables (EPIC)",
            "Installing DXVK in the prefix...",
            "Checking cloud saves..."
        ]
    );
    let steps: Vec<(&str, bool)> = events
        .iter()
        .filter_map(|e| match e {
            LaunchEvent::Preparing { message, cancellable, .. } => Some((message.as_str(), *cancellable)),
            _ => None,
        })
        .collect();
    assert_eq!(steps[1], ("Checking cloud saves...", true));
    assert!(steps[1..].iter().all(|(_, c)| *c), "{steps:?}");
    assert!(events.iter().any(|e| matches!(e, LaunchEvent::Status { message, .. } if message == "Checking cloud saves...")));
}
