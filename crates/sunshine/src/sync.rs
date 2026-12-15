use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::api::{Client, Error, Place};
use crate::entry::{marker, Entry};

/// What a sync changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

impl Report {
    pub fn changed(&self) -> bool {
        self.added + self.updated + self.removed > 0
    }
}

fn find(apps: &[Value], id: &str) -> Option<usize> {
    apps.iter().position(|a| marker(a) == Some(id))
}

/// Makes Heronite's applications exactly `wanted` (an id listed twice
/// counts once). Stops at the first error; what was done until then stays.
pub fn sync(client: &Client, wanted: &[Entry]) -> Result<Report, Error> {
    let mut seen = HashSet::new();
    let wanted: Vec<&Entry> = wanted.iter().filter(|e| seen.insert(e.id.as_str())).collect();
    let mut report = Report::default();
    let mut apps = client.apps()?;
    let mut stale = false;

    let existing: HashMap<&str, usize> = {
        let mut m = HashMap::new();
        for (i, a) in apps.iter().enumerate() {
            if let Some(id) = marker(a) {
                m.entry(id).or_insert(i);
            }
        }
        m
    };
    let (present, missing): (Vec<&Entry>, Vec<&Entry>) = wanted.iter().partition(|e| existing.contains_key(e.id.as_str()));
    let to_update: Vec<&Entry> = present.into_iter().filter(|e| !e.matches(&apps[existing[e.id.as_str()]])).collect();

    for e in to_update {
        if stale {
            apps = client.apps()?;
        }
        let Some(i) = find(&apps, &e.id) else { continue };
        let place = Place::of(i, &apps[i]);
        let mut app = apps[i].as_object().cloned().unwrap_or_default();
        e.apply_to(&mut app);
        client.save(&Value::Object(app), Some(&place))?;
        stale = true;
        report.updated += 1;
    }
    for e in missing {
        client.save(&e.to_app(), None)?;
        stale = true;
        report.added += 1;
    }

    if stale {
        apps = client.apps()?;
    }
    let keep: HashSet<&str> = wanted.iter().map(|e| e.id.as_str()).collect();
    let mut kept = HashSet::new();
    let mut doomed: Vec<Place> = apps
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let id = marker(a)?;
            // A second copy of one of ours goes too.
            (!keep.contains(id) || !kept.insert(id)).then(|| Place::of(i, a))
        })
        .collect();
    doomed.sort_unstable_by_key(|p| std::cmp::Reverse(p.index()));
    for place in &doomed {
        client.delete(place)?;
        report.removed += 1;
    }
    Ok(report)
}

/// Removes every application of Heronite's (the integration was turned off).
pub fn remove_all(client: &Client) -> Result<usize, Error> {
    sync(client, &[]).map(|r| r.removed)
}
