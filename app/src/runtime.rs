use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::{unbounded, UnboundedReceiver};
use heronite_data::{CollectionGame, DataPaths};
use heronite_i18n::tr;
use heronite_launch::net::SystemNet;
use heronite_launch::outside::ProgramWatch;
use heronite_launch::playtime_watch::RunningApp;
use heronite_launch::prepare::CloudSync;
use heronite_launch::runtime::PrepServices;
use heronite_launch::steam::{open_steam_client_uri, SteamAction, SteamLocator};
use heronite_launch::store_launcher::StoreLauncher;
use heronite_launch::{
    build_plan, Active, AdoptedGame, ExitInfo, FocusProbe, LaunchEvent, LaunchOptions, LaunchPlan, LaunchRequest, Launcher, PlanContext,
    StopOptions, SystemProbe, SystemSpawner,
};

/// Cloud saves around a launch go through legendary or gogdl (the store crates depend on the launch crate, so the launcher gets this through a trait).
struct StoreCloudSaves(DataPaths);

impl CloudSync for StoreCloudSaves {
    fn sync(&self, runner: &str, app_name: &str, saves_path: &str, flag: &str) -> Result<String, String> {
        match runner {
            "gog" => crate::services::downloads::gog_sync_saves_flag(&self.0, app_name, flag),
            _ => heronite_epic::saves::sync_flag(&self.0, app_name, saves_path, Some(flag)).map_err(|e| format!("{e:#}")),
        }
    }
}

/// What the post-game work needs to know about a running session.
#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub app_name: String,
    pub runner: String,
    pub title: String,
    pub steam_app_id: Option<String>,
    /// Names the screenshot matcher also tries (store title, install folder).
    pub aliases: Vec<String>,
    pub is_emulator: bool,
    pub rom: Option<String>,
    /// The game's selected ROM in the overlay meta (fallback for `rom`).
    pub selected_rom: Option<String>,
    /// The store client the game is started through (Battle.net...).
    pub client: Option<heronite_data::clients::Client>,
    /// GOG Galaxy started the GOG game: Galaxy sends the play session to GOG itself.
    pub galaxy: bool,
    /// Heronite knows when it ends: not a game of the browser, nor a software tool of the library.
    pub followed: bool,
    /// Heronite did not start it ([`GameRuntime::follow_outside`]).
    pub outside: bool,
}

/// Which window has the focus, asked of the desktop: play time can count only while the game has it (Settings → General).
struct DesktopFocus;

impl FocusProbe for DesktopFocus {
    fn active(&self) -> Option<Active> {
        // The in-game overlay's panel is part of the game, whatever window the desktop says has the focus meanwhile.
        if crate::overlay::panel_open() {
            return Some(Active::Game);
        }
        heronite_overlay::game_window::active_pids().map(Active::Pids)
    }

    fn windowed(&self) -> Option<Vec<u32>> {
        heronite_overlay::game_window::window_pids()
    }
}

pub struct GameRuntime {
    launcher: Launcher,
    paths: DataPaths,
    sessions: Mutex<HashMap<String, SessionInfo>>,
}

impl GameRuntime {
    pub fn new(paths: DataPaths) -> (Self, UnboundedReceiver<LaunchEvent>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (ftx, frx) = unbounded();
        std::thread::Builder::new()
            .name("launch-events".into())
            .spawn(move || {
                for ev in rx {
                    if ftx.unbounded_send(ev).is_err() {
                        break;
                    }
                }
            })
            .expect("spawning launch event thread");
        let ctx = PlanContext::load(&paths);
        let steam = SteamLocator::detect(&ctx.global, &SystemProbe);
        // Looked for now, for the first Play not to wait for it.
        let chosen: Vec<StoreLauncher> = StoreLauncher::ALL.into_iter().filter(|l| l.selected(&ctx.global)).collect();
        if !chosen.is_empty() {
            std::thread::spawn(move || {
                for launcher in chosen {
                    launcher.available();
                }
            });
        }
        let launcher = Launcher::system(paths.clone(), steam, tx);
        launcher.set_prep_services(PrepServices {
            probe: Arc::new(SystemProbe),
            net: Arc::new(SystemNet),
            cloud: Some(Arc::new(StoreCloudSaves(paths.clone()))),
            gpu_registry: Arc::new(heronite_launch::gpu::preference::SystemRegistry),
        });
        launcher.set_epic_setup(Arc::new(crate::services::downloads::EpicLaunchSetup(paths.clone())));
        launcher.set_store_setup(Arc::new(crate::services::downloads::StoreLaunchSetup(paths.clone())));
        // The one hook before a game starts: the extensions' launch hook always, the mods where they can be applied (`ModsLaunch` skips them elsewhere).
        launcher.set_game_mods(Arc::new(crate::services::mods::ModsLaunch::new(paths.clone())));
        if heronite_overlay::game_window::tells_focus() {
            launcher.set_focus_probe(Arc::new(DesktopFocus));
        }
        launcher.set_galaxy_account(Arc::new(crate::services::downloads::GogGalaxyAccount(paths.clone())));
        // Header of every launch log (Heroic's `formatSystemInfo`).
        launcher.set_system_info(Arc::new(crate::pages::settings::logs::system_info_text));
        spawn_tools_update(paths.clone());
        (Self { launcher, paths, sessions: Mutex::new(HashMap::new()) }, frx)
    }

    /// Pid of a running game's process, once known.
    pub fn pid_of(&self, app_name: &str) -> Option<u32> {
        self.launcher.pid_of(app_name)
    }

    pub fn capture_steam_app(&self, app_name: &str, pid: u32) -> Option<String> {
        self.launcher.capture_steam_app(app_name, pid)
    }

    /// Time played so far in a running game's session, and the time in the background left out of it when play time counts only in focus.
    pub fn played(&self, app_name: &str) -> Option<(std::time::Duration, std::time::Duration)> {
        self.launcher.played(app_name)
    }

    /// Names of the games with a running session.
    pub fn running_apps(&self) -> Vec<String> {
        self.launcher.running_apps()
    }

    /// The running (or just started) session of a game.
    pub fn session_info(&self, app_name: &str) -> Option<SessionInfo> {
        self.sessions.lock().ok()?.get(app_name).cloned()
    }

    /// How a running game's FPS limit can change, if it can.
    pub fn live_fps(&self, app_name: &str) -> Option<heronite_launch::live_fps::LiveFps> {
        self.launcher.live_fps(app_name)
    }

    /// `HERONITE_DEBUG_FAKE_SESSION`: registers a session as if the game had been launched (nothing is started).
    pub fn debug_register_session(&self, game: &CollectionGame) {
        if let Ok(mut s) = self.sessions.lock() {
            s.insert(game.app_name.clone(), session_info(game, None));
        }
    }

    pub fn game_is_playing(&self, app_name: &str) -> bool {
        self.launcher.game_is_playing(app_name)
    }

    /// Picks up the games a previous run of the app left running (see [`Launcher::adopt`]): they show as playing again and their sessions go on.
    pub fn adopt_leftovers(&self) -> usize {
        self.launcher.adopt(&mut self.register_adopted())
    }

    pub fn look_for_programs(&self, watch: &mut ProgramWatch) {
        self.launcher.look_for_programs(watch, &mut self.register_adopted());
    }

    fn register_adopted(&self) -> impl FnMut(&AdoptedGame) + '_ {
        let mut lib: Option<Option<heronite_data::Library>> = None;
        move |g| {
            let lib = lib.get_or_insert_with(|| heronite_data::Library::load_with(&self.paths, true).ok());
            let game = lib.as_ref().and_then(|l| l.games.iter().find(|c| c.app_name == g.app_name && c.runner == g.runner));
            let info = game.map(|c| session_info(c, self.launcher.detected_rom(&g.app_name))).unwrap_or_else(|| SessionInfo {
                app_name: g.app_name.clone(),
                runner: g.runner.clone(),
                title: g.title.clone(),
                steam_app_id: None,
                aliases: Vec::new(),
                is_emulator: false,
                rom: None,
                selected_rom: None,
                client: None,
                galaxy: false,
                followed: true,
                outside: g.outside,
            });
            if let Ok(mut s) = self.sessions.lock() {
                s.insert(g.app_name.clone(), SessionInfo { outside: g.outside, ..info });
            }
        }
    }

    pub fn steam_locator(&self) -> SteamLocator {
        SteamLocator::detect(&heronite_launch::settings::GlobalSettings::load(&self.paths), &SystemProbe)
    }

    /// Steam runs `app`, which Heronite did not start: its session begins, when it is one of the user's games. False while nothing of it was found (see [`Launcher::follow_outside`]); `waited_for` then keeps its game, for the next time it is asked.
    pub fn follow_outside(&self, app: &RunningApp, waited_for: &mut Option<Arc<CollectionGame>>) -> bool {
        let app_id = app.app_id.as_str();
        if let Some(taken) = self.launcher.takes_in(app) {
            return taken;
        }
        // Not whether it is installed: that may not be read again yet, and Steam runs it.
        let steam_id = |g: &CollectionGame| match &g.steam_link {
            Some(link) => link.app_id == app_id,
            None => [&g.steam_app_id, &g.steam_launch_id].contains(&&Some(app_id.to_string())),
        };
        let its = |g: &&Arc<CollectionGame>| steam_id(g) && !g.is_software();
        let found = waited_for.take().filter(|g| its(&g)).or_else(|| {
            let lib = heronite_data::Library::load_with(&self.paths, true).ok()?;
            // Prefer Steam's own entry or its store twin over a Galaxy
            // mirror, regardless of which launcher was imported first.
            lib.games
                .iter()
                .filter(its)
                .min_by_key(|g| (heronite_data::copies::store_of(g) == "galaxy", g.steam_app_id.as_deref() != Some(app_id)))
                .cloned()
        });
        let Some(game) = found else {
            log::debug!("Steam app {app_id} runs and is not a game of the Collection");
            return true;
        };
        let tracking = heronite_data::game_actions::tracking_of(&self.paths, &game.key);
        let adopted =
            AdoptedGame { app_name: game.app_name.clone(), runner: game.runner.clone(), title: game.title.clone(), outside: true };
        let taken = self.launcher.follow_outside(&adopted, app, &tracking, &mut |g| {
            if let Ok(mut s) = self.sessions.lock() {
                s.insert(g.app_name.clone(), SessionInfo { outside: true, ..session_info(&game, None) });
            }
        });
        *waited_for = (!taken).then_some(game);
        taken
    }

    pub fn end_outside(&self, app_name: Option<&str>, programs_only: bool) {
        self.launcher.end_outside(app_name, programs_only);
    }

    pub fn take_session(&self, app_name: &str) -> Option<SessionInfo> {
        self.sessions.lock().ok()?.remove(app_name)
    }

    /// Builds the plan (reads GamesConfig etc.) and starts the game.
    pub fn play(&self, game: &CollectionGame) -> Result<(), String> {
        self.play_emulated(game, None).map(|_| ())
    }

    /// Like [`play`](Self::play); for emulated games `rom` names the ROM to run and a save state chosen in the launch dialog (pending, one-shot) adds its arguments.
    pub fn play_emulated(&self, game: &CollectionGame, rom: Option<String>) -> Result<Option<String>, String> {
        self.launch_with(game, rom, LaunchOptions::default())
    }

    /// "Play anyway" for an Epic game with a pending update: legendary is told not to check the game version (`--skip-version-check`).
    pub fn play_skip_version_check(&self, game: &CollectionGame) -> Result<(), String> {
        let opts = LaunchOptions { skip_version_check: true, ..Default::default() };
        self.launch_with(game, None, opts).map(|_| ())
    }

    /// "Play offline" for an Epic game while signed out: legendary starts it without signing in (`--offline`), this time only.
    pub fn play_offline(&self, game: &CollectionGame) -> Result<(), String> {
        let opts = LaunchOptions { offline: true, ..Default::default() };
        self.launch_with(game, None, opts).map(|_| ())
    }

    /// An installed Epic game that legendary would sign in to Epic for, with no Epic sign-in saved: legendary stops with "No saved credentials".
    pub fn needs_epic_sign_in(&self, game: &CollectionGame) -> bool {
        if game.runner != "legendary" || !game.store_installed() || heronite_epic::user::is_logged_in(&self.paths) {
            return false;
        }
        let global = heronite_launch::settings::GlobalSettings::load(&self.paths);
        !heronite_launch::epic_launcher::manages(&global, &game.game)
            && !heronite_launch::settings::load_game_settings(&self.paths, &game.app_name, &global, &SystemProbe).offline_mode
    }

    fn launch_with(&self, game: &CollectionGame, rom: Option<String>, mut opts: LaunchOptions) -> Result<Option<String>, String> {
        // Every launch comes through here: the windowless ones (tray, quick launcher, shortcuts) are told why instead of showing legendary's traceback.
        if !opts.offline && self.needs_epic_sign_in(game) {
            return Err(epic_signed_out_message(&game.title));
        }
        if let Some(why) = rom_not_downloaded(game) {
            return Err(why);
        }
        // A RetroArch profile made before its core was installed gets it now, instead of a launch without one.
        if let Some(id) =
            game.meta.as_ref().and_then(|m| m.emulator_id.as_deref()).filter(|_| game.launch_kind.as_deref() == Some("emulator"))
        {
            if let Err(e) = heronite_emulation::detect::fill_missing_cores(&self.paths, &heronite_emulation::SystemEnv, id) {
                log::warn!("filling the missing cores of emulator {id}: {e:#}");
            }
        }
        let ctx = PlanContext::load(&self.paths);
        // A store client that starts one of its games installs the next ones in its games folder.
        if let Some(client) = client_of(game).filter(|_| !heronite_clients::native()) {
            heronite_clients::games_folder::apply(&self.paths, client, &heronite_launch::probe::Probe::home(&SystemProbe));
        }
        if game.launch_kind.as_deref() == Some("emulator") {
            let wanted = rom.clone().or_else(|| game.meta.as_ref().and_then(|m| m.selected_rom_path.clone()));
            if let Some(state) = heronite_emulation::PendingLaunchStates::global().take(&game.app_name, wanted.as_deref()) {
                opts.state_args = state.args;
                opts.state_replaces_image = state.replaces_image;
            }
            opts.extra_args = rom.into_iter().collect();
        }
        let plan = match game.steam_launch_id.as_deref().filter(|_| game.via_steam) {
            // Only its Steam copy is installed.
            Some(app_id) => steam_plan(&ctx, game, app_id),
            None => {
                // Mods are mounted after the plan is built: their files count as the game's.
                let mods_probe = crate::services::mods::available().then(|| crate::services::mods::ModsProbe::for_game(&self.paths, game));
                let probe: &dyn heronite_launch::probe::Probe = match &mods_probe {
                    Some(p) => p,
                    None => &SystemProbe,
                };
                let plan = build_plan(&ctx, probe, &game.game, game.meta.as_deref(), &opts);
                match &plan {
                    // No default Wine yet: pick one found on this PC and try again.
                    LaunchPlan::Unavailable(reason)
                        if heronite_platform::supported(heronite_platform::Feature::Wine)
                            && heronite_launch::wine::is_no_wine_error(reason)
                            && heronite_wine::default::ensure_default(&self.paths).is_some() =>
                    {
                        build_plan(&PlanContext::load(&self.paths), probe, &game.game, game.meta.as_deref(), &opts)
                    }
                    _ => plan,
                }
            }
        };
        if let (LaunchPlan::Unavailable(_), Some(why)) = (&plan, listed_only(game)) {
            return Err(why);
        }
        self.start(game, plan)
    }

    /// The action the Play button starts instead of the game's own way (`heronite_data::game_actions::PlaySetup`).
    pub fn main_action(&self, game: &CollectionGame) -> Option<heronite_data::game_actions::Action> {
        heronite_data::game_actions::main_of(&self.paths, &game.key)
    }

    /// Starts one of the game's own actions (`heronite_data::game_actions`): opens it, spawns it, or launches it as the game's session.
    pub fn run_action(&self, game: &CollectionGame, action: &heronite_data::game_actions::Action) -> Result<(), String> {
        use heronite_launch::actions::{build, ActionRun};
        let ctx = PlanContext::load(&self.paths);
        let probe = SystemProbe;
        let mut info = (*game.game).clone();
        let mut settings = heronite_launch::settings::load_game_settings(&self.paths, &game.app_name, &ctx.global, &probe);
        // A Steam game: its folder and, for Windows programs, Steam's prefix with the Proton build that last ran it.
        if let Some(app_id) = game.steam_launch_id.as_deref() {
            let locator = SteamLocator::detect(&ctx.global, &probe);
            if info.install.install_path.as_deref().is_none_or(|p| p.trim().is_empty()) {
                info.install.install_path = locator.install_dir(app_id).map(|d| d.to_string_lossy().into_owned());
            }
            if let Some(prefix) = heronite_steam::files::prefix(&locator, app_id) {
                if let Some(proton) = prefix.proton {
                    settings.wine_version = heronite_launch::settings::WineVersion {
                        bin: proton.join("proton").to_string_lossy().into_owned(),
                        name: prefix.proton_version,
                        kind: "proton".into(),
                        ..Default::default()
                    };
                    settings.wine_prefix = prefix.compatdata.to_string_lossy().into_owned();
                }
            }
        }
        log::info!("action \"{}\" of {} ({})", action.name, game.title, game.app_name);
        match build(&ctx, &probe, &info, &settings, action)? {
            ActionRun::Open(target) => {
                crate::ui::open_external(&target);
                Ok(())
            }
            // A Windows program joins the game's sandbox while it plays.
            ActionRun::Spawn(c) if heronite_launch::sandbox::is_wrapped(&c) => {
                let prefix = settings.wine_prefix.clone();
                std::thread::spawn(move || {
                    let started = heronite_launch::sandbox::into_running(c, &prefix, None).and_then(|c| spawn_detached(&c));
                    if let Err(e) = started {
                        log::warn!("{e}");
                    }
                });
                Ok(())
            }
            ActionRun::Spawn(c) => start_action(&c),
            ActionRun::Play(plan) => self.start(game, *plan).map(|_| ()),
        }
    }

    /// "Play with Steam": the Steam copy of a game whose own copy is installed too.
    pub fn play_with_steam(&self, game: &CollectionGame) -> Result<(), String> {
        let app_id = game.steam_also_playable().ok_or_else(|| tr!("This game has no Steam copy installed.").to_string())?;
        self.start(game, steam_plan(&PlanContext::load(&self.paths), game, app_id)).map(|_| ())
    }

    /// Opens Steam's install of the game's Steam copy.
    pub fn install_with_steam(&self, app_id: &str) -> Result<(), String> {
        open_steam_client_uri(
            &SystemSpawner::default(),
            &SystemProbe,
            &crate::services::game_folders::steam_locator(&self.paths),
            SteamAction::Install,
            app_id,
        )
    }

    /// Starts `plan` as `game`'s session; the ROM it runs, for emulated games.
    fn start(&self, game: &CollectionGame, mut plan: LaunchPlan) -> Result<Option<String>, String> {
        if let LaunchPlan::Unavailable(reason) = &plan {
            return Err(reason.clone());
        }
        let played_rom = match &plan {
            LaunchPlan::Emulator { rom, .. } => rom.clone(),
            _ => None,
        };
        plan.track(heronite_data::game_actions::tracking_of(&self.paths, &game.key));
        log::info!(
            "launching {} ({}): kind={}, sandboxed={}",
            game.title,
            game.app_name,
            plan.kind(),
            plan.process().is_some_and(|p| p.sandboxed)
        );
        // Registered before the launch so the events find it; an "already running" refusal must not disturb the session that is there.
        let mut info = session_info(game, played_rom.clone());
        // A GOG game handed to a store client is one GOG Galaxy starts.
        info.galaxy = game.runner == "gog" && plan.process().and_then(|p| p.handoff.as_ref()).is_some_and(|h| h.client.is_some());
        info.followed = !matches!(plan, LaunchPlan::Browser { .. } | LaunchPlan::Software(_));
        let previous = self.sessions.lock().ok().and_then(|mut s| s.insert(game.app_name.clone(), info));
        let launched = self.launcher.launch(LaunchRequest {
            app_name: game.app_name.clone(),
            runner: game.runner.clone(),
            title: game.title.clone(),
            plan,
        });
        if let Err(e) = launched {
            if let Ok(mut s) = self.sessions.lock() {
                match previous {
                    Some(p) => s.insert(game.app_name.clone(), p),
                    None => s.remove(&game.app_name),
                };
            }
            return Err(e.to_string());
        }
        Ok(played_rom)
    }

    pub fn stop(&self, app_name: &str) -> bool {
        self.launcher.stop_with(app_name, StopOptions { kill_steam_processes: true })
    }

    pub fn force_clear(&self, app_name: &str) -> bool {
        self.launcher.force_clear(app_name)
    }

    /// Saves the playtime of every running game now (the app is quitting).
    pub fn checkpoint_all(&self) -> usize {
        self.launcher.checkpoint_all()
    }

    /// Install action for a game that is not installed.
    pub fn install(&self, game: &CollectionGame) -> Result<(), String> {
        if let Some(id) = game.steam_app_id.as_deref() {
            return self.install_with_steam(id);
        }
        if let Some(why) = rom_not_downloaded(game).or_else(|| listed_only(game)) {
            return Err(why);
        }
        Err(match game.runner.as_str() {
            "legendary" => tr!("Epic games are installed from the install dialog.").into(),
            _ if game.galaxy_release_key().is_some() => {
                tr!("Install this game in its launcher, then select “Bring in now” under GOG Galaxy.").into()
            }
            _ => tr!("This game has no install action.").into(),
        })
    }
}

/// What a game that died right after starting (see [`heronite_launch::failed_launch`]) tells the user.
pub fn failed_launch_message(title: &str, exit: ExitInfo) -> String {
    match (exit.code, exit.signal) {
        (Some(code), _) => tr!("{title} closed right after starting (exit code {code})", title, code),
        (None, Some(signal)) => tr!("{title} crashed right after starting (signal {signal})", title, signal),
        _ => tr!("{title} closed right after starting", title),
    }
}

/// Why an Epic game does not start while Heronite is signed out of Epic.
pub fn epic_signed_out_message(title: &str) -> String {
    tr!(
        "{title} needs your Epic Games account, and you are signed out of it. Log in on the Epic Games page, or turn on \"Play offline\" in the game's settings.",
        title
    )
}

/// Why `game` does not start, when a store extension lists it (`ext:<store>`) with no way to start it (`launch` `none`, or
/// `emulator` with an emulator or profile the user does not have, in `store.sync`): no program, command, or address (a
/// browser game's).
pub(crate) fn listed_only(game: &CollectionGame) -> Option<String> {
    let meta = game.meta.as_deref()?;
    let store = meta.source.strip_prefix("ext:")?;
    let set = |s: Option<&str>| s.is_some_and(|s| !s.trim().is_empty());
    let startable = set(game.game.install.executable.as_deref())
        || set(meta.remapped_executable.as_deref())
        || game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser"))
        || heronite_data::sideload::command_of(&game.game).is_some();
    if startable {
        return None;
    }
    let store = heronite_data::library::ext_store_label(&meta.source).unwrap_or(store);
    let title = &game.title;
    Some(match crate::services::extensions::missing_emulator(meta) {
        Some(("profile", emulator, profile)) => {
            tr!(
                "{title} is listed by {store} and cannot be started from Heronite: {emulator} has no profile {profile}",
                title,
                store,
                emulator,
                profile
            )
        }
        Some((_, emulator, _)) => {
            tr!("{title} is listed by {store} and cannot be started from Heronite: there is no emulator {emulator}", title, store, emulator)
        }
        None => tr!("{title} is listed by {store} and cannot be started from Heronite", title, store),
    })
}

/// Why a store extension's emulated game does not start: its ROM is not in its folder (not downloaded yet).
pub(crate) fn rom_not_downloaded(game: &CollectionGame) -> Option<String> {
    let meta = game.meta.as_deref()?;
    if crate::services::extensions::store_rom_present(meta)? {
        return None;
    }
    let store = heronite_data::library::ext_store_label(&meta.source).unwrap_or(meta.source.trim_start_matches("ext:"));
    Some(tr!("{title} is not installed: {store} has not downloaded its ROM yet", title = game.title, store))
}

/// Opens `app_id` through the Steam client, with the game's scripts and programs alongside where Heronite runs them (`heronite_launch::steam_extras`).
fn steam_plan(ctx: &PlanContext, game: &CollectionGame, app_id: &str) -> LaunchPlan {
    let probe = SystemProbe;
    if let Some(command) = heronite_launch::steam_command::of(&ctx.global) {
        let folder = heronite_launch::steam_command::folder(&ctx.global, &probe, &game.game, app_id);
        return heronite_launch::steam_command::plan(&probe, &command, app_id, folder);
    }
    let settings = heronite_launch::settings::load_game_settings(&ctx.paths, &game.app_name, &ctx.global, &probe);
    let mut info = (*game.game).clone();
    // The scripts run in the game's folder.
    if heronite_launch::steam_extras::supported() && info.install.install_path.as_deref().is_none_or(|p| p.trim().is_empty()) {
        info.install.install_path = SteamLocator::detect(&ctx.global, &probe).install_dir(app_id).map(|d| d.to_string_lossy().into_owned());
    }
    heronite_launch::steam_extras::plan(&probe, &info, &settings, app_id)
}

fn session_info(game: &CollectionGame, rom: Option<String>) -> SessionInfo {
    SessionInfo {
        app_name: game.app_name.clone(),
        runner: game.runner.clone(),
        title: game.title.clone(),
        steam_app_id: game.steam_app_id.clone(),
        aliases: heronite_media::GameQuery::from_game(game).aliases,
        is_emulator: game.launch_kind.as_deref() == Some("emulator"),
        rom,
        selected_rom: game.meta.as_ref().and_then(|m| m.selected_rom_path.clone()),
        client: client_of(game),
        galaxy: false,
        followed: true,
        outside: false,
    }
}

/// The store client that starts `game` (its meta's `source`), when it is one of the client games (`launchKind` `client`).
fn client_of(game: &CollectionGame) -> Option<heronite_data::clients::Client> {
    if game.launch_kind.as_deref() != Some(heronite_data::clients::LAUNCH_KIND) {
        return None;
    }
    game.meta.as_ref().and_then(|m| heronite_data::clients::Client::from_id(&m.source))
}

/// Game settings switch "Auto Install/Update DXVK / DXVK-NVAPI / VKD3D on Prefix": installs or removes `tool` in the prefix of `settings` right away (Heroic's `toggleDXVK`, `toggleDXVKNVAPI`, `toggleVKD3D`).
pub fn toggle_tool_blocking(
    paths: &DataPaths,
    settings: &heronite_launch::settings::GameSettings,
    tool: heronite_launch::tools::Tool,
    action: heronite_launch::dxvk::Action,
    progress: &dyn Fn(String),
) -> Result<heronite_launch::dxvk::Outcome, String> {
    let ctx = PlanContext::load(paths);
    let (net, spawner, never) = (SystemNet, SystemSpawner::default(), || false);
    let notify = |n: heronite_launch::prepare::Notice| progress(n.message);
    let prep = heronite_launch::prepare::Prep {
        paths,
        probe: &SystemProbe,
        net: &net,
        spawner: &spawner,
        cloud: None,
        cancel: &never,
        notify: &notify,
    };
    prep.toggle_tool(&ctx, settings, tool, action)
}

/// Runs `winetricks -q <verb>` in the game's prefix (`steam`: the settings of a Steam game's prefix, else the game's own); every output line goes to `line`.
pub fn winetricks_install_blocking(
    paths: &DataPaths,
    home: &str,
    app: &str,
    steam: Result<heronite_launch::settings::GameSettings, ()>,
    verb: &str,
    pid: &std::sync::atomic::AtomicU32,
    cancelled: &(dyn Fn() -> bool + Sync),
    line: &(dyn Fn(String) + Sync),
) -> Result<(), String> {
    use heronite_launch::settings::GameSettings;
    use std::sync::atomic::Ordering;
    let ctx = PlanContext::load(paths);
    let settings = match steam {
        Ok(s) => s,
        Err(()) => {
            let s = GameSettings::from_map(&heronite_data::game_config::load_game(paths, app, home), home);
            // A new prefix is created first, as the other tools do.
            heronite_launch::shared_folders::create_prefix_first(&ctx, &SystemProbe, &s)?;
            s
        }
    };
    let built = heronite_launch::wine_tools::winetricks_install_command(&ctx, &SystemProbe, &settings, verb)?;
    for n in built.notes {
        line(n);
    }
    // While the game plays in its sandbox, Winetricks joins it.
    let c = &heronite_launch::sandbox::into_running(built.command, &settings.wine_prefix, None)?;
    let mut cmd = std::process::Command::new(&c.program);
    heronite_launch::wine::drop_host_certs(c, &mut cmd);
    cmd.args(&c.args)
        .envs(&c.env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    heronite_platform::process::new_group(&mut cmd);
    // Cancelled while the prefix was made: nothing to stop yet.
    if cancelled() {
        return Err(tr!("{verb}: installation canceled.", verb));
    }
    let mut child = cmd.spawn().map_err(|e| tr!("Could not start {program}: {error}", program = c.program, error = e))?;
    heronite_platform::process::track_group(&child);
    pid.store(child.id(), Ordering::SeqCst);
    // A cancel between the check above and the store found no group to signal.
    if cancelled() {
        // The group winetricks leads, alive until the `wait` below reaps it.
        heronite_platform::process::signal_group(child.id(), heronite_platform::process::Signal::Term);
    }
    let err = child.stderr.take();
    let out = child.stdout.take();
    std::thread::scope(|scope| {
        if let Some(err) = err {
            scope.spawn(|| forward_lines(err, line));
        }
        if let Some(out) = out {
            forward_lines(out, line);
        }
    });
    let status = child.wait();
    pid.store(0, Ordering::SeqCst);
    let status = status.map_err(|e| format!("{}: {e}", c.program))?;
    if status.success() {
        Ok(())
    } else {
        Err(tr!("winetricks exited with {status}", status))
    }
}

/// Sends each line of `pipe`; a line redrawn with `\r` (download progress) keeps only its last state.
fn forward_lines(pipe: impl std::io::Read, line: &dyn Fn(String)) {
    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(pipe);
    let mut buf = Vec::new();
    while reader.read_until(b'\n', &mut buf).map(|n| n > 0).unwrap_or(false) {
        let text = String::from_utf8_lossy(&buf);
        let last = text.trim_end().rsplit('\r').find(|s| !s.trim().is_empty()).unwrap_or("").trim();
        if !last.is_empty() {
            line(last.chars().take(300).collect());
        }
        buf.clear();
    }
}

/// Heroic refreshes DXVK, VKD3D, DXVK-NVAPI and winetricks a few seconds after start (`DXVK.getLatest()`, `Winetricks.download()` in `main.ts`), so the first launch that needs them finds them.
fn spawn_tools_update(paths: DataPaths) {
    use heronite_platform::{supported, Feature};
    if crate::env::flag("HERONITE_DISABLE_IDLE_JOBS") || crate::env::flag("HERONITE_DISABLE_TOOLS_UPDATE") {
        return;
    }
    // Everything below is for Wine and Epic's legendary.
    let (wine, epic) = (supported(Feature::Wine), supported(Feature::EpicStore));
    if !wine && !epic {
        return;
    }
    let spawned = std::thread::Builder::new().name("tools-update".into()).spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(2500));
        if wine {
            // A new setup with a Proton already on this PC (Steam's compatibilitytools.d, Lutris) gets it as the default Wine.
            heronite_wine::default::ensure_default(&paths);
            // Wine Manager builds where Steam's games can pick them too.
            heronite_wine::steam_link::sync(&paths);
        }
        // A new setup has no legendary yet: get it before the user logs in to Epic.
        if epic {
            if let Err(e) = heronite_launch::legendary_install::ensure(&paths, &heronite_launch::SystemProbe, &SystemNet, &|| false) {
                log::warn!("{e}");
            }
        }
        if !wine {
            return;
        }
        heronite_launch::tools::update_all_if_due(&paths, &SystemNet, &|| false, &|m| log::info!("{m}"));
        // known_fixes.json (winetricks verbs, env variables) as Heroic keeps it.
        if let Err(e) = heronite_launch::known_fixes::update_if_needed(&paths, &SystemNet, &|| false) {
            log::warn!("{e}");
        }
        // The anti-cheat list behind the focus panel's "On Linux".
        if let Err(e) = heronite_launch::anticheat_data::update_if_needed(&paths, &SystemNet, &|| false) {
            log::warn!("{e}");
        }
        // The umu ids of games (protonfixes), refreshed once a week.
        if let Err(e) = heronite_launch::umu_ids::update_if_needed(&paths, &SystemNet) {
            log::warn!("{e}");
        }
    });
    if let Err(e) = spawned {
        log::warn!("could not start the tools update: {e}");
    }
}

/// Starts `c` without waiting for it; a thread reaps it when it exits.
pub(crate) fn spawn_detached(c: &heronite_launch::Command) -> Result<(), String> {
    start_detached(c).map_err(|e| tr!("Could not start {program}: {error}", program = c.program, error = e))
}

/// Windows' "The requested operation requires elevation": the program's manifest asks for administrator rights, which starting it as a process does not ask the user for (a double click does).
const ELEVATION_REQUIRED: i32 = 740;

/// Starts one of a game's actions ([`spawn_detached`]).
fn start_action(c: &heronite_launch::Command) -> Result<(), String> {
    match start_detached(c) {
        Err(e) if e.raw_os_error() == Some(ELEVATION_REQUIRED) => {
            let c = c.clone();
            std::thread::spawn(move || {
                let dir = c.cwd.as_deref().map(std::path::Path::new);
                if let Err(e) = heronite_platform::shell::run_elevated(std::path::Path::new(&c.program), &c.args, dir) {
                    log::warn!("{}: {e}", c.program);
                }
            });
            Ok(())
        }
        started => started.map_err(|e| tr!("Could not start {program}: {error}", program = c.program, error = e)),
    }
}

fn start_detached(c: &heronite_launch::Command) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(&c.program);
    heronite_launch::wine::drop_host_certs(c, &mut cmd);
    cmd.args(&c.args)
        .envs(&c.env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(dir) = &c.cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_launch_says_how_the_game_ended() {
        let code = ExitInfo { code: Some(3), signal: None };
        assert_eq!(failed_launch_message("Calluna", code), "Calluna closed right after starting (exit code 3)");
        let signal = ExitInfo { code: None, signal: Some(11) };
        assert_eq!(failed_launch_message("Calluna", signal), "Calluna crashed right after starting (signal 11)");
    }
}
