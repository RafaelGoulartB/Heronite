use heronite_data::{DataPaths, Library};
use heronite_media::list::{list_screenshots, GameQuery};
use std::path::{Path, PathBuf};

fn fixture() -> Option<DataPaths> {
    let root = std::env::var_os("HERONITE_FIXTURE").map(PathBuf::from).unwrap_or_else(|| "/tmp/heronite-fixture".into());
    root.is_dir().then(|| DataPaths::at(root))
}

fn captures(lib: &Library) -> Option<PathBuf> {
    let dir =
        std::env::var_os("HERONITE_CAPTURES").map(PathBuf::from).or_else(|| lib.settings.screenshots_folder().map(Path::to_path_buf))?;
    dir.is_dir().then_some(dir)
}

#[test]
fn fixture_games_against_the_real_captures_folder() {
    let Some(paths) = fixture() else { return eprintln!("no fixture; skipped") };
    let lib = Library::load(&paths).unwrap();
    let Some(dir) = captures(&lib) else { return eprintln!("no captures folder; skipped") };

    let folders = heronite_media::list::list_game_folders(&dir);
    println!("captures: {} game folders", folders.len());
    let mut matched = Vec::new();
    let mut claimed: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for game in &lib.games {
        let q = GameQuery::from_game(game);
        let r = list_screenshots(&dir, &q);
        if let Some(folder) = &r.matched_folder {
            claimed.entry(folder.clone()).or_default().push(game.title.clone());
            matched.push((game.title.clone(), folder.clone(), r.items.len()));
            assert!(r.items.windows(2).all(|w| w[0].taken_at <= w[1].taken_at));
            assert!(r.items.iter().all(|i| i.path.is_file() && i.id.starts_with(&format!("{folder}/"))));
        }
    }
    println!("games: {}  matched: {}", lib.games.len(), matched.len());
    for (title, folder, n) in &matched {
        println!("  {title:<48} -> {folder:<42} {n:>4} screenshots");
    }
    let unmatched: Vec<_> = folders.iter().filter(|f| !claimed.contains_key(*f)).collect();
    println!("folders with no game: {unmatched:?}");
    for (folder, games) in &claimed {
        if games.len() > 1 {
            println!("  folder {folder:?} claimed by several games: {games:?}");
        }
    }
    let total: usize = matched.iter().map(|m| m.2).sum();
    println!("total screenshots reachable: {total}");
    assert!(!matched.is_empty(), "at least one real game should match a folder");
}
