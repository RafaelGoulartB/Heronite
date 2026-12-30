use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_data::game_actions::{TrackBy, Tracking};
use heronite_data::{json_store, DataPaths};
use heronite_launch::plan::{ClientHandoff, Handoff};
use heronite_launch::playtime_watch::SteamWaitConfig;
use heronite_launch::procs::{FakeProcs, Procs, Sig};
use heronite_launch::runtime::FakeSpawner;
use heronite_launch::steam::SteamLocator;
use heronite_launch::{Command, HandoffConfig, LaunchEvent, LaunchPlan, LaunchRequest, Launcher, LauncherConfig, ProcessPlan};

const PREFIX: &str = "/pfx/bnet";

fn fast_cfg() -> LauncherConfig {
    LauncherConfig {
        poll_interval: Duration::from_millis(10),
        kill_grace: Duration::from_millis(150),
        min_session_seconds: 0,
        // What ran for longer was the game, not a launcher.
        steam: SteamWaitConfig { pre_launcher: Duration::from_millis(400), ..Default::default() },
        record: true,
        handoff: HandoffConfig {
            client_wait: Duration::from_millis(900),
            client_gone: Duration::from_millis(100),
            client_settle: Duration::from_millis(300),
            client_close: Duration::from_millis(700),
            store_wait: Duration::from_millis(1500),
            ..Default::default()
        },
        focus: Default::default(),
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    launcher: Launcher,
    rx: Receiver<LaunchEvent>,
    spawner: Arc<FakeSpawner>,
    procs: Arc<FakeProcs>,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("heroic"));
    let home = dir.path().join("home");
    let steam = SteamLocator { home: home.clone(), steam_path: home.join(".steam/steam"), system_roots: vec![], platform_roots: vec![] };
    let (tx, rx) = channel();
    let spawner = Arc::new(FakeSpawner::new());
    let procs = Arc::new(FakeProcs::new());
    let launcher = Launcher::new(paths.clone(), steam, spawner.clone(), procs.clone(), fast_cfg(), tx);
    Rig { _dir: dir, paths, launcher, rx, spawner, procs }
}

fn command(program: &str, args: &[&str]) -> Command {
    Command { program: program.into(), args: args.iter().map(|s| s.to_string()).collect(), env: BTreeMap::new(), cwd: None }
}

fn client_plan() -> ProcessPlan {
    ProcessPlan {
        command: command("/umu", &["Battle.net.exe", "--exec=launch WoW"]),
        handoff: Some(Handoff {
            prefix: Some(PREFIX.into()),
            folder: None,
            client: Some(ClientHandoff {
                name: "Battle.net".into(),
                programs: vec!["battle.net.exe".into(), "agent.exe".into()],
                main: "battle.net.exe".into(),
                join: command("/umu", &["join", "Battle.net.exe", "--exec=launch WoW"]),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn launch(r: &Rig, plan: ProcessPlan) {
    let req = LaunchRequest {
        app_name: "wow".into(),
        runner: "sideload".into(),
        title: "World of Warcraft".into(),
        plan: LaunchPlan::Native(plan),
    };
    r.launcher.launch(req).unwrap();
}

fn next(rx: &Receiver<LaunchEvent>) -> LaunchEvent {
    rx.recv_timeout(Duration::from_secs(5)).expect("event")
}

fn next_after_waiting(rx: &Receiver<LaunchEvent>) -> LaunchEvent {
    loop {
        match next(rx) {
            LaunchEvent::Launching { .. } | LaunchEvent::Preparing { .. } => continue,
            ev => return ev,
        }
    }
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

fn running(r: &Rig, others: &[(u32, &str)]) {
    let mut all = vec![(800, "battle.net.exe"), (801, "agent.exe")];
    all.extend_from_slice(others);
    for (pid, name) in &all {
        r.procs.start(*pid, name, None);
    }
    r.procs.set_prefix_programs(&all);
}

fn nothing_played(r: &Rig) -> bool {
    !r.paths.timestamps().exists() && !r.paths.sessions().exists()
}

#[test]
fn the_session_starts_with_the_game_and_ends_after_it_while_the_client_stays() {
    let r = rig();
    let mut plan = client_plan();
    plan.keep_awake = Some(command("/bin/inhibit", &[]));
    launch(&r, plan);
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "wow".into() });
    let LaunchEvent::Preparing { message, cancellable, .. } = next(&r.rx) else { panic!() };
    assert_eq!((message.as_str(), cancellable), ("Waiting for Battle.net to start the game…", true));
    wait_until("the command", || !r.spawner.spawned().is_empty());
    assert_eq!(r.spawner.spawned()[0].args, ["Battle.net.exe", "--exec=launch WoW"]);

    running(&r, &[]);
    std::thread::sleep(Duration::from_millis(150));
    assert!(r.rx.try_recv().is_err(), "nothing to say yet");
    assert!(nothing_played(&r));
    assert_eq!(r.spawner.spawned().len(), 1, "no keep-awake lock before the game");

    let before_game = Instant::now();
    r.procs.start(900, "wow.exe", None);
    r.procs.set_prefix_programs(&[(800, "battle.net.exe"), (801, "agent.exe"), (900, "wow.exe")]);
    assert_eq!(next(&r.rx), LaunchEvent::Running { app_name: "wow".into(), pid: 900 });
    assert_eq!(r.launcher.pid_of("wow"), Some(900));
    wait_until("the lock", || r.spawner.spawned().len() == 2);
    assert!(r.paths.timestamps().exists(), "first played is written when the game shows up");
    let file = json_store::read_value(&r.paths.local_library().join("running.json")).unwrap();
    assert_eq!(file["sessions"]["wow"]["tracked"]["pid"], 900, "the next run of the app follows the game");

    r.spawner.finish(0, 0);
    std::thread::sleep(Duration::from_millis(150));
    assert!(r.launcher.is_running("wow"));

    let closed = Instant::now();
    r.procs.exit(900);
    let LaunchEvent::Exited { elapsed, exit, stopped, record, .. } = next(&r.rx) else { panic!() };
    let exited = Instant::now();
    assert!(closed.elapsed() >= Duration::from_millis(100), "a game restarting itself has a moment");
    let longest = exited.duration_since(before_game).saturating_sub(Duration::from_millis(90));
    assert!(elapsed >= Duration::from_millis(140) && elapsed <= longest, "{elapsed:?} > {longest:?}");
    assert!(!stopped && exit.is_none() && record.is_some());
    assert!(!r.launcher.is_running("wow"));
    assert!(r.spawner.handle(1).unwrap().lock().unwrap().terminated, "the lock goes with the game");
    let client = r.spawner.handle(0).unwrap();
    assert!(!client.lock().unwrap().terminated && !client.lock().unwrap().killed);
    assert!(r.procs.signals().is_empty());
    let file = json_store::read_value(&r.paths.local_library().join("running.json")).unwrap();
    assert!(file["sessions"].get("wow").is_none());
}

#[test]
fn a_client_that_already_runs_is_asked_instead_of_started() {
    let r = rig();
    running(&r, &[]);
    launch(&r, client_plan());
    wait_until("the request", || !r.spawner.spawned().is_empty());
    assert_eq!(r.spawner.spawned()[0].args, ["join", "Battle.net.exe", "--exec=launch WoW"]);
    r.spawner.finish(0, 0);
    std::thread::sleep(Duration::from_millis(100));
    assert!(r.launcher.is_running("wow"), "the client is still open: the game is awaited");
    r.procs.start(900, "wow.exe", None);
    r.procs.set_prefix_programs(&[(800, "battle.net.exe"), (900, "wow.exe")]);
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { pid: 900, .. }));
    r.procs.exit(900);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { stopped: false, .. }));
}

/// An Epic game another store starts: a mod tool open in its folder is not the game.
#[test]
fn a_program_of_the_folder_open_before_a_linked_game_is_not_the_game() {
    let r = rig();
    let plan = ProcessPlan { ask_legendary: true, ..client_plan() };
    running(&r, &[(850, "modtool.exe")]);
    launch(&r, plan);
    wait_until("the request", || !r.spawner.spawned().is_empty());
    r.spawner.finish(0, 0);
    std::thread::sleep(Duration::from_millis(150));
    assert!(nothing_played(&r));
    running(&r, &[(850, "modtool.exe"), (900, "game.exe")]);
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { pid: 900, .. }));
    r.procs.exit(900);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { stopped: false, .. }));
}

#[test]
fn a_linked_epic_game_keeps_the_preflight_locks_and_uploads_after_the_client_handoff() {
    use std::io::Read;
    use std::sync::Mutex;

    use heronite_launch::cloud::{self, Files, Game, Mode, Outcome, Provider, Request, Vault};
    use heronite_launch::net::FakeNet;
    use heronite_launch::plan::CloudSaves;
    use heronite_launch::prepare::CloudSync;
    use heronite_launch::runtime::PrepServices;

    struct Store {
        paths: DataPaths,
        save: Mutex<Option<Vec<u8>>>,
    }
    impl Provider for &Store {
        fn revision(&mut self) -> anyhow::Result<String> {
            cloud::fingerprint(&*self.save.lock().unwrap())
        }

        fn download(&self, vault: &Vault, _: &dyn Fn() -> anyhow::Result<()>) -> anyhow::Result<Files> {
            let mut files = Files::new();
            if let Some(data) = &*self.save.lock().unwrap() {
                files.insert("saves/game.dat".into(), vault.put(data.as_slice(), None)?);
            }
            Ok(files)
        }

        fn upload(
            &mut self,
            vault: &Vault,
            pc: &Files,
            _: &Files,
            _: &dyn Fn() -> anyhow::Result<()>,
            commit: &dyn Fn() -> anyhow::Result<()>,
        ) -> anyhow::Result<()> {
            let mut data = Vec::new();
            vault.open_copy(&pc["saves/game.dat"])?.read_to_end(&mut data)?;
            commit()?;
            *self.save.lock().unwrap() = Some(data);
            Ok(())
        }
    }
    impl CloudSync for Store {
        fn sync(&self, app: &str, saves: &CloudSaves, mode: Mode, _: &dyn Fn() -> bool) -> anyhow::Result<Outcome> {
            let game = Game {
                paths: &self.paths,
                runner: &saves.runner,
                app,
                account: "player",
                scope: "test",
                folders: [("saves".into(), saves.path.clone().into())].into(),
                locations_current: &|| true,
                include: &|_| true,
            };
            let request = Request { mode, session: Some(&saves.session), ask: &|_| unreachable!(), check: &|| Ok(()) };
            game.run(&request, || Ok(self))
        }
    }
    let r = rig();
    let store = Arc::new(Store { paths: r.paths.clone(), save: Mutex::default() });
    r.launcher.set_prep_services(PrepServices { net: Arc::new(FakeNet::online()), cloud: Some(store.clone()), ..Default::default() });
    let folder = r._dir.path().join("saves");
    std::fs::create_dir(&folder).unwrap();
    let mut plan = ProcessPlan { ask_legendary: true, ..client_plan() };
    plan.prep.cloud_saves = Some(CloudSaves::new("legendary", folder.to_str().unwrap()));
    let req = LaunchRequest {
        app_name: "linked".into(),
        runner: "legendary".into(),
        title: "Linked game".into(),
        plan: LaunchPlan::Legendary { app_name: "linked".into(), process: plan },
    };
    r.launcher.launch(req).unwrap();
    wait_until("the request", || !r.spawner.spawned().is_empty());
    r.spawner.finish(0, 0);
    running(&r, &[(900, "game.exe")]);
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { pid: 900, .. }));
    assert!(cloud::game_lock(&r.paths, "legendary", "linked").is_err());
    std::fs::write(folder.join("game.dat"), b"after play").unwrap();
    r.procs.exit(900);
    loop {
        match next(&r.rx) {
            LaunchEvent::Status { warning, message, .. } => assert!(!warning, "{message}"),
            LaunchEvent::Exited { stopped: false, .. } => break,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(store.save.lock().unwrap().as_deref(), Some(b"after play".as_slice()));
    let _game = cloud::game_lock(&r.paths, "legendary", "linked").unwrap();
    let saves = CloudSaves::new("legendary", folder.to_str().unwrap());
    assert_eq!(store.sync("linked", &saves, Mode::Both, &|| false).unwrap(), Outcome::Verified);
}

/// The same game: its store starts it again some time after its first program closed, and it leaves its
/// crash reporter open.
#[test]
fn a_linked_game_its_store_starts_again_is_one_session_without_the_wait() {
    let r = rig();
    let mut plan = ProcessPlan { ask_legendary: true, ..client_plan() };
    plan.handoff.as_mut().unwrap().folder = Some("/games/FC3".into());
    launch(&r, plan);
    wait_until("the request", || !r.spawner.spawned().is_empty());
    r.spawner.finish(0, 0);
    running(&r, &[(900, "farcry3.exe")]);
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { pid: 900, .. }));
    let began = Instant::now();
    r.procs.exit(900);
    // Longer than a game that closed is waited for.
    std::thread::sleep(Duration::from_millis(500));
    assert!(r.launcher.is_running("wow"));
    running(&r, &[(901, "farcry3.exe"), (902, "CrashReportClient.exe")]);
    let found = |r: &Rig| {
        let file = json_store::read_value(&r.paths.local_library().join("running.json")).unwrap();
        file["sessions"]["wow"]["tracked"]["found"][0][0].as_u64()
    };
    wait_until("the new program written down", || found(&r) == Some(901));
    std::thread::sleep(Duration::from_millis(500));
    r.procs.exit(901);
    let LaunchEvent::Exited { elapsed, .. } = next(&r.rx) else { panic!() };
    assert!(elapsed >= Duration::from_millis(300) && elapsed + Duration::from_millis(400) < began.elapsed(), "{elapsed:?}");
}

/// "Only the program Heronite starts", for a game a client starts: the first program of the game.
#[test]
fn only_the_first_program_a_client_starts_is_the_game_when_the_user_says_so() {
    let r = rig();
    let mut plan = client_plan();
    plan.tracking = Tracking { by: TrackBy::Started, ..Default::default() };
    launch(&r, plan);
    running(&r, &[(900, "wow.exe")]);
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { pid: 900, .. }));
    running(&r, &[(900, "wow.exe"), (901, "wowvoice.exe")]);
    std::thread::sleep(Duration::from_millis(100));
    r.procs.exit(900);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { stopped: false, .. }));
    assert!(r.procs.is_alive(901));
}

/// Nor is a mod editor opened from its folder while it was played.
#[test]
fn a_mod_editor_opened_beside_a_linked_game_is_not_the_game() {
    let r = rig();
    let mut plan = ProcessPlan { ask_legendary: true, ..client_plan() };
    plan.handoff.as_mut().unwrap().folder = Some("/games/FC3".into());
    launch(&r, plan);
    wait_until("the request", || !r.spawner.spawned().is_empty());
    r.spawner.finish(0, 0);
    running(&r, &[(900, "farcry3.exe")]);
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { pid: 900, .. }));
    std::thread::sleep(Duration::from_millis(500));
    running(&r, &[(900, "farcry3.exe"), (901, "editor.exe")]);
    std::thread::sleep(Duration::from_millis(200));
    r.procs.exit(900);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(r.procs.signals().is_empty());
}

#[test]
fn stopping_signals_only_the_game() {
    let r = rig();
    launch(&r, client_plan());
    running(&r, &[(900, "wow.exe"), (901, "wowvoice.exe")]);
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { pid: 900, .. }));
    assert!(r.launcher.stop("wow"));
    wait_until("the game to be asked to close", || r.procs.signals().len() >= 2);
    let mut asked = r.procs.signals();
    asked.sort_by_key(|(pid, _)| *pid);
    assert_eq!(asked, [(900, Sig::Term), (901, Sig::Term)]);
    r.procs.exit(900);
    r.procs.exit(901);
    let LaunchEvent::Exited { stopped, record, .. } = next(&r.rx) else { panic!() };
    assert!(stopped && record.is_some(), "what was played is kept");
    let client = r.spawner.handle(0).unwrap();
    assert!(!client.lock().unwrap().terminated && !client.lock().unwrap().killed);

    let r = rig();
    launch(&r, client_plan());
    running(&r, &[(900, "wow.exe")]);
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { .. }));
    r.launcher.stop("wow");
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { stopped: true, .. }));
    let signals = r.procs.signals();
    assert!(signals.contains(&(900, Sig::Term)) && signals.contains(&(900, Sig::Kill)), "{signals:?}");
    assert!(signals.iter().all(|(pid, _)| *pid == 900), "{signals:?}");
    assert!(!r.spawner.handle(0).unwrap().lock().unwrap().killed);
}

#[test]
fn only_what_runs_from_the_game_folder_is_the_game() {
    use heronite_launch::procs::WinProgram;
    let r = rig();
    let mut plan = client_plan();
    plan.handoff.as_mut().unwrap().folder = Some(format!("{PREFIX}/drive_c/Program Files (x86)/World of Warcraft"));
    launch(&r, plan);
    wait_until("the command", || !r.spawner.spawned().is_empty());
    let program = |pid: u32, name: &str, path: &str| WinProgram { pid, name: name.into(), path: path.into(), from_folder: false };
    let client = program(800, "battle.net.exe", "C:\\Program Files (x86)\\Battle.net\\Battle.net.exe");
    let redist = program(850, "vc_redist.x64.exe", "C:\\ProgramData\\Battle.net\\Setup\\vc_redist.x64.exe");
    for p in [&client, &redist] {
        r.procs.start(p.pid, &p.name, None);
    }
    r.procs.set_win_programs(vec![client.clone(), redist.clone()]);
    std::thread::sleep(Duration::from_millis(150));
    assert!(r.launcher.pid_of("wow").is_none_or(|pid| pid != 850), "the installer is not the game");

    let wow = program(900, "wow.exe", "C:\\Program Files (x86)\\World of Warcraft\\_retail_\\Wow.exe");
    r.procs.start(900, "wow.exe", None);
    r.procs.set_win_programs(vec![client, redist, wow]);
    assert_eq!(next_after_waiting(&r.rx), LaunchEvent::Running { app_name: "wow".into(), pid: 900 });
    r.launcher.stop("wow");
}

const MARK_VAR: &str = heronite_launch::client_game::MARK_VAR;

/// A game with settings of its own (`mark`), or with the client's alone, of a client that can be
/// closed.
fn plan_marked(mark: Option<&str>) -> ProcessPlan {
    let mut plan = client_plan();
    let client = plan.handoff.as_mut().unwrap().client.as_mut().unwrap();
    client.mark = mark.map(str::to_owned);
    client.close = Some(command("/wineserver", &["-k"]));
    plan
}

fn preparing(rx: &Receiver<LaunchEvent>) -> Vec<String> {
    let mut seen = Vec::new();
    while let Ok(event) = rx.recv_timeout(Duration::from_millis(100)) {
        match event {
            LaunchEvent::Preparing { message, .. } => seen.push(message),
            LaunchEvent::Launching { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    seen
}

#[test]
fn a_client_running_with_other_settings_than_the_games_starts_again() {
    for (started_with, wanted) in [(None, Some("aa11")), (Some("aa11"), Some("bb22")), (Some("aa11"), None)] {
        let r = rig();
        running(&r, &[]);
        if let Some(mark) = started_with {
            r.procs.set_env_var(800, MARK_VAR, mark);
        }
        launch(&r, plan_marked(wanted));
        wait_until("the close", || !r.spawner.spawned().is_empty());
        assert_eq!(r.spawner.spawned()[0].args, ["-k"], "{started_with:?} -> {wanted:?}");
        assert!(preparing(&r.rx).contains(&"Restarting Battle.net to use this game's settings…".to_string()));
        assert_eq!(r.spawner.spawned().len(), 1, "not started while it still closes");

        r.spawner.finish(0, 0);
        r.procs.exit(800);
        r.procs.exit(801);
        wait_until("the start", || r.spawner.spawned().len() == 2);
        assert_eq!(r.spawner.spawned()[1].args, ["Battle.net.exe", "--exec=launch WoW"]);
        r.procs.start(810, "battle.net.exe", None);
        r.procs.start(900, "wow.exe", None);
        r.procs.set_prefix_programs(&[(810, "battle.net.exe"), (900, "wow.exe")]);
        assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Running { pid: 900, .. }));
        r.procs.exit(900);
        assert!(matches!(next(&r.rx), LaunchEvent::Exited { stopped: false, .. }));
    }
}

#[test]
fn a_client_running_with_the_games_settings_is_asked() {
    // The mark of the client's main program counts; without one, another of its programs'.
    for holder in [800, 801] {
        let r = rig();
        running(&r, &[]);
        r.procs.set_env_var(holder, MARK_VAR, "aa11");
        launch(&r, plan_marked(Some("aa11")));
        wait_until("the request", || !r.spawner.spawned().is_empty());
        assert_eq!(r.spawner.spawned()[0].args, ["join", "Battle.net.exe", "--exec=launch WoW"]);
        r.launcher.stop("wow");
    }
    let r = rig();
    running(&r, &[]);
    launch(&r, plan_marked(None));
    wait_until("the request", || !r.spawner.spawned().is_empty());
    assert_eq!(r.spawner.spawned()[0].args[0], "join", "the client's settings alone on both sides");
    r.launcher.stop("wow");
}

#[test]
fn a_client_with_a_game_running_is_not_closed_for_another_games_settings() {
    let r = rig();
    running(&r, &[(950, "sc2.exe")]);
    launch(&r, plan_marked(Some("aa11")));
    let LaunchEvent::Error { message: error, .. } = next_after_waiting(&r.rx) else { panic!() };
    assert_eq!(error, "Battle.net has to start again to use this game's settings. Close the game it is running first.");
    assert!(r.spawner.spawned().is_empty() && r.procs.signals().is_empty());
    assert!(nothing_played(&r));
}

#[test]
fn a_client_that_does_not_close_fails_the_launch_and_stopping_gives_up_at_once() {
    let r = rig();
    running(&r, &[]);
    launch(&r, plan_marked(Some("aa11")));
    let LaunchEvent::Error { message: error, .. } = next_after_waiting(&r.rx) else { panic!() };
    assert_eq!(error, "Battle.net did not close in time");
    assert_eq!(r.spawner.spawned().len(), 1, "the client was not started over one still open");

    let r = rig();
    running(&r, &[]);
    launch(&r, plan_marked(Some("aa11")));
    wait_until("the close", || !r.spawner.spawned().is_empty());
    r.launcher.stop("wow");
    assert!(matches!(next_after_waiting(&r.rx), LaunchEvent::Exited { stopped: true, .. } | LaunchEvent::Error { .. }));
    assert_eq!(r.spawner.spawned().len(), 1);
}
