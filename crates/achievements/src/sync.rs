//! A refresh of one game: read every source, fold each answer into the
//! local copy, write it, and say what is new.

use chrono::{DateTime, Utc};

use crate::merge::{merge, merge_live};
use crate::model::{Achievement, GameAchievements, LocalPin, Source};
use crate::sources::{self, local, Ctx, Fetch};
use crate::store;
use crate::target::{order_of, SourceTarget};

/// Why a source gave nothing this time.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    NeedsAccount,
    Unmatched { hash: Option<String>, file: String },
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub game: GameAchievements,
    /// Local player observed on this read, including failed and first reads.
    pub steam_client: Option<sources::steam::ClientAccount>,
    /// Unlocked since the last refresh, by source.
    pub new_unlocks: Vec<(Source, Achievement)>,
    pub problems: Vec<(Source, Problem)>,
    /// The copy changed (and was written).
    pub changed: bool,
    /// Local diagnostics are kept in memory only.
    pub local: Option<local::Report>,
}

/// A running game's session, for a read made during it.
#[derive(Debug, Clone, Copy)]
pub struct Session<'a> {
    /// The sources its live check reads: their reads use `merge_live`.
    pub sources: &'a [Source],
    pub since: DateTime<Utc>,
}

impl Session<'_> {
    fn covers(&self, source: Source) -> bool {
        self.sources.contains(&source)
    }
}

/// Reads every target of a game and updates its copy.
pub fn refresh(ctx: &Ctx, runner: &str, app_name: &str, targets: &[SourceTarget]) -> Outcome {
    read_sources(ctx, runner, app_name, targets, Read::All)
}

/// Save both overrides together, even before the first unlock. Reading just
/// the local source leaves store accounts and extension imports alone.
pub fn scan_local(ctx: &Ctx, runner: &str, app_name: &str, targets: &[SourceTarget], pin: &LocalPin) -> Outcome {
    read_sources(ctx, runner, app_name, targets, Read::Scan(pin))
}

/// [`refresh`] of a game that runs (the overlay's panel asks): its live
/// sources are read as its live check reads them, so what the session
/// unlocked is new even on their first read.
pub fn refresh_in_session(ctx: &Ctx, runner: &str, app_name: &str, targets: &[SourceTarget], session: Session) -> Outcome {
    read_sources(ctx, runner, app_name, targets, Read::InSession(session))
}

/// [`refresh`] of a game whose session (started at `since`) just ended: a
/// source read for the first time reports what the session unlocked, by
/// unlock time, instead of taking all of it as history.
pub fn refresh_after_session(ctx: &Ctx, runner: &str, app_name: &str, targets: &[SourceTarget], since: DateTime<Utc>) -> Outcome {
    read_sources(ctx, runner, app_name, targets, Read::AfterSession(since))
}

/// The live check of a game that runs since `since`: reads only the
/// `sources` of its targets, and reports as new only what was unlocked in
/// the session (`merge_live`).
pub fn refresh_live(
    ctx: &Ctx,
    runner: &str,
    app_name: &str,
    targets: &[SourceTarget],
    sources: &[Source],
    since: DateTime<Utc>,
) -> Outcome {
    read_sources(ctx, runner, app_name, targets, Read::LiveOnly(Session { sources, since }))
}

#[derive(Clone, Copy)]
enum Read<'a> {
    All,
    Scan(&'a LocalPin),
    InSession(Session<'a>),
    LiveOnly(Session<'a>),
    AfterSession(DateTime<Utc>),
}

impl<'a> Read<'a> {
    fn session(self) -> Option<Session<'a>> {
        match self {
            Read::InSession(s) | Read::LiveOnly(s) => Some(s),
            Read::All | Read::Scan(_) | Read::AfterSession(_) => None,
        }
    }
}

fn read_sources(ctx: &Ctx, runner: &str, app_name: &str, targets: &[SourceTarget], read: Read) -> Outcome {
    let mut game = store::read(ctx.paths, runner, app_name);
    let steam = (game.set(Source::Steam).is_some() || targets.iter().any(|target| target.source() == Source::Steam))
        .then(|| sources::steam::Reader::detect(ctx));
    let client = steam.as_ref().and_then(|reader| reader.client.as_ref()).map(|p| p.id.as_str());
    sources::steam::discard_other_player(&mut game, ctx.accounts, client);
    let local_before = LocalSnapshot::of(&game);
    let mut out = Outcome::default();
    let mut written = Vec::new();
    let only_live = matches!(read, Read::LiveOnly(_));
    for target in targets {
        if matches!(read, Read::Scan(_)) && target.source() != Source::Local {
            continue;
        }
        let live = read.session().filter(|s| s.covers(target.source()));
        if only_live && live.is_none() {
            continue;
        }
        let mut target = target.clone();
        if let SourceTarget::Retro(t) = &mut target {
            t.pinned_game_id = game.retro_game_id;
        }
        if let SourceTarget::Local(t) = &mut target {
            t.pin = match read {
                Read::Scan(pin) => (pin != &LocalPin::default()).then(|| pin.clone()),
                _ => game.local.clone(),
            };
        }
        let source = target.source();
        let fetched = match (&target, live) {
            // GOG's servers get a session's unlocks late: Comet has them now.
            (SourceTarget::Gog { product_id }, Some(_)) => sources::comet::fetch(ctx, product_id, game.set(Source::Gog)),
            // Read on a timer while the game runs: only the account's unlocks.
            (SourceTarget::Epic { app_name }, Some(_)) => sources::epic::fetch_live(ctx, app_name, game.set(Source::Epic)),
            (SourceTarget::Local(t), _) => {
                let previous = game.set(Source::Local);
                let (fetch, mut report) = local::scan(ctx, t, previous, live.is_some());
                if report.issue == Some(local::Issue::AppIdChanged) && game.local == t.pin {
                    out.local = Some(report);
                    continue;
                }
                if game.local != t.pin {
                    // A first choice can be saved before the game has ever
                    // written anything. A bad replacement must not discard
                    // an existing profile or mix its progress into another.
                    if previous.is_some() && report.issue.is_some() {
                        report.unsaved = Some(t.pin.clone().unwrap_or_default());
                        out.local = Some(report);
                        continue;
                    }
                    game.local.clone_from(&t.pin);
                    game.sets.retain(|s| s.source != Source::Local);
                    game.empty_at.remove(&Source::Local);
                    written.push(Source::Local);
                }
                out.local = Some(report);
                fetch
            }
            _ => sources::fetch_with_steam(ctx, &target, steam.as_ref()),
        };
        match fetched {
            Fetch::Set(fresh) => {
                let old = game.sets.iter().position(|s| s.source == source);
                let old_set = old.map(|i| &game.sets[i]).filter(|s| match source {
                    Source::Local => s.external_id == fresh.external_id,
                    Source::Steam => sources::steam::same_player(s, &fresh),
                    _ => true,
                });
                let (merged, new) = match (live, read) {
                    (Some(s), _) => merge_live(old_set, fresh, Utc::now(), s.since),
                    (None, Read::AfterSession(since)) if old_set.is_none() => merge_live(None, fresh, Utc::now(), since),
                    _ => merge(old_set, fresh, Utc::now()),
                };
                // A live read every few seconds writes the copy only when something changed.
                let same = only_live
                    && !game.empty_at.contains_key(&source)
                    && old_set.is_some_and(|o| o.achievements == merged.achievements && o.groups == merged.groups);
                out.new_unlocks.extend(new.into_iter().map(|a| (source, a)));
                if same {
                    continue;
                }
                match old {
                    Some(i) => game.sets[i] = merged,
                    None => game.sets.push(merged),
                }
                game.empty_at.remove(&source);
                written.push(source);
            }
            // Said again by every live read: written the first time.
            Fetch::None if only_live && game.empty_at.contains_key(&source) => {}
            Fetch::None => {
                game.empty_at.insert(source, Utc::now());
                written.push(source);
            }
            Fetch::NeedsAccount => out.problems.push((source, Problem::NeedsAccount)),
            Fetch::Unmatched { hash, file } => out.problems.push((source, Problem::Unmatched { hash, file })),
            Fetch::Failed(e) => {
                if !only_live {
                    log::warn!("achievements of {runner}_{app_name} from {}: {e}", source.label());
                }
                out.problems.push((source, Problem::Failed(e)));
            }
        }
    }
    if !written.is_empty() {
        // A slow store read may finish after the user chose a different
        // folder or forgot the copy. Keep that decision under the write lock.
        let saved = store::update(ctx.paths, runner, app_name, &order_of(targets), |now| {
            if !matches!(read, Read::Scan(_)) && local_before.changed(now) {
                written.retain(|&s| s != Source::Local);
                out.local = None;
                out.new_unlocks.retain(|(s, _)| *s != Source::Local);
                out.problems.retain(|(s, _)| *s != Source::Local);
            }
            apply_sources(now, &game, &written);
        });
        match saved {
            Ok((updated, ())) => game = updated,
            Err(e) => {
                log::warn!("could not save the achievements of {runner}_{app_name}: {e:#}");
                if let Some(report) = &mut out.local {
                    report.issue = Some(local::Issue::SaveFailed);
                    if let Read::Scan(pin) = read {
                        game = store::read(ctx.paths, runner, app_name);
                        if game.local.as_ref().unwrap_or(&LocalPin::default()) != pin {
                            report.unsaved = Some(pin.clone());
                        }
                        out.new_unlocks.clear();
                        written.clear();
                    }
                }
            }
        }
    }
    // A write for a different source returns the whole file, including the
    // previous player's offline copy. Keep that record off the screen.
    sources::steam::discard_other_player(&mut game, ctx.accounts, client);
    out.steam_client = steam.and_then(|reader| reader.client);
    out.game = game;
    out.changed = !written.is_empty();
    out
}

struct LocalSnapshot {
    pin: Option<LocalPin>,
    checked: Option<DateTime<Utc>>,
}

impl LocalSnapshot {
    fn of(game: &GameAchievements) -> Self {
        Self { pin: game.local.clone(), checked: game.checked_at(Source::Local) }
    }

    fn changed(&self, game: &GameAchievements) -> bool {
        self.pin != game.local || self.checked != game.checked_at(Source::Local)
    }
}

/// A local scan, live check or refresh replaces only the sources it
/// updated. Keep newer store data, extension imports and unrelated pins.
fn apply_sources(now: &mut GameAchievements, read: &GameAchievements, written: &[Source]) {
    if written.contains(&Source::Local) {
        now.local.clone_from(&read.local);
    }
    now.sets.retain(|s| !written.contains(&s.source));
    now.sets.extend(read.sets.iter().filter(|s| written.contains(&s.source)).cloned());
    now.empty_at.retain(|s, _| !written.contains(s));
    now.empty_at.extend(read.empty_at.iter().filter(|(s, _)| written.contains(s)).map(|(&s, &at)| (s, at)));
}

/// Pins (or unpins) the RetroAchievements game of a ROM.
pub fn pin_retro_game(ctx: &Ctx, runner: &str, app_name: &str, game_id: Option<u32>, order: &[Source]) -> anyhow::Result<()> {
    store::update(ctx.paths, runner, app_name, order, |game| {
        if game.retro_game_id == game_id {
            return;
        }
        game.retro_game_id = game_id;
        // The set of the other game no longer applies.
        game.sets.retain(|s| s.source != Source::RetroAchievements);
    })
    .map(|_| ())
}

/// Forget only Heronite's copy. The next scan (including Update now)
/// needs the same folder and ID to recover it.
pub fn forget_local(paths: &heronite_data::DataPaths, runner: &str, app_name: &str, order: &[Source]) -> anyhow::Result<GameAchievements> {
    store::update(paths, runner, app_name, order, |game| {
        if let Some(pin) = &mut game.local {
            pin.off = false;
        }
        game.sets.retain(|s| s.source != Source::Local);
        game.empty_at.remove(&Source::Local);
    })
    .map(|(game, ())| game)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Accounts;
    use crate::target::LocalTarget;
    use heronite_data::paths::DataPaths;
    use heronite_metadata::Http;

    fn game_with_unlock(dir: &std::path::Path, at: DateTime<Utc>) -> Vec<SourceTarget> {
        let game = dir.join("Game");
        let settings = game.join("steam_settings");
        std::fs::create_dir_all(game.join("saves/3999991")).unwrap();
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("steam_appid.txt"), "3999991").unwrap();
        std::fs::write(settings.join("configs.user.ini"), "[user::saves]\nlocal_save_path=saves\n").unwrap();
        std::fs::write(
            settings.join("achievements.json"),
            br#"[{"name":"A","displayName":"Alpha","unlock_percentage":50},{"name":"B","displayName":"Beta","unlock_percentage":5}]"#,
        )
        .unwrap();
        let state = format!(r#"{{"A":{{"earned":true,"earned_time":{}}}}}"#, at.timestamp());
        std::fs::write(game.join("saves/3999991/achievements.json"), state).unwrap();
        vec![SourceTarget::Local(LocalTarget { app_name: "g".into(), folders: vec![game], ..Default::default() })]
    }

    fn run(dir: &std::path::Path, targets: &[SourceTarget], session: Option<Session>) -> Outcome {
        let paths = DataPaths::at(dir.join("data"));
        let (http, accounts) = (Http::default(), Accounts::default());
        let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
        match session {
            Some(s) => refresh_in_session(&ctx, "sideload", "g", targets, s),
            None => refresh(&ctx, "sideload", "g", targets),
        }
    }

    #[test]
    fn an_outstanding_read_does_not_replace_another_sources_progress_or_a_new_pin() {
        let tmp = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(tmp.path(), Utc::now());
        let mut local = run(tmp.path(), &targets, None).game;
        let before = LocalSnapshot::of(&local);
        let mut store = local.clone();
        local.local = Some(LocalPin { folder: Some(tmp.path().join("profile")), ..Default::default() });
        assert!(before.changed(&local));
        let mut epic = local.set(Source::Local).unwrap().clone();
        epic.source = Source::Epic;
        store.sets.push(epic.clone());
        let pin = local.local.clone();
        apply_sources(&mut local, &store, &[Source::Epic]);
        assert_eq!(local.local, pin);
        assert_eq!(local.set(Source::Epic), Some(&epic));
        let newer = LocalSnapshot::of(&local);
        let mut forgotten = local.clone();
        forgotten.sets.retain(|s| s.source != Source::Local);
        assert!(newer.changed(&forgotten));
        apply_sources(&mut store, &forgotten, &[Source::Local]);
        assert_eq!(store.local, pin);
        assert_eq!(store.set(Source::Epic), Some(&epic));
        assert!(store.set(Source::Local).is_none());
    }

    #[test]
    fn choose_before_detection_then_forget_rescan_and_update_without_losing_other_sources() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let ctx = Ctx { paths: &paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
        let mut targets = game_with_unlock(dir.path(), Utc::now());
        targets.push(SourceTarget::Epic { app_name: "g".into() });
        let order = order_of(&targets);
        let folder = dir.path().join("my saves");
        let pin = LocalPin { folder: Some(folder.clone()), app_id: Some("3999991".into()), off: false };
        let scan = || scan_local(&ctx, "sideload", "g", &targets, &pin);
        let imported = crate::imported::set_of("tracker", vec![Achievement { id: "C".into(), ..Default::default() }], Utc::now());
        store::update(&paths, "sideload", "g", &order, |game| {
            game.sets.push(imported.clone());
            game.local = Some(LocalPin { off: true, ..Default::default() });
            game.empty_at.insert(Source::Local, Utc::now());
        })
        .unwrap();
        let before = scan();
        assert_eq!(before.local.unwrap().issue, Some(local::Issue::FolderUnavailable));
        assert_eq!(before.game.local.as_ref(), Some(&pin));
        assert_eq!(before.game.primary(&order), Some(&imported));
        std::fs::create_dir(&folder).unwrap();
        let save = folder.join("achievements.ini");
        std::fs::write(&save, "[B]\nAchieved=1\nUnlockTime=1700000000").unwrap();
        let first = scan();
        assert!(first.problems.is_empty() && first.new_unlocks.is_empty());
        let set = first.game.primary(&order).unwrap();
        assert_eq!(set.source, Source::Local);
        assert!(!set.achievements[0].unlocked && set.achievements[1].unlocked);
        let typo = LocalPin { folder: Some(folder.join("typo")), ..pin.clone() };
        let rejected = scan_local(&ctx, "sideload", "g", &targets, &typo);
        let report = rejected.local.unwrap();
        assert_eq!(report.issue, Some(local::Issue::FolderUnavailable));
        assert_eq!(report.unsaved, Some(typo));
        assert_eq!(rejected.game, first.game);
        assert_eq!(store::read(&paths, "sideload", "g"), first.game);
        for bulk in [false, true] {
            let forgotten = forget_local(&paths, "sideload", "g", &order).unwrap();
            assert_eq!(forgotten.local.as_ref(), Some(&pin));
            assert!(forgotten.checked_at(Source::Local).is_none());
            assert_eq!(forgotten.primary(&order), Some(&imported));
            assert_eq!(store::read_index(&paths).games["sideload_g"].source, Source::Extension);
            assert!(save.is_file());
            let again = if bulk { refresh(&ctx, "sideload", "g", &targets[..1]) } else { scan() };
            assert_eq!(again.game.primary(&order).unwrap().unlocked(), 1);
            assert!(again.new_unlocks.is_empty());
            assert_eq!(store::read_index(&paths).games["sideload_g"].source, Source::Local);
        }
        let automatic = scan_local(&ctx, "sideload", "g", &targets, &LocalPin::default());
        assert!(automatic.game.local.is_none());
        let set = automatic.game.primary(&order).unwrap();
        assert!(set.achievements[0].unlocked && !set.achievements[1].unlocked);
    }

    #[test]
    fn a_partial_counter_survives_a_missing_save_and_an_automatic_id_change() {
        let dir = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(dir.path(), Utc::now());
        let save = dir.path().join("Game/saves/3999991/achievements.json");
        std::fs::write(&save, r#"{"B":{"earned":false,"progress":7,"max_progress":10}}"#).unwrap();
        let first = run(dir.path(), &targets, None);
        let set = first.game.set(Source::Local).unwrap();
        assert_eq!(set.unlocked(), 0);
        assert_eq!(set.achievements[1].progress.unwrap().current, 7);
        std::fs::remove_file(save).unwrap();
        let missing = run(dir.path(), &targets, None);
        assert_eq!(missing.local.unwrap().issue, Some(local::Issue::NoFiles));
        assert_eq!(missing.game.set(Source::Local), Some(set));
        std::fs::write(dir.path().join("Game/steam_settings/steam_appid.txt"), "3999992").unwrap();
        let other = run(dir.path(), &targets, None);
        assert_eq!(other.local.unwrap().issue, Some(local::Issue::AppIdChanged));
        assert_eq!(other.game.set(Source::Local), Some(set));
    }

    #[test]
    fn a_new_automatic_app_id_cannot_overwrite_an_unlocked_copy() {
        let dir = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(dir.path(), Utc::now());
        let first = run(dir.path(), &targets, None);
        let saved = first.game.set(Source::Local).unwrap();
        assert_eq!(saved.unlocked(), 1);
        std::fs::write(dir.path().join("Game/steam_settings/steam_appid.txt"), "3999992").unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let ctx = Ctx { paths: &paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
        let rejected = run(dir.path(), &targets, None);
        assert_eq!(rejected.local.unwrap().issue, Some(local::Issue::AppIdChanged));
        assert!(!rejected.changed);
        assert_eq!(store::read(&paths, "sideload", "g"), first.game);
        let file = dir.path().join("Game/saves/3999992/achievements.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, r#"{"B":{"earned":true}}"#).unwrap();
        let auto = scan_local(&ctx, "sideload", "g", &targets, &LocalPin::default());
        assert_eq!(auto.game, first.game);
        let pin = LocalPin { app_id: Some("3999992".into()), ..Default::default() };
        let changed = scan_local(&ctx, "sideload", "g", &targets, &pin);
        assert_eq!(changed.local.unwrap().issue, None);
        let set = changed.game.set(Source::Local).unwrap();
        assert_eq!(set.external_id, "3999992");
        assert!(!set.achievements[0].unlocked && set.achievements[1].unlocked);
    }

    #[test]
    fn an_ini_created_while_playing_is_detected_and_announced_just_once() {
        let now = Utc::now();
        let since = now - chrono::Duration::minutes(2);
        let tmp = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(tmp.path(), now);
        let paths = DataPaths::at(tmp.path().join("data"));
        let ctx = Ctx { paths: &paths, http: &Http::default(), accounts: &Accounts::default(), lang: "en" };
        let folder = tmp.path().join("profile");
        std::fs::create_dir(&folder).unwrap();
        let pin = LocalPin { folder: Some(folder.clone()), ..Default::default() };
        let first = scan_local(&ctx, "sideload", "g", &targets, &pin);
        assert_eq!(first.game.set(Source::Local).unwrap().unlocked(), 0);
        let watched = crate::live::watched_files(&ctx, &targets[0], Some(&pin));
        let before = crate::live::stamp(&watched);
        let ini = folder.join("achievements.ini");
        let payload = format!("[A]\nAchieved=1\nUnlockTime={}\n[B]\nCurProgress=7\nMaxProgress=10", now.timestamp());
        std::fs::write(&ini, &payload).unwrap();
        assert_ne!(before, crate::live::stamp(&watched));
        let live = || refresh_live(&ctx, "sideload", "g", &targets, &[Source::Local], since);
        let read = live();
        assert_eq!(read.new_unlocks.len(), 1);
        assert_eq!(read.new_unlocks[0].1.id, "A");
        assert_eq!(read.game.set(Source::Local).unwrap().achievements[1].progress.unwrap().current, 7);
        assert!(!live().changed);
        assert!(live().new_unlocks.is_empty());
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), payload);
    }

    #[test]
    fn a_first_read_during_the_session_announces_its_unlock() {
        let now = Utc::now();
        let since = now - chrono::Duration::minutes(10);
        let dir = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(dir.path(), now);
        assert!(run(dir.path(), &targets, None).new_unlocks.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(dir.path(), now);
        let session = Session { sources: &[Source::Local], since };
        let out = run(dir.path(), &targets, Some(session));
        assert_eq!(out.new_unlocks.iter().map(|(_, a)| a.id.as_str()).collect::<Vec<_>>(), ["A"]);
        assert!(run(dir.path(), &targets, Some(session)).new_unlocks.is_empty());
        assert!(run(dir.path(), &targets, None).new_unlocks.is_empty());
    }

    #[test]
    fn a_live_read_writes_the_copy_only_when_it_changed() {
        let now = Utc::now();
        let since = now - chrono::Duration::minutes(10);
        let dir = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(dir.path(), now);
        let paths = DataPaths::at(dir.path().join("data"));
        let (http, accounts) = (Http::default(), Accounts::default());
        let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
        let live = |ctx: &Ctx| refresh_live(ctx, "sideload", "g", &targets, &[Source::Local], since);
        assert_eq!(live(&ctx).new_unlocks.len(), 1);
        let file = store::game_file(&paths, "sideload", "g");
        let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(long_ago).unwrap();
        let modified = || std::fs::metadata(&file).unwrap().modified().unwrap();
        assert!(live(&ctx).new_unlocks.is_empty());
        assert_eq!(modified(), long_ago, "nothing changed: not written");
        let state = format!(r#"{{"A":{{"earned":true,"earned_time":{0}}},"B":{{"earned":true,"earned_time":{0}}}}}"#, now.timestamp());
        std::fs::write(dir.path().join("Game/saves/3999991/achievements.json"), state).unwrap();
        assert_eq!(live(&ctx).new_unlocks.iter().map(|(_, a)| a.id.as_str()).collect::<Vec<_>>(), ["B"]);
        assert_ne!(modified(), long_ago, "a new unlock is written");
    }

    #[test]
    fn the_first_read_after_a_session_announces_what_it_unlocked() {
        let now = Utc::now();
        let since = now - chrono::Duration::minutes(10);
        let paths_of = |dir: &std::path::Path| DataPaths::at(dir.join("data"));
        let (http, accounts) = (Http::default(), Accounts::default());

        let dir = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(dir.path(), now);
        let paths = paths_of(dir.path());
        let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
        let out = refresh_after_session(&ctx, "sideload", "g", &targets, since);
        assert_eq!(out.new_unlocks.iter().map(|(_, a)| a.id.as_str()).collect::<Vec<_>>(), ["A"]);
        assert!(refresh_after_session(&ctx, "sideload", "g", &targets, since).new_unlocks.is_empty(), "known since");

        let dir = tempfile::tempdir().unwrap();
        let targets = game_with_unlock(dir.path(), since - chrono::Duration::hours(1));
        let paths = paths_of(dir.path());
        let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
        assert!(refresh_after_session(&ctx, "sideload", "g", &targets, since).new_unlocks.is_empty(), "before the session: history");
    }

    #[test]
    fn refresh_stamps_the_language_and_relocalizes_on_language_change() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game");
        let settings = game.join("steam_settings");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("steam_appid.txt"), "3999992").unwrap();
        std::fs::write(
            settings.join("achievements.json"),
            r#"[{"name":"A","displayName":{"english":"Written in the Stars","schinese":"夜观星象","french":"Écrit dans les étoiles"},"unlock_percentage":50}]"#,
        )
        .unwrap();
        let targets = vec![SourceTarget::Local(LocalTarget { app_name: "g".into(), folders: vec![game], ..Default::default() })];
        let paths = DataPaths::at(dir.path().join("data"));
        let (http, accounts) = (Http::default(), Accounts::default());

        let en = refresh(&Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" }, "sideload", "g", &targets);
        assert_eq!(en.game.sets[0].lang.as_deref(), Some("en"));
        assert_eq!(en.game.sets[0].achievements[0].name, "Written in the Stars");

        let zh = refresh(&Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "zh-CN" }, "sideload", "g", &targets);
        assert_eq!(zh.game.sets[0].lang.as_deref(), Some("zh-CN"));
        assert_eq!(zh.game.sets[0].achievements[0].name, "夜观星象");

        let fr = refresh(&Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "fr" }, "sideload", "g", &targets);
        assert_eq!(fr.game.sets[0].lang.as_deref(), Some("fr"));
        assert_eq!(fr.game.sets[0].achievements[0].name, "Écrit dans les étoiles");
    }
}
