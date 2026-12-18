//! Store (Heroic `GameInfo`) and Playnite providers: ports of `fetchStoreMetadata` /
//! `metadataFromPlayniteGame` / `fetchPlayniteMetadata`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, GameInfo, LocalMetaFile};
use heronite_data::paths::DataPaths;
use heronite_data::reviews::{IntegrationRating, PLAYNITE_CRITIC_SCORE};
use heronite_data::text::platform_names;
use parking_lot::Mutex;
use serde_json::Value;

use crate::util::{blank_metadata, clip, clip_lines, html_to_text, re, strip_html, unique_names, unique_names12};

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}

/// `fetchStoreMetadata` for a game already in memory.
pub fn metadata_from_store_game(app_name: &str, runner: &str, game: &GameInfo) -> CollectionGameMetadata {
    let extra = game.extra.as_ref();
    let at = |path: &[&str]| -> Option<&str> {
        let mut v = extra?;
        for key in path {
            v = v.get(key)?;
        }
        non_empty(v.as_str())
    };
    let description =
        at(&["about", "shortDescription"]).or_else(|| at(&["about", "description"])).or(non_empty(game.description.as_deref()));
    let genres: Vec<&str> = extra
        .and_then(|e| e.get("genres"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let mut md = blank_metadata(app_name, runner);
    md.title = Some(game.title.clone());
    md.description = clip(Some(&strip_html(description)));
    md.release_date = at(&["releaseDate"]).map(str::to_owned);
    md.developers = unique_names12([game.developer.as_deref()]);
    md.genres = unique_names12(genres);
    md.websites = unique_names([at(&["storeUrl"])], 2);
    md.cover_url = non_empty(game.art_square.as_deref()).or(non_empty(game.art_cover.as_deref())).map(str::to_owned);
    md.hero_url = non_empty(game.art_background.as_deref()).or(non_empty(game.art_cover.as_deref())).map(str::to_owned);
    md.cover_wide_url = store_wide_cover(runner, game).map(str::to_owned);
    md
}

fn store_wide_cover<'a>(runner: &str, game: &'a GameInfo) -> Option<&'a str> {
    let cover = non_empty(game.art_cover.as_deref()).filter(|c| *c != "fallback")?;
    match runner {
        "legendary" => (non_empty(game.art_square.as_deref()) != Some(cover)).then_some(cover),
        "gog" => Some(cover),
        _ => None,
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct SlimStoreGame {
    #[serde(default)]
    runner: String,
    #[serde(default)]
    app_name: String,
    #[serde(default)]
    title: String,
    art_cover: Option<String>,
    art_square: Option<String>,
    art_background: Option<String>,
    developer: Option<String>,
    description: Option<String>,
    extra: Option<Value>,
}

impl From<SlimStoreGame> for GameInfo {
    fn from(g: SlimStoreGame) -> Self {
        GameInfo {
            runner: g.runner,
            app_name: g.app_name,
            title: g.title,
            art_cover: g.art_cover,
            art_square: g.art_square,
            art_background: g.art_background,
            developer: g.developer,
            description: g.description,
            extra: g.extra,
            ..Default::default()
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct StoreFile {
    #[serde(default)]
    library: Vec<SlimStoreGame>,
    #[serde(default)]
    games: Vec<SlimStoreGame>,
}

type StoreIndex = HashMap<String, GameInfo>;
type GamesCache = Mutex<HashMap<PathBuf, (SystemTime, u64, std::time::Instant, Arc<StoreIndex>)>>;

const STORE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// Reads the Heroic game libraries (`storeGames(runner)`), caching each file
/// by mtime as a typed `app_name -> GameInfo` map so a bulk run does not
/// reparse the library per game or hold raw `serde_json::Value` trees forever.
#[derive(Default)]
pub struct StoreLibraries {
    cache: GamesCache,
}

impl StoreLibraries {
    /// Drops every cached store library (called when bulk / idle jobs finish).
    pub fn clear(&self) {
        self.cache.lock().clear();
    }

    fn games(&self, path: &Path, key: &str) -> Arc<StoreIndex> {
        let now = std::time::Instant::now();
        let stamp = std::fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        {
            let mut guard = self.cache.lock();
            guard.retain(|_, (_, _, at, _)| now.duration_since(*at) < STORE_CACHE_TTL);
            if let Some((mtime, len)) = stamp {
                if let Some((t, l, at, games)) = guard.get_mut(path) {
                    if *t == mtime && *l == len {
                        *at = now;
                        return games.clone();
                    }
                }
            }
        }
        let list = json_store::read::<StoreFile>(path).ok().map(|f| if key == "library" { f.library } else { f.games }).unwrap_or_default();
        let mut index = HashMap::with_capacity(list.len());
        for game in list {
            let game: GameInfo = game.into();
            index.entry(game.app_name.clone()).or_insert(game);
        }
        let index = Arc::new(index);
        if let Some((mtime, len)) = stamp {
            self.cache.lock().insert(path.to_path_buf(), (mtime, len, now, index.clone()));
        }
        index
    }

    /// The Heroic `GameInfo` of `app_name` in the store of `runner`.
    pub fn find(&self, paths: &DataPaths, runner: &str, app_name: &str) -> Option<GameInfo> {
        let (file, key) = match runner {
            "legendary" => (paths.legendary_library(), "library"),
            "gog" => (paths.gog_library(), "games"),
            "nile" => (paths.nile_library(), "library"),
            "itch" => (paths.itch_library(), "library"),
            _ => (paths.sideload_library(), "games"),
        };
        let games = self.games(&file, key);
        games.get(app_name).cloned()
    }
}

/// The fields of a Playnite game the metadata uses (`PlayniteGame`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayniteGame {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub release_date: Option<String>,
    pub developers: Vec<String>,
    pub publishers: Vec<String>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub platforms: Vec<String>,
    pub series: Option<String>,
    pub features: Vec<String>,
    /// `0..=100`.
    pub critic_score: Option<i64>,
    /// Its links' addresses.
    pub links: Vec<String>,
    /// As Playnite keeps them: a path inside the Playnite library
    /// (`{gameId}\{file}`, under `files`), a path of the computer (a
    /// picture the user picked) or a web address.
    pub cover_image: Option<String>,
    pub background_image: Option<String>,
    /// Its age ratings' names (`PEGI 12`, `ESRB Teen`...), read with
    /// [`heronite_data::age_rating::parse_texts`].
    pub age_ratings: Vec<String>,
    /// The name the user sorts it by in Playnite (`SortingName`), when it
    /// is not its name.
    pub sort_name: Option<String>,
}

/// The biggest picture of a Playnite game taken (a 4K background is a few
/// MB as a JPEG, over 20 as a PNG).
pub const PLAYNITE_IMAGE_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// The most entries a list of a Playnite game keeps (tags, genres, features...):
/// they are the user's own, so only a runaway list is cut.
pub const PLAYNITE_LIST_MAX: usize = 50;

/// The longest description of a Playnite game kept, in characters.
pub const PLAYNITE_DESCRIPTION_MAX: usize = 20_000;

/// Access to the Playnite library dump (`getCachedPlayniteDump`). Implemented
/// by whoever reads `games.db`; the metadata crate only needs a lookup.
pub trait PlayniteSource: Send + Sync {
    fn game(&self, playnite_id: &str) -> Option<(PlayniteGame, PathBuf)>;
}

fn is_web_address(value: &str) -> bool {
    let lower = value.get(..8).unwrap_or(value).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn playnite_file_path(library_path: &Path, relative: Option<&str>) -> Option<PathBuf> {
    let raw = relative.map(str::trim).filter(|r| !r.is_empty() && !is_web_address(r))?;
    let raw = match raw.get(..5).filter(|p| p.eq_ignore_ascii_case("file:")) {
        Some(_) => {
            let rest = heronite_data::paths::percent_decode(raw[5..].trim_start_matches('/'));
            if re!(r"^[A-Za-z]:").is_match(&rest) {
                rest
            } else {
                format!("/{rest}")
            }
        }
        None => raw.to_owned(),
    };
    let cleaned = raw.replace('\\', "/");
    if Path::new(&raw).is_absolute() || Path::new(&cleaned).is_absolute() {
        let path = PathBuf::from(if Path::new(&raw).is_absolute() { &raw } else { &cleaned });
        return path.is_file().then_some(path);
    }
    let in_playnite_dir = re!(r"(?i)^\{PlayniteDir\}/?").is_match(&cleaned);
    let cleaned = re!(r"(?i)^\{PlayniteDir\}/?").replace(&cleaned, "").into_owned();
    let mut candidates = vec![library_path.join("files").join(&cleaned), library_path.join(&cleaned)];
    if in_playnite_dir {
        candidates.extend(library_path.parent().map(|dir| dir.join(&cleaned)));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// `usablePlayniteFile`: an existing picture file up to `max_bytes`
/// ([`PLAYNITE_IMAGE_MAX_BYTES`] for a game's own).
pub fn usable_playnite_file(library_path: &Path, relative: Option<&str>, max_bytes: u64) -> Option<PathBuf> {
    let path = playnite_file_path(library_path, relative)?;
    (std::fs::metadata(&path).ok()?.len() <= max_bytes).then_some(path)
}

/// A Playnite picture as a record keeps it: its file
/// ([`usable_playnite_file`]) when it is a picture this app can keep
/// ([`crate::images::local_image_ext`]: not empty, an icon or a Targa), or
/// its web address (fetched like any source's).
pub fn playnite_image(library_path: &Path, value: Option<&str>, max_bytes: u64) -> Option<String> {
    let value = value.map(str::trim).filter(|v| !v.is_empty())?;
    if is_web_address(value) {
        return Some(value.to_owned());
    }
    usable_playnite_file(library_path, Some(value), max_bytes)
        .filter(|p| crate::images::local_image_ext(p).is_some())
        .map(|p| p.to_string_lossy().into_owned())
}

/// The game mode a Playnite feature names (`Single Player`, `Co-op`,
/// `Shared/Split Screen`...), as one concise name: Playnite keeps the modes
/// its metadata sources give (IGDB's, Steam's, GOG's) among its features.
/// `None` for a feature that is no mode (`Full Controller Support`).
pub fn playnite_game_mode(feature: &str) -> Option<&'static str> {
    let key: String = feature.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    Some(match key.as_str() {
        "singleplayer" | "singleplayeronly" => "Single Player",
        "multiplayer" | "onlinemultiplayer" | "localmultiplayer" | "crossplatformmultiplayer" => "Multiplayer",
        "coop" | "cooperative" | "onlinecoop" | "localcoop" | "lancoop" | "onlinecooperative" | "localcooperative" | "lancooperative" => {
            "Co-Operative"
        }
        "splitscreen" | "sharedsplitscreen" | "sharedscreen" | "splitscreencoop" | "splitscreenpvp" => "Split Screen",
        "massivelymultiplayeronlinemmo" | "massivelymultiplayeronline" | "mmo" => "MMO",
        "battleroyale" => "Battle Royale",
        "vr" | "vrsupport" | "vronly" | "vrsupported" => "VR",
        "onlinepvp" | "pvp" => "Online PvP",
        "localpvp" | "sharedsplitscreenpvp" => "Local PvP",
        "lan" | "lanpvp" => "LAN",
        _ => return None,
    })
}

/// The game modes among a Playnite game's features ([`playnite_game_mode`]),
/// each once, in the features' order.
pub fn playnite_game_modes(features: &[String]) -> Vec<String> {
    let mut modes: Vec<String> = Vec::new();
    for mode in features.iter().filter_map(|f| playnite_game_mode(f)) {
        if !modes.iter().any(|m| m == mode) {
            modes.push(mode.to_owned());
        }
    }
    modes
}

/// `metadataFromPlayniteGame`. The user's own data, so taken whole: the
/// description keeps its paragraphs ([`html_to_text`]), lists keep up to
/// [`PLAYNITE_LIST_MAX`] entries, pictures up to
/// [`PLAYNITE_IMAGE_MAX_BYTES`].
pub fn metadata_from_playnite_game(app_name: &str, runner: &str, game: &PlayniteGame, library_path: &Path) -> CollectionGameMetadata {
    let list = |v: &[String]| unique_names(v.iter().map(|s| Some(s.as_str())), PLAYNITE_LIST_MAX);
    let mut md = blank_metadata(app_name, runner);
    md.title = Some(game.name.clone());
    md.description = clip_lines(&html_to_text(game.description.as_deref()), PLAYNITE_DESCRIPTION_MAX);
    md.release_date = game.release_date.clone().filter(|d| !d.is_empty());
    md.developers = list(&game.developers);
    md.publishers = list(&game.publishers);
    md.genres = list(&game.genres);
    md.themes = list(&game.tags);
    md.platforms = platform_names(list(&game.platforms));
    md.series = game.series.clone().filter(|s| !s.is_empty());
    md.features = list(&game.features);
    md.game_modes = playnite_game_modes(&md.features);
    if let Some(score) = game.critic_score.filter(|s| (0..=100).contains(s)) {
        let mut rating = IntegrationRating::score(score as f64);
        rating.score_label = Some("Critic score".into());
        md.community_ratings.insert(PLAYNITE_CRITIC_SCORE.into(), rating);
    }
    md.websites = unique_names(game.links.iter().filter(|l| l.contains("://")).map(|l| Some(l.as_str())), PLAYNITE_LIST_MAX);
    md.age_ratings = heronite_data::age_rating::parse_texts(&game.age_ratings);
    md.cover_url = playnite_image(library_path, game.cover_image.as_deref(), PLAYNITE_IMAGE_MAX_BYTES);
    md.hero_url = playnite_image(library_path, game.background_image.as_deref(), PLAYNITE_IMAGE_MAX_BYTES);
    md
}

/// `fetchPlayniteMetadata`: the game's `playniteId` comes from the overlay
/// (`local_library/library.json`), the data from the Playnite dump.
pub fn fetch_playnite_metadata(
    paths: &DataPaths,
    source: Option<&dyn PlayniteSource>,
    app_name: &str,
    runner: &str,
) -> Option<CollectionGameMetadata> {
    let source = source?;
    let file: LocalMetaFile = json_store::read(&paths.local_meta()).ok()?;
    let id = file.games.get(app_name)?.playnite_id.clone();
    if id.is_empty() {
        return None;
    }
    let (game, library_path) = source.game(&id)?;
    Some(metadata_from_playnite_game(app_name, runner, &game, &library_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::num::JsNum;
    use serde_json::json;

    #[test]
    fn store_wide_cover_by_store() {
        let game = |runner: &str, square: &str, cover: &str| -> GameInfo {
            serde_json::from_value(json!({"runner": runner, "app_name": "1", "title": "T", "art_square": square, "art_cover": cover}))
                .unwrap()
        };
        let wide = |g: &GameInfo| metadata_from_store_game("1", &g.runner, g).cover_wide_url;
        assert_eq!(wide(&game("legendary", "https://tall", "https://wide")).as_deref(), Some("https://wide"));
        assert_eq!(wide(&game("legendary", "https://tall", "https://tall")), None);
        assert_eq!(wide(&game("legendary", "fallback", "fallback")), None);
        assert_eq!(wide(&game("nile", "https://icon", "https://bg")), None);
        assert_eq!(wide(&game("sideload", "https://a", "https://b")), None);
        let md = metadata_from_store_game("1", "legendary", &game("legendary", "https://tall", "https://wide"));
        assert_eq!((md.cover_url.as_deref(), md.cover_square_url.as_deref()), (Some("https://tall"), None));
    }

    #[test]
    fn playnite_files_resolve_inside_the_library() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("files/abc")).unwrap();
        std::fs::write(dir.path().join("files/abc/cover.png"), b"png").unwrap();
        std::fs::write(dir.path().join("files/abc/big.png"), vec![0u8; 3 * 1024 * 1024]).unwrap();
        let g = PlayniteGame {
            id: "abc".into(),
            name: "Game".into(),
            description: Some("<p>Hi</p><p>There &amp; back</p>".into()),
            tags: vec!["Action".into()],
            cover_image: Some("{PlayniteDir}\\abc\\cover.png".into()),
            background_image: Some("abc/big.png".into()),
            age_ratings: vec!["PEGI 12".into(), "ESRB Teen".into(), "Not a rating".into()],
            ..Default::default()
        };
        let g = PlayniteGame {
            critic_score: Some(87),
            links: vec!["https://store.example/game".into(), "not a link".into(), "https://store.example/game".into()],
            ..g
        };
        let md = metadata_from_playnite_game("a", "sideload", &g, dir.path());
        assert_eq!(md.themes, ["Action"]);
        assert_eq!(md.community_ratings[PLAYNITE_CRITIC_SCORE].score, Some(JsNum(87.0)));
        assert_eq!(md.websites, ["https://store.example/game"]);
        assert_eq!(md.description.as_deref(), Some("Hi\n\nThere & back"));
        assert_eq!(md.cover_url.as_deref().map(Path::new), Some(dir.path().join("files/abc/cover.png").as_path()));
        assert_eq!(md.hero_url.as_deref().map(Path::new), Some(dir.path().join("files/abc/big.png").as_path()));
        let ratings: Vec<(&str, &str)> = md.age_ratings.iter().map(|r| (r.system.as_str(), r.rating.as_str())).collect();
        assert_eq!(ratings, [("pegi", "12"), ("esrb", "T")]);
        assert!(usable_playnite_file(dir.path(), Some("abc/big.png"), 2 * 1024 * 1024).is_none());
        assert!(usable_playnite_file(dir.path(), Some("abc/big.png"), PLAYNITE_IMAGE_MAX_BYTES).is_some());
    }

    #[test]
    fn store_libraries_lookup_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.sideload_library().parent().unwrap()).unwrap();
        std::fs::write(
            paths.sideload_library(),
            r#"{"games":[{"runner":"sideload","app_name":"g1","title":"Game One","developer":"Dev"}]}"#,
        )
        .unwrap();
        let stores = StoreLibraries::default();
        let found = stores.find(&paths, "sideload", "g1").unwrap();
        assert_eq!(found.title, "Game One");
        assert_eq!(found.developer.as_deref(), Some("Dev"));
        assert!(stores.find(&paths, "sideload", "missing").is_none());
        assert!(!stores.cache.lock().is_empty());
        stores.clear();
        assert!(stores.cache.lock().is_empty());
    }
}
