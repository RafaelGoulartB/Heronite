//! Steam, GOG and itch.io giveaways from GamerPower's public feed, filtered
//! down to direct claims on the official stores: third-party key giveaways
//! and points/task/subscription-gated promotions are dropped by a metadata
//! pre-filter, and every remaining claim URL is verified to end up on the
//! store's own domain (GamerPower's `/open/…` links are followed with HEAD
//! requests, at most two hops). Anything that does not verify is dropped
//! silently — that is what lets the shelf promise "zero raffles".
//!
//! Ported from Irori (https://github.com/irori-app/irori), crate
//! `irori-extras`, module `discounts::free` — GPL-3.0-only, the same license
//! as this workspace. The original is async (reqwest + futures); this port
//! is blocking on this workspace's ureq client, with the verification fan-out
//! on scoped threads (the `parallel_map` pattern of `crates/gog/src/api.rs`).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use regex::Regex;
use serde::Deserialize;

use crate::cache::{cache_read, cache_write};
use crate::http::{get_bytes, head_location};
use crate::model::{FreeGame, FreeStore};
use crate::CACHE_TTL;

const GAMERPOWER_URL: &str = "https://www.gamerpower.com/api/filter?platform=steam.gog.itchio&type=game";
pub(crate) const GAMERPOWER_CACHE_FILE: &str = "gamerpower-free-v2.json";
const MAX_GAMERPOWER_BYTES: usize = 2 * 1024 * 1024;
const MAX_GAMERPOWER_VERIFY: usize = 32;
const VERIFY_CONCURRENCY: usize = 6;
const REDIRECT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_REDIRECT_HOPS: usize = 2;
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

static STEAM_APP_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"store\.steampowered\.com/app/(\d+)").expect("valid regex"));

#[derive(Deserialize)]
struct GamerPowerItem {
    id: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    worth: String,
    #[serde(default)]
    image: String,
    #[serde(default)]
    thumbnail: String,
    #[serde(default)]
    platforms: String,
    #[serde(default)]
    end_date: String,
    #[serde(default)]
    open_giveaway_url: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    status: String,
}

fn map_gamerpower_store(platforms: &str) -> Option<FreeStore> {
    let lower = platforms.to_ascii_lowercase();
    if lower.contains("steam") {
        Some(FreeStore::Steam)
    } else if lower.contains("gog") {
        Some(FreeStore::Gog)
    } else if lower.contains("itch") {
        Some(FreeStore::Itch)
    } else {
        None
    }
}

fn strip_suffix_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let split = s.len().checked_sub(suffix.len())?;
    (s.is_char_boundary(split) && s[split..].eq_ignore_ascii_case(suffix)).then(|| s[..split].trim_end())
}

fn clean_gamerpower_title(title: &str) -> String {
    let mut t = title.trim();
    if let Some(stripped) = strip_suffix_ci(t, "giveaway") {
        t = stripped;
    }
    for tag in ["(steam)", "(gog)", "(itch.io)"] {
        if let Some(stripped) = strip_suffix_ci(t, tag) {
            t = stripped;
            break;
        }
    }
    t.trim().to_string()
}

fn extract_steam_id(text: &str) -> Option<String> {
    STEAM_APP_RE.captures(text).and_then(|c| c.get(1)).map(|m| m.as_str().to_string())
}

fn contains_ascii_word(haystack: &str, word: &str) -> bool {
    haystack.split(|c: char| !c.is_ascii_alphanumeric()).any(|tok| tok.eq_ignore_ascii_case(word))
}

fn host_matches_domain(host: &str, domain: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == domain || lower.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.'))
}

/// Whether `raw` is an HTTPS URL (no credentials) on the store's official
/// domain — for GOG and itch.io, any subdomain counts.
pub(crate) fn is_allowed_store_url(store: FreeStore, raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    match store {
        FreeStore::Epic => host.eq_ignore_ascii_case("store.epicgames.com"),
        FreeStore::Steam => host.eq_ignore_ascii_case("store.steampowered.com"),
        FreeStore::Gog => host_matches_domain(host, "gog.com"),
        FreeStore::Itch => host_matches_domain(host, "itch.io"),
    }
}

fn is_gamerpower_redirect_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    (host.eq_ignore_ascii_case("www.gamerpower.com") || host.eq_ignore_ascii_case("gamerpower.com")) && parsed.path().starts_with("/open/")
}

const KEY_TITLE_MARKERS: &[&str] =
    &["key giveaway", "keys giveaway", "(steam) key", "(gog) key", "steam key", "gog key", "game key", "cd key", "product key"];

const GATED_BODY_MARKERS: &[&str] = &[
    "steam key",
    "gog key",
    "game key",
    "cd key",
    "product key",
    "unlock your key",
    "claim a key",
    "claim your key",
    "activate a product",
    "redeem your key",
    "redeem a key",
    "redeem your steam",
    "redeem your gog",
    "alienware",
    "reward points",
    "points required",
    "gleam.io",
    "fanatical",
    "indiegala",
    "lenovo",
    "steelseries",
    "intel gaming",
    "prime gaming",
    "amazon prime",
    "humble bundle",
    "level required",
    "tier required",
    "subscription required",
];

/// Layer-1 metadata pre-filter that drops third-party key giveaways and
/// points/task/subscription-gated promotions before any redirect lookup.
fn is_direct_claim_metadata(item: &GamerPowerItem) -> bool {
    let title_lower = item.title.trim().to_ascii_lowercase();
    if KEY_TITLE_MARKERS.iter().any(|m| title_lower.contains(m)) || title_lower.ends_with(" key") || title_lower.ends_with(" keys") {
        return false;
    }

    let url_lower = item.open_giveaway_url.trim().to_ascii_lowercase();
    if ["-key-giveaway", "-keys-giveaway", "-steam-key", "-gog-key", "-game-key", "-cd-key", "-product-key"]
        .iter()
        .any(|m| url_lower.contains(m))
    {
        return false;
    }

    for text in [&item.description, &item.instructions] {
        let lower = text.to_ascii_lowercase();
        if GATED_BODY_MARKERS.iter().any(|m| lower.contains(m)) || contains_ascii_word(&lower, "arp") {
            return false;
        }
    }

    true
}

/// Parse GamerPower `/api/filter` JSON response for direct Steam, GOG and
/// itch.io full-game giveaways, dropping third-party keys and gated offers.
/// This is only the metadata layer: entries whose claim URL is a GamerPower
/// redirect still need [`verify_free_games_with`] before they are shelf-ready.
pub fn parse_gamerpower_free_games(bytes: &[u8]) -> Result<Vec<FreeGame>> {
    let items: Vec<GamerPowerItem> = serde_json::from_slice(bytes).context("parsing GamerPower giveaways")?;
    let mut out = Vec::new();
    for item in items {
        if !item.status.is_empty() && !item.status.eq_ignore_ascii_case("Active") {
            continue;
        }
        let Some(store) = map_gamerpower_store(&item.platforms) else {
            continue;
        };
        if !is_direct_claim_metadata(&item) {
            continue;
        }
        let claim_url = item.open_giveaway_url.trim().to_string();
        let title = clean_gamerpower_title(&item.title);
        if title.is_empty() || claim_url.is_empty() {
            continue;
        }
        if !is_allowed_store_url(store, &claim_url) && !is_gamerpower_redirect_url(&claim_url) {
            continue;
        }
        let worth = item.worth.trim();
        let original_price = (!worth.is_empty() && !worth.eq_ignore_ascii_case("N/A")).then(|| worth.to_string());
        let ends_at = (!item.end_date.trim().is_empty() && !item.end_date.trim().eq_ignore_ascii_case("N/A"))
            .then(|| item.end_date.trim().to_string());
        let image_url = (!item.image.trim().is_empty())
            .then(|| item.image.trim().to_string())
            .or_else(|| (!item.thumbnail.trim().is_empty()).then(|| item.thumbnail.trim().to_string()));
        let steam_app_id = extract_steam_id(&claim_url)
            .or_else(|| extract_steam_id(&item.description))
            .or_else(|| image_url.as_deref().and_then(extract_steam_id));
        out.push(FreeGame {
            id: format!("gp-{}", item.id),
            title,
            store,
            image_url,
            claim_url,
            original_price,
            ends_at,
            upcoming: false,
            steam_app_id,
            from_gamerpower: true,
        });
    }
    Ok(out)
}

/// Walk a redirect chain one HEAD at a time (at most [`MAX_REDIRECT_HOPS`]
/// hops), following another hop only while `allow_next_hop` accepts the
/// resolved URL. Returns the final URL of the chain, or `None` when any hop
/// fails or does not redirect.
pub(crate) fn resolve_redirect_hops(start_url: &str, allow_next_hop: impl Fn(&str) -> bool) -> Option<String> {
    let mut current = start_url.to_string();
    for hop in 0..MAX_REDIRECT_HOPS {
        let (status, location) = match head_location(&current, REDIRECT_TIMEOUT) {
            Ok(v) => v,
            Err(e) => {
                log::debug!("GamerPower redirect check failed for {current}: {e}");
                return None;
            }
        };
        if !(300..400).contains(&status) {
            log::debug!("GamerPower redirect check for {current} returned non-redirect status {status}");
            return None;
        }
        let location = location?;
        let resolved = url::Url::parse(&current).ok()?.join(location.trim()).ok()?.to_string();
        if hop + 1 < MAX_REDIRECT_HOPS && allow_next_hop(&resolved) {
            current = resolved;
            continue;
        }
        return Some(resolved);
    }
    None
}

fn resolve_gamerpower_redirect(url: &str) -> Option<String> {
    if !is_gamerpower_redirect_url(url) {
        return None;
    }
    resolve_redirect_hops(url, is_gamerpower_redirect_url)
}

/// `f` over `items` on up to `workers` threads, results in item order (the
/// helper of the same name in `crates/gog/src/api.rs`).
fn parallel_map<T: Sync, R: Send>(items: &[T], workers: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<R>>> = Mutex::new(items.iter().map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers.clamp(1, items.len().max(1)) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(item) = items.get(i) else { break };
                let r = f(item);
                results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
            });
        }
    });
    results.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().flatten().collect()
}

/// Keep only the games whose claim URL is on the official store domain,
/// resolving GamerPower redirects through the injected `resolve` (production
/// code passes the HEAD walker; tests pass a local stub). At most
/// [`MAX_GAMERPOWER_VERIFY`] entries are checked, in input order.
pub fn verify_free_games_with(games: Vec<FreeGame>, resolve: impl Fn(&str) -> Option<String> + Sync) -> Vec<FreeGame> {
    let head: Vec<FreeGame> = games.into_iter().take(MAX_GAMERPOWER_VERIFY).collect();
    parallel_map(&head, VERIFY_CONCURRENCY, |game| {
        if is_allowed_store_url(game.store, &game.claim_url) {
            return Some(game.clone());
        }
        let target = resolve(&game.claim_url)?;
        if !is_allowed_store_url(game.store, &target) {
            log::debug!("dropping GamerPower giveaway {} via {target}: outside official store domain", game.id);
            return None;
        }
        let mut game = game.clone();
        if game.store == FreeStore::Steam && game.steam_app_id.is_none() {
            game.steam_app_id = extract_steam_id(&target);
        }
        game.claim_url = target;
        Some(game)
    })
    .into_iter()
    .flatten()
    .collect()
}

/// Steam, GOG and itch.io giveaways, verified against the official store
/// domains, from the disk cache in `cache_dir` while it is younger than an
/// hour.
pub fn gamerpower_free_games(cache_dir: &Path) -> Result<Vec<FreeGame>> {
    let cache = cache_dir.join(GAMERPOWER_CACHE_FILE);
    if let Some(hit) = cache_read::<Vec<FreeGame>>(&cache, CACHE_TTL) {
        return Ok(hit);
    }
    let bytes = get_bytes(GAMERPOWER_URL, FETCH_TIMEOUT, MAX_GAMERPOWER_BYTES)?;
    let parsed = parse_gamerpower_free_games(&bytes)?;
    let games = verify_free_games_with(parsed, resolve_gamerpower_redirect);
    if let Err(e) = cache_write(&cache, &games) {
        log::debug!("caching GamerPower freebies: {e}");
    }
    Ok(games)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    // The parse/filter tests below are ported from Irori's
    // `crates/extras/src/discounts/free_tests.rs` (GPL-3.0).

    #[test]
    fn drops_third_party_key_and_points_giveaways() {
        let payload = r#"[
            {
                "id": 3716,
                "title": "Dwarven Realms (Steam) Key Giveaway",
                "worth": "$9.99",
                "platforms": "PC, Steam",
                "end_date": "N/A",
                "open_giveaway_url": "https://www.gamerpower.com/open/dwarven-realms-steam-key-giveaway",
                "description": "Claim free Steam keys for Dwarven Realms! Please note this Steam Key giveaway requires 10 ARP (Arena Reward Points) to claim a key.",
                "instructions": "1. Log in to your free Alienware account and click the button to unlock your key (10 ARP required).\r\n2. Choose \"activate a Product on Steam\" to redeem your Steam key.",
                "status": "Active"
            },
            {
                "id": 4001,
                "title": "Promo Game (Steam) Giveaway",
                "worth": "$14.99",
                "platforms": "PC, Steam",
                "open_giveaway_url": "https://www.gamerpower.com/open/promo-game-steam-giveaway",
                "description": "Grab a free copy via Fanatical newsletter signup.",
                "instructions": "1. Link your Steam account on Fanatical and redeem your key.",
                "status": "Active"
            },
            {
                "id": 4002,
                "title": "Direct Third-Party Link (Steam) Giveaway",
                "worth": "$9.99",
                "platforms": "PC, Steam",
                "open_giveaway_url": "https://na.alienwarearena.com/giveaways/some-game",
                "description": "Free game.",
                "instructions": "Click to claim.",
                "status": "Active"
            },
            {
                "id": 3860,
                "title": "Dead Age 2 (GOG) Giveaway",
                "worth": "$17.99",
                "platforms": "PC, GOG, DRM-Free",
                "end_date": "2026-11-30 14:40:09",
                "open_giveaway_url": "https://www.gamerpower.com/open/dead-age-2-gog-giveaway",
                "description": "Download Dead Age 2 for free via GOG!",
                "instructions": "1. Visit the GOG home page.\r\n2. Click the Get it Free button.",
                "status": "Active"
            },
            {
                "id": 3865,
                "title": "OUTBREAK BREAKER (itch.io) Giveaway",
                "worth": "$3.99",
                "platforms": "PC, Itch.io, DRM-Free",
                "end_date": "2026-12-02 23:59:00",
                "open_giveaway_url": "https://www.gamerpower.com/open/outbreak-breaker-itch-io-giveaway",
                "description": "Claim OUTBREAK BREAKER for free via itch.io!",
                "instructions": "1. Click Download or Claim on itch.io.",
                "status": "Active"
            }
        ]"#;

        let parsed = parse_gamerpower_free_games(payload.as_bytes()).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "gp-3860");
        assert_eq!(parsed[0].title, "Dead Age 2");
        assert_eq!(parsed[0].store, FreeStore::Gog);
        assert_eq!(parsed[1].id, "gp-3865");
        assert_eq!(parsed[1].title, "OUTBREAK BREAKER");
        assert_eq!(parsed[1].store, FreeStore::Itch);
    }

    #[test]
    fn avoids_false_positives_on_normal_game_titles() {
        let payload = r#"[
            {
                "id": 1,
                "title": "Monkey Island (Steam) Giveaway",
                "platforms": "PC, Steam",
                "open_giveaway_url": "https://www.gamerpower.com/open/monkey-island-steam-giveaway",
                "description": "Grab Monkey Island free on Steam.",
                "instructions": "Click Add to Account on Steam.",
                "status": "Active"
            },
            {
                "id": 2,
                "title": "Warp Drive (GOG) Giveaway",
                "platforms": "PC, GOG",
                "open_giveaway_url": "https://www.gamerpower.com/open/warp-drive-gog-giveaway",
                "description": "Warp through space for free on GOG.",
                "instructions": "Claim on the GOG giveaway banner.",
                "status": "Active"
            },
            {
                "id": 3,
                "title": "KeyWe (itch.io) Giveaway",
                "platforms": "PC, Itch.io",
                "open_giveaway_url": "https://www.gamerpower.com/open/keywe-itch-io-giveaway",
                "description": "A cute postal puzzle game free on itch.io.",
                "instructions": "Download directly via itch.io.",
                "status": "Active"
            },
            {
                "id": 4,
                "title": "The Golden Key (itch.io) Giveaway",
                "platforms": "PC, Itch.io",
                "open_giveaway_url": "https://www.gamerpower.com/open/the-golden-key-itch-io-giveaway",
                "description": "Short adventure free on itch.io.",
                "instructions": "Claim on itch.io.",
                "status": "Active"
            }
        ]"#;

        let parsed = parse_gamerpower_free_games(payload.as_bytes()).unwrap();
        let titles: Vec<&str> = parsed.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["Monkey Island", "Warp Drive", "KeyWe", "The Golden Key"]);
    }

    #[test]
    fn validates_official_store_and_gamerpower_urls() {
        assert!(is_allowed_store_url(FreeStore::Steam, "https://store.steampowered.com/app/12345/"));
        assert!(!is_allowed_store_url(FreeStore::Steam, "https://steampowered.com/app/12345/"));
        assert!(!is_allowed_store_url(FreeStore::Steam, "https://na.alienwarearena.com/giveaways/steam"));
        assert!(!is_allowed_store_url(FreeStore::Steam, "http://store.steampowered.com/app/12345/"));
        assert!(!is_allowed_store_url(FreeStore::Steam, "https://user@store.steampowered.com/app/12345/"));

        assert!(is_allowed_store_url(FreeStore::Gog, "https://www.gog.com/en/game/dead_age_2"));
        assert!(is_allowed_store_url(FreeStore::Gog, "https://gog.com/#giveaway"));
        assert!(!is_allowed_store_url(FreeStore::Gog, "https://evil-gog.com/en/game/dead_age_2"));
        assert!(!is_allowed_store_url(FreeStore::Gog, "https://gog.com.evil.example/en/game/dead_age_2"));

        assert!(is_allowed_store_url(FreeStore::Itch, "https://hallangmallang.itch.io/outbreak-breaker"));
        assert!(is_allowed_store_url(FreeStore::Itch, "https://itch.io/s/12345/free"));
        assert!(!is_allowed_store_url(FreeStore::Itch, "https://notitch.io/game"));

        assert!(is_allowed_store_url(FreeStore::Epic, "https://store.epicgames.com/en-US/p/bread-and-fred"));
        assert!(!is_allowed_store_url(FreeStore::Epic, "https://www.epicgames.com/p/bread-and-fred"));

        assert!(is_gamerpower_redirect_url("https://www.gamerpower.com/open/dead-age-2-gog-giveaway"));
        assert!(is_gamerpower_redirect_url("https://gamerpower.com/open/n-a"));
        assert!(!is_gamerpower_redirect_url("https://www.gamerpower.com/giveaways"));
        assert!(!is_gamerpower_redirect_url("http://www.gamerpower.com/open/dead-age-2-gog-giveaway"));
        assert!(!is_gamerpower_redirect_url("https://evil-gamerpower.com/open/x"));
    }

    /// A real GamerPower `/api/filter` response (captured 2026-12-09): the
    /// Dwarven Realms key giveaway must be filtered out; the three direct
    /// claims stay (redirect verification happens later, not in the parser).
    #[test]
    fn parses_real_fixture() {
        let bytes = include_bytes!("../fixtures/gamerpower-free.json");
        let games = parse_gamerpower_free_games(bytes).unwrap();
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["gp-1302", "gp-3861", "gp-2204"]);
        assert_eq!(games[0].title, "Call of Juarez: Gunslinger");
        assert_eq!(games[0].store, FreeStore::Steam);
        assert_eq!(games[0].original_price.as_deref(), Some("$14.99"));
        assert_eq!(games[0].ends_at.as_deref(), Some("2026-12-11 23:59:00"));
        assert_eq!(games[1].store, FreeStore::Itch);
        assert_eq!(games[2].title, "Dual Chroma: Academy Carols");
        assert_eq!(games[2].ends_at, None);
        assert!(games.iter().all(|g| g.from_gamerpower && !g.upcoming));
    }

    fn free_stub(id: &str, store: FreeStore, claim_url: String) -> FreeGame {
        FreeGame {
            id: id.into(),
            title: format!("Game {id}"),
            store,
            image_url: None,
            claim_url,
            original_price: None,
            ends_at: None,
            upcoming: false,
            steam_app_id: None,
            from_gamerpower: true,
        }
    }

    /// Irori's redirect-verification test, reworked from tokio to a std
    /// thread server on loopback: the resolver walks real HEAD redirects
    /// served by the stub, and anything that does not land on the official
    /// store domain (or does not redirect at all) is dropped.
    #[test]
    fn verify_free_games_resolves_redirects_and_fails_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let served = Arc::new(AtomicUsize::new(0));
        let served_srv = served.clone();

        let server = std::thread::spawn(move || {
            // Expect 7 HEAD requests: gog-ok, steam-ok, hop-1 -> hop-2 (2
            // requests), alienware, error, no-redirect.
            for _ in 0..7 {
                let Ok((mut sock, _)) = listener.accept() else {
                    break;
                };
                served_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.lines().next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("");
                let resp = match path {
                    "/open/gog-ok" => {
                        "HTTP/1.1 301 Moved Permanently\r\nLocation: https://www.gog.com/en/game/dead_age_2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    "/open/steam-ok" => {
                        "HTTP/1.1 301 Moved Permanently\r\nLocation: https://store.steampowered.com/app/54321/Game/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    "/open/hop-1" => {
                        "HTTP/1.1 302 Found\r\nLocation: /open/hop-2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    "/open/hop-2" => {
                        "HTTP/1.1 301 Moved Permanently\r\nLocation: https://dev.itch.io/game\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    "/open/alienware" => {
                        "HTTP/1.1 301 Moved Permanently\r\nLocation: https://na.alienwarearena.com/ucf/show/123\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    "/open/error" => {
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    _ => "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                };
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let games = vec![
            free_stub("gog-ok", FreeStore::Gog, format!("{base}/open/gog-ok")),
            free_stub("steam-direct", FreeStore::Steam, "https://store.steampowered.com/app/999/".into()),
            free_stub("alienware", FreeStore::Steam, format!("{base}/open/alienware")),
            free_stub("steam-ok", FreeStore::Steam, format!("{base}/open/steam-ok")),
            free_stub("error", FreeStore::Gog, format!("{base}/open/error")),
            free_stub("hop", FreeStore::Itch, format!("{base}/open/hop-1")),
            free_stub("no-redirect", FreeStore::Itch, format!("{base}/open/no-redirect")),
        ];

        let base_check = base.clone();
        let verified = verify_free_games_with(games, move |url| resolve_redirect_hops(url, |next| next.starts_with(&base_check)));

        server.join().unwrap();
        assert_eq!(served.load(Ordering::SeqCst), 7);

        let ids: Vec<&str> = verified.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["gog-ok", "steam-direct", "steam-ok", "hop"]);
        assert_eq!(verified[0].claim_url, "https://www.gog.com/en/game/dead_age_2");
        assert_eq!(verified[1].claim_url, "https://store.steampowered.com/app/999/");
        assert_eq!(verified[2].claim_url, "https://store.steampowered.com/app/54321/Game/");
        assert_eq!(verified[2].steam_app_id.as_deref(), Some("54321"));
        assert_eq!(verified[3].claim_url, "https://dev.itch.io/game");
    }
}
