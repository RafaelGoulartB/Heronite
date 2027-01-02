use std::fs;
use std::io::Write;

use futures::channel::oneshot;
use futures::executor::block_on;
use notify::event::{CreateKind, DataChange, RemoveKind, RenameMode};

use super::*;

async fn timer(wait: Duration) {
    let (tx, rx) = oneshot::channel();
    let (cancel, stop) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let _ = stop.recv_timeout(wait);
        let _ = tx.send(());
    });
    rx.await.unwrap();
    drop(cancel);
}

fn next(monitor: &mut Monitor, limit: Duration) -> Vec<Source> {
    let until = Instant::now() + limit;
    while Instant::now() < until {
        let changed = block_on(monitor.next(Some(until), timer));
        if !changed.is_empty() {
            return changed;
        }
    }
    Vec::new()
}

const SOON: Duration = Duration::from_secs(1);

#[test]
fn first_save_is_detected_before_the_next_poll() {
    use chrono::Utc;
    use heronite_achievements::accounts::Accounts;
    use heronite_achievements::sources::Ctx;
    use heronite_achievements::{refresh_live, sync, LocalPin, LocalTarget, SourceTarget};
    use heronite_data::DataPaths;
    use heronite_metadata::Http;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let ctx = Ctx { paths: &paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
    let game = dir.path().join("game");
    let settings = game.join("steam_settings");
    let saves = dir.path().join("480");
    fs::create_dir_all(&settings).unwrap();
    fs::create_dir(&saves).unwrap();
    let targets = [SourceTarget::Local(LocalTarget {
        app_name: "g".into(),
        folders: vec![game],
        launcher_prefix: Some(dir.path().join("prefix")),
        ..Default::default()
    })];
    let pin = LocalPin { folder: Some(saves.clone()), ..Default::default() };
    let definitions = settings.join("achievements.json");
    assert!(live::watched_files(&ctx, &targets[0], Some(&pin)).contains(&definitions));
    fs::write(definitions, br#"[{"name":"A","displayName":"First","unlock_percentage":5}]"#).unwrap();
    let first = sync::scan_local(&ctx, "sideload", "g", &targets, &pin);
    let files = live::watched_files(&ctx, &targets[0], first.game.local.as_ref());
    let file = saves.join("achievements.ini");
    assert!(files.contains(&file));
    assert!(live::watched_files(&ctx, &targets[0], Some(&LocalPin { off: true, ..pin })).is_empty());
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, files)]);
    let now = Utc::now();
    fs::write(&file, format!("[A]\nAchieved=1\nUnlockTime={}", now.timestamp())).unwrap();
    let started = Instant::now();
    let changed = next(&mut monitor, SOON);
    assert_eq!(changed, [Source::Local]);
    assert!(started.elapsed() < SOON, "first save took {:?}", started.elapsed());
    let read = || refresh_live(&ctx, "sideload", "g", &targets, &changed, now - chrono::Duration::seconds(2));
    let unlocks = read().new_unlocks;
    assert_eq!(unlocks.len(), 1);
    assert_eq!(unlocks[0].1.rarity, Some(5.));
    assert!(read().new_unlocks.is_empty());
}

#[test]
fn a_wine_game_can_choose_the_spelling_on_its_first_save() {
    use heronite_achievements::sources::local::locate::{locate, Places};
    use heronite_achievements::{LocalPin, LocalTarget};

    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("480");
    fs::create_dir(&folder).unwrap();
    let pin = LocalPin { folder: Some(folder.clone()), ..Default::default() };
    let target = LocalTarget { pin: Some(pin), ..Default::default() };
    let paths = || vec![(Source::Local, locate(&target, &Places::default()).candidates)];
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(paths());

    let file = folder.join("Achievements.INI");
    let mut save = fs::File::create(&file).unwrap();
    save.write_all(b"[A]").unwrap();
    assert!(block_on(monitor.next(Some(Instant::now() + STABLE), timer)).is_empty());
    assert!(!monitor.needs_paths());
    save.write_all(b"\nAchieved=1").unwrap();
    drop(save);
    assert!(block_on(monitor.next(Some(Instant::now() + SOON), timer)).is_empty());
    assert!(monitor.needs_paths());
    monitor.locate(paths());
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
    fs::write(&file, "[B]\nAchieved=1").unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
}

#[test]
fn only_writes_and_renames_involving_the_selected_file_count() {
    let file = PathBuf::from("/stats/UserGameStats_7_480.bin");
    let other = PathBuf::from("/stats/UserGameStats_8_480.bin");
    let files = Files::from([(file.clone(), Arc::default())]);
    let event = |kind| Event::new(kind).add_path(file.clone());
    assert!(note(&event(EventKind::Create(CreateKind::File)), &files));
    let data = event(EventKind::Modify(ModifyKind::Data(DataChange::Content)));
    assert!(!note(&data, &files), "coalesced with create");
    let close = EventKind::Access(AccessKind::Close(AccessMode::Write));
    assert!(!note(&Event::new(close).add_path(other.clone()), &files));
    assert!(note(&event(close), &files));
    assert!(note(&data, &files));
    assert!(note(&event(EventKind::Remove(RemoveKind::File)), &files));
    let rename = EventKind::Modify(ModifyKind::Name(RenameMode::Both));
    assert!(note(&Event::new(rename).add_path(other.clone()).add_path(file.clone()), &files));
    assert!(note(&event(rename).add_path(other), &files));
    assert!(!note(&event(EventKind::Access(AccessKind::Open(AccessMode::Any))), &files));
    assert!(!note(&event(EventKind::Access(AccessKind::Close(AccessMode::Read))), &files));
    assert!(!note(&event(EventKind::Modify(ModifyKind::Metadata(notify::event::MetadataKind::Any))), &files));
}

#[test]
fn an_in_place_write_can_share_a_stamp_but_an_empty_close_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("achievements.ini");
    fs::write(&file, "Achieved=0").unwrap();
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![file.clone()])]);
    fs::write(&file, "Achieved=1").unwrap();
    // Simulate a volume on which both writes fell in the same timestamp
    // tick. The real inotify data and close events are still pending.
    monitor.groups[0].poll.see(live::stamp(std::slice::from_ref(&file)));
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
    drop(fs::OpenOptions::new().write(true).open(&file).unwrap());
    assert!(next(&mut monitor, Duration::from_millis(250)).is_empty());
}

#[test]
fn a_burst_replacement_and_recreation_report_only_the_changed_source_once() {
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("achievements.json");
    let steam = dir.path().join("UserGameStats_7_480.bin");
    let temp = dir.path().join("saving");
    fs::write(&local, "{}").unwrap();
    fs::write(&steam, "before").unwrap();
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Steam, vec![steam.clone()]), (Source::Local, vec![local.clone()])]);

    for i in 0..64 {
        fs::write(&temp, format!("state {i}")).unwrap();
        fs::rename(&temp, &steam).unwrap();
    }
    assert_eq!(next(&mut monitor, SOON), [Source::Steam]);
    fs::remove_file(&steam).unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Steam]);
    fs::write(&steam, "after").unwrap();
    fs::write(&local, r#"{"A":{}}"#).unwrap();
    let changed = next(&mut monitor, SOON);
    assert_eq!(changed, [Source::Steam, Source::Local]);
    fs::read(&steam).unwrap();
    fs::write(dir.path().join("UserGameStats_8_480.bin"), "other").unwrap();
    assert!(next(&mut monitor, Duration::from_millis(250)).is_empty());
}

#[test]
fn an_open_writer_can_pause_between_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let save = dir.path().join("achievements.json");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![save.clone()])]);
    let mut writer = fs::File::create(&save).unwrap();
    writer.write_all(b"{").unwrap();
    assert!(next(&mut monitor, Duration::from_millis(100)).is_empty());
    monitor.locate(vec![(Source::Local, vec![save.clone()])]);
    let finish = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(650));
        writer.write_all(b"}").unwrap();
    });
    assert_eq!(next(&mut monitor, live::POLL), [Source::Local]);
    assert_eq!(fs::read_to_string(&save).unwrap(), "{}");
    finish.join().unwrap();
    assert!(next(&mut monitor, Duration::from_millis(250)).is_empty());
}

#[test]
fn a_recreated_directory_gets_its_own_watch() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("saves");
    let file = parent.join("achievements.ini");
    fs::create_dir(&parent).unwrap();
    fs::write(&file, "old").unwrap();
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![file.clone()])]);
    fs::rename(&parent, dir.path().join("old")).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::write(&file, "replacement").unwrap();
    monitor.poll_at = Instant::now();
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
    monitor.poll_at = Instant::now();
    assert!(block_on(monitor.next(None, timer)).is_empty());
    fs::write(&file, "next").unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
}

#[test]
fn reading_the_directory_and_other_games_files_does_not_wake_the_check() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("achievements.ini");
    fs::write(&file, "before").unwrap();
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![file.clone()])]);
    let events = monitor.events.as_mut().unwrap();
    fs::read(&file).unwrap();
    let _ = fs::read_dir(dir.path()).unwrap().count();
    fs::write(dir.path().join("achievements.ini.tmp"), "temp").unwrap();
    let nested = dir.path().join("other");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("achievements.ini"), "other game").unwrap();
    std::thread::sleep(Duration::from_millis(120));
    assert!(events.rx.try_recv().is_err_and(|e| !e.is_closed()));
}

#[test]
fn a_missing_parent_is_polled_then_watched_without_creating_it() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("stats");
    let file = parent.join("UserGameStats_7_480.bin");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Steam, vec![file.clone()])]);
    assert!(!parent.exists());
    assert_eq!(monitor.interval(), live::POLL);
    fs::create_dir(&parent).unwrap();
    fs::write(&file, "first save").unwrap();
    monitor.poll_at = Instant::now();
    assert_eq!(next(&mut monitor, SOON), [Source::Steam]);
    assert_eq!(monitor.interval(), SAFETY_POLL);
    fs::write(&file, "new unlock").unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Steam]);
}

#[test]
fn no_source_files_means_no_watch_or_live_read_until_a_path_appears() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("achievements.ini");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![file.clone()])]);
    monitor.locate(vec![(Source::Local, vec![])]);
    assert!(monitor.events.is_none());
    assert!(next(&mut monitor, Duration::from_millis(150)).is_empty());
    fs::write(&file, "saved").unwrap();
    monitor.locate(vec![(Source::Local, vec![file])]);
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
}

#[test]
fn a_server_deadline_during_settling_preserves_the_pending_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gameplay.db-wal");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Gog, vec![file.clone()])]);
    monitor.events = None;
    monitor.poll_at = Instant::now();
    fs::write(&file, "write").unwrap();
    let until = Instant::now() + Duration::from_millis(100);
    assert!(next(&mut monitor, Duration::from_millis(100)).is_empty());
    assert!(Instant::now() < until + Duration::from_millis(300));
    assert_eq!(next(&mut monitor, SOON), [Source::Gog]);
}

#[test]
fn even_a_write_that_overlaps_a_safety_poll_waits_for_close() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("achievements.ini");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![file.clone()])]);
    let mut writer = fs::File::create(&file).unwrap();
    writer.write_all(b"[A]").unwrap();
    monitor.poll_at = Instant::now() + Duration::from_millis(20);
    assert!(next(&mut monitor, Duration::from_millis(600)).is_empty());
    writer.write_all(b"\nAchieved=1").unwrap();
    drop(writer);
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
}

#[test]
fn another_close_while_settling_still_gets_a_short_stability_check() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("achievements.ini");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![file.clone()])]);
    monitor.events.as_mut().unwrap().watcher.unwatch(dir.path()).unwrap();
    let close = Event::new(EventKind::Access(AccessKind::Close(AccessMode::Write))).add_path(file.clone());
    let start = Instant::now() + SOON;
    for (at, data) in [(start, "[A]"), (start + STABLE / 2, "[A]\nAchieved=1")] {
        fs::write(&file, data).unwrap();
        assert!(note(&close, &monitor.events.as_ref().unwrap().files));
        assert!(monitor.sample(at, true, false).is_empty());
    }
    assert!(monitor.sample(start + STABLE, false, false).is_empty());
    assert_eq!(monitor.sample(start + STABLE * 2, false, false), [Source::Local]);
}

#[test]
fn continuous_replacements_do_not_starve_a_busy_source_or_another_file() {
    let dir = tempfile::tempdir().unwrap();
    let busy = dir.path().join("achievements.ini");
    let other = dir.path().join("UserGameStats_7_480.bin");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![busy.clone()]), (Source::Steam, vec![other.clone()])]);
    monitor.events.as_mut().unwrap().watcher.unwatch(dir.path()).unwrap();
    let start = Instant::now() + SOON;
    let mut reads = Vec::new();
    // Step the sample clock while varying file size, independent of the
    // host filesystem's timestamp precision and callback scheduling.
    for i in 0..=75 {
        let rename = EventKind::Modify(ModifyKind::Name(RenameMode::To));
        let files = &monitor.events.as_ref().unwrap().files;
        fs::write(&busy, vec![0; i + 1]).unwrap();
        note(&Event::new(rename).add_path(busy.clone()), files);
        if i == 1 {
            fs::write(&other, "unlock").unwrap();
            note(&Event::new(rename).add_path(other.clone()), files);
        }
        let at = start + DEBOUNCE * i as u32;
        for source in monitor.sample(at, true, false) {
            reads.push(source);
        }
    }
    assert_eq!(reads, [Source::Steam, Source::Local]);
    assert_eq!(monitor.sample(start + Duration::from_secs(4), false, false), [Source::Local]);
    assert!(monitor.sample(start + Duration::from_secs(5), false, true).is_empty());
}

#[test]
fn closed_event_stream_checks_for_missed_changes_and_recovers_on_the_next_poll() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("achievements.json");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![file.clone()])]);
    monitor.events.as_mut().unwrap().rx.close();
    fs::write(&file, "first").unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
    assert!(monitor.events.is_none());
    assert!(monitor.poll_at > Instant::now());
    monitor.poll_at = Instant::now();
    assert!(block_on(monitor.next(None, timer)).is_empty());
    assert!(monitor.events.is_some());
    fs::write(&file, "second").unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
}

#[test]
fn a_lost_event_is_caught_even_with_a_healthy_watcher() {
    let dir = tempfile::tempdir().unwrap();
    let saves = dir.path().join("saves");
    fs::create_dir(&saves).unwrap();
    let file = saves.join("achievements.json");
    let steam = dir.path().join("UserGameStats_7_480.bin");
    let (mut monitor, _rescan) = Monitor::new();
    monitor.locate(vec![(Source::Local, vec![file.clone()]), (Source::Steam, vec![steam.clone()])]);
    monitor.events.as_mut().unwrap().watcher.unwatch(&saves).unwrap();
    fs::write(&file, "missed").unwrap();
    // Activity on an unrelated source must not mask the lost watch.
    fs::write(&steam, "received").unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Steam]);
    let locate_at = monitor.locate_at;
    monitor.poll_at = Instant::now();
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
    assert_eq!(monitor.locate_at, locate_at);
    assert!(next(&mut monitor, Duration::from_millis(150)).is_empty());
    fs::write(&file, "following save").unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Local]);
}

#[test]
fn rediscovery_keeps_the_baseline_and_releases_the_previous_watch() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("UserGameStats_7_480.bin");
    let new = dir.path().join("UserGameStats_8_480.bin");
    let (mut monitor, mut rescan) = Monitor::new();
    assert!(monitor.needs_paths());
    monitor.locate(vec![(Source::Steam, vec![old.clone()])]);
    let previous = Arc::downgrade(&monitor.events.as_ref().unwrap().files);
    fs::write(&new, "already written").unwrap();
    rescan.try_send(()).unwrap();
    assert!(block_on(monitor.next(None, timer)).is_empty());
    assert!(monitor.needs_paths());
    monitor.locate(vec![(Source::Steam, vec![new.clone()])]);
    assert!(!monitor.needs_paths());
    assert_eq!(next(&mut monitor, SOON), [Source::Steam]);
    assert!(previous.upgrade().is_none());
    fs::write(&old, "previous player").unwrap();
    assert!(next(&mut monitor, Duration::from_millis(150)).is_empty());
    fs::write(&new, "current player").unwrap();
    assert_eq!(next(&mut monitor, SOON), [Source::Steam]);
    let current = Arc::downgrade(&monitor.events.as_ref().unwrap().files);
    let session = async move { monitor.next(None, |_| pending::<()>()).await };
    assert!(session.now_or_never().is_none(), "cancel while waiting");
    let until = Instant::now() + SOON;
    while current.upgrade().is_some() {
        assert!(Instant::now() < until, "session kept its watcher");
        std::thread::sleep(Duration::from_millis(10));
    }
}
