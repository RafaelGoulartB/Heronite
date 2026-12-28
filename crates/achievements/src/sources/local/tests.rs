use super::*;
use crate::accounts::Accounts;
use heronite_data::paths::DataPaths;
use heronite_metadata::Http;

#[test]
fn reads_the_emulators_list_and_the_saves() {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("Game/steam_settings");
    std::fs::create_dir_all(settings.join("img")).unwrap();
    std::fs::write(settings.join("img/a.jpg"), b"x").unwrap();
    std::fs::write(
        settings.join("achievements.json"),
        br#"[{"name":"A","displayName":"Alpha","icon":"img/a.jpg","unlock_percentage":12.5},
             {"name":"B","displayName":"Beta","hidden":1}]"#,
    )
    .unwrap();
    let state = dir.path().join("saves/480/achievements.json");
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    std::fs::write(&state, br#"{"A":{"earned":true,"earned_time":1700000000}}"#).unwrap();
    let found = Located {
        app_id: Some(("480".into(), locate::AppIdFrom::Pin)),
        schema: Some(settings.join("achievements.json")),
        state: Some(state),
        ..Default::default()
    };
    let paths = DataPaths::at(dir.path());
    let http = Http::default();
    let accounts = Accounts::default();
    let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
    let set = read(&ctx, &mut Report { found, ..Default::default() }, None, false).unwrap();
    assert_eq!((set.source, set.external_id.as_str(), set.total(), set.unlocked()), (Source::Local, "480", 2, 1));
    let (a, b) = (&set.achievements[0], &set.achievements[1]);
    assert_eq!((a.name.as_str(), a.unlocked, a.rarity), ("Alpha", true, Some(12.5)));
    assert_eq!(a.unlocked_at.unwrap().timestamp(), 1_700_000_000);
    assert_eq!(std::path::Path::new(&a.icon), settings.join("img/a.jpg"));
    assert!(b.hidden && !b.unlocked);
}

use std::fs;

fn fixture(root: &Path) -> LocalTarget {
    let game = root.join("Game");
    let settings = game.join("steam_settings");
    fs::create_dir_all(&settings).unwrap();
    fs::write(game.join("steam_emu.ini"), b"[Settings]\r\nAppID=4100123\r\n").unwrap();
    fs::write(
        settings.join("achievements.json"),
        br#"[{"name":"A","displayName":"Alpha","unlock_percentage":12.5},{"name":"B","displayName":"Beta"}]"#,
    )
    .unwrap();
    LocalTarget { app_name: "g".into(), folders: vec![game], ..Default::default() }
}

#[test]
fn shared_documents_in_wine_and_proton_are_watched_before_the_first_unlock() {
    for (drive, name) in [("drive_c", "CODEX"), ("pfx/drive_c", "RUNE")] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut target = fixture(root);
        let prefix = root.join("wine");
        target.launcher_prefix = Some(prefix.clone());
        let file = prefix.join(drive).join("users/Public/Documents/Steam").join(name).join("4100123/achievements.ini");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut places = Places::default();
        locate::add_prefix(&mut places, &prefix);
        let before = locate::locate(&target, &places);
        assert!(before.candidates.contains(&file) && before.state.is_none());
        let stamp = crate::live::stamp(&before.candidates);
        let save = b"[a]\nAchieved=1\nUnlockTime=1700000000\n[A]\nAchieved=0\n[B]\nAchieved=0\nCurProgress=7\nMaxProgress=10";
        fs::write(&file, save).unwrap();
        assert_ne!(stamp, crate::live::stamp(&before.candidates));
        let paths = DataPaths::at(root);
        let ctx = Ctx { paths: &paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
        let mut report = Report { found: locate::locate(&target, &places), ..Report::default() };
        let set = read(&ctx, &mut report, None, false).unwrap();
        assert_eq!((set.external_id.as_str(), set.total(), set.unlocked()), ("4100123", 2, 1));
        assert_eq!(set.achievements[0].unlocked_at.unwrap().timestamp(), 1_700_000_000);
        assert_eq!(set.achievements[1].progress, Some(Progress { current: 7, max: 10 }));
        assert_eq!(report.unmatched, 0);
        assert_eq!(fs::read(&file).unwrap(), save);
    }
}

#[test]
fn a_chosen_folder_is_exclusive_and_can_identify_the_game() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut target = fixture(root);
    let folder = root.join("Profile/480");
    fs::create_dir_all(&folder).unwrap();
    target.pin = Some(LocalPin { folder: Some(folder.clone()), ..Default::default() });
    let file = folder.join("Achievements.ini");
    fs::write(&file, "[A]\nAchieved=1").unwrap();
    let other = root.join("GSE Saves/480/achievements.json");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "{}").unwrap();
    let places = Places { roots: vec![root.to_owned()], ..Default::default() };
    let found = locate::locate(&target, &places);
    assert_eq!(found.app_id, Some(("480".into(), locate::AppIdFrom::Folder)));
    assert_eq!(found.state.as_ref().unwrap().canonicalize().unwrap(), file.canonicalize().unwrap());
    assert!(!found.candidates.contains(&other));
    fs::remove_file(file).unwrap();
    assert!(locate::locate(&target, &places).state.is_none());
}

#[test]
fn diagnostics_distinguish_missing_id_missing_folder_invalid_saves_and_wrong_game() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let ctx = Ctx { paths: &paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
    let mut t = LocalTarget { app_name: "g".into(), ..Default::default() };
    let why = |target: &LocalTarget| scan(&ctx, target, None, false).1.issue;
    assert_eq!(why(&t), Some(Issue::MissingId));
    t.pin = Some(LocalPin { app_id: Some("480".into()), folder: Some(dir.path().join("missing")), off: false });
    assert_eq!(why(&t), Some(Issue::FolderUnavailable));
    fs::create_dir(dir.path().join("missing")).unwrap();
    assert_eq!(why(&t), Some(Issue::NoFiles));
    t.folders = fixture(dir.path()).folders;
    let save = dir.path().join("missing/achievements.ini");
    fs::write(&save, "unrelated=1").unwrap();
    assert_eq!(why(&t), Some(Issue::InvalidState));
    fs::write(&save, "[Elsewhere]\nAchieved=1").unwrap();
    assert_eq!(why(&t), Some(Issue::NoMatch));
    fs::write(&save, "[B]\nAchieved=0").unwrap();
    fs::write(dir.path().join("Game/steam_settings/achievements.json"), "[]").unwrap();
    assert_eq!(why(&t), Some(Issue::InvalidSchema));
    t.pin.as_mut().unwrap().folder = Some(dir.path().join("Game/steam_settings"));
    assert_eq!(why(&t), Some(Issue::ListAsSave));
    assert!(locate::app_id("../../480").is_none());
    assert!(locate::app_id("4294967296").is_none());
    assert!(locate::app_id("0").is_none());
}

#[test]
fn a_newer_unrelated_ini_does_not_hide_a_valid_gse_save() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let ctx = Ctx { paths: &paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
    let t = fixture(dir.path());
    let game = &t.folders[0];
    let save = game.join("saves/4100123/achievements.json");
    fs::create_dir_all(save.parent().unwrap()).unwrap();
    fs::write(&save, r#"{"A":{"earned":true}}"#).unwrap();
    fs::File::options()
        .write(true)
        .open(&save)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(86400))
        .unwrap();
    fs::write(game.join("steam_settings/configs.user.ini"), "[user::saves]\nlocal_save_path=saves").unwrap();
    for contents in ["[Stats]\nData=1", "[Different]\nAchieved=1"] {
        fs::write(game.join("achievements.ini"), contents).unwrap();
        let (Fetch::Set(set), report) = scan(&ctx, &t, None, false) else { panic!("expected GSE fallback") };
        assert_eq!(report.found.state.as_ref(), Some(&save));
        assert_eq!(set.unlocked(), 1);
    }
}

#[test]
fn live_reads_reuse_the_list_and_keep_progress_when_steam_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let ctx = Ctx { paths: &paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
    let mut t = fixture(dir.path());
    let save = dir.path().join("achievements.json");
    t.pin = Some(LocalPin { folder: Some(dir.path().to_path_buf()), ..Default::default() });
    fs::write(&save, r#"{"A":{"earned":true},"B":{"earned":false,"progress":7,"max_progress":10}}"#).unwrap();
    let (Fetch::Set(set), _) = scan(&ctx, &t, None, false) else { panic!("expected a set") };
    assert_eq!(set.achievements[1].progress, Some(Progress { current: 7, max: 10 }));
    fs::remove_file(dir.path().join("Game/steam_settings/achievements.json")).unwrap();
    fs::write(&save, r#"{"B":{"earned":true}}"#).unwrap();
    let (Fetch::Set(live), report) = scan(&ctx, &t, Some(&set), true) else { panic!("expected cached definitions") };
    assert!(report.cached_list);
    assert_eq!(live.unlocked(), 1, "only the current save supplies progress");
    let (merged, _) = crate::merge::merge(Some(&set), live.clone(), Utc::now());
    assert_eq!(merged.unlocked(), 2);
    assert_eq!(live.achievements[1].name, "Beta");
}

#[test]
fn the_case_insensitive_fallback_cannot_unlock_two_distinct_achievements() {
    use crate::model::Achievement;
    let mut set = crate::imported::set_of(
        "local",
        vec![
            Achievement { id: "Rare".into(), ..Default::default() },
            Achievement { id: "RARE".into(), ..Default::default() },
            Achievement { id: "WIN".into(), ..Default::default() },
        ],
        Utc::now(),
    );
    let state =
        ini::parse_state(b"[RARE]\nAchieved=1\n[rare]\nAchieved=1\n[WIN]\nAchieved=1\nUnlockTime=20\n[win]\nAchieved=1\nUnlockTime=10")
            .unwrap();
    assert_eq!(apply_state(&mut set, &state), (1, 2));
    assert!(!set.achievements[0].unlocked);
    assert!(set.achievements[1].unlocked);
    assert_eq!(set.achievements[2].unlocked_at.unwrap().timestamp(), 10);
}

#[test]
fn redirected_gse_saves_and_nested_portable_files_work_on_case_sensitive_volumes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let game = root.join("Game");
    let bin = game.join("Engine/Binaries/ThirdParty/Steamworks/v123/Win64");
    let settings = bin.join("steam_settings");
    fs::create_dir_all(&settings).unwrap();
    fs::write(bin.join("steam_emu.ini"), b"\xef\xbb\xbf[Settings]\r\nAppId = 3999987 ; Game\r\n").unwrap();
    fs::write(settings.join("local_save.txt"), "my\\saves\n").unwrap();
    let save = bin.join("my/saves/3999987/achievements.json");
    fs::create_dir_all(save.parent().unwrap()).unwrap();
    fs::write(&save, "{}").unwrap();
    let t = LocalTarget { folders: vec![game], ..Default::default() };
    let found = locate::locate(&t, &Places::default());
    assert_eq!(found.app_id.unwrap().0, "3999987");
    assert_eq!(found.state, Some(save.clone()));
    fs::remove_file(save).unwrap();
    let file = bin.join("Steam/RUNE/3999987/Achievements.INI");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "[A]\nAchieved=1").unwrap();
    let state = locate::locate(&t, &Places::default()).state.unwrap();
    assert_eq!(state.canonicalize().unwrap(), file.canonicalize().unwrap());
    let redirected = root.join("elsewhere");
    let found = locate::locate(&t, &Places { gse_saves: Some(redirected.clone()), ..Default::default() });
    assert!(found.candidates.contains(&redirected.join("3999987/achievements.json")));
}

#[test]
fn damaged_saves_do_not_create_unlocks_or_trigger_unbounded_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("achievements.ini");
    fs::File::create(&file).unwrap().set_len(FILE_BYTES + 1).unwrap();
    assert!(state_of(&file).is_err());
    assert!(read_file(tmp.path(), FILE_BYTES).is_err());
    assert!(gbe::parse_state(br#"{"A":{"earned":"NaN"}}"#).is_err());
    let state = gbe::parse_state(br#"{"A":{"earned":"true","earned_time":1700000000000}}"#).unwrap();
    assert_eq!(state["A"].at.unwrap().timestamp(), 1_700_000_000);
}
