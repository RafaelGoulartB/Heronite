//! The Collection entries of games started by other launchers: a sideload
//! entry (`sideload_apps/library.json`) and its Collection metadata
//! (`local_library/library.json`) with the launcher's command line
//! ([`LAUNCH_KIND`]), plus the launcher's play time when it is ahead.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use heronite_data::launchers::{
    brought_over, Launcher, BACKUP_ONLY_KEY, GALAXY_ABSENT_KEY, LAUNCH_KIND, PREFIX_KEY, PROGRAM_KEY, RUNS_FROM_KEY,
};
use heronite_data::models::{
    GameInfo, InstallInfo, LocalGameMeta, LocalGameSession, LocalMetaFile, SessionsFile, TimestampFile, MAX_SESSIONS_PER_GAME,
};
use heronite_data::sideload::WORKING_DIR_KEY;
use heronite_data::{json_store, DataPaths};
use serde_json::{json, Map, Value};

use crate::transfer::{self, Transfer};
use crate::{Game, Own, Report};

const RATED_KEY: &str = "heroniteLauncherRated";
const SESSIONS_KEY: &str = "heroniteLauncherSessionsUntil";

/// The Collection's name for `game` of `launcher`: `lutris_12`.
pub fn app_name(launcher: Launcher, id: &str) -> String {
    let id: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    format!("{}_{id}", launcher.id())
}

fn entry(launcher: Launcher, game: &Game, here: Option<&Own>) -> GameInfo {
    let mut info = GameInfo {
        runner: "sideload".into(),
        app_name: app_name(launcher, &game.id),
        title: game.title.clone(),
        art_cover: game.banner.clone().or_else(|| game.cover.clone()),
        art_square: game.cover.clone(),
        is_installed: !game.not_installed,
        is_linux_native: Some(!game.windows),
        install: InstallInfo {
            executable: Some(String::new()),
            platform: Some(if game.windows { "windows" } else { "linux" }.into()),
            install_path: game.folder.clone(),
            is_dlc: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    info.rest.insert("canRunOffline".into(), Value::Bool(true));
    if let Some(t) = &game.transfer {
        transfer::entry(&mut info, game, t);
    } else if let Some(details) = &game.galaxy {
        details.apply(&mut info, game);
    } else if let Some(own) = here {
        own_entry(&mut info, game, own);
    }
    info
}

fn own_entry(info: &mut GameInfo, game: &Game, own: &Own) {
    let parent = Path::new(&own.program).parent().map(|p| p.to_string_lossy().into_owned()).filter(|p| !p.is_empty());
    // Never a drive's root: the folder stays the launcher's (`launchers::managed_paths`).
    let folder = game.folder.clone().or_else(|| parent.clone().filter(|p| Path::new(p).components().count() > 2));
    info.install.executable = Some(own.program.clone());
    info.install.platform = Some(if game.windows { "Windows" } else { "linux" }.into());
    info.install.install_path = folder.clone();
    info.folder_name = folder.or_else(|| parent.clone());
    if let Some(dir) = own.working_dir.as_ref().filter(|d| Some(d.trim_end_matches('/')) != parent.as_deref()) {
        info.rest.insert(WORKING_DIR_KEY.into(), Value::String(dir.clone()));
    }
}

fn set_own_meta(meta: &mut LocalGameMeta, game: &Game, own: &Own) {
    meta.launch_kind = "executable".into();
    meta.remapped_executable = Some(own.program.clone());
    meta.launcher_args = None;
    set_paths(meta, game);
}

fn here(game: &Game, start_here: bool) -> Option<&Own> {
    game.own.as_ref().filter(|_| start_here && game.transfer.is_none())
}

fn settle_own(paths: &DataPaths, home: &Path, games: &[(String, &Game, &Own)]) {
    let home = home.to_string_lossy();
    for (app, game, own) in games {
        let mut changes: Vec<(String, Value)> = Vec::new();
        if game.windows {
            if let Some(prefix) = &game.prefix {
                changes.push(("winePrefix".into(), json!(prefix)));
            }
            if let Some(w) = &own.wine {
                let kind = if w.proton { "proton" } else { "wine" };
                changes.push(("wineVersion".into(), json!({"bin": w.bin, "name": w.name, "type": kind})));
            }
        }
        if !own.args.trim().is_empty() {
            changes.push(("launcherArgs".into(), json!(own.args.trim())));
        }
        if !own.env.is_empty() {
            // Its variables as they apply now: its own, else the ones for all games.
            let current = heronite_data::game_config::load_game(paths, app, &home);
            let mut list: Vec<Value> = current.get("enviromentOptions").and_then(Value::as_array).cloned().unwrap_or_default();
            let set = |list: &[Value], key: &str| list.iter().any(|e| e.get("key").and_then(Value::as_str) == Some(key));
            for (key, value) in &own.env {
                if !set(&list, key) {
                    list.push(json!({"key": key, "value": value}));
                }
            }
            changes.push(("enviromentOptions".into(), Value::Array(list)));
        }
        if let Err(e) = heronite_data::game_config::set_game_settings(paths, app, &home, &changes) {
            log::warn!("Bringing {} over: its game settings: {e:#}", game.title);
        }
    }
}

fn meta(launcher: Launcher, game: &Game, status: &str) -> LocalGameMeta {
    let mut meta = LocalGameMeta {
        app_name: app_name(launcher, &game.id),
        runner: "sideload".into(),
        source: launcher.id().into(),
        launch_kind: LAUNCH_KIND.into(),
        store_game_id: Some(game.galaxy.as_ref().map_or(&game.id, |g| &g.release).clone()),
        steam_app_id: game.galaxy.as_ref().and_then(|g| g.release.strip_prefix("steam_")).map(str::to_string),
        title: game.title.clone(),
        launcher_args: (!game.command.is_empty()).then(|| game.command.clone()),
        completion_status_id: Some(status.to_string()),
        ..Default::default()
    };
    set_paths(&mut meta, game);
    meta
}

fn set_paths(meta: &mut LocalGameMeta, game: &Game) {
    let program = game.own.as_ref().filter(|_| meta.launch_kind == LAUNCH_KIND).map(|own| &own.program);
    for (key, value) in [(PREFIX_KEY, game.prefix.as_ref()), (RUNS_FROM_KEY, game.runs_from.as_ref()), (PROGRAM_KEY, program)] {
        match value {
            Some(v) => meta.extra.insert(key.into(), Value::String(v.clone())),
            None => meta.extra.remove(key),
        };
    }
}

fn refresh(entry: &mut Map<String, Value>, fresh: &GameInfo) -> bool {
    let before = entry.clone();
    entry.insert("title".into(), json!(fresh.title));
    entry.insert("is_installed".into(), json!(fresh.is_installed));
    entry.insert("is_linux_native".into(), json!(fresh.is_linux_native));
    if fresh.art_square.is_some() {
        entry.insert("art_square".into(), json!(fresh.art_square));
        entry.insert("art_cover".into(), json!(fresh.art_cover));
    }
    if fresh.art_background.is_some() {
        entry.insert("art_background".into(), json!(fresh.art_background));
    }
    for (key, value) in [("description", &fresh.description), ("developer", &fresh.developer), ("acquired", &fresh.acquired)] {
        if let Some(value) = value {
            entry.insert(key.into(), json!(value));
        }
    }
    if let Some(Value::Object(fields)) = &fresh.extra {
        let extra = entry.entry("extra").or_insert_with(|| json!({}));
        if let Some(extra) = extra.as_object_mut() {
            extra.extend(fields.clone());
        }
    }
    let install = entry.entry("install").or_insert_with(|| json!({}));
    if !install.is_object() {
        *install = json!({});
    }
    // Left out when there is none, as a new entry has it (a game not installed).
    match &fresh.install.install_path {
        Some(path) => install["install_path"] = json!(path),
        None => _ = install.as_object_mut().expect("object").remove("install_path"),
    }
    install["platform"] = json!(fresh.install.platform);
    install["executable"] = json!("");
    if let Some(size) = &fresh.install.install_size {
        install["install_size"] = json!(size);
    }
    // Back from starting here: the launcher starts it in its own folder.
    entry.remove(WORKING_DIR_KEY);
    entry.remove(GALAXY_ABSENT_KEY);
    *entry != before
}

fn take_over(entry: &mut Map<String, Value>, fresh: &GameInfo) -> Result<bool> {
    let before = entry.clone();
    let Value::Object(fresh) = serde_json::to_value(fresh)? else { return Ok(false) };
    for (k, v) in fresh.into_iter().filter(|(_, v)| !v.is_null()) {
        entry.insert(k, v);
    }
    Ok(*entry != before)
}

/// Brings `games` of `launcher` into the Collection: new ones are added,
/// known ones refreshed, the ones the launcher no longer has stay as not
/// installed.
pub fn sync(
    paths: &DataPaths,
    home: &Path,
    launcher: Launcher,
    games: &[Game],
    removed: &BTreeSet<String>,
    start_here: bool,
) -> Result<Report> {
    let games: Vec<&Game> = games.iter().filter(|g| !removed.contains(&app_name(launcher, &g.id))).collect();
    merge(paths, launcher, &games, Source::Launcher { home, start_here })
}

/// A snapshot can add games and carry their history, but says nothing about
/// what is currently installed or how to launch it.
pub(crate) fn import_playnite_backup(paths: &DataPaths, games: &[Game]) -> Result<Report> {
    merge(paths, Launcher::Playnite, &games.iter().collect::<Vec<_>>(), Source::Backup)
}

enum Source<'a> {
    Launcher { home: &'a Path, start_here: bool },
    Backup,
}

fn merge(paths: &DataPaths, launcher: Launcher, games: &[&Game], source: Source) -> Result<Report> {
    let mut report = Report::default();
    let backup = matches!(source, Source::Backup);
    let start_here = matches!(source, Source::Launcher { start_here: true, .. }) && launcher.can_start_here();
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let ours: HashSet<String> = metas.games.values().filter(|m| m.source == launcher.id()).map(|m| m.app_name.clone()).collect();
    let own: HashSet<String> = metas
        .games
        .values()
        .filter(|m| m.source == launcher.id() && (backup || (brought_over(m) && (start_here || !launcher.can_start_here()))))
        .map(|m| m.app_name.clone())
        .collect();
    let fresh: Vec<(GameInfo, &Game)> =
        games.iter().filter(|g| !own.contains(&app_name(launcher, &g.id))).map(|g| (entry(launcher, g, here(g, start_here)), *g)).collect();
    if launcher == Launcher::Galaxy {
        crate::galaxy::settle(paths, &fresh, &ours)?;
    }
    let wanted: HashSet<&str> = fresh.iter().map(|(i, _)| i.app_name.as_str()).collect();
    // Playnite's games: all of them carry what Playnite knew (also the ones
    // brought over before); the ones of `fresh` that start here are brought
    // over now.
    let carrying: Vec<(String, &Game, &Transfer)> =
        games.iter().filter_map(|g| Some((app_name(launcher, &g.id), *g, g.transfer.as_deref()?))).collect();
    let copying: Vec<(String, &Game, &Transfer)> =
        carrying.iter().filter(|(app, _, t)| t.start.is_some() && wanted.contains(app.as_str())).cloned().collect();
    let mut settling = Vec::new();
    let mut actions = Vec::new();
    for (app, game, t) in &carrying {
        let current = metas.games.get(app);
        let first = transfer::needs_settle(current);
        if first {
            settling.push((app.clone(), *game, *t));
        }
        // A ZIP already supplied user data, but only a local installation
        // can supply play actions. Never reapply flags the user changed.
        if !backup && !t.actions.is_empty() && (first || current.is_some_and(|m| m.launch_kind == "unavailable")) {
            actions.push((app.as_str(), *t));
        }
    }
    let bringing: Vec<(String, &Game, &Own)> =
        fresh.iter().filter_map(|(i, g)| Some((i.app_name.clone(), *g, here(g, start_here)?))).collect();
    let statuses = playnite_statuses(paths, &carrying);
    let titles = launcher_titles(paths, &ours);
    // What they carry goes first: a game is brought over (or settled) once
    // its entry is written, and never again (writing it twice changes
    // nothing). Settled only when all of it was written.
    let settled = transfer::settle(paths, &settling, &actions);
    if let Source::Launcher { home, .. } = source {
        transfer::settle_starts(paths, home, &copying);
        settle_own(paths, home, &bringing);
    }
    if let Err(e) = transfer::seed(paths, &carrying) {
        if backup {
            return Err(e);
        }
        log::warn!("Bringing Playnite's games over: details: {e:#}");
    }
    let rated = copy_ratings(paths, &metas, &fresh);
    let sessions = copy_sessions(paths, launcher, &metas, games, backup);

    json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for (info, game) in &fresh {
            if let Some(m) = file.games.get_mut(&info.app_name) {
                follow_title(m, titles.get(&info.app_name), &game.title);
            }
            match (file.games.get_mut(&info.app_name), here(game, start_here)) {
                (Some(m), Some(own)) => set_own_meta(m, game, own),
                (Some(m), None) => {
                    // A ZIP never refreshes an existing Playnite launch setup.
                    // This branch takes the settings from the local launcher.
                    m.extra.remove(BACKUP_ONLY_KEY);
                    let settle = transfer::needs_settle(Some(m));
                    if game.transfer.as_ref().is_none_or(|t| t.start.is_none()) {
                        // Also one that started here before the launcher was picked again.
                        m.launch_kind = LAUNCH_KIND.into();
                        m.remapped_executable = None;
                        m.launcher_args = (!game.command.is_empty()).then(|| game.command.clone());
                        set_paths(m, game);
                    }
                    if let Some(t) = &game.transfer {
                        if let Some(start) = &t.start {
                            transfer::set_start(m, start);
                        }
                        transfer::set_meta(m, game, t, &statuses, false, settle);
                    }
                }
                (None, own) => {
                    let status = heronite_data::status::inferred_status_id(game.minutes as f64, &statuses.now);
                    let mut m = meta(launcher, game, &status);
                    if backup {
                        m.launch_kind = "unavailable".into();
                        m.launcher_args = None;
                        m.extra.insert(BACKUP_ONLY_KEY.into(), Value::Bool(true));
                    }
                    if let Some(t) = &game.transfer {
                        if let Some(start) = &t.start {
                            transfer::set_start(&mut m, start);
                        }
                        transfer::set_meta(&mut m, game, t, &statuses, true, true);
                    } else if let Some(own) = own {
                        set_own_meta(&mut m, game, own);
                    }
                    file.games.insert(info.app_name.clone(), m);
                }
            }
            if let Some(m) = file.games.get_mut(&info.app_name).filter(|_| rated.contains(&info.app_name)) {
                m.extra.insert(RATED_KEY.into(), Value::Bool(true));
            }
        }
        for (app, game, t) in &carrying {
            let Some(m) = file.games.get_mut(app) else { continue };
            transfer::set_epic_identity(m, t, backup);
            // The games brought over before: their status follows Playnite's
            // the way it does for the others.
            if own.contains(app) {
                let settle = transfer::needs_settle(Some(m));
                transfer::set_meta(m, game, t, &statuses, false, settle);
            }
            if settled || !settling.iter().any(|(a, ..)| a == app) {
                m.extra.insert(transfer::SETTLED_KEY.into(), Value::Bool(true));
            }
        }
        // Also the games brought over before: their sessions keep coming.
        for (app, copied) in &sessions {
            if let Some(m) = file.games.get_mut(app) {
                if m.extra.get(SESSIONS_KEY).and_then(Value::as_str).is_some_and(|old| old >= copied.until.as_str()) {
                    continue;
                }
                m.extra.insert(SESSIONS_KEY.into(), Value::String(copied.until.clone()));
            }
        }
        Ok(())
    })?;

    let fresh_by_app: HashMap<&str, (&GameInfo, &Game)> = fresh.iter().map(|(i, g)| (i.app_name.as_str(), (i, *g))).collect();
    let carrying_by_app: HashMap<&str, &Transfer> = carrying.iter().map(|(app, _, t)| (app.as_str(), *t)).collect();
    json_store::update_value_if_changed(&paths.sideload_library(), |doc| {
        if !doc.is_object() {
            *doc = json!({});
        }
        let games = doc.as_object_mut().expect("object").entry("games").or_insert_with(|| json!([]));
        if !games.is_array() {
            *games = json!([]);
        }
        let list = games.as_array_mut().expect("array");
        let mut seen = HashSet::new();
        for item in list.iter_mut() {
            let Some(obj) = item.as_object_mut() else { continue };
            let Some(app) = obj.get("app_name").and_then(Value::as_str).map(str::to_owned) else { continue };
            if let Some((info, game)) = fresh_by_app.get(app.as_str()).copied() {
                seen.insert(app);
                let starts_here = game.transfer.as_ref().is_some_and(|t| t.start.is_some()) || here(game, start_here).is_some();
                let changed = if starts_here { take_over(obj, info)? } else { refresh(obj, info) };
                if changed {
                    report.updated += 1;
                }
            } else if let Some(t) = carrying_by_app.get(app.as_str()).filter(|_| own.contains(&app)) {
                // Brought over before: only the size Playnite measured, when it has none.
                if let Some(bytes) = t.install_size {
                    let install = obj.entry("install").or_insert_with(|| json!({}));
                    let none = install.get("install_size").and_then(Value::as_str).is_none_or(|s| s.is_empty() || s == "0");
                    if install.is_object() && none {
                        install["install_size"] = json!(heronite_epic::util::file_size(bytes as f64));
                        report.updated += 1;
                    }
                }
            } else if !backup && ours.contains(&app) && !own.contains(&app) && !wanted.contains(app.as_str()) {
                let absent = launcher == Launcher::Galaxy && !obj.contains_key(GALAXY_ABSENT_KEY);
                if absent {
                    obj.insert(GALAXY_ABSENT_KEY.into(), json!(true));
                }
                if absent || obj.get("is_installed") != Some(&json!(false)) {
                    obj.insert("is_installed".into(), json!(false));
                    report.updated += 1;
                }
            }
        }
        for (info, _) in fresh.iter().filter(|(i, _)| !seen.contains(&i.app_name)) {
            list.push(serde_json::to_value(info)?);
            report.added += 1;
        }
        Ok(())
    })?;

    report.updated += rated.iter().filter(|app| ours.contains(*app)).count();
    report.updated += sessions.iter().filter(|(app, copied)| copied.added > 0 && ours.contains(*app)).count();
    let played: Vec<_> = games
        .iter()
        .map(|g| {
            let (minutes, last, first) = played_by_sessions(g);
            (app_name(launcher, &g.id), minutes, last, first)
        })
        .collect();
    report.updated += raise_playtime(paths, &played)?.iter().filter(|app| ours.contains(*app)).count();
    if report.added > 0 {
        log::info!("Added {} game(s) from {} to the Collection", report.added, launcher.name());
    }
    if copying.len() + bringing.len() > 0 {
        log::info!("Brought {} game(s) over from {}: they start here", copying.len() + bringing.len(), launcher.name());
    }
    Ok(report)
}

fn played_by_sessions(game: &Game) -> (u64, Option<String>, Option<String>) {
    let started = game.sessions.iter().map(|s| s.started_at.clone()).filter(|s| !s.is_empty());
    let first = started.clone().min();
    let ended = game.sessions.iter().map(|s| s.ended_at.clone()).filter(|s| !s.is_empty());
    // A session cut short has no end: its start is the latest moment known.
    let session_last = ended.chain(started).max();
    let seconds: f64 = game.sessions.iter().map(|s| s.elapsed_seconds.get()).filter(|s| s.is_finite() && *s > 0.0).sum();
    let minutes = game.minutes.max((seconds / 60.0).round() as u64);
    let last = game.last_played.clone().filter(|l| !l.is_empty()).into_iter().chain(session_last).max();
    (minutes, last, first)
}

fn launcher_titles(paths: &DataPaths, ours: &HashSet<String>) -> HashMap<String, String> {
    let doc = json_store::read_value(&paths.sideload_library()).unwrap_or_default();
    let Some(list) = doc.get("games").and_then(Value::as_array) else { return HashMap::new() };
    list.iter()
        .filter_map(|g| Some((g.get("app_name")?.as_str()?, g.get("title")?.as_str()?)))
        .filter(|(app, _)| ours.contains(*app))
        .map(|(app, title)| (app.to_owned(), title.to_owned()))
        .collect()
}

fn follow_title(meta: &mut LocalGameMeta, last: Option<&String>, title: &str) {
    let title = title.trim();
    if title.is_empty() || meta.title == title {
        return;
    }
    if meta.title.trim().is_empty() || last.is_some_and(|l| l.trim() == meta.title.trim()) {
        meta.title = title.to_owned();
    }
}

fn playnite_statuses(paths: &DataPaths, carrying: &[(String, &Game, &Transfer)]) -> transfer::Statuses {
    let before = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
    let mut incoming: Vec<(String, String)> = Vec::new();
    for status in carrying.iter().filter_map(|(_, _, t)| t.status.as_ref()) {
        if !incoming.iter().any(|(id, _)| *id == status.0) {
            incoming.push(status.clone());
        }
    }
    let now = if incoming.is_empty() {
        before.clone()
    } else {
        heronite_data::status::ensure_playnite_statuses(paths, &incoming).unwrap_or_else(|e| {
            log::warn!("Adding Playnite's completion statuses: {e:#}");
            before.clone()
        })
    };
    transfer::Statuses { before, now, incoming }
}

fn copy_ratings(paths: &DataPaths, metas: &LocalMetaFile, fresh: &[(GameInfo, &Game)]) -> HashSet<String> {
    let todo: Vec<(String, u8)> = fresh
        .iter()
        .filter(|(i, _)| metas.games.get(&i.app_name).is_none_or(|m| !m.extra.contains_key(RATED_KEY)))
        .filter_map(|(i, g)| Some((i.app_name.clone(), g.rating?)))
        .collect();
    let keys: Vec<(String, u8)> =
        todo.iter().map(|(app, rating)| (heronite_data::journal::collection_key("sideload", app), *rating)).collect();
    match heronite_data::ratings::set_unrated(paths, &keys) {
        Ok(()) => todo.into_iter().map(|(app, _)| app).collect(),
        Err(e) => {
            log::warn!("Copying the launcher's ratings: {e:#}");
            HashSet::new()
        }
    }
}

struct CopiedSessions {
    until: String,
    added: usize,
}

fn copy_sessions(
    paths: &DataPaths,
    launcher: Launcher,
    metas: &LocalMetaFile,
    games: &[&Game],
    backup: bool,
) -> BTreeMap<String, CopiedSessions> {
    let mut new: BTreeMap<String, Vec<LocalGameSession>> = BTreeMap::new();
    for g in games {
        let app = app_name(launcher, &g.id);
        let until = metas.games.get(&app).and_then(|m| m.extra.get(SESSIONS_KEY)).and_then(Value::as_str).unwrap_or_default();
        // A backup can fill gaps before the last live sync. add_sessions
        // compares the actual journal entries, including overlapping plays.
        let sessions: Vec<_> = g.sessions.iter().filter(|s| backup || s.started_at.as_str() > until).cloned().collect();
        if !sessions.is_empty() {
            new.insert(app, sessions);
        }
    }
    if new.is_empty() {
        return BTreeMap::new();
    }
    match add_sessions(paths, &new) {
        Ok(added) => new
            .into_iter()
            .filter_map(|(app, sessions)| {
                let until = sessions.into_iter().map(|s| s.started_at).max()?;
                let copied = CopiedSessions { until, added: added[&app] };
                Some((app, copied))
            })
            .collect(),
        Err(e) => {
            log::warn!("Copying the launcher's play sessions: {e:#}");
            BTreeMap::new()
        }
    }
}

/// A game's sessions (its `list` in the journal) indexed once for
/// [`Self::has`]: whether a play is already there costs no walk through every
/// session, as an import asks it of each of many.
#[derive(Default)]
pub struct Recorded {
    /// The start of each session, by source.
    starts: HashMap<String, HashSet<String>>,
    /// Each source's sessions of the list by start, and the latest end among
    /// each one and those before it.
    spans: HashMap<String, (Vec<String>, Vec<String>)>,
    /// `(start, end)` of the sessions noted since ([`Self::add`]), by source.
    added: HashMap<String, Vec<(String, String)>>,
}

impl Recorded {
    pub fn of(list: &[LocalGameSession]) -> Self {
        let mut recorded = Self::default();
        let mut by_source: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
        for s in list {
            recorded.starts.entry(s.source.clone()).or_default().insert(s.started_at.clone());
            by_source.entry(&s.source).or_default().push((&s.started_at, &s.ended_at));
        }
        for (source, mut spans) in by_source {
            spans.sort_unstable();
            let mut latest = "";
            let index = spans
                .into_iter()
                .map(|(start, end)| {
                    latest = latest.max(end);
                    (start.to_owned(), latest.to_owned())
                })
                .unzip();
            recorded.spans.insert(source.to_owned(), index);
        }
        recorded
    }

    /// Whether the sessions already hold the play `s` records: one of the
    /// same source that started at the same moment, or one of another source
    /// that overlaps it (the same play recorded twice: a game this app asked
    /// another program to start). Times are RFC 3339 in UTC with
    /// milliseconds, compared as text.
    pub fn has(&self, s: &LocalGameSession) -> bool {
        if self.starts.get(&s.source).is_some_and(|starts| starts.contains(&s.started_at)) {
            return true;
        }
        let (start, end) = (s.started_at.as_str(), s.ended_at.as_str());
        let overlaps_listed = self.spans.iter().filter(|(source, _)| **source != s.source).any(|(_, (starts, latest_end))| {
            // Of those that start before `s` ends, one overlaps it when it ends after `s` starts.
            let before = starts.partition_point(|o| o.as_str() < end);
            before > 0 && latest_end[before - 1].as_str() > start
        });
        overlaps_listed
            || self
                .added
                .iter()
                .filter(|(source, _)| **source != s.source)
                .any(|(_, spans)| spans.iter().any(|(o_start, o_end)| o_start.as_str() < end && start < o_end.as_str()))
    }

    /// Notes `s` as recorded too.
    pub fn add(&mut self, s: &LocalGameSession) {
        self.starts.entry(s.source.clone()).or_default().insert(s.started_at.clone());
        self.added.entry(s.source.clone()).or_default().push((s.started_at.clone(), s.ended_at.clone()));
    }
}

/// Adds the past play sessions of each game (`new`, by app name) to the
/// journal (`local_library/sessions.json`), leaving out the ones it already
/// has ([`Recorded::has`]); a game keeps its newest
/// [`MAX_SESSIONS_PER_GAME`]. Gives how many of each game's were added. The
/// file is not written when none is new.
pub fn add_sessions(paths: &DataPaths, new: &BTreeMap<String, Vec<LocalGameSession>>) -> Result<BTreeMap<String, usize>> {
    json_store::update_if_changed::<SessionsFile, _>(&paths.sessions(), |file| {
        let mut added = BTreeMap::new();
        for (app, sessions) in new {
            let list = file.sessions.entry(app.clone()).or_default();
            let mut recorded = Recorded::of(list);
            let mut n = 0;
            for s in sessions {
                if !recorded.has(s) {
                    recorded.add(s);
                    list.push(s.clone());
                    n += 1;
                }
            }
            list.sort_by(|a, b| b.started_at.cmp(&a.started_at));
            list.truncate(MAX_SESSIONS_PER_GAME);
            added.insert(app.clone(), n);
        }
        Ok(added)
    })
}

/// Takes out of the journal the sessions of the games `apps` (app names)
/// that `added` picks: what an [`add_sessions`] wrote, told apart by what it
/// marked them with. Gives how many of each game's were taken out.
pub fn take_back_sessions(
    paths: &DataPaths,
    apps: &[String],
    added: impl Fn(&LocalGameSession) -> bool,
) -> Result<BTreeMap<String, usize>> {
    json_store::update_if_changed::<SessionsFile, _>(&paths.sessions(), |file| {
        let mut taken = BTreeMap::new();
        for app in apps {
            let Some(list) = file.sessions.get_mut(app) else { continue };
            let before = list.len();
            list.retain(|s| !added(s));
            taken.insert(app.clone(), before - list.len());
            if list.is_empty() {
                file.sessions.shift_remove(app);
            }
        }
        Ok(taken)
    })
}

/// Raises `totalPlayed` / `lastPlayed` of each `(app, minutes, last played,
/// first played)` to the launcher's when it is ahead, and lowers
/// `firstPlayed` to the launcher's first play when that is earlier (else,
/// when it has none, it is the last play).
pub fn raise_playtime(paths: &DataPaths, entries: &[(String, u64, Option<String>, Option<String>)]) -> Result<Vec<String>> {
    let current: TimestampFile = json_store::read(&paths.timestamps())?;
    let behind = |app: &str, minutes: u64, last: &Option<String>, first: &Option<String>| {
        let t = current.get(app);
        let total = t.map(|t| t.total_played.get()).unwrap_or(0.0);
        let ours = t.and_then(|t| t.last_played.clone()).unwrap_or_default();
        let our_first = t.and_then(|t| t.first_played.clone()).unwrap_or_default();
        minutes as f64 > total
            || last.as_deref().is_some_and(|l| l > ours.as_str())
            || first.as_deref().is_some_and(|f| our_first.is_empty() || f < our_first.as_str())
    };
    let changed: Vec<_> = entries.iter().filter(|(app, m, l, f)| behind(app, *m, l, f)).collect();
    if changed.is_empty() {
        return Ok(Vec::new());
    }
    json_store::update_value(&paths.timestamps(), |root| {
        if !root.is_object() {
            *root = json!({});
        }
        let map = root.as_object_mut().expect("object");
        for (app, minutes, last, first) in &changed {
            let entry = map.entry(app.clone()).or_insert_with(|| json!({"firstPlayed": "", "lastPlayed": "", "totalPlayed": 0}));
            if !entry.is_object() {
                *entry = json!({});
            }
            if *minutes as f64 > entry.get("totalPlayed").and_then(Value::as_f64).unwrap_or(0.0) {
                entry["totalPlayed"] = json!(minutes);
            }
            if let Some(last) = last {
                if last.as_str() > entry.get("lastPlayed").and_then(Value::as_str).unwrap_or("") {
                    entry["lastPlayed"] = json!(last);
                }
            }
            let ours = entry.get("firstPlayed").and_then(Value::as_str).unwrap_or("").to_string();
            if let Some(first) = first.as_ref().filter(|f| ours.is_empty() || f.as_str() < ours.as_str()) {
                entry["firstPlayed"] = json!(first);
            } else if let Some(last) = last.as_ref().filter(|_| ours.is_empty()) {
                entry["firstPlayed"] = json!(last);
            }
        }
        Ok(())
    })?;
    Ok(changed.into_iter().map(|(app, ..)| app.clone()).collect())
}

/// How many Collection entries came from each launcher (one read of the
/// Collection's file).
pub fn counts(paths: &DataPaths) -> std::collections::BTreeMap<Launcher, usize> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    let mut out: std::collections::BTreeMap<Launcher, usize> = Launcher::ALL.iter().map(|l| (*l, 0)).collect();
    for launcher in metas.games.values().filter_map(|m| Launcher::from_source(&m.source)) {
        *out.entry(launcher).or_default() += 1;
    }
    out
}

/// Takes the entries that came from `launcher` out of the Collection, with
/// their status and notes (their play time, sessions and journal stay in
/// their own files and are there again if they come back).
pub fn remove(paths: &DataPaths, launcher: Launcher) -> Result<usize> {
    let mut gone = HashSet::new();
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        file.games.retain(|app, m| {
            let ours = m.source == launcher.id();
            if ours {
                gone.insert(app.clone());
            }
            !ours
        });
        Ok(())
    })?;
    if gone.is_empty() {
        return Ok(0);
    }
    json_store::update_value(&paths.sideload_library(), |doc| {
        if let Some(list) = doc.get_mut("games").and_then(Value::as_array_mut) {
            list.retain(|g| !g.get("app_name").and_then(Value::as_str).is_some_and(|a| gone.contains(a)));
        }
        Ok(())
    })?;
    Ok(gone.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::Library;

    fn game(id: &str, title: &str, minutes: u64) -> Game {
        Game {
            id: id.into(),
            title: title.into(),
            folder: Some(format!("/games/{id}")),
            windows: true,
            minutes,
            last_played: Some("2026-01-02T03:04:05.000Z".into()),
            command: format!("lutris lutris:rungameid/{id}"),
            prefix: Some(format!("/prefixes/{id}")),
            ..Default::default()
        }
    }

    #[test]
    fn added_sessions_leave_out_the_plays_the_journal_has_and_are_taken_back_by_their_mark() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let at = |t: &str| chrono::DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&chrono::Utc);
        let session = |t: &str, secs, source: &str| heronite_data::sessions::session_from(at(t), secs, source);
        let here = session("2024-01-01T20:30:00Z", 600, "heroic");
        add_sessions(&paths, &BTreeMap::from([("g".to_owned(), vec![here.clone()])])).unwrap();
        let brought = vec![session("2024-01-01T20:00:00Z", 3600, "elsewhere"), session("2024-01-02T20:00:00Z", 60, "elsewhere")];
        let new = BTreeMap::from([("g".to_owned(), brought.clone())]);
        assert_eq!(add_sessions(&paths, &new).unwrap()["g"], 1, "the play recorded here as well is left out");
        assert_eq!(add_sessions(&paths, &new).unwrap()["g"], 0, "the same sessions again add nothing");
        let taken = take_back_sessions(&paths, &["g".to_owned()], |s| s.source == "elsewhere").unwrap();
        assert_eq!(taken["g"], 1);
        let journal: SessionsFile = json_store::read(&paths.sessions()).unwrap();
        assert_eq!(journal.sessions["g"], [here]);
    }

    #[test]
    fn a_play_is_found_recorded_as_going_through_every_session_finds_it() {
        // What `Recorded::has` answers, one session at a time.
        fn walked(list: &[LocalGameSession], s: &LocalGameSession) -> bool {
            list.iter().any(|o| {
                (o.started_at == s.started_at && o.source == s.source)
                    || (o.source != s.source && o.started_at < s.ended_at && s.started_at < o.ended_at)
            })
        }
        let at = |minutes: i64| {
            (chrono::DateTime::UNIX_EPOCH + chrono::Duration::minutes(minutes)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let session = |start: i64, len: i64, source: &str| LocalGameSession {
            started_at: at(start),
            ended_at: if len < 0 { String::new() } else { at(start + len) },
            source: source.into(),
            ..Default::default()
        };
        let sources = ["heroic", "steam", "ext:tracker"];
        // Spread over a day, some long, some open (no end yet).
        let list: Vec<LocalGameSession> =
            (0..60).map(|i| session((i * 37) % 1440, [5, 90, 600, -1][(i % 4) as usize], sources[(i % 3) as usize])).collect();
        let recorded = Recorded::of(&list);
        let mut found = 0;
        for start in (0..1500).step_by(7) {
            for len in [1, 30, 300, -1] {
                for source in sources.iter().chain(&["new"]) {
                    let s = session(start, len, source);
                    assert_eq!(recorded.has(&s), walked(&list, &s), "{s:?}");
                    found += usize::from(walked(&list, &s));
                }
            }
        }
        assert!(found > 100, "the cases cover both answers: {found}");

        // What a batch adds counts for the rest of it.
        let mut recorded = Recorded::default();
        let first = session(100, 60, "steam");
        recorded.add(&first);
        assert!(recorded.has(&session(100, 5, "steam")), "the same start of the same source");
        assert!(recorded.has(&session(120, 5, "heroic")), "another source's play within it");
        assert!(!recorded.has(&session(120, 5, "steam")), "its own source may play twice in an hour");
        assert!(!recorded.has(&session(170, 5, "heroic")));
    }

    #[test]
    fn adds_refreshes_and_keeps_the_games_a_launcher_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let first = [game("1", "Celeste", 90), game("2", "Hades", 0)];
        assert_eq!(
            sync(&paths, Path::new("/home/u"), Launcher::Lutris, &first, &BTreeSet::new(), false).unwrap(),
            Report { added: 2, updated: 0 }
        );

        let lib = Library::load(&paths).unwrap();
        let celeste = lib.get("sideload_lutris_1").unwrap();
        assert!(celeste.installed);
        assert_eq!(celeste.source_label, "Lutris");
        assert_eq!(celeste.launch_kind.as_deref(), Some(LAUNCH_KIND));
        assert_eq!(celeste.playtime_minutes, 90);
        let m = celeste.meta.as_ref().unwrap();
        assert_eq!(m.launcher_args.as_deref(), Some("lutris lutris:rungameid/1"));
        assert_eq!(m.extra.get(PREFIX_KEY), Some(&json!("/prefixes/1")));
        assert_eq!(m.extra.get(RUNS_FROM_KEY), None);

        let (meta_time, list_time) = (json_store::mtime(&paths.local_meta()), json_store::mtime(&paths.sideload_library()));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(sync(&paths, Path::new("/home/u"), Launcher::Lutris, &first, &BTreeSet::new(), false).unwrap(), Report::default());
        assert_eq!((json_store::mtime(&paths.local_meta()), json_store::mtime(&paths.sideload_library())), (meta_time, list_time));

        let mut renamed = game("1", "Celeste (2018)", 120);
        renamed.last_played = Some("2026-02-01T00:00:00.000Z".into());
        assert_eq!(
            sync(&paths, Path::new("/home/u"), Launcher::Lutris, &[renamed], &BTreeSet::new(), false).unwrap(),
            Report { added: 0, updated: 3 }
        );
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.get("sideload_lutris_1").unwrap().title, "Celeste (2018)");
        assert_eq!(lib.get("sideload_lutris_1").unwrap().playtime_minutes, 120);
        assert!(!lib.get("sideload_lutris_2").unwrap().installed);

        assert_eq!(counts(&paths)[&Launcher::Lutris], 2);
        assert_eq!(remove(&paths, Launcher::Lutris).unwrap(), 2);
        assert!(Library::load(&paths).unwrap().games.is_empty());
    }

    #[cfg(unix)]
    fn startable(id: &str, title: &str) -> Game {
        let mut g = game(id, title, 90);
        g.own = Some(Own {
            program: format!("/games/{id}/bin/game.exe"),
            args: "-windowed".into(),
            working_dir: Some(format!("/games/{id}")),
            wine: Some(crate::Wine { bin: "/lutris/runners/wine/ge-8/bin/wine".into(), name: "ge-8".into(), proton: false }),
            env: vec![("DXVK_HUD".into(), "fps".into()), ("WINEDEBUG".into(), "-all".into())],
        });
        g
    }

    #[cfg(unix)]
    #[test]
    fn lutris_games_start_here_when_picked() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let mut doom = game("2", "Doom", 0);
        doom.windows = false;
        let games = [startable("1", "Celeste"), doom];
        let mine = [("enviromentOptions".to_string(), json!([{"key": "WINEDEBUG", "value": "+mine"}]))];
        heronite_data::game_config::set_game_settings(&paths, "lutris_1", "/home/u", &mine).unwrap();
        let global = [("enviromentOptions".to_string(), json!([{"key": "PROTON_LOG", "value": "1"}]))];
        heronite_data::game_config::set_global_settings(&paths, "/home/u", &global).unwrap();
        let mut hades = startable("3", "Hades");
        hades.own.as_mut().unwrap().env.truncate(1);
        let games = [games[0].clone(), games[1].clone(), hades];
        assert_eq!(sync(&paths, home, Launcher::Lutris, &games, &BTreeSet::new(), true).unwrap(), Report { added: 3, updated: 0 });
        let hades = heronite_data::game_config::game_overrides(&paths, "lutris_3");
        assert_eq!(hades["enviromentOptions"], json!([{"key": "PROTON_LOG", "value": "1"}, {"key": "DXVK_HUD", "value": "fps"}]));

        let lib = Library::load(&paths).unwrap();
        let celeste = lib.get("sideload_lutris_1").unwrap();
        assert_eq!((celeste.source_label, celeste.launch_kind.as_deref()), ("Lutris", Some("executable")));
        let m = celeste.meta.as_ref().unwrap();
        assert_eq!((m.remapped_executable.as_deref(), m.launcher_args.as_deref()), (Some("/games/1/bin/game.exe"), None));
        assert_eq!(m.extra.get(PREFIX_KEY), Some(&json!("/prefixes/1")));
        assert_eq!(celeste.game.install.executable.as_deref(), Some("/games/1/bin/game.exe"));
        assert_eq!(heronite_data::sideload::working_dir_of(&celeste.game), Some("/games/1"));
        let config = heronite_data::game_config::game_overrides(&paths, "lutris_1");
        assert_eq!(config["winePrefix"], "/prefixes/1");
        assert_eq!(config["wineVersion"], json!({"bin": "/lutris/runners/wine/ge-8/bin/wine", "name": "ge-8", "type": "wine"}));
        assert_eq!(config["launcherArgs"], "-windowed");
        assert_eq!(config["enviromentOptions"], json!([{"key": "WINEDEBUG", "value": "+mine"}, {"key": "DXVK_HUD", "value": "fps"}]));
        let managed = heronite_data::launchers::managed_paths(&paths, "/home/u");
        assert!(managed.iter().any(|p| p.path == Path::new("/prefixes/1") && p.owner == "Lutris"));
        assert_eq!(lib.get("sideload_lutris_2").unwrap().launch_kind.as_deref(), Some(LAUNCH_KIND));

        let mut moved = startable("1", "Celeste (2018)");
        moved.own.as_mut().unwrap().program = "/elsewhere/game.exe".into();
        moved.minutes = 200;
        assert_eq!(sync(&paths, home, Launcher::Lutris, &[moved.clone()], &BTreeSet::new(), true).unwrap().updated, 2);
        let lib = Library::load(&paths).unwrap();
        let celeste = lib.get("sideload_lutris_1").unwrap();
        assert_eq!((celeste.title.as_str(), celeste.playtime_minutes), ("Celeste", 200));
        assert_eq!(celeste.meta.as_ref().unwrap().remapped_executable.as_deref(), Some("/games/1/bin/game.exe"));

        sync(&paths, home, Launcher::Lutris, &[moved.clone()], &BTreeSet::new(), false).unwrap();
        let lib = Library::load(&paths).unwrap();
        let celeste = lib.get("sideload_lutris_1").unwrap();
        assert_eq!(celeste.launch_kind.as_deref(), Some(LAUNCH_KIND));
        let m = celeste.meta.as_ref().unwrap();
        assert_eq!((m.launcher_args.as_deref(), m.remapped_executable.as_deref()), (Some("lutris lutris:rungameid/1"), None));
        assert_eq!(m.extra.get(PROGRAM_KEY), Some(&json!("/elsewhere/game.exe")));
        assert_eq!(celeste.game.install.executable.as_deref(), Some(""));
        assert_eq!(heronite_data::sideload::working_dir_of(&celeste.game), None);

        sync(&paths, home, Launcher::Lutris, &[moved], &BTreeSet::new(), true).unwrap();
        let lib = Library::load(&paths).unwrap();
        let celeste = lib.get("sideload_lutris_1").unwrap();
        assert_eq!(celeste.launch_kind.as_deref(), Some("executable"));
        assert_eq!(celeste.game.install.executable.as_deref(), Some("/elsewhere/game.exe"));
        assert_eq!(celeste.meta.as_ref().unwrap().extra.get(PROGRAM_KEY), None);
        let config = heronite_data::game_config::game_overrides(&paths, "lutris_1");
        assert_eq!(config["enviromentOptions"].as_array().unwrap().len(), 2);
    }
}
