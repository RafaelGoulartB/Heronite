//! Everything Heroic does around a launch besides running the game (port of the relevant parts of
//! `prepareLaunch`, `prepareWineLaunch` and `launchEventCallback` in `backend/launcher.ts`):

use std::time::{Duration, Instant};

use heronite_data::DataPaths;
use heronite_i18n::tr;

use crate::cloud::{Blocked, Mode, Outcome};
use crate::dxvk::{self, Action, WineRunner};
use crate::net::{Net, CANCELLED};
use crate::plan::{CloudSaves, PlanContext, PrepSpec};
use crate::probe::Probe;
use crate::runtime::Spawner;
use crate::runtimes::{self, Runtime};
use crate::settings::GameSettings;
use crate::tools::{self, Tool};
use crate::wine_tools::wine_command;

/// Something worth telling the user while a launch is being prepared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// What the user reads, in the interface language.
    pub message: String,
    /// The same in English: the game log and the app log stay in English.
    pub log: String,
    /// Something failed (the launch carries on) rather than plain progress.
    pub warning: bool,
    /// The step must not be interrupted (see [`crate::LaunchEvent::Preparing`]).
    pub uncancellable: bool,
}

impl Notice {
    pub fn info(log: impl Into<String>, message: impl Into<String>) -> Self {
        Self { log: log.into(), message: message.into(), warning: false, uncancellable: false }
    }
    pub fn warn(log: impl Into<String>, message: impl Into<String>) -> Self {
        Self { log: log.into(), message: message.into(), warning: true, uncancellable: false }
    }
    pub fn uncancellable(self) -> Self {
        Self { uncancellable: true, ..self }
    }
}

/// The app supplies the store adapters and asks the player from its window.
pub trait CloudSync: Send + Sync {
    /// Read local settings only, even if the network check has failed or sync is disabled.
    fn local_scope(&self, _runner: &str, _app: &str) -> Option<crate::cloud::LocalScope> {
        None
    }

    fn sync(&self, app: &str, saves: &CloudSaves, mode: Mode, cancel: &dyn Fn() -> bool) -> anyhow::Result<Outcome>;
}

/// How a preparation step ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flow {
    Go,
    /// The user stopped the launch meanwhile.
    Cancelled,
    /// The launch cannot continue.
    Fail(Notice),
}

/// What preparing a launch can use.
pub struct Prep<'a> {
    pub paths: &'a DataPaths,
    pub probe: &'a dyn Probe,
    pub net: &'a dyn Net,
    pub spawner: &'a dyn Spawner,
    pub cloud: Option<&'a dyn CloudSync>,
    pub cancel: &'a dyn Fn() -> bool,
    pub notify: &'a dyn Fn(Notice),
}

const STOP_GRACE: Duration = Duration::from_secs(2);

/// Runs `cmd` and waits for it (killing it after `timeout` or on cancel).
pub fn run_wait(spawner: &dyn Spawner, cmd: &crate::plan::Command, timeout: Duration, cancel: &dyn Fn() -> bool) -> bool {
    if cancel() {
        return false;
    }
    let mut handle = match spawner.spawn(cmd, None) {
        Ok(h) => h,
        Err(e) => {
            log::warn!("{}: {e}", cmd.display());
            return false;
        }
    };
    let deadline = Instant::now() + timeout;
    loop {
        match handle.poll() {
            Ok(None) => {}
            Ok(Some(info)) => return info.code == Some(0),
            Err(_) => return false,
        }
        if cancel() || Instant::now() > deadline {
            // An installer (msiexec, vcredist) gets a moment to stop cleanly.
            handle.terminate();
            let grace = Instant::now() + STOP_GRACE;
            while Instant::now() < grace && matches!(handle.poll(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(20));
            }
            handle.kill();
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct PrefixRunner<'a> {
    ctx: &'a PlanContext,
    prep: &'a Prep<'a>,
    settings: &'a GameSettings,
}

impl WineRunner for PrefixRunner<'_> {
    fn run(&self, parts: &[String]) -> bool {
        match wine_command(self.ctx, self.prep.probe, self.settings, parts.to_vec()) {
            Ok(cmd) => run_wait(self.prep.spawner, &cmd, Duration::from_secs(120), self.prep.cancel),
            Err(e) => {
                log::warn!("wine command {parts:?}: {e}");
                false
            }
        }
    }
}

impl Prep<'_> {
    pub(crate) fn notice(&self, n: Notice) {
        if n.warning {
            log::warn!("{}", n.log);
        } else {
            log::info!("{}", n.log);
        }
        (self.notify)(n);
    }

    pub(crate) fn sync_saves(&self, app: &str, spec: &PrepSpec, mode: Mode) -> Flow {
        let (Some(cloud), Some(saves)) = (self.cloud, &spec.cloud_saves) else { return Flow::Go };
        if (self.cancel)() {
            return Flow::Cancelled;
        }
        if !self.net.is_online() {
            log::info!("offline, skipping cloud saves of {app}");
            return Flow::Go;
        }
        self.notice(Notice::info("Checking cloud saves...", tr!("Checking cloud saves...")));
        match cloud.sync(app, saves, mode, self.cancel) {
            _ if (self.cancel)() => return Flow::Cancelled,
            Ok(Outcome::Deferred) => {
                self.notice(Notice::warn("Cloud saves deferred", tr!("Sync paused. Open Cloud saves in game settings to choose a copy.")));
                if mode == Mode::BeforePlay {
                    return Flow::Cancelled;
                }
            }
            Ok(Outcome::Verified) => log::info!("verified cloud saves of {app}"),
            Ok(Outcome::CopiedFolders) => {
                self.notice(Notice::warn(
                    "Copied missing save folders",
                    tr!("Folders copied. Sync again to review the remaining differences."),
                ));
                if mode == Mode::BeforePlay {
                    return Flow::Cancelled;
                }
            }
            Ok(_) => log::info!("skipped cloud transfer for {app}"),
            Err(e) => {
                let warning = Notice::warn(format!("Cloud saves failed: {e:#}"), tr!("Cloud saves failed: {error}", error = e.to_string()));
                if mode == Mode::BeforePlay && e.is::<Blocked>() {
                    return Flow::Fail(warning);
                }
                self.notice(warning);
            }
        }
        Flow::Go
    }

    /// Before the prefix is created: umu, MAKO and the game's ReShade DLL.
    pub fn before_prefix(&self, app_name: &str, spec: &PrepSpec) -> Flow {
        self.recover_reshade(app_name);
        if spec.umu {
            if let Err(e) = self.ensure_umu() {
                if e == CANCELLED {
                    return Flow::Cancelled;
                }
                return Flow::Fail(Notice::warn(
                    format!(
                        "The umu runtime is not installed and could not be downloaded ({e}). \
                         Enable \"Disable UMU\" in the game's settings to run Proton directly"
                    ),
                    tr!(
                        "The umu runtime is not installed and could not be downloaded ({error}). Enable \"Disable UMU\" in the game's settings to run Proton directly",
                        error = e
                    ),
                ));
            }
        }
        if spec.mako {
            if let Err(e) = self.ensure_mako() {
                if e == CANCELLED {
                    return Flow::Cancelled;
                }
                return Flow::Fail(Notice::warn(
                    format!("Frame generation could not be downloaded ({e}). Try again when online, or turn frame generation off in the game's settings"),
                    tr!(
                        "Frame generation could not be downloaded ({error}). Try again when online, or turn frame generation off in the game's settings",
                        error = e
                    ),
                ));
            }
        }
        Flow::Go
    }

    fn ensure_mako(&self) -> Result<(), String> {
        if crate::mako::installed(self.paths).is_none() {
            self.notice(Notice::info("Downloading MAKO frame generation...", tr!("Downloading MAKO frame generation...")));
        }
        crate::mako::ensure(self.paths, self.net, self.cancel).map(|_| ())
    }

    fn recover_reshade(&self, app_name: &str) {
        use crate::reshade::manage::{recover, Recovery};
        let notice = match recover(self.paths, app_name) {
            None => return,
            Some(Recovery::Restored { version }) => Notice::info(
                format!("ReShade {version} was missing and is back in place"),
                tr!("ReShade {version} was missing and is back in place", version),
            ),
            Some(Recovery::Blocked { path }) => {
                let path = path.display().to_string();
                Notice::warn(
                    format!("ReShade is switched off: {path} is another program's DLL"),
                    tr!("ReShade is switched off: {path} is another program's DLL", path),
                )
            }
            Some(Recovery::Lost { version, error }) => {
                let why = error.unwrap_or_else(|| "not in the cache".into());
                Notice::warn(
                    format!("ReShade {version} is missing ({why}); the game starts without it"),
                    tr!("ReShade {version} is missing ({why}); the game starts without it", version, why),
                )
            }
        };
        self.notice(notice);
    }

    fn ensure_umu(&self) -> Result<(), String> {
        let script = runtimes::umu_script(self.paths);
        if self.probe.exists(&script.to_string_lossy()) {
            return Ok(());
        }
        if !self.net.is_online() {
            return Err("no internet connection".into());
        }
        self.notice(Notice::info("Downloading the umu runtime...", tr!("Downloading the umu runtime...")));
        runtimes::download(self.paths, self.net, Runtime::Umu, self.cancel)
    }

    /// After the prefix exists: DXVK & co.
    pub fn after_prefix(&self, spec: &PrepSpec) -> Flow {
        let Some(settings) = &spec.wine else { return Flow::Go };
        let ctx = PlanContext::load(self.paths);
        crate::shared_folders::map_for(settings);

        if settings.wine_version.kind == "wine" {
            let wanted = [
                (settings.auto_install_dxvk, Tool::Dxvk),
                (settings.auto_install_dxvk_nvapi, Tool::DxvkNvapi),
                (settings.auto_install_vkd3d, Tool::Vkd3d),
            ];
            for (_, tool) in wanted.iter().filter(|(on, _)| *on) {
                if (self.cancel)() {
                    return Flow::Cancelled;
                }
                match self.toggle_tool(&ctx, settings, *tool, Action::Install) {
                    Ok(dxvk::Outcome::Skipped(why)) => log::info!("{} not installed: {why}", tool.label()),
                    Ok(_) => {}
                    Err(e) if e == CANCELLED => return Flow::Cancelled,
                    Err(e) => self.notice(Notice::warn(
                        format!("Could not install {}: {e}", tool.label()),
                        tr!("Could not install {tool}: {error}", tool = tool.label(), error = e),
                    )),
                }
            }
        }

        for (on, rt) in [(settings.eac_runtime, Runtime::Eac), (settings.battleye_runtime, Runtime::BattlEye)] {
            if !on || (self.cancel)() {
                continue;
            }
            if runtimes::needs_download(self.paths, self.net, rt) {
                self.notice(Notice::info(
                    format!("Downloading the {}...", rt.label()),
                    tr!("Downloading the {runtime}...", runtime = rt.label()),
                ));
                match runtimes::download(self.paths, self.net, rt, self.cancel) {
                    Ok(()) => {}
                    Err(e) if e == CANCELLED => return Flow::Cancelled,
                    Err(e) => self.notice(Notice::warn(
                        format!("Could not install the {}: {e}", rt.label()),
                        tr!("Could not install the {runtime}: {error}", runtime = rt.label(), error = e),
                    )),
                }
            }
        }
        Flow::Go
    }

    /// `DXVK.installRemove`: installs `tool` into (or removes it from) the prefix of `settings`.
    pub fn toggle_tool(&self, ctx: &PlanContext, settings: &GameSettings, tool: Tool, action: Action) -> Result<dxvk::Outcome, String> {
        let runner = PrefixRunner { ctx, prep: self, settings };
        let progress = |log: &str, message: &str| self.notice(Notice::info(log, message));
        let env = dxvk::Env {
            paths: self.paths,
            net: self.net,
            probe: self.probe,
            runner: &runner,
            vulkan: tools::detect_vulkan(),
            cancel: self.cancel,
            progress: &progress,
        };
        dxvk::install_remove(&env, settings, tool, action)
    }

    /// After the game exited: upload the saves.
    pub fn after_exit(&self, app_name: &str, spec: &PrepSpec) {
        self.sync_saves(app_name, spec, Mode::AfterPlay);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::net::FakeNet;
    use crate::plan::Command;
    use crate::probe::FakeProbe;
    use crate::runtime::{ExitInfo, ProcessHandle};
    use crate::settings::WineVersion;
    use std::io;
    use std::path::Path;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct InstantSpawner {
        pub spawned: Mutex<Vec<Command>>,
        pub exit_code: i32,
    }

    struct Done(i32);
    impl ProcessHandle for Done {
        fn pid(&self) -> u32 {
            1
        }
        fn poll(&mut self) -> io::Result<Option<ExitInfo>> {
            Ok(Some(ExitInfo { code: Some(self.0), signal: None }))
        }
        fn terminate(&mut self) {}
        fn kill(&mut self) {}
    }

    impl Spawner for InstantSpawner {
        fn spawn(&self, cmd: &Command, _log: Option<&Path>) -> io::Result<Box<dyn ProcessHandle>> {
            self.spawned.lock().unwrap().push(cmd.clone());
            Ok(Box::new(Done(self.exit_code)))
        }
        fn open_uri(&self, _uri: &str) -> io::Result<()> {
            Ok(())
        }
        fn kill_pattern(&self, _pattern: &str, _since: u64) {}
    }

    #[derive(Default)]
    struct FakeCloud {
        calls: Mutex<Vec<(String, String, Mode)>>,
        outcome: Option<Outcome>,
        blocked: bool,
        fail: bool,
    }
    impl CloudSync for FakeCloud {
        fn sync(&self, app: &str, saves: &CloudSaves, mode: Mode, _: &dyn Fn() -> bool) -> anyhow::Result<Outcome> {
            self.calls.lock().unwrap().push((app.into(), saves.path.clone(), mode));
            if self.blocked {
                return Err(Blocked.into());
            }
            if self.fail {
                Err(anyhow::anyhow!("offline"))
            } else {
                Ok(self.outcome.unwrap_or(Outcome::Verified))
            }
        }
    }

    struct Fx {
        dir: tempfile::TempDir,
        paths: DataPaths,
        spawner: InstantSpawner,
    }

    impl Fx {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let paths = DataPaths::at(dir.path().join("heroic"));
            Self { dir, paths, spawner: InstantSpawner::default() }
        }
    }

    fn collect<'a>(
        fx: &'a Fx,
        probe: &'a FakeProbe,
        net: &'a FakeNet,
        cloud: Option<&'a dyn CloudSync>,
        sink: &'a dyn Fn(Notice),
    ) -> Prep<'a> {
        Prep { paths: &fx.paths, probe, net, spawner: &fx.spawner, cloud, cancel: &|| false, notify: sink }
    }

    fn wine_settings(prefix: &Path) -> GameSettings {
        GameSettings {
            wine_prefix: prefix.to_string_lossy().into_owned(),
            wine_version: WineVersion { bin: "/w/bin/wine".into(), name: "W".into(), kind: "wine".into(), ..Default::default() },
            ..Default::default()
        }
    }

    fn probe() -> FakeProbe {
        FakeProbe::new("/home/u").with_path("/w/bin/wine").with_path("/w/bin/wineserver")
    }

    #[test]
    fn cloud_saves_download_before_and_upload_after() {
        let fx = Fx::new();
        let cloud = FakeCloud::default();
        let (p, net) = (probe(), FakeNet::online());
        let seen = Mutex::new(Vec::new());
        let sink = |n: Notice| seen.lock().unwrap().push(n);
        let prep = collect(&fx, &p, &net, Some(&cloud), &sink);
        let spec = PrepSpec { cloud_saves: Some(CloudSaves::new("legendary", "/saves")), ..Default::default() };
        assert_eq!(prep.sync_saves("Calluna", &spec, Mode::BeforePlay), Flow::Go);
        prep.after_exit("Calluna", &spec);
        assert_eq!(
            *cloud.calls.lock().unwrap(),
            [
                ("Calluna".to_string(), "/saves".to_string(), Mode::BeforePlay),
                ("Calluna".to_string(), "/saves".to_string(), Mode::AfterPlay)
            ]
        );
        let messages: Vec<String> = seen.lock().unwrap().iter().map(|n| n.message.clone()).collect();
        assert_eq!(messages, ["Checking cloud saves...", "Checking cloud saves..."]);
    }

    #[test]
    fn unavailable_cloud_warns_but_deferred_or_incomplete_downloads_stop_the_launch() {
        let fx = Fx::new();
        let (p, net) = (probe(), FakeNet::online());
        let spec = PrepSpec { cloud_saves: Some(CloudSaves::new("legendary", "/s")), ..Default::default() };
        let seen = Mutex::new(Vec::new());
        let sink = |n: Notice| seen.lock().unwrap().push(n);
        let sync = |cloud: FakeCloud| collect(&fx, &p, &net, Some(&cloud), &sink).sync_saves("A", &spec, Mode::BeforePlay);
        assert_eq!(sync(FakeCloud { fail: true, ..Default::default() }), Flow::Go);
        assert!(seen.lock().unwrap().iter().any(|n| n.warning && n.message.contains("offline")));
        assert_eq!(sync(FakeCloud { outcome: Some(Outcome::Deferred), ..Default::default() }), Flow::Cancelled);
        assert_eq!(sync(FakeCloud { outcome: Some(Outcome::CopiedFolders), ..Default::default() }), Flow::Cancelled);
        assert_eq!(sync(FakeCloud { outcome: Some(Outcome::PlayOffline), ..Default::default() }), Flow::Go);
        assert!(matches!(sync(FakeCloud { blocked: true, ..Default::default() }), Flow::Fail(_)));
        let cloud = FakeCloud::default();
        assert_eq!(collect(&fx, &p, &FakeNet::offline(), Some(&cloud), &sink).sync_saves("A", &spec, Mode::BeforePlay), Flow::Go);
        assert!(cloud.calls.lock().unwrap().is_empty());
    }

    fn dxvk_fixture(fx: &Fx) -> std::path::PathBuf {
        let prefix = fx.dir.path().join("pfx");
        std::fs::create_dir_all(prefix.join("drive_c/windows/system32")).unwrap();
        std::fs::create_dir_all(prefix.join("drive_c/windows/syswow64")).unwrap();
        std::fs::write(prefix.join(".update-timestamp"), "1").unwrap();
        let rel = tools::tool_dir(&fx.paths, Tool::Dxvk).join("dxvk-1");
        for d in ["x32", "x64"] {
            std::fs::create_dir_all(rel.join(d)).unwrap();
            std::fs::write(rel.join(d).join("d3d11.dll"), d).unwrap();
        }
        std::fs::write(tools::tool_dir(&fx.paths, Tool::Dxvk).join("latest_dxvk"), "dxvk-1").unwrap();
        prefix
    }

    #[test]
    fn dxvk_is_installed_into_wine_prefixes_through_the_games_wine() {
        let fx = Fx::new();
        let prefix = dxvk_fixture(&fx);
        let mut s = wine_settings(&prefix);
        s.auto_install_dxvk = true;
        let (p, net) = (probe(), FakeNet::offline());
        let seen = Mutex::new(Vec::new());
        let sink = |n: Notice| seen.lock().unwrap().push(n.message);
        let prep = collect(&fx, &p, &net, None, &sink);
        let spec = PrepSpec { wine: Some(s), ..Default::default() };
        assert_eq!(prep.after_prefix(&spec), Flow::Go);
        assert_eq!(std::fs::read_to_string(prefix.join("current_dxvk")).unwrap(), "dxvk-1");
        assert!(prefix.join("drive_c/windows/system32/d3d11.dll").exists());
        let spawned = fx.spawner.spawned.lock().unwrap();
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].program, "/w/bin/wine");
        assert_eq!(spawned[0].args[..2], ["reg", "add"]);
        assert_eq!(spawned[0].env["WINEPREFIX"], prefix.to_string_lossy());
        assert_eq!(*seen.lock().unwrap(), ["Installing DXVK in the prefix..."]);
    }

    #[test]
    fn cancelling_stops_the_preparation() {
        let fx = Fx::new();
        let prefix = dxvk_fixture(&fx);
        let mut s = wine_settings(&prefix);
        s.auto_install_dxvk = true;
        let (p, net) = (probe(), FakeNet::offline());
        let sink = |_: Notice| {};
        let prep = Prep { cancel: &|| true, ..collect(&fx, &p, &net, None, &sink) };
        assert_eq!(prep.after_prefix(&PrepSpec { wine: Some(s), ..Default::default() }), Flow::Cancelled);
        assert!(!prefix.join("current_dxvk").exists());
    }
}
