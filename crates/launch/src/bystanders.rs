//! Programs a game leaves running that are neither the game nor its launcher.

use std::path::Path;

use heronite_data::clients::Client;

use crate::procs::Procs;

/// By name alone (lowercase, without `.exe`): browsers (Stop would close the user's), crash reporters,
/// Windows' own and what stores run beside a game.
const NAMES: &[&str] = &[
    "chrome",
    "chromium",
    "msedge",
    "firefox",
    "firefox-bin",
    "librewolf",
    "opera",
    "brave",
    "brave-browser",
    "vivaldi",
    "vivaldi-bin",
    "zen",
    "zen-bin",
    "chrome_crashpad_handler",
    "crashpad_handler",
    "crashreportclient",
    "crashreporter",
    "crashsender",
    "unitycrashhandler32",
    "unitycrashhandler64",
    "werfault",
    "conhost",
    "explorer",
    "notepad",
    "epicwebhelper",
    "eosoverlayrenderer-win32-shipping",
    "eosoverlayrenderer-win64-shipping",
    "epiconlineservicesuserhelper",
    "galaxycommunication",
];

/// In the names of programs that go on by themselves after a game. Not just "crash" or "server":
/// Crash Bandicoot and Observer are games.
const HELPER_WORDS: &[&str] = &["crashhandler", "crashpad", "crashreport", "crashsend", "helper", "updater"];
const HELPER_ENDS: &[&str] = &["-server", "_server", "daemon", "dedicatedserver", "service", "update"];

const STEAM: &[&str] = &["steam.exe", "steamwebhelper.exe", "steamservice.exe", "steam", "steamwebhelper"];

/// Part of the path of a store client's programs (lowercase): some have names a game's may have too
/// (`launcher.exe`, `agent.exe`).
fn client_folders(client: Client) -> &'static [&'static str] {
    match client {
        Client::BattleNet => &["/battle.net/"],
        Client::Ea => &["/electronic arts/", "/ea desktop/"],
        Client::Ubisoft => &["/ubisoft game launcher/", "/ubisoft connect/"],
        Client::Rockstar => &["/rockstar games/launcher/", "/rockstar games/social club/"],
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Whether the program at `path` is a store's client, which outlives the game it starts.
fn is_store_client(path: &str) -> bool {
    let path = path.replace('\\', "/").to_lowercase();
    let name = file_name(&path);
    let of = |client: &Client| client.programs().contains(&name) && client_folders(*client).iter().any(|f| path.contains(f));
    // `~/.itch` or `%LOCALAPPDATA%\itch`, and its butler in its data folder: its games are in neither.
    let itch = ["itch", "itch.exe", "butler", "butler.exe"].contains(&name)
        && ["/.itch/app-", "/itch/app-", "/itch/broth/"].iter().any(|f| path.contains(f));
    Client::ALL.iter().any(of) || (STEAM.contains(&name) && path.contains("/steam")) || itch
}

fn name_of(procs: &dyn Procs, pid: u32, path: Option<&str>) -> Option<String> {
    let name = path.map(|p| file_name(p).to_string()).or_else(|| procs.comm(pid))?.to_lowercase();
    Some(name.strip_suffix(".exe").map(str::to_string).unwrap_or(name))
}

/// Whether `pid` runs one of `programs` (file names, lowercase): those Heronite runs alongside the game.
pub(crate) fn is_one_of(procs: &dyn Procs, pid: u32, programs: &[String]) -> bool {
    if programs.is_empty() {
        return false;
    }
    let path = procs.program_path(pid).map(|p| file_name(&p).to_lowercase());
    path.or_else(|| procs.comm(pid).map(|name| name.to_lowercase())).is_some_and(|name| programs.contains(&name))
}

/// Whether `pid` runs something that is never the game nor its launcher.
pub(crate) fn is_bystander(procs: &dyn Procs, pid: u32) -> bool {
    let path = procs.program_path(pid);
    name_of(procs, pid, path.as_deref()).is_some_and(|name| NAMES.contains(&name.as_str())) || path.is_some_and(|p| is_store_client(&p))
}

/// Whether `pid` runs a store's client: a game may still be to come from it.
pub(crate) fn is_client(procs: &dyn Procs, pid: u32) -> bool {
    procs.program_path(pid).is_some_and(|path| is_store_client(&path))
}

/// Whether `pid`, which nothing but its folder or what started it ties to the game, looks like a
/// helper that stays after it: an updater, a server, a crash reporter.
fn is_helper(procs: &dyn Procs, pid: u32) -> bool {
    let name = name_of(procs, pid, procs.program_path(pid).as_deref()).unwrap_or_default();
    helper_name(&name)
}

fn helper_name(name: &str) -> bool {
    HELPER_WORDS.iter().any(|word| name.contains(word)) || HELPER_ENDS.iter().any(|end| name.ends_with(end))
}

/// An external launch has no parent process we can trust. Store clients and shared hosts can
/// themselves be the executable in a shortcut or a manually added game.
pub(crate) fn outside_client(path: &str, bundled: bool) -> bool {
    let file = file_name(path).to_lowercase();
    let name = file.strip_suffix(".exe").unwrap_or(&file);
    NAMES.contains(&name)
        || STEAM.contains(&file.as_str())
        || is_store_client(path)
        || (file != "launcher.exe" && Client::ALL.iter().any(|client| client.programs().contains(&file.as_str())))
        || matches!(
            name,
            "epicgameslauncher"
                | "galaxyclient"
                | "galaxyclientservice"
                | "amazon games"
                | "amazon games app"
                | "playnite.desktopapp"
                | "playnite.fullscreenapp"
                | "itch"
                | "legendary"
                | "heroic"
                | "lutris"
                | "bottles"
                | "faugus-launcher"
                | "heronite-rs"
                | "flatpak"
                | "flatpak-spawn"
                | "snap"
                | "snap-confine"
                | "snap-exec"
                | "wine"
                | "wine64"
                | "wineserver"
                | "proton"
                | "cmd"
                | "powershell"
                | "pwsh"
                | "rundll32"
                | "wscript"
                | "cscript"
                | "sh"
                | "bash"
                | "dash"
                | "zsh"
                | "fish"
                | "ksh"
                | "umu-run"
                | "umu-run.py"
                | "gamemoderun"
                | "prime-run"
                | "mangohud"
                | "prismlauncher"
                | "env"
                | "gamescope"
                | "gamescopereaper"
                | "reaper"
        )
        || (!bundled
            && matches!(
                name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'),
                "python" | "pythonw" | "java" | "javaw" | "node" | "mono" | "lua" | "ruby" | "perl"
            ))
}

/// An installation folder alone isn't enough to identify launchers, installers or helpers.
pub(crate) fn outside_helper(path: &str) -> bool {
    let file = file_name(path).to_lowercase();
    let name = file.strip_suffix(".exe").unwrap_or(&file);
    helper_name(name)
        || path.split(['/', '\\']).any(|dir| dir.eq_ignore_ascii_case("_CommonRedist") || dir.eq_ignore_ascii_case("__Installer"))
        || name.ends_with("launcher")
        || ["unins", "vc_redist", "vcredist", "easyanticheat", "dxsetup", "setup"].iter().any(|s| name.starts_with(s))
        || matches!(name, "redprelauncher" | "unrealcefsubprocess" | "blizzarderror" | "unitycrashhandler64" | "crashpad_handler")
}

/// Whether `pid`, found only by where it runs from, is something that stays open after a game.
pub(crate) fn stays_after_a_game(procs: &dyn Procs, pid: u32) -> bool {
    is_bystander(procs, pid) || is_helper(procs, pid)
}

/// The processes of `target`, the program or folder the user chose. In a folder, what is never the
/// game and the `companions` Heronite runs with it do not count.
pub(crate) fn chosen_pids(procs: &dyn Procs, target: &Path, companions: &[String]) -> Vec<u32> {
    let mut pids = procs.chosen_pids(target);
    let chosen = file_name(&target.to_string_lossy()).to_lowercase();
    let chosen = chosen.strip_suffix(".exe").unwrap_or(&chosen);
    pids.retain(|pid| {
        let itself = || name_of(procs, *pid, procs.program_path(*pid).as_deref()).is_some_and(|name| name == chosen);
        !(stays_after_a_game(procs, *pid) || is_one_of(procs, *pid, companions)) || itself()
    });
    pids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procs::FakeProcs;

    #[test]
    fn clients_are_told_by_their_folder_too() {
        assert!(is_store_client(r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\upc.exe"));
        assert!(is_store_client(r"D:\Steam\steam.exe"));
        assert!(is_store_client(r"C:\Program Files\Rockstar Games\Launcher\Launcher.exe"));
        assert!(!is_store_client(r"D:\Games\My Game\Launcher.exe"), "a game's own launcher");
        assert!(is_store_client("/home/me/.itch/app-26.22.0/itch"));
        assert!(is_store_client(r"C:\Users\me\AppData\Roaming\itch\broth\butler\versions\15.32.0\butler.exe"));
        assert!(!is_store_client("/home/me/.config/itch/apps/butler-game/butler"), "a game of the app");
        assert!(!is_store_client(r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\games\AC Syndicate\ACS.exe"));
    }

    #[test]
    fn a_companion_is_told_by_its_whole_name() {
        let procs = FakeProcs::new();
        // As Linux names it: cut short.
        procs.start(5, "GameModManager.", None);
        procs.set_program_path(5, r"Z:\games\G\GameModManager.exe");
        procs.start(6, "trainer.exe", None);
        let companions = ["gamemodmanager.exe".to_string(), "trainer.exe".to_string()];
        assert!(is_one_of(&procs, 5, &companions) && is_one_of(&procs, 6, &companions));
        assert!(!is_one_of(&procs, 5, &companions[1..]));
    }

    #[test]
    fn a_chosen_folder_leaves_out_what_is_no_game_and_a_chosen_program_does_not() {
        let procs = FakeProcs::new();
        let programs = ["game.exe", "UnityCrashHandler64.exe", "update-service.exe", "trainer.exe"];
        for (pid, path) in (5..).zip(programs.map(|name| format!("/games/G/{name}"))) {
            procs.start(pid, path.rsplit('/').next().unwrap(), None);
            procs.set_program_path(pid, &path);
        }
        let trainer = ["trainer.exe".to_string()];
        assert_eq!(chosen_pids(&procs, Path::new("/games/G"), &trainer), [5]);
        assert_eq!(chosen_pids(&procs, Path::new("/games/G/update-service.exe"), &trainer), [7]);
    }

    #[test]
    fn browsers_and_crash_reporters_are_told_by_name() {
        let procs = FakeProcs::new();
        procs.start(5, "chrome.exe", None);
        procs.start(6, "UnityCrashHandler64.exe", None);
        procs.start(7, "game.exe", None);
        procs.start(8, "upc.exe", None);
        procs.set_program_path(8, r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\upc.exe");
        procs.start(9, "ZenBound2.exe", None);
        assert_eq!([5, 6, 7, 8, 9].map(|pid| is_bystander(&procs, pid)), [true, true, false, true, false]);
        for (name, helper) in [
            ("GameUpdater.exe", true),
            ("save-daemon", true),
            ("CrashBandicootNSaneTrilogy.exe", false),
            ("DaemonXMachina.exe", false),
            ("TheObserver.exe", false),
        ] {
            procs.start(10, name, None);
            assert_eq!(is_helper(&procs, 10), helper, "{name}");
        }
    }
}
