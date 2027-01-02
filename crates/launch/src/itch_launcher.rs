//! itch.io's own app in place of Heronite's butler. Its `itch-setup` starts an installed game
//! without opening the app and stays until the game closes; the Flatpak, which has none, and a game
//! the app has more than one copy of are asked for with a link instead.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use heronite_data::models::{GameInfo, ITCH_APP};
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};

use crate::link_handler;
use crate::plan::{Command, Handoff, LaunchPlan, PrepSpec, ProcessPlan};
use crate::probe::Probe;
use crate::store_launcher::StoreLauncher;

/// Each system has its own, like Epic's ([`crate::epic_launcher::KEY`]).
pub const KEY: &str = if cfg!(windows) { "heroniteUseItchApp" } else { "heroniteUseItchAppLinux" };
pub const NAME: &str = "itch app";
const SCHEME: &str = "itch";
const FLATPAK_ID: &str = "io.itch.itch";
const SETUP: &str = if cfg!(windows) { "itch-setup.exe" } else { "itch-setup" };

/// What the library says of a copy the itch app installed and still lists ([`ITCH_APP`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// The game has no copy of Heronite's besides.
    #[serde(default)]
    pub alone: bool,
    /// Its file on itch.io, when the app has other copies of the game to choose from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<i64>,
}

pub fn mark(game: &GameInfo) -> Option<Mark> {
    serde_json::from_value(game.install.rest.get(ITCH_APP)?.clone()).ok()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct App {
    setup: Option<String>,
    flatpak: bool,
}

/// What [`available`] found last; `None` before it looked.
static FOUND: Mutex<Option<Option<App>>> = Mutex::new(None);

/// Asks the desktop who opens the app's links: call it off the UI thread.
pub fn available() -> bool {
    let found = look();
    let here = found.is_some();
    *FOUND.lock().unwrap() = Some(found);
    here
}

/// [`found`] for the UI thread: on Linux, where looking runs a program, a first look that is not over
/// is not waited for ([`crate::plan::PrepSpec::itch_app`] looks again before the game starts).
fn for_play() -> Option<App> {
    if cfg!(windows) {
        return found();
    }
    let known = FOUND.lock().unwrap().clone();
    known.unwrap_or_else(|| {
        let home = heronite_platform::dirs::home();
        let only_one = !home.as_ref().is_some_and(|h| h.join(".var/app").join(FLATPAK_ID).exists());
        let setup = home.map(|h| h.join(".itch").join(SETUP)).filter(|f| only_one && f.is_file());
        // A link reaches the app whichever it is.
        Some(App { setup: setup.map(|f| f.to_string_lossy().into_owned()), flatpak: false })
    })
}

fn found() -> Option<App> {
    let known = FOUND.lock().unwrap().clone();
    known.unwrap_or_else(|| {
        available();
        FOUND.lock().unwrap().clone().flatten()
    })
}

fn look() -> Option<App> {
    let argv = link_handler::command(SCHEME)?;
    let (program, flatpak) = app_program(&argv)?;
    if !link_handler::exists(program) {
        return None;
    }
    let home = heronite_platform::dirs::home();
    let setup = || setup_beside(program, home.as_deref(), &Path::is_file).or_else(|| crate::probe::SystemProbe.which(SETUP));
    Some(App { setup: if flatpak { None } else { setup() }, flatpak })
}

/// The program of the app's link command, and whether it is the Flatpak. A Windows one that Wine
/// registered is not the app of this system.
fn app_program(argv: &[String]) -> Option<(&str, bool)> {
    let (program, args) = link_handler::program(argv)?;
    let name = link_handler::file_name(program).to_ascii_lowercase();
    match name.strip_suffix(".exe").filter(|_| cfg!(windows)).unwrap_or(&name) {
        "flatpak" => args.iter().any(|a| a == FLATPAK_ID).then_some((program, true)),
        "itch" | "itch-setup" => Some((program, false)),
        _ => None,
    }
}

/// `itch-setup` keeps a copy of itself where it installs the app, one folder above the program of
/// each of its versions.
fn setup_beside(program: &str, home: Option<&Path>, is_file: &dyn Fn(&Path) -> bool) -> Option<String> {
    let dirs = Path::new(program).ancestors().skip(1).take(2).map(Path::to_path_buf);
    let own = home.filter(|_| !cfg!(windows)).map(|h| h.join(".itch"));
    dirs.chain(own).map(|dir| dir.join(SETUP)).find(|f| f.is_absolute() && is_file(f)).map(|f| f.to_string_lossy().into_owned())
}

/// The app's own database, a butler one like Heronite's, when it has one.
pub fn database() -> Option<PathBuf> {
    let in_dir = |dir: PathBuf| Some(dir.join("itch").join("db").join("butler.db")).filter(|f| f.is_file());
    if cfg!(windows) {
        return in_dir(std::env::var_os("APPDATA").map(PathBuf::from)?);
    }
    let home = heronite_platform::dirs::home()?;
    let flatpak = || in_dir(home.join(".var/app").join(FLATPAK_ID).join("config"));
    let own = || {
        let set = if heronite_platform::flatpak::active() {
            heronite_platform::flatpak::host_xdg("XDG_CONFIG_HOME", ".config")
        } else {
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        };
        in_dir(set.unwrap_or_else(|| home.join(".config")))
    };
    // Only the games of the app that gets the links: the other one cannot start them.
    match found() {
        Some(app) if app.flatpak => flatpak(),
        Some(_) => own(),
        None => own().or_else(flatpak),
    }
}

pub(crate) fn install_uri(game: &GameInfo, upload: Option<i64>) -> String {
    let upload = upload.map(|id| format!("&upload_id={id}")).unwrap_or_default();
    format!("{SCHEME}://install?game_id={}{upload}", crate::epic_launcher::encode(&game.app_name))
}

/// The game's page in the app, with its updates and its uninstall.
pub(crate) fn manage_uri(game: &GameInfo) -> String {
    format!("{SCHEME}://games/{}", crate::epic_launcher::encode(&game.app_name))
}

/// A game the itch app installed, started by it. `own_start`: a program or arguments are set for
/// the game.
pub(crate) fn build(probe: &dyn Probe, game: &GameInfo, mark: &Mark, own_start: bool) -> LaunchPlan {
    let folder = game.install.install_path.as_deref().unwrap_or_default();
    if folder.is_empty() || !probe.exists(folder) {
        return LaunchPlan::Unavailable(tr!("Install folder not found: {install_path}", install_path = folder));
    }
    plan(for_play(), game, folder, mark, own_start, heronite_platform::flatpak::active())
}

fn plan(app: Option<App>, game: &GameInfo, folder: &str, mark: &Mark, own_start: bool, sandboxed: bool) -> LaunchPlan {
    let Some(app) = app else { return LaunchPlan::Unavailable(StoreLauncher::Itch.missing_or_choose()) };
    let setup = app.setup.filter(|_| mark.upload.is_none());
    let link = || format!("{}&launch", install_uri(game, mark.upload));
    // The host's processes are out of sight of Heronite's Flatpak.
    if sandboxed {
        return LaunchPlan::Browser { url: link() };
    }
    let linked = setup.is_none();
    let command = match setup {
        Some(program) => {
            let args = ["--appname", "itch", "--run-game", &game.app_name].map(String::from).to_vec();
            Command { program, args, ..Default::default() }
        }
        None => crate::clients::link_command(&link()),
    };
    let mut notes = vec![format!("The {NAME} installed the game and starts it, with the launch options set there")];
    if linked {
        notes.push("The app asks before it starts a game from a link".into());
    }
    if own_start {
        notes.push(format!("The {NAME} does not take the program or the arguments set for the game"));
    }
    LaunchPlan::Native(ProcessPlan {
        command,
        notes,
        prep: PrepSpec { itch_app: !cfg!(windows), ..Default::default() },
        // A link, or a game that needs the app's window: the app starts it later.
        handoff: Some(Handoff {
            folder: Some(folder.to_string()),
            exit_ignored: linked && cfg!(windows),
            asks_first: linked,
            ..Default::default()
        }),
        ..Default::default()
    })
}

/// The app as if [`available`] had found it with this `itch-setup`, or not at all.
#[cfg(all(test, unix))]
pub(crate) fn pretend(setup: Option<&str>) {
    *FOUND.lock().unwrap() = Some(setup.map(|s| App { setup: Some(s.into()), flatpak: false }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn game() -> GameInfo {
        serde_json::from_value(json!({
            "runner": "itch", "app_name": "42", "is_installed": true,
            "install": {"install_path": "/games/g", ITCH_APP: {"alone": true}}
        }))
        .unwrap()
    }

    #[test]
    fn only_the_apps_own_handlers_are_the_app() {
        let app = |exec: &str| {
            let argv: Vec<String> = exec.split(' ').map(String::from).collect();
            app_program(&argv).map(|(p, flatpak)| (p.to_string(), flatpak))
        };
        assert_eq!(app("/home/me/.itch/itch"), Some(("/home/me/.itch/itch".into(), false)));
        assert_eq!(app("env A=1 itch-setup --prefer-launch"), Some(("itch-setup".into(), false)));
        assert_eq!(app("/usr/bin/flatpak run --command=itch-run io.itch.itch @@u @@"), Some(("/usr/bin/flatpak".into(), true)));
        for other in ["flatpak run com.usebottles.bottles", "/opt/itchy/itchy", "env WINEPREFIX=/p wine itch-setup.exe", "heronite-rs"] {
            assert_eq!(app(other), None, "{other}");
        }
        assert_eq!(app(r"C:\Users\me\AppData\Local\itch\itch-setup.exe --appname itch").is_some(), cfg!(windows));
    }

    #[test]
    fn itch_setup_is_found_beside_any_version_of_the_app() {
        let root = if cfg!(windows) { r"C:\Users\me\AppData\Local\itch" } else { "/home/me/.itch" };
        let setup = Path::new(root).join(SETUP);
        let find = |program: PathBuf| setup_beside(&program.to_string_lossy(), Some(Path::new("/home/me")), &|f| f == setup);
        let here = Some(setup.to_string_lossy().into_owned());
        assert_eq!(find(setup.clone()), here);
        assert_eq!(find(Path::new(root).join("itch")), here);
        assert_eq!(find(Path::new(root).join("app-26.22.0").join("itch")), here);
        assert_eq!(find(PathBuf::from("itch")), here.filter(|_| !cfg!(windows)));
    }

    #[test]
    fn a_game_starts_without_the_apps_window_and_is_followed_in_its_folder() {
        let setup = App { setup: Some("/home/me/.itch/itch-setup".into()), flatpak: false };
        let game = game();
        let own = mark(&game).unwrap();
        let started = |app: &App, mark: &Mark, own_start| plan(Some(app.clone()), &game, "/games/g", mark, own_start, false);
        let LaunchPlan::Native(p) = started(&setup, &own, true) else { panic!() };
        assert_eq!(p.command.program, "/home/me/.itch/itch-setup");
        assert_eq!(p.prep.itch_app, !cfg!(windows), "looked for again in the background");
        assert_eq!(p.command.args, ["--appname", "itch", "--run-game", "42"]);
        assert_eq!(p.handoff, Some(Handoff { folder: Some("/games/g".into()), ..Default::default() }));
        assert!(p.notes.iter().any(|n| n.contains("arguments")), "{:?}", p.notes);

        // The app's shortcut picks the copy by itself: a link names it.
        let one_of_two = Mark { alone: true, upload: Some(7) };
        let link = |plan: LaunchPlan| {
            let process = plan.process().unwrap();
            assert!(process.handoff.as_ref().is_some_and(|h| h.asks_first), "the app asks before it starts one");
            process.command.args.last().cloned().unwrap()
        };
        assert_eq!(link(started(&setup, &one_of_two, false)), "itch://install?game_id=42&upload_id=7&launch");
        let flatpak = App { setup: None, flatpak: true };
        assert_eq!(link(started(&flatpak, &own, false)), "itch://install?game_id=42&launch");

        let in_sandbox = plan(Some(setup), &game, "/games/g", &own, false, true);
        assert_eq!(in_sandbox, LaunchPlan::Browser { url: "itch://install?game_id=42&launch".into() });
        assert!(matches!(plan(None, &game, "/games/g", &own, false, false), LaunchPlan::Unavailable(_)));
    }

    #[test]
    fn links_cannot_carry_another_action() {
        let game = GameInfo { app_name: "4&launch".into(), ..Default::default() };
        assert_eq!(install_uri(&game, None), "itch://install?game_id=4%26launch");
        assert_eq!(manage_uri(&game), "itch://games/4%26launch");
    }
}
