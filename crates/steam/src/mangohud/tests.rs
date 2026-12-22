use std::fs;
use std::path::Path;

use heronite_launch::probe::FakeProbe;
use serde_json::json;

use super::*;

const WRAP: &str = "/data/tools/bin/heronite-steam-wrap";
const FILE: &str = "/home/u/.config/MangoHud/heronite-steam.conf";

fn on(old: &str) -> Edit {
    edit(old, true, FILE, WRAP, &FakeProbe::default())
}

fn off(old: &str) -> Edit {
    edit(old, false, FILE, WRAP, &FakeProbe::default())
}

fn with(rest: &str) -> String {
    format!("MANGOHUD_CONFIGFILE={FILE} {rest}")
}

#[test]
fn the_line_names_the_file_not_whether_it_shows() {
    assert_eq!(on(""), Edit::Line(with("mangohud %command%")));
    assert_eq!(off(&with("mangohud %command%")), Edit::Line(String::new()));
    assert_eq!(on(&with("mangohud %command%")), Edit::Same);
    assert_eq!(off(""), Edit::Same);
    // Turned off in the game's own settings: it stays so.
    assert_eq!(on(&with("%command%")), Edit::Same);
    // The file moved (another XDG_CONFIG_HOME): the line follows it, and still goes when turned off.
    let before = "MANGOHUD_CONFIGFILE=/old/MangoHud/heronite-steam.conf mangohud %command%";
    assert_eq!(on(before), Edit::Line(with("mangohud %command%")));
    assert_eq!(off(before), Edit::Line(String::new()));
}

#[test]
fn what_else_the_line_has_stays() {
    assert_eq!(
        on("PROTON_LOG=1 gamemoderun %command% -novid"),
        Edit::Line(format!("PROTON_LOG=1 {}", with("mangohud gamemoderun %command% -novid")))
    );
    assert_eq!(
        off(&format!("PROTON_LOG=1 {}", with("mangohud gamemoderun %command% -novid"))),
        Edit::Line("PROTON_LOG=1 gamemoderun %command% -novid".into())
    );
    // Without `%command%`, Steam puts the line after the game's command.
    assert_eq!(on("-novid -console"), Edit::Line(with("mangohud %command% -novid -console")));
    assert_eq!(on("gamescope -w 1920 -- %command%"), Edit::Line(with("gamescope -w 1920 --mangoapp -- %command%")));
}

#[test]
fn a_game_with_a_mangohud_of_its_own_keeps_it() {
    for own in [
        "mangohud %command%",
        "MANGOHUD_CONFIG=read_cfg,no_display=1 mangohud %command%",
        // #653: typed in Steam.
        "MANGOHUD_CONFIG=no_display mangohud %command%",
        "MANGOHUD=1 %command%",
        "MANGOHUD_CONFIGFILE=/elsewhere.conf mangohud %command%",
    ] {
        assert_eq!(on(own), Edit::Own, "{own}");
        assert_eq!(off(own), Edit::Same, "{own}");
    }
}

#[test]
fn lines_heronite_would_write_otherwise_are_left_alone() {
    assert_eq!(on("bash -c 'echo hi; %command%'"), Edit::Skip);
    assert_eq!(on("FOO=$(cat x) %command%"), Edit::Skip);
    assert_eq!(on("gamemoderun PROTON_LOG=1 %command%"), Edit::Skip);
    assert_eq!(on("LD_PRELOAD=\"\" %command%"), Edit::Skip);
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

const LOCALCONFIG: &str = "\"UserLocalConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"apps\"\n\t\t\t\t{\n\t\t\t\t\t\"620\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-novid\"\n\t\t\t\t\t}\n\t\t\t\t\t\"440\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"bash -c '%command%'\"\n\t\t\t\t\t}\n\t\t\t\t\t\"730\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"mangohud %command%\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n";

/// Linux only, as MangoHud: the line names a Linux path.
#[cfg(target_os = "linux")]
mod linux {
    use heronite_shortcuts::steam_client::testing::start;
    use heronite_shortcuts::steam_client::SteamClient;

    use super::*;

    fn games(ids: &[&str]) -> Vec<Game> {
        ids.iter().map(|id| Game { app_id: id.to_string(), name: format!("Game {id}") }).collect()
    }

    /// A machine with MangoHud, its home in `home`.
    fn probe(home: &Path) -> FakeProbe {
        let mut p = FakeProbe { home: home.to_string_lossy().into_owned(), ..Default::default() };
        p.bins.insert("mangohud".into(), "/usr/bin/mangohud".into());
        p
    }

    struct Setup {
        _dir: tempfile::TempDir,
        paths: DataPaths,
        root: PathBuf,
        probe: FakeProbe,
        steam: Steam,
    }

    const USER: &str = "314512607";

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let home = dir.path().join("home");
        let root = home.join(".local/share/Steam");
        crate::tests::install(&root);
        write(&files::localconfig_vdf(&root, USER), LOCALCONFIG);
        let steam = crate::tests::steam_in(&home, root.clone(), "127.0.0.1:9");
        let probe = probe(&home);
        Setup { _dir: dir, paths, root, probe, steam }
    }

    impl Setup {
        fn sync(&self, games: &[Game], on: bool) -> Option<Summary> {
            self.steam.sync_with(|| Access::Files, &self.paths, games, on, &self.probe).unwrap().map(|(_, s)| s)
        }

        fn lines(&self, ids: &[&str]) -> Vec<String> {
            files::read_many_launch_options(&self.root, USER, ids).unwrap()
        }
    }

    #[test]
    fn with_steam_closed_each_game_gets_the_line_once_and_loses_it_when_turned_off() {
        let s = setup();
        let file = heronite_launch::mangohud::steam::path(&s.probe);
        let file_text = file.to_string_lossy().into_owned();
        let marked = |rest: &str| format!("MANGOHUD_CONFIGFILE={file_text} {rest}");
        let ids = ["620", "440", "570", "730"];
        let summary = s.sync(&games(&ids), true).unwrap();
        assert_eq!(
            summary,
            Summary { on: true, changed: 2, own: vec!["Game 730".into()], skipped: vec!["Game 440".into()], ..Default::default() }
        );
        assert_eq!(
            s.lines(&ids),
            [marked("mangohud %command% -novid"), "bash -c '%command%'".into(), marked("mangohud %command%"), "mangohud %command%".into()]
        );
        let backup = files::localconfig_vdf(&s.root, USER).with_file_name("localconfig.vdf.heronite.bak");
        assert_eq!(fs::read_to_string(backup).unwrap(), LOCALCONFIG);

        // Nothing new: Steam is not read. A game new to the library gets it.
        assert_eq!(s.sync(&games(&ids), true), None);
        let more = games(&["620", "440", "570", "730", "999"]);
        assert_eq!(s.sync(&more, true).map(|s| s.changed), Some(1));
        assert_eq!(s.lines(&["999"]), [marked("mangohud %command%")]);

        // Turned off: only the games Heronite put it in change.
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "x").unwrap();
        let summary = s.sync(&more, false).unwrap();
        assert_eq!(summary, Summary { on: false, changed: 3, ..Default::default() });
        assert_eq!(
            s.lines(&["620", "440", "570", "730", "999"]),
            ["%command% -novid", "bash -c '%command%'", "", "mangohud %command%", ""]
        );
        assert!(!file.exists(), "no game reads it any more");
        assert_eq!(s.sync(&more, false), None);
    }

    #[test]
    fn without_mangohud_where_steam_runs_nothing_changes() {
        let mut s = setup();
        s.probe.bins.clear();
        let err = s.steam.sync_with(|| Access::Files, &s.paths, &games(&["620"]), true, &s.probe).unwrap_err();
        assert!(err.contains("Settings → MangoHud"), "{err}");
        assert_eq!(s.lines(&["620"]), ["-novid"]);
        // Taking it out needs no MangoHud.
        assert_eq!(s.sync(&games(&["620"]), false), None);
    }

    #[test]
    fn steam_running_without_its_access_changes_nothing_and_is_tried_again() {
        let s = setup();
        let err = s.steam.sync_with(|| Access::ReadOnly, &s.paths, &games(&["620"]), true, &s.probe).unwrap_err();
        assert_eq!(err, read_only_message());
        assert_eq!(s.sync(&games(&["620"]), true).map(|s| s.changed), Some(1));
    }

    #[test]
    fn through_the_client_games_are_read_and_changed_many_at_a_time() {
        let fake = start(Box::new(|expr: &str| {
            if expr.contains("RegisterForAppDetails") {
                // 570 does not answer (the account does not have it).
                json!({"620": "-novid", "440": ""})
            } else {
                // 440 was changed in Steam meanwhile: Steam keeps its line.
                json!([620])
            }
        }));
        let mut s = setup();
        s.steam.client = SteamClient::new(&fake.addr);
        let file = heronite_launch::mangohud::steam::path(&s.probe).to_string_lossy().into_owned();
        let (access, summary) =
            s.steam.sync_with(|| Access::Client, &s.paths, &games(&["620", "440", "570"]), true, &s.probe).unwrap().unwrap();
        assert_eq!(access, Access::Client);
        assert_eq!(
            summary,
            Summary { on: true, changed: 1, unknown: vec!["Game 570".into()], failed: vec!["Game 440".into()], ..Default::default() }
        );
        let seen = fake.expressions.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(seen[0].contains("[620,440,570]"), "{}", seen[0]);
        let set = format!(
            r#"[[620,"-novid","MANGOHUD_CONFIGFILE={file} mangohud %command% -novid"],[440,"","MANGOHUD_CONFIGFILE={file} mangohud %command%"]]"#
        );
        assert!(seen[1].contains(&set), "{}", seen[1]);
        // The two Steam did not change are read again next time.
        let record: Record = heronite_data::json_store::read(&record_path(&s.paths)).unwrap();
        assert_eq!(record.done, ["620"]);
        assert_eq!(record.marked, ["620"]);
    }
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
    assert!(flatpak.flatpak());
    if !Path::new("/var/lib/flatpak/runtime").join(FLATPAK_LAYER).exists() && !heronite_platform::flatpak::active() {
        assert_eq!(flatpak.has_mangohud(&probe), Some(false));
    }
    fs::create_dir_all(home.join(".local/share/flatpak/runtime").join(FLATPAK_LAYER)).unwrap();
    assert_eq!(flatpak.has_mangohud(&probe), Some(true));
    // gamescope the same way, each with its own layer.
    probe.bins.insert("gamescope".into(), "/usr/bin/gamescope".into());
    if !Path::new("/var/lib/flatpak/runtime").join(FLATPAK_GAMESCOPE).exists() && !heronite_platform::flatpak::active() {
        assert_eq!(native.has_gamescope(&probe), Some(true));
        assert_eq!(flatpak.has_gamescope(&probe), Some(false));
    }
    fs::create_dir_all(home.join(".local/share/flatpak/runtime").join(FLATPAK_GAMESCOPE)).unwrap();
    assert_eq!(flatpak.has_gamescope(&probe), Some(true));
}

#[test]
fn a_line_with_the_script_where_a_flatpak_steam_cannot_see_it_moves_to_the_copy() {
    let copy = "/home/u/.var/app/com.valvesoftware.Steam/.local/share/heronite/heronite-steam-wrap";
    let old = format!("{WRAP} --before /mnt/b.sh -- %command%");
    let moved = edit(&old, true, FILE, copy, &FakeProbe::default());
    assert_eq!(moved, Edit::Line(with(&format!("{copy} --before /mnt/b.sh -- mangohud %command%"))));
    // The game's own settings read it, and write the copy at the next change.
    let parsed = options::parse(&old);
    assert!(parsed.editable);
    assert_eq!(parsed.settings["beforeLaunchScriptPath"], "/mnt/b.sh");
    let line = options::build_with(&parsed.settings, copy, &FakeProbe::default());
    assert_eq!(line, format!("{copy} --before /mnt/b.sh -- %command%"));
}
