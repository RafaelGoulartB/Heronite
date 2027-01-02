//! Only Playnite's official Epic plugin and the Epic library cache speak the
//! same AppName namespace. Keep the original records and launch methods.
use std::collections::HashMap;
use std::sync::Arc;

use chrono::DateTime;

use super::joinable;
use crate::library::CollectionGame;
use crate::store_libraries::usable_epic_app_name;

pub(super) fn native_id(game: &CollectionGame) -> Option<&str> {
    (game.native_epic && usable_epic_app_name(&game.app_name)).then_some(&game.app_name)
}

pub(super) fn playnite_id(game: &CollectionGame) -> Option<&str> {
    let meta = game.meta.as_deref()?;
    let id = meta.playnite_epic_app_name.as_deref()?;
    (game.runner == "sideload" && meta.source == "playnite" && usable_epic_app_name(id)).then_some(id)
}

pub(super) fn imports(games: &[Arc<CollectionGame>]) -> HashMap<&str, Option<usize>> {
    let mut imports = HashMap::new();
    for (i, game) in games.iter().enumerate() {
        if let Some(id) = playnite_id(game).filter(|_| joinable(game)) {
            imports.entry(id).and_modify(|entry| *entry = None).or_insert(Some(i));
        }
    }
    imports
}

/// A lifetime counter alone cannot tell which minutes the other launcher
/// also saw. The larger counter is a lower bound. Dated sessions can prove
/// additional time, so also measure the union of their active intervals.
pub(super) fn minutes(a: &CollectionGame, b: &CollectionGame) -> u64 {
    let largest = a.playtime_minutes.max(b.playtime_minutes);
    let mut spans = Vec::new();
    for game in [a, b] {
        let Some(sessions) = &game.sessions else { continue };
        for session in sessions.iter() {
            let (Ok(start), Ok(end)) = (DateTime::parse_from_rfc3339(&session.started_at), DateTime::parse_from_rfc3339(&session.ended_at))
            else {
                continue;
            };
            let start = start.timestamp_millis();
            let active = (session.elapsed_seconds.get() * 1000.0).round() as i64;
            let end = end.timestamp_millis().min(start.saturating_add(active));
            if end > start {
                spans.push((start, end));
            }
        }
    }
    spans.sort_unstable();
    let mut until = i64::MIN;
    let mut millis = 0;
    for (start, end) in spans {
        if end > until {
            millis += end - start.max(until);
            until = end;
        }
    }
    largest.max((millis / 60_000) as u64)
}
