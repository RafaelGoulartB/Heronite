//! The Amazon Games app in place of nile, on Windows, the only system it exists for.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use heronite_data::install_origins::same_install_path;
use heronite_data::models::GameInfo;
use heronite_data::{json_store, DataPaths};

use crate::link_handler;
use crate::plan::{ClientHandoff, Handoff, LaunchPlan, ProcessPlan};
use crate::store_launcher::StoreLauncher;

pub const KEY: &str = "heroniteUseAmazonGamesApp";
pub const NAME: &str = "Amazon Games app";
const SCHEME: &str = "amazon-games";
/// The app itself: it has no link to a game's page or to the library.
pub(crate) const APP: &str = "amazon-games:";
/// Lowercase: never the game.
const PROGRAMS: [&str; 3] = ["amazon games.exe", "amazon games ui.exe", "amazon games services.exe"];
const INSTALL: &str = "amazon-games://install/";
/// How long the app may take to open before it is no longer asked to install a game.
const READY: Duration = Duration::from_secs(90);

/// `Amazon Games.exe`, when the app is installed: who opens its links, else its usual folder.
pub(crate) fn program() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let registered = link_handler::command(SCHEME).and_then(|argv| app_program(&argv).map(PathBuf::from));
    let usual = std::env::var_os("LOCALAPPDATA").map(|dir| Path::new(&dir).join("Amazon Games").join("App").join("Amazon Games.exe"));
    registered.into_iter().chain(usual).find(|p| p.is_file())
}

fn app_program(argv: &[String]) -> Option<&str> {
    argv.first().map(String::as_str).filter(|p| PROGRAMS.contains(&link_handler::file_name(p).to_lowercase().as_str()))
}

/// Whether the app installed the copy of `app` in `folder` (`nile_store/amazon_app.json`).
pub fn installed_by_app(paths: &DataPaths, app: &str, folder: &str) -> bool {
    imported_folder(paths, app).is_some_and(|from| same_install_path(&from, folder))
}

/// The folder the game was imported from, when it came from the app.
pub fn imported_folder(paths: &DataPaths, app: &str) -> Option<String> {
    let file = paths.nile_store("amazon_app");
    if !file.exists() {
        return None;
    }
    let doc = json_store::read_value(&file).ok()?;
    doc.get("imported")?.get(app)?.as_str().map(str::to_string)
}

pub(crate) fn install_uri(game: &GameInfo) -> String {
    format!("{INSTALL}{}", crate::epic_launcher::encode(&game.app_name))
}

/// Opens one of the app's links, or the app. Waits while it starts: call it off the UI thread.
pub(crate) fn open(uri: &str) -> std::io::Result<()> {
    use heronite_platform::shell;

    if uri != APP && !uri.starts_with(INSTALL) {
        return shell::open(uri);
    }
    if uri == APP || !ready() {
        let Some(program) = program() else { return Err(std::io::ErrorKind::NotFound.into()) };
        shell::open(program)?;
    }
    if uri == APP {
        return Ok(());
    }
    // The app forgets a game asked for before it has finished opening.
    let asked = Instant::now();
    while !ready() {
        if asked.elapsed() > READY {
            log::warn!("the {NAME} did not finish opening: the game was not asked for");
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    shell::open(uri)
}

fn ready() -> bool {
    #[cfg(windows)]
    let running: Vec<String> = heronite_platform::process::snapshot().into_iter().map(|p| p.name).collect();
    #[cfg(not(windows))]
    let running: Vec<String> = Vec::new();
    takes_installs(&running)
}

/// Its service runs and its window has started all its processes.
fn takes_installs(running: &[String]) -> bool {
    let count = |program: &str| running.iter().filter(|p| p.eq_ignore_ascii_case(program)).count();
    count(PROGRAMS[2]) > 0 && count(PROGRAMS[1]) >= 4
}

/// A game the app installed, started by it. `own_start`: a program or arguments are set for the game.
pub(crate) fn build(game: &GameInfo, folder: &str, own_start: bool, available: bool) -> LaunchPlan {
    if !available {
        return LaunchPlan::Unavailable(StoreLauncher::Amazon.missing_or_choose());
    }
    let command = crate::clients::link_command(&format!("{SCHEME}://play/{}", crate::epic_launcher::encode(&game.app_name)));
    let mut notes = vec![format!("The {NAME} installed the game and starts it")];
    if own_start {
        notes.push(format!("The {NAME} does not take the program or the arguments set for the game"));
    }
    let client = ClientHandoff {
        name: NAME.into(),
        programs: PROGRAMS.map(String::from).to_vec(),
        main: PROGRAMS[0].into(),
        join: command.clone(),
        quiet: true,
        ..Default::default()
    };
    LaunchPlan::Native(ProcessPlan {
        command,
        notes,
        handoff: Some(Handoff { folder: Some(folder.to_string()), client: Some(client), ..Default::default() }),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "amzn1.adg.product.AAA";

    #[test]
    fn the_app_takes_an_install_only_when_it_has_finished_opening() {
        let running = |ui: usize, services: usize| {
            let mut list = vec!["Amazon Games.exe".to_string(); 1];
            list.extend(vec!["Amazon Games UI.exe".to_string(); ui]);
            list.extend(vec!["Amazon Games Services.exe".to_string(); services]);
            takes_installs(&list)
        };
        assert!(running(4, 1));
        assert!(!running(4, 0) && !running(2, 1) && !takes_installs(&[]));
    }

    #[test]
    fn only_amazons_program_is_the_handler() {
        let of = |exe: &str| app_program(&[exe.to_string(), "%1".into()]).is_some();
        assert!(of(r"C:\Users\me\AppData\Local\Amazon Games\App\Amazon Games.exe"));
        assert!(!of(r"C:\Program Files\Nile\nile.exe"));
        assert!(app_program(&[]).is_none());
    }

    #[test]
    fn the_app_owns_only_the_folder_it_installed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert!(!installed_by_app(&paths, ID, "/games/A"));
        json_store::write(&paths.nile_store("amazon_app"), &json!({"imported": {ID: "/games/A"}})).unwrap();
        assert!(installed_by_app(&paths, ID, "/games/A/"));
        assert!(!installed_by_app(&paths, ID, "/games/B"), "nile installed it again elsewhere");
    }

    #[test]
    fn the_app_starts_its_game_and_is_never_taken_for_it() {
        let game = GameInfo { app_name: ID.into(), runner: "nile".into(), ..Default::default() };
        let LaunchPlan::Native(p) = build(&game, r"C:\Amazon Games\Library\A", true, true) else { panic!() };
        assert_eq!(p.command.args.last().unwrap(), "amazon-games://play/amzn1.adg.product.AAA");
        assert!(p.notes.iter().any(|n| n.contains("arguments")));
        let handoff = p.handoff.unwrap();
        assert_eq!(handoff.folder.as_deref(), Some(r"C:\Amazon Games\Library\A"));
        let client = handoff.client.unwrap();
        assert!(client.programs.contains(&client.main) && client.join == p.command);
        assert_eq!(install_uri(&game), "amazon-games://install/amzn1.adg.product.AAA");
        assert!(matches!(build(&game, "A", false, false), LaunchPlan::Unavailable(_)));
    }
}
