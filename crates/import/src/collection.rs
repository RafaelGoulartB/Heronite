//! The Collection entries of the games Lutris, Bottles, Faugus and Playnite start: a sideload
//! entry (`sideload_apps/library.json`) and its Collection metadata
//! (`local_library/library.json`) with the launcher's command line
//! ([`LAUNCH_KIND`]), plus the launcher's play time when it is ahead.
//! Every Playnite game comes with what Playnite knew of it (details,
//! status, the user's data: [`crate::transfer`]); the ones that can start
//! without it are brought over as this app's own instead, and so are the ones of Lutris,
//! Bottles and Faugus that can when the user picks that they start here
//! ([`Own`]): an executable entry with the launcher's program, and game
//! settings with its arguments, Wine prefix, Wine and environment
//! variables. Brought over, a game is the user's: later imports only raise
//! its play time. Once the user picks that the launcher starts them again,
//! the next import turns them back into entries that ask it. The launcher's
//! rating of a game (Playnite's) is copied once, when it has none here, and
//! the play sessions it recorded (Playnite's Game Activity add-on) as they
//! come.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use heronite_data::launchers::{brought_over, Launcher, LAUNCH_KIND, PREFIX_KEY, RUNS_FROM_KEY};
use heronite_data::models::{
    GameInfo, InstallInfo, LocalGameMeta, LocalGameSession, LocalMetaFile, SessionsFile, TimestampFile, MAX_SESSIONS_PER_GAME,
};
use heronite_data::sideload::WORKING_DIR_KEY;
use heronite_data::{json_store, DataPaths};
use serde_json::{json, Map, Value};

use crate::transfer::{self, Transfer};
use crate::{Game, Own, Report};

/// `meta` key: the launcher's rating of the game was copied ([`Game::stars`]).
/// Copied once: a rating the user changes or takes away here stays so.
const RATED_KEY: &str = "heroniteLauncherRated";
/// `meta` key: when the latest of the launcher's sessions copied started
/// ([`Game::sessions`]); only later ones are copied, so a session the user
/// deletes here stays deleted.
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
    } else if let Some(own) = here {
        own_entry(&mut info, game, own);
    }
    info
}

/// The sideload entry of a game brought over from Lutris, Bottles or
/// Faugus: its program, and the program's folder when it has none.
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

/// The Collection entry of a game brought over from Lutris, Bottles or
/// Faugus starts its program. The launcher's Wine prefix stays noted: it is
/// still the launcher's ([`heronite_data::launchers::managed_paths`]).
fn set_own_meta(meta: &mut LocalGameMeta, game: &Game, own: &Own) {
    meta.launch_kind = "executable".into();
    meta.remapped_executable = Some(own.program.clone());
    meta.launcher_args = None;
    set_paths(meta, game);
}

/// How `game` starts here, when it is brought over from Lutris, Bottles or
/// Faugus (`start_here`).
fn here(game: &Game, start_here: bool) -> Option<&Own> {
    game.own.as_ref().filter(|_| start_here && game.transfer.is_none())
}

/// The game settings of the games about to be brought over from Lutris,
/// Bottles or Faugus: their Wine prefix and Wine, arguments and environment
/// variables (added to the ones the game already has here, or inherits). A game that
/// fails is logged; the others are still written.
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
        store_game_id: Some(game.id.clone()),
        title: game.title.clone(),
        launcher_args: Some(game.command.clone()),
        completion_status_id: Some(status.to_string()),
        ..Default::default()
    };
    set_paths(&mut meta, game);
    meta
}

/// The game's Wine prefix and the folder its program runs from, as the
/// launcher has them now.
fn set_paths(meta: &mut LocalGameMeta, game: &Game) {
    for (key, value) in [(PREFIX_KEY, &game.prefix), (RUNS_FROM_KEY, &game.runs_from)] {
        match value {
            Some(v) => meta.extra.insert(key.into(), Value::String(v.clone())),
            None => meta.extra.remove(key),
        };
    }
}

/// Sets on an existing entry what the launcher may have changed.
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
    *entry != before
}

/// Turns an entry that asked Playnite to start the game into the game's own
/// (`fresh`); its pictures stay when it has none of Playnite's.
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
/// installed. The ones in `removed` (app names: the user took them out) are
/// left out. A game brought over before is the user's: only its play time
/// moves (for Lutris, Bottles and Faugus while `start_here`; without it,
/// they ask the launcher again), and for Playnite's its details and status
/// ([`crate::transfer`]). `home` is the user's home folder.
pub fn sync(
    paths: &DataPaths,
    home: &Path,
    launcher: Launcher,
    games: &[Game],
    removed: &BTreeSet<String>,
    start_here: bool,
) -> Result<Report> {
    let mut report = Report::default();
    let start_here = start_here && launcher.can_start_here();
    let games: Vec<&Game> = games.iter().filter(|g| !removed.contains(&app_name(launcher, &g.id))).collect();
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let ours: HashSet<String> = metas.games.values().filter(|m| m.source == launcher.id()).map(|m| m.app_name.clone()).collect();
    let own: HashSet<String> = metas
        .games
        .values()
        .filter(|m| m.source == launcher.id() && brought_over(m) && (start_here || !launcher.can_start_here()))
        .map(|m| m.app_name.clone())
        .collect();
    let fresh: Vec<(GameInfo, &Game)> =
        games.iter().filter(|g| !own.contains(&app_name(launcher, &g.id))).map(|g| (entry(launcher, g, here(g, start_here)), *g)).collect();
    let wanted: HashSet<&str> = fresh.iter().map(|(i, _)| i.app_name.as_str()).collect();
    // Playnite's games: all of them carry what Playnite knew (also the ones
    // brought over before); the ones of `fresh` that start here are brought
    // over now.
    let carrying: Vec<(String, &Game, &Transfer)> =
        games.iter().filter_map(|g| Some((app_name(launcher, &g.id), *g, g.transfer.as_deref()?))).collect();
    let copying: Vec<(String, &Game, &Transfer)> =
        carrying.iter().filter(|(app, _, t)| t.start.is_some() && wanted.contains(app.as_str())).cloned().collect();
    let settling: Vec<(String, &Game, &Transfer)> =
        carrying.iter().filter(|(app, _, _)| transfer::needs_settle(metas.games.get(app))).cloned().collect();
    let bringing: Vec<(String, &Game, &Own)> =
        fresh.iter().filter_map(|(i, g)| Some((i.app_name.clone(), *g, here(g, start_here)?))).collect();
    let statuses = playnite_statuses(paths, &carrying);
    let titles = launcher_titles(paths, &ours);
    // What they carry goes first: a game is brought over (or settled) once
    // its entry is written, and never again (writing it twice changes
    // nothing). Settled only when all of it was written.
    let settled = transfer::settle(paths, &settling);
    transfer::settle_starts(paths, home, &copying);
    transfer::seed(paths, &carrying);
    settle_own(paths, home, &bringing);
    let rated = copy_ratings(paths, &metas, &fresh);
    let sessions_until = copy_sessions(paths, launcher, &metas, &games);

    json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for (info, game) in &fresh {
            if let Some(m) = file.games.get_mut(&info.app_name) {
                follow_title(m, titles.get(&info.app_name), &game.title);
            }
            match (file.games.get_mut(&info.app_name), here(game, start_here)) {
                (Some(m), Some(own)) => set_own_meta(m, game, own),
                (Some(m), None) => {
                    let settle = transfer::needs_settle(Some(m));
                    if game.transfer.as_ref().is_none_or(|t| t.start.is_none()) {
                        // Also one that started here before the launcher was picked again.
                        m.launch_kind = LAUNCH_KIND.into();
                        m.remapped_executable = None;
                        m.launcher_args = Some(game.command.clone());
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
        for (app, until) in &sessions_until {
            if let Some(m) = file.games.get_mut(app) {
                m.extra.insert(SESSIONS_KEY.into(), Value::String(until.clone()));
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
            } else if ours.contains(&app)
                && !own.contains(&app)
                && !wanted.contains(app.as_str())
                && obj.get("is_installed") != Some(&json!(false))
            {
                obj.insert("is_installed".into(), json!(false));
                report.updated += 1;
            }
        }
        for (info, _) in fresh.iter().filter(|(i, _)| !seen.contains(&i.app_name)) {
            list.push(serde_json::to_value(info)?);
            report.added += 1;
        }
        Ok(())
    })?;

    // A new entry's rating and sessions are part of adding it.
    report.updated += rated.iter().filter(|app| ours.contains(*app)).count();
    report.updated += sessions_until.keys().filter(|app| ours.contains(*app)).count();
    let played: Vec<_> = games
        .iter()
        .map(|g| {
            let (minutes, last, first) = played_by_sessions(g);
            (app_name(launcher, &g.id), minutes, last, first)
        })
        .collect();
    // A new entry's play time is part of adding it.
    report.updated += raise_playtime(paths, &played)?.iter().filter(|app| ours.contains(*app)).count();
    if report.added > 0 {
        log::info!("Added {} game(s) from {} to the Collection", report.added, launcher.name());
    }
    if copying.len() + bringing.len() > 0 {
        log::info!("Brought {} game(s) over from {}: they start here", copying.len() + bringing.len(), launcher.name());
    }
    Ok(report)
}

/// The play time (minutes), last play and first play of `game`: the
/// launcher's, raised by the sessions it recorded (Playnite's Game
/// Activity), which also stand in when the launcher has none (a game whose
/// `LastActivity` or `Playtime` is missing). The first play is the earliest
/// session's start.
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

/// The titles the entries of `ours` had at the launcher's last import (the
/// sideload entries keep the launcher's title).
fn launcher_titles(paths: &DataPaths, ours: &HashSet<String>) -> HashMap<String, String> {
    let doc = json_store::read_value(&paths.sideload_library()).unwrap_or_default();
    let Some(list) = doc.get("games").and_then(Value::as_array) else { return HashMap::new() };
    list.iter()
        .filter_map(|g| Some((g.get("app_name")?.as_str()?, g.get("title")?.as_str()?)))
        .filter(|(app, _)| ours.contains(*app))
        .map(|(app, title)| (app.to_owned(), title.to_owned()))
        .collect()
}

/// The Collection title of `meta` follows the launcher's rename (to
/// `title`) while it is empty or still the launcher's title of the last
/// import (`last`): one the user changed here stays.
fn follow_title(meta: &mut LocalGameMeta, last: Option<&String>, title: &str) {
    let title = title.trim();
    if title.is_empty() || meta.title == title {
        return;
    }
    if meta.title.trim().is_empty() || last.is_some_and(|l| l.trim() == meta.title.trim()) {
        meta.title = title.to_owned();
    }
}

/// The completion statuses Playnite's games of an import are set by: every
/// status of theirs is one of the list first (linked to the one of its name,
/// else added: `heronite_data::status::ensure_playnite_statuses`).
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

/// Rates the games of `fresh` the launcher rated whose rating was not copied
/// yet ([`RATED_KEY`] of their entry in `metas`), unless the user rated them
/// here. The app names done (none when the write fails: they are tried at
/// the next import).
fn copy_ratings(paths: &DataPaths, metas: &LocalMetaFile, fresh: &[(GameInfo, &Game)]) -> HashSet<String> {
    let todo: Vec<(String, u8)> = fresh
        .iter()
        .filter(|(i, _)| metas.games.get(&i.app_name).is_none_or(|m| !m.extra.contains_key(RATED_KEY)))
        .filter_map(|(i, g)| Some((i.app_name.clone(), g.stars?)))
        .collect();
    let keys: Vec<(String, u8)> =
        todo.iter().map(|(app, stars)| (heronite_data::journal::collection_key("sideload", app), *stars)).collect();
    match heronite_data::ratings::set_unrated(paths, &keys) {
        Ok(()) => todo.into_iter().map(|(app, _)| app).collect(),
        Err(e) => {
            log::warn!("Copying the launcher's ratings: {e:#}");
            HashSet::new()
        }
    }
}

/// Adds to `local_library/sessions.json` the sessions of `games` that started
/// after the last ones copied ([`SESSIONS_KEY`] of their entry in `metas`),
/// in one write; each game keeps its newest [`MAX_SESSIONS_PER_GAME`]. The
/// games that got some, with when the latest of theirs started (none when
/// the write fails: they are tried at the next import).
fn copy_sessions(paths: &DataPaths, launcher: Launcher, metas: &LocalMetaFile, games: &[&Game]) -> BTreeMap<String, String> {
    let mut new: BTreeMap<String, Vec<LocalGameSession>> = BTreeMap::new();
    for g in games {
        let app = app_name(launcher, &g.id);
        let until = metas.games.get(&app).and_then(|m| m.extra.get(SESSIONS_KEY)).and_then(Value::as_str).unwrap_or_default();
        // RFC 3339 in UTC with milliseconds: compared as text.
        let later: Vec<_> = g.sessions.iter().filter(|s| s.started_at.as_str() > until).cloned().collect();
        if !later.is_empty() {
            new.insert(app, later);
        }
    }
    if new.is_empty() {
        return BTreeMap::new();
    }
    let written = json_store::update_if_changed::<SessionsFile, _>(&paths.sessions(), |file| {
        for (app, sessions) in &new {
            let list = file.sessions.entry(app.clone()).or_default();
            for s in sessions {
                // Also the same play recorded here: a game this app asked the
                // launcher to start.
                let known = |o: &LocalGameSession| {
                    (o.started_at == s.started_at && o.source == s.source)
                        || (o.source != s.source && o.started_at < s.ended_at && s.started_at < o.ended_at)
                };
                if !list.iter().any(known) {
                    list.push(s.clone());
                }
            }
            list.sort_by(|a, b| b.started_at.cmp(&a.started_at));
            list.truncate(MAX_SESSIONS_PER_GAME);
        }
        Ok(())
    });
    match written {
        Ok(()) => new.into_iter().filter_map(|(app, s)| Some((app, s.into_iter().map(|s| s.started_at).max()?))).collect(),
        Err(e) => {
            log::warn!("Copying the launcher's play sessions: {e:#}");
            BTreeMap::new()
        }
    }
}

/// Raises `totalPlayed` / `lastPlayed` of each `(app, minutes, last played,
/// first played)` to the launcher's when it is ahead, and lowers
/// `firstPlayed` to the launcher's first play when that is earlier (else,
/// when it has none, it is the last play). Dates are RFC 3339 in UTC. The
/// entries that changed.
pub(crate) fn raise_playtime(paths: &DataPaths, entries: &[(String, u64, Option<String>, Option<String>)]) -> Result<Vec<String>> {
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
/// their own files and are there again if they come back). How many were
/// removed.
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

        // Again: nothing new, and nothing written (the Collection would reload).
        let (meta_time, list_time) = (json_store::mtime(&paths.local_meta()), json_store::mtime(&paths.sideload_library()));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(sync(&paths, Path::new("/home/u"), Launcher::Lutris, &first, &BTreeSet::new(), false).unwrap(), Report::default());
        assert_eq!((json_store::mtime(&paths.local_meta()), json_store::mtime(&paths.sideload_library())), (meta_time, list_time));

        // Hades was removed from Lutris, Celeste renamed and played more.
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

    /// A game the user took out of the Collection is not brought back.
    #[test]
    fn leaves_out_the_games_the_user_removed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let removed: BTreeSet<String> = ["lutris_2".to_string()].into();
        let games = [game("1", "Celeste", 0), game("2", "Hades", 0)];
        assert_eq!(sync(&paths, Path::new("/home/u"), Launcher::Lutris, &games, &removed, false).unwrap(), Report { added: 1, updated: 0 });
        let lib = Library::load(&paths).unwrap();
        assert!(lib.get("sideload_lutris_1").is_some() && lib.get("sideload_lutris_2").is_none());
    }

    /// Playnite's games are labelled as its, and remember where their
    /// emulator runs from.
    #[test]
    fn playnites_games_are_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let mut castlevania = game("71581114-f5b5-44e2-b5c9-d2ff835b199e", "Castlevania", 129);
        castlevania.prefix = None;
        castlevania.runs_from = Some("/emulators/duckstation".into());
        assert_eq!(
            sync(&paths, Path::new("/home/u"), Launcher::Playnite, &[castlevania], &BTreeSet::new(), false).unwrap(),
            Report { added: 1, updated: 0 }
        );
        let lib = Library::load(&paths).unwrap();
        let g = lib.get("sideload_playnite_71581114-f5b5-44e2-b5c9-d2ff835b199e").unwrap();
        assert_eq!(g.source_label, "Playnite");
        let m = g.meta.as_ref().unwrap();
        assert_eq!((m.extra.get(RUNS_FROM_KEY), m.extra.get(PREFIX_KEY)), (Some(&json!("/emulators/duckstation")), None));
    }

    fn copied(id: &str, title: &str, start: transfer::Start) -> Game {
        use heronite_data::game_actions::{Action, ActionKind};
        let mut g = game(id, title, 129);
        g.prefix = None;
        g.command = format!("explorer.exe playnite://playnite/start/{id}");
        g.stars = Some(5);
        g.transfer = Some(Box::new(Transfer {
            start: Some(start),
            details: heronite_metadata::providers::PlayniteGame {
                id: id.into(),
                name: title.into(),
                description: Some("<p>A <b>gothic</b> castle.</p>".into()),
                release_date: Some("1997-03-20".into()),
                developers: vec!["Konami".into()],
                genres: vec!["Metroidvania".into()],
                critic_score: Some(93),
                links: vec!["https://example.com/sotn".into()],
                ..Default::default()
            },
            library: "/playnite/library".into(),
            favourite: true,
            hidden: false,
            status: Some(("3c0b5e1f-0000-0000-0000-000000000001".into(), "Beaten".into())),
            notes: Some("Inverted castle next".into()),
            added: Some("2021-06-01".into()),
            categories: vec!["Couch".into()],
            actions: transfer::with_ids(vec![Action {
                name: "Manual".into(),
                kind: ActionKind::Open,
                target: "https://example.com/manual".into(),
                ..Default::default()
            }]),
            ..Default::default()
        }));
        g
    }

    fn program(path: &str, args: &str, working_dir: Option<&str>) -> transfer::Start {
        transfer::Start::Program { path: path.into(), args: args.into(), working_dir: working_dir.map(str::to_string) }
    }

    /// A Playnite game that can start without Playnite comes over as this
    /// app's own, with what Playnite knew of it; from then on it is the
    /// user's.
    #[test]
    fn playnites_games_come_over_as_this_apps_own() {
        use heronite_data::sideload::WORKING_DIR_KEY;
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let id = "71581114-f5b5-44e2-b5c9-d2ff835b199e";
        let app = format!("playnite_{id}");
        let sotn = copied(id, "Castlevania", program("/games/sotn/bin/sotn.exe", "-windowed -lang en", Some("/games/sotn")));
        assert_eq!(sync(&paths, home, Launcher::Playnite, std::slice::from_ref(&sotn), &BTreeSet::new(), false).unwrap().added, 1);

        let lib = Library::load(&paths).unwrap();
        let g = lib.get(&format!("sideload_{app}")).unwrap();
        assert_eq!(g.source_label, "Playnite");
        assert_eq!(g.launch_kind.as_deref(), Some("executable"));
        assert!(g.installed && g.favourite && !g.hidden);
        assert_eq!(g.playtime_minutes, 129);
        assert_eq!(g.status_id, "beaten");
        let m = g.meta.as_ref().unwrap();
        assert_eq!(m.remapped_executable.as_deref(), Some("/games/sotn/bin/sotn.exe"));
        assert_eq!((m.launcher_args.as_deref(), m.playnite_id.as_str()), (None, id));
        assert_eq!(m.notes.as_deref(), Some("Inverted castle next"));
        let info = &g.game;
        assert_eq!(info.install.executable.as_deref(), Some("/games/sotn/bin/sotn.exe"));
        assert_eq!(heronite_data::sideload::working_dir_of(info), Some("/games/sotn"));
        assert_eq!(info.rest.get(WORKING_DIR_KEY), Some(&json!("/games/sotn")));

        let key = format!("sideload_{app}");
        assert_eq!(heronite_data::game_config::game_overrides(&paths, &app).get("launcherArgs"), Some(&json!("-windowed -lang en")));
        assert_eq!(heronite_data::ratings::load(&paths).get(&key), Some(&5));
        assert_eq!(heronite_data::added::load(&paths).get(&key).map(String::as_str), Some("2021-06-01"));
        assert_eq!(heronite_data::game_actions::load(&paths)[&key][0].target, "https://example.com/manual");
        let store: Value = json_store::read_value(&paths.store_config()).unwrap();
        let couch = &store["games"]["customCategories"]["Couch"];
        assert_eq!(couch, &json!([heronite_data::categories::game_ref("sideload", &app)]));
        let md = heronite_metadata::store::get_game_metadata(&paths, "sideload", &app).unwrap().unwrap();
        assert_eq!(md.description.as_deref(), Some("A gothic castle."));
        assert_eq!((md.release_date.as_deref(), md.developers.as_slice()), (Some("1997-03-20"), &["Konami".to_string()][..]));
        assert_eq!(md.critic_score.map(|s| s.get()), Some(93.0));
        assert_eq!(md.websites, ["https://example.com/sotn"]);

        // The user changes it here; Playnite renames it and drops it later:
        // it stays as the user has it, only its play time follows Playnite.
        heronite_data::status::set_game_status(&paths, &app, "completed", &Default::default()).unwrap();
        let mut renamed = copied(id, "Castlevania: SOTN", program("/elsewhere/sotn.exe", "", None));
        renamed.minutes = 300;
        assert_eq!(sync(&paths, home, Launcher::Playnite, &[renamed], &BTreeSet::new(), false).unwrap(), Report { added: 0, updated: 1 });
        assert_eq!(sync(&paths, home, Launcher::Playnite, &[], &BTreeSet::new(), false).unwrap(), Report::default());
        let lib = Library::load(&paths).unwrap();
        let g = lib.get(&format!("sideload_{app}")).unwrap();
        assert_eq!((g.title.as_str(), g.installed, g.playtime_minutes), ("Castlevania", true, 300));
        assert_eq!(g.status_id, "completed");
        assert_eq!(g.meta.as_ref().unwrap().remapped_executable.as_deref(), Some("/games/sotn/bin/sotn.exe"));
    }

    /// An emulated game comes with its emulator's command line and ROMs; a
    /// game Playnite started before is brought over, keeping the status the
    /// user gave it.
    #[test]
    fn a_game_playnite_started_is_brought_over() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let id = "00000002-0000-0000-0000-000000000002";
        let app = format!("playnite_{id}");
        let mut linked = copied(id, "Okami", program("/x.exe", "", None));
        linked.transfer = None;
        sync(&paths, home, Launcher::Playnite, &[linked], &BTreeSet::new(), false).unwrap();
        heronite_data::status::set_game_status(&paths, &app, "playing", &Default::default()).unwrap();
        assert_eq!(Library::load(&paths).unwrap().get(&format!("sideload_{app}")).unwrap().launch_kind.as_deref(), Some(LAUNCH_KIND));

        let rom = transfer::Rom { name: Some("Disc".into()), path: "/roms/okami.iso".into() };
        let start = transfer::Start::Emulator {
            name: "PCSX2".into(),
            program: "/emu/pcsx2/pcsx2-qt.exe".into(),
            args: r#"-batch -fullscreen "{ImagePath}""#.into(),
            roms: vec![rom],
        };
        let report = sync(&paths, home, Launcher::Playnite, &[copied(id, "Okami", start)], &BTreeSet::new(), false).unwrap();
        assert_eq!(report, Report { added: 0, updated: 1 });
        let lib = Library::load(&paths).unwrap();
        let g = lib.get(&format!("sideload_{app}")).unwrap();
        assert_eq!((g.launch_kind.as_deref(), g.status_id.as_str()), (Some("emulator"), "playing"));
        let m = g.meta.as_ref().unwrap();
        assert_eq!(m.remapped_executable.as_deref(), Some("/emu/pcsx2/pcsx2-qt.exe"));
        assert_eq!(m.launcher_args.as_deref(), Some(r#"-batch -fullscreen "{ImagePath}""#));
        assert_eq!(m.roms.as_ref().unwrap()[0].path, "/roms/okami.iso");
        assert_eq!(m.emulator_name.as_deref(), Some("PCSX2"));
        assert_eq!(m.extra.get(RUNS_FROM_KEY), None);
        assert_eq!(g.game.install.executable.as_deref(), Some("/emu/pcsx2/pcsx2-qt.exe"));
        // The day it was added to Playnite.
        assert_eq!(heronite_data::added::load(&paths).get(&format!("sideload_{app}")).map(String::as_str), Some("2021-06-01"));
    }

    /// Playnite's games not installed come in as not installed, and its
    /// rating of a game is copied once: what the user does with it here
    /// stays.
    #[test]
    fn a_launchers_rating_is_copied_once_and_games_not_installed_stay_so() {
        use heronite_data::ratings;
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let mut gone = Game { not_installed: true, folder: None, stars: Some(4), ..game("1", "Gone", 0) };
        let rated = Game { stars: Some(2), ..game("2", "Rated", 30) };
        let mine = Game { stars: Some(5), ..game("3", "Mine", 0) };
        // Comes in unrated, and is rated in Playnite later.
        let mut later = game("4", "Later", 0);
        ratings::set_rating(&paths, "sideload_playnite_3", Some(1)).unwrap();
        let games = [gone.clone(), rated.clone(), mine.clone(), later.clone()];
        assert_eq!(sync(&paths, home, Launcher::Playnite, &games, &BTreeSet::new(), false).unwrap().added, 4);

        let lib = Library::load(&paths).unwrap();
        let installed = |app: &str| lib.get(&format!("sideload_playnite_{app}")).unwrap().installed;
        assert_eq!((installed("1"), installed("2")), (false, true));
        assert_eq!(lib.get("sideload_playnite_1").unwrap().game.install.install_path, None);
        let stars = |paths: &DataPaths| {
            let all = ratings::load(paths);
            ["1", "2", "3", "4"].map(|app| all.get(&format!("sideload_playnite_{app}")).copied())
        };
        assert_eq!(stars(&paths), [Some(4), Some(2), Some(1), None], "the user's own rating stays");

        // The user takes a rating away here; Playnite installs a game and
        // rates another.
        ratings::set_rating(&paths, "sideload_playnite_2", None).unwrap();
        gone.not_installed = false;
        gone.folder = Some("/games/1".into());
        later.stars = Some(3);
        let games = [gone, rated, mine, later];
        // The game installed, and the one rated: the Collection hears of both.
        let report = sync(&paths, home, Launcher::Playnite, &games, &BTreeSet::new(), false).unwrap();
        assert_eq!(report, Report { added: 0, updated: 2 });
        assert_eq!(stars(&paths), [Some(4), None, Some(1), Some(3)]);
        let lib = Library::load(&paths).unwrap();
        let g = lib.get("sideload_playnite_1").unwrap();
        assert!(g.installed);
        assert_eq!(g.game.install.install_path.as_deref(), Some("/games/1"));
    }

    /// The sessions Playnite recorded come in as they come: once each, a
    /// session the user deletes here stays deleted, and a game brought over
    /// keeps getting them.
    #[test]
    fn a_launchers_sessions_are_copied_as_they_come() {
        use heronite_data::models::SessionsFile;
        use heronite_data::sessions::session_from;
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let at = |day: u32| chrono::NaiveDate::from_ymd_opt(2024, 3, day).unwrap().and_hms_opt(20, 0, 0).unwrap().and_utc();
        let played = |days: &[u32]| days.iter().map(|d| session_from(at(*d), 3600, "playnite")).collect::<Vec<_>>();
        let sessions = |paths: &DataPaths, app: &str| {
            let file: SessionsFile = json_store::read(&paths.sessions()).unwrap();
            file.sessions.get(app).map(|l| l.iter().map(|s| s.started_at[8..10].to_string()).collect::<Vec<_>>()).unwrap_or_default()
        };
        let celeste = Game { sessions: played(&[1, 2]), ..game("1", "Celeste", 120) };
        let mut sotn = copied("71581114-f5b5-44e2-b5c9-d2ff835b199e", "Castlevania", program("/g/sotn.exe", "", None));
        sotn.sessions = played(&[5]);
        let sotn_app = "playnite_71581114-f5b5-44e2-b5c9-d2ff835b199e";
        sync(&paths, home, Launcher::Playnite, &[celeste.clone(), sotn.clone()], &BTreeSet::new(), false).unwrap();
        assert_eq!(sessions(&paths, "playnite_1"), ["02", "01"], "newest first");
        assert_eq!(sessions(&paths, sotn_app), ["05"]);
        // Nothing new: nothing changes.
        let before = std::fs::read_to_string(paths.sessions()).unwrap();
        assert_eq!(sync(&paths, home, Launcher::Playnite, &[celeste, sotn.clone()], &BTreeSet::new(), false).unwrap(), Report::default());
        assert_eq!(std::fs::read_to_string(paths.sessions()).unwrap(), before);

        // The user deletes one; Playnite records more, for both games (the
        // second one now this app's own).
        let gone = heronite_data::sessions::sorted_newest_first(&played(&[1]))[0].clone();
        heronite_data::sessions::edit_session(&paths, "playnite_1", Some(&gone), None).unwrap();
        // One more was started here, which asked Playnite: both recorded it.
        let here = session_from(at(4) + chrono::Duration::minutes(1), 3500, "heroic");
        heronite_data::sessions::edit_session(&paths, "playnite_1", None, Some(here)).unwrap();
        let celeste = Game { sessions: played(&[1, 2, 3, 4]), ..game("1", "Celeste", 180) };
        sotn.sessions = played(&[5, 6]);
        let report = sync(&paths, home, Launcher::Playnite, &[celeste, sotn], &BTreeSet::new(), false).unwrap();
        // Both games' new sessions, and Celeste's play time.
        assert_eq!(report, Report { added: 0, updated: 3 });
        // The deleted one stays deleted, and the one recorded here is not doubled.
        assert_eq!(sessions(&paths, "playnite_1"), ["04", "03", "02"]);
        let file: SessionsFile = json_store::read(&paths.sessions()).unwrap();
        assert_eq!(file.sessions["playnite_1"][0].source, "heroic");
        assert_eq!(sessions(&paths, sotn_app), ["06", "05"]);
    }

    /// Playnite's store games and games not installed come in only once the
    /// user picks so; picked off again, the ones that came in stay, as not
    /// installed.
    #[test]
    fn the_users_picks_decide_which_games_come_in() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let found = crate::Found {
            launcher: Launcher::Playnite,
            location: "/playnite/library".into(),
            flatpak: false,
            games: vec![
                game("1", "Own", 10),
                Game { store: true, ..game("2", "Portal", 20) },
                Game { not_installed: true, folder: None, ..game("3", "Gone", 0) },
                Game { store: true, not_installed: true, folder: None, ..game("4", "Owned", 0) },
            ],
            heroic: None,
            in_use: false,
        };
        let sync = |not_installed, store_games| {
            crate::sync(&paths, home, &found, &BTreeSet::new(), false, crate::Include { not_installed, store_games }).unwrap()
        };
        let listed = || {
            let lib = Library::load(&paths).unwrap();
            ["1", "2", "3", "4"].map(|app| lib.get(&format!("sideload_playnite_{app}")).map(|g| g.installed))
        };
        assert_eq!(sync(false, false).added, 1);
        assert_eq!(listed(), [Some(true), None, None, None]);
        assert_eq!(sync(false, true).added, 1);
        assert_eq!(listed(), [Some(true), Some(true), None, None]);
        assert_eq!(sync(true, true).added, 2);
        assert_eq!(listed(), [Some(true), Some(true), Some(false), Some(false)]);
        assert_eq!(sync(true, false), Report { added: 0, updated: 1 });
        assert_eq!(listed(), [Some(true), Some(false), Some(false), Some(false)]);
    }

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

    /// Picked to start here, a Lutris game that can comes over as this
    /// app's own with its settings; picked back, Lutris starts it again.
    // Linux launchers' paths; imports are off on Windows (`Feature::LauncherImports`).
    #[cfg(unix)]
    #[test]
    fn lutris_games_start_here_when_picked() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let mut doom = game("2", "Doom", 0);
        doom.windows = false;
        let games = [startable("1", "Celeste"), doom];
        // The user already set a variable of their own for it here.
        let mine = [("enviromentOptions".to_string(), json!([{"key": "WINEDEBUG", "value": "+mine"}]))];
        heronite_data::game_config::set_game_settings(&paths, "lutris_1", "/home/u", &mine).unwrap();
        // The variables for all games, which a game without its own inherits.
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
        // Still Lutris': uninstalling never deletes it.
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
        // One only Lutris can start keeps asking it.
        assert_eq!(lib.get("sideload_lutris_2").unwrap().launch_kind.as_deref(), Some(LAUNCH_KIND));

        // Brought over, it is the user's: Lutris' changes only move its play time.
        let mut moved = startable("1", "Celeste (2018)");
        moved.own.as_mut().unwrap().program = "/elsewhere/game.exe".into();
        moved.minutes = 200;
        assert_eq!(sync(&paths, home, Launcher::Lutris, &[moved.clone()], &BTreeSet::new(), true).unwrap().updated, 2);
        let lib = Library::load(&paths).unwrap();
        let celeste = lib.get("sideload_lutris_1").unwrap();
        assert_eq!((celeste.title.as_str(), celeste.playtime_minutes), ("Celeste", 200));
        assert_eq!(celeste.meta.as_ref().unwrap().remapped_executable.as_deref(), Some("/games/1/bin/game.exe"));

        // Lutris starts them again.
        sync(&paths, home, Launcher::Lutris, &[moved.clone()], &BTreeSet::new(), false).unwrap();
        let lib = Library::load(&paths).unwrap();
        let celeste = lib.get("sideload_lutris_1").unwrap();
        assert_eq!(celeste.launch_kind.as_deref(), Some(LAUNCH_KIND));
        let m = celeste.meta.as_ref().unwrap();
        assert_eq!((m.launcher_args.as_deref(), m.remapped_executable.as_deref()), (Some("lutris lutris:rungameid/1"), None));
        assert_eq!(celeste.game.install.executable.as_deref(), Some(""));
        assert_eq!(heronite_data::sideload::working_dir_of(&celeste.game), None);

        // And here again, from where Lutris has it now.
        sync(&paths, home, Launcher::Lutris, &[moved], &BTreeSet::new(), true).unwrap();
        let lib = Library::load(&paths).unwrap();
        let celeste = lib.get("sideload_lutris_1").unwrap();
        assert_eq!(celeste.launch_kind.as_deref(), Some("executable"));
        assert_eq!(celeste.game.install.executable.as_deref(), Some("/elsewhere/game.exe"));
        // The variables it got stay as they are, none twice.
        let config = heronite_data::game_config::game_overrides(&paths, "lutris_1");
        assert_eq!(config["enviromentOptions"].as_array().unwrap().len(), 2);
    }

    /// Only Lutris', Bottles' and Faugus' games start here on the user's pick.
    #[test]
    fn start_here_is_only_lutris_bottles_and_faugus() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let g = startable("00000003-0000-0000-0000-000000000003", "Okami");
        sync(&paths, Path::new("/home/u"), Launcher::Playnite, std::slice::from_ref(&g), &BTreeSet::new(), true).unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(
            lib.get(&format!("sideload_{}", app_name(Launcher::Playnite, &g.id))).unwrap().launch_kind.as_deref(),
            Some(LAUNCH_KIND)
        );
        assert!(Launcher::Lutris.can_start_here() && !Launcher::Playnite.can_start_here() && !Launcher::Heroic.can_start_here());
    }

    /// What an import before every Playnite game carried its data left:
    /// a game only Playnite starts with a status guessed from its play time
    /// and none of the user's data, and a game brought over whose status of
    /// Playnite's own fell back to "not played". The next import mends both,
    /// once, and leaves what the user changed since.
    #[test]
    fn an_import_mends_what_earlier_ones_left_out_once() {
        use heronite_data::models::StatusesFile;
        use heronite_data::sessions::session_from;
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        const REPLAYING: &str = "3c0b5e1f-0000-0000-0000-000000000009";
        let (linked_id, own_id) = ("00000001-0000-0000-0000-000000000001", "00000002-0000-0000-0000-000000000002");
        let (linked_app, own_app) = (format!("playnite_{linked_id}"), format!("playnite_{own_id}"));
        // Then: the game only Playnite starts came without what it carried.
        let mut linked = copied(linked_id, "Okami", program("/x.exe", "", None));
        linked.minutes = 30;
        let carried = linked.transfer.take().map(|t| Transfer { start: None, hidden: true, ..*t }).unwrap();
        let mut own = copied(own_id, "Castlevania", program("/g/sotn.exe", "", None));
        own.transfer.as_mut().unwrap().status = Some((REPLAYING.into(), "Replaying".into()));
        sync(&paths, home, Launcher::Playnite, &[linked.clone(), own.clone()], &BTreeSet::new(), false).unwrap();
        // ... and its status of Playnite's own had no match here.
        json_store::update::<StatusesFile, _>(&paths.statuses(), |f| {
            f.statuses = heronite_data::status::default_statuses();
            Ok(())
        })
        .unwrap();
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            for m in f.games.values_mut() {
                m.extra.remove(transfer::SETTLED_KEY);
            }
            f.games[&own_app].completion_status_id = Some("not-played".into());
            Ok(())
        })
        .unwrap();
        // The user took the game brought over out of the favourites.
        heronite_data::config_games::set_favourites(&paths, &[(own_app.clone(), "Castlevania".into(), false)]).unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.get(&format!("sideload_{linked_app}")).unwrap().status_id, "played", "guessed from its play time");
        let first_played = |paths: &DataPaths| {
            let t: TimestampFile = json_store::read(&paths.timestamps()).unwrap();
            t.get(&linked_app).and_then(|t| t.first_played.clone()).unwrap_or_default()
        };
        assert_eq!(first_played(&paths), "2026-01-02T03:04:05.000Z", "its last play stood in for its first");

        // Now it carries what Playnite knew, and the sessions Game Activity recorded.
        let at = chrono::NaiveDate::from_ymd_opt(2024, 3, 1).unwrap().and_hms_opt(20, 0, 0).unwrap().and_utc();
        linked.transfer = Some(Box::new(carried));
        linked.sessions = vec![session_from(at, 3600, "playnite"), session_from(at + chrono::Duration::days(3), 60, "playnite")];
        sync(&paths, home, Launcher::Playnite, &[linked.clone(), own.clone()], &BTreeSet::new(), false).unwrap();
        let lib = Library::load_with(&paths, true).unwrap();
        let g = lib.get(&format!("sideload_{linked_app}")).unwrap();
        assert_eq!((g.launch_kind.as_deref(), g.status_id.as_str()), (Some(LAUNCH_KIND), "beaten"));
        assert!(g.favourite && g.hidden);
        let m = g.meta.as_ref().unwrap();
        assert_eq!((m.notes.as_deref(), m.playnite_id.as_str()), (Some("Inverted castle next"), linked_id));
        assert_eq!(m.extra.get(transfer::SETTLED_KEY), Some(&json!(true)));
        let key = format!("sideload_{linked_app}");
        assert_eq!(heronite_data::added::load(&paths).get(&key).map(String::as_str), Some("2021-06-01"));
        assert_eq!(first_played(&paths), "2024-03-01T20:00:00.000Z", "its first session");
        // Brought over before: Playnite's own status now has a match; the
        // user's data was copied then and stays as they left it.
        let g = lib.get(&format!("sideload_{own_app}")).unwrap();
        assert_eq!(g.status_id, format!("playnite_{REPLAYING}"));
        assert!(!g.favourite);
        assert_eq!(g.launch_kind.as_deref(), Some("executable"));

        // The user changes them here; later imports leave that be.
        heronite_data::config_games::set_hidden(&paths, &[(linked_app.clone(), "Okami".into(), false)]).unwrap();
        heronite_data::status::set_game_status(&paths, &own_app, "not-played", &Default::default()).unwrap();
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            f.games[&linked_app].notes = None;
            Ok(())
        })
        .unwrap();
        sync(&paths, home, Launcher::Playnite, &[linked, own], &BTreeSet::new(), false).unwrap();
        let lib = Library::load_with(&paths, true).unwrap();
        let g = lib.get(&format!("sideload_{linked_app}")).unwrap();
        assert!(!g.hidden && g.meta.as_ref().unwrap().notes.is_none());
        assert_eq!(lib.get(&format!("sideload_{own_app}")).unwrap().status_id, "not-played");
    }

    /// Playnite's status follows when the user kept the one it gave; one the
    /// user picked here stays.
    #[test]
    fn playnites_status_follows_unless_the_user_picked_one() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let mut a = copied("00000001-0000-0000-0000-000000000001", "A", program("/a.exe", "", None));
        let mut b = copied("00000002-0000-0000-0000-000000000002", "B", program("/b.exe", "", None));
        for g in [&mut a, &mut b] {
            g.transfer.as_mut().unwrap().start = None;
        }
        sync(&paths, home, Launcher::Playnite, &[a.clone(), b.clone()], &BTreeSet::new(), false).unwrap();
        heronite_data::status::set_game_status(&paths, "playnite_00000002-0000-0000-0000-000000000002", "abandoned", &Default::default())
            .unwrap();
        for g in [&mut a, &mut b] {
            g.transfer.as_mut().unwrap().status = Some(("3c0b5e1f-0000-0000-0000-000000000002".into(), "Completed".into()));
        }
        sync(&paths, home, Launcher::Playnite, &[a, b], &BTreeSet::new(), false).unwrap();
        let lib = Library::load(&paths).unwrap();
        let status =
            |id: u8| lib.get(&format!("sideload_playnite_00000{id:03}-0000-0000-0000-000000000{id:03}")).unwrap().status_id.clone();
        assert_eq!((status(1).as_str(), status(2).as_str()), ("completed", "abandoned"));
    }

    #[test]
    fn a_launchers_score_is_stars() {
        let stars: Vec<_> = [-5, 0, 1, 9, 10, 30, 50, 89, 90, 100, 250].into_iter().map(transfer::stars).collect();
        assert_eq!(stars, [None, None, Some(1), Some(1), Some(1), Some(2), Some(3), Some(4), Some(5), Some(5), Some(5)]);
    }

    /// A game whose last play or play time the launcher lost (Playnite's
    /// `LastActivity` or `Playtime` empty) still gets them from the sessions
    /// it recorded.
    #[test]
    fn the_play_time_comes_from_the_sessions_too() {
        use heronite_data::sessions::session_from;
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let at = |day: u32| chrono::NaiveDate::from_ymd_opt(2024, 3, day).unwrap().and_hms_opt(20, 0, 0).unwrap().and_utc();
        let sessions = vec![session_from(at(1), 3600, "playnite"), session_from(at(9), 5430, "playnite")];
        let lost = Game { last_played: None, sessions: sessions.clone(), ..game("1", "Celeste", 0) };
        assert_eq!(
            played_by_sessions(&lost),
            (151, Some(sessions[1].ended_at.clone()), Some(sessions[0].started_at.clone())),
            "an hour and an hour and a half (rounded)"
        );
        // The launcher's own when it is ahead.
        let ahead = Game { last_played: Some("2025-01-01T00:00:00.000Z".into()), ..game("1", "Celeste", 600) };
        let ahead = Game { sessions: sessions.clone(), ..ahead };
        assert_eq!(played_by_sessions(&ahead).0, 600);
        assert_eq!(played_by_sessions(&ahead).1.as_deref(), Some("2025-01-01T00:00:00.000Z"));

        sync(&paths, Path::new("/home/u"), Launcher::Playnite, &[lost], &BTreeSet::new(), false).unwrap();
        let times: TimestampFile = json_store::read(&paths.timestamps()).unwrap();
        let t = times.get("playnite_1").unwrap();
        assert_eq!(t.total_played.get(), 151.0);
        assert_eq!(t.last_played.as_deref(), Some(sessions[1].ended_at.as_str()));
        assert_eq!(t.first_played.as_deref(), Some(sessions[0].started_at.as_str()));
    }

    /// The launcher renames a game: its Collection title follows, unless the
    /// user named it here.
    #[test]
    fn the_title_follows_the_launchers_rename_unless_the_user_named_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        sync(&paths, home, Launcher::Lutris, &[game("1", "Celeste", 1), game("2", "Hades", 1)], &BTreeSet::new(), false).unwrap();
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            f.games.get_mut("lutris_2").unwrap().title = "Hades (mine)".into();
            Ok(())
        })
        .unwrap();
        let renamed = [game("1", "Celeste (2018)", 1), game("2", "Hades II", 1)];
        sync(&paths, home, Launcher::Lutris, &renamed, &BTreeSet::new(), false).unwrap();
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert_eq!(metas.games["lutris_1"].title, "Celeste (2018)");
        assert_eq!(metas.games["lutris_2"].title, "Hades (mine)");
        // Nothing more to follow: nothing written.
        let before = json_store::mtime(&paths.local_meta());
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(sync(&paths, home, Launcher::Lutris, &renamed, &BTreeSet::new(), false).unwrap(), Report::default());
        assert_eq!(json_store::mtime(&paths.local_meta()), before);
    }

    /// A Playnite game whose favourite, categories or actions could not be
    /// written is not marked settled: the next import writes them.
    #[test]
    fn a_game_is_settled_only_once_its_data_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = Path::new("/home/u");
        let id = "71581114-f5b5-44e2-b5c9-d2ff835b199e";
        let app = format!("playnite_{id}");
        let mut sotn = copied(id, "Castlevania", program("/g/sotn.exe", "", None));
        sotn.transfer.as_mut().unwrap().start = None;
        // The file of the favourites and categories cannot be written.
        std::fs::create_dir_all(paths.store_config()).unwrap();
        sync(&paths, home, Launcher::Playnite, std::slice::from_ref(&sotn), &BTreeSet::new(), false).unwrap();
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert!(!metas.games[&app].extra.contains_key(transfer::SETTLED_KEY));

        std::fs::remove_dir(paths.store_config()).unwrap();
        sync(&paths, home, Launcher::Playnite, &[sotn], &BTreeSet::new(), false).unwrap();
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert_eq!(metas.games[&app].extra.get(transfer::SETTLED_KEY), Some(&Value::Bool(true)));
        let lib = Library::load(&paths).unwrap();
        assert!(lib.get(&format!("sideload_{app}")).unwrap().favourite);
    }

    #[test]
    fn names_are_safe_for_file_names() {
        assert_eq!(app_name(Launcher::Faugus, "my game/1"), "faugus_my_game_1");
    }
}
