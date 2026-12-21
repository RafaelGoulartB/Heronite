//! MangoHud in every Steam game at once (Settings → MangoHud). Steam starts its games itself, so
//! only their launch options reach them: each game's line gets MangoHud turned on or off as its
//! settings in Heronite would write it, and a line Heronite would change more than that is left
//! alone.

use std::collections::{HashMap, HashSet};

use heronite_data::steam_owned::SteamOwnedFile;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::fps_limit::KEY_MANGOHUD_HIDDEN;
use heronite_launch::steam::{is_non_game_steam_app, read_manifests, SteamLocator};
use heronite_launch::Probe;
use serde_json::Value;

use crate::{client, files, options, read_only_message, wrap, Access, Steam};

/// A Steam game whose launch options are changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub app_id: String,
    pub name: String,
}

/// What the games get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    /// MangoHud on (or off).
    pub on: bool,
    /// Turned on, the HUD starts hidden (its key shows it).
    pub hidden: bool,
}

/// What a change did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// Games whose launch options changed.
    pub changed: usize,
    /// Games that already had it so.
    pub already: usize,
    /// Games left alone: their launch options use shell syntax, or hold more than Heronite would
    /// keep as it is (names).
    pub skipped: Vec<String>,
    /// Games Steam said nothing about (names).
    pub unknown: Vec<String>,
}

/// What turning MangoHud on or off does to one game's launch options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// They already have it so.
    Same,
    /// The new line.
    Line(String),
    /// Left alone (shell syntax, or more would change than MangoHud).
    Skip,
}

/// The Steam games of the library Heronite read (owned and shared) and the installed ones, without
/// Proton, runtimes and other tools.
pub fn library_games(paths: &DataPaths, locator: &SteamLocator) -> Vec<Game> {
    let owned = SteamOwnedFile::read(paths);
    let listed = owned.games.iter().chain(&owned.family).map(|g| (g.app_id.clone(), g.name.clone()));
    let installed = read_manifests(locator).into_iter().map(|m| (m.app_id, m.name));
    let mut seen = HashSet::new();
    listed
        .chain(installed)
        .filter(|(id, name)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !is_non_game_steam_app(name, id))
        .filter(|(id, _)| seen.insert(id.clone()))
        .map(|(app_id, name)| Game { app_id, name })
        .collect()
}

/// Turns MangoHud on or off in `line`. `wrap` is the path of [`crate::wrap`]'s script.
pub fn edit(line: &str, want: Want, wrap: &str, probe: &dyn Probe) -> Edit {
    let parsed = options::parse(line);
    if !parsed.editable {
        return Edit::Skip;
    }
    let mut settings = parsed.settings;
    if (settings.get("showMangohud") == Some(&Value::Bool(true))) == want.on {
        return Edit::Same;
    }
    // Heronite writes the whole line again: one it would write otherwise holds something it
    // could lose or move. Without `%command%`, Steam puts the line after the game's command.
    let as_run =
        if line.contains(options::COMMAND) || line.trim().is_empty() { line.to_string() } else { format!("{} {line}", options::COMMAND) };
    if words(&options::build_with(&settings, wrap, probe)) != words(&as_run) {
        return Edit::Skip;
    }
    settings.insert("showMangohud".into(), Value::Bool(want.on));
    if want.on {
        settings.insert(KEY_MANGOHUD_HIDDEN.into(), Value::Bool(want.hidden));
    }
    Edit::Line(options::build_with(&settings, wrap, probe))
}

fn words(line: &str) -> Vec<&str> {
    line.split_whitespace().collect()
}

/// The new lines (app id, line) for the games whose launch options Steam gave (`current`, by app id).
pub fn plan(
    games: &[Game],
    current: &HashMap<String, String>,
    want: Want,
    wrap: &str,
    probe: &dyn Probe,
) -> (Vec<(String, String)>, Summary) {
    let mut lines = Vec::new();
    let mut summary = Summary::default();
    for g in games {
        let Some(line) = current.get(&g.app_id) else {
            summary.unknown.push(g.name.clone());
            continue;
        };
        match edit(line, want, wrap, probe) {
            Edit::Same => summary.already += 1,
            Edit::Skip => summary.skipped.push(g.name.clone()),
            Edit::Line(new) => {
                summary.changed += 1;
                lines.push((g.app_id.clone(), new));
            }
        }
    }
    (lines, summary)
}

impl Steam {
    /// Turns MangoHud on or off in the launch options of `games`; the access used. Blocking (the
    /// client may take seconds for each few games).
    pub fn set_mangohud(&self, paths: &DataPaths, games: &[Game], want: Want) -> Result<(Access, Summary), String> {
        self.set_mangohud_with(self.access(), paths, games, want, &heronite_launch::SystemProbe)
    }

    fn set_mangohud_with(
        &self,
        access: Access,
        paths: &DataPaths,
        games: &[Game],
        want: Want,
        probe: &dyn Probe,
    ) -> Result<(Access, Summary), String> {
        let ids: Vec<&str> = games.iter().map(|g| g.app_id.as_str()).collect();
        let current: HashMap<String, String> = match access {
            Access::ReadOnly => return Err(read_only_message().to_string()),
            Access::Client => client::launch_options_of(&self.client, &ids)
                .map_err(|e| tr!("Steam did not take the change: {error}", error = format!("{e:#}")))?,
            Access::Files => {
                let lines = files::read_many_launch_options(&self.effective_root(), &self.user()?, &ids)?;
                ids.iter().map(|id| id.to_string()).zip(lines).collect()
            }
        };
        let wrap_path = wrap::path(paths);
        let (lines, summary) = plan(games, &current, want, &wrap_path.to_string_lossy(), probe);
        if lines.iter().any(|(_, l)| l.contains(options::WRAP_NAME)) {
            wrap::install(paths).map_err(|e| tr!("Could not write {path}: {error}", path = wrap_path.display(), error = e))?;
        }
        if !lines.is_empty() {
            match access {
                Access::Client => client::set_many_launch_options(&self.client, &lines)
                    .map_err(|e| tr!("Steam did not take the change: {error}", error = format!("{e:#}")))?,
                _ => files::write_many_launch_options(&self.effective_root(), &self.user()?, &lines)?,
            }
        }
        Ok((access, summary))
    }
}

#[cfg(test)]
mod tests;
