//! Game defaults' MangoHud in Steam games (Game defaults → MangoHud → Also in Steam games). Steam
//! starts its games with its own launch options, so each game gets, once, a line that runs MangoHud
//! with the settings file Heronite keeps for Steam games
//! ([`heronite_launch::mangohud::steam`]): starting hidden or shown, and the look, change in that
//! file, not in the games. Turned off, the line goes from the games Heronite put it in.
//!
//! A game with a MangoHud of its own (its settings, or a line typed in Steam) is left as it is, and
//! so is a line Heronite would change more than that in.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use heronite_data::steam_owned::SteamOwnedFile;
use heronite_data::steam_roots::{kind_of_root, SteamKind};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::steam::{is_non_game_steam_app, read_manifests, SteamLocator};
use heronite_launch::Probe;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{client, files, options, read_only_message, wrap, Access, Steam};

/// The variable the line sets: MangoHud reads that file instead of the user's.
const CONFIGFILE: &str = "MANGOHUD_CONFIGFILE";
const FLATPAK_LAYER: &str = "org.freedesktop.Platform.VulkanLayer.MangoHud";
const FLATPAK_GAMESCOPE: &str = "org.freedesktop.Platform.VulkanLayer.gamescope";

pub fn flatpak_needs_mangohud() -> &'static str {
    tr!("Steam's Flatpak runs its games in its own sandbox, which needs MangoHud's Flatpak extension first: flatpak install flathub org.freedesktop.Platform.VulkanLayer.MangoHud")
}

pub fn flatpak_needs_gamescope() -> &'static str {
    tr!("Steam's Flatpak runs its games in its own sandbox, which needs gamescope's Flatpak extension first: flatpak install flathub org.freedesktop.Platform.VulkanLayer.gamescope")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub app_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub on: bool,
    pub changed: usize,
    pub already: usize,
    /// Games left untouched because they already configure MangoHud themselves.
    pub own: Vec<String>,
    /// Games left untouched because their launch options cannot be round-tripped safely.
    pub skipped: Vec<String>,
    pub unknown: Vec<String>,
    pub failed: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Same,
    Line(String),
    Own,
    Skip,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    on: bool,
    file: String,
    done: Vec<String>,
    marked: Vec<String>,
}

fn record_path(paths: &DataPaths) -> PathBuf {
    paths.store_cache("steam_mangohud")
}

pub fn library_games(paths: &DataPaths, locator: &SteamLocator) -> Vec<Game> {
    let owned = SteamOwnedFile::read(paths);
    let found: Vec<(String, String)> = if owned.known() {
        owned.games.iter().chain(&owned.family).map(|g| (g.app_id.clone(), g.name.clone())).collect()
    } else {
        read_manifests(locator).into_iter().map(|m| (m.app_id, m.name)).collect()
    };
    let mut seen = HashSet::new();
    found
        .into_iter()
        .filter(|(id, name)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !is_non_game_steam_app(name, id))
        .filter(|(id, _)| seen.insert(id.clone()))
        .map(|(app_id, name)| Game { app_id, name })
        .collect()
}

pub fn edit(line: &str, on: bool, file: &str, wrap: &str, probe: &dyn Probe) -> Edit {
    let parsed = options::parse(line);
    if !parsed.editable {
        return Edit::Skip;
    }
    let mut settings = parsed.settings;
    let mut env = match settings.get("enviromentOptions") {
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    let key = |e: &Value| e.get("key").and_then(Value::as_str).unwrap_or_default().to_string();
    let value = |e: &Value| e.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
    // Ours, also where the file was before (another `XDG_CONFIG_HOME`): it moves to `file`.
    let name = heronite_launch::mangohud::steam::FILE_NAME;
    let ours = |e: &Value| key(e) == CONFIGFILE && value(e).rsplit(['/', '\\']).next() == Some(name);
    let marked = env.iter().any(ours);
    let here = env.iter().any(|e| ours(e) && value(e) == file);
    if (on && here) || (!on && !marked) {
        return Edit::Same;
    }
    let shown = settings.get("showMangohud") == Some(&Value::Bool(true));
    if on && !marked && (shown || env.iter().any(|e| key(e).starts_with("MANGOHUD"))) {
        return Edit::Own;
    }
    // Heronite writes the whole line again: one it would write otherwise holds something it
    // could lose or move. Without `%command%`, Steam puts the line after the game's command.
    // Our script may be named where it was before (a Flatpak Steam got Heronite's own copy): it moves
    // to `wrap`.
    let wrap_now = options::wrap_in(line);
    let as_run =
        if line.contains(options::COMMAND) || line.trim().is_empty() { line.to_string() } else { format!("{} {line}", options::COMMAND) };
    if words(&options::build_with(&settings, wrap_now.as_deref().unwrap_or(wrap), probe)) != words(&as_run) {
        return Edit::Skip;
    }
    if on && marked {
        // Only the file moved: what the game's own settings did with MangoHud stays.
        for e in env.iter_mut().filter(|e| ours(e)) {
            *e = json!({"key": CONFIGFILE, "value": file});
        }
    } else if on {
        env.push(json!({"key": CONFIGFILE, "value": file}));
        settings.insert(heronite_launch::fps_limit::KEY_MANGOHUD_HIDDEN.into(), Value::Bool(false));
        settings.insert("showMangohud".into(), Value::Bool(true));
    } else {
        env.retain(|e| !ours(e));
        settings.insert("showMangohud".into(), Value::Bool(false));
    }
    settings.insert("enviromentOptions".into(), Value::Array(env));
    Edit::Line(options::build_with(&settings, wrap, probe))
}

fn words(line: &str) -> Vec<&str> {
    line.split_whitespace().collect()
}

pub fn plan(
    games: &[Game],
    current: &HashMap<String, String>,
    on: bool,
    file: &str,
    wrap: &str,
    probe: &dyn Probe,
) -> Vec<(Game, Option<Edit>)> {
    games.iter().map(|g| (g.clone(), current.get(&g.app_id).map(|line| edit(line, on, file, wrap, probe)))).collect()
}

impl Steam {
    /// `None` when availability cannot be determined (e.g. host Flatpak from inside a sandbox, Snap, Windows).
    pub fn has_mangohud(&self, probe: &dyn Probe) -> Option<bool> {
        self.has_program(probe, "mangohud", FLATPAK_LAYER)
    }

    pub fn has_gamescope(&self, probe: &dyn Probe) -> Option<bool> {
        self.has_program(probe, "gamescope", FLATPAK_GAMESCOPE)
    }

    fn has_program(&self, probe: &dyn Probe, program: &str, layer: &str) -> Option<bool> {
        let sandboxed = heronite_platform::flatpak::active();
        match kind_of_root(&self.effective_root()) {
            SteamKind::Flatpak => {
                let runtimes = [self.locator.home.join(".local/share/flatpak/runtime"), PathBuf::from("/var/lib/flatpak/runtime")];
                if runtimes.iter().any(|r| r.join(layer).is_dir()) {
                    Some(true)
                } else if sandboxed {
                    // The host's Flatpak folders are hidden from Heronite's own sandbox.
                    None
                } else {
                    Some(false)
                }
            }
            SteamKind::Native if sandboxed => {
                let mut ask = std::process::Command::new("sh");
                ask.args(["-c", "command -v \"$0\"", program]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                heronite_platform::flatpak::host(ask).status().ok().map(|s| s.success())
            }
            SteamKind::Native => Some(probe.which(program).is_some()),
            SteamKind::Snap | SteamKind::Windows => None,
        }
    }

    /// Syncs Steam games' launch options with MangoHud defaults (`hidden: None` turns it off); blocking.
    pub fn sync_mangohud(&self, paths: &DataPaths, hidden: Option<bool>) -> Result<Option<(Access, Summary)>, String> {
        // One at a time: each one reads what the last one did.
        static SYNCING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one_at_a_time = SYNCING.lock().unwrap_or_else(|e| e.into_inner());
        let probe = heronite_launch::SystemProbe;
        if let Some(hidden) = hidden {
            let file = heronite_launch::mangohud::steam::path(&probe);
            heronite_launch::mangohud::steam::write(&probe, hidden)
                .map_err(|e| tr!("Could not write {path}: {error}", path = file.display(), error = e.to_string()))?;
        }
        let games = library_games(paths, &self.locator);
        self.sync_with(|| self.access(), paths, &games, hidden.is_some(), &probe)
    }

    fn sync_with(
        &self,
        access: impl FnOnce() -> Access,
        paths: &DataPaths,
        games: &[Game],
        on: bool,
        probe: &dyn Probe,
    ) -> Result<Option<(Access, Summary)>, String> {
        let file = heronite_launch::mangohud::steam::path(probe).to_string_lossy().into_owned();
        let record_file = record_path(paths);
        let mut record: Record = heronite_data::json_store::read(&record_file).unwrap_or_default();
        let before = record.clone();
        // Never turned on: nothing to take out, and nothing to note (every read of the library
        // comes here).
        if !on && before == Record::default() {
            return Ok(None);
        }
        if record.on != on || record.file != file {
            record = Record { on, file: file.clone(), done: Vec::new(), marked: record.marked };
        }
        let todo: Vec<Game> = if on {
            games.iter().filter(|g| !record.done.contains(&g.app_id)).cloned().collect()
        } else {
            let name = |id: &String| games.iter().find(|g| &g.app_id == id).map(|g| g.name.clone()).unwrap_or_else(|| id.clone());
            record.marked.iter().map(|id| Game { app_id: id.clone(), name: name(id) }).collect()
        };
        let save = |record: &Record| heronite_data::json_store::write(&record_file, record).map_err(|e| format!("{e:#}"));
        if todo.is_empty() {
            if record != before {
                save(&record)?;
            }
            if !on {
                let _ = std::fs::remove_file(&file);
            }
            return Ok(None);
        }
        if on && self.has_mangohud(probe) == Some(false) {
            return Err(if self.flatpak() {
                flatpak_needs_mangohud().to_string()
            } else {
                tr!("MangoHud is not installed where Steam runs, and Steam cannot start a game whose launch options run it while it is missing. Settings → MangoHud installs it.").to_string()
            });
        }
        let access = access();
        let (summary, set) = self.change(access, paths, &todo, on, &file, probe)?;
        // Seen: whatever the game had, unless Steam said nothing or did not take the change.
        let open: HashSet<&String> =
            todo.iter().filter(|g| summary.unknown.contains(&g.name) || summary.failed.contains(&g.name)).map(|g| &g.app_id).collect();
        for g in todo.iter().filter(|g| !open.contains(&g.app_id)) {
            let has_line = if on { set.contains(&g.app_id) } else { false };
            if on {
                record.done.push(g.app_id.clone());
            }
            record.marked.retain(|id| *id != g.app_id);
            if has_line {
                record.marked.push(g.app_id.clone());
            }
        }
        save(&record)?;
        if !on && record.marked.is_empty() {
            let _ = std::fs::remove_file(&file);
        }
        Ok(Some((access, summary)))
    }

    fn change(
        &self,
        access: Access,
        paths: &DataPaths,
        games: &[Game],
        on: bool,
        file: &str,
        probe: &dyn Probe,
    ) -> Result<(Summary, HashSet<String>), String> {
        let ids: Vec<&str> = games.iter().map(|g| g.app_id.as_str()).collect();
        let sandbox = self.sandbox();
        let wrap_path = wrap::path(paths, sandbox.as_deref());
        let wrap_text = wrap_path.to_string_lossy();
        // A line that runs the script needs it in place first.
        let ready = |lines: &[(String, String)]| -> Result<(), String> {
            if lines.iter().any(|(_, l)| l.contains(options::WRAP_NAME)) {
                wrap::install(paths, sandbox.as_deref())
                    .map_err(|e| tr!("Could not write {path}: {error}", path = wrap_path.display(), error = e))?;
            }
            Ok(())
        };
        let sum = |planned: &[(Game, Option<Edit>)]| {
            let mut s = Summary { on, ..Default::default() };
            let mut lines = Vec::new();
            let mut has = HashSet::new();
            for (g, e) in planned {
                match e {
                    None => s.unknown.push(g.name.clone()),
                    Some(Edit::Same) => {
                        s.already += 1;
                        if on {
                            has.insert(g.app_id.clone());
                        }
                    }
                    Some(Edit::Own) => s.own.push(g.name.clone()),
                    Some(Edit::Skip) => s.skipped.push(g.name.clone()),
                    Some(Edit::Line(l)) => {
                        s.changed += 1;
                        lines.push((g.app_id.clone(), l.clone()));
                        if on {
                            has.insert(g.app_id.clone());
                        }
                    }
                }
            }
            (s, lines, has)
        };
        match access {
            Access::ReadOnly => Err(read_only_message().to_string()),
            Access::Files => {
                // Planned on the text the write changes: nothing written meanwhile is lost.
                let mut out: Result<(Summary, HashSet<String>), String> = Ok(Default::default());
                files::change_launch_options(&self.effective_root(), &self.user()?, &ids, |now| {
                    let current = ids.iter().map(|id| id.to_string()).zip(now.iter().cloned()).collect();
                    let (summary, lines, has) = sum(&plan(games, &current, on, file, &wrap_text, probe));
                    match ready(&lines) {
                        Ok(()) => {
                            out = Ok((summary, has));
                            lines
                        }
                        Err(e) => {
                            out = Err(e);
                            Vec::new()
                        }
                    }
                })?;
                out
            }
            Access::Client => {
                let current = client::launch_options_of(&self.client, &ids)
                    .map_err(|e| tr!("Steam did not take the change: {error}", error = format!("{e:#}")))?;
                let (mut summary, lines, mut has) = sum(&plan(games, &current, on, file, &wrap_text, probe));
                ready(&lines)?;
                let sets: Vec<(String, String, String)> =
                    lines.iter().map(|(id, line)| (id.clone(), current.get(id).cloned().unwrap_or_default(), line.clone())).collect();
                let (done, error) = client::set_many_launch_options(&self.client, &sets);
                let done: HashSet<String> = done.into_iter().collect();
                let name = |id: &str| games.iter().find(|g| g.app_id == id).map(|g| g.name.clone()).unwrap_or_else(|| id.to_string());
                summary.changed = lines.iter().filter(|(id, _)| done.contains(id)).count();
                summary.failed = lines.iter().filter(|(id, _)| !done.contains(id)).map(|(id, _)| name(id)).collect();
                summary.error = error.map(|e| tr!("Steam did not take the change: {error}", error = e));
                has.retain(|id| !lines.iter().any(|(l, _)| l == id) || done.contains(id));
                Ok((summary, has))
            }
        }
    }
}

#[cfg(test)]
mod tests;
