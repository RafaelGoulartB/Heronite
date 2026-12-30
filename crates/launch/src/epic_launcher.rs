//! The Windows launcher registered for Epic's protocol starts the game,
//! handles sign-in, updates and cloud saves. Both versions share the scheme.

pub mod installs;

use std::fmt::Write;

use heronite_data::models::GameInfo;
use heronite_i18n::tr;

use crate::plan::{ClientHandoff, Command, Handoff, LaunchPlan, ProcessPlan};
use crate::settings::GlobalSettings;

pub const KEY: &str = "heroniteUseEpicGamesLauncher";
const SCHEME: &str = "com.epicgames.launcher";
const PROGRAM: &str = "epicgameslauncher.exe";

/// Never use a Windows preference restored on Linux.
pub fn selected(settings: &GlobalSettings) -> bool {
    cfg!(windows) && settings.flag(KEY)
}

/// Opening an unrecognized game with Epic can start a second download.
pub fn manages(settings: &GlobalSettings, game: &GameInfo) -> bool {
    selected(settings) && registration(game).is_some()
}

pub fn registration(game: &GameInfo) -> Option<installs::Registration> {
    let folder = game.install.install_path.as_deref()?;
    installs::Sources::detect()?.read().registration(&game.app_name, folder)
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

#[cfg(not(windows))]
pub fn available() -> bool {
    false
}

#[cfg(any(windows, test))]
fn launcher_program(command: &str) -> Option<String> {
    let exe = crate::args::split_windows_args(command).into_iter().next()?;
    exe.rsplit(['/', '\\']).next()?.eq_ignore_ascii_case(PROGRAM).then_some(exe)
}

pub fn unavailable_message() -> &'static str {
    tr!("Install the Epic Games Launcher or choose Legendary in Stores and apps → Epic Games.")
}

/// Encode each value individually so neither a game id nor an argument
/// can add an action to the link.
fn encode(text: &str) -> String {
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

pub(crate) fn build(game: &GameInfo, app: &str, args: &[String], available: bool) -> LaunchPlan {
    if !available {
        return LaunchPlan::Unavailable(unavailable_message().into());
    }
    let mut uri = app_uri(game, app, "launch");
    uri.push_str("&silent=true");
    for arg in args {
        uri.push_str("&arg=");
        uri.push_str(&encode(arg));
    }
    let command = crate::clients::link_command(&uri);
    let folder = game.install.install_path.clone().filter(|p| !p.is_empty());
    // Epic can hand partner titles to another client without a known game
    // folder. In that case there is no process to follow after the request.
    let handoff = folder.map(|folder| handoff(folder, &command));
    LaunchPlan::Native(ProcessPlan {
        command,
        handoff,
        notes: vec!["Epic Games Launcher controls the executable, environment, language, offline mode and cloud saves.".into()],
        ..Default::default()
    })
}

fn handoff(folder: String, command: &Command) -> Handoff {
    let client = ClientHandoff {
        name: "Epic Games Launcher".into(),
        programs: vec![PROGRAM.into(), "epicwebhelper.exe".into()],
        main: PROGRAM.into(),
        join: command.clone(),
        quiet: true,
        ..Default::default()
    };
    Handoff { folder: Some(folder), client: Some(client), ..Default::default() }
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
        assert!(!p.ask_legendary && p.prep.is_empty());
        assert_eq!(p.command.program, "rundll32.exe");
        let uri =
            "com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=launch&silent=true&arg=-dx11&arg=a%26b";
        assert_eq!(p.command.args, ["url.dll,FileProtocolHandler", uri]);
        let h = p.handoff.unwrap();
        assert_eq!(h.folder, game.install.install_path);
        let client = h.client.unwrap();
        assert_eq!(client.join, p.command);
        assert_eq!(client.main, "epicgameslauncher.exe");
        assert!(matches!(build(&game, "Fortnite", &[], false), LaunchPlan::Unavailable(_)));
        let dlc = build(&game, "Editor", &[], true);
        assert_eq!(dlc.process().unwrap().command.args[1], "com.epicgames.launcher://apps/Editor?action=launch&silent=true");
    }

    #[test]
    fn legendary_is_the_default_and_the_setting_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let paths = heronite_data::DataPaths::at(dir.path());
        assert!(!selected(&GlobalSettings::load(&paths)));
        for on in [true, false] {
            heronite_data::game_config::set_global_setting(&paths, "", KEY, on.into()).unwrap();
            let global = GlobalSettings::load(&paths);
            assert_eq!(global.flag(KEY), on);
            assert_eq!(selected(&global), cfg!(windows) && on);
        }
    }
}
