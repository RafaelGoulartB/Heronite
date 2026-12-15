//! Store (Heroic `GameInfo`) and Playnite providers: ports of
//! `fetchStoreMetadata` / `metadataFromPlayniteGame` / `fetchPlayniteMetadata`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, GameInfo, LocalMetaFile};
use heronite_data::num::JsNum;
use heronite_data::paths::DataPaths;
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

/// The store's wide cover, where its library has one. The names mislead:
/// Epic's `art_square` is its tall box art (`DieselGameBoxTall`) and
/// `art_cover` the 16:9 one (`DieselGameBox`), which takes the tall one's
/// place when the game has none (then both are the same); GOG's `art_cover`
/// is always a wide picture (its `logo` card or its background). Amazon's
/// `art_cover` is a background, the other stores' are not known to be
/// wide, and no store has a square cover (GOG's square icon is an icon).
fn store_wide_cover<'a>(runner: &str, game: &'a GameInfo) -> Option<&'a str> {
    let cover = non_empty(game.art_cover.as_deref()).filter(|c| *c != "fallback")?;
    match runner {
        "legendary" => (non_empty(game.art_square.as_deref()) != Some(cover)).then_some(cover),
        "gog" => Some(cover),
        _ => None,
    }
}

type GamesCache = Mutex<HashMap<PathBuf, (SystemTime, u64, Arc<Vec<Value>>)>>;

/// Reads the Heroic game libraries (`storeGames(runner)`), caching each file
/// by mtime so a bulk run does not reparse the Epic library per game.
#[derive(Default)]
pub struct StoreLibraries {
    cache: GamesCache,
}

impl StoreLibraries {
    fn games(&self, path: &Path, key: &str) -> Arc<Vec<Value>> {
        let stamp = std::fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        if let Some((mtime, len)) = stamp {
            if let Some((t, l, games)) = self.cache.lock().get(path) {
                if *t == mtime && *l == len {
                    return games.clone();
                }
            }
        }
        let games: Vec<Value> = json_store::read_value(path)
            .ok()
            .and_then(|v| match v.get(key) {
                Some(Value::Array(a)) => Some(a.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let games = Arc::new(games);
        if let Some((mtime, len)) = stamp {
            self.cache.lock().insert(path.to_path_buf(), (mtime, len, games.clone()));
        }
        games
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
        let found = games.iter().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name))?;
        serde_json::from_value(found.clone()).ok()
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
    /// The game with this Playnite id (case-insensitive) and the library
    /// folder its image paths are relative to.
    fn game(&self, playnite_id: &str) -> Option<(PlayniteGame, PathBuf)>;
}

/// Whether a Playnite picture is a web address (`http://`, `https://`).
fn is_web_address(value: &str) -> bool {
    let lower = value.get(..8).unwrap_or(value).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// The file behind a Playnite picture, when it exists: a path inside the
/// library (under `files`, or the library itself; `\` and `/` alike), one
/// under Playnite's folder (`{PlayniteDir}`, the library's parent), or an
/// absolute path (also as a `file:` URL). `None` for a web address.
fn playnite_file_path(library_path: &Path, relative: Option<&str>) -> Option<PathBuf> {
    let raw = relative.map(str::trim).filter(|r| !r.is_empty() && !is_web_address(r))?;
    let raw = match raw.get(..5).filter(|p| p.eq_ignore_ascii_case("file:")) {
        Some(_) => {
            let rest = heronite_data::paths::percent_decode(raw[5..].trim_start_matches('/'));
            // `file:///C:/x` is `C:/x`, `file:///home/x` is `/home/x`.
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
    md.critic_score = game.critic_score.filter(|s| (0..=100).contains(s)).map(|s| JsNum(s as f64));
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
    use serde_json::json;

    #[test]
    fn store_wide_cover_by_store() {
        let game = |runner: &str, square: &str, cover: &str| -> GameInfo {
            serde_json::from_value(json!({"runner": runner, "app_name": "1", "title": "T", "art_square": square, "art_cover": cover}))
                .unwrap()
        };
        let wide = |g: &GameInfo| metadata_from_store_game("1", &g.runner, g).cover_wide_url;
        // Epic: art_cover is the 16:9 box art unless it stands in for the tall one.
        assert_eq!(wide(&game("legendary", "https://tall", "https://wide")).as_deref(), Some("https://wide"));
        assert_eq!(wide(&game("legendary", "https://tall", "https://tall")), None);
        assert_eq!(wide(&game("legendary", "fallback", "fallback")), None);
        // Amazon's art_cover is a background; sideloaded games' art has no known shape.
        assert_eq!(wide(&game("nile", "https://icon", "https://bg")), None);
        assert_eq!(wide(&game("sideload", "https://a", "https://b")), None);
        // No store gives a square cover; the tall one stays as it was.
        let md = metadata_from_store_game("1", "legendary", &game("legendary", "https://tall", "https://wide"));
        assert_eq!((md.cover_url.as_deref(), md.cover_square_url.as_deref()), (Some("https://tall"), None));
    }

    #[test]
    fn store_candidate_reads_extra() {
        let game: GameInfo = serde_json::from_value(json!({
            "runner": "gog", "app_name": "1", "title": "Witcher",
            "developer": "CDPR", "art_square": "https://sq", "art_cover": "https://cv", "art_background": "",
            "description": "<b>desc</b>",
            "extra": {"about": {"shortDescription": "", "description": "Long &amp; text"},
                      "releaseDate": "2015-05-19", "genres": ["RPG", "rpg", "Open World"], "storeUrl": "https://gog/x"}
        }))
        .unwrap();
        let md = metadata_from_store_game("1", "gog", &game);
        assert_eq!(md.description.as_deref(), Some("Long & text"));
        assert_eq!(md.release_date.as_deref(), Some("2015-05-19"));
        assert_eq!(md.developers, ["CDPR"]);
        assert_eq!(md.genres, ["RPG", "Open World"]);
        assert_eq!(md.websites, ["https://gog/x"]);
        assert_eq!(md.cover_url.as_deref(), Some("https://sq"));
        assert_eq!(md.cover_wide_url.as_deref(), Some("https://cv"), "GOG's art_cover is wide");
        // empty art_background falls back to art_cover
        assert_eq!(md.hero_url.as_deref(), Some("https://cv"));
    }

    #[test]
    fn playnite_files_resolve_inside_the_library() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("files/abc")).unwrap();
        std::fs::write(dir.path().join("files/abc/cover.png"), b"png").unwrap();
        // A 4K PNG background: several MB, still taken.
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
        assert_eq!(md.critic_score, Some(JsNum(87.0)));
        assert_eq!(md.websites, ["https://store.example/game"]);
        assert_eq!(md.description.as_deref(), Some("Hi\n\nThere & back"));
        // As paths: Windows takes `/` and `\` alike.
        assert_eq!(md.cover_url.as_deref().map(Path::new), Some(dir.path().join("files/abc/cover.png").as_path()));
        assert_eq!(md.hero_url.as_deref().map(Path::new), Some(dir.path().join("files/abc/big.png").as_path()));
        let ratings: Vec<(&str, &str)> = md.age_ratings.iter().map(|r| (r.system.as_str(), r.rating.as_str())).collect();
        assert_eq!(ratings, [("pegi", "12"), ("esrb", "T")]);
        // Over the limit: not usable.
        assert!(usable_playnite_file(dir.path(), Some("abc/big.png"), 2 * 1024 * 1024).is_none());
        assert!(usable_playnite_file(dir.path(), Some("abc/big.png"), PLAYNITE_IMAGE_MAX_BYTES).is_some());
    }

    #[test]
    fn playnite_pictures_outside_the_library_and_on_the_web() {
        let library = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let picked = elsewhere.path().join("my cover.jpg");
        std::fs::write(&picked, b"jpg").unwrap();
        let lib = library.path();
        // A picture the user picked anywhere on the computer.
        let as_path = picked.to_string_lossy().into_owned();
        assert_eq!(playnite_image(lib, Some(&as_path), PLAYNITE_IMAGE_MAX_BYTES).as_deref(), Some(as_path.as_str()));
        let url = format!("file://{}", as_path.replace(' ', "%20"));
        let from_url = playnite_image(lib, Some(&url), PLAYNITE_IMAGE_MAX_BYTES).map(PathBuf::from);
        assert_eq!(from_url.as_deref(), Some(picked.as_path()));
        assert!(playnite_image(lib, Some(&elsewhere.path().join("gone.jpg").to_string_lossy()), PLAYNITE_IMAGE_MAX_BYTES).is_none());
        // A folder is no picture.
        assert!(playnite_image(lib, Some(&elsewhere.path().to_string_lossy()), PLAYNITE_IMAGE_MAX_BYTES).is_none());
        // A web address is kept as it is, to be fetched like any source's.
        let web = "https://images.example/cover.jpg";
        assert_eq!(playnite_image(lib, Some(web), PLAYNITE_IMAGE_MAX_BYTES).as_deref(), Some(web));
        assert!(usable_playnite_file(lib, Some(web), PLAYNITE_IMAGE_MAX_BYTES).is_none());
        assert!(playnite_image(lib, Some("  "), PLAYNITE_IMAGE_MAX_BYTES).is_none());
        // `{PlayniteDir}` is Playnite's folder, the library's parent.
        let playnite_dir = tempfile::tempdir().unwrap();
        let lib = playnite_dir.path().join("library");
        std::fs::create_dir_all(playnite_dir.path().join("Themes")).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(playnite_dir.path().join("Themes/bg.png"), b"png").unwrap();
        let found = playnite_image(&lib, Some("{PlayniteDir}\\Themes\\bg.png"), PLAYNITE_IMAGE_MAX_BYTES).map(PathBuf::from);
        assert_eq!(found.as_deref(), Some(playnite_dir.path().join("Themes/bg.png").as_path()));
    }

    #[test]
    fn playnite_lists_are_not_cut_at_twelve() {
        let names: Vec<String> = (0..60).map(|i| format!("Tag {i}")).collect();
        let g = PlayniteGame {
            name: "Game".into(),
            tags: names.clone(),
            features: names.clone(),
            genres: names[..20].to_vec(),
            description: Some(format!("<p>{}</p>", "word ".repeat(1000))),
            ..Default::default()
        };
        let md = metadata_from_playnite_game("a", "sideload", &g, Path::new("/nowhere"));
        assert_eq!(md.themes.len(), PLAYNITE_LIST_MAX);
        assert_eq!(md.features.len(), PLAYNITE_LIST_MAX);
        assert_eq!(md.genres.len(), 20);
        assert_eq!(md.description.as_deref().map(|d| d.chars().count()), Some(4999), "longer than the 2000 of other sources");
        assert!(md.cover_url.is_none() && md.hero_url.is_none());
    }

    #[test]
    fn playnites_mode_features_are_its_game_modes_too() {
        let g = PlayniteGame {
            name: "Game".into(),
            features: vec!["Single Player".into(), "Co-Operative".into(), "Full Controller Support".into()],
            ..Default::default()
        };
        let md = metadata_from_playnite_game("a", "sideload", &g, Path::new("/nowhere"));
        assert_eq!(md.game_modes, ["Single Player", "Co-Operative"]);
        assert_eq!(md.features, ["Single Player", "Co-Operative", "Full Controller Support"], "all features stay");

        // The names of Playnite's sources, each mode once and concise.
        let named = |names: &[&str]| playnite_game_modes(&names.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            named(&["Single-player", "single player", "Multi-player", "Multiplayer", "Online Co-op", "Local Co-op", "LAN Co-op", "Co-op"]),
            ["Single Player", "Multiplayer", "Co-Operative"]
        );
        assert_eq!(
            named(&["Shared/Split Screen", "Split Screen", "Massively Multiplayer Online (MMO)", "MMO", "Battle Royale", "VR"]),
            ["Split Screen", "MMO", "Battle Royale", "VR"]
        );
        assert_eq!(
            named(&["Online PvP", "Local PvP", "LAN", "Steam Achievements", "Controller Support"]),
            ["Online PvP", "Local PvP", "LAN"]
        );
        assert!(named(&["Full Controller Support", "Cloud Saves", ""]).is_empty());
    }

    struct One(PlayniteGame, PathBuf);
    impl PlayniteSource for One {
        fn game(&self, id: &str) -> Option<(PlayniteGame, PathBuf)> {
            self.0.id.eq_ignore_ascii_case(id).then(|| (self.0.clone(), self.1.clone()))
        }
    }

    #[test]
    fn playnite_candidate_needs_overlay_playnite_id() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.local_meta(), r#"{"games":{"x":{"appName":"x","runner":"sideload","playniteId":"ABC-1","title":"X"}}}"#)
            .unwrap();
        let src = One(PlayniteGame { id: "abc-1".into(), name: "Found".into(), ..Default::default() }, dir.path().into());
        let md = fetch_playnite_metadata(&paths, Some(&src), "x", "sideload").unwrap();
        assert_eq!(md.title.as_deref(), Some("Found"));
        assert!(fetch_playnite_metadata(&paths, Some(&src), "nope", "sideload").is_none());
        assert!(fetch_playnite_metadata(&paths, None, "x", "sideload").is_none());
    }
}
