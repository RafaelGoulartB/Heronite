//! The owned library: the games of the account with their metadata, kept in
//! `store_cache/gog_library.json` (`{"games": [GameInfo...]}`).

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{bail, Result};
use heronite_data::json_store;
use heronite_data::store_libraries::Source;
use heronite_data::DataPaths;
use heronite_epic::cache_store::CacheStore;
use heronite_epic::util::js_date_now;
use serde_json::{json, Map, Value};

use crate::api::{self, bearer, parallel_map, percent_encode};
use crate::cmd::Gogdl;
use crate::gamesdb::{self, id_text};
use crate::installed::{self, Installed};
use crate::user::{self, Credentials};

const LIBRARY_CACHE: &str = "gog_library";
const API_CACHE: &str = "gog_api_info";
/// Parallel metadata requests.
const WORKERS: usize = 8;
const ATTEMPTS: u32 = 3;

/// A game of the account's release list.
#[derive(Debug, Clone, PartialEq)]
struct Release {
    external_id: String,
    /// Proof of ownership `gamesdb` asks for.
    certificate: String,
    /// When the account got it, RFC 3339.
    acquired: Option<String>,
}

pub fn releases_url(user_id: &str, page_token: Option<&str>) -> String {
    let base = format!("https://galaxy-library.gog.com/users/{user_id}/releases");
    match page_token {
        Some(token) => format!("{base}?page_token={}", percent_encode(token)),
        None => base,
    }
}

fn gamesdb_url(external_id: &str) -> String {
    format!("https://gamesdb.gog.com/platforms/gog/external_releases/{external_id}")
}

fn product_url(external_id: &str) -> String {
    format!("https://api.gog.com/products/{external_id}?expand=description")
}

/// The GOG releases of one page and the token of the next page.
fn parse_release_page(doc: &Value) -> (Vec<Release>, Option<String>) {
    let releases = doc
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|i| i.get("platform_id").and_then(Value::as_str) == Some("gog"))
                .filter_map(|i| {
                    Some(Release {
                        external_id: id_text(i.get("external_id"))?,
                        certificate: i.get("certificate").and_then(Value::as_str).unwrap_or_default().to_string(),
                        acquired: acquired(i),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let next = doc.get("next_page_token").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string);
    (releases, next)
}

/// When the account got a release: `owned_since`, else the day it entered
/// the library (`date_created`); Unix seconds.
fn acquired(item: &Value) -> Option<String> {
    let at = ["owned_since", "date_created"].iter().find_map(|k| item.get(*k).and_then(Value::as_i64).filter(|t| *t > 0))?;
    let at = chrono::DateTime::from_timestamp(at, 0)?;
    Some(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// Writes each release's purchase date into its game.
fn stamp_acquired(games: &mut [Value], releases: &[Release]) {
    let dates: HashMap<&str, &str> = releases.iter().filter_map(|r| Some((r.external_id.as_str(), r.acquired.as_deref()?))).collect();
    for game in games {
        if let Some(at) = dates.get(app_name_of(game)).map(|at| at.to_string()) {
            game["acquired"] = json!(at);
        }
    }
}

fn fetch_releases(creds: &Credentials) -> Result<Vec<Release>> {
    let mut all: Vec<Release> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..500 {
        let doc = api::get_json(&releases_url(&creds.user_id, token.as_deref()), &creds.access_token)?;
        let (page, next) = parse_release_page(&doc);
        for r in page {
            if !all.iter().any(|a| a.external_id == r.external_id) {
                all.push(r);
            }
        }
        match next {
            Some(n) if token.as_deref() != Some(n.as_str()) => token = Some(n),
            _ => return Ok(all),
        }
    }
    bail!("the GOG release list never ended")
}

/// What to do with an answer of the metadata API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Fresh,
    /// 304: the cached copy is current.
    Cached,
    /// 404: GOG has no data for the game.
    NoData,
    Retry,
}

fn verdict(status: u16, has_cache: bool) -> Verdict {
    match status {
        200..=299 => Verdict::Fresh,
        304 if has_cache => Verdict::Cached,
        304 | 404 | 410 => Verdict::NoData,
        _ => Verdict::Retry,
    }
}

fn get_with_retry(url: &str, headers: &[(&str, &str)], has_cache: bool) -> Option<(Verdict, api::Response)> {
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(400 * u64::from(attempt)));
        }
        match api::get(url, headers) {
            Ok(resp) => match verdict(resp.status, has_cache) {
                Verdict::Retry => log::debug!("{url}: HTTP {}", resp.status),
                v => return Some((v, resp)),
            },
            Err(err) => log::debug!("{url}: {err:#}"),
        }
    }
    None
}

/// One game's result: its entry and a fresh cache record.
struct Loaded {
    id: String,
    /// `None`: not shown (GOG says it is not a game, or it is hidden), or `unavailable`.
    info: Option<Value>,
    /// No answer to build an entry from (network or API trouble, nothing saved): the game is still owned, so its previous entry stays.
    unavailable: bool,
    cache: Option<(String, Value)>,
}

impl Loaded {
    fn new(id: &str, info: Option<Value>) -> Self {
        Self { id: id.to_string(), info, unavailable: false, cache: None }
    }

    fn unavailable(id: &str) -> Self {
        Self { unavailable: true, ..Self::new(id, None) }
    }
}

fn cache_key(external_id: &str) -> String {
    format!("gog_{external_id}")
}

fn load_one(creds: &Credentials, release: &Release, cached: Option<&Value>, folder_name: &str) -> Loaded {
    let id = release.external_id.as_str();
    let auth = bearer(&creds.access_token);
    let cached_etag = cached.and_then(|c| c.get("etag")).and_then(Value::as_str).filter(|e| !e.is_empty());
    let cached_data = cached.and_then(|c| c.get("data"));
    let mut headers = vec![("Authorization", auth.as_str()), ("X-GOG-Library-Cert", release.certificate.as_str())];
    if let (Some(etag), Some(_)) = (cached_etag, cached_data) {
        headers.push(("If-None-Match", etag));
    }
    let has_cache = cached_etag.is_some() && cached_data.is_some();
    match get_with_retry(&gamesdb_url(id), &headers, has_cache) {
        Some((Verdict::Fresh, resp)) => match serde_json::from_str::<Value>(&resp.body) {
            Ok(doc) => {
                let info = gamesdb::from_gamesdb(id, &doc, folder_name);
                let entry = json!({"etag": resp.etag.unwrap_or_default(), "data": doc});
                Loaded { cache: Some((cache_key(id), entry)), ..Loaded::new(id, info) }
            }
            Err(err) => {
                log::warn!("GOG game {id}: bad metadata: {err}");
                from_cache_or_nothing(id, cached_data, folder_name)
            }
        },
        Some((Verdict::Cached, _)) => from_cache_or_nothing(id, cached_data, folder_name),
        Some((_, _)) => fallback_product(creds, id, folder_name),
        None => {
            log::warn!("GOG game {id}: metadata unavailable, using the saved copy");
            from_cache_or_nothing(id, cached_data, folder_name)
        }
    }
}

fn from_cache_or_nothing(id: &str, cached_data: Option<&Value>, folder_name: &str) -> Loaded {
    match cached_data {
        Some(d) => Loaded::new(id, gamesdb::from_gamesdb(id, d, folder_name)),
        None => Loaded::unavailable(id),
    }
}

/// `products` answer for a game `gamesdb` does not know.
fn fallback_product(creds: &Credentials, id: &str, folder_name: &str) -> Loaded {
    let auth = bearer(&creds.access_token);
    let answer = get_with_retry(&product_url(id), &[("Authorization", auth.as_str())], false);
    product_loaded(id, answer.as_ref().map(|(verdict, resp)| (*verdict, resp.body.as_str())), folder_name)
}

/// What a `products` answer (`None`: no answer after the retries) makes of
/// the game.
fn product_loaded(id: &str, answer: Option<(Verdict, &str)>, folder_name: &str) -> Loaded {
    match answer {
        Some((Verdict::Fresh, body)) => match serde_json::from_str::<Value>(body) {
            Ok(doc) => Loaded::new(id, gamesdb::from_product(id, &doc, folder_name)),
            Err(err) => {
                log::warn!("GOG game {id}: bad product answer: {err}");
                Loaded::unavailable(id)
            }
        },
        Some((Verdict::NoData, _)) => Loaded::new(id, None),
        Some(_) | None => Loaded::unavailable(id),
    }
}

/// The saved `gamesdb` answers, by cache key.
fn read_api_cache(paths: &DataPaths) -> Map<String, Value> {
    let doc = json_store::read_value(&paths.store_cache(API_CACHE)).unwrap_or(Value::Null);
    let mut out = Map::new();
    if let Value::Object(map) = doc {
        for (k, v) in map {
            if k.starts_with("gog_") {
                out.insert(k, v);
            }
        }
    }
    out
}

/// Saves many cache records with one write (a refresh covers hundreds).
fn write_api_cache(paths: &DataPaths, records: Vec<(String, Value)>) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    json_store::update_value(&paths.store_cache(API_CACHE), |doc| {
        let obj = doc.as_object_mut().expect("object");
        let now = js_date_now();
        let mut stamps = match obj.remove("__timestamp") {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        for (key, value) in records {
            stamps.insert(key.clone(), Value::String(now.clone()));
            obj.insert(key, value);
        }
        obj.insert("__timestamp".into(), Value::Object(stamps));
        Ok(())
    })
}

/// Sets the install fields of a `GameInfo` from `installed.json`'s entry.
pub fn apply_install(game: &mut Value, entry: Option<&Installed>) {
    let Some(obj) = game.as_object_mut() else { return };
    match entry {
        Some(i) => {
            obj.insert("is_installed".into(), json!(true));
            obj.insert("install".into(), i.game_install());
        }
        None => {
            obj.insert("is_installed".into(), json!(false));
            obj.insert("install".into(), json!({"is_dlc": false}));
        }
    }
}

/// The library file's games (as saved, install state included).
fn saved_games(paths: &DataPaths) -> Vec<Value> {
    let doc = json_store::read_value(&paths.gog_library()).unwrap_or(Value::Null);
    doc.get("games").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn app_name_of(game: &Value) -> &str {
    game.get("app_name").and_then(Value::as_str).unwrap_or_default()
}

/// The library file's games and the cache records of a refresh.
fn assemble(loaded: Vec<Loaded>, saved: &[Value], installed: &[Installed]) -> (Vec<Value>, Vec<(String, Value)>) {
    let mut games = Vec::new();
    let mut records = Vec::new();
    let (mut kept, mut lost) = (0, Vec::new());
    for item in loaded {
        records.extend(item.cache);
        let info = match item.info {
            Some(info) => Some(info),
            None if item.unavailable => {
                let previous = saved.iter().find(|g| app_name_of(g) == item.id).cloned();
                match previous {
                    Some(_) => kept += 1,
                    None => lost.push(item.id),
                }
                previous
            }
            None => None,
        };
        if let Some(mut game) = info {
            let name = app_name_of(&game).to_string();
            apply_install(&mut game, installed.iter().find(|i| i.app_name == name));
            games.push(game);
        }
    }
    if kept > 0 {
        log::warn!("GOG library: no metadata for {kept} games, kept their saved entries");
    }
    if !lost.is_empty() {
        log::warn!("GOG library: no metadata and no saved entry for {} games, left out: {}", lost.len(), lost.join(", "));
    }
    (games, records)
}

/// Fetches the library and rewrites `store_cache/gog_library.json`. Network.
pub fn refresh(paths: &DataPaths, gogdl: &Gogdl) -> Result<usize> {
    if !Source::Gog.enabled(paths) {
        return Ok(0);
    }
    let creds = user::credentials(paths, gogdl)?;
    let releases = fetch_releases(&creds)?;
    let cache = read_api_cache(paths);
    let saved = saved_games(paths);
    let folders: HashMap<String, String> =
        saved.iter().filter_map(|g| Some((app_name_of(g).to_string(), g.get("folder_name")?.as_str()?.to_string()))).collect();

    let loaded = parallel_map(&releases, WORKERS, |rel| {
        let folder = folders.get(&rel.external_id).map_or("", String::as_str);
        load_one(&creds, rel, cache.get(&cache_key(&rel.external_id)), folder)
    });

    if !Source::Gog.enabled(paths) {
        return Ok(0);
    }
    let (mut games, records) = assemble(loaded, &saved, &installed::load(paths));
    stamp_acquired(&mut games, &releases);
    if let Err(err) = write_api_cache(paths, records) {
        log::warn!("saving GOG metadata: {err:#}");
    }
    let count = CacheStore::new(paths, LIBRARY_CACHE, None).set_games(Source::Gog, "games", games)?;
    crate::playtime::import_in_background(paths, &creds);
    Ok(count)
}

/// The library entry of a game with its install state applied.
pub fn game_info(paths: &DataPaths, app_name: &str) -> Option<Value> {
    let mut game = saved_games(paths).into_iter().find(|g| app_name_of(g) == app_name)?;
    apply_install(&mut game, installed::get(paths, app_name).as_ref());
    Some(game)
}

/// Whether the library has the game.
pub(crate) fn owns(paths: &DataPaths, app_name: &str) -> bool {
    saved_games(paths).iter().any(|g| app_name_of(g) == app_name)
}

/// Rewrites a game's install fields in the library file after an install,
/// update, import, move or uninstall; `folder_name` is stored when known.
pub(crate) fn sync_install_state(paths: &DataPaths, app_name: &str, folder_name: Option<&str>) {
    if !paths.gog_library().exists() {
        return;
    }
    let entry = installed::get(paths, app_name);
    if entry.is_none() && !user::is_logged_in(paths) {
        if let Err(err) = sync_signed_out(paths) {
            log::warn!("dropping {app_name} from the GOG library: {err:#}");
        }
        return;
    }
    let result = json_store::update_value(&paths.gog_library(), |doc| {
        let Some(games) = doc.get_mut("games").and_then(Value::as_array_mut) else { return Ok(()) };
        if let Some(game) = games.iter_mut().find(|g| app_name_of(g) == app_name) {
            apply_install(game, entry.as_ref());
            if let (Some(folder), Some(obj)) = (folder_name, game.as_object_mut()) {
                obj.insert("folder_name".into(), json!(folder));
            }
        }
        Ok(())
    });
    if let Err(err) = result {
        log::warn!("updating the GOG library entry of {app_name}: {err:#}");
    }
}

fn sync_signed_out(paths: &DataPaths) -> Result<()> {
    let installed = match installed::try_load(paths) {
        Ok(installed) => installed,
        Err(err) => {
            log::warn!("left the GOG library as it is: {err:#}");
            return Ok(());
        }
    };
    CacheStore::new(paths, LIBRARY_CACHE, None).sync_installed_games("games", |app, game| {
        let Some(entry) = installed.iter().find(|i| i.app_name == app) else { return false };
        apply_install(game, Some(entry));
        true
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub owned: usize,
    pub installed: usize,
}

pub fn stats(paths: &DataPaths) -> Stats {
    let games = saved_games(paths);
    let installed = installed::load(paths);
    Stats { owned: games.len(), installed: games.iter().filter(|g| installed.iter().any(|i| i.app_name == app_name_of(g))).count() }
}

/// Library games without an install, for the "import" picker.
pub fn not_installed(paths: &DataPaths) -> Vec<Value> {
    let installed = installed::load(paths);
    saved_games(paths).into_iter().filter(|g| !installed.iter().any(|i| i.app_name == app_name_of(g))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamesdb::sample_release;

    fn app_names(games: &[Value]) -> Vec<&str> {
        games.iter().map(app_name_of).collect()
    }

    #[test]
    fn releases_carry_the_day_the_account_got_them() {
        let page = json!({"items": [
            {"platform_id": "gog", "external_id": "1", "certificate": "c", "owned_since": 1_555_713_091, "date_created": 1_600_000_000},
            {"platform_id": "gog", "external_id": 2, "date_created": 1_589_808_018, "owned_since": null},
            {"platform_id": "gog", "external_id": "3", "date_created": 0},
            {"platform_id": "steam", "external_id": "4", "date_created": 1_589_808_018}
        ], "next_page_token": ""});
        let (releases, next) = parse_release_page(&page);
        assert_eq!(next, None);
        let dates: Vec<_> = releases.iter().map(|r| (r.external_id.as_str(), r.acquired.as_deref())).collect();
        assert_eq!(dates, [("1", Some("2019-04-19T22:31:31Z")), ("2", Some("2020-05-18T13:20:18Z")), ("3", None)]);

        let mut games = vec![json!({"app_name": "1"}), json!({"app_name": "3"}), json!({"app_name": "9"})];
        stamp_acquired(&mut games, &releases);
        assert_eq!(games[0]["acquired"], "2019-04-19T22:31:31Z");
        assert!(games[1].get("acquired").is_none() && games[2].get("acquired").is_none());
    }

    #[test]
    fn a_game_without_an_answer_keeps_its_saved_entry() {
        let mut witcher = gamesdb::from_gamesdb("1207658924", &sample_release(), "The Witcher").unwrap();
        witcher["title"] = json!("Saved title");
        let other = gamesdb::from_gamesdb("55", &sample_release(), "").unwrap();
        let removed = gamesdb::from_gamesdb("66", &sample_release(), "").unwrap();
        let saved = [witcher.clone(), other, removed];

        let loaded = vec![
            Loaded::new("88", Some(json!({"app_name": "88", "title": "New"}))),
            Loaded::unavailable("1207658924"),
            Loaded::new("55", None),
            Loaded::unavailable("77"),
        ];
        let (games, _) = assemble(loaded, &saved, &[installed_entry()]);
        assert_eq!(app_names(&games), ["88", "1207658924"]);
        assert_eq!(games[1]["title"], "Saved title");
        assert_eq!(games[1]["folder_name"], "The Witcher");
        assert_eq!(games[1]["is_installed"], true);
        assert_eq!(games[0]["is_installed"], false);
    }

    fn installed_entry() -> Installed {
        let mut i = Installed::new("1207658924");
        i.platform = "windows".into();
        i.install_path = "/games/The Witcher".into();
        i.install_size = "1.5 GiB".into();
        i.version = "1.0".into();
        i
    }

    #[test]
    fn signed_out_an_unreadable_installed_file_leaves_the_library_alone() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let games = json!([{"app_name": "1", "is_installed": true}, {"app_name": "2", "is_installed": false}]);
        CacheStore::new(&paths, LIBRARY_CACHE, None).set("games", games).unwrap();
        let before = std::fs::read(paths.gog_library()).unwrap();
        std::fs::create_dir_all(paths.gog_installed().parent().unwrap()).unwrap();
        for broken in ["{\"installed\": [", "", "[]", r#"{"installed": {}}"#] {
            std::fs::write(paths.gog_installed(), broken).unwrap();
            sync_install_state(&paths, "1", None);
            assert_eq!(std::fs::read(paths.gog_library()).unwrap(), before, "{broken:?}");
        }
        std::fs::write(paths.gog_installed(), "{}").unwrap();
        sync_install_state(&paths, "1", None);
        assert_eq!(saved_games(&paths), [json!({"app_name": "2", "is_installed": false})]);
    }
}
