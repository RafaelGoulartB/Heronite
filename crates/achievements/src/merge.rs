//! A fresh read of a source folded into the local copy.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::model::{Achievement, AchievementSet};

/// The merged set and the achievements unlocked since the copy was last
/// written.
pub fn merge(old: Option<&AchievementSet>, mut fresh: AchievementSet, now: DateTime<Utc>) -> (AchievementSet, Vec<Achievement>) {
    let Some(old) = old else { return (fresh, Vec::new()) };
    // By id, the first of each: a set can hold thousands, and a game that
    // runs is read again at every change of its files.
    let mut by_id = HashMap::with_capacity(old.achievements.len());
    for o in &old.achievements {
        by_id.entry(o.id.as_str()).or_insert(o);
    }
    let mut new_unlocks = Vec::new();
    for a in &mut fresh.achievements {
        let before = by_id.get(a.id.as_str()).copied();
        if let Some(o) = before {
            for (key, value) in &o.unknown {
                a.unknown.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        match before {
            Some(o) if o.unlocked => {
                a.unlocked = true;
                a.unlocked_at = earliest(o.unlocked_at, a.unlocked_at);
                a.hardcore |= o.hardcore;
                a.noticed_at = o.noticed_at;
            }
            _ if a.unlocked => {
                a.noticed_at = Some(now);
                // A missing time can be estimated for the history and notices.
                // Keep the event's original time so it cannot trigger a capture.
                new_unlocks.push(a.clone());
                a.unlocked_at = a.unlocked_at.or(Some(now));
            }
            _ => {}
        }
    }
    // Unlocked achievements the source no longer lists stay in the record.
    let listed: HashSet<&str> = fresh.achievements.iter().map(|a| a.id.as_str()).collect();
    let gone: Vec<Achievement> = old.achievements.iter().filter(|o| o.unlocked && !listed.contains(o.id.as_str())).cloned().collect();
    fresh.achievements.extend(gone);
    merge_groups(old, &by_id, &mut fresh);
    if fresh.title.is_none() {
        fresh.title.clone_from(&old.title);
    }
    for (key, value) in &old.unknown {
        fresh.unknown.entry(key.clone()).or_insert_with(|| value.clone());
    }
    (fresh, new_unlocks)
}

/// How far before a session's start an unlock still counts as made in it
/// (a game that writes its files late, a clock a little off).
pub const SESSION_SLACK: chrono::Duration = chrono::Duration::minutes(2);

/// [`merge`] for a read made while the game runs (the session started at
/// `since`): only what was unlocked in the session is new.
pub fn merge_live(
    old: Option<&AchievementSet>,
    mut fresh: AchievementSet,
    now: DateTime<Utc>,
    since: DateTime<Utc>,
) -> (AchievementSet, Vec<Achievement>) {
    let cutoff = since - SESSION_SLACK;
    if old.is_some() {
        let (merged, new) = merge(old, fresh, now);
        return (merged, new.into_iter().filter(|a| a.unlocked_at.or(a.noticed_at).is_some_and(|t| t >= cutoff)).collect());
    }
    // Without times nothing tells a first read's unlocks apart: history.
    let mut new = Vec::new();
    for a in fresh.achievements.iter_mut().filter(|a| a.unlocked && a.unlocked_at.is_some_and(|t| t >= cutoff)) {
        a.noticed_at = Some(now);
        new.push(a.clone());
    }
    (fresh, new)
}

fn merge_groups(old: &AchievementSet, by_id: &HashMap<&str, &Achievement>, fresh: &mut AchievementSet) {
    if fresh.groups.is_empty() {
        fresh.groups.clone_from(&old.groups);
        for a in fresh.achievements.iter_mut().filter(|a| a.group.is_none()) {
            a.group = by_id.get(a.id.as_str()).and_then(|o| o.group.clone());
        }
        return;
    }
    for g in &mut fresh.groups {
        let Some(before) = old.groups.iter().find(|o| o.id == g.id) else { continue };
        g.dlc_app_id = g.dlc_app_id.or(before.dlc_app_id);
        for (key, value) in &before.unknown {
            g.unknown.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
}

fn earliest(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AchievementGroup, Source};
    use chrono::TimeZone;

    fn at(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, day, 12, 0, 0).unwrap()
    }

    fn a(id: &str, day: Option<u32>) -> Achievement {
        Achievement { id: id.into(), name: id.into(), unlocked: day.is_some(), unlocked_at: day.map(at), ..Default::default() }
    }

    fn set(items: Vec<Achievement>) -> AchievementSet {
        AchievementSet {
            source: Source::Gog,
            external_id: "1".into(),
            title: None,
            fetched_at: at(1),
            lang: None,
            achievements: items,
            groups: Vec::new(),
            unknown: Default::default(),
        }
    }

    #[test]
    fn new_unlocks_are_reported_and_stamped() {
        let old = set(vec![a("x", Some(3)), a("y", None)]);
        let (merged, new) = merge(Some(&old), set(vec![a("x", Some(3)), a("y", Some(19))]), at(20));
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].id, "y");
        assert_eq!(merged.achievements[1].noticed_at, Some(at(20)));
        assert_eq!(merged.achievements[0].noticed_at, None);
    }

    #[test]
    fn unlocks_are_never_taken_back() {
        let mut old_x = a("x", Some(3));
        old_x.hardcore = true;
        old_x.noticed_at = Some(at(3));
        let old = set(vec![old_x, a("gone", Some(4)), a("locked-gone", None)]);
        let (merged, new) = merge(Some(&old), set(vec![a("x", None)]), at(20));
        assert!(new.is_empty());
        let x = &merged.achievements[0];
        assert!(x.unlocked && x.hardcore);
        assert_eq!((x.unlocked_at, x.noticed_at), (Some(at(3)), Some(at(3))));
        let ids: Vec<_> = merged.achievements.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["x", "gone"]);
    }

    #[test]
    fn the_earliest_time_wins() {
        let old = set(vec![a("x", Some(9)), a("y", Some(2))]);
        let mut late_y = a("y", Some(8));
        late_y.unlocked_at = None;
        let (merged, _) = merge(Some(&old), set(vec![a("x", Some(5)), late_y]), at(20));
        assert_eq!(merged.achievements[0].unlocked_at, Some(at(5)));
        assert_eq!(merged.achievements[1].unlocked_at, Some(at(2)));
    }

    #[test]
    fn unknown_fields_survive_refresh_for_locked_and_unlocked_achievements() {
        let mut old = set(vec![a("locked", None), a("unlocked", Some(3)), a("gone", Some(4))]);
        old.unknown.insert("futureSet".into(), serde_json::json!({"version": 2}));
        for item in &mut old.achievements {
            item.unknown.insert("futureAchievement".into(), serde_json::json!([item.id]));
        }
        let mut fresh = set(vec![a("locked", None), a("unlocked", None)]);
        fresh.achievements[0].unknown.insert("futureAchievement".into(), serde_json::json!("updated"));
        let (merged, new) = merge(Some(&old), fresh, at(20));
        assert!(new.is_empty());
        assert_eq!(merged.unknown, old.unknown);
        assert_eq!(merged.achievements[0].unknown["futureAchievement"], "updated");
        assert_eq!(merged.achievements[1].unknown, old.achievements[1].unknown);
        assert_eq!(merged.achievements[2], old.achievements[2]);
    }
    fn in_group(id: &str, day: Option<u32>, group: &str) -> Achievement {
        Achievement { group: Some(group.into()), ..a(id, day) }
    }

    fn group(id: &str, name: &str, order: i64, dlc: Option<u32>) -> AchievementGroup {
        AchievementGroup { id: id.into(), name: name.into(), order: Some(order), dlc_app_id: dlc, ..Default::default() }
    }

    #[test]
    fn renamed_reordered_and_moved_groups_keep_the_history() {
        let mut old = set(vec![in_group("x", Some(2), "1"), in_group("y", None, "2"), in_group("z", Some(5), "2")]);
        old.groups = vec![group("1", "Single Player", 0, Some(0)), group("2", "Co-op", 1, Some(0))];
        let mut fresh = set(vec![in_group("x", None, "1"), in_group("y", None, "2"), in_group("z", None, "1")]);
        fresh.groups = vec![group("2", "Cooperative", 0, Some(0)), group("1", "Story", 1, Some(0))];
        let (merged, new) = merge(Some(&old), fresh, at(20));
        assert!(new.is_empty());
        let view: Vec<_> = merged.achievements.iter().map(|a| (a.id.as_str(), a.group.as_deref(), a.unlocked_at)).collect();
        assert_eq!(view, [("x", Some("1"), Some(at(2))), ("y", Some("2"), None), ("z", Some("1"), Some(at(5)))]);
        let names: Vec<_> = merged.groups.iter().map(|g| (g.id.as_str(), g.name.as_str())).collect();
        assert_eq!(names, [("2", "Cooperative"), ("1", "Story")]);
        assert_eq!(merged.achievements.len(), 3, "no duplicates");
    }

    #[test]
    fn a_live_read_only_announces_what_the_session_unlocked() {
        let old = set(vec![a("old", None), a("y", None), a("kept", Some(2))]);
        let fresh = set(vec![a("old", Some(5)), a("y", Some(19)), a("kept", Some(2))]);
        let (merged, new) = merge_live(Some(&old), fresh, at(20), at(19));
        assert_eq!(new.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["y"]);
        assert!(merged.achievements.iter().all(|a| a.unlocked));
    }

    #[test]
    fn a_first_live_read_announces_only_the_sessions_unlocks() {
        let fresh =
            set(vec![a("before", Some(3)), a("now", Some(19)), a("locked", None), Achievement { unlocked: true, ..a("no-time", None) }]);
        let (merged, new) = merge_live(None, fresh, at(20), at(19));
        assert_eq!(new.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["now"]);
        let noticed: Vec<_> = merged.achievements.iter().filter(|a| a.noticed_at.is_some()).map(|a| a.id.as_str()).collect();
        assert_eq!(noticed, ["now"]);
        assert_eq!(merged.achievements[3].unlocked_at, None);
    }

    #[test]
    fn an_undated_unlock_can_still_be_announced_but_has_no_capture_time() {
        let old = set(vec![a("a", None)]);
        let fresh = set(vec![Achievement { unlocked: true, ..a("a", None) }]);
        let (merged, new) = merge_live(Some(&old), fresh, at(20), at(19));
        assert_eq!(merged.achievements[0].unlocked_at, Some(at(20)));
        assert_eq!((new[0].noticed_at, new[0].unlocked_at), (Some(at(20)), None));
    }
}
