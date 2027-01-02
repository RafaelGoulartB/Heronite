use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::SharedString;
use heronite_data::art::has_cover_source;
use heronite_data::console_theme::WorldAxis;
use heronite_data::organize::Organize;
use heronite_data::text::locale_cmp;
use heronite_data::{CollectionGame, Library};

#[derive(Debug)]
pub(in crate::collection::console) struct Group {
    pub name: SharedString,
    pub count: usize,
    pub art: SharedString,
}

#[derive(Clone, Copy)]
struct Candidate<'a> {
    game: &'a CollectionGame,
    // Prefer usable art in both views, then a cover, then a backdrop.
    art: (bool, bool),
}

/// Count each game once *within* a group. Its copies may legitimately
/// belong to different systems. Collapsing before grouping would lose some.
pub(in crate::collection::console) fn groups(
    axis: WorldAxis,
    copies: &[Arc<CollectionGame>],
    lib: &Library,
    org: &Organize,
    grouped: bool,
    has_stage: impl Fn(&str) -> bool,
) -> Vec<Group> {
    // One candidate per distinct game, with the best art of its copies.
    let mut buckets = HashMap::<String, HashMap<&str, Candidate<'_>>>::new();
    for g in copies {
        let mut id = g.key.as_str();
        if grouped {
            if let Some(first) = lib.copies.get(id).and_then(|c| c.members.first()) {
                id = first;
            }
        }
        let candidate = Candidate { game: g, art: (has_cover_source(g), has_stage(&g.key)) };
        let mut add = |name: String| {
            if name.trim().is_empty() {
                return;
            }
            let entry = buckets.entry(name).or_default().entry(id).or_insert(candidate);
            if (candidate.art, &g.last_played) > (entry.art, &entry.game.last_played) {
                *entry = candidate;
            }
        };
        match axis {
            WorldAxis::Systems => add(org.system_group(g)),
            WorldAxis::Genres => {
                if let Some(meta) = &g.metadata {
                    for genre in &meta.genres {
                        add(genre.clone());
                    }
                }
            }
        }
    }
    // A game with several genres needn't fill the gallery with the same
    // cover. Let small groups choose first since they have fewer options.
    let mut buckets: Vec<_> = buckets.into_iter().collect();
    buckets.sort_by(|(a, ga), (b, gb)| ga.len().cmp(&gb.len()).then_with(|| a.cmp(b)));
    let mut used = HashSet::new();
    let mut groups: Vec<_> = buckets
        .into_iter()
        .filter_map(|(name, games)| {
            let count = games.len();
            let (id, featured) = games.into_iter().max_by_key(|(id, c)| (c.art, !used.contains(id), &c.game.last_played, &c.game.key))?;
            used.insert(id);
            Some(Group { name: name.into(), count, art: featured.game.key.clone().into() })
        })
        .collect();
    groups.sort_by(|a, b| locale_cmp(&a.name, &b.name));
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::{copies, json_store, organize::GameExtras, DataPaths};
    use serde_json::json;

    #[test]
    fn group_counts_use_the_current_source_and_keep_each_systems_copy() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let games: Vec<_> = ["one", "two", "three", "four"]
            .into_iter()
            .map(|name| {
                json!({
                    "runner":"sideload","app_name":name,"title":name,"install":{}
                })
            })
            .collect();
        json_store::write(&paths.sideload_library(), &json!({"games":games})).unwrap();
        json_store::write(
            &paths.metadata(),
            &json!({"games":{
                "sideload:one":{"appName":"one","runner":"sideload","genres":["RPG", "Action", "RPG"]},
                "sideload:two":{"appName":"two","runner":"sideload","genres":["RPG"]},
                "sideload:three":{"appName":"three","runner":"sideload","genres":["RPG", "  "],"coverUrl":"https://example.org/cover.webp"}
            }}),
        )
        .unwrap();
        let mut lib = Library::load(&paths).unwrap();
        lib.copies = copies::groups(
            &lib.games,
            &copies::CopiesFile { links: vec![vec!["sideload_one".into(), "sideload_two".into()]], ..Default::default() },
        );
        let extras = GameExtras {
            systems: HashMap::from([
                ("sideload_one".into(), "PS2".into()),
                ("sideload_two".into(), "Switch".into()),
                ("sideload_three".into(), "PS2".into()),
            ]),
            ..Default::default()
        };
        let org = Organize { extras: Some(&extras), ..Default::default() };
        let build = |axis, games: &[Arc<CollectionGame>], group| groups(axis, games, &lib, &org, group, |k| k == "sideload_three");
        let systems = build(WorldAxis::Systems, &lib.games, true);
        let genres = build(WorldAxis::Genres, &lib.games, true);
        let covers_only = groups(WorldAxis::Genres, &lib.games, &lib, &org, true, |_| false);
        assert_eq!(covers_only.iter().find(|g| g.name.as_ref() == "RPG").unwrap().art.as_ref(), "sideload_three");
        let counts = |v: &[Group]| v.iter().map(|g| (g.name.to_string(), g.count)).collect::<HashMap<_, _>>();
        assert_eq!(counts(&systems)["PS2"], 2);
        assert_eq!(counts(&systems)["Switch"], 1);
        assert_eq!(counts(&genres)["RPG"], 2);
        let diverse = groups(WorldAxis::Genres, &lib.games, &lib, &org, true, |_| true);
        assert_ne!(diverse[0].art, diverse[1].art);
        assert_eq!(genres.len(), 2);
        assert_eq!(genres.iter().find(|g| g.name.as_ref() == "RPG").unwrap().art.as_ref(), "sideload_three");
        assert_eq!(counts(&build(WorldAxis::Genres, &lib.games, false))["RPG"], 3);
        let ps2: Vec<_> = lib.games.iter().filter(|g| org.platform(g) == "PS2").cloned().collect();
        let rpg: Vec<_> = lib.games.iter().filter(|g| super::super::super::sources::has_genre(g, "RPG")).cloned().collect();
        assert_eq!(counts(&build(WorldAxis::Genres, &ps2, true))["RPG"], counts(&build(WorldAxis::Systems, &rpg, true))["PS2"]);
        assert!(build(WorldAxis::Genres, &[], true).is_empty());
    }

    #[test]
    fn combined_pc_and_linux_games_share_a_world_that_opens_with_the_same_games() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let games: Vec<_> = [("native", "linux"), ("proton", "Windows"), ("proton_copy", "linux"), ("mac", "osx"), ("rom", "linux")]
            .into_iter()
            .map(|(name, platform)| json!({"runner":"sideload","app_name":name,"title":name,"install":{"platform":platform}}))
            .collect();
        json_store::write(&paths.sideload_library(), &json!({"games":games})).unwrap();
        let mut lib = Library::load(&paths).unwrap();
        lib.copies = copies::groups(
            &lib.games,
            &copies::CopiesFile { links: vec![vec!["sideload_proton".into(), "sideload_proton_copy".into()]], ..Default::default() },
        );
        let extras = GameExtras { systems: [("sideload_rom".into(), "PS2".into())].into(), ..Default::default() };
        let apart = Organize { extras: Some(&extras), ..Default::default() };
        let combined = Organize { combine_pc_linux: true, ..apart };
        let counts = |org: &Organize| -> Vec<_> {
            groups(WorldAxis::Systems, &lib.games, &lib, org, true, |_| false).into_iter().map(|g| (g.name.to_string(), g.count)).collect()
        };
        let named = |list: &[(&str, usize)]| list.iter().map(|(n, c)| (n.to_string(), *c)).collect::<Vec<_>>();
        assert_eq!(counts(&apart), named(&[("Linux", 2), ("Mac", 1), ("PC", 1), ("PS2", 1)]));
        assert_eq!(counts(&combined), named(&[("Mac", 1), ("PC", 2), ("PS2", 1)]));

        let inside = |org: &Organize, name: &str| -> Vec<_> {
            lib.games.iter().filter(|g| org.in_system(g, name)).map(|g| g.app_name.to_string()).collect()
        };
        assert_eq!(inside(&apart, "PC"), ["proton"]);
        assert_eq!(inside(&combined, "PC"), ["native", "proton", "proton_copy"]);
        assert_eq!(inside(&combined, "Linux"), ["native", "proton_copy"], "a tab saved for Linux keeps its games");
    }
}
