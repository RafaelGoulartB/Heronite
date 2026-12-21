//! MangoHud in every Steam game at once (Settings → MangoHud). Steam starts its games itself, so
//! only their launch options reach them: each game's line gets MangoHud turned on or off as its
//! settings in Heronite would write it, and a line Heronite would change more than that is left
//! alone.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use heronite_data::steam_owned::SteamOwnedFile;
use heronite_data::steam_roots::{kind_of_root, SteamKind};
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
    /// Games Steam did not take the change for (names): changed in Steam meanwhile, or Steam
    /// stopped answering ([`Summary::error`]).
    pub failed: Vec<String>,
    /// What stopped the change part of the way.
    pub error: Option<String>,
}

/// MangoHud's Vulkan layer for Flatpak apps, which gives Steam's Flatpak the `mangohud` command.
const FLATPAK_LAYER: &str = "org.freedesktop.Platform.VulkanLayer.MangoHud";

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

/// The games of the Steam library as Heronite last read it (owned and shared; the client lists
/// only games). Until it is read, the installed apps that are not Proton, runtimes or other tools.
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
    /// Whether MangoHud is there for the games this Steam starts, which may not be where Heronite
    /// runs (either can be a Flatpak); `None` when Heronite cannot tell.
    pub fn has_mangohud(&self, probe: &dyn Probe) -> Option<bool> {
        let sandboxed = heronite_platform::flatpak::active();
        match kind_of_root(&self.effective_root()) {
            SteamKind::Flatpak => {
                let runtimes = [self.locator.home.join(".local/share/flatpak/runtime"), PathBuf::from("/var/lib/flatpak/runtime")];
                if runtimes.iter().any(|r| r.join(FLATPAK_LAYER).is_dir()) {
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
                ask.args(["-c", "command -v mangohud"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                heronite_platform::flatpak::host(ask).status().ok().map(|s| s.success())
            }
            SteamKind::Native => Some(probe.which("mangohud").is_some()),
            SteamKind::Snap | SteamKind::Windows => None,
        }
    }

    /// Whether this Steam is the Flatpak.
    pub fn is_flatpak(&self) -> bool {
        self.flatpak()
    }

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
        let wrap_path = wrap::path(paths);
        let wrap_text = wrap_path.to_string_lossy();
        // A line that runs the script needs it in place first.
        let ready = |lines: &[(String, String)]| -> Result<(), String> {
            if lines.iter().any(|(_, l)| l.contains(options::WRAP_NAME)) {
                wrap::install(paths).map_err(|e| tr!("Could not write {path}: {error}", path = wrap_path.display(), error = e))?;
            }
            Ok(())
        };
        match access {
            Access::ReadOnly => Err(read_only_message().to_string()),
            Access::Files => {
                // Planned on the text the write changes: nothing written meanwhile is lost.
                let mut out: Result<Summary, String> = Ok(Summary::default());
                files::change_launch_options(&self.effective_root(), &self.user()?, &ids, |now| {
                    let current = ids.iter().map(|id| id.to_string()).zip(now.iter().cloned()).collect();
                    let (lines, summary) = plan(games, &current, want, &wrap_text, probe);
                    match ready(&lines) {
                        Ok(()) => {
                            out = Ok(summary);
                            lines
                        }
                        Err(e) => {
                            out = Err(e);
                            Vec::new()
                        }
                    }
                })?;
                out.map(|summary| (access, summary))
            }
            Access::Client => {
                let current = client::launch_options_of(&self.client, &ids)
                    .map_err(|e| tr!("Steam did not take the change: {error}", error = format!("{e:#}")))?;
                let (lines, mut summary) = plan(games, &current, want, &wrap_text, probe);
                ready(&lines)?;
                let sets: Vec<(String, String, String)> =
                    lines.iter().map(|(id, line)| (id.clone(), current.get(id).cloned().unwrap_or_default(), line.clone())).collect();
                let (done, error) = client::set_many_launch_options(&self.client, &sets);
                let done: HashSet<String> = done.into_iter().collect();
                let name = |id: &str| games.iter().find(|g| g.app_id == id).map(|g| g.name.clone()).unwrap_or_else(|| id.to_string());
                summary.changed = lines.iter().filter(|(id, _)| done.contains(id)).count();
                summary.failed = lines.iter().filter(|(id, _)| !done.contains(id)).map(|(id, _)| name(id)).collect();
                summary.error = error.map(|e| tr!("Steam did not take the change: {error}", error = e));
                Ok((access, summary))
            }
        }
    }
}

#[cfg(test)]
mod tests;
