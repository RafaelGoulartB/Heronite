use std::fs;
use std::path::Path;

use heronite_launch::probe::FakeProbe;
use heronite_shortcuts::steam_client::testing::start;
use heronite_shortcuts::steam_client::SteamClient;
use serde_json::json;

use super::*;

const WRAP: &str = "/data/tools/bin/heronite-steam-wrap";
const ON: Want = Want { on: true, hidden: false };
const HIDDEN: Want = Want { on: true, hidden: true };
const OFF: Want = Want { on: false, hidden: false };

fn line(old: &str, want: Want) -> Edit {
    edit(old, want, WRAP, &FakeProbe::default())
}

#[test]
fn an_empty_line_gets_mangohud() {
    assert_eq!(line("", ON), Edit::Line("mangohud %command%".into()));
    assert_eq!(line("", HIDDEN), Edit::Line("MANGOHUD_CONFIG=read_cfg,no_display=1 mangohud %command%".into()));
    assert_eq!(line("", OFF), Edit::Same);
}

#[test]
fn what_else_the_line_has_stays() {
    assert_eq!(
        line("PROTON_LOG=1 gamemoderun %command% -novid", ON),
        Edit::Line("PROTON_LOG=1 mangohud gamemoderun %command% -novid".into())
    );
    assert_eq!(
        line("PROTON_LOG=1 mangohud gamemoderun %command% -novid", OFF),
        Edit::Line("PROTON_LOG=1 gamemoderun %command% -novid".into())
    );
}

#[test]
fn a_line_of_arguments_alone_goes_after_the_command() {
    assert_eq!(line("-novid -console", ON), Edit::Line("mangohud %command% -novid -console".into()));
}

#[test]
fn a_game_that_has_it_already_is_left_as_it_is() {
    assert_eq!(line("mangohud %command%", ON), Edit::Same);
    // Started hidden on purpose: turning it on everywhere does not show it there.
    assert_eq!(line("MANGOHUD_CONFIG=read_cfg,no_display=1 mangohud %command%", ON), Edit::Same);
    assert_eq!(line("%command% -novid", OFF), Edit::Same);
}

#[test]
fn turning_it_off_keeps_a_limit_mangohud_holds() {
    let old = "MANGOHUD_CONFIG=read_cfg,fps_limit=60 mangohud %command%";
    let Edit::Line(new) = line(old, OFF) else { panic!("{:?}", line(old, OFF)) };
    assert!(new.contains("fps_limit=60") && new.contains("no_display") && new.contains("mangohud %command%"), "{new}");
    assert_eq!(line(&new, ON), Edit::Line(old.into()));
}

#[test]
fn lines_heronite_would_write_otherwise_are_left_alone() {
    // Shell syntax.
    assert_eq!(line("bash -c 'echo hi; %command%'", ON), Edit::Skip);
    assert_eq!(line("FOO=$(cat x) %command%", ON), Edit::Skip);
    // Not what Heronite would write for it: rewriting it would move or lose something.
    assert_eq!(line("mangohud gamemoderun PROTON_LOG=1 %command%", OFF), Edit::Skip);
    assert_eq!(line("LD_PRELOAD=\"\" %command%", ON), Edit::Skip);
}

#[test]
fn the_workaround_of_the_report_counts_as_on() {
    // #653: `MANGOHUD_CONFIG=no_display mangohud %command%`, typed in Steam.
    let typed = "MANGOHUD_CONFIG=no_display mangohud %command%";
    assert_eq!(line(typed, ON), Edit::Same);
    assert_eq!(line(typed, OFF), Edit::Line("MANGOHUD_CONFIG=no_display %command%".into()));
}

#[test]
fn in_gamescope_mangoapp_draws_it() {
    assert_eq!(line("gamescope -w 1920 -- %command%", ON), Edit::Line("gamescope -w 1920 --mangoapp -- %command%".into()));
}

#[test]
fn the_plan_counts_each_kind_of_game() {
    let games: Vec<Game> = [("1", "Empty"), ("2", "Has it"), ("3", "Shell"), ("4", "Unknown")]
        .iter()
        .map(|(id, name)| Game { app_id: id.to_string(), name: name.to_string() })
        .collect();
    let current: HashMap<String, String> = [("1", ""), ("2", "mangohud %command%"), ("3", "bash -c '%command%'")]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let (lines, summary) = plan(&games, &current, ON, WRAP, &FakeProbe::default());
    assert_eq!(lines, vec![("1".to_string(), "mangohud %command%".to_string())]);
    assert_eq!(
        summary,
        Summary { changed: 1, already: 1, skipped: vec!["Shell".into()], unknown: vec!["Unknown".into()], ..Default::default() }
    );
}

fn write(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

#[test]
fn the_library_has_the_games_read_and_installed_but_no_tools() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    write(
        &paths.steam_owned(),
        &json!({
            "games": [{"appId": "620", "name": "Portal 2"}, {"appId": "1628350", "name": "Steam Linux Runtime 3.0 (sniper)"}],
            "family": [{"appId": "570", "name": "Dota 2"}],
            "updatedAt": "2026-12-01T00:00:00Z",
        })
        .to_string(),
    );
    let home = dir.path().join("home");
    let root = home.join(".local/share/Steam");
    let apps = root.join("steamapps");
    for (id, name) in [("620", "Portal 2"), ("440", "Team Fortress 2"), ("2805730", "Proton 9.0")] {
        write(
            &apps.join(format!("appmanifest_{id}.acf")),
            &format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"{name}\"\n}}\n"),
        );
        fs::create_dir_all(apps.join("common").join(name)).unwrap();
    }
    let steam = crate::tests::steam_in(&home, root, "127.0.0.1:9");
    let ids = || library_games(&paths, &steam.locator).into_iter().map(|g| g.app_id).collect::<Vec<_>>();
    // The library read lists only games: installed apps it does not list (SteamVR, tools) stay out.
    assert_eq!(ids(), ["620", "570"]);
    // Not read yet: the installed apps but Proton.
    fs::remove_file(paths.steam_owned()).unwrap();
    assert_eq!(ids(), ["440", "620"]);
}

const LOCALCONFIG: &str = "\"UserLocalConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"apps\"\n\t\t\t\t{\n\t\t\t\t\t\"620\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-novid\"\n\t\t\t\t\t}\n\t\t\t\t\t\"440\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"bash -c '%command%'\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n";

fn games(ids: &[&str]) -> Vec<Game> {
    ids.iter().map(|id| Game { app_id: id.to_string(), name: format!("Game {id}") }).collect()
}

#[test]
fn with_steam_closed_its_file_changes_once_and_is_kept_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let home = dir.path().join("home");
    let root = home.join(".local/share/Steam");
    crate::tests::install(&root);
    let user = "314512607";
    write(&files::localconfig_vdf(&root, user), LOCALCONFIG);
    let steam = crate::tests::steam_in(&home, root.clone(), "127.0.0.1:9");
    let probe = FakeProbe::default();

    let (access, summary) = steam.set_mangohud_with(Access::Files, &paths, &games(&["620", "440", "570"]), HIDDEN, &probe).unwrap();
    assert_eq!(access, Access::Files);
    assert_eq!(summary, Summary { changed: 2, skipped: vec!["Game 440".into()], ..Default::default() });
    let lines = files::read_many_launch_options(&root, user, &["620", "440", "570"]).unwrap();
    assert_eq!(
        lines,
        [
            "MANGOHUD_CONFIG=read_cfg,no_display=1 mangohud %command% -novid",
            "bash -c '%command%'",
            "MANGOHUD_CONFIG=read_cfg,no_display=1 mangohud %command%"
        ]
    );
    let backup = files::localconfig_vdf(&root, user).with_file_name("localconfig.vdf.heronite.bak");
    assert_eq!(fs::read_to_string(backup).unwrap(), LOCALCONFIG);

    let (_, summary) = steam.set_mangohud_with(Access::Files, &paths, &games(&["620", "440", "570"]), OFF, &probe).unwrap();
    assert_eq!(summary.changed, 2);
    let lines = files::read_many_launch_options(&root, user, &["620", "440", "570"]).unwrap();
    assert_eq!(lines, ["%command% -novid", "bash -c '%command%'", ""]);
}

#[test]
fn steam_running_without_its_access_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let steam = crate::tests::steam_in(&dir.path().join("home"), dir.path().join("Steam"), "127.0.0.1:9");
    let err = steam.set_mangohud_with(Access::ReadOnly, &paths, &games(&["620"]), ON, &FakeProbe::default()).unwrap_err();
    assert_eq!(err, read_only_message());
}

#[test]
fn through_the_client_games_are_read_and_changed_many_at_a_time() {
    let fake = start(Box::new(|expr: &str| {
        if expr.contains("RegisterForAppDetails") {
            // 570 does not answer (the account does not have it).
            json!({"620": "-novid", "440": ""})
        } else {
            json!([620])
        }
    }));
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let mut steam = crate::tests::steam_in(&dir.path().join("home"), dir.path().join("Steam"), &fake.addr);
    steam.client = SteamClient::new(&fake.addr);
    let (access, summary) =
        steam.set_mangohud_with(Access::Client, &paths, &games(&["620", "440", "570"]), ON, &FakeProbe::default()).unwrap();
    assert_eq!(access, Access::Client);
    // 440 was changed in Steam meanwhile: Steam keeps its line.
    assert_eq!(summary, Summary { changed: 1, unknown: vec!["Game 570".into()], failed: vec!["Game 440".into()], ..Default::default() });
    let seen = fake.expressions.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(seen[0].contains("[620,440,570]"), "{}", seen[0]);
    assert!(seen[1].contains(r#"[[620,"-novid","mangohud %command% -novid"],[440,"","mangohud %command%"]]"#), "{}", seen[1]);
}

#[test]
fn with_steam_closed_a_change_made_meanwhile_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let root = home.join(".local/share/Steam");
    crate::tests::install(&root);
    let user = "314512607";
    write(&files::localconfig_vdf(&root, user), LOCALCONFIG);
    let mut other = None;
    files::change_launch_options(&root, user, &["620"], |now| {
        assert_eq!(now, ["-novid"]);
        // A game's own settings save while the change is worked out: it waits for it.
        let root = root.clone();
        let saving = std::thread::spawn(move || files::write_launch_options(&root, user, "570", "-x").unwrap());
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!saving.is_finished());
        other = Some(saving);
        vec![("620".into(), "mangohud %command% -novid".into())]
    })
    .unwrap();
    other.unwrap().join().unwrap();
    let lines = files::read_many_launch_options(&root, user, &["620", "570"]).unwrap();
    assert_eq!(lines, ["mangohud %command% -novid", "-x"]);
}

#[test]
#[cfg(target_os = "linux")]
fn mangohud_is_looked_for_where_steam_runs() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let mut probe = FakeProbe::default();
    let native = crate::tests::steam_in(&home, home.join(".local/share/Steam"), "127.0.0.1:9");
    crate::tests::install(&home.join(".local/share/Steam"));
    if !heronite_platform::flatpak::active() {
        assert_eq!(native.has_mangohud(&probe), Some(false));
        probe.bins.insert("mangohud".into(), "/usr/bin/mangohud".into());
        assert_eq!(native.has_mangohud(&probe), Some(true));
    }
    // Steam's Flatpak does not see the system's MangoHud: it needs the Flatpak layer.
    let root = home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam");
    crate::tests::install(&root);
    let flatpak = crate::tests::steam_in(&home, root, "127.0.0.1:9");
    assert!(flatpak.is_flatpak());
    if !Path::new("/var/lib/flatpak/runtime").join(FLATPAK_LAYER).exists() && !heronite_platform::flatpak::active() {
        assert_eq!(flatpak.has_mangohud(&probe), Some(false));
    }
    fs::create_dir_all(home.join(".local/share/flatpak/runtime").join(FLATPAK_LAYER)).unwrap();
    assert_eq!(flatpak.has_mangohud(&probe), Some(true));
}
