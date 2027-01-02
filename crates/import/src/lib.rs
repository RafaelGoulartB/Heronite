//! Games of the other launchers brought into the Collection: Linux's
//! (Heroic, Lutris, Bottles, Faugus) and, on Windows, Heroic, GOG Galaxy and Playnite.
//! A Playnite backup can be imported on either platform.

pub mod bottles;
pub mod collection;
pub mod duplicates;
pub mod faugus;
pub mod galaxy;
pub mod heroic;
pub mod litedb;
pub mod lutris;
pub mod playnite;
pub mod transfer;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use heronite_data::launchers::Launcher;
use heronite_data::steam_roots::linux_candidates;
use heronite_data::DataPaths;

/// A launcher found on this machine and what its library holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub launcher: Launcher,
    pub location: PathBuf,
    pub flatpak: bool,
    /// Games another launcher starts.
    pub games: Vec<Game>,
    /// Only the selected account's games can be listed or imported.
    pub galaxy: Option<galaxy::Accounts>,
    /// Heroic only: what [`heroic`] copies.
    pub heroic: Option<heroic::Library>,
    /// The launcher holds its library open (Playnite while it runs): its
    /// games cannot be read now, and none are listed.
    pub in_use: bool,
}

impl Found {
    /// The games it has that `include` brings in (for Heroic, the ones added
    /// by hand and the installed store games).
    pub fn count(&self, include: Include) -> usize {
        self.games.iter().filter(|g| include.takes(g)).count() + self.heroic.as_ref().map_or(0, |h| h.count())
    }
}

/// Which games of a launcher come in besides its installed ones of no store
/// this app brings in itself: the user's picks for Playnite or Galaxy
/// ([`Launcher::brings_more`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Include {
    /// Its games that are not installed ([`Game::not_installed`]).
    pub not_installed: bool,
    /// Its games of Steam, Epic, GOG... ([`Game::store`]).
    pub store_games: bool,
}

impl Include {
    pub fn takes(self, game: &Game) -> bool {
        (self.not_installed || !game.not_installed) && (self.store_games || !game.store)
    }
}

/// One game from another launcher, subject to the user's [`Include`] choices.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Game {
    /// The launcher's id for it (Lutris' numeric id, the program's id in
    /// Bottles, Faugus' `gameid`, Playnite's game id).
    pub id: String,
    pub title: String,
    pub folder: Option<String>,
    pub windows: bool,
    pub minutes: u64,
    pub last_played: Option<String>,
    /// Portrait cover and wide banner, as files.
    pub cover: Option<String>,
    pub banner: Option<String>,
    /// The command line that asks the launcher to start it.
    pub command: String,
    /// Its Wine prefix (Windows games).
    pub prefix: Option<String>,
    /// Where the program that runs it is when that is not its folder (the
    /// emulator of a Playnite game): the session follows it there.
    pub runs_from: Option<String>,
    /// A Playnite game: what it carries, and how it starts here without
    /// Playnite when it can ([`transfer::Transfer::start`]; `command` then
    /// starts it only until it is brought over).
    pub transfer: Option<Box<transfer::Transfer>>,
    /// Galaxy's release key, user choices and cached game details.
    pub galaxy: Option<Box<galaxy::Details>>,
    /// A game of Lutris, Bottles or Faugus: how it starts here without its
    /// launcher, when it can.
    pub own: Option<Own>,
    /// The launcher lists it as not installed: it comes in as not installed,
    /// asking the launcher to start it.
    pub not_installed: bool,
    /// A game of a store this app brings in itself (Playnite's Steam, Epic,
    /// GOG... games): its store's app starts it, or the launcher.
    pub store: bool,
    /// The user's rating in the launcher, `1..=100`: copied once, when the
    /// game has none here.
    pub rating: Option<u8>,
    /// The play sessions the launcher recorded (Playnite's Game Activity
    /// add-on), copied as they come: one deleted here stays deleted.
    pub sessions: Vec<heronite_data::models::LocalGameSession>,
}

/// How a game of Lutris, Bottles or Faugus starts here, as its launcher
/// starts it: [`Game::windows`] runs `program` under Wine in
/// [`Game::prefix`] (always set then).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Own {
    pub program: String,
    pub args: String,
    /// The folder it starts in, when that is not the program's.
    pub working_dir: Option<String>,
    /// The Wine or Proton build the launcher runs it with, when it is on
    /// this PC; else this app's default one.
    pub wine: Option<Wine>,
    /// Its environment variables (the launcher's own for all games first).
    pub env: Vec<(String, String)>,
}

/// A Wine or Proton build (`wineVersion` of the game settings).
#[derive(Debug, Clone, PartialEq)]
pub struct Wine {
    /// `wine`, or Proton's `proton` script.
    pub bin: String,
    pub name: String,
    pub proton: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    pub added: usize,
    /// Entries whose details, install state, play time or rating changed.
    pub updated: usize,
}

/// The launchers on this machine (`home` is the user's home folder), in
/// [`Launcher::here`] order.
pub fn detect(home: &Path, data: &DataPaths) -> Vec<Found> {
    let mut out = Vec::new();
    let user = heronite_data::launchers::ImportPrefs::load(data).galaxy_user;
    for &launcher in Launcher::here() {
        match detect_one(launcher, home, data, user) {
            Ok(Some(f)) => out.push(f),
            Ok(None) => {}
            Err(e) => log::warn!("Reading {}'s library: {e:#}", launcher.name()),
        }
    }
    out
}

/// Read just the requested library. In particular, syncing another launcher
/// should never copy Galaxy's database or acquire a lock on Playnite's.
pub fn detect_one(launcher: Launcher, home: &Path, data: &DataPaths, galaxy_user: Option<i64>) -> Result<Option<Found>> {
    if !launcher.can_sync() || !Launcher::here().contains(&launcher) {
        return Ok(None);
    }
    match launcher {
        Launcher::Heroic => heroic::detect(home, data),
        Launcher::Lutris => lutris::detect(home),
        Launcher::Bottles => bottles::detect(home),
        Launcher::Faugus => faugus::detect(home),
        Launcher::Playnite => playnite::detect(),
        Launcher::Galaxy => galaxy::detect(galaxy_user),
    }
}

/// Brings `found`'s games that `include` takes into the Collection, but the
/// ones the user took out (`removed`: their app names).
pub fn sync(
    paths: &DataPaths,
    home: &Path,
    found: &Found,
    removed: &BTreeSet<String>,
    start_here: bool,
    include: Include,
) -> Result<Report> {
    anyhow::ensure!(!found.in_use, "{} holds its library open", found.launcher.name());
    anyhow::ensure!(found.galaxy.as_ref().is_none_or(|a| a.selected.is_some()), "Choose a GOG Galaxy account");
    match &found.heroic {
        Some(library) => heroic::sync(paths, library, removed),
        None => {
            let games: Vec<Game> = found.games.iter().filter(|g| include.takes(g)).cloned().collect();
            collection::sync(paths, home, found.launcher, &games, removed, start_here)
        }
    }
}

/// A YAML file as JSON values (Lutris and Bottles keep their settings so).
pub(crate) fn load_yaml(file: &Path) -> Result<serde_json::Value> {
    use anyhow::Context;
    let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let options = serde_saphyr::options! { duplicate_keys: serde_saphyr::DuplicateKeyPolicy::LastWins };
    serde_saphyr::from_str_with_options::<serde_json::Value>(&text, options).with_context(|| format!("{} is not YAML", file.display()))
}

/// A YAML scalar as text (`1`, `true` and words alike).
pub(crate) fn scalar(v: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A Proton build named `name` in Steam's folders of builds added by hand:
/// the `compatibilitytools.d` of every folder a Linux Steam can be in
/// ([`linux_candidates`]: native, Flatpak, Snap), the one in the user's data
/// folder first.
pub(crate) fn proton_named(home: &Path, name: &str) -> Option<Wine> {
    let name = name.trim();
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let data = xdg(home, "XDG_DATA_HOME", ".local/share");
    let mut roots = linux_candidates(home, Some(&data));
    let steam = data.join("Steam");
    // Stable: the other folders keep their order.
    roots.sort_by_key(|root| *root != steam);
    roots.into_iter().map(|root| root.join("compatibilitytools.d").join(name).join("proton")).find(|p| p.is_file()).map(|p| Wine {
        bin: p.to_string_lossy().into_owned(),
        name: name.to_string(),
        proton: true,
    })
}

/// The `KEY=value` words a command line starts with (shell words): its
/// environment variables.
pub(crate) fn env_words(line: &str) -> Vec<(String, String)> {
    let words = shlex::split(line).unwrap_or_else(|| line.split_whitespace().map(str::to_owned).collect());
    let mut out: Vec<(String, String)> = Vec::new();
    for w in words.iter().skip_while(|w| *w == "env") {
        let Some((k, v)) = w.split_once('=') else { break };
        let name =
            !k.is_empty() && !k.starts_with(|c: char| c.is_ascii_digit()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !name {
            break;
        }
        out.retain(|(key, _)| key != k);
        out.push((k.to_string(), v.to_string()));
    }
    out
}

/// An XDG base folder of `home`: the variable when `home` is this user's
/// home, else `home/default`.
pub(crate) fn xdg(home: &Path, var: &str, default: &str) -> PathBuf {
    let own = std::env::var_os("HOME").is_some_and(|h| Path::new(&h) == home);
    let var = if heronite_platform::flatpak::active() { format!("HOST_{var}") } else { var.to_string() };
    std::env::var_os(var).filter(|_| own).map(PathBuf::from).unwrap_or_else(|| home.join(default))
}

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_import;
#[cfg(test)]
#[path = "../tests/epic_playnite_copies.rs"]
mod epic_playnite_copies;
#[cfg(test)]
#[path = "../tests/playnite_migration.rs"]
mod playnite_migration;

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::steam_roots::{flatpak_steam_data_root, flatpak_steam_root, snap_steam_root};

    fn build(root: &Path, name: &str) -> PathBuf {
        let proton = root.join("compatibilitytools.d").join(name).join("proton");
        std::fs::create_dir_all(proton.parent().unwrap()).unwrap();
        std::fs::write(&proton, "").unwrap();
        proton
    }

    fn found(home: &Path, name: &str) -> Option<PathBuf> {
        proton_named(home, name).map(|wine| PathBuf::from(wine.bin))
    }

    #[test]
    fn a_proton_build_is_found_in_every_steam_folder() {
        let folders: [fn(&Path) -> PathBuf; 6] = [
            |home| home.join(".local/share/Steam"),
            |home| home.join(".steam/root"),
            |home| home.join(".steam/debian-installation"),
            flatpak_steam_root,
            flatpak_steam_data_root,
            snap_steam_root,
        ];
        for folder in folders {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let proton = build(&folder(home), "GE-Proton9-1");
            let wine = proton_named(home, " GE-Proton9-1 ").unwrap_or_else(|| panic!("no build in {}", proton.display()));
            assert_eq!((Path::new(&wine.bin), wine.name.as_str(), wine.proton), (proton.as_path(), "GE-Proton9-1", true));
            assert_eq!(found(home, "GE-Proton8-1"), None);
        }
    }
}
