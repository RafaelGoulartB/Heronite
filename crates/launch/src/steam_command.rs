//! The user's own command for starting Steam games (Settings → "Steam launch command"), for
//! another Steam client such as Aurora, instead of Steam's `steam://rungameid/<id>`.

use heronite_data::models::GameInfo;
use heronite_i18n::tr;

use crate::args::split_args_for;
use crate::plan::{Command, Handoff, LaunchPlan, ProcessPlan};
use crate::probe::Probe;
use crate::settings::GlobalSettings;
use crate::steam::SteamLocator;

/// Global setting: the command; `{id}` stands for the game's Steam app id. Empty: Steam's own.
pub const KEY: &str = "heroniteSteamLaunchCommand";

/// What starts a Steam game while the setting is empty.
pub const DEFAULT: &str = "steam://rungameid/{id}";

/// The command the user set, when it is not Steam's own.
pub fn of(global: &GlobalSettings) -> Option<String> {
    global.string(KEY).map(|c| c.trim().to_string()).filter(|c| !c.is_empty() && c != DEFAULT)
}

/// The game's folder in its Steam library, where the session finds the game.
pub fn folder(global: &GlobalSettings, probe: &dyn Probe, game: &GameInfo, app_id: &str) -> Option<String> {
    game.install
        .install_path
        .clone()
        .filter(|p| !p.trim().is_empty())
        .or_else(|| SteamLocator::detect(global, probe).install_dir(app_id).map(|d| d.to_string_lossy().into_owned()))
}

/// The plan that starts `app_id` with `command`: an address (`aurora://run/{id}`) opens with the
/// desktop's default app, anything else runs as a program. Another client may hand the game to
/// its window and return at once, so the session follows what runs from `folder`.
pub fn plan(probe: &dyn Probe, command: &str, app_id: &str, folder: Option<String>) -> LaunchPlan {
    let line = if command.contains("{id}") { command.replace("{id}", app_id) } else { format!("{} {app_id}", command.trim()) };
    let uri = is_uri(&line);
    let (program, args) = if uri {
        (opener().to_string(), vec![line])
    } else {
        // A Windows path keeps its backslashes (`C:\Tools\aurora.exe launch {id}`).
        let mut parts = split_args_for(cfg!(windows), &line);
        if parts.is_empty() {
            return LaunchPlan::Unavailable(tr!("This game has no launch method").into());
        }
        let program = parts.remove(0);
        if probe.which(&program).is_none() && !probe.exists(&program) {
            return LaunchPlan::Unavailable(tr!("{launcher} was not found on this PC", launcher = program));
        }
        (program, parts)
    };
    let folder = folder.filter(|f| probe.exists(f));
    LaunchPlan::Native(ProcessPlan {
        command: Command { program, args, env: Default::default(), cwd: folder.clone() },
        // Nothing to find the game by: the session ends with the command.
        handoff: folder.map(|folder| Handoff {
            folder: Some(folder),
            // `explorer.exe` returns 1 after passing the address on.
            exit_ignored: uri && cfg!(windows),
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn is_uri(line: &str) -> bool {
    let line = line.trim();
    !line.contains(char::is_whitespace)
        && line.split_once("://").is_some_and(|(scheme, _)| {
            scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        })
}

fn opener() -> &'static str {
    if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;

    fn global(command: &str) -> GlobalSettings {
        let mut map = serde_json::Map::new();
        map.insert(KEY.into(), command.into());
        GlobalSettings::from_defaults(map)
    }

    #[test]
    fn only_a_command_other_than_steams_own_counts() {
        assert_eq!(of(&global("")), None);
        assert_eq!(of(&global(DEFAULT)), None);
        assert_eq!(of(&global(" aurora launch {id} ")).as_deref(), Some("aurora launch {id}"));
    }

    #[test]
    fn a_program_gets_the_id_and_the_session_follows_the_games_folder() {
        let probe = FakeProbe::new("/home/u").with_bin("aurora", "/usr/bin/aurora").with_path("/lib/common/Portal");
        let LaunchPlan::Native(p) = plan(&probe, "aurora launch {id} --silent", "400", Some("/lib/common/Portal".into())) else { panic!() };
        assert_eq!(
            (p.command.program.as_str(), p.command.args.as_slice()),
            ("aurora", &["launch", "400", "--silent"].map(String::from)[..])
        );
        assert_eq!(p.command.cwd.as_deref(), Some("/lib/common/Portal"));
        assert_eq!(p.handoff.unwrap().folder.as_deref(), Some("/lib/common/Portal"));

        // Without `{id}`, the id goes last; with no folder, the session is the command.
        let LaunchPlan::Native(p) = plan(&probe, "aurora launch", "400", Some("/gone".into())) else { panic!() };
        assert_eq!(p.command.args, ["launch", "400"]);
        assert!(p.handoff.is_none() && p.command.cwd.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_path_keeps_its_backslashes() {
        let probe = FakeProbe::new("C:/Users/u").with_path(r"C:\Tools\Aurora\aurora.exe");
        let LaunchPlan::Native(p) = plan(&probe, r"C:\Tools\Aurora\aurora.exe launch {id}", "400", None) else { panic!() };
        assert_eq!(p.command.program, r"C:\Tools\Aurora\aurora.exe");
        assert_eq!(p.command.args, ["launch", "400"]);
    }

    #[test]
    fn an_address_opens_with_the_default_app_and_a_missing_program_says_so() {
        let probe = FakeProbe::new("/home/u");
        let LaunchPlan::Native(p) = plan(&probe, "aurora://run/{id}", "400", None) else { panic!() };
        assert_eq!((p.command.program.as_str(), p.command.args.as_slice()), (opener(), &["aurora://run/400".to_string()][..]));
        let LaunchPlan::Unavailable(why) = plan(&probe, "aurora launch {id}", "400", None) else { panic!() };
        assert!(why.contains("aurora"), "{why}");
    }
}
