//! Free-to-claim giveaways for the offers shelf: Epic Games' public catalog
//! and GamerPower (Steam, GOG and itch.io), keyless, with a one-hour disk
//! cache. Everything here is blocking — call it from worker threads, never
//! from the UI thread.
//!
//! * [`epic`]: the store's own `freeGamesPromotions` endpoint — current and
//!   upcoming free games, with the store URL built from the catalog slug.
//! * [`gamerpower`]: the aggregator feed, filtered down to direct claims on
//!   the official store domains (see that module for the anti-raffle rules).
//! * [`model`]: the shared [`FreeGame`] shelf model and the region table.
//!
//! The claim action itself is deliberately not here: a `FreeGame` carries
//! the official store URL and the app opens it in the user's browser, where
//! their store session already lives.
//!
//! The data layer is ported from Irori (https://github.com/irori-app/irori),
//! crate `irori-extras`, module `discounts` — GPL-3.0-only, the same license
//! as this workspace. The port replaces Irori's async reqwest client with
//! this workspace's blocking ureq one and its global paths with an explicit
//! cache directory parameter.

mod cache;
mod epic;
mod gamerpower;
mod http;
mod model;

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

pub use epic::{epic_free_games, parse_epic_free_games};
pub use gamerpower::{gamerpower_free_games, parse_gamerpower_free_games, verify_free_games_with};
pub use model::{find_region, resolve_region, DealsRegion, FreeGame, FreeStore, DEALS_REGIONS};

/// How long a fetched shelf stays fresh on disk (as in Irori).
pub(crate) const CACHE_TTL: Duration = Duration::from_secs(3600);

/// Fetch Epic's official free games and the Steam/GOG/itch.io freebies in
/// parallel. Active giveaways come before upcoming Epic entries;
/// store+title duplicates are dropped. The second return value names the
/// sources that failed (`"Epic Games"`, `"GamerPower"`), so the caller can
/// show partial data with a warning instead of nothing.
pub fn free_games(cache_dir: &Path, region: &DealsRegion) -> (Vec<FreeGame>, Vec<&'static str>) {
    let (epic, gp) = std::thread::scope(|scope| {
        let e = scope.spawn(|| epic::epic_free_games(cache_dir, region));
        let g = scope.spawn(|| gamerpower::gamerpower_free_games(cache_dir));
        let join = |h: std::thread::ScopedJoinHandle<'_, anyhow::Result<Vec<FreeGame>>>| {
            h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("offers worker panicked")))
        };
        (join(e), join(g))
    });
    let mut combined = Vec::new();
    let mut failed = Vec::new();
    match epic {
        Ok(list) => combined.extend(list),
        Err(e) => {
            log::warn!("free games from Epic: {e:#}");
            failed.push("Epic Games");
        }
    }
    match gp {
        Ok(list) => combined.extend(list),
        Err(e) => {
            log::warn!("free games from GamerPower: {e:#}");
            failed.push("GamerPower");
        }
    }
    combined.sort_by_key(|g| g.upcoming);
    let mut seen = HashSet::new();
    combined.retain(|g| seen.insert((g.store, sort_key(&g.title))));
    (combined, failed)
}

/// Forget the cached feeds in `cache_dir`, so the next [`free_games`]
/// reads the stores again (the shelf's Reload). Downloaded art is kept:
/// it is keyed by game id and stays valid across refreshes.
pub fn clear_cache(cache_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(cache_dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == gamerpower::GAMERPOWER_CACHE_FILE || (name.starts_with("epic-free-") && name.ends_with(".json")) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Download one offer's art (bounded in time and size), for the shelf to
/// cache on disk and show. `None` on any failure: the shelf draws a
/// placeholder instead, art is decoration.
pub fn fetch_art(url: &str) -> Option<Vec<u8>> {
    http::get_bytes(url, Duration::from_secs(10), 4 * 1024 * 1024).ok()
}

/// Normalized title key for deduplicating the shelf: lowercase, the leading
/// English article removed, whitespace collapsed. (Irori's `sort_key` also
/// natural-sorts numbers and Roman numerals for display order; the shelf
/// only needs equality, so this stays small.)
pub fn sort_key(title: &str) -> String {
    let lower = title.trim().to_lowercase();
    let bare = ["the ", "a ", "an "].iter().find_map(|article| lower.strip_prefix(article)).unwrap_or(&lower);
    bare.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_key_normalizes() {
        assert_eq!(sort_key("  The Witcher 3 "), "witcher 3");
        assert_eq!(sort_key("A  Game"), "game");
        assert_eq!(sort_key("Dead Age 2"), "dead age 2");
        assert_eq!(sort_key("An"), "an");
    }
}
