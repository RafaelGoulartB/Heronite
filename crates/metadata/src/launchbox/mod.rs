//! The LaunchBox Games Database (gamesdb.launchbox-app.com): every game of every platform LaunchBox
//! knows.

mod build;
mod fetch;
pub mod index;
pub mod map;
mod parse;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::Result;
use heronite_data::paths::DataPaths;
use parking_lot::Mutex;

pub use build::{build, BadArchive, Built};
use fetch::{drop_archive, fetch_archive, now_secs, Archive, Files, Stored};
use index::{Index, LbGame, NameHit};

use crate::http::Http;
use crate::picture_size::fetch_size;
use crate::platforms::{self, Database, LAUNCHBOX_PC};
use crate::rom_names::{match_key, shorter_keys, strip_extension};
use crate::sources::download::{is_cancelled, Cancelled, DownloadProgress, DownloadState};
use crate::sources::SourceGame;
use crate::types::{Lookup, MatchedBy};
use crate::util::score_title;

pub const SOURCE: &str = "launchbox";
/// The archive under [`Endpoints::launchbox`](crate::http::Endpoints).
pub const ARCHIVE: &str = "Metadata.zip";
const SEARCH_RESULTS: usize = 20;
const SEARCH_SCAN: usize = 300;
const MIN_LOOSE_KEY: usize = 5;
const SIZES_CAP: usize = 20_000;

struct Opened {
    stamp: (Option<SystemTime>, u64),
    index: Index,
}

/// The source's state: the index it has open, and the picture sizes read.
#[derive(Default)]
pub struct LaunchBox {
    open: Mutex<Option<Opened>>,
    sizes: Mutex<HashMap<String, Option<(u32, u32)>>>,
}

impl LaunchBox {
    pub fn new() -> Self {
        Self::default()
    }

    fn files(paths: &DataPaths) -> Files {
        Files::new(paths.source_cache_dir(SOURCE))
    }

    /// Where the index is (whether it exists or not).
    pub fn index_path(paths: &DataPaths) -> PathBuf {
        Self::files(paths).index()
    }

    /// Whether the database is downloaded, when, and how big its index is.
    pub fn state(&self, paths: &DataPaths) -> DownloadState {
        let mut state = Self::files(paths).download_state();
        if state.ready && !matches!(self.with_index(paths, |_| Ok(())), Some(Ok(()))) {
            state.ready = false;
            state.retry_at = Some(state.retry_at.unwrap_or(SystemTime::UNIX_EPOCH));
        }
        state
    }

    fn with_index<T>(&self, paths: &DataPaths, f: impl FnOnce(&Index) -> Result<T>) -> Option<Result<T>> {
        let path = Self::files(paths).index();
        let meta = std::fs::metadata(&path).ok()?;
        let stamp = (meta.modified().ok(), meta.len());
        let mut open = self.open.lock();
        if open.as_ref().is_none_or(|o| o.stamp != stamp) {
            *open = None;
            match Index::open(&path) {
                Ok(index) => *open = Some(Opened { stamp, index }),
                Err(e) => return Some(Err(e)),
            }
        }
        open.as_ref().map(|o| f(&o.index))
    }

    /// The game of the database `game` is, and how it was found.
    /// [`Lookup::Skipped`] without a database; [`Lookup::NotFound`] for an
    /// emulated game of a platform LaunchBox does not have.
    pub fn lookup(&self, paths: &DataPaths, game: &SourceGame) -> Lookup<(LbGame, MatchedBy)> {
        let found = self.with_index(paths, |index| {
            let Some((id, by)) = find(index, game)? else { return Ok(None) };
            Ok(index.game(id)?.map(|g| (g, by)))
        });
        answer(found, &game.title)
    }

    /// Its game `id` (a DatabaseID).
    pub fn by_id(&self, paths: &DataPaths, id: &str) -> Lookup<LbGame> {
        let Ok(id) = id.trim().parse::<i64>() else { return Lookup::NotFound };
        answer(self.with_index(paths, |index| index.game(id)), &id.to_string())
    }

    /// Only an already downloaded, readable legacy database needs the
    /// one-time rebuild on demand. Honor the source's normal failure backoff.
    pub fn physical_media_upgrade_due(&self, paths: &DataPaths, id: &str, platform_id: &str) -> bool {
        let Ok(id) = id.trim().parse() else { return false };
        let eligible = self.with_index(paths, |index| {
            Ok(!index.physical_media && index.game_platform(id)?.is_some_and(|p| !map::physical_kinds(&p, platform_id).is_empty()))
        });
        matches!(eligible, Some(Ok(true))) && Self::files(paths).download_state().retry_at.is_none_or(|at| SystemTime::now() >= at)
    }

    /// Ranked physical image files from the local index, by a saved match.
    pub fn physical_media_files(&self, paths: &DataPaths, id: &str, platform_id: &str, regions: &[String]) -> Vec<String> {
        let Ok(number) = id.trim().parse() else { return Vec::new() };
        let found = self.with_index(paths, |i| i.physical_images(number));
        answer(found, id).into_option().map_or_else(Vec::new, |(platform, images)| {
            map::physical_media(&images, &platform, platform_id, regions).into_iter().map(|i| i.file.clone()).collect()
        })
    }

    /// Games of any platform whose name is like `query`, best first: those named so, then those
    /// whose name starts so.
    pub fn search(&self, paths: &DataPaths, query: &str) -> Lookup<Vec<LbGame>> {
        let query = query.trim();
        if query.is_empty() {
            return Lookup::Found(Vec::new());
        }
        let found = self.with_index(paths, |index| {
            let mut ranked: Vec<(u8, i64)> = Vec::new();
            let mut add = |tier: u8, ids: Vec<i64>| {
                for id in ids {
                    if !ranked.iter().any(|(_, g)| *g == id) {
                        ranked.push((tier, id));
                    }
                }
            };
            let key = match_key(query);
            add(0, index.named(&key, SEARCH_SCAN)?);
            if let Some(id) = query.parse::<i64>().ok().filter(|_| query.bytes().all(|b| b.is_ascii_digit())) {
                add(1, index.game(id)?.map(|g| g.id).into_iter().collect());
            }
            add(2, index.starting(&key, SEARCH_SCAN)?);
            add(3, index.containing(&key, SEARCH_SCAN)?);
            let mut games: Vec<(u8, LbGame)> =
                ranked.into_iter().filter_map(|(tier, id)| Some((tier, index.game(id).ok().flatten()?))).collect();
            games.sort_by_key(|(tier, g)| (*tier, std::cmp::Reverse(score_title(query, &g.name)), std::cmp::Reverse(g.detail.votes), g.id));
            Ok(games.into_iter().take(SEARCH_RESULTS).map(|(_, g)| g).collect())
        });
        match found {
            None => Lookup::Skipped,
            Some(Ok(games)) => Lookup::Found(games),
            Some(Err(e)) => {
                log::warn!("LaunchBox search of {query} failed: {e:#}");
                Lookup::NotFound
            }
        }
    }

    /// The game a search by hand for `query` finds first ([`Self::search`]),
    /// on the platform of `game` when one of its games is there.
    pub fn search_for(&self, paths: &DataPaths, game: &SourceGame, query: &str) -> Option<LbGame> {
        let games = self.search(paths, query).into_option()?;
        let own = platform_names(game);
        let first = games.iter().position(|g| own.contains(&g.platform.as_str())).unwrap_or(0);
        games.into_iter().nth(first)
    }

    /// Downloads the archive (only when it changed since the index in use was built), builds a new
    /// index and swaps it in.
    pub fn download(&self, paths: &DataPaths, http: &Http, progress: &DownloadProgress) -> Result<()> {
        self.download_index(paths, http, progress, None)
    }

    /// Only a physical lookup requests a publication receipt. Set it at
    /// the actual swap, even if writing the separate state file then fails.
    pub(crate) fn download_index(
        &self,
        paths: &DataPaths,
        http: &Http,
        progress: &DownloadProgress,
        upgrade: Option<&mut bool>,
    ) -> Result<()> {
        let files = Self::files(paths);
        let physical = upgrade.is_some();
        let result = self.refresh(&files, http, progress, upgrade);
        if let Err(e) = &result {
            if physical && progress.cancelled() {
                return Err(Cancelled.into());
            }
            if !is_cancelled(e) {
                files.note_failure();
            }
        }
        result
    }

    fn refresh(&self, files: &Files, http: &Http, progress: &DownloadProgress, upgrade: Option<&mut bool>) -> Result<()> {
        let require_physical = upgrade.is_some();
        let current = files.stored().filter(|_| Index::open(&files.index()).is_ok_and(|i| !require_physical || i.physical_media));
        let url = format!("{}/{ARCHIVE}", http.endpoints.launchbox.trim_end_matches('/'));
        if require_physical && progress.cancelled() {
            return Err(Cancelled.into());
        }
        let (etag, last_modified) = match fetch_archive(files, http, &url, current.as_ref().and_then(|s| s.etag.as_deref()), progress)? {
            Archive::Unchanged => {
                if require_physical && current.is_none() {
                    anyhow::bail!("LaunchBox returned an unchanged archive during a physical artwork upgrade");
                }
                let stored = Stored { refreshed_at: now_secs(), failures: 0, failed_at: None, ..current.unwrap_or_default() };
                return files.store(&stored);
            }
            Archive::Whole { etag, last_modified } => (etag, last_modified),
        };
        if require_physical && progress.cancelled() {
            return Err(Cancelled.into());
        }
        let part = files.index_part();
        let built = build(&files.archive_part(), &part, progress).and_then(|built| {
            let games = Index::open(&part)?.game_count()?;
            anyhow::ensure!(games > 0, "the new LaunchBox index has no games");
            Ok(built)
        });
        let built = match built {
            Ok(built) => built,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                if e.is::<BadArchive>() {
                    drop_archive(files);
                }
                return Err(e);
            }
        };
        self.publish_index(files, progress, upgrade)?;
        files.store(&Stored { refreshed_at: now_secs(), etag, last_modified, games: built.games, ..Stored::default() })?;
        drop_archive(files);
        log::info!(
            "LaunchBox Games Database: {} games, {} names, {} files, {} pictures, {} records skipped",
            built.games,
            built.names,
            built.files,
            built.images,
            built.skipped
        );
        Ok(())
    }

    fn publish_index(&self, files: &Files, progress: &DownloadProgress, upgrade: Option<&mut bool>) -> Result<()> {
        let mut open = self.open.lock();
        // Last safe boundary. Once the atomic swap starts, finish publishing.
        if upgrade.is_some() && progress.cancelled() {
            let _ = std::fs::remove_file(files.index_part());
            return Err(Cancelled.into());
        }
        *open = None;
        // Windows can briefly refuse the rename during an antivirus scan.
        heronite_platform::fs::rename_replacing(&files.index_part(), &files.index())?;
        if let Some(installed) = upgrade {
            *installed = true;
        }
        Ok(())
    }

    /// The size of the picture `file` (under `images_base`), read from its
    /// first bytes ([`fetch_size`]: the server ignores `Range`, the rest of
    /// the answer is dropped) and remembered. `None` when it cannot be
    /// read: no answer (asked again next time), or not a picture.
    pub fn picture_size(&self, http: &Http, images_base: &str, file: &str) -> Option<(u32, u32)> {
        if let Some(known) = self.sizes.lock().get(file) {
            return *known;
        }
        let size = match fetch_size(http, &map::image_url(images_base, file)) {
            Ok(size) => size,
            Err(e) => {
                log::info!("LaunchBox picture {file} not read: {e:#}");
                return None;
            }
        };
        let mut sizes = self.sizes.lock();
        if sizes.len() >= SIZES_CAP {
            sizes.clear();
        }
        sizes.insert(file.to_owned(), size);
        size
    }

    /// Removes the index and whatever a download left: the source needs a
    /// download again.
    pub fn remove(&self, paths: &DataPaths) -> Result<()> {
        let mut open = self.open.lock();
        *open = None;
        Self::files(paths).remove_all()
    }
}

fn answer<T>(found: Option<Result<Option<T>>>, what: &str) -> Lookup<T> {
    match found {
        None => Lookup::Skipped,
        Some(Ok(Some(t))) => Lookup::Found(t),
        Some(Ok(None)) => Lookup::NotFound,
        Some(Err(e)) => {
            log::warn!("LaunchBox lookup of {what} failed: {e:#}");
            Lookup::NotFound
        }
    }
}

fn platform_names(game: &SourceGame) -> Vec<&'static str> {
    if !game.emulated {
        return LAUNCHBOX_PC.to_vec();
    }
    game.platform.as_deref().and_then(platforms::by_id).map(|p| p.names_in(Database::LaunchBox).to_vec()).unwrap_or_default()
}

fn choose(hits: &[NameHit], order: &[i64]) -> Option<(i64, bool)> {
    let rank = |h: &NameHit| (h.alt, order.iter().position(|p| *p == h.platform).unwrap_or(order.len()));
    let best = hits.iter().min_by_key(|h| (rank(h), h.game))?;
    let alone = !hits.iter().any(|h| h.game != best.game && h.alt == best.alt);
    Some((best.game, alone))
}

fn exact(index: &Index, platforms: &[i64], key: &str) -> Result<Option<(i64, MatchedBy)>> {
    let hits = index.by_key(platforms, key)?;
    Ok(choose(&hits, platforms).map(|(game, alone)| (game, if alone { MatchedBy::ExactTitle } else { MatchedBy::FuzzyTitle })))
}

fn find(index: &Index, game: &SourceGame) -> Result<Option<(i64, MatchedBy)>> {
    let platforms = index.platform_ids(&platform_names(game))?;
    if platforms.is_empty() {
        return Ok(None);
    }
    if !game.emulated {
        if let Some(steam) = game.steam_app_id.as_deref().and_then(|s| s.trim().parse::<i64>().ok()) {
            if let [only] = index.by_steam_id(&platforms, steam)?.as_slice() {
                return Ok(Some((*only, MatchedBy::SteamId)));
            }
        }
    }
    let rom = game.rom_file.as_deref().filter(|_| game.emulated).filter(|f| !f.trim().is_empty());
    let mut names: Vec<&str> = rom.into_iter().collect();
    names.push(&game.title);
    if let Some(file) = rom {
        if let Some(key) = index.file_key(&platforms, strip_extension(file))? {
            if let Some(found) = exact(index, &platforms, &key)? {
                return Ok(Some(found));
            }
        }
    }
    for name in &names {
        if let Some(found) = exact(index, &platforms, &match_key(name))? {
            return Ok(Some(found));
        }
    }
    for name in &names {
        let key = match_key(name);
        if key.chars().count() >= MIN_LOOSE_KEY {
            let hits = index.by_prefix(&platforms, &key)?;
            if let Some((game, _)) = choose(&hits, &platforms) {
                return Ok(Some((game, MatchedBy::FuzzyTitle)));
            }
        }
    }
    for name in &names {
        for key in shorter_keys(name).iter().filter(|k| k.chars().count() >= MIN_LOOSE_KEY) {
            if let Some((game, _)) = choose(&index.by_key(&platforms, key)?, &platforms) {
                return Ok(Some((game, MatchedBy::FuzzyTitle)));
            }
        }
    }
    Ok(None)
}
