use std::fs;
use std::time::SystemTime;

use chrono::Duration;
use heronite_achievements::accounts::Accounts;
use heronite_achievements::sources::Ctx;
use heronite_achievements::{live, refresh_live, LocalTarget, SourceTarget};
use heronite_data::DataPaths;
use heronite_media::capture::ActiveGame;
use heronite_metadata::Http;

use super::super::{for_the_desktop, in_session, over_game};
use super::*;

fn unlock(source: Source, id: &str, at: Option<DateTime<Utc>>, rarity: Option<f32>) -> Unlock {
    Unlock {
        source,
        game: "Sky".into(),
        group: None,
        achievement: Achievement {
            id: id.into(),
            name: id.into(),
            unlocked: true,
            unlocked_at: at,
            rarity,
            noticed_at: Some(Utc::now()),
            ..Default::default()
        },
    }
}

fn settings() -> Prefs {
    Prefs { moments: MomentMode::Screenshot, game_files: true, notify: false, overlay_notices: false, ..Prefs::default() }
}

#[test]
fn only_source_timestamps_in_the_current_session_count_even_for_epic() {
    let now = Utc::now();
    let since = now - Duration::seconds(5);
    let mut seen = HashSet::new();
    let batch = [
        unlock(Source::Local, "old session", Some(since - Duration::seconds(1)), None),
        unlock(Source::Epic, "future", Some(now + Duration::seconds(1)), None),
        unlock(Source::Epic, "missing", None, None),
        unlock(Source::Extension, "import", Some(now), Some(1.)),
        unlock(Source::Steam, "not watched", Some(now), Some(1.)),
        unlock(Source::Epic, "on time", Some(now), None),
        unlock(Source::Epic, "on time", Some(now), None),
    ];
    let links = select(&batch, since, now, &settings(), &mut seen);
    assert_eq!(links.len(), 1);
    assert_eq!((&*links[0].source, &*links[0].id), ("epic", "on time"));
    assert!(select(&batch, since, now, &settings(), &mut seen).is_empty());
    let delayed = [
        unlock(Source::Epic, "poll", Some(now - Duration::seconds(27)), Some(1.)),
        unlock(Source::Local, "late file", Some(now - MAX_AGE - Duration::milliseconds(1)), None),
    ];
    assert!(select(&delayed, now - Duration::hours(1), now, &settings(), &mut seen).is_empty());
}

#[test]
fn rarity_is_strict_and_an_unknown_percentage_only_counts_in_all() {
    let now = Utc::now();
    let batch = [
        unlock(Source::Local, "unknown", Some(now), None),
        unlock(Source::Local, "negative", Some(now), Some(-1.)),
        unlock(Source::Local, "zero", Some(now), Some(0.)),
        unlock(Source::Local, "rare", Some(now), Some(14.99)),
        unlock(Source::Local, "threshold", Some(now), Some(AchievementSet::RARE_BELOW)),
        unlock(Source::Local, "common", Some(now), Some(50.)),
    ];
    let choose = |p: Prefs| select(&batch, now, now, &p, &mut HashSet::new());
    assert!(choose(Prefs { moments: MomentMode::Off, ..settings() }).is_empty());
    assert_eq!(choose(settings()).len(), batch.len());
    let rare = choose(Prefs { rare_moments_only: true, ..settings() });
    assert_eq!(rare.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["zero", "rare"]);
}

fn link(id: &str, unlocked_at: DateTime<Utc>) -> AchievementLink {
    AchievementLink { id: id.into(), name: id.into(), source: "epic".into(), unlocked_at }
}

fn frame(at: DateTime<Utc>) -> Capture {
    let (tx, rx) = oneshot::channel();
    tx.send(at).unwrap();
    let capture = Capture { ready: rx.shared(), saved: Task::ready(None).shared() };
    futures::executor::block_on(capture.ready.clone()).unwrap();
    capture
}

#[test]
fn a_screenshot_backend_change_preserves_live_reads_and_prevents_reusing_an_earlier_frame() {
    let now = Utc::now();
    let before = now - Duration::seconds(1);
    let mut session = Session {
        since: before,
        permission: Arc::new(()),
        screenshots: Arc::new(()),
        seen: HashSet::from([(Source::Local, "seen".to_owned())]),
        recent: HashMap::from([(before.timestamp(), frame(before))]),
        replay: None,
    };
    let live_read = session.permission();
    let pending = session.capture_permission(MomentMode::Screenshot);
    assert!(pending.upgrade().is_some());
    session.change_screenshot_backend(now);
    assert!(live_read.ptr_eq(&session.permission()));
    assert!(live_read.upgrade().is_some());
    assert!(pending.upgrade().is_none());
    let new_capture = session.capture_permission(MomentMode::Screenshot);
    assert!(new_capture.upgrade().is_some());
    assert!(session.recent.is_empty());
    let batch = [
        unlock(Source::Local, "late", Some(before), None),
        unlock(Source::Local, "seen", Some(now), None),
        unlock(Source::Local, "new", Some(now), None),
    ];
    let picked = select(&batch, session.since, now, &settings(), &mut session.seen);
    assert_eq!(picked.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["new"]);
    drop(session);
    assert!(live_read.upgrade().is_none());
    assert!(new_capture.upgrade().is_none());
}

#[test]
fn a_slow_capture_expires_only_the_old_links_in_the_batch() {
    let read = Utc::now();
    let at = read + Duration::milliseconds(500);
    let old = link("old", read - MAX_AGE + Duration::milliseconds(200));
    let recent = link("recent", read - Duration::seconds(1));
    let mut batch = Batch { capture: frame(at), links: vec![old, recent.clone()], new_file: true };
    assert!(fresh(latest_unlock(&batch.links).unwrap(), at));
    futures::executor::block_on(batch.ready());
    assert_eq!(batch.links, [recent]);
}

#[test]
fn another_read_can_extend_an_earlier_moment_without_backdating_newer_unlocks() {
    let at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let previous = frame(at + Duration::milliseconds(300));
    let recent = HashMap::from([(at.timestamp(), previous)]);
    let same = link("simultaneous", at);
    let next = link("newer", at + Duration::seconds(6));
    let after_frame = link("later in the same second", at + Duration::milliseconds(600));
    let (batches, new) = group(vec![same.clone(), after_frame.clone(), next.clone()], &recent);
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].links, [same]);
    assert!(!batches[0].new_file);
    assert_eq!(new, [after_frame, next]);
}

#[test]
fn a_local_game_unlocks_two_at_once_with_notices_off_and_keeps_one_picture_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let folder = dir.path().join("game");
    let definitions = folder.join("steam_settings");
    let state = folder.join("saves/3999991");
    fs::create_dir_all(&definitions).unwrap();
    fs::create_dir_all(&state).unwrap();
    fs::write(definitions.join("steam_appid.txt"), "3999991").unwrap();
    fs::write(definitions.join("configs.user.ini"), "[user::saves]\nlocal_save_path=saves\n").unwrap();
    fs::write(
        definitions.join("achievements.json"),
        br#"[
        {"name":"A","displayName":"Fly","unlock_percentage":50},
        {"name":"B","displayName":"Soar","unlock_percentage":5},
        {"name":"C","displayName":"History","unlock_percentage":1}
    ]"#,
    )
    .unwrap();
    let now = Utc::now();
    let since = now - Duration::minutes(3);
    let at = now.timestamp();
    fs::write(
        state.join("achievements.json"),
        serde_json::json!({
            "A":{"earned":true,"earned_time":at}, "B":{"earned":true,"earned_time":at},
            "C":{"earned":true,"earned_time":at-3600}
        })
        .to_string(),
    )
    .unwrap();
    let target = [SourceTarget::Local(LocalTarget { app_name: "sky".into(), folders: vec![folder], ..Default::default() })];
    let prefs = settings();
    assert!(live::wanted(&prefs));
    let sources = live::sources_of(&prefs, &target);
    let read = |paths| {
        let ctx = Ctx { paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
        refresh_live(&ctx, "sideload", "sky", &target, &sources, since)
    };
    let out = read(&paths);
    assert!(out.problems.is_empty());
    assert_eq!(out.new_unlocks.len(), 2);
    assert!(for_the_desktop(prefs.notify, &out.new_unlocks, &[], &[]).is_empty());
    let batch = over_game(&out.game, "Sky", in_session(&out.new_unlocks, since, &sources));
    let links = select(&batch, since, now, &prefs, &mut HashSet::new());
    assert_eq!(links.len(), 2);
    let game = ActiveGame {
        app_name: "sky".into(),
        runner: "sideload".into(),
        title: "Sky".into(),
        aliases: vec![],
        steam_app_id: None,
        started_at: SystemTime::now(),
    };
    let key = journal::collection_key(&game.runner, &game.app_name);
    let mut frame = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(8, 6).write_to(&mut frame, image::ImageFormat::Png).unwrap();
    let root = dir.path().join("captures");
    let path = capture::save_moment(&game, &root, frame.get_ref()).unwrap();
    let saved = Saved::Screenshot { path: path.clone(), runner: game.runner, app_name: game.app_name };
    let (entry, event) = saved.into_entry(links);
    assert!(matches!(event, Some(CaptureEvent::Saved { app_name, .. }) if app_name == "sky"));
    journal::add_moment(&paths, &key, &entry).unwrap();
    let reopened = DataPaths::at(dir.path().join("data"));
    assert!(read(&reopened).new_unlocks.is_empty(), "already in the achievement history");
    let gallery = heronite_media::list_screenshots(&root, &heronite_media::GameQuery::new("Sky"));
    assert_eq!(gallery.items.len(), 1);
    assert_eq!(gallery.items[0].path, path);
    assert_eq!(image::image_dimensions(&path).unwrap(), (8, 6));
    let journal = journal::load(&reopened, &key);
    assert_eq!(journal.entries.len(), 1);
    assert_eq!(journal.entries[0].achievement_names(), "Fly · Soar");
    assert_eq!(journal.entries[0].moment_media(), Some(path));
    assert_eq!(journal::achievement_moments(&reopened).collect::<Vec<_>>(), [(key, entry)]);
}
