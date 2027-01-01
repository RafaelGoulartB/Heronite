//! The library cached by GOG Galaxy 2 on Windows. This is independent of
//! signing into the GOG store and recognizing its installs in the registry.

mod database;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use heronite_data::launchers::{galaxy_fixture, Launcher};
use heronite_data::models::GameInfo;
use heronite_data::{categories, config_games, DataPaths};
use serde_json::{json, Value};

use crate::{Found, Game};

const DATABASE: &str = "galaxy-2.0.db";

#[derive(Debug, Clone, PartialEq)]
pub struct Accounts {
    pub available: Vec<i64>,
    /// Never guess between users or silently switch when an account disappears.
    pub selected: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub(crate) release: String,
    hidden: bool,
    tags: Vec<String>,
    acquired: Option<String>,
    description: Option<String>,
    developer: Option<String>,
    genres: Vec<String>,
    release_date: Option<String>,
}

impl Details {
    pub(crate) fn apply(&self, info: &mut GameInfo, game: &Game) {
        info.description = self.description.clone();
        info.developer = self.developer.clone();
        info.acquired = self.acquired.clone();
        info.art_background = game.banner.clone();
        if !self.genres.is_empty() || self.release_date.is_some() {
            info.extra = Some(json!({"genres": self.genres, "releaseDate": self.release_date}));
        }
    }
}

/// Like a rating, Galaxy's hidden flag and tags are initial choices. A tag
/// removed here or a game unhidden here stays that way on the next sync.
pub(crate) fn settle(paths: &DataPaths, games: &[(GameInfo, &Game)], known: &HashSet<String>) -> Result<()> {
    let mut hidden = Vec::new();
    let mut tags = BTreeMap::<_, Vec<_>>::new();
    for (info, game) in games.iter().filter(|(info, _)| !known.contains(&info.app_name)) {
        let Some(details) = &game.galaxy else { continue };
        if details.hidden {
            hidden.push((info.app_name.clone(), game.title.clone(), true));
        }
        for tag in &details.tags {
            tags.entry(tag.clone()).or_default().push((info.runner.clone(), info.app_name.clone(), true));
        }
    }
    config_games::set_hidden(paths, &hidden)?;
    categories::set_many_in_categories(paths, &tags.into_iter().collect::<Vec<_>>())
}

pub(super) fn detect(user: Option<i64>) -> Result<Option<Found>> {
    let root = galaxy_fixture().or_else(|| {
        cfg!(windows).then(|| {
            let data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
            data.join("GOG.com").join("Galaxy")
        })
    });
    let Some(root) = root else { return Ok(None) };
    read(&root, user)
}

fn local(path: &Path) -> bool {
    // ProgramData is shared. Never follow a network path supplied by the cache.
    let s = path.to_string_lossy();
    path.is_absolute() && !s.starts_with(r"\\") && !s.starts_with("//")
}

fn storage(root: &Path) -> PathBuf {
    let configured = fs::read_to_string(root.join("config.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok())
        .and_then(|v| v.get("storagePath")?.as_str().map(PathBuf::from));
    configured.filter(|p| local(p) && p.join(DATABASE).is_file()).unwrap_or_else(|| root.join("storage"))
}

fn read(root: &Path, user: Option<i64>) -> Result<Option<Found>> {
    let location = storage(root);
    let path = location.join(DATABASE);
    if !path.try_exists()? {
        return Ok(None);
    }
    let snapshot = database::snapshot(&path).with_context(|| format!("reading {}", path.display()))?;
    let db = snapshot.open()?;
    let accounts = database::accounts(&db, user)?;
    let games = match accounts.selected {
        Some(user) => database::games(&db, user, root)?,
        None => Vec::new(),
    };
    Ok(Some(Found { launcher: Launcher::Galaxy, location, flatpak: false, games, galaxy: Some(accounts), heroic: None, in_use: false }))
}
