//! A refresh of one game: read every source, fold each answer into the
//! local copy, write it, and say what is new.

use chrono::{DateTime, Utc};

use crate::merge::{merge, merge_live};
use crate::model::{Achievement, GameAchievements, LocalPin, Source};
use crate::sources::{self, Ctx, Fetch};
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
    /// Unlocked since the last refresh, by source.
    pub new_unlocks: Vec<(Source, Achievement)>,
    pub problems: Vec<(Source, Problem)>,
    /// The copy changed (and was written).
    pub changed: bool,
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
    InSession(Session<'a>),
    LiveOnly(Session<'a>),
    AfterSession(DateTime<Utc>),
}

impl<'a> Read<'a> {
    fn session(self) -> Option<Session<'a>> {
        match self {
            Read::InSession(s) | Read::LiveOnly(s) => Some(s),
            Read::All | Read::AfterSession(_) => None,
        }
    }
}

fn read_sources(ctx: &Ctx, runner: &str, app_name: &str, targets: &[SourceTarget], read: Read) -> Outcome {
    let mut game = store::read(ctx.paths, runner, app_name);
    let mut out = Outcome::default();
    let mut changed = false;
    let only_live = matches!(read, Read::LiveOnly(_));
    for target in targets {
        let live = read.session().filter(|s| s.covers(target.source()));
        if only_live && live.is_none() {
            continue;
        }
        let mut target = target.clone();
        if let SourceTarget::Retro(t) = &mut target {
            t.pinned_game_id = game.retro_game_id;
        }
        if let SourceTarget::Local(t) = &mut target {
            t.pin = game.local.clone();
        }
        let source = target.source();
        let fetched = match (&target, live) {
            // GOG's servers get a session's unlocks late: Comet has them now.
            (SourceTarget::Gog { product_id }, Some(_)) => sources::comet::fetch(ctx, product_id, game.set(Source::Gog)),
            // Read on a timer while the game runs: only the account's unlocks.
            (SourceTarget::Epic { app_name }, Some(_)) => sources::epic::fetch_live(ctx, app_name, game.set(Source::Epic)),
            _ => sources::fetch(ctx, &target),
        };
        match fetched {
            Fetch::Set(fresh) => {
                let old = game.sets.iter().position(|s| s.source == source);
                let old_set = old.map(|i| &game.sets[i]);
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
                changed = true;
            }
            // Said again by every live read: written the first time.
            Fetch::None if only_live && game.empty_at.contains_key(&source) => {}
            Fetch::None => {
                game.empty_at.insert(source, Utc::now());
                changed = true;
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
    if changed {
        // What an extension imported (or the user removed) while the sources
        // were read is the copy's as it is now, not as it was read.
        let saved = store::update(ctx.paths, runner, app_name, &order_of(targets), |now| {
            game.sets.retain(|s| s.source.is_read());
            game.sets.extend(now.sets.iter().filter(|s| !s.source.is_read()).cloned());
            *now = game.clone();
        });
        if let Err(e) = saved {
            log::warn!("could not save the achievements of {runner}_{app_name}: {e:#}");
        }
    }
    out.game = game;
    out.changed = changed;
    out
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

/// Sets (or clears) the game-files choice of a game: a folder, an app id,
/// or off.
pub fn pin_local(ctx: &Ctx, runner: &str, app_name: &str, pin: Option<LocalPin>, forget: bool, order: &[Source]) -> anyhow::Result<()> {
    let pin = pin.filter(|p| *p != LocalPin::default());
    store::update(ctx.paths, runner, app_name, order, |game| {
        if game.local == pin && !forget {
            return;
        }
        game.local = pin;
        game.sets.retain(|s| s.source != Source::Local);
        game.empty_at.remove(&Source::Local);
    })
    .map(|_| ())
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
