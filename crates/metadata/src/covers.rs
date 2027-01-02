//! Covers for games that have none.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{anyhow, Result};
use heronite_data::json_store;
use heronite_data::launchers::Launcher;
use heronite_data::models::{GameInfo, LocalGameMeta, LocalMetaFile, StoreConfigFile};
use heronite_data::paths::DataPaths;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::confidence::YEAR_SLACK;
use crate::http::Http;
use crate::steam_capsules::{self, Listed, Picture};
use crate::types::{ArtKind, Lookup, MatchedBy, SourceHit, WebImage};
use crate::util::{encode_uri_component, normalize_title, now_ms, pick_best_match, re, MIN_MATCH_SCORE};

const SGDB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Heronite/0.1";
const ENCRYPTED_PREFIX: &str = "sgdb:v1:";

/// `art_square` / `art_cover` of a game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Covers {
    pub art_square: Option<String>,
    pub art_cover: Option<String>,
}

impl Covers {
    fn has_cover(&self) -> bool {
        self.art_square.as_deref().is_some_and(|s| !s.is_empty()) || self.art_cover.as_deref().is_some_and(|s| !s.is_empty())
    }
}

fn steam_cdn(app_id: &str, file: &str) -> String {
    format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/{file}")
}

/// `steamCovers`.
pub fn steam_covers(app_id: &str) -> Covers {
    Covers { art_square: Some(steam_cdn(app_id, "library_600x900_2x.jpg")), art_cover: Some(steam_cdn(app_id, "header.jpg")) }
}

/// `steamGridKey`: the SteamGridDB key of the global settings
/// (`config.json` → `defaultSettings`, set in Settings → Metadata), else the
/// older copy in `store/config.json`. Keys encrypted with Electron's
/// `safeStorage` (`sgdb:v1:` prefix) cannot be decrypted here; those give `None`.
pub fn steamgrid_api_key(paths: &DataPaths) -> Option<String> {
    let global = json_store::read_value(&paths.global_config()).ok();
    let saved = global.as_ref().and_then(|g| g.get("defaultSettings")?.get("steamGridDbApiKey")?.as_str()).map(str::trim);
    let key = match saved {
        Some(k) => k.to_owned(),
        None => {
            let config: StoreConfigFile = json_store::read(&paths.store_config()).ok()?;
            config.settings?.get("steamGridDbApiKey")?.as_str()?.trim().to_owned()
        }
    };
    if key.is_empty() {
        return None;
    }
    if key.starts_with(ENCRYPTED_PREFIX) {
        log::info!("SteamGridDB API key is encrypted (Electron safeStorage); enter it again to use it");
        return None;
    }
    Some(key)
}

/// [`steamgrid_api_key`] while SteamGridDB is on in Settings → Metadata:
/// what every automatic fetch and search uses.
pub fn steamgrid_key_if_on(paths: &DataPaths) -> Option<String> {
    let m = crate::sources::load_metadata_settings(paths);
    if !crate::sources::is_on(&m, crate::sources::ids::STEAMGRIDDB) {
        return None;
    }
    steamgrid_api_key(paths)
}

fn title_queries(title: &str) -> Vec<String> {
    let cleaned = re!(r"\s+").replace_all(&title.replace('_', " "), " ").trim().to_owned();
    let colon = re!(r"\s+-\s+").replace_all(&cleaned, ": ").into_owned();
    let mut out: Vec<String> = Vec::new();
    for q in [cleaned, colon] {
        if q.chars().count() >= 2 && !out.contains(&q) {
            out.push(q);
        }
    }
    out
}

fn is_likely_addon(name: &str, query: &str) -> bool {
    let extra = re!(r"(?i)\b(soundtrack|ost|dlc|pack|bundle|redkit|demo|toolkit|bonus)\b");
    extra.is_match(&normalize_title(name)) && !extra.is_match(&normalize_title(query))
}

/// `scoreSteamName`.
pub fn score_steam_name(query: &str, name: &str) -> i32 {
    let wanted = normalize_title(query);
    let got = normalize_title(name);
    if wanted.is_empty() || got.is_empty() || is_likely_addon(name, query) {
        return 0;
    }
    if wanted == got {
        return 100;
    }
    // Whole words only: "Grand Theft Auto VI" is not "Grand Theft Auto: Vice City".
    if starts_with_words(&got, &wanted) || starts_with_words(&wanted, &got) {
        let diff = (got.chars().count() as i32 - wanted.chars().count() as i32).abs();
        return 60.max(90 - diff);
    }
    if format!(" {got} ").contains(&format!(" {wanted} ")) {
        return 45;
    }
    0
}

/// Whether `text` begins with the words of `prefix` (both normalized titles).
fn starts_with_words(text: &str, prefix: &str) -> bool {
    text.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// Words a store adds after a game's name for another edition of the same game.
pub(crate) const EDITION_WORDS: &[&str] = &[
    "goty",
    "game",
    "of",
    "the",
    "year",
    "edition",
    "definitive",
    "deluxe",
    "complete",
    "remastered",
    "enhanced",
    "director",
    "directors",
    "s",
    "cut",
    "ultimate",
    "gold",
    "special",
    "anniversary",
    "standard",
    "digital",
];

/// Strict [`score_steam_name`]: 100 for the same name, 95 for the same name
/// followed only by edition words ("Sekiro: Shadows Die Twice - GOTY
/// Edition"), 0 otherwise (a sequel or another game never matches).
pub fn strict_steam_score(query: &str, name: &str) -> i32 {
    let wanted = normalize_title(query);
    let got = normalize_title(name);
    if wanted.is_empty() || got.is_empty() {
        return 0;
    }
    if wanted == got {
        return 100;
    }
    match got.strip_prefix(&wanted).and_then(|rest| rest.strip_prefix(' ')) {
        Some(rest) if rest.split(' ').all(|w| EDITION_WORDS.contains(&w)) => 95,
        _ => 0,
    }
}

/// How a search scores the names it finds.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    /// [`score_steam_name`].
    #[default]
    Loose,
    Strict,
    /// Only the same name (a strict score of 100): an edition is another listing.
    Exact,
}

#[derive(Default)]
struct BestApp(Option<(String, i32)>, Mode);

impl BestApp {
    fn consider(&mut self, id: Option<String>, name: &str, title: &str) {
        let Some(id) = id.filter(|i| !i.is_empty() && i != "0") else { return };
        let score = match self.1 {
            Mode::Loose => score_steam_name(title, name),
            Mode::Strict => strict_steam_score(title, name),
            Mode::Exact => Some(strict_steam_score(title, name)).filter(|s| *s == 100).unwrap_or(0),
        };
        if score < 60 {
            return;
        }
        if self.0.as_ref().is_none_or(|(_, s)| score > *s) {
            self.0 = Some((id, score));
        }
    }
    fn done(&self) -> bool {
        self.0.as_ref().is_some_and(|(_, s)| *s >= 90)
    }
}

/// `steamAppIdFromTitle`: Steam community `SearchApps`, then the store search.
pub fn steam_app_id_from_title(http: &Http, title: &str) -> Option<String> {
    search_steam_app_id(http, title, false)
}

/// Like [`steam_app_id_from_title`] but only for the same game (see
/// [`strict_steam_score`]): for places where a wrong game is worse than none.
pub fn steam_app_id_exact(http: &Http, title: &str) -> Option<String> {
    search_steam_app_id(http, title, true)
}

fn search_steam_app_id(http: &Http, title: &str, strict: bool) -> Option<String> {
    search_app(http, title, if strict { Mode::Strict } else { Mode::Loose }).0.lookup.into_option()
}

/// What a search for a Steam app by title found, and how sure its "no".
pub struct Searched {
    pub lookup: Lookup<String>,
    /// Every request answered with what it should: a `NotFound` is then
    /// Steam's own "no such game", worth remembering. Not so after a request
    /// that failed, was refused, or came back in another shape.
    pub complete: bool,
    /// Steam said to wait (429, 5xx): for how long it asked, if it did.
    pub busy: Option<std::time::Duration>,
}

/// [`steam_app_id_exact`] for a search by name: only a game named exactly
/// as `title` ([`Mode::Exact`]; an edition listed first does not stop the
/// search), saying whether the "no" is Steam's own and whether it is busy.
pub fn search_exact_app(http: &Http, title: &str) -> Searched {
    search_app(http, title, Mode::Exact).0
}

// The second result requires well-formed, empty lists for every query.
fn search_app(http: &Http, title: &str, mode: Mode) -> (Searched, bool) {
    let mut best = BestApp(None, mode);
    let (mut answered, mut failed, mut busy, mut complete) = (false, None, None::<std::time::Duration>, true);
    let mut note = |r: &Result<Value>, answered: &mut bool, array: bool| match r {
        Ok(v) => {
            *answered = true;
            complete &= !array || v.is_array();
        }
        Err(e) => {
            complete = false;
            // A Steam that throttles or fails could not say, whatever it answered before.
            if let Some(wait) = crate::http::busy_for(e) {
                busy = Some(busy.map_or(wait, |b| b.max(wait)));
            }
            failed = Some(Lookup::<String>::from_error(e));
        }
    };
    let queries = title_queries(title);
    let mut empty = !queries.is_empty();
    for query in queries {
        let community = http
            .get(format!("{}/actions/SearchApps/{}", http.endpoints.steam_community, encode_uri_component(&query)))
            .send_ok()
            .and_then(|r| r.json::<Value>());
        empty &= community.as_ref().is_ok_and(|v| v.as_array().is_some_and(Vec::is_empty));
        note(&community, &mut answered, true);
        match community {
            Ok(Value::Array(hits)) => best_from_search_apps(&mut best, &hits, title),
            Ok(_) => {}
            Err(e) => log::warn!("Steam community search failed for {query}: {e}"),
        }
        if best.done() {
            break;
        }

        let store = http
            .get(format!("{}/api/storesearch/", http.endpoints.steam_store))
            .query(&[("term", query.as_str()), ("l", "english"), ("cc", "US")])
            .send_ok()
            .and_then(|r| r.json::<Value>());
        empty &= store.as_ref().is_ok_and(|v| {
            v.get("total").and_then(Value::as_u64) == Some(0) && v.get("items").and_then(Value::as_array).is_some_and(Vec::is_empty)
        });
        note(&store, &mut answered, false);
        match store {
            Ok(v) => best_from_store_search(&mut best, &v, title),
            Err(e) => log::warn!("Steam store search failed for {query}: {e}"),
        }
        if best.done() {
            break;
        }
    }
    let lookup = match (best.0, answered, failed) {
        (Some((id, _)), ..) => Lookup::Found(id),
        (None, ..) if busy.is_some() => Lookup::Unreachable,
        (None, false, Some(failure)) => failure,
        _ => Lookup::NotFound,
    };
    (Searched { lookup, complete, busy }, empty)
}

/// The Steam app a typed store or community page names
/// (`https://store.steampowered.com/app/620/Portal_2/`,
/// `steamcommunity.com/app/620`), or a SteamDB one.
pub fn steam_id_in(query: &str) -> Option<String> {
    let lower = query.trim().to_ascii_lowercase();
    let from_host = ["store.steampowered.com", "steamcommunity.com", "steamdb.info"].iter().any(|h| lower.contains(h));
    if !from_host {
        return None;
    }
    let after = lower.split("/app/").nth(1)?;
    let id: String = after.chars().take_while(char::is_ascii_digit).collect();
    app_id_digits(&id).then_some(id)
}

/// The Steam app id a typed number is, when the query is one (a title such
/// as "2048" is one too: it does not outrank the games of that name).
pub fn steam_id_alone(query: &str) -> Option<String> {
    let query = query.trim();
    app_id_digits(query).then(|| query.to_owned())
}

fn linked_steam_app(id: Option<&str>) -> Option<&str> {
    id.filter(|s| app_id_digits(s) && !s.starts_with('0') && s.parse::<u32>().is_ok())
}

fn is_unlinked_rom(meta: &LocalGameMeta) -> bool {
    crate::platforms::is_emulated(meta) && linked_steam_app(meta.steam_app_id.as_deref()).is_none()
}

fn app_id_digits(s: &str) -> bool {
    !s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit())
}

fn best_from_search_apps(best: &mut BestApp, hits: &[Value], title: &str) {
    for item in hits {
        let id = item.get("appid").and_then(|a| a.as_str().map(str::to_owned).or_else(|| a.as_u64().map(|n| n.to_string())));
        best.consider(id, item.get("name").and_then(Value::as_str).unwrap_or(""), title);
    }
}

fn best_from_store_search(best: &mut BestApp, body: &Value, title: &str) {
    for item in body.get("items").and_then(Value::as_array).into_iter().flatten() {
        if item.get("type").and_then(Value::as_str).is_some_and(|t| !t.is_empty() && t != "app") {
            continue;
        }
        let id = item.get("id").and_then(Value::as_u64).map(|n| n.to_string());
        best.consider(id, item.get("name").and_then(Value::as_str).unwrap_or(""), title);
    }
}

#[cfg(test)]
fn best_of(title: &str, search_apps: &Value, store: &Value) -> Option<String> {
    let mut best = BestApp::default();
    best_from_search_apps(&mut best, search_apps.as_array().unwrap(), title);
    best_from_store_search(&mut best, store, title);
    best.0.map(|(i, _)| i)
}

/// Steam apps whose name is like `query` (the store search, else the
/// community one), add-ons left out, with their library cover. Steam gives
/// no release year here.
pub fn search_steam(http: &Http, query: &str) -> Lookup<Vec<SourceHit>> {
    let query = query.trim();
    if query.is_empty() {
        return Lookup::Found(Vec::new());
    }
    let store = http
        .get(format!("{}/api/storesearch/", http.endpoints.steam_store))
        .query(&[("term", query), ("l", "english"), ("cc", "US")])
        .send_ok()
        .and_then(|r| r.json::<Value>());
    let apps: Vec<(String, String)> = match store {
        Ok(body) => body
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|i| i.get("type").and_then(Value::as_str).is_none_or(|t| t.is_empty() || t == "app"))
            .filter_map(|i| Some((i.get("id")?.as_u64()?.to_string(), i.get("name")?.as_str()?.to_owned())))
            .collect(),
        Err(e) => {
            log::warn!("Steam store search failed for {query}: {e}");
            let community = http
                .get(format!("{}/actions/SearchApps/{}", http.endpoints.steam_community, encode_uri_component(query)))
                .send_ok()
                .and_then(|r| r.json::<Value>());
            match community {
                Ok(Value::Array(hits)) => hits
                    .iter()
                    .filter_map(|i| {
                        let id =
                            i.get("appid").and_then(|a| a.as_str().map(str::to_owned).or_else(|| a.as_u64().map(|n| n.to_string())))?;
                        Some((id, i.get("name")?.as_str()?.to_owned()))
                    })
                    .collect(),
                Ok(_) => Vec::new(),
                Err(e) => return Lookup::from_error(&e),
            }
        }
    };
    // Newer apps have no cover at the plain path.
    let ids: Vec<String> = apps.iter().map(|(id, _)| id.clone()).take(steam_capsules::BATCH).collect();
    let listed: HashMap<String, Listed> =
        if ids.is_empty() { HashMap::new() } else { steam_capsules::fetch(http, &ids).unwrap_or_default().into_iter().collect() };
    let cover = |id: &str| match listed.get(id).map(|l| &l.cover) {
        Some(Picture::At(url)) => Some(url.clone()),
        Some(Picture::Missing) => None,
        _ => crate::steam::steam_cdn_cover(Some(id)),
    };
    let mut hits: Vec<SourceHit> = Vec::new();
    for (id, name) in apps {
        if is_likely_addon(&name, query) || hits.iter().any(|h| h.id.as_deref() == Some(id.as_str())) {
            continue;
        }
        hits.push(SourceHit {
            source: "steam".into(),
            thumb_url: cover(&id),
            id: Some(id),
            title: Some(name),
            year: None,
            platform: None,
            matched_by: None,
            alt_title: None,
            thumb_adult: false,
        });
    }
    Lookup::Found(hits)
}

fn sgdb_get(http: &Http, api_key: &str, path: &str, params: &[(&str, &str)]) -> Result<Value> {
    let resp = http
        .get(format!("{}{path}", http.endpoints.steamgriddb))
        .query(params)
        .header("Authorization", &format!("Bearer {api_key}"))
        .header("User-Agent", SGDB_UA)
        .send_ok()?;
    let body: Value = resp.json()?;
    if body.get("success").and_then(Value::as_bool) != Some(true) {
        let errors = body
            .get("errors")
            .and_then(Value::as_array)
            .map(|e| e.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "request failed".into());
        return Err(anyhow!(errors));
    }
    Ok(body)
}

/// `searchGame` (autocomplete): the games SteamGridDB finds for `query`, best first.
fn sgdb_autocomplete(http: &Http, api_key: &str, query: &str) -> Result<Vec<Value>> {
    let body = sgdb_get(http, api_key, &format!("/search/autocomplete/{}", encode_uri_component(query.trim())), &[])?;
    Ok(body.get("data").and_then(Value::as_array).cloned().unwrap_or_default())
}

/// The id of the SteamGridDB game titled `title` ([`steamgrid_title_hit`]); `None` when no game
/// it finds has a name like it.
pub fn sgdb_search_id(http: &Http, api_key: &str, title: &str) -> Result<Option<i64>> {
    Ok(steamgrid_title_hit(&sgdb_autocomplete(http, api_key, title)?, title, None).map(|g| g.id))
}

/// The game among `hits` (an autocomplete answer) that is the game `title`, released in `year`
/// when known: the hit whose name is most like the title, as IGDB and Lutris pick theirs
/// ([`pick_best_match`] from [`MIN_MATCH_SCORE`]), of a year within [`YEAR_SLACK`] of it.
/// `None` when no hit is: a game SteamGridDB does not know gets no other game's pictures (#527).
fn steamgrid_title_hit(hits: &[Value], title: &str, year: Option<i32>) -> Option<SteamGridGame> {
    let games: Vec<SteamGridGame> = hits
        .iter()
        .filter_map(|d| steamgrid_game(d, MatchedBy::by_title(title, d.get("name").and_then(Value::as_str))))
        .filter(|g| match (year, g.year) {
            (Some(a), Some(b)) => (a - b).abs() <= YEAR_SLACK,
            _ => true,
        })
        .collect();
    pick_best_match(title, &games, |g| g.name.clone().unwrap_or_default(), MIN_MATCH_SCORE).cloned()
}

/// SteamGridDB's games named like `query` (the Metadata dialog's search), as SteamGridDB ranks them.
pub fn search_steamgrid(http: &Http, api_key: &str, query: &str) -> Lookup<Vec<SourceHit>> {
    if query.trim().is_empty() {
        return Lookup::Found(Vec::new());
    }
    match sgdb_autocomplete(http, api_key, query) {
        Ok(hits) => Lookup::Found(steamgrid_hits(&hits)),
        Err(e) => {
            log::warn!("SteamGridDB search failed for {query}: {e}");
            Lookup::from_error(&e)
        }
    }
}

fn steamgrid_hits(hits: &[Value]) -> Vec<SourceHit> {
    hits.iter()
        .filter_map(|d| steamgrid_game(d, MatchedBy::FuzzyTitle))
        .map(|g| SourceHit {
            source: crate::sources::ids::STEAMGRIDDB.into(),
            id: Some(g.id.to_string()),
            title: g.name,
            year: g.year,
            platform: None,
            thumb_url: None,
            matched_by: None,
            alt_title: None,
            thumb_adult: false,
        })
        .collect()
}

/// The SteamGridDB game of id `id` (a game the user picked, or pinned).
pub fn steamgrid_game_by_id(http: &Http, api_key: &str, id: &str) -> Lookup<SteamGridGame> {
    let id = id.trim();
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Lookup::NotFound;
    }
    match sgdb_get(http, api_key, &format!("/games/id/{id}"), &[]) {
        Ok(body) => body.get("data").and_then(|d| steamgrid_game(d, MatchedBy::SourceId)).map_or(Lookup::NotFound, Lookup::Found),
        Err(e) => Lookup::from_error(&e),
    }
}

fn sgdb_first_url(http: &Http, api_key: &str, kind: &str, game_id: i64, dimensions: &str) -> Result<Option<String>> {
    let body = sgdb_get(http, api_key, &format!("/{kind}/game/{game_id}"), &[("dimensions", dimensions)])?;
    Ok(body
        .get("data")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|g| g.get("url"))
        .and_then(Value::as_str)
        .map(str::to_owned))
}

/// `coversFromSteamGrid`: first 600x900 grid and first 1600x650 hero.
pub fn covers_from_steamgrid(http: &Http, api_key: &str, sgdb_id: i64) -> Result<Covers> {
    let (grid, hero) = std::thread::scope(|s| {
        let g = s.spawn(|| sgdb_first_url(http, api_key, "grids", sgdb_id, "600x900"));
        let h = s.spawn(|| sgdb_first_url(http, api_key, "heroes", sgdb_id, "1600x650"));
        (g.join().expect("grid thread"), h.join().expect("hero thread"))
    });
    let (grid, hero) = (grid?, hero?);
    Ok(Covers { art_square: grid.clone(), art_cover: hero.or(grid) })
}

fn steamgrid_query(kind: ArtKind) -> (&'static str, &'static str) {
    match kind {
        ArtKind::Cover => ("grids", "600x900,342x482,660x930"),
        ArtKind::CoverSquare => ("grids", "512x512,1024x1024"),
        ArtKind::CoverWide => ("grids", "460x215,920x430"),
        ArtKind::Hero => ("heroes", ""),
        ArtKind::Logo => ("logos", ""),
    }
}

/// Pages of 50 pictures read of one kind: 2000. The most popular games have
/// about 800 tall covers.
const STEAMGRID_MAX_PAGES: u64 = 40;
const STEAMGRID_PAGES_AT_ONCE: usize = 5;
const STEAMGRID_RETRY_AFTER: Duration = Duration::from_secs(2);
/// The longest wait SteamGridDB may ask for that the user is made to wait.
const STEAMGRID_LONGEST_WAIT: Duration = Duration::from_secs(10);

/// The pictures asked for besides the plain ones, which SteamGridDB leaves out unless asked.
#[derive(Clone, Copy, Default)]
struct Extras {
    adult: bool,
    animated: bool,
    humor: bool,
}

fn steamgrid_page(http: &Http, api_key: &str, game_id: i64, kind: ArtKind, extras: Extras, page: u64) -> Result<Value> {
    let (path, dimensions) = steamgrid_query(kind);
    let page = page.to_string();
    let any = |on: bool| if on { "any" } else { "false" };
    let types = if extras.animated { "static,animated" } else { "static" };
    let mut params = vec![("nsfw", any(extras.adult)), ("humor", any(extras.humor)), ("types", types)];
    if !dimensions.is_empty() {
        params.push(("dimensions", dimensions));
    }
    if page != "0" {
        params.push(("page", page.as_str()));
    }
    sgdb_get(http, api_key, &format!("/{path}/game/{game_id}"), &params)
}

/// SteamGridDB did not answer, or was too busy to: asking again may work.
pub(crate) fn is_passing(e: &anyhow::Error) -> bool {
    crate::http::is_unreachable(e) || crate::http::busy_for(e).is_some()
}

/// When to ask again after `e`: as SteamGridDB says, else after a moment. `None`: not worth it, or too long a wait.
fn retry_after(e: &anyhow::Error) -> Option<Duration> {
    let asked = e.downcast_ref::<crate::http::Refused>().and_then(|r| r.retry_after).map(Duration::from_secs);
    let wait = asked.map_or(STEAMGRID_RETRY_AFTER, |asked| asked.max(STEAMGRID_RETRY_AFTER));
    (is_passing(e) && wait <= STEAMGRID_LONGEST_WAIT).then_some(wait)
}

fn steamgrid_page_count(body: &Value) -> u64 {
    let total = body.get("total").and_then(Value::as_u64).unwrap_or(0);
    let limit = body.get("limit").and_then(Value::as_u64).filter(|l| *l > 0).unwrap_or(50);
    total.div_ceil(limit).clamp(1, STEAMGRID_MAX_PAGES)
}

fn steamgrid_art(http: &Http, api_key: &str, game_id: i64, kind: ArtKind) -> Result<Vec<WebImage>> {
    Ok(parse_steamgrid_images(&steamgrid_page(http, api_key, game_id, kind, Extras::default(), 0)?, kind))
}

/// SteamGridDB's pictures for the image search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamGridArt {
    pub images: Vec<WebImage>,
    /// It has more, which it did not send.
    pub partial: bool,
}

fn steamgrid_all_art(http: &Http, api_key: &str, game_id: i64, kind: ArtKind, adult: bool) -> Result<SteamGridArt> {
    // A logo does not move.
    let extras = Extras { adult, animated: kind != ArtKind::Logo, humor: true };
    let ask = |page: u64| {
        let answer = steamgrid_page(http, api_key, game_id, kind, extras, page);
        let Some(wait) = answer.as_ref().err().and_then(retry_after) else { return answer };
        std::thread::sleep(wait);
        steamgrid_page(http, api_key, game_id, kind, extras, page)
    };
    let first = ask(0)?;
    let mut images = parse_steamgrid_images(&first, kind);
    let later: Vec<u64> = (1..steamgrid_page_count(&first)).collect();
    let mut partial = false;
    for batch in later.chunks(STEAMGRID_PAGES_AT_ONCE) {
        let answers: Vec<(u64, Result<Value>)> = std::thread::scope(|s| {
            let handles: Vec<_> = batch.iter().map(|&p| (p, s.spawn(move || ask(p)))).collect();
            handles.into_iter().map(|(p, h)| (p, h.join().unwrap_or_else(|_| Err(anyhow!("SteamGridDB page panicked"))))).collect()
        });
        let silent = answers.iter().all(|(_, body)| body.is_err());
        for (page, body) in answers {
            match body {
                Ok(body) => images.extend(parse_steamgrid_images(&body, kind)),
                Err(e) => {
                    partial = true;
                    log::warn!("SteamGridDB {} of game {game_id}, page {page}: {e}", kind.as_str());
                }
            }
        }
        // It stopped answering: the rest would only make the user wait.
        if silent {
            break;
        }
    }
    let mut seen = std::collections::HashSet::new();
    images.retain(|img| seen.insert(img.image_url.clone()));
    Ok(SteamGridArt { images, partial })
}

/// What the image search knows of the game it looks for: its title, its
/// Steam app id and the SteamGridDB game it was matched with. Used only
/// while the search is for that title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamGridHint {
    pub title: String,
    pub steam_app_id: Option<String>,
    pub steamgrid_id: Option<i64>,
}

fn steamgrid_game_for(http: &Http, api_key: &str, title: &str, hint: Option<&SteamGridHint>) -> Result<Option<i64>> {
    let known = hint.filter(|h| {
        let key = crate::rom_names::match_key(title);
        !key.is_empty() && key == crate::rom_names::match_key(&h.title)
    });
    if let Some(id) = known.and_then(|h| h.steamgrid_id) {
        return Ok(Some(id));
    }
    if let Some(steam_id) = known.and_then(|h| h.steam_app_id.as_deref()).filter(|s| !s.is_empty()) {
        match steamgrid_by_steam_id(http, api_key, steam_id) {
            Ok(Some(game)) => return Ok(Some(game.id)),
            Ok(None) => {}
            Err(e) if crate::http::is_unreachable(&e) => return Err(e),
            Err(e) => log::info!("SteamGridDB has no game for Steam app {steam_id}: {e}"),
        }
    }
    sgdb_search_id(http, api_key, title)
}

/// SteamGridDB's art of the game `title` is ([`steamgrid_game_for`]), for
/// the image search: the grids of a cover family ([`ArtKind::cover`]),
/// heroes for a background, logos for a logo, in the order SteamGridDB ranks
/// them, every page of it, the ones flagged as humor too. `adult`: pictures
/// flagged adult too. The ones that may trigger epilepsy are always left out.
pub fn steamgrid_images(
    http: &Http,
    api_key: &str,
    title: &str,
    hint: Option<&SteamGridHint>,
    kind: ArtKind,
    adult: bool,
) -> Result<SteamGridArt> {
    let Some(game_id) = steamgrid_game_for(http, api_key, title, hint)? else { return Ok(SteamGridArt::default()) };
    steamgrid_all_art(http, api_key, game_id, kind, adult)
}

/// The SteamGridDB game a game is, and how it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamGridGame {
    pub id: i64,
    pub name: Option<String>,
    pub year: Option<i32>,
    pub matched_by: crate::types::MatchedBy,
}

fn steamgrid_game(data: &Value, matched_by: MatchedBy) -> Option<SteamGridGame> {
    let id = data.get("id").and_then(Value::as_i64).filter(|i| *i != 0)?;
    let name = data.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_owned);
    let year = data
        .get("release_date")
        .and_then(Value::as_i64)
        .filter(|t| *t > 0)
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0).map(|d| chrono::Datelike::year(&d)));
    Some(SteamGridGame { id, name, year, matched_by })
}

fn steamgrid_by_steam_id(http: &Http, api_key: &str, steam_id: &str) -> Result<Option<SteamGridGame>> {
    let body = sgdb_get(http, api_key, &format!("/games/steam/{steam_id}"), &[])?;
    Ok(body.get("data").and_then(|d| steamgrid_game(d, MatchedBy::SteamId)))
}

/// Finds a game on SteamGridDB: by its Steam app id, else by its title (released in `year` when
/// known): the hit of the search that is that game ([`steamgrid_title_hit`]; an exact title when
/// the names agree, a guess otherwise), never merely the first one.
pub fn find_steamgrid_game(
    http: &Http,
    api_key: &str,
    steam_app_id: Option<&str>,
    title: &str,
    year: Option<i32>,
) -> Lookup<SteamGridGame> {
    if let Some(steam_id) = steam_app_id.filter(|s| !s.is_empty()) {
        match steamgrid_by_steam_id(http, api_key, steam_id) {
            Ok(Some(game)) => return Lookup::Found(game),
            Ok(None) => {}
            Err(e) if crate::http::is_unreachable(&e) => return Lookup::Unreachable,
            Err(e) => log::info!("SteamGridDB has no game for Steam app {steam_id}: {e}"),
        }
    }
    let query = title.trim();
    if query.is_empty() {
        return Lookup::NotFound;
    }
    match sgdb_autocomplete(http, api_key, query) {
        Ok(hits) => steamgrid_title_hit(&hits, query, year).map_or(Lookup::NotFound, Lookup::Found),
        Err(e) => Lookup::from_error(&e),
    }
}

/// The first picture SteamGridDB ranks for each of `kinds` of its game
/// `game_id`; a kind it has none of is left out.
pub fn steamgrid_pictures(http: &Http, api_key: &str, game_id: i64, kinds: &[ArtKind]) -> Lookup<Vec<(ArtKind, String)>> {
    let answers: Vec<(ArtKind, Result<Vec<WebImage>>)> = std::thread::scope(|s| {
        let handles: Vec<_> = kinds.iter().map(|k| (*k, s.spawn(move || steamgrid_art(http, api_key, game_id, *k)))).collect();
        handles.into_iter().map(|(k, h)| (k, h.join().unwrap_or_else(|_| Err(anyhow!("SteamGridDB lookup panicked"))))).collect()
    });
    if !answers.is_empty() && answers.iter().all(|(_, a)| a.as_ref().is_err_and(crate::http::is_unreachable)) {
        return Lookup::Unreachable;
    }
    let found: Vec<(ArtKind, String)> = answers
        .into_iter()
        .filter_map(|(k, a)| match a {
            Ok(images) => images.into_iter().next().map(|img| (k, img.image_url)),
            Err(e) => {
                log::warn!("SteamGridDB {} of game {game_id}: {e}", k.as_str());
                None
            }
        })
        .collect();
    if found.is_empty() {
        Lookup::NotFound
    } else {
        Lookup::Found(found)
    }
}

/// The pictures of a SteamGridDB answer. One that moves has a WebM as its
/// preview: a background is that light WebM; a cover is the picture itself (a
/// WebP or PNG at its full size, whose first frame everything can show), with
/// the WebM to fall back on.
fn parse_steamgrid_images(body: &Value, kind: ArtKind) -> Vec<WebImage> {
    let size = |v: &Value, key: &str| v.get(key).and_then(Value::as_u64).map_or(0, |n| n.min(u32::MAX as u64) as u32);
    body.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|img| {
            let image_url = img.get("url").and_then(Value::as_str).filter(|u| u.starts_with("http"))?.to_owned();
            let thumb_url = img.get("thumb").and_then(Value::as_str).filter(|u| u.starts_with("http")).unwrap_or(&image_url).to_owned();
            let style = img.get("style").and_then(Value::as_str).unwrap_or_default().to_owned();
            let animated = thumb_url.to_ascii_lowercase().ends_with(".webm");
            if animated && kind == ArtKind::Hero {
                return Some(WebImage { image_url: thumb_url.clone(), thumb_url, width: 0, height: 0, style, animated: true });
            }
            Some(WebImage { image_url, thumb_url, width: size(img, "width"), height: size(img, "height"), style, animated })
        })
        .collect()
}

/// `steamGridIdFromSteamApp`.
pub fn steamgrid_id_from_steam_app(http: &Http, api_key: &str, steam_app_id: &str) -> Option<i64> {
    match sgdb_get(http, api_key, &format!("/games/steam/{steam_app_id}"), &[]) {
        Ok(body) => body.get("data").and_then(|d| d.get("id")).and_then(Value::as_i64).filter(|i| *i != 0),
        Err(e) => {
            log::warn!("SteamGridDB steam id lookup failed for {steam_app_id}: {e}");
            None
        }
    }
}

/// The optional cover and a server retry delay. The Bottles proxy's 404
/// conflates a missing game/grid with upstream failures.
fn bottles_grid(http: &Http, title: &str) -> (Option<String>, Option<Duration>) {
    let resp =
        http.get(format!("{}/api/search/{}", http.endpoints.bottles_steamgrid, encode_uri_component(title))).timeout_secs(5).send_ok();
    match resp {
        Ok(r) => {
            let text = r.text();
            let text = text.trim().trim_matches('"').to_owned();
            (text.starts_with("http").then_some(text), None)
        }
        Err(e) => {
            log::warn!("Bottles SteamGrid search failed for {title}: {e}");
            (None, crate::http::busy_for(&e))
        }
    }
}

// A busy server has not confirmed that a cover is missing; its deadline is
// kept separately from the short cache of successful, empty searches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum RetryReason {
    Missing,
    Busy,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Retry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steam: Option<Deadline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bottles: Option<Deadline>,
}

impl Retry {
    fn is_empty(&self) -> bool {
        self.steam.is_none() && self.bottles.is_none()
    }
}

/// `fetchCoversForGame`. Falls back step by step (Steam CDN, SteamGridDB,
/// Steam title search, Bottles) and finally keeps the game's own covers.
/// Explicit searches (including Find art) do not use the automatic retry cache.
pub fn fetch_covers_for_game(http: &Http, api_key: Option<&str>, meta: &LocalGameMeta, game: &GameInfo) -> Covers {
    fetch_covers(http, api_key, meta, game, false, &mut Retry::default())
}

/// `exact` takes only a game named exactly like `meta`, and no picture that
/// does not say whose it is (Bottles').
fn fetch_covers(http: &Http, api_key: Option<&str>, meta: &LocalGameMeta, game: &GameInfo, exact: bool, retry: &mut Retry) -> Covers {
    let api_key = api_key.filter(|k| !k.is_empty());

    if let Some(steam_id) = meta.steam_app_id.as_deref().filter(|s| !s.is_empty() && !exact) {
        let from_steam = steam_covers(steam_id);
        if let Some(key) = api_key {
            if let Some(sgdb_id) = steamgrid_id_from_steam_app(http, key, steam_id) {
                match covers_from_steamgrid(http, key, sgdb_id) {
                    Ok(sgdb) => {
                        return Covers {
                            art_square: sgdb.art_square.or(from_steam.art_square),
                            art_cover: sgdb.art_cover.or(from_steam.art_cover),
                        }
                    }
                    Err(e) => log::warn!("SteamGridDB covers failed for {steam_id}: {e}"),
                }
            }
        }
        return from_steam;
    }

    if let Some(key) = api_key {
        let hit = sgdb_autocomplete(http, key, &meta.title).map(|hits| steamgrid_title_hit(&hits, &meta.title, None));
        let found = hit.and_then(|hit| match hit.filter(|g| !exact || g.matched_by == MatchedBy::ExactTitle) {
            Some(game) => covers_from_steamgrid(http, key, game.id).map(Some),
            None => Ok(None),
        });
        match found {
            Ok(Some(sgdb)) if sgdb.has_cover() => {
                return Covers {
                    art_square: sgdb.art_square.or_else(|| game.art_square.clone()),
                    art_cover: sgdb.art_cover.or_else(|| game.art_cover.clone()),
                }
            }
            Ok(_) => {}
            Err(e) => log::warn!("SteamGridDB search failed for {}: {e}", meta.title),
        }
    }

    if !retry.steam.as_ref().is_some_and(|d| d.active(now_ms())) {
        let (steam, empty) = search_app(http, &meta.title, if exact { Mode::Exact } else { Mode::Loose });
        if let Lookup::Found(id) = steam.lookup {
            return steam_covers(&id);
        }
        retry.steam = match steam.busy {
            Some(wait) => Some(Deadline::after(RetryReason::Busy, wait)),
            None if empty => Some(Deadline::after(RetryReason::Missing, MISSING_COVER_RETRY)),
            None => None,
        };
    }
    if !exact && !retry.bottles.as_ref().is_some_and(|d| d.active(now_ms())) {
        let (grid, busy) = bottles_grid(http, &meta.title);
        if let Some(grid) = grid {
            return Covers { art_square: Some(grid.clone()), art_cover: Some(grid) };
        }
        // A Bottles miss is not necessarily a successful empty search.
        // Retry it next time, unless the server explicitly asked us to wait.
        retry.bottles = busy.map(|wait| Deadline::after(RetryReason::Busy, wait));
    }
    Covers { art_cover: game.art_cover.clone(), art_square: game.art_square.clone() }
}

/// Whether a store extension's server gives the game its cover (`extCover`), which Heronite
/// fetches after the sync: not looked for here, unless fetching it failed.
fn store_cover_pending(meta: &LocalGameMeta) -> bool {
    meta.extra.get(heronite_data::art::EXT_COVER_KEY).is_some_and(|c| c.get("failed").and_then(Value::as_bool) != Some(true))
}

// Match Steam details' 30-minute negative cache. The existing store cache
// location survives quick restarts without adding to backed-up user data.
const MISSING_COVER_RETRY: Duration = Duration::from_secs(30 * 60);
const BUSY_COVER_MAX: Duration = Duration::from_secs(60 * 60);
const COVER_RETRIES: &str = "local_cover_retries";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Deadline {
    reason: RetryReason,
    retry_at_ms: i64,
}

impl Deadline {
    fn after(reason: RetryReason, wait: Duration) -> Self {
        Self { reason, retry_at_ms: now_ms().saturating_add(wait.as_millis() as i64) }
    }

    fn active(&self, now: i64) -> bool {
        let limit = match self.reason {
            RetryReason::Missing => MISSING_COVER_RETRY,
            RetryReason::Busy => BUSY_COVER_MAX,
        };
        self.retry_at_ms > now
            // A clock moving backwards must not extend a retry indefinitely.
            && self.retry_at_ms.saturating_sub(now) <= limit.as_millis() as i64
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CoverRetry {
    title: String,
    source: String,
    store_id: Option<String>,
    retry: Retry,
}

impl CoverRetry {
    fn new(meta: &LocalGameMeta, retry: Retry) -> Self {
        Self { title: meta.title.clone(), source: meta.source.clone(), store_id: meta.store_game_id.clone(), retry }
    }

    fn matches(&self, meta: &LocalGameMeta) -> bool {
        self.title == meta.title
            && self.source == meta.source
            && self.store_id == meta.store_game_id
            && meta.steam_app_id.as_deref().is_none_or(str::is_empty)
    }
}

/// `refreshMissingLocalCovers`: finds sideloaded games with an overlay entry but no
/// `art_cover`/`art_square` (and no store cover on its way). An emulated game without a Steam
/// link is looked for by its exact title when `roms_by_exact_title`, and not at all otherwise.
pub fn refresh_missing_local_covers(paths: &DataPaths, http: &Http, roms_by_exact_title: bool) -> Result<usize> {
    static RUNNING: Mutex<bool> = Mutex::new(false);
    {
        let mut running = RUNNING.lock();
        if *running {
            return Ok(0);
        }
        *running = true;
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            *RUNNING.lock() = false;
        }
    }
    let _reset = Reset;

    let library: heronite_data::models::SideloadLibraryFile = json_store::read(&paths.sideload_library())?;
    let overlay: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let missing: Vec<(&GameInfo, &LocalGameMeta)> = library
        .games
        .iter()
        .filter(|g| g.art_cover.as_deref().unwrap_or("").is_empty() && g.art_square.as_deref().unwrap_or("").is_empty())
        .filter_map(|g| overlay.games.get(&g.app_name).map(|m| (g, m)))
        .filter(|(_, m)| !store_cover_pending(m))
        // A title does not tell a ROM's platform: leave unlinked games to the
        // metadata sources that know it, while there is one.
        .filter(|(_, m)| roms_by_exact_title || !is_unlinked_rom(m))
        // A Playnite ZIP leaves no source path on the sideload entry. Its
        // cover lives in metadata-art, and needs no online lookup.
        .filter(|(g, m)| {
            m.source != Launcher::Playnite.id() || !crate::images::has_metadata_art_of(paths, "sideload", &g.app_name, ArtKind::Cover)
        })
        .collect();
    let api_key = steamgrid_key_if_on(paths);
    let retry_file = paths.store_cache(COVER_RETRIES);
    let old: HashMap<String, CoverRetry> = json_store::read(&retry_file).unwrap_or_else(|e| {
        log::warn!("Reading local cover retry cache: {e:#}");
        HashMap::new()
    });
    if !missing.is_empty() {
        log::info!("Fetching covers for {} local game(s) without artwork", missing.len());
    }

    let retries = Mutex::new(HashMap::new());
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(String, Covers)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4.min(missing.len()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some((game, meta)) = missing.get(i) else { break };
                // A new Steam ID, changed identity, or enabled SteamGridDB
                // must use the real lookup. Do not store API keys or infer
                // anything from their presence during a previous run.
                let mut retry =
                    old.get(&game.app_name).filter(|r| api_key.is_none() && r.matches(meta)).map(|r| r.retry.clone()).unwrap_or_default();
                let covers = fetch_covers(http, api_key.as_deref(), meta, game, is_unlinked_rom(meta), &mut retry);
                if covers.has_cover() {
                    results.lock().push((game.app_name.clone(), covers));
                } else if api_key.is_none() && !retry.is_empty() {
                    retries.lock().insert(game.app_name.clone(), CoverRetry::new(meta, retry));
                }
            });
        }
    });
    let retries = retries.into_inner();
    if retries != old {
        if let Err(e) = json_store::write(&retry_file, &retries) {
            log::warn!("Saving local cover retry cache: {e:#}");
        }
    }

    let results = results.into_inner();
    if results.is_empty() {
        return Ok(0);
    }
    let count = results.len();
    json_store::update_value(&paths.sideload_library(), |doc| {
        let Some(games) = doc.get_mut("games").and_then(Value::as_array_mut) else { return Ok(()) };
        for (app_name, covers) in &results {
            let Some(game) = games.iter_mut().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name)) else { continue };
            if let Some(c) = covers.art_cover.as_deref().filter(|c| !c.is_empty()) {
                game["art_cover"] = Value::String(c.to_owned());
            }
            if let Some(s) = covers.art_square.as_deref().filter(|c| !c.is_empty()) {
                game["art_square"] = Value::String(s.to_owned());
            }
        }
        Ok(())
    })?;
    log::info!("Saved covers for {count} local game(s)");
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap()
    }

    #[test]
    fn a_store_game_whose_server_gives_its_cover_is_not_looked_for_unless_that_failed() {
        let meta = |cover: Option<Value>| {
            let mut m = LocalGameMeta::default();
            if let Some(c) = cover {
                m.extra.insert(heronite_data::art::EXT_COVER_KEY.into(), c);
            }
            m
        };
        assert!(!store_cover_pending(&meta(None)));
        assert!(store_cover_pending(&meta(Some(serde_json::json!({ "url": "http://nas/c.png" })))));
        assert!(store_cover_pending(&meta(Some(serde_json::json!({ "url": "http://nas/c.png", "file": "/c.png" })))));
        assert!(!store_cover_pending(&meta(Some(serde_json::json!({ "url": "http://nas/c.png", "failed": true })))));
    }

    #[test]
    fn an_animated_steamgriddb_background_is_its_webm_and_a_cover_the_picture() {
        let body = serde_json::json!({"data": [
            {"url": "https://cdn2.steamgriddb.com/hero/a.webp", "thumb": "https://cdn2.steamgriddb.com/hero_thumb/a.webm",
             "width": 1920, "height": 620, "style": "alternate"},
            {"url": "https://cdn2.steamgriddb.com/hero/b.png", "thumb": "https://cdn2.steamgriddb.com/hero_thumb/b.jpg",
             "width": 1920, "height": 620, "style": "blurred"}
        ]});
        let images = parse_steamgrid_images(&body, ArtKind::Hero);
        assert!(images[0].animated && !images[1].animated);
        assert_eq!(images[0].image_url, "https://cdn2.steamgriddb.com/hero_thumb/a.webm", "the light WebM, not the big WebP");
        assert_eq!((images[0].width, images[0].height), (0, 0), "the WebM's size is not the WebP's");
        assert_eq!(images[1].image_url, "https://cdn2.steamgriddb.com/hero/b.png");

        let cover = &parse_steamgrid_images(&body, ArtKind::Cover)[0];
        assert!(cover.animated);
        assert_eq!(cover.image_url, "https://cdn2.steamgriddb.com/hero/a.webp", "a cover is the picture itself");
        assert_eq!(cover.thumb_url, "https://cdn2.steamgriddb.com/hero_thumb/a.webm");
        assert_eq!((cover.width, cover.height), (1920, 620));
    }

    /// #527: a search by title takes the hit that is the game, not the first one, and none when
    /// no hit is (an unrelated game's pictures are worse than none).
    #[test]
    fn a_steamgriddb_title_search_takes_only_the_game_of_that_title() {
        let ts = |y: i32| chrono::NaiveDate::from_ymd_opt(y, 6, 1).unwrap().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp();
        let hits = serde_json::json!([
            {"id": 1, "name": "Uniracers", "release_date": ts(1994)},
            {"id": 2, "name": "UNI", "release_date": ts(2019)},
            {"id": 3, "name": "UNI", "release_date": ts(2026)},
        ]);
        let hits = hits.as_array().unwrap();
        let hit = |title: &str, year| steamgrid_title_hit(hits, title, year).map(|g| (g.id, g.matched_by));
        assert_eq!(hit("Uni", Some(2026)), Some((3, MatchedBy::ExactTitle)), "the game of that year");
        assert_eq!(hit("UNI", None), Some((2, MatchedBy::ExactTitle)));
        assert_eq!(hit("UNI", Some(2010)), None, "no hit of its year");
        assert_eq!(hit("Celeste", None), None, "no hit of its name: not the first one");
        assert_eq!(hit("Uniracers Deluxe", None).map(|h| h.0), Some(1), "a name like it is a guess");
        assert_eq!(hit("Uniracers Deluxe", None).map(|h| h.1), Some(MatchedBy::FuzzyTitle));
        assert_eq!(steamgrid_title_hit(&[], "UNI", None), None);

        let found = steamgrid_hits(hits);
        assert_eq!(
            found.iter().map(|h| (h.id.as_deref(), h.year)).collect::<Vec<_>>(),
            [(Some("1"), Some(1994)), (Some("2"), Some(2019)), (Some("3"), Some(2026))]
        );
        assert!(found.iter().all(|h| h.source == "steamgriddb" && h.matched_by.is_none()));
    }

    #[test]
    fn strict_score_accepts_editions_only() {
        assert_eq!(strict_steam_score("Grand Theft Auto V", "Grand Theft Auto V"), 100);
        assert_eq!(strict_steam_score("Batman™ Arkham City", "Batman: Arkham City"), 100);
        assert_eq!(strict_steam_score("Sekiro: Shadows Die Twice", "Sekiro™: Shadows Die Twice - GOTY Edition"), 95);
        assert_eq!(strict_steam_score("Death Stranding", "DEATH STRANDING DIRECTOR'S CUT"), 95);
        assert_eq!(strict_steam_score("God of War", "God of War Ragnarök"), 0);
        assert_eq!(strict_steam_score("Portal", "Portal 2"), 0);
        assert_eq!(strict_steam_score("Hades II", "Hades"), 0);
        assert_eq!(strict_steam_score("Portal", "Portal Soundtrack"), 0);
    }

    #[test]
    fn steam_search_prefers_exact_titles_and_skips_addons() {
        let apps = fixture("steam_searchapps_portal.json");
        let store = fixture("steam_storesearch_portal.json");
        assert_eq!(best_of("Portal", &apps, &store).as_deref(), Some("400"));
        assert_eq!(best_of("Portal 2", &apps, &store).as_deref(), Some("620"));
        assert_eq!(score_steam_name("Portal", "Portal Soundtrack"), 0);
        assert_eq!(score_steam_name("Portal Soundtrack", "Portal Soundtrack"), 100);
        assert_eq!(score_steam_name("Portal", "Portal 2"), 88);
        assert_eq!(score_steam_name("Portal", "The Portal Thing"), 45);
        assert_eq!(score_steam_name("Grand Theft Auto VI", "Grand Theft Auto: Vice City - The Definitive Edition"), 0);
        assert_eq!(score_steam_name("Port", "Portal 2"), 0);
        assert_eq!(score_steam_name("Portal", "The Portals"), 0);
        assert_eq!(title_queries("A_B - C"), ["A B - C", "A B: C"]);
    }
}
