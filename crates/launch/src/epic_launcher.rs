//! The launcher registered for Epic's protocol starts the game, handles
//! sign-in, updates and cloud saves. Both Windows versions and the Linux one
//! share the scheme.

pub mod installs;

use std::fmt::Write;
use std::sync::Mutex;

use heronite_data::models::GameInfo;

use crate::plan::{ClientHandoff, Command, Handoff, LaunchPlan, PrepSpec, ProcessPlan};
use crate::settings::GlobalSettings;
use crate::store_launcher::StoreLauncher;

/// Each system has its own: a preference restored from the other one must not
/// hand the games to a launcher nobody chose here.
pub const KEY: &str = if cfg!(windows) { "heroniteUseEpicGamesLauncher" } else { "heroniteUseEpicGamesLauncherLinux" };
pub const NAME: &str = "Epic Games Launcher";
pub const LIBRARY: &str = "com.epicgames.launcher://library";
const SCHEME: &str = "com.epicgames.launcher";
const PROGRAM: &str = "epicgameslauncher.exe";
/// The Linux launcher's program, which is no Windows one.
const NATIVE_PROGRAM: &str = "epicgameslauncher";

pub fn selected(settings: &GlobalSettings) -> bool {
    settings.flag(KEY)
}

/// Opening an unrecognized game with Epic can start a second download.
pub fn manages(settings: &GlobalSettings, game: &GameInfo) -> bool {
    selected(settings) && registration(game).is_some()
}

pub fn registration(game: &GameInfo) -> Option<installs::Registration> {
    let folder = game.install.install_path.as_deref()?;
    installs::Sources::detect()?.read().registration(&game.app_name, folder)
}

/// The [`registration`] of `game` with any Epic launcher here: also with one that no longer opens
/// Epic's links, its files are not Legendary's to delete.
pub fn owner(game: &GameInfo) -> Option<installs::Registration> {
    let folder = game.install.install_path.as_deref()?;
    installs::Sources::all().iter().find_map(|list| list.read().registration(&game.app_name, folder))
}

/// Whether the launcher that opens Epic's links now has the copy of `app` in `folder`: another one
/// would download it again. Call it off the UI thread.
pub(crate) fn has(app: &str, folder: &str) -> bool {
    available() && installs::Sources::detect().is_some_and(|s| s.read().registration(app, folder).is_some())
}

#[cfg(windows)]
pub fn available() -> bool {
    use heronite_platform::registry::{string, Hive};

    let association = format!(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{SCHEME}\UserChoice");
    let choice = string(Hive::CurrentUser, &association, "ProgId");
    let handler = choice.as_deref().filter(|s| !s.is_empty()).unwrap_or(SCHEME);
    let key = format!(r"Software\Classes\{handler}\shell\open\command");
    // A per-user association overrides the machine's, even when it belongs
    // to a different client or points at a launcher that was removed.
    [Hive::CurrentUser, Hive::LocalMachine]
        .into_iter()
        .find_map(|hive| string(hive, &key, ""))
        .and_then(|command| launcher_program(&command))
        .is_some_and(|exe| std::path::Path::new(&exe).is_file())
}

/// Asks the desktop who opens Epic's links: call it off the UI thread.
#[cfg(not(windows))]
pub fn available() -> bool {
    let found = look();
    *FOUND.lock().unwrap() = Some(found);
    found.is_some()
}

/// [`available`] as it was last looked for, for the UI thread.
pub fn available_now() -> bool {
    if cfg!(windows) {
        available()
    } else {
        found().is_some()
    }
}

/// What [`available`] found last: whether the launcher is the Flatpak.
static FOUND: Mutex<Option<Option<bool>>> = Mutex::new(None);

/// The Linux launcher that opens Epic's links (`true`: the Flatpak), looked for the first time. The
/// package and the Flatpak can both be installed, each with games the other knows nothing of.
fn found() -> Option<bool> {
    let known = *FOUND.lock().unwrap();
    known.unwrap_or_else(|| {
        available();
        FOUND.lock().unwrap().flatten()
    })
}

#[cfg(not(windows))]
fn look() -> Option<bool> {
    use crate::probe::Probe;

    let argv = heronite_platform::desktop_entry::link_handler(SCHEME)?.argv()?;
    let program = native_program(&argv)?;
    // An AppImage can be deleted and leave its entry behind. The sandbox of
    // Heronite's Flatpak does not see the host's programs.
    let path = std::path::Path::new(program);
    let here = || if path.is_absolute() { path.is_file() } else { crate::probe::SystemProbe.which(program).is_some() };
    let gone = !heronite_platform::flatpak::active() && !here();
    (!gone).then(|| path.file_name().is_some_and(|name| name == "flatpak"))
}

/// The program of an entry's command when it is Epic's Linux launcher: the
/// package, the AppImage (under any name that starts like it) or the Flatpak.
/// The Windows one registers itself too, through Wine, and its games are not
/// in the list of installs read here.
#[cfg(any(not(windows), test))]
fn native_program(argv: &[String]) -> Option<&str> {
    let mut words = argv.iter().map(String::as_str);
    let program = match words.next()? {
        env if env.rsplit('/').next() == Some("env") => words.find(|w| !w.contains('='))?,
        program => program,
    };
    let name = program.rsplit('/').next().unwrap_or_default();
    if name == "flatpak" {
        return words.any(|w| w == installs::FLATPAK_ID).then_some(program);
    }
    is_named(name, NATIVE_PROGRAM).then_some(program)
}

/// `EpicGamesLauncher`, `epic-games-launcher` and `EpicGamesLauncher-x86_64.AppImage` are all
/// `epicgameslauncher`.
#[cfg(any(not(windows), test))]
pub(crate) fn is_named(file: &str, program: &str) -> bool {
    let plain: String = file.chars().filter(char::is_ascii_alphanumeric).collect();
    plain.to_ascii_lowercase().starts_with(program)
}

#[cfg(any(windows, test))]
fn launcher_program(command: &str) -> Option<String> {
    let exe = crate::args::split_windows_args(command).into_iter().next()?;
    exe.rsplit(['/', '\\']).next()?.eq_ignore_ascii_case(PROGRAM).then_some(exe)
}

/// Encode each value individually so neither a game id nor an argument
/// can add an action to the link.
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            write!(out, "%{b:02X}").unwrap();
        }
    }
    out
}

fn app_uri(game: &GameInfo, app: &str, action: &str) -> String {
    let field = |key: &str| game.rest.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    // Older caches and separately launchable DLCs have only the artifact id,
    // which Epic also accepts.
    let id = match (field("namespace"), field("catalogItemId")) {
        (Some(ns), Some(item)) if app == game.app_name => format!("{}%3A{}%3A{}", encode(ns), encode(item), encode(app)),
        _ => encode(app),
    };
    format!("{SCHEME}://apps/{id}?action={action}")
}

pub fn install_uri(game: &GameInfo) -> String {
    app_uri(game, &game.app_name, "installer")
}

pub fn verify_uri(game: &GameInfo) -> String {
    app_uri(game, &game.app_name, "verify")
}

/// EGLv2 shows its own confirmation and owns the removal of the files.
pub fn uninstall_uri(game: &GameInfo) -> String {
    app_uri(game, &game.app_name, "uninstall")
}

/// The prefix the Linux launcher runs the Windows game `app` in.
fn prefix(app: &str) -> Option<String> {
    let data = installs::Sources::detect()?.journal?.parent()?.to_path_buf();
    Some(data.join("compat").join("compatdata").join(app).to_string_lossy().into_owned())
}

pub(crate) fn build(game: &GameInfo, app: &str, args: &[String], available: bool) -> LaunchPlan {
    if !available {
        return LaunchPlan::Unavailable(StoreLauncher::Epic.missing_or_choose());
    }
    let mut uri = app_uri(game, app, "launch");
    uri.push_str("&silent=true");
    for arg in args {
        uri.push_str("&arg=");
        uri.push_str(&encode(arg));
    }
    // The host's processes are out of sight of Heronite's Flatpak: the game
    // is opened and not followed.
    if heronite_platform::flatpak::active() {
        return LaunchPlan::Browser { url: uri };
    }
    let command = crate::clients::link_command(&uri);
    // Epic can hand partner titles to another client without a known game
    // folder. In that case there is no process to follow after the request.
    let folder = game.install.install_path.clone().filter(|p| !p.is_empty());
    // Windows was asked just now; here the answer is the last one.
    let again = folder.clone().filter(|_| !cfg!(windows)).map(|folder| (game.app_name.clone(), folder));
    let prep = PrepSpec { epic_launcher: again, ..Default::default() };
    let handoff = folder.map(|folder| handoff(folder, prefix(app).filter(|_| !cfg!(windows)), &command));
    LaunchPlan::Native(ProcessPlan {
        command,
        handoff,
        prep,
        notes: vec!["Epic Games Launcher controls the executable, environment, language, offline mode and cloud saves.".into()],
        ..Default::default()
    })
}

fn handoff(folder: String, prefix: Option<String>, command: &Command) -> Handoff {
    let client = ClientHandoff {
        name: NAME.into(),
        programs: vec![PROGRAM.into(), "epicwebhelper.exe".into()],
        main: PROGRAM.into(),
        native: (!cfg!(windows)).then(|| NATIVE_PROGRAM.into()),
        join: command.clone(),
        quiet: true,
        ..Default::default()
    };
    Handoff { folder: Some(folder), prefix, client: Some(client), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::models::InstallInfo;
    use serde_json::json;

    fn game() -> GameInfo {
        let mut game = GameInfo {
            app_name: "Fortnite".into(),
            runner: "legendary".into(),
            is_installed: true,
            install: InstallInfo { install_path: Some(r"D:\Epic Games\Fortnite".into()), ..Default::default() },
            ..Default::default()
        };
        game.rest.insert("namespace".into(), json!("fn"));
        game.rest.insert("catalogItemId".into(), json!("4fe75bbc5a674f4f9b356b5c90567da5"));
        game
    }

    #[test]
    fn recognizes_both_epic_handlers_and_leaves_other_clients_alone() {
        for exe in [
            r"C:\Program Files (x86)\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe",
            r"C:\Users\me\AppData\Local\Epic Games\Launcher\EpicGamesLauncher.exe",
        ] {
            assert_eq!(launcher_program(&format!(r#""{exe}" "%1""#)).as_deref(), Some(exe));
        }
        assert!(launcher_program(r#""C:\Other\App.exe" "%1""#).is_none());
        assert!(launcher_program("").is_none());
    }

    #[test]
    fn installation_opens_epics_options_and_cannot_inject_another_action() {
        let mut game = game();
        assert_eq!(install_uri(&game), "com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=installer");
        assert_eq!(verify_uri(&game), "com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=verify");
        assert_eq!(uninstall_uri(&game), "com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=uninstall");
        game.rest.clear();
        game.app_name = "A B?action=uninstall&x=/".into();
        assert_eq!(install_uri(&game), "com.epicgames.launcher://apps/A%20B%3Faction%3Duninstall%26x%3D%2F?action=installer");
    }

    #[test]
    fn the_official_launcher_owns_sign_in_and_cloud_saves_but_the_game_is_tracked() {
        let game = game();
        let plan = build(&game, &game.app_name, &["-dx11".into(), "a&b".into()], true);
        let LaunchPlan::Native(p) = plan else { panic!("{plan:?}") };
        let again = (!cfg!(windows)).then(|| ("Fortnite".to_string(), r"D:\Epic Games\Fortnite".to_string()));
        assert!(!p.ask_legendary);
        assert_eq!(p.prep, PrepSpec { epic_launcher: again, ..Default::default() });
        let uri =
            "com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=launch&silent=true&arg=-dx11&arg=a%26b";
        assert_eq!(p.command, crate::clients::link_command(uri));
        let h = p.handoff.unwrap();
        assert_eq!(h.folder, game.install.install_path);
        let client = h.client.unwrap();
        assert_eq!(client.join, p.command);
        assert_eq!(client.main, "epicgameslauncher.exe");
        assert!(matches!(build(&game, "Fortnite", &[], false), LaunchPlan::Unavailable(_)));
        let dlc = build(&game, "Editor", &[], true);
        let link = dlc.process().unwrap().command.args.last().cloned();
        assert_eq!(link.as_deref(), Some("com.epicgames.launcher://apps/Editor?action=launch&silent=true"));
    }

    #[test]
    fn the_linux_launcher_is_told_from_the_windows_one_in_wine() {
        let program = |exec: &str| native_program(&exec.split(' ').map(String::from).collect::<Vec<_>>()).map(String::from);
        for (exec, found) in [
            ("EpicGamesLauncher", Some("EpicGamesLauncher")),
            ("env A=1 /usr/bin/epic-games-launcher", Some("/usr/bin/epic-games-launcher")),
            ("/home/me/Apps/EpicGamesLauncher-x86_64.AppImage", Some("/home/me/Apps/EpicGamesLauncher-x86_64.AppImage")),
            ("/usr/bin/flatpak run --command=EpicGamesLauncher com.epicgames.launcher @@u @@", Some("/usr/bin/flatpak")),
            ("flatpak run com.usebottles.bottles", None),
            ("env WINEPREFIX=/home/me/.wine wine start /ProgIDOpen com.epicgames.launcher", None),
            (r"wine C:\EpicGamesLauncher.exe", None),
            ("heroic", None),
        ] {
            assert_eq!(program(exec).as_deref(), found, "{exec}");
        }
    }
}
