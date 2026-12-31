//! Optional evidence for ambiguous GameDB series, after the game is matched.

use super::*;

const MAX_REQUESTS: usize = 64;
const MAX_MEMBERS: usize = 4096;
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
struct Collection {
    id: u64,
    name: String,
    games: Vec<u64>,
}

impl Collection {
    fn validated(mut self, id: u64) -> Option<Self> {
        if self.id != id || self.name.trim().is_empty() || self.games.is_empty() || self.games.len() > MAX_MEMBERS {
            return None;
        }
        self.games.sort_unstable();
        if self.games[0] == 0 || self.games.windows(2).any(|w| w[0] == w[1]) {
            return None;
        }
        Some(self)
    }

    fn contains(&self, id: u64) -> bool {
        self.games.binary_search(&id).is_ok()
    }
}

// A full cache stops new requests instead of evicting and downloading the
// same IDs again in a bulk import. Never persist membership on game records.
#[derive(Default)]
pub(super) struct Cache {
    rows: BTreeMap<u64, (Instant, Option<Arc<Collection>>)>,
    blocked: Option<Instant>,
    requests: usize,
}

impl Gate {
    fn collection(&mut self, ctx: &SourceContext<'_>, id: u64) -> Option<Arc<Collection>> {
        let cache = &mut self.memberships;
        cache.rows.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(3600));
        if let Some((_, row)) = cache.rows.get(&id) {
            return row.clone();
        }
        if cache.requests >= MAX_REQUESTS || cache.blocked.is_some_and(|until| until > Instant::now()) {
            return None;
        }
        // An optional endpoint failure must not suppress subsequent game details.
        cache.requests += 1;
        let blocked = self.blocked;
        let response = self.json::<Collection>(ctx, &format!("/collections/{id}.json"), MAX_BYTES);
        let Ok(collection) = response else {
            self.memberships.blocked = self.blocked;
            self.blocked = blocked;
            return None;
        };
        let row = collection.and_then(|c| c.validated(id)).map(Arc::new);
        self.memberships.rows.insert(id, (Instant::now(), row.clone()));
        row
    }

    fn parent_series(&mut self, ctx: &SourceContext<'_>, row: &Game) -> Option<String> {
        let candidates = row.collection_candidates()?;
        let mut members = candidates.into_iter().map(|(id, label)| {
            let c = self.collection(ctx, id)?;
            (c.name.trim() == label && c.contains(row.id)).then_some((label, c))
        });
        let (name, parent) = members.next()??;
        for child in members {
            let (_, child) = child?;
            if child.games.len() >= parent.games.len() || !child.games.iter().all(|&id| parent.contains(id)) {
                return None;
            }
        }
        Some(name.to_owned())
    }

    pub(super) fn import_candidate(&mut self, ctx: &SourceContext<'_>, game: &SourceGame, row: &Game, how: MatchedBy) -> MetadataCandidate {
        let platforms = self.platforms(ctx, !row.platforms.is_empty());
        let mut candidate = row.candidate(&game.app_name, &game.runner, how, &platforms);
        if ctx.resolve_gamedb_series && candidate.series_needs_review {
            if let Some(series) = self.parent_series(ctx, row) {
                candidate.metadata.series = Some(series);
                candidate.series_needs_review = false;
            }
        }
        candidate
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{Endpoints, Http};
    use heronite_data::paths::DataPaths;
    use serde_json::{json, Value};

    fn shadowrun() -> Value {
        json!({
            "id":3020, "name":"Shadowrun Returns",
            "collections":[{"id":554,"name":"Shadowrun"},{"id":9846,"name":"Shadowrun Returns"}],
            "franchise":{"id":127,"name":"Shadowrun"}, "franchises":[{"id":127,"name":"Shadowrun"}]
        })
    }

    #[test]
    fn require_unambiguous_names_and_ids_before_any_lookup() {
        for patch in [
            json!({"id":0}),
            json!({"franchise":null,"franchises":[]}),
            json!({"franchise":{"name":"Shadowrun","id":128}}),
            json!({"franchises":[{"id":127,"name":"Shadowrun"},{"id":2,"name":"Other"}]}),
            json!({"franchises":[],"franchise":{"name":"Shadowrun+","id":127}}),
            json!({"collections":[]}),
            json!({"collections":[{"name":"Shadowrun","id":554}]}),
            json!({"collection":{"id":0,"name":"Other"}}),
            json!({"collection":{"name":"Other"}}),
            json!({"collection":{"id":554,"name":"Other"}}),
            json!({"collection":{"id":3,"name":"SHADOWRUN"}}),
            json!({"collection":{"id":3,"name":" "}}),
            json!({"collections":[{"id":554,"name":"Shadowrun"},{"id":2,"name":"A"},{"id":3,"name":"B"},
                                   {"id":4,"name":"C"},{"id":5,"name":"D"}]}),
        ] {
            let mut game = shadowrun();
            game.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
            assert!(serde_json::from_value::<Game>(game).unwrap().collection_candidates().is_none(), "{patch}");
        }
        let mut game = shadowrun();
        game["franchise"] = Value::Null;
        game["franchises"][0]["name"] = json!("SHADOWRUN＋");
        game["collections"][0]["name"] = json!("Shadowrun+");
        assert_eq!(serde_json::from_value::<Game>(game).unwrap().collection_candidates().unwrap()[0], (554, "Shadowrun+"));
    }

    #[test]
    fn only_proper_subsets_including_this_game_confirm_the_series() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let http = Http::new(Endpoints::default());
        let ctx = SourceContext::new(&paths, &http);
        let mut gate = super::super::recovery_tests::offline_gate();
        let seed = |gate: &mut Gate, id, name: &str, games| {
            let row = Collection { id, name: name.into(), games }.validated(id).map(Arc::new);
            gate.memberships.rows.insert(id, (Instant::now(), row));
        };
        seed(&mut gate, 554, "Shadowrun", vec![35842, 3020, 8864]);
        seed(&mut gate, 9846, "Shadowrun Returns", vec![8864, 3020]);
        let mut value = shadowrun();
        for id in [3020, 8864] {
            value["id"] = json!(id);
            let row = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(gate.parent_series(&ctx, &row).as_deref(), Some("Shadowrun"));
        }
        let row = serde_json::from_value(shadowrun()).unwrap();
        for ids in [
            vec![],
            vec![3020, 0],
            vec![3020, 3020],
            vec![8864],
            vec![3020, 99],
            vec![8864, 3020, 35842],
            vec![8864, 3020, 35842, 99],
            (1..=4097).collect(),
        ] {
            seed(&mut gate, 9846, "Shadowrun Returns", ids);
            assert!(gate.parent_series(&ctx, &row).is_none());
        }
        seed(&mut gate, 9846, "Wrong", vec![3020]);
        assert!(gate.parent_series(&ctx, &row).is_none());
        seed(&mut gate, 9846, "Shadowrun Returns", vec![3020]);
        value["collection"] = json!({"id":9,"name":"Another"});
        let third = serde_json::from_value(value).unwrap();
        assert!(gate.parent_series(&ctx, &third).is_none());
        seed(&mut gate, 9, "Another", vec![8864, 99]);
        assert!(gate.parent_series(&ctx, &third).is_none());
        gate.memberships.rows.get_mut(&554).unwrap().0 -= Duration::from_secs(3601);
        assert!(gate.parent_series(&ctx, &row).is_none());
        assert!(!gate.memberships.rows.contains_key(&554));
        gate.memberships.requests = MAX_REQUESTS;
        gate.memberships.blocked = None;
        assert!(gate.collection(&ctx, 554).is_none());
        assert!(gate.memberships.blocked.is_none());
        assert!(gate.collection(&ctx, 9846).is_some());
    }
}
