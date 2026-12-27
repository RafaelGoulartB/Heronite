//! Steam games that run without Heronite having started them, as Steam's own logs name them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};

use super::{is_steam_program, regexes, sandboxed_log};
use crate::bystanders::{is_bystander, is_client};
use crate::procs::{ticks_age, ticks_ago, Procs};

/// Whether games started outside Heronite count too. Checking running programs in addition to
/// Steam's logs needs [`crate::outside::KEY_OUTSIDE_PROGRAMS`] as well.
pub const KEY_OUTSIDE_GAMES: &str = "heroniteCountOutsideGames";

/// How much of a log's end the first look reads: a game may run since before Heronite opened.
const FIRST_LOOK_BYTES: u64 = 1024 * 1024;

/// Steam names a process at most this long after it started.
const STARTS_WITHIN: Duration = Duration::from_secs(10);

/// The programs that open a game's launcher follow each other within this, and Steam says that the app
/// runs within this of naming one.
const ONE_LAUNCH: chrono::Duration = chrono::Duration::minutes(2);

/// A Steam app that Steam says runs.
#[derive(Debug, Clone, Default)]
pub struct RunningApp {
    pub app_id: String,
    /// Its processes that run. None when only Steam says that the app does (Windows): the program it
    /// started may have opened the game's own launcher and ended.
    pub pids: BTreeSet<u32>,
    /// The processes Steam named that ended, without `pids`. None when it only named a store client,
    /// which the game is still to come from.
    pub ended: BTreeSet<u32>,
    /// No process of the app started before this ([`Procs::start_ticks`]).
    pub since: u64,
    /// When Steam named the last of `ended`: a program from between the two is only of the app when one
    /// of its processes started it.
    pub named: u64,
}

/// Follows Steam's logs from one look to the next.
#[derive(Debug, Default)]
pub struct SteamGames {
    /// Where the next look at each log starts.
    read: HashMap<PathBuf, u64>,
    /// Each app's processes that run, with when each started.
    known: HashMap<String, BTreeMap<u32, u64>>,
    /// What Steam named lately of any app and since the start of the one it says runs.
    named: HashMap<String, BTreeMap<u32, Seen>>,
    /// The app Steam said runs at the last look.
    said: Option<String>,
    /// The apps that need no more telling while they run: a launcher left open is not a new session.
    settled: HashSet<String>,
}

impl SteamGames {
    /// The Steam apps that run, as Steam's logs name them. An app is told at each look until
    /// [`Self::settle`], and again once Steam starts it after all its processes ended.
    pub fn look(&mut self, logs: &[PathBuf], procs: &dyn Procs) -> Vec<RunningApp> {
        let steam_says = procs.steam_running_app().map(|id| id.to_string());
        if self.said != steam_says {
            if let Some(over) = std::mem::replace(&mut self.said, steam_says.clone()) {
                self.named.remove(&over);
            }
        }
        self.known.retain(|_, pids| {
            pids.retain(|pid, ticks| procs.is_alive(*pid) && procs.start_ticks(*pid) == Some(*ticks));
            !pids.is_empty()
        });
        self.settled.retain(|app| self.known.contains_key(app) || steam_says.as_ref() == Some(app));
        let mut started: Vec<(String, u32, u64)> = Vec::new();
        for log in logs {
            let named = named_in(&self.read_on(log));
            started.extend(running_of(&named, log, procs));
            for ((app, pid), (at, _)) in named {
                let seen = Seen { at: at.unwrap_or_else(Local::now), client: is_client(procs, pid) };
                // A crash reporter or a browser tells nothing of the game.
                if !seen.client && is_bystander(procs, pid) {
                    continue;
                }
                let new = self.named.entry(app.clone()).or_default().insert(pid, seen).is_none();
                if new && !seen.client && !self.known.contains_key(&app) {
                    self.settled.remove(&app);
                }
            }
        }
        // The log can be ahead of what Steam says runs, which only Windows knows.
        let lately = Local::now() - ONE_LAUNCH;
        self.named.retain(|app, pids| steam_says.as_ref() == Some(app) || pids.values().any(|seen| seen.at >= lately));
        for (app, pid, ticks) in started {
            self.known.entry(app).or_default().insert(pid, ticks);
        }
        let mut apps: Vec<RunningApp> = Vec::new();
        for (app, pids) in self.known.iter().filter(|(app, _)| !self.settled.contains(*app)) {
            let since = pids.values().min().copied().unwrap_or_default();
            apps.push(RunningApp {
                app_id: app.clone(),
                pids: pids.keys().copied().collect(),
                ended: BTreeSet::new(),
                since,
                named: since,
            });
        }
        if let Some(app) = steam_says.filter(|app| !self.settled.contains(app) && !self.known.contains_key(app)) {
            apps.extend(self.named.get(&app).and_then(|named| last_launch(&app, named)));
        }
        apps
    }

    /// `app` needs no more telling for as long as it runs.
    pub fn settle(&mut self, app: &str) {
        self.settled.insert(app.to_string());
    }

    /// Its per-game tracking rule changed while it was running.
    pub fn reconsider(&mut self, app: &str) {
        self.settled.remove(app);
    }

    /// The whole lines written to `log` since the last look.
    fn read_on(&mut self, log: &Path) -> String {
        let read = || -> std::io::Result<(u64, Vec<u8>)> {
            let mut file = File::open(log)?;
            let len = file.seek(SeekFrom::End(0))?;
            // A shorter log is a new one.
            let from = match self.read.get(log) {
                Some(at) if *at <= len => *at,
                Some(_) => 0,
                None => len.saturating_sub(FIRST_LOOK_BYTES),
            };
            file.seek(SeekFrom::Start(from))?;
            let mut bytes = Vec::new();
            file.take(len - from).read_to_end(&mut bytes)?;
            bytes.truncate(bytes.iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1));
            Ok((from + bytes.len() as u64, bytes))
        };
        match read() {
            Ok((at, bytes)) => {
                self.read.insert(log.to_path_buf(), at);
                String::from_utf8_lossy(&bytes).into_owned()
            }
            Err(e) => {
                log::debug!("reading {}: {e}", log.display());
                String::new()
            }
        }
    }
}

/// A process Steam named.
#[derive(Debug, Clone, Copy)]
struct Seen {
    at: DateTime<Local>,
    /// A store client the game is still to come from: what else it opens is not the game's launcher.
    client: bool,
}

/// The last launch of `app` among the processes Steam `named`: the log holds the ones before too.
fn last_launch(app: &str, named: &BTreeMap<u32, Seen>) -> Option<RunningApp> {
    let last = named.values().map(|seen| seen.at).max()?;
    let its: Vec<(u32, Seen)> = named.iter().map(|(pid, seen)| (*pid, *seen)).filter(|(_, seen)| last - seen.at <= ONE_LAUNCH).collect();
    let first = its.iter().map(|(_, seen)| seen.at).min()?;
    let ticks_at = |at: DateTime<Local>, before| ticks_ago((Local::now() - at).to_std().unwrap_or_default() + before);
    Some(RunningApp {
        app_id: app.to_string(),
        pids: BTreeSet::new(),
        ended: its.into_iter().filter(|(_, seen)| !seen.client).map(|(pid, _)| pid).collect(),
        since: ticks_at(first, STARTS_WITHIN),
        named: ticks_at(last, Duration::ZERO),
    })
}

/// When Steam wrote `line` (`[2026-12-24 20:11:01] …`).
fn written_at(line: &str) -> Option<DateTime<Local>> {
    let time = line.trim_start().strip_prefix('[')?.split(']').next()?;
    Local.from_local_datetime(&NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S").ok()?).latest()
}

/// Processes by app and as the log calls them, with when it named them and whether it says they ended.
type Named = BTreeMap<(String, u32), (Option<DateTime<Local>>, bool)>;

/// The processes `chunk` names.
fn named_in(chunk: &str) -> Named {
    let re = regexes();
    let app_id = |text: &str| text.parse::<u64>().ok().map(|n| (n % 4_294_967_296).to_string());
    let mut named = Named::new();
    for line in chunk.lines() {
        if let Some(c) = re.added.captures(line) {
            if let (Some(app), Ok(pid)) = (app_id(&c[1]), c[2].parse()) {
                named.insert((app, pid), (written_at(line), false));
            }
        }
        let removed = re.removed.captures(line).map(|c| (c[1].to_string(), c[2].to_string()));
        let removed = removed.or_else(|| re.removing.captures(line).map(|c| (c[2].to_string(), c[1].to_string())));
        if let Some((Some(app), Ok(pid))) = removed.map(|(app, pid)| (app_id(&app), pid.parse())) {
            named.entry((app, pid)).and_modify(|(_, ended)| *ended = true);
        }
    }
    named
}

/// Those of `named` that run, with their real pids and when each started. A crash reporter the game left
/// open is none.
fn running_of(named: &Named, log: &Path, procs: &dyn Procs) -> Vec<(String, u32, u64)> {
    if named.is_empty() {
        return Vec::new();
    }
    // A Flatpak Steam names its processes by the pids of its sandbox.
    let host = sandboxed_log(log).then(|| procs.sandboxed_steam_pids());
    let running = named.iter().filter(|(_, (_, ended))| !ended).filter_map(|((app, logged), (at, _))| {
        let pid = match &host {
            Some(host) => *host.get(logged)?,
            None => *logged,
        };
        let ticks = procs.start_ticks(pid).filter(|_| procs.is_alive(pid) && pid != std::process::id())?;
        // An old line's pid can be another program's by now: that one started after the line.
        let started = Local::now() - chrono::Duration::from_std(ticks_age(ticks)).ok()?;
        let itself = at.is_none_or(|at| started <= at + chrono::Duration::seconds(2));
        (itself && !procs.comm(pid).is_some_and(|name| is_steam_program(&name)) && !is_bystander(procs, pid))
            .then(|| (app.clone(), pid, ticks))
    });
    running.collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::procs::{boot_ticks_now, FakeProcs};

    fn line(at: DateTime<Local>, what: &str, app: &str, pid: u32) -> String {
        format!("[{}] Game process {what} : AppID {app} \"game.exe\", ProcID {pid}, IP 0.0.0.0:0\n", at.format("%Y-%m-%d %H:%M:%S"))
    }

    fn say(log: &Path, text: &str) {
        File::options().append(true).create(true).open(log).unwrap().write_all(text.as_bytes()).unwrap();
    }

    impl SteamGames {
        /// What a look tells: each app with its processes that run.
        fn told(&mut self, log: &Path, procs: &FakeProcs) -> Vec<(String, Vec<u32>)> {
            self.look(&[log.to_path_buf()], procs).into_iter().map(|app| (app.app_id, app.pids.into_iter().collect())).collect()
        }

        /// The same, each then taken in by a session.
        fn taken(&mut self, log: &Path, procs: &FakeProcs) -> Vec<(String, Vec<u32>)> {
            let told = self.told(log, procs);
            told.iter().for_each(|(app, _)| self.settle(app));
            told
        }
    }

    fn app(id: &str, pids: &[u32]) -> (String, Vec<u32>) {
        (id.to_string(), pids.to_vec())
    }

    /// Windows: what Steam started opened the game's own launcher and ended before it was looked at.
    #[test]
    fn an_app_only_steam_says_runs_is_told_until_it_is_settled() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console_log.txt");
        let logs = [log.clone()];
        let procs = FakeProcs::new();
        // Of another time it was played.
        let before = Local::now() - chrono::Duration::hours(3);
        say(&log, &(line(before, "added", "292030", 4241) + &line(before, "removed", "292030", 4241)));
        let mut games = SteamGames::default();
        procs.set_steam_running_app(Some(292030));
        assert_eq!(games.look(&logs, &procs)[0].ended, BTreeSet::from([4241]));
        say(&log, &(line(Local::now(), "added", "292030", 4243) + &line(Local::now(), "removed", "292030", 4243)));
        for _ in 0..2 {
            let told = games.look(&logs, &procs);
            assert_eq!(told.len(), 1);
            assert_eq!((told[0].app_id.as_str(), &told[0].ended), ("292030", &BTreeSet::from([4243])));
            assert!(told[0].pids.is_empty() && ticks_age(told[0].since) < Duration::from_secs(60), "not since the last time");
            assert!(told[0].named > told[0].since);
        }
        games.settle("292030");
        assert_eq!(games.told(&log, &procs), []);
        // Played again before anybody saw that it had stopped.
        say(&log, &(line(Local::now(), "added", "292030", 4244) + &line(Local::now(), "removed", "292030", 4244)));
        assert_eq!(games.taken(&log, &procs), [app("292030", &[])]);
        procs.set_steam_running_app(None);
        assert_eq!(games.told(&log, &procs), []);
        // Another time, in which it is seen: not told again for the launcher it leaves open.
        procs.set_steam_running_app(Some(292030));
        procs.start(4250, "witcher3.exe", None);
        say(&log, &line(Local::now(), "added", "292030", 4250));
        assert_eq!(games.taken(&log, &procs), [app("292030", &[4250])]);
        procs.exit(4250);
        assert_eq!(games.told(&log, &procs), []);
        procs.start(4251, "CrashReportClient.exe", None);
        say(&log, &line(Local::now(), "added", "292030", 4251));
        assert_eq!(games.told(&log, &procs), [], "nor for this");
        // Seen first of all, or once Steam says that the game is over.
        assert!(SteamGames::default().told(&log, &procs).iter().all(|(_, pids)| pids.is_empty()));
        procs.set_steam_running_app(None);
        say(&log, &line(Local::now(), "updated", "292030", 4251));
        assert_eq!(games.told(&log, &procs), []);
        procs.set_steam_running_app(Some(292030));
        procs.start(4252, "witcher3.exe", None);
        say(&log, &line(Local::now(), "added", "292030", 4252));
        assert_eq!(games.told(&log, &procs), [app("292030", &[4252])]);
    }

    /// Windows: Steam opened Ubisoft Connect, which starts the game.
    #[test]
    fn a_store_client_steam_names_is_not_the_game_but_tells_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console_log.txt");
        let procs = FakeProcs::new();
        procs.start(4242, "upc.exe", None);
        procs.set_program_path(4242, r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\upc.exe");
        procs.set_steam_running_app(Some(368500));
        say(&log, &line(Local::now(), "added", "368500", 4242));
        let mut games = SteamGames::default();
        let told = games.look(std::slice::from_ref(&log), &procs);
        assert_eq!(told.len(), 1);
        assert!(told[0].pids.is_empty() && told[0].ended.is_empty() && ticks_age(told[0].named) < Duration::from_secs(60));
        // A page it opens says nothing of when the game started.
        let (named, later) = (told[0].named, Local::now() + chrono::Duration::seconds(30));
        procs.start(4300, "chrome.exe", None);
        say(&log, &line(later, "added", "368500", 4300));
        assert!(games.look(std::slice::from_ref(&log), &procs)[0].named.abs_diff(named) < 1_000);
        procs.start(4400, "ACS.exe", Some(4242));
        say(&log, &line(Local::now(), "added", "368500", 4400));
        assert_eq!(games.told(&log, &procs), [app("368500", &[4400])]);
    }

    /// Windows: the log can name what Steam starts, and that end, before the registry says the app runs.
    #[test]
    fn a_launch_the_log_names_before_steam_says_it_runs_is_told_then() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console_log.txt");
        let procs = FakeProcs::new();
        let mut games = SteamGames::default();
        say(&log, &(line(Local::now(), "added", "292030", 4242) + &line(Local::now(), "removed", "292030", 4242)));
        assert_eq!(games.told(&log, &procs), []);
        procs.set_steam_running_app(Some(292030));
        assert_eq!(games.look(std::slice::from_ref(&log), &procs)[0].ended, BTreeSet::from([4242]));
        // Over, and nothing new since.
        procs.set_steam_running_app(None);
        assert_eq!(games.told(&log, &procs), []);
        procs.set_steam_running_app(Some(292030));
        assert_eq!(games.told(&log, &procs), []);
    }

    #[test]
    fn a_game_steam_names_is_told_until_a_session_takes_it_and_then_once() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console_log.txt");
        let procs = FakeProcs::new();
        for (pid, ticks) in [(10, 110), (11, 111), (12, 112)] {
            procs.start(pid, "game.exe", None);
            procs.set_start_ticks(pid, ticks);
        }
        let now = Local::now();
        // Written before the first look: 20 ended, 10 still runs.
        say(&log, &(line(now, "added", "400", 20) + &line(now, "removed", "400", 20) + &line(now, "added", "400", 10)));
        let mut games = SteamGames::default();
        assert_eq!(games.look(std::slice::from_ref(&log), &procs)[0].since, 110, "what is older is not of it");
        assert_eq!(games.taken(&log, &procs), [app("400", &[10])]);
        assert_eq!(games.told(&log, &procs), []);
        // Its launcher starts the game itself: still the same.
        say(&log, &line(now, "added", "400", 11));
        assert_eq!(games.told(&log, &procs), []);
        procs.exit(10);
        say(&log, &line(now, "updated", "400", 11));
        assert_eq!(games.told(&log, &procs), [], "11 was known");
        procs.exit(11);
        say(&log, &line(now, "added", "400", 12));
        assert_eq!(games.told(&log, &procs), [app("400", &[12])], "played again");
        // Ended before a session took it in: on Windows it may have opened the game's launcher.
        procs.set_steam_running_app(Some(400));
        procs.exit(12);
        assert_eq!(games.told(&log, &procs), [app("400", &[])]);
    }

    #[test]
    fn half_a_line_waits_for_the_rest_and_a_new_log_is_read_from_its_start() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console_log.txt");
        let procs = FakeProcs::new();
        procs.start(10, "game.exe", None);
        procs.start(11, "other.exe", None);
        let mut games = SteamGames::default();
        let text = line(Local::now(), "added", "400", 10);
        say(&log, &text[..60]);
        assert_eq!(games.told(&log, &procs), []);
        say(&log, &text[60..]);
        assert_eq!(games.taken(&log, &procs), [app("400", &[10])]);
        std::fs::write(&log, line(Local::now(), "added", "500", 11)).unwrap();
        std::fs::write(&log, &std::fs::read(&log).unwrap()[..]).unwrap();
        assert!(std::fs::metadata(&log).unwrap().len() <= text.len() as u64);
        games.read.insert(log.clone(), 10_000);
        assert_eq!(games.told(&log, &procs), [app("500", &[11])]);
    }

    #[test]
    fn a_pid_that_went_to_another_program_and_steams_own_are_no_game() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console_log.txt");
        let procs = FakeProcs::new();
        procs.start(10, "backup.exe", None);
        procs.set_start_ticks(10, boot_ticks_now());
        procs.start(11, "steamwebhelper", None);
        let long_ago = Local::now() - chrono::Duration::hours(3);
        say(&log, &(line(long_ago, "added", "400", 10) + &line(long_ago, "added", "500", 11)));
        assert_eq!(SteamGames::default().told(&log, &procs), []);
    }
}
