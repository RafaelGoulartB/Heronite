//! What Playnite's games carry over, and its games brought over as this
//! app's own. Every Playnite game comes with what Playnite knew of it (its
//! details, status, favourite and hidden flags, categories, notes, extra
//! actions, the day it was added), whether it starts here or still asks
//! Playnite (or its store's link) to start it. A game whose play action this
//! app can run without Playnite ([`Transfer::start`]) is also brought over:
//! it starts here. A game is brought over once (when it first comes in, or
//! when an entry that still asked Playnite to start it can start here); from
//! then on how it starts is the user's.
//!
//! The entry ([`entry`], [`set_meta`]) is written with the other games of
//! the import; the rest of what the game carries goes to its own files
//! afterwards: the arguments of a game brought over ([`settle_starts`],
//! `GamesConfig`), once per game the user's data ([`settle`]: favourite and
//! hidden flags, categories, extra actions, the day it was added; never
//! again, so what the user changes here stays), and at every import its
//! details ([`seed`], `heronite_metadata`'s Playnite candidate, which never
//! undoes what the user edited). Its rating comes in like every Playnite
//! game's (`crate::collection`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use heronite_data::game_actions::Action;
use heronite_data::launchers::{brought_over, PREFIX_KEY, RUNS_FROM_KEY};
use heronite_data::models::{CompletionStatus, GameInfo, InstallInfo, LocalGameMeta, LocalGameRom};
use heronite_data::sideload::WORKING_DIR_KEY;
use heronite_data::status::{
    decide_status_merge, inferred_status_id, resolve_playnite_status_id, v2_2_playnite_status_id, StatusMergeDecision,
};
use heronite_data::DataPaths;
use heronite_metadata::providers::PlayniteGame;
use serde_json::Value;

use crate::Game;

/// `meta` key: the user's data a Playnite game carries ([`settle`]) was
/// copied. Copied once: a favourite, hidden flag, category, action or note
/// the user changes here stays so. A game brought over before this key
/// existed was settled then ([`needs_settle`]).
pub(crate) const SETTLED_KEY: &str = "heronitePlayniteSettled";

/// How a game brought over starts here.
#[derive(Debug, Clone, PartialEq)]
pub enum Start {
    /// A program and its arguments (Windows' syntax), from `working_dir`
    /// when that is not the program's folder.
    Program { path: String, args: String, working_dir: Option<String> },
    /// An emulator's program with its argument template (`{ImagePath}`,
    /// `{ImageName}`, `{ImageNameNoExt}`, `{ImageDir}` left for the launch,
    /// shlex syntax) and the game's ROMs, the first one played.
    Emulator { name: String, program: String, args: String, roms: Vec<Rom> },
}

impl Start {
    fn program(&self) -> &str {
        match self {
            Start::Program { path, .. } => path,
            Start::Emulator { program, .. } => program,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rom {
    pub name: Option<String>,
    pub path: String,
}

/// What a Playnite game carries over.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transfer {
    /// How it starts here without Playnite: only an installed game whose
    /// play action this app can run. `None`: it keeps asking Playnite (or
    /// its store's link) to start it ([`Game::command`]).
    pub start: Option<Start>,
    /// Its details, for the metadata.
    pub details: PlayniteGame,
    /// Playnite's library folder (its pictures are under `files`).
    pub library: PathBuf,
    pub favourite: bool,
    pub hidden: bool,
    /// Its completion status: Playnite's id and name.
    pub status: Option<(String, String)>,
    pub notes: Option<String>,
    /// `YYYY-MM-DD`.
    pub added: Option<String>,
    pub categories: Vec<String>,
    /// Its other actions.
    pub actions: Vec<Action>,
    /// Bytes, as Playnite measured them.
    pub install_size: Option<u64>,
    /// A game of Playnite's Steam plugin: its Steam app id (Playnite's
    /// `GameId`).
    pub steam_app_id: Option<String>,
}

/// The sideload entry of a Playnite game: its pictures and size, and for a
/// game brought over its program and folder.
pub(crate) fn entry(info: &mut GameInfo, game: &Game, transfer: &Transfer) {
    info.art_background = game.banner.clone();
    if let Some(bytes) = transfer.install_size {
        info.install.install_size = Some(heronite_epic::util::file_size(bytes as f64));
    }
    let Some(start) = &transfer.start else { return };
    let program = start.program();
    let parent = || Path::new(program).parent().map(|p| p.to_string_lossy().into_owned()).filter(|p| !p.is_empty());
    // A program's folder stands in for a game with none, so it stays
    // Playnite's (`launchers::managed_paths`); never a drive's root.
    let own_folder = || parent().filter(|p| Path::new(p).components().count() > 2);
    let folder = game.folder.clone().or_else(|| matches!(start, Start::Program { .. }).then(own_folder).flatten());
    info.install = InstallInfo {
        executable: Some(program.to_string()),
        platform: Some("Windows".into()),
        install_path: folder.clone(),
        is_dlc: Some(false),
        install_size: info.install.install_size.take(),
        ..Default::default()
    };
    info.is_linux_native = Some(false);
    info.folder_name = folder.or_else(parent);
    if let Start::Program { working_dir: Some(dir), .. } = start {
        info.rest.insert(WORKING_DIR_KEY.into(), Value::String(dir.clone()));
    }
}

/// Whether the user's data of the Playnite game whose entry is `meta` (none:
/// a new one) is still to copy ([`settle`]).
pub(crate) fn needs_settle(meta: Option<&LocalGameMeta>) -> bool {
    meta.is_none_or(|m| !m.extra.contains_key(SETTLED_KEY) && !brought_over(m))
}

/// The completion statuses an import sets Playnite's by.
#[derive(Debug, Clone, Default)]
pub(crate) struct Statuses {
    /// The list as it was before the import linked Playnite's statuses to it
    /// (`heronite_data::status::ensure_playnite_statuses`).
    pub before: Vec<CompletionStatus>,
    /// The list now.
    pub now: Vec<CompletionStatus>,
    /// Playnite's statuses `(id, name)` of the games imported.
    pub incoming: Vec<(String, String)>,
}

/// Sets on the Collection entry of the Playnite game `game` what it carries:
/// its Playnite id and status, its Steam app id and its notes (how it starts
/// here is [`set_start`]'s). `fresh`: a new entry. `settle`: its notes are
/// still to copy ([`needs_settle`], read before the entry changes).
pub(crate) fn set_meta(meta: &mut LocalGameMeta, game: &Game, transfer: &Transfer, statuses: &Statuses, fresh: bool, settle: bool) {
    meta.playnite_id = game.id.clone();
    if (fresh || settle) && meta.notes.as_deref().is_none_or(|n| n.trim().is_empty()) {
        meta.notes = transfer.notes.clone();
    }
    if meta.steam_app_id.as_deref().is_none_or(str::is_empty) {
        if let Some(id) = &transfer.steam_app_id {
            meta.steam_app_id = Some(id.clone());
        }
    }
    set_status(meta, game, transfer, statuses, fresh);
}

/// Sets how a game brought over starts here.
pub(crate) fn set_start(meta: &mut LocalGameMeta, start: &Start) {
    meta.launcher_args = None;
    meta.extra.remove(PREFIX_KEY);
    meta.extra.remove(RUNS_FROM_KEY);
    meta.emulator_id = None;
    meta.emulator_profile_id = None;
    match start {
        Start::Program { path, .. } => {
            meta.launch_kind = "executable".into();
            meta.remapped_executable = Some(path.clone());
            meta.roms = None;
            meta.emulator_name = None;
        }
        Start::Emulator { name, program, args, roms } => {
            meta.launch_kind = "emulator".into();
            meta.remapped_executable = Some(program.clone());
            meta.launcher_args = Some(args.clone());
            meta.roms =
                Some(roms.iter().map(|r| LocalGameRom { name: r.name.clone(), path: r.path.clone(), extra: Default::default() }).collect());
            meta.emulator_name = Some(name.clone());
        }
    }
}

/// Sets the game's status from Playnite's, never undoing the user's:
///
/// - a new entry takes Playnite's;
/// - an entry that never had Playnite's (an import before this one gave it
///   one by its play time) takes it unless the user picked another;
/// - else Playnite's moves in only when the user kept the one Playnite gave
///   (`heronite_data::status::decide_status_merge`); also when that one
///   had no match then and has one now: v2.2.0 linked none of Playnite's
///   statuses, and "not played" stood in for the ones it did not know (one
///   of Playnite's own, a translated name: `v2_2_playnite_status_id`). One
///   it knew that the user changed (to "not played" too) stays the user's.
fn set_status(meta: &mut LocalGameMeta, game: &Game, transfer: &Transfer, statuses: &Statuses, fresh: bool) {
    let Some((pid, _)) = &transfer.status else {
        if meta.completion_status_id.as_deref().is_none_or(str::is_empty) {
            meta.completion_status_id = Some(inferred_status_id(game.minutes as f64, &statuses.now));
        }
        return;
    };
    let resolve = |id: &str, list: &[CompletionStatus]| resolve_playnite_status_id(Some(id), &statuses.incoming, list);
    let theirs = resolve(pid, &statuses.now);
    let local = meta.completion_status_id.clone().filter(|s| !s.is_empty());
    let guessed = |s: &str| [0.0, 1.0].iter().any(|m| inferred_status_id(*m, &statuses.now) == s);
    let (take, record) = match meta.playnite_completion_status_id.clone().filter(|_| !fresh) {
        None => (fresh || local.as_deref().is_none_or(guessed), true),
        Some(last) => {
            let given = v2_2_playnite_status_id(Some(&last), &statuses.incoming, &statuses.before);
            let unmatched = local.as_deref() == Some(given.as_str()) && resolve(&last, &statuses.now) != given;
            match decide_status_merge(local.as_deref(), Some(&last), Some(pid), &theirs, &statuses.now).1 {
                _ if unmatched => (true, true),
                StatusMergeDecision::TakePlaynite => (true, true),
                StatusMergeDecision::Unchanged => (false, true),
                StatusMergeDecision::Conflict => (false, false),
            }
        }
    };
    if take {
        meta.completion_status_id = Some(theirs);
    }
    if record {
        meta.playnite_completion_status_id = Some(pid.clone());
    }
}

/// The game's key in the files keyed by `CollectionGame.key`.
fn key(app_name: &str) -> String {
    heronite_data::journal::collection_key("sideload", app_name)
}

/// Logs the parts of an import that failed.
struct Failures(Vec<String>);

impl Failures {
    fn note(&mut self, what: &str, r: Result<()>) {
        if let Err(e) = r {
            self.0.push(format!("{what}: {e:#}"));
        }
    }
}

impl Drop for Failures {
    fn drop(&mut self) {
        for f in &self.0 {
            log::warn!("Bringing Playnite's games over: {f}");
        }
    }
}

/// The arguments (`GamesConfig`) of the games about to be brought over.
/// `home` is the user's home folder.
pub(crate) fn settle_starts(paths: &DataPaths, home: &Path, games: &[(String, &Game, &Transfer)]) {
    let mut failed = Failures(Vec::new());
    let home = home.to_string_lossy();
    for (app, _, t) in games {
        if let Some(Start::Program { args, .. }) = &t.start {
            if !args.trim().is_empty() {
                let change = [("launcherArgs".to_string(), Value::String(args.trim().to_string()))];
                failed.note("arguments", heronite_data::game_config::set_game_settings(paths, app, &home, &change));
            }
        }
    }
}

/// Writes the user's data the games carry, for the ones whose was not
/// copied yet ([`needs_settle`]): the days they were added to Playnite,
/// favourite and hidden flags, categories and extra actions. Copied before
/// their entries are written (a Collection load in between would give them
/// today as the day they were added). What the user already has for a game
/// (actions) stays. A part that fails is logged; the others are still
/// written. Whether every part was written: else the games are not marked
/// settled ([`SETTLED_KEY`]), and the next import writes them again (each
/// part adds only what is missing).
pub(crate) fn settle(paths: &DataPaths, games: &[(String, &Game, &Transfer)]) -> bool {
    if games.is_empty() {
        return true;
    }
    let mut failed = Failures(Vec::new());
    let dates: Vec<(String, String)> = games.iter().filter_map(|(app, _, t)| Some((key(app), t.added.clone()?))).collect();
    failed.note("the days they were added", heronite_data::added::set(paths, &dates));

    let flag = |on: fn(&Transfer) -> bool| -> Vec<(String, String, bool)> {
        games.iter().filter(|(_, _, t)| on(t)).map(|(app, g, _)| (app.clone(), g.title.clone(), true)).collect()
    };
    failed.note("favourites", heronite_data::config_games::set_favourites(paths, &flag(|t| t.favourite)));
    failed.note("hidden games", heronite_data::config_games::set_hidden(paths, &flag(|t| t.hidden)));

    let mut categories: BTreeMap<String, Vec<(String, String, bool)>> = BTreeMap::new();
    for (app, _, t) in games {
        for name in &t.categories {
            categories.entry(name.clone()).or_default().push(("sideload".into(), app.clone(), true));
        }
    }
    let categories: Vec<_> = categories.into_iter().collect();
    failed.note("categories", heronite_data::categories::set_many_in_categories(paths, &categories));

    // Playnite asks which play action to start: so does Play here.
    let actions: Vec<(String, Vec<Action>, bool)> = games
        .iter()
        .filter(|(_, _, t)| !t.actions.is_empty())
        .map(|(app, _, t)| (key(app), t.actions.clone(), t.actions.iter().any(Action::plays)))
        .collect();
    failed.note("actions", heronite_data::game_actions::add_missing(paths, &actions));
    failed.0.is_empty()
}

/// Puts Playnite's details of `games` into their metadata records, at every
/// import: a record the user edited keeps their edits, one with nothing new
/// is not written (`MetadataService::seed_playnite_games`).
pub(crate) fn seed(paths: &DataPaths, games: &[(String, &Game, &Transfer)]) {
    if games.is_empty() {
        return;
    }
    let service = heronite_metadata::MetadataService::new(paths.clone());
    let details: Vec<_> = games.iter().map(|(app, _, t)| (app.as_str(), "sideload", &t.details, t.library.as_path())).collect();
    Failures(Vec::new()).note("details", service.seed_playnite_games(&details));
}

/// Playnite's 0–100 score as `1..=5` stars (`None` when it has none).
pub fn stars(score: i64) -> Option<u8> {
    (score > 0).then(|| ((score.clamp(1, 100) as f64 / 20.0).round() as u8).clamp(1, 5))
}

/// The ids of `actions`, each new among them.
pub fn with_ids(mut actions: Vec<Action>) -> Vec<Action> {
    let mut taken: Vec<Action> = Vec::new();
    for a in &mut actions {
        a.id = heronite_data::game_actions::new_id(&taken);
        taken.push(a.clone());
    }
    actions
}
