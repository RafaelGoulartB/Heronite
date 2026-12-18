use super::*;

fn setup(games: &[(&str, &[&str], &[&str])]) -> (tempfile::TempDir, DataPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let mut file = MetadataFile::default();
    for (app, developers, genres) in games {
        file.games.insert(
            format!("sideload:{app}"),
            CollectionGameMetadata {
                app_name: app.to_string(),
                runner: "sideload".into(),
                developers: developers.iter().map(|s| s.to_string()).collect(),
                publishers: developers.iter().map(|s| s.to_string()).collect(),
                genres: genres.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
        );
    }
    std::fs::create_dir_all(paths.metadata().parent().unwrap()).unwrap();
    json_store::write(&paths.metadata(), &file).unwrap();
    (dir, paths)
}

fn metadata(paths: &DataPaths, app: &str) -> CollectionGameMetadata {
    json_store::read::<MetadataFile>(&paths.metadata()).unwrap().games[&format!("sideload:{app}")].clone()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn merge_rewrites_every_game_and_remembers_it() {
    let (_d, paths) = setup(&[("a", &["Valve Corporation"], &["RPG"]), ("b", &["Valve", "Hidden Path"], &[]), ("c", &["Bungie"], &[])]);
    let changed = rename(&paths, Field::Company, &strings(&["Valve Corporation", "Valve"]), "Valve").unwrap();
    assert_eq!(changed, 1, "only the game with the other spelling changes");
    let a = metadata(&paths, "a");
    assert_eq!(a.developers, ["Valve"]);
    assert_eq!(a.publishers, ["Valve"], "a company is both");
    assert_eq!(a.genres, ["RPG"], "other fields stay");
    assert_eq!(metadata(&paths, "b").developers, ["Valve", "Hidden Path"]);

    let rules = NamesFile::load(&paths).unwrap().rules();
    assert_eq!(rules, [Rule { field: Field::Company, from: "Valve Corporation".into(), to: Some("Valve".into()) }]);

    let mut fresh = CollectionGameMetadata { developers: strings(&["VALVE CORPORATION", "Valve"]), ..Default::default() };
    assert!(NameRules::load(&paths).apply_metadata(&mut fresh));
    assert_eq!(fresh.developers, ["Valve"], "later downloads follow the rule, repeats dropped");
}

#[test]
fn rules_chain_and_removals() {
    let (_d, paths) = setup(&[("a", &[], &["Role-playing (RPG)"]), ("b", &[], &["RPG", "Indie"])]);
    rename(&paths, Field::Genre, &strings(&["Role-playing (RPG)"]), "RPG").unwrap();
    rename(&paths, Field::Genre, &strings(&["RPG"]), "Role-playing").unwrap();
    assert_eq!(metadata(&paths, "a").genres, ["Role-playing"]);
    assert_eq!(metadata(&paths, "b").genres, ["Role-playing", "Indie"]);
    let file = NamesFile::load(&paths).unwrap();
    assert_eq!(file.renames["genres"]["Role-playing (RPG)"], "Role-playing", "the older rule follows");
    assert_eq!(file.renames["genres"]["RPG"], "Role-playing");

    remove(&paths, Field::Genre, &strings(&["Role-playing"])).unwrap();
    assert!(metadata(&paths, "a").genres.is_empty());
    assert_eq!(metadata(&paths, "b").genres, ["Indie"]);
    let rules = NameRules::load(&paths);
    let mut list = strings(&["Role-playing (RPG)", "Indie"]);
    let mut md = CollectionGameMetadata { genres: list.clone(), ..Default::default() };
    rules.apply_metadata(&mut md);
    list.remove(0);
    assert_eq!(md.genres, list);

    forget(&paths, Field::Genre, "RPG").unwrap();
    assert!(!NamesFile::load(&paths).unwrap().renames["genres"].contains_key("RPG"));
}
