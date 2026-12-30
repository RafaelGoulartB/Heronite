//! The live check of a running game: its local achievement files are looked
//! at every few seconds (their modified time and size only: nothing is held
//! open), and when they change the game's local sources are read again
//! (`sync::refresh_live`), so a new unlock shows while the game runs. Epic
//! Games, which keeps a game's unlocks only on its servers, is asked on a
//! timer instead ([`polled`]).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use heronite_launch::probe::SystemProbe;
use heronite_launch::settings::GlobalSettings;
use heronite_launch::steam::SteamLocator;

use crate::model::{LocalPin, Source};
use crate::prefs::{MomentMode, Prefs};
use crate::sources::{comet, local, steam, trophies, Ctx};
use crate::sync::Problem;
use crate::target::SourceTarget;

pub const POLL: Duration = Duration::from_secs(2);
/// After a change, the files must stay the same this long before they are
/// read (a game writes its file in more than one go).
pub const SETTLE: Duration = Duration::from_millis(500);
/// A change that never settles is read after this many waits anyway.
pub const SETTLE_TRIES: u32 = 4;
/// The places are found again this often (in polls): the emulator writes
/// its saves folder at the first unlock, a Steam account may sign in.
pub const RELOCATE_EVERY: u32 = 15;
/// A source is reported as failing after this many live reads in a row
/// failed (a file read while the game writes it fails once, then reads).
pub const WARN_AFTER: u32 = 3;
/// How often the [`polled`] sources are read while a game runs: one small
/// request each time, soon enough for a notice while the moment lasts.
pub const NETWORK_POLL: Duration = Duration::from_secs(30);
/// The longest wait between two reads of a polled source that keeps
/// failing (offline, a server error): the wait doubles up to it.
pub const NETWORK_POLL_MAX: Duration = Duration::from_secs(300);

/// The sources the options let a live check read.
pub fn sources(prefs: &Prefs) -> Vec<Source> {
    let mut out = Vec::new();
    if prefs.game_files {
        out.push(Source::Local);
    }
    if prefs.live_steam {
        out.push(Source::Steam);
    }
    if prefs.live_epic {
        out.push(Source::Epic);
    }
    if prefs.gog_comet {
        out.push(Source::Gog);
    }
    if prefs.emulator_trophies {
        out.extend([Source::Rpcs3, Source::ShadPs4, Source::Xenia]);
    }
    out
}

/// Notices and automatic captures can each need a live check on their own.
pub fn wanted(prefs: &Prefs) -> bool {
    let capture = prefs.moments != MomentMode::Off && prefs.moments.available();
    (prefs.overlay_notices || prefs.notify || capture) && !sources(prefs).is_empty()
}

/// The sources of a game a live check reads.
pub fn sources_of(prefs: &Prefs, targets: &[SourceTarget]) -> Vec<Source> {
    let allowed = sources(prefs);
    targets.iter().map(SourceTarget::source).filter(|s| allowed.contains(s)).collect()
}

/// The live `sources` read on a timer ([`NETWORK_POLL`]): Epic Games, which
/// has no files to watch. (GOG's are Comet's database, watched as files; a
/// game Comet does not serve is read once its session ends.)
pub fn polled(sources: &[Source]) -> Vec<Source> {
    sources.iter().copied().filter(|s| *s == Source::Epic).collect()
}

/// The live `sources` read when their files change: every one but Epic
/// Games, which keeps nothing on this PC.
pub fn with_files(sources: &[Source]) -> Vec<Source> {
    sources.iter().copied().filter(|s| *s != Source::Epic).collect()
}

/// The files whose change may mean new unlocks for `target`, including the
/// ones that do not exist yet.
pub fn watched_files(ctx: &Ctx, target: &SourceTarget, pin: Option<&LocalPin>) -> Vec<PathBuf> {
    match target {
        SourceTarget::Local(t) => {
            if pin.is_some_and(|p| p.off) {
                return Vec::new();
            }
            let mut t = t.clone();
            t.pin = pin.cloned();
            let mut found = local::locate::locate(&t, &local::places(ctx, &t));
            found.candidates.extend(found.schema);
            found.candidates
        }
        SourceTarget::Steam { app_id } => {
            let locator = SteamLocator::detect(&GlobalSettings::load(ctx.paths), &SystemProbe);
            locator
                .installs()
                .into_iter()
                .filter_map(|root| {
                    let account =
                        steam::selected_account(ctx.accounts).or_else(|| heronite_steam::files::current_user(&root, &locator.home))?;
                    Some(steam::local::user_file(&root, &account, app_id))
                })
                .collect()
        }
        SourceTarget::Gog { product_id } => {
            comet::database_of(ctx.paths, product_id).map(|db| comet::watched_files(&db)).unwrap_or_default()
        }
        SourceTarget::Trophies(t) => trophies::watched_files(ctx, t),
        _ => Vec::new(),
    }
}

/// What the watched files look like: each one's modified time and size,
/// `None` while it does not exist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stamp(Vec<(PathBuf, Option<(SystemTime, u64)>)>);

pub fn stamp(files: &[PathBuf]) -> Stamp {
    Stamp(
        files
            .iter()
            .map(|f| {
                let meta = std::fs::metadata(f).ok().filter(|m| m.is_file());
                (f.clone(), meta.and_then(|m| Some((m.modified().ok()?, m.len()))))
            })
            .collect(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// The first look: what the files were when the check started.
    Baseline,
    Same,
    Changed,
}

#[derive(Debug, Default)]
pub struct Poll {
    last: Option<Stamp>,
}

impl Poll {
    pub fn see(&mut self, now: Stamp) -> Seen {
        let seen = match &self.last {
            None => Seen::Baseline,
            Some(last) if *last == now => Seen::Same,
            Some(_) => Seen::Changed,
        };
        self.last = Some(now);
        seen
    }
}

/// The failures of a session's live reads, so each is said once, and only
/// when it lasts.
#[derive(Debug, Default)]
pub struct Failures {
    streak: HashMap<Source, u32>,
    said: HashSet<(Source, String)>,
}

impl Failures {
    /// The problems of a live read of `read`: the ones to report now.
    pub fn after_read(&mut self, read: &[Source], problems: &[(Source, Problem)]) -> Vec<(Source, String)> {
        let mut out = Vec::new();
        for source in read {
            let failed = problems.iter().find_map(|(s, p)| match p {
                Problem::Failed(e) if s == source => Some(e.clone()),
                _ => None,
            });
            let Some(message) = failed else {
                self.streak.remove(source);
                continue;
            };
            let streak = self.streak.entry(*source).or_default();
            *streak += 1;
            if *streak >= WARN_AFTER && self.said.insert((*source, message.clone())) {
                out.push((*source, message));
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Start(String),
    Stop(String),
}

/// The games that run and the ones checked live (by app name), as games
/// start and end and the options change.
#[derive(Debug, Default)]
pub struct Sessions {
    running: BTreeSet<String>,
    watched: BTreeSet<String>,
}

impl Sessions {
    pub fn is_running(&self, app_name: &str) -> bool {
        self.running.contains(app_name)
    }

    pub fn is_watched(&self, app_name: &str) -> bool {
        self.watched.contains(app_name)
    }

    /// A game runs (again: the event may repeat once its process is known).
    pub fn started(&mut self, app_name: &str, wanted: bool) -> Option<Change> {
        self.running.insert(app_name.to_string());
        (wanted && self.watched.insert(app_name.to_string())).then(|| Change::Start(app_name.to_string()))
    }

    pub fn ended(&mut self, app_name: &str) -> Option<Change> {
        self.running.remove(app_name);
        self.watched.remove(app_name).then(|| Change::Stop(app_name.to_string()))
    }

    /// A check could not start (the game has no live source): it is no
    /// longer watched, and starts again only with the next session or a
    /// change of options.
    pub fn not_watched(&mut self, app_name: &str) {
        self.watched.remove(app_name);
    }

    /// Achievements were switched (on or off): with `wanted`, the running
    /// games without a check start one, and the checks that run go on
    /// (their files' baseline stays); without, every check stops.
    pub fn sync(&mut self, wanted: bool) -> Vec<Change> {
        if !wanted {
            return std::mem::take(&mut self.watched).into_iter().map(Change::Stop).collect();
        }
        let start: Vec<String> = self.running.difference(&self.watched).cloned().collect();
        self.watched.extend(start.iter().cloned());
        start.into_iter().map(Change::Start).collect()
    }

    /// The options changed: every check
    /// stops, and the running games start again when still `wanted`.
    pub fn restart(&mut self, wanted: bool) -> Vec<Change> {
        let mut out: Vec<Change> = std::mem::take(&mut self.watched).into_iter().map(Change::Stop).collect();
        if wanted {
            self.watched = self.running.clone();
            out.extend(self.watched.iter().cloned().map(Change::Start));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::LocalTarget;

    #[test]
    fn the_options_pick_the_sources() {
        let p = Prefs { game_files: true, gog_comet: false, emulator_trophies: false, live_epic: false, ..Prefs::default() };
        assert_eq!(sources(&p), [Source::Local]);
        assert!(wanted(&p));
        assert_eq!(sources(&Prefs { live_steam: true, ..p }), [Source::Local, Source::Steam]);
        assert_eq!(sources(&Prefs::default()), [Source::Epic, Source::Gog, Source::Rpcs3, Source::ShadPs4, Source::Xenia]);
        assert!(wanted(&Prefs::default()));
        assert!(!wanted(&Prefs { gog_comet: false, emulator_trophies: false, live_epic: false, ..Prefs::default() }));
        assert!(wanted(&Prefs { gog_comet: false, emulator_trophies: false, ..Prefs::default() }));
        assert!(!wanted(&Prefs { overlay_notices: false, notify: false, ..p }));
        let silent = Prefs { overlay_notices: false, notify: false, moments: MomentMode::Screenshot, ..p };
        assert!(wanted(&silent));
        assert!(!wanted(&Prefs { game_files: false, ..silent }));
        assert_eq!(wanted(&Prefs { moments: MomentMode::Replay, ..silent }), MomentMode::Replay.available());
        assert!(wanted(&Prefs { overlay_notices: false, notify: true, ..p }));
        let targets = [
            SourceTarget::Gog { product_id: "1".into() },
            SourceTarget::Local(LocalTarget::default()),
            SourceTarget::Steam { app_id: "2".into() },
        ];
        assert_eq!(sources_of(&p, &targets), [Source::Local]);
        assert_eq!(sources_of(&Prefs { gog_comet: true, ..p }, &targets), [Source::Gog, Source::Local]);
        let ps3 = [SourceTarget::Trophies(crate::target::TrophyTarget {
            emulator: crate::target::TrophyEmulator::Rpcs3,
            roms: Vec::new(),
            title: String::new(),
            emulator_id: None,
        })];
        assert_eq!(sources_of(&Prefs::default(), &ps3), [Source::Rpcs3]);
        assert!(sources_of(&Prefs { emulator_trophies: false, ..Prefs::default() }, &ps3).is_empty());
        let epic = [SourceTarget::Epic { app_name: "Fall".into() }];
        assert_eq!(sources_of(&Prefs::default(), &epic), [Source::Epic]);
        assert!(sources_of(&Prefs { live_epic: false, ..Prefs::default() }, &epic).is_empty());
    }

    #[test]
    fn the_server_sources_are_polled() {
        assert_eq!(polled(&[Source::Local, Source::Epic, Source::Gog, Source::Rpcs3]), [Source::Epic]);
        assert!(polled(&[Source::Local, Source::Steam, Source::Xenia]).is_empty());
        assert_eq!(with_files(&[Source::Local, Source::Epic, Source::Gog]), [Source::Local, Source::Gog]);
    }

    #[test]
    fn a_failure_is_said_once_and_only_when_it_lasts() {
        let mut f = Failures::default();
        let broken = vec![(Source::Local, Problem::Failed("half written".into()))];
        let read = [Source::Local];
        assert!(f.after_read(&read, &broken).is_empty());
        assert!(f.after_read(&read, &[]).is_empty());
        assert!(f.after_read(&read, &broken).is_empty());
        assert!(f.after_read(&read, &broken).is_empty());
        assert_eq!(f.after_read(&read, &broken), [(Source::Local, "half written".to_string())]);
        for _ in 0..5 {
            assert!(f.after_read(&read, &broken).is_empty());
        }
    }

    #[test]
    fn checks_follow_the_games_and_the_options() {
        let mut s = Sessions::default();
        assert_eq!(s.started("a", true), Some(Change::Start("a".into())));
        assert_eq!(s.started("a", true), None);
        assert_eq!(s.started("b", false), None);
        assert!(s.is_running("b") && !s.is_watched("b"));
        assert_eq!(s.restart(true), [Change::Stop("a".into()), Change::Start("a".into()), Change::Start("b".into())]);
        assert_eq!(s.restart(false), [Change::Stop("a".into()), Change::Stop("b".into())]);
        assert!(s.is_running("a") && !s.is_watched("a"));
        assert_eq!(s.ended("a"), None);
        s.restart(true);
        assert_eq!(s.ended("b"), Some(Change::Stop("b".into())));
        assert!(!s.is_running("b"));
        assert_eq!(s.started("d", true), Some(Change::Start("d".into())));
        assert_eq!(s.started("e", false), None);
        assert_eq!(s.sync(false), [Change::Stop("d".into())]);
        assert_eq!(s.sync(true), [Change::Start("d".into()), Change::Start("e".into())]);
        assert!(s.sync(true).is_empty());
        s.ended("d");
        s.ended("e");
        assert_eq!(s.started("c", true), Some(Change::Start("c".into())));
        s.not_watched("c");
        assert_eq!(s.ended("c"), None);
    }
}
