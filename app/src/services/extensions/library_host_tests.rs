use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use futures::channel::mpsc::unbounded;
use heronite_data::library::Library;
use heronite_data::models::LocalGameMeta;
use heronite_data::sideload::{self, SideloadPlatform};
use heronite_data::{json_store, DataPaths};
use heronite_ext::library_host::{GameQuery, GameRecord, LibraryChange, LibraryHost};
use serde_json::{json, Value};

use super::*;

/// A host over `n` made-up games: a third installed, a fifth favourite, a
/// seventh hidden, a quarter with a status, some from an extension's store,
/// some in categories, half with a cover on disk, all with metadata.
fn synthetic_host(dir: &Path, n: usize) -> AppLibraryHost {
    let paths = DataPaths::at(dir);
    let spec = sideload::SideloadSpec {
        app_name: "Base".into(),
        title: "Base".into(),
        executable: "/opt/base/run".into(),
        platform: SideloadPlatform::Linux,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: String::new(),
        command: String::new(),
    };
    sideload::save_games(&paths, &[spec]).unwrap();
    let (tx, _rx) = unbounded();
    let host = AppLibraryHost::new(paths.clone(), tx);
    host.set_library(Arc::new(Library::load(&paths).unwrap()));
    let seed = LibraryChange {
        game_key: "sideload_Base".into(),
        metadata: BTreeMap::from([
            ("description".to_owned(), json!("A game about things.")),
            ("developers".to_owned(), json!(["Quail Works"])),
            ("genres".to_owned(), json!(["Platformer", "Puzzle"])),
            ("series".to_owned(), json!("Base")),
            ("platforms".to_owned(), json!(["Linux"])),
        ]),
        ..Default::default()
    };
    host.write_batch("tester", "Seed", vec![seed]).unwrap();

    let mut lib = Library::load(&paths).unwrap();
    let base = lib.games.iter().find(|g| g.key == "sideload_Base").unwrap().clone();
    let status = lib.statuses.first().map(|s| s.id.clone()).unwrap_or_else(|| "playing".into());
    let cover = dir.join("cover.png");
    std::fs::write(&cover, b"png").unwrap();
    lib.games = (0..n)
        .map(|i| {
            let mut g = (*base).clone();
            g.app_name = format!("g{i}");
            g.key = format!("sideload_g{i}");
            g.title = format!("{} Game {i}", ["Alpha", "beta", "Gamma Quest"][i % 3]);
            g.title_lower = g.title.to_lowercase();
            g.installed = i % 3 == 0;
            g.favourite = i % 5 == 0;
            g.hidden = i % 7 == 0;
            g.status_raw = (i % 4 == 0).then(|| status.clone());
            if let Some(md) = &mut g.metadata {
                Arc::make_mut(md).platforms = vec![if i % 2 == 0 { "Linux" } else { "Windows" }.to_owned()];
            }
            if i % 6 == 0 {
                let mut meta = g.meta.as_deref().cloned().unwrap_or_else(LocalGameMeta::default);
                meta.source = "ext:shop".into();
                g.meta = Some(Arc::new(meta));
            }
            let mut art = g.art.as_deref().cloned().unwrap_or_default();
            art.cover_url = (i % 2 == 0).then(|| format!("file://{}", cover.display()));
            g.art = Some(Arc::new(art));
            Arc::new(g)
        })
        .collect();
    let refs = |m: usize| -> Vec<String> { (0..n).filter(|i| i % m == 0).map(|i| format!("g{i}_sideload")).collect() };
    let (rpg, puzzle) = (refs(9), refs(11));
    json_store::update_value(&paths.store_config(), |v| {
        v["games"]["customCategories"] = json!({ "RPG": rpg, "Puzzle": puzzle });
        Ok(())
    })
    .unwrap();
    for i in (0..n).step_by(13) {
        heronite_data::ratings::set_rating(&paths, &format!("sideload_g{i}"), Some(3)).unwrap();
    }
    host.set_library(Arc::new(lib));
    host
}

/// The filter as it was read off a whole record before paging got cheap:
/// what the record-free one must agree with.
fn record_matches(rec: &GameRecord, filter: &Value) -> bool {
    let Some(f) = filter.as_object() else { return true };
    let flag = |k: &str, v: bool| f.get(k).and_then(Value::as_bool).is_none_or(|want| want == v);
    let text = |k: &str| f.get(k).and_then(Value::as_str);
    flag("installed", rec.installed)
        && flag("favourite", rec.favourite)
        && flag("hidden", rec.hidden)
        && text("status").is_none_or(|s| rec.status.as_deref() == Some(s))
        && text("store").is_none_or(|s| rec.store.eq_ignore_ascii_case(s))
        && text("category").is_none_or(|c| rec.categories.iter().any(|x| x == c))
        && text("platform").is_none_or(|p| rec.platforms.iter().any(|x| x.eq_ignore_ascii_case(p)))
        && text("search").is_none_or(|q| rec.title.to_lowercase().contains(&q.trim().to_lowercase()))
        && f.get("keys").and_then(Value::as_array).is_none_or(|keys| keys.iter().any(|k| k.as_str() == Some(rec.key.as_str())))
}

/// `query` answered the slow way: every game's whole record, filtered, then paged.
fn reference(host: &AppLibraryHost, query: &GameQuery) -> Vec<GameRecord> {
    let lib = host.library().unwrap();
    let (cats, ratings) = (Categories::load(&host.paths), heronite_data::ratings::load(&host.paths));
    let filter = query.filter.clone().unwrap_or(Value::Null);
    lib.games
        .iter()
        .map(|g| host.record(g, &cats, &ratings))
        .filter(|rec| record_matches(rec, &filter))
        .skip(query.offset)
        .take(query.limit.max(1))
        .map(|mut rec| {
            if let Some(projection) = &query.projection {
                project(&mut rec, projection);
            }
            rec
        })
        .collect()
}

fn filters(status: &str) -> Vec<Value> {
    vec![
        Value::Null,
        json!({}),
        json!("not an object"),
        json!({ "installed": true }),
        json!({ "hidden": false }),
        json!({ "hidden": "yes" }),
        json!({ "favourite": true, "hidden": false }),
        json!({ "status": status }),
        json!({ "store": "EXT:SHOP" }),
        json!({ "store": "sideload", "installed": false }),
        json!({ "category": "RPG" }),
        json!({ "category": "Puzzle", "hidden": false }),
        json!({ "category": "None" }),
        json!({ "platform": "linux" }),
        json!({ "search": "  GAMMA quest " }),
        json!({ "search": "" }),
        json!({ "keys": ["sideload_g3", "sideload_g10", 7, "sideload_g20", "nope"] }),
        json!({ "keys": [] }),
        json!({ "keys": "sideload_g3" }),
        json!({ "installed": true, "platform": "Linux", "search": "alpha", "category": "RPG" }),
    ]
}

#[test]
fn a_page_of_games_is_the_slice_of_the_whole_list() {
    let dir = tempfile::tempdir().unwrap();
    let host = synthetic_host(dir.path(), 300);
    let status = host.library().unwrap().games[0].status_raw.clone().unwrap();
    let projections = [None, Some(vec!["status".to_owned(), "categories".to_owned(), "metadata.genres".to_owned()])];
    for filter in filters(&status) {
        for projection in &projections {
            let all =
                GameQuery { filter: Some(filter.clone()), projection: projection.clone(), limit: 10_000, offset: 0, smart_group: None };
            let whole = host.query_games(&all).unwrap();
            assert_eq!(whole, reference(&host, &all), "{filter}");
            let mut paged = Vec::new();
            for offset in (0..300).step_by(17) {
                let page = GameQuery { limit: 17, offset, ..all.clone() };
                let got = host.query_games(&page).unwrap();
                assert_eq!(got, reference(&host, &page), "{filter} at {offset}");
                paged.extend(got);
            }
            assert_eq!(paged, whole, "{filter}");
        }
    }
    // The made-up library gives each filter something to find.
    let count = |f: Value| host.query_games(&GameQuery { filter: Some(f), limit: 10_000, ..Default::default() }).unwrap().len();
    assert_eq!(count(json!({})), 300);
    assert_eq!(count(json!({ "installed": true })), 100);
    assert_eq!(count(json!({ "hidden": false })), 300 - 43);
    assert_eq!(count(json!({ "status": status })), 75);
    assert_eq!(count(json!({ "store": "EXT:SHOP" })), 50);
    assert_eq!(count(json!({ "category": "RPG" })), 34);
    assert_eq!(count(json!({ "platform": "linux" })), 150);
    assert_eq!(count(json!({ "search": "  GAMMA quest " })), 100);
    assert_eq!(count(json!({ "keys": ["sideload_g3", "sideload_g10", 7, "sideload_g20", "nope"] })), 3);
    let first = &host.query_games(&GameQuery::default()).unwrap()[0];
    assert_eq!(
        (first.categories.as_slice(), first.rating, first.cover_path.is_some()),
        (&["Puzzle".to_owned(), "RPG".to_owned()][..], Some(3.), true)
    );
    assert_eq!(first.metadata.get("series"), Some(&json!("Base")));

    // Past the end, and no limit (one game, as before).
    let past = GameQuery { offset: 1_000, ..Default::default() };
    assert!(host.query_games(&past).unwrap().is_empty());
    let none = GameQuery { limit: 0, ..Default::default() };
    assert_eq!(host.query_games(&none).unwrap(), reference(&host, &none));
    assert_eq!(host.query_games(&none).unwrap().len(), 1);
}

/// What reading a whole library in pages of 500 costs. Run by hand:
/// `HERONITE_BENCH_GAMES=40000 cargo test -p heronite --profile quick --bin heronite-rs query_pages_bench -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn query_pages_bench() {
    let n = std::env::var("HERONITE_BENCH_GAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let dir = tempfile::tempdir().unwrap();
    let host = synthetic_host(dir.path(), n);
    for (name, filter) in
        [("none", None), ("installed", Some(json!({ "installed": true }))), ("hidden:false", Some(json!({ "hidden": false })))]
    {
        let started = Instant::now();
        let (mut pages, mut games, mut last) = (0, 0, std::time::Duration::ZERO);
        loop {
            let at = Instant::now();
            let query = GameQuery { filter: filter.clone(), limit: 500, offset: games, ..Default::default() };
            let page = host.query_games(&query).unwrap();
            last = at.elapsed().max(last);
            pages += 1;
            games += page.len();
            if page.len() < 500 {
                break;
            }
        }
        let total = started.elapsed();
        println!(
            "{n} games, filter {name}: {games} read in {pages} pages, {total:?} in all, {:?} a page on average, slowest page {last:?}",
            total / pages
        );
    }
}

/// A host over three games at made-up paths under `dir`: one by its
/// overlay's install folder only (a manual import), one by a remapped
/// executable, one by its store's install path.
fn host_with_paths(dir: &Path) -> AppLibraryHost {
    let host = synthetic_host(dir, 3);
    let mut lib = Library::load(&host.paths).unwrap();
    lib.games = host.library().unwrap().games.clone();
    let at = |rel: &str| dir.join(rel).to_string_lossy().into_owned();
    for (i, g) in lib.games.iter_mut().enumerate() {
        let g = Arc::make_mut(g);
        let mut meta = g.meta.as_deref().cloned().unwrap_or_default();
        meta.remapped_executable = None;
        meta.windows_install_directory = None;
        let game = Arc::make_mut(&mut g.game);
        game.install.executable = None;
        game.install.install_path = None;
        match i {
            0 => meta.windows_install_directory = Some(at("Games/Manual")),
            1 => meta.remapped_executable = Some(at("Games/Remapped/bin/run.exe")),
            _ => game.install.install_path = Some(at("Other/Store")),
        }
        g.meta = Some(Arc::new(meta));
    }
    host.set_library(Arc::new(lib));
    host
}

#[test]
fn install_path_falls_back_to_the_overlay() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_paths(dir.path());
    let page = host.query_games(&GameQuery { projection: Some(vec!["installPath".into()]), ..Default::default() }).unwrap();
    let paths: Vec<_> = page.iter().map(|g| g.install_path.clone().map(PathBuf::from)).collect();
    let at = |rel: &str| Some(dir.path().join(rel));
    assert_eq!(paths, [at("Games/Manual"), at("Games/Remapped/bin/run.exe"), at("Other/Store")]);
}

#[test]
fn games_are_found_by_a_folder_they_are_in() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Games/Remapped/bin")).unwrap();
    let host = host_with_paths(dir.path());
    let found = |rel: &str| host.find_games_by_path(&dir.path().join(rel)).unwrap();
    assert_eq!(found("Games"), ["sideload_g0", "sideload_g1"]);
    assert_eq!(found("Games/Manual"), ["sideload_g0"], "the folder itself, though it does not exist");
    assert_eq!(found("Games/Remapped/bin/run.exe"), ["sideload_g1"]);
    assert_eq!(found(""), ["sideload_g0", "sideload_g1", "sideload_g2"]);
    assert!(found("Games/Man").is_empty(), "a name that only starts the same is another folder");
    assert!(found("Elsewhere").is_empty());
    // A link to the folder finds what is inside it.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path().join("Games"), dir.path().join("link")).unwrap();
        assert_eq!(found("link/Remapped"), ["sideload_g1"]);
    }
}
