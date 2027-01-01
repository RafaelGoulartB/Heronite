//! Candidate pairs for automatic grouping. The caller checks the user's
//! decisions before combining the groups on either side.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::store_of;
use crate::launchers::{galaxy_release, GALAXY_ABSENT_KEY};
use crate::library::CollectionGame;
use crate::steam_owned::title_key;

/// Emulated and browser games, and software, never link by themselves (same rule as Steam twins).
pub(super) fn joinable(game: &CollectionGame) -> bool {
    let browser = game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser"));
    !browser && !game.is_software() && game.launch_kind.as_deref() != Some("emulator")
}

/// A Galaxy integration reports the store's own release key. This is a
/// stronger match than a title (which can be renamed in either library).
pub(super) fn galaxy_store_key(game: &CollectionGame) -> Option<String> {
    let release = game.galaxy_release_key()?;
    let (platform, id) = galaxy_release(release)?;
    match platform {
        "gog" => Some(release.to_string()),
        "epic" => Some(format!("legendary_{id}")),
        "steam" => Some(format!("sideload_steam_{id}")),
        _ => None,
    }
}

pub(super) fn ids(game: &CollectionGame) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(id) = game.metadata.as_deref().and_then(|m| m.igdb_id).map(|n| n.get()).filter(|n| *n >= 1.0) {
        out.push(format!("igdb:{}", id as i64));
    }
    // A link to a Steam page (by hand, or found by name) is metadata: it does not make copies, nor
    // does the id of a record unlinked from Steam (#606).
    let record_id = game
        .metadata
        .as_deref()
        .filter(|m| !crate::library::steam_id_is_a_link(m) && !crate::library::not_on_steam(m))
        .and_then(|m| m.steam_app_id.as_deref());
    let steam = [game.meta.as_deref().and_then(|m| m.steam_app_id.as_deref()), record_id];
    for id in steam.into_iter().flatten().map(str::trim).filter(|s| !s.is_empty()) {
        let id = format!("steam:{id}");
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

pub(super) fn pairs(games: &[Arc<CollectionGame>], index: &HashMap<&str, usize>) -> impl Iterator<Item = (usize, usize)> {
    // Candidates by (title, id); entries of one store sharing a title and id
    // are ambiguous (maybe two editions) and link nothing.
    let mut buckets: HashMap<(String, String), Vec<usize>> = HashMap::new();
    let mut twins = Vec::new();
    let mut mirrors = Vec::new();
    let steam_links = std::cell::OnceCell::new();
    for (i, g) in games.iter().enumerate().filter(|(_, g)| joinable(g)) {
        // Steam also recognizes a unique title without an id and store
        // editions with a known Steam id but a different title.
        if let Some(&steam) = g.steam_copy_key.as_deref().and_then(|key| index.get(key)) {
            twins.push((i, steam));
        }
        if let Some(key) = galaxy_store_key(g) {
            // An unused automatic Steam entry can already have been
            // folded into its store twin by library::steam_joins.
            let target = index.get(key.as_str()).or_else(|| {
                let id = key.strip_prefix("sideload_steam_")?;
                let links = steam_links.get_or_init(|| {
                    games
                        .iter()
                        .enumerate()
                        .filter_map(|(j, g)| Some((g.steam_link.as_ref()?.app_id.as_str(), j)))
                        .collect::<HashMap<_, _>>()
                });
                links.get(id)
            });
            if let Some(&other) = target.filter(|&&j| joinable(&games[j])) {
                mirrors.push((other, i));
                continue;
            }
        }
        let title = title_key(&g.title);
        if title.is_empty() {
            continue;
        }
        for id in ids(g) {
            buckets.entry((title.clone(), id)).or_default().push(i);
        }
    }
    // Test the stores for ambiguity without Galaxy. Even when a platform
    // has no direct import, its mirror must not break a Steam/GOG group.
    let mut bucket_list = Vec::new();
    for bucket in buckets.into_values().filter(|b| b.len() > 1) {
        let (stores, linked): (Vec<_>, Vec<_>) = bucket.into_iter().partition(|&i| games[i].galaxy_release_key().is_none());
        let Some(&first) = stores.first() else { continue };
        let mut seen = HashSet::new();
        if !stores.iter().all(|i| seen.insert(store_of(&games[*i]))) {
            continue;
        }
        mirrors.extend(linked.into_iter().map(|i| (first, i)));
        if stores.len() > 1 {
            bucket_list.push(stores);
        }
    }
    bucket_list.sort();
    mirrors.sort_by_key(|&(store, i)| {
        let mirror = &games[i];
        (mirror.game.rest.contains_key(GALAXY_ABSENT_KEY), !mirror.installed, i, store)
    });
    let direct = bucket_list.into_iter().flat_map(|bucket| {
        let first = bucket[0];
        bucket.into_iter().skip(1).map(move |i| (first, i))
    });
    twins.into_iter().chain(direct).chain(mirrors)
}
