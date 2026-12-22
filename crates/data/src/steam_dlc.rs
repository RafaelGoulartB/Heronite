//! The DLC the Steam account owns, by game, as the client last showed them (`store_cache/steam_dlc.json`).

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::models::Extra;
use crate::paths::DataPaths;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamDlcFile {
    /// By the game's app id. A game read and found without DLC has an empty list.
    #[serde(default)]
    pub games: BTreeMap<String, Vec<SteamDlc>>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamDlc {
    pub app_id: String,
    pub name: String,
    /// Its own files are on the disk.
    #[serde(default)]
    pub installed: bool,
    /// Ticked in Steam's Properties → DLC.
    #[serde(default)]
    pub enabled: bool,
    /// Size of its own files; 0 for one that comes in the game's.
    #[serde(default)]
    pub size_bytes: u64,
    /// When the account got it, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<i64>,
    /// File name of its store picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
}

impl SteamDlc {
    /// Whether an installed game has it. One with no files of its own is there once it is ticked.
    pub fn in_game(&self) -> bool {
        self.installed || (self.enabled && self.size_bytes == 0)
    }

    pub fn header_url(&self) -> Option<String> {
        let file = self.header.as_deref()?;
        Some(format!("https://shared.steamstatic.com/store_item_assets/steam/apps/{}/{file}", self.app_id))
    }

    /// The name without the game's in front ("Tomb Raider: Agility" → "Agility"). `title` may say more than Steam's
    /// name does ("Tomb Raider Game of the Year").
    pub fn short_name(&self, title: &str) -> &str {
        let title = words(title);
        let game_s = |start: &str| {
            let start = words(start);
            !start.is_empty() && title.starts_with(&start)
        };
        // The last one that fits: the game's name may have a ":" of its own.
        let cut = [": ", " - ", " – ", " — "]
            .into_iter()
            .flat_map(|sep| self.name.match_indices(sep))
            .filter(|(at, _)| game_s(&self.name[..*at]))
            .map(|(at, sep)| at + sep.len())
            .max();
        cut.map(|at| self.name[at..].trim()).filter(|rest| !rest.is_empty()).unwrap_or(&self.name)
    }
}

/// The words of a title, without case, punctuation nor signs like ™.
fn words(title: &str) -> Vec<String> {
    title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

impl SteamDlcFile {
    pub fn read(paths: &DataPaths) -> Self {
        json_store::read(&paths.steam_dlc()).unwrap_or_else(|e| {
            log::warn!("{}: {e:#}", paths.steam_dlc().display());
            Self::default()
        })
    }
}

/// Keeps what the client answered for `games`; the others stay as they were. Whether anything changed.
pub fn save(paths: &DataPaths, games: BTreeMap<String, Vec<SteamDlc>>) -> anyhow::Result<bool> {
    let known = SteamDlcFile::read(paths).games;
    if games.iter().all(|(id, dlc)| known.get(id) == Some(dlc)) {
        return Ok(false);
    }
    json_store::update::<SteamDlcFile, _>(&paths.steam_dlc(), |f| {
        f.games.extend(games);
        Ok(())
    })?;
    Ok(true)
}

/// Forgets every DLC, as if the client was never read.
pub fn forget(paths: &DataPaths) -> anyhow::Result<()> {
    if !paths.steam_dlc().exists() {
        return Ok(());
    }
    json_store::update::<SteamDlcFile, _>(&paths.steam_dlc(), |f| {
        f.games.clear();
        Ok(())
    })
}

/// Corrects `dlc` with the ids the game's `appmanifest` lists: Steam may have added or removed some since the client was read.
pub fn match_installed(dlc: &mut [SteamDlc], on_disk: &HashSet<String>) {
    for d in dlc.iter_mut().filter(|d| d.size_bytes > 0) {
        d.installed = on_disk.contains(&d.app_id);
    }
}

/// What the game `title` has first, then the newest, then by the name shown.
pub fn sort(dlc: &mut [SteamDlc], title: &str, game_installed: bool) {
    dlc.sort_by_cached_key(|d| {
        let there = game_installed && d.in_game();
        (!there, std::cmp::Reverse(d.added_at), d.short_name(title).to_lowercase())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dlc(id: &str, name: &str) -> SteamDlc {
        SteamDlc { app_id: id.into(), name: name.into(), ..Default::default() }
    }

    #[test]
    fn a_read_of_some_games_keeps_the_others_and_writes_only_changes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let one = |id: &str, list: Vec<SteamDlc>| BTreeMap::from([(id.to_string(), list)]);
        assert!(save(&paths, one("10", vec![dlc("11", "A")])).unwrap());
        assert!(save(&paths, one("20", Vec::new())).unwrap(), "a game without DLC is remembered as read");
        assert!(!save(&paths, one("10", vec![dlc("11", "A")])).unwrap());
        let games = SteamDlcFile::read(&paths).games;
        assert_eq!(games.keys().collect::<Vec<_>>(), ["10", "20"]);
        forget(&paths).unwrap();
        assert!(SteamDlcFile::read(&paths).games.is_empty());
    }

    #[test]
    fn the_game_s_name_leaves_its_dlc_s() {
        let short = |name: &str, game: &str| dlc("1", name).short_name(game).to_string();
        assert_eq!(short("Tomb Raider: Agility", "Tomb Raider"), "Agility");
        assert_eq!(short("Tomb Raider: Agility", "Tomb Raider Game of the Year"), "Agility");
        assert_eq!(short("Tomb Raider: Hitman Gun - Silverballer", "Tomb Raider"), "Hitman Gun - Silverballer");
        assert_eq!(short("RetroArch - TIC-80", "RetroArch"), "TIC-80");
        assert_eq!(short("Battlefield™ 6: Phantom Edition", "Battlefield 6"), "Phantom Edition");
        assert_eq!(short("The Witcher 3: Wild Hunt - Blood and Wine", "The Witcher 3: Wild Hunt"), "Blood and Wine");
        assert_eq!(short("Tomb Raider Season Pass", "Tomb Raider"), "Tomb Raider Season Pass");
        assert_eq!(short("Tomb Raiders: Skin", "Tomb Raider"), "Tomb Raiders: Skin");
        assert_eq!(short("Survival Pack: Bow", "Tomb Raider"), "Survival Pack: Bow");
        assert_eq!(short("DLC: One", ""), "DLC: One");
    }

    #[test]
    fn the_manifest_says_what_is_on_disk() {
        let mut list = vec![
            SteamDlc { size_bytes: 5, installed: true, ..dlc("1", "Gone") },
            SteamDlc { size_bytes: 5, ..dlc("2", "Added") },
            SteamDlc { enabled: true, ..dlc("3", "In the game's files") },
        ];
        match_installed(&mut list, &HashSet::from(["2".to_string()]));
        assert_eq!(list.iter().map(SteamDlc::in_game).collect::<Vec<_>>(), [false, true, true]);
        sort(&mut list, "Game", true);
        assert_eq!(list.iter().map(|d| d.app_id.as_str()).collect::<Vec<_>>(), ["2", "3", "1"]);
    }
}
