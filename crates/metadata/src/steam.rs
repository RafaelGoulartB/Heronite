//! Steam: store details cache (`steam-details.ts`), the Steam metadata candidate
//! (`fetchSteamMetadata`) and the cached hero (`heroes.ts`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use heronite_data::age_rating::{self, AgeRating, RatingSystem};
use heronite_data::art::{steam_header_image, steam_hero_download_urls, steam_library_cover, steam_library_hero};
use heronite_data::focus::steam_language;
use heronite_data::models::{supported_language_id, CollectionGameMetadata, SupportedLanguage, SupportedLanguages};
use heronite_data::num::JsNum;
use heronite_data::paths::DataPaths;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::Http;
use crate::steam_capsules::{self, Listed, Picture};
use crate::types::{Lookup, SteamHeroCacheResult};
use crate::util::{blank_metadata, clip, local_art_url, now_ms, strip_html, unique_names, unique_names12};

const CACHE_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const MISSING_FOR: Duration = Duration::from_secs(30 * 60);
/// The key of [`SteamState::missing_until`] for [`listed_pictures`].
const PICTURES: &str = "pictures";
/// The same for [`cdn_has`].
const CDN: &str = "cdn";
const PICTURES_RETRY: Duration = Duration::from_secs(5 * 60);

/// `CollectionSteamDetails` + `fetchedAt`, exactly the file Heronite writes
/// (compact JSON, same key order).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SteamAppDetails {
    pub steam_app_id: String,
    pub language: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub short_description: String,
    #[serde(default)]
    pub description_html: String,
    #[serde(default)]
    pub developers: Vec<String>,
    #[serde(default)]
    pub publishers: Vec<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(default)]
    pub store_url: String,
    /// The store's header image. Newer apps keep their art under hashed URLs
    /// that only this field gives (the plain CDN paths are 404).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_image: Option<String>,
    /// `ratings` and `required_age`; `None` in a file written before they
    /// were read, which is then fetched again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_ratings: Option<Vec<AgeRating>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_languages: Option<SupportedLanguages>,
    /// `false` in a file written before the languages were read, which is then
    /// fetched again. Separate from the list, which stays `None` for a game
    /// whose languages Steam does not say.
    #[serde(default)]
    pub languages_read: bool,
    /// `metacritic.score` (0..=100); `None` when the store shows none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metacritic: Option<u32>,
    /// Milliseconds since the epoch (`Date.now()`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<i64>,
}

/// In-process state: negative cache for failed lookups, per-key locks that
/// stand in for the TS `pending` promise map.
#[derive(Default)]
pub struct SteamState {
    missing_until: Mutex<HashMap<String, Instant>>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    missing_heroes: Mutex<HashSet<String>>,
    /// What the store lists for the apps asked in this run.
    pictures: Mutex<HashMap<String, Listed>>,
}

impl SteamState {
    fn lock_for(&self, key: &str) -> Arc<Mutex<()>> {
        let mut m = self.locks.lock();
        if m.len() > 4096 {
            m.retain(|_, v| Arc::strong_count(v) > 1);
        }
        m.entry(key.to_owned()).or_default().clone()
    }
}

fn js_str(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn str_list(v: &Value, key: &str, field: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|i| if field.is_empty() { i.as_str() } else { i.get(field).and_then(Value::as_str) })
                .map(|s| s.trim().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// `mapDetails`: the `data` object of `appdetails` to the cached shape.
pub fn map_details(steam_app_id: &str, language: &str, data: &Value) -> Option<SteamAppDetails> {
    let first = |keys: &[&str]| keys.iter().map(|k| js_str(data, k)).find(|s| !s.is_empty()).unwrap_or_default();
    let description_html = first(&["detailed_description", "about_the_game", "short_description"]).trim().to_owned();
    let short = js_str(data, "short_description");
    if description_html.is_empty() && short.is_empty() {
        return None;
    }
    let features = str_list(data, "categories", "description")
        .into_iter()
        .filter(|n| !n.is_empty() && !n.to_lowercase().starts_with("steam "))
        .collect();
    let raw = |key: &str| -> Vec<String> {
        data.get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default()
    };
    let non_empty = |s: String| (!s.is_empty()).then_some(s);
    Some(SteamAppDetails {
        steam_app_id: steam_app_id.to_owned(),
        language: language.to_owned(),
        name: js_str(data, "name"),
        short_description: short,
        description_html,
        developers: raw("developers"),
        publishers: raw("publishers"),
        genres: str_list(data, "genres", "description").into_iter().filter(|s| !s.is_empty()).collect(),
        features,
        release_date: non_empty(data.get("release_date").map(|r| js_str(r, "date")).unwrap_or_default()),
        website: non_empty(js_str(data, "website")),
        store_url: format!("https://store.steampowered.com/app/{steam_app_id}"),
        header_image: non_empty(js_str(data, "header_image")),
        age_ratings: Some(age_ratings(data)),
        supported_languages: data.get("supported_languages").and_then(Value::as_str).and_then(parse_supported_languages),
        languages_read: true,
        metacritic: data.pointer("/metacritic/score").and_then(Value::as_u64).filter(|s| (1..=100).contains(s)).map(|s| s as u32),
        fetched_at: None,
    })
}

/// Steam separates translated names with commas, marks full audio with an
/// asterisk and includes an explanatory footnote after <br>. Unrecognized names
/// make the set incomplete, but do not erase positively identified languages.
/// Empty or malformed lists and those with no known names remain unknown.
fn parse_supported_languages(value: &str) -> Option<SupportedLanguages> {
    let text = crate::util::html_to_text(Some(value));
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let list = lines.next()?;
    if lines.any(|line| !line.starts_with('*')) {
        return None;
    }
    let mut known: Vec<SupportedLanguage> = Vec::new();
    let mut incomplete = false;
    for label in list.split(',') {
        let label = label.trim();
        let (name, full_audio) = label.strip_suffix('*').map_or((label, false), |name| (name.trim(), true));
        if name.is_empty() || name.contains('*') {
            return None;
        }
        let Some(id) = supported_language_id(name) else {
            incomplete = true;
            continue;
        };
        if let Some(existing) = known.iter_mut().find(|language| language.id == id) {
            existing.full_audio |= full_audio;
        } else {
            known.push(SupportedLanguage { id: id.to_owned(), full_audio });
        }
    }
    known.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    (!known.is_empty()).then_some(SupportedLanguages { known, incomplete })
}

fn age_ratings(data: &Value) -> Vec<AgeRating> {
    let text = |v: Option<&Value>| match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let mut found = Vec::new();
    if let Some(boards) = data.get("ratings").and_then(Value::as_object) {
        let mut keys: Vec<&String> = boards.keys().collect();
        keys.sort_by_key(|k| k.starts_with("steam_"));
        for key in keys {
            let (Some(system), entry) = (RatingSystem::from_steam(key), &boards[key.as_str()]) else { continue };
            let descriptors = entry
                .get("descriptors")
                .and_then(Value::as_str)
                .map(|d| d.split(['\r', '\n']).map(str::to_owned).collect())
                .unwrap_or_default();
            found.extend(AgeRating::new(system, &text(entry.get("rating")), descriptors));
        }
    }
    found.extend(AgeRating::new(RatingSystem::Steam, &text(data.get("required_age")), Vec::new()));
    age_rating::merge([found.as_slice()])
}

fn read_cache(path: &Path) -> Option<SteamAppDetails> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_cache(path: &Path, details: &SteamAppDetails) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec(details)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn fetch_details(http: &Http, steam_app_id: &str, language: &str) -> Lookup<SteamAppDetails> {
    let mut langs = vec![language];
    if language != "english" {
        langs.push("english");
    }
    for lang in langs {
        let url = format!("{}/api/appdetails", http.endpoints.steam_store);
        let resp = http.get(url).query(&[("appids", steam_app_id), ("l", lang)]).timeout_secs(20).send_ok().and_then(|r| r.json::<Value>());
        match resp {
            Ok(body) => {
                let payload = body.get(steam_app_id);
                let ok = payload.and_then(|p| p.get("success")).and_then(Value::as_bool) == Some(true);
                if let (true, Some(data)) = (ok, payload.and_then(|p| p.get("data"))) {
                    if let Some(mapped) = map_details(steam_app_id, lang, data) {
                        return Lookup::Found(mapped);
                    }
                }
            }
            Err(e) => {
                log::warn!("Steam appdetails failed for {steam_app_id} ({lang}): {e}");
                if crate::http::is_unreachable(&e) {
                    return Lookup::Unreachable;
                }
            }
        }
    }
    Lookup::NotFound
}

/// `getSteamAppDetails`: cached for 30 days in
/// `local_library/steam-details/{appId}.{language}.json`; failures are
/// remembered for 30 minutes. `language` is a Heroic code (`pt-BR`, `en`...).
pub fn get_steam_app_details(
    paths: &DataPaths,
    http: &Http,
    state: &SteamState,
    steam_app_id: &str,
    language: Option<&str>,
) -> Option<SteamAppDetails> {
    lookup_steam_app_details(paths, http, state, steam_app_id, language).into_option()
}

/// [`get_steam_app_details`] that also says when Steam could not be reached.
/// An unreachable Steam is not remembered as missing: the next call asks again.
pub(crate) fn lookup_steam_app_details(
    paths: &DataPaths,
    http: &Http,
    state: &SteamState,
    steam_app_id: &str,
    language: Option<&str>,
) -> Lookup<SteamAppDetails> {
    let steam_app_id = steam_app_id.trim();
    if steam_app_id.is_empty() {
        return Lookup::Skipped;
    }
    let language = steam_language(language.unwrap_or(heronite_i18n::current().code()));
    let key = format!("{steam_app_id}:{language}");
    let file = paths.steam_details(steam_app_id, language);
    let fresh = |c: &SteamAppDetails| c.age_ratings.is_some() && c.languages_read && c.fetched_at.is_some_and(|t| now_ms() - t < CACHE_MS);
    let stale_or = |cached: Option<SteamAppDetails>, miss: Lookup<SteamAppDetails>| match cached {
        Some(c) => Lookup::Found(strip_fetched(c)),
        None => miss,
    };

    let cached = read_cache(&file);
    if let Some(c) = cached.as_ref().filter(|c| fresh(c)) {
        return Lookup::Found(strip_fetched(c.clone()));
    }
    let blocked = state.missing_until.lock().get(&key).is_some_and(|t| *t > Instant::now());
    if blocked {
        return stale_or(cached, Lookup::NotFound);
    }

    let lock = state.lock_for(&key);
    let _guard = lock.lock();
    if let Some(c) = read_cache(&file).filter(|c| fresh(c)) {
        return Lookup::Found(strip_fetched(c));
    }
    match fetch_details(http, steam_app_id, language) {
        Lookup::Found(mut fetched) => {
            state.missing_until.lock().remove(&key);
            let mut to_write = fetched.clone();
            to_write.fetched_at = Some(now_ms());
            if let Err(e) = write_cache(&file, &to_write) {
                log::warn!("could not write {}: {e}", file.display());
            }
            fetched.fetched_at = None;
            Lookup::Found(fetched)
        }
        Lookup::Unreachable => stale_or(cached, Lookup::Unreachable),
        miss => {
            state.missing_until.lock().insert(key, Instant::now() + MISSING_FOR);
            stale_or(cached, miss)
        }
    }
}

fn strip_fetched(mut d: SteamAppDetails) -> SteamAppDetails {
    d.fetched_at = None;
    d
}

/// The year in Steam's release date ("10 Oct, 2007", "Nov 2020", "2019").
pub fn year_of_date(date: &str) -> Option<i32> {
    crate::util::re!(r"\b(\d{4})\b").captures_iter(date).last().and_then(|c| c[1].parse().ok()).filter(|y| (1970..=2100).contains(y))
}

/// `steamCdnCover`.
pub fn steam_cdn_cover(steam_app_id: Option<&str>) -> Option<String> {
    steam_app_id.filter(|s| !s.is_empty()).map(steam_library_cover)
}

/// `steamCdnHero`.
pub fn steam_cdn_hero(steam_app_id: Option<&str>) -> Option<String> {
    steam_app_id.filter(|s| !s.is_empty()).map(steam_library_hero)
}

/// `fetchSteamMetadata` from already loaded details.
pub fn metadata_from_details(app_name: &str, runner: &str, steam_app_id: &str, d: &SteamAppDetails) -> CollectionGameMetadata {
    let mut md = blank_metadata(app_name, runner);
    md.steam_app_id = Some(steam_app_id.to_owned());
    md.title = Some(d.name.clone());
    let text = if d.short_description.is_empty() { &d.description_html } else { &d.short_description };
    md.description = clip(Some(&strip_html(Some(text))));
    md.release_date = d.release_date.clone();
    md.developers = unique_names12(d.developers.iter().map(|s| Some(s.as_str())));
    md.publishers = unique_names12(d.publishers.iter().map(|s| Some(s.as_str())));
    md.genres = unique_names12(d.genres.iter().map(|s| Some(s.as_str())));
    md.features = unique_names12(d.features.iter().map(|s| Some(s.as_str())));
    md.websites = unique_names([d.website.as_deref(), Some(d.store_url.as_str())], 3);
    md.cover_url = steam_cdn_cover(Some(steam_app_id));
    md.hero_url = steam_cdn_hero(Some(steam_app_id));
    md.cover_wide_url = d.header_image.clone().or_else(|| Some(heronite_data::art::steam_header_image(steam_app_id)));
    md.age_ratings = d.age_ratings.clone().unwrap_or_default();
    md.supported_languages.clone_from(&d.supported_languages);
    // The Metacritic score the store page shows: the "steam" source of the
    // critic score. No score stays empty (never 0).
    md.critic_score = d.metacritic.map(|s| JsNum(f64::from(s)));
    if let Some(header) = &d.header_image {
        md.extra.insert(HEADER_URL.into(), Value::String(header.clone()));
    }
    md
}

/// Key in a game's metadata (kept in `extra`, so the file stays Heronite's
/// format) for the Steam store header, the cover of last resort.
pub const HEADER_URL: &str = "headerUrl";

pub fn fetch_steam_metadata(
    paths: &DataPaths,
    http: &Http,
    state: &SteamState,
    app_name: &str,
    runner: &str,
    steam_app_id: Option<&str>,
    language: Option<&str>,
) -> Lookup<CollectionGameMetadata> {
    let Some(id) = steam_app_id.filter(|s| !s.is_empty()) else { return Lookup::Skipped };
    lookup_steam_app_details(paths, http, state, id, language).map(|details| {
        let mut md = metadata_from_details(app_name, runner, id, &details);
        settle_pictures(http, state, &mut md, id);
        md
    })
}

/// Puts the real address in each picture `md` has at a plain CDN path of app
/// `steam_app_id`, which is a guess: the one the store lists, or none when
/// there is no such picture (or nobody could say), so that another source's is used.
pub(crate) fn settle_pictures(http: &Http, state: &SteamState, md: &mut CollectionGameMetadata, steam_app_id: &str) {
    let plain = [steam_library_cover(steam_app_id), steam_library_hero(steam_app_id), steam_header_image(steam_app_id)];
    let guess = |value: &Option<String>| plain.iter().position(|p| value.as_deref() == Some(p));
    let values = [&mut md.cover_url, &mut md.hero_url, &mut md.cover_wide_url];
    if values.iter().all(|v| guess(v).is_none()) {
        return;
    }
    let listed = listed_pictures(http, state, steam_app_id);
    let pictures = [&listed.cover, &listed.hero, &listed.header];
    for value in values {
        if let Some(i) = guess(value) {
            *value = address(http, state, pictures[i], &plain[i]).flatten();
        }
    }
}

/// The address of `picture`, `plain` being the app's plain CDN path, which the CDN is asked for
/// when the store did not say. `Some(None)`: there is no picture; `None`: nobody could say.
pub(crate) fn address(http: &Http, state: &SteamState, picture: &Picture, plain: &str) -> Option<Option<String>> {
    match picture {
        Picture::At(url) => Some(Some(url.clone())),
        Picture::Plain => Some(Some(plain.to_owned())),
        Picture::Missing => Some(None),
        Picture::Unknown => cdn_has(http, state, plain).map(|there| there.then(|| plain.to_owned())),
    }
}

/// Whether Steam's CDN has a picture at `url`; `None` when it does not say.
fn cdn_has(http: &Http, state: &SteamState, url: &str) -> Option<bool> {
    // Not waited for once per picture.
    if state.missing_until.lock().get(CDN).is_some_and(|t| *t > Instant::now()) {
        return None;
    }
    let status = http.get(http.route(url).0).timeout_secs(5).send_head(0, |_| true).map(|r| r.status);
    match status {
        Ok(200..=299) => Some(true),
        Ok(403 | 404 | 410) => Some(false),
        other => {
            log::warn!("Steam's CDN did not say whether it has {url}: {other:?}");
            state.missing_until.lock().insert(CDN.to_owned(), Instant::now() + PICTURES_RETRY);
            None
        }
    }
}

/// Where the store lists the pictures of an app (all unknown when it could not say).
fn listed_pictures(http: &Http, state: &SteamState, steam_app_id: &str) -> Listed {
    if let Some(known) = state.pictures.lock().get(steam_app_id) {
        return known.clone();
    }
    // A server that does not answer is not waited for once per game.
    if state.missing_until.lock().get(PICTURES).is_some_and(|t| *t > Instant::now()) {
        return Listed::default();
    }
    match steam_capsules::fetch(http, &[steam_app_id.to_owned()]) {
        Ok(answer) => {
            let listed = answer.into_iter().find(|(id, _)| id == steam_app_id).map(|(_, l)| l).unwrap_or_default();
            state.pictures.lock().insert(steam_app_id.to_owned(), listed.clone());
            listed
        }
        Err(e) => {
            log::warn!("Steam pictures of {steam_app_id}: GetItems failed: {e:#}");
            state.missing_until.lock().insert(PICTURES.to_owned(), Instant::now() + PICTURES_RETRY);
            Listed::default()
        }
    }
}

/// The portrait cover of an app, for a search result.
pub(crate) fn listed_cover(http: &Http, state: &SteamState, steam_app_id: &str) -> Option<String> {
    address(http, state, &listed_pictures(http, state, steam_app_id).cover, &steam_library_cover(steam_app_id)).flatten()
}

fn download_hero(http: &Http, url: &str, dest: &Path) -> bool {
    let resp = match http.get(url).timeout_secs(25).max_bytes(30 * 1024 * 1024).send() {
        Ok(r) => r,
        Err(e) => {
            log::warn!("Steam hero download failed for {url}: {e}");
            return false;
        }
    };
    if resp.status != 200 {
        if resp.status != 404 {
            log::warn!("Steam hero download failed for {url}: HTTP {}", resp.status);
        }
        return false;
    }
    let small = resp.content_length.is_some_and(|l| l > 0 && l < 8000);
    if !resp.content_type.contains("image") || small || resp.body.is_empty() {
        return false;
    }
    let write = || -> std::io::Result<()> {
        if let Some(dir) = dest.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = dest.with_extension("jpg.part");
        fs::write(&tmp, &resp.body)?;
        fs::rename(&tmp, dest)
    };
    write().is_ok()
}

/// `cacheSteamHero`: `local_library/heroes/{appId}.jpg`, trying the Steam CDN
/// hero URLs in order.
pub fn cache_steam_hero(paths: &DataPaths, http: &Http, state: &SteamState, steam_app_id: &str) -> Option<SteamHeroCacheResult> {
    if steam_app_id.is_empty() {
        return None;
    }
    let dest = paths.steam_hero(steam_app_id);
    let result = |from_cache| SteamHeroCacheResult {
        url: local_art_url("heroes", &[&format!("{steam_app_id}.jpg")]),
        path: dest.to_string_lossy().into_owned(),
        from_cache,
    };
    if dest.exists() {
        return Some(result(true));
    }
    if state.missing_heroes.lock().contains(steam_app_id) {
        return None;
    }
    let lock = state.lock_for(&format!("hero:{steam_app_id}"));
    let _guard = lock.lock();
    if dest.exists() {
        return Some(result(true));
    }
    let urls: Vec<String> = http.endpoints.steam_hero_urls.clone().unwrap_or_else(|| steam_hero_download_urls(steam_app_id).to_vec());
    for url in urls {
        if download_hero(http, &url, &dest) {
            state.missing_heroes.lock().remove(steam_app_id);
            return Some(result(false));
        }
    }
    state.missing_heroes.lock().insert(steam_app_id.to_owned());
    None
}

/// `warmSteamHeroes`: caches the missing heroes with two workers.
pub fn warm_steam_heroes(paths: &DataPaths, http: &Http, state: &SteamState, ids: &[String]) {
    let mut seen = HashSet::new();
    let needed: Vec<&String> = ids
        .iter()
        .filter(|id| !id.is_empty() && seen.insert(id.as_str()))
        .filter(|id| !paths.steam_hero(id).exists() && !state.missing_heroes.lock().contains(id.as_str()))
        .collect();
    if needed.is_empty() {
        return;
    }
    log::info!("Caching Steam heroes for {} game(s)", needed.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..2.min(needed.len()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(id) = needed.get(i) else { break };
                cache_steam_hero(paths, http, state, id);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn maps_recorded_appdetails() {
        let body: Value = serde_json::from_str(&fixture("steam_appdetails_400.json")).unwrap();
        assert_eq!(body["400"]["success"], true);
        let d = map_details("400", "english", &body["400"]["data"]).unwrap();
        assert_eq!(d.name, "Portal");
        assert_eq!(d.metacritic, Some(90));
        let languages = d.supported_languages.as_ref().unwrap();
        assert!(!languages.incomplete);
        let languages = &languages.known;
        assert_eq!(languages.len(), 27);
        assert_eq!(languages.iter().filter(|l| l.full_audio).count(), 6);
        assert!(languages.iter().any(|l| l.id == "japanese" && !l.full_audio));
        assert!(languages.iter().any(|l| l.id == "tchinese" && l.full_audio));
        assert!(languages.iter().any(|l| l.id == "schinese" && !l.full_audio));
        let md = metadata_from_details("400", "sideload", "400", &d);
        assert_eq!(md.critic_score, Some(JsNum(90.0)), "the store's Metacritic score is the steam critic score");
        assert_eq!(d.store_url, "https://store.steampowered.com/app/400");
        assert_eq!(d.developers, ["Valve"]);
        assert!(d.genres.iter().any(|g| g == "Action"));
        assert!(!d.short_description.is_empty() && !d.description_html.is_empty());
        assert!(d.features.iter().all(|f| !f.to_lowercase().starts_with("steam ")));
        assert!(d.features.iter().any(|f| f == "Single-player"));
        assert!(d.release_date.is_some());
        let md = metadata_from_details("steam_400", "sideload", "400", &d);
        assert_eq!(md.steam_app_id.as_deref(), Some("400"));
        assert_eq!(md.supported_languages, d.supported_languages);
        assert_eq!(md.cover_url.as_deref(), Some("https://cdn.cloudflare.steamstatic.com/steam/apps/400/library_600x900_2x.jpg"));
        assert_eq!(md.hero_url.as_deref(), Some("https://cdn.cloudflare.steamstatic.com/steam/apps/400/library_hero_2x.jpg"));
        assert!(md.websites.contains(&"https://store.steampowered.com/app/400".to_string()));
        assert!(!md.description.unwrap().contains('<'));
        let header = d.header_image.as_deref().expect("fixture has header_image");
        assert_eq!(md.extra.get(HEADER_URL).and_then(Value::as_str), Some(header));
        let mut ratings: Vec<(String, String)> = md.age_ratings.iter().map(|r| (r.system.clone(), r.rating.clone())).collect();
        ratings.sort();
        assert_eq!(ratings, [("classind".to_string(), "10".to_string()), ("usk".to_string(), "12".to_string())]);
        assert_eq!(md.age_ratings.iter().find(|r| r.system == "classind").unwrap().descriptors, ["Violência"]);
        assert!(map_details("1", "english", &serde_json::json!({"name": "x"})).is_none());
    }

    #[test]
    fn supported_languages_ignore_store_locale_and_preserve_variants() {
        let lists = [
            "English<strong>*</strong>, Japanese, Simplified Chinese, Traditional Chinese, Portuguese - Portugal, Portuguese - Brazil, Spanish - Spain, Spanish - Latin America<br><strong>*</strong>languages with full audio support",
            "英語<strong>*</strong>, 日本語, 中国語（簡体字）, 中国語（繁体字）, ポルトガル語－ポルトガル, ポルトガル語－ブラジル, スペイン語 - スペイン, スペイン語－ラテンアメリカ<br><strong>*</strong>フル音声対応言語",
            "Englisch<strong>*</strong>, Japanisch, Chinesisch (vereinfacht), Chinesisch (traditionell), Portugiesisch – Portugal, Brasilianisches Portugiesisch, Spanisch – Spanien, Spanisch – Lateinamerika<br><strong>*</strong>Sprachen mit vollständiger Audiounterstützung",
            "Inglês<strong>*</strong>, Japonês, Chinês simplificado, Chinês tradicional, Português (Portugal), Português (Brasil), Espanhol (Espanha), Espanhol (América Latina)",
        ];
        let expected = parse_supported_languages(lists[0]).unwrap();
        assert_eq!(
            expected.known.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            ["brazilian", "english", "japanese", "latam", "portuguese", "schinese", "spanish", "tchinese"]
        );
        assert!(expected.known.iter().find(|l| l.id == "english").unwrap().full_audio);
        assert_eq!(expected.known.iter().filter(|l| l.full_audio).count(), 1);
        for list in lists {
            assert_eq!(parse_supported_languages(list), Some(expected.clone()));
        }
        let game_only = parse_supported_languages("Punjabi (Gurmukhi), Punjabi (Shahmukhi)").unwrap();
        assert_eq!(game_only.known.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["gurmukhi", "shahmukhi"]);
        let duplicate = parse_supported_languages(" Japanese, Japanese<strong>*</strong>, English ").unwrap();
        assert_eq!(duplicate.known.len(), 2);
        assert!(duplicate.known.iter().find(|l| l.id == "japanese").unwrap().full_audio);
    }

    #[test]
    fn partial_supported_languages_preserve_positive_matches() {
        let partial = parse_supported_languages("English, fictional, Japanese<strong>*</strong>, English<strong>*</strong>").unwrap();
        assert!(partial.incomplete);
        assert_eq!(partial.known.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["english", "japanese"]);
        assert!(partial.known.iter().all(|l| l.full_audio));
        let complete = parse_supported_languages("Japanese<strong>*</strong>, English<strong>*</strong>").unwrap();
        assert!(!complete.incomplete);
        assert_eq!(complete.known, partial.known);
        let encoded = serde_json::to_value(&complete).unwrap();
        assert!(encoded.get("incomplete").is_none());
        assert_eq!(serde_json::from_value::<SupportedLanguages>(encoded).unwrap(), complete);
        let encoded = serde_json::to_value(&partial).unwrap();
        assert_eq!(encoded["incomplete"], true);
        assert_eq!(serde_json::from_value::<SupportedLanguages>(encoded).unwrap(), partial);
    }

    #[test]
    fn unknown_supported_languages_remain_unknown_in_legacy_and_invalid_data() {
        for value in
            ["", " ", "<br>", "English<br>Japanese", "fictional", "fictional, imaginary", "English,", "English,,Japanese", "English**"]
        {
            assert_eq!(parse_supported_languages(value), None, "{value}");
        }
        let old: SteamAppDetails = serde_json::from_value(serde_json::json!({"steamAppId": "42", "language": "japanese"})).unwrap();
        assert!(old.supported_languages.is_none());
        let metadata: CollectionGameMetadata = serde_json::from_value(serde_json::json!({"appName": "a", "runner": "sideload"})).unwrap();
        assert!(metadata.supported_languages.is_none());
        assert!(serde_json::to_value(metadata).unwrap().get("supportedLanguages").is_none());
        for raw in [serde_json::Value::Null, serde_json::json!(42), serde_json::json!([]), serde_json::json!("")] {
            let d = map_details(
                "42",
                "english",
                &serde_json::json!({"name": "fixture", "short_description": "fixture", "supported_languages": raw}),
            )
            .unwrap();
            assert!(d.supported_languages.is_none());
            assert!(metadata_from_details("a", "sideload", "42", &d).supported_languages.is_none());
        }
    }

    #[test]
    fn age_check_and_descriptors_of_a_mature_game() {
        let data = serde_json::json!({
            "name": "x", "short_description": "y", "required_age": "17",
            "ratings": {"esrb": {"rating": "m", "descriptors": "Blood and Gore\r\nIntense Violence", "required_age": "17"},
                        "oflc": {"rating": "r18"}, "steam_australia": {"rating": "MA15"}, "igrs": {"rating": "BANNED"}},
        });
        let d = map_details("1", "english", &data).unwrap();
        let ratings = d.age_ratings.unwrap();
        let esrb = ratings.iter().find(|r| r.system == "esrb").unwrap();
        assert_eq!((esrb.rating.as_str(), esrb.descriptors.len()), ("M", 2));
        assert_eq!(ratings.iter().find(|r| r.system == "acb").unwrap().rating, "R18+", "the board before Steam's stand-in");
        assert_eq!(ratings.iter().find(|r| r.system == "steam").unwrap().rating, "17");
        assert_eq!(ratings.len(), 3);
    }
}
