use std::collections::BTreeMap;

use futures::channel::mpsc::unbounded;
use heronite_data::library::Library;
use heronite_ext::store_sync::{DownloadAuth, StoreGameEntry, StoreLaunchKind};

use super::*;

const EXT: &str = "romm-ext";

fn host() -> (tempfile::TempDir, AppLibraryHost, futures::channel::mpsc::UnboundedReceiver<ExtAppAction>) {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let (tx, rx) = unbounded();
    (dir, AppLibraryHost::new(paths, tx), rx)
}

fn entry(id: &str, cover: Option<&str>, cover_url: Option<&str>) -> StoreGameEntry {
    StoreGameEntry {
        store_game_id: id.into(),
        title: format!("Game {id}"),
        installed: true,
        install_path: None,
        playtime_mins: None,
        last_played: None,
        cover_url: cover_url.map(str::to_owned),
        cover: cover.map(|url| StoreCover {
            url: url.into(),
            auth: Some(DownloadAuth { secret: "token".into(), header: None, scheme: Some("Bearer".into()) }),
        }),
        platform: None,
        launch: StoreLaunchKind::Uri { uri: format!("romm://play/{id}") },
        install_plan: None,
        extra: BTreeMap::new(),
    }
}

fn meta(host: &AppLibraryHost, id: &str) -> LocalGameMeta {
    let metas: LocalMetaFile = json_store::read(&host.paths.local_meta()).unwrap();
    metas.games[&heronite_ext::ext_store_app_name("romm", id)].clone()
}

fn art(host: &AppLibraryHost, id: &str) -> Option<String> {
    let key = format!("sideload_{}", heronite_ext::ext_store_app_name("romm", id));
    Library::load(&host.paths).unwrap().get(&key).unwrap().game.art_square.clone()
}

/// What the worker does for `id`, its file written by hand in place of the server's.
fn fetch_by_hand(host: &AppLibraryHost, id: &str) -> PathBuf {
    let w = wanted(&host.paths, |e| e == EXT).unwrap().into_iter().find(|w| w.app_name.ends_with(&meta(host, id).app_name)).unwrap();
    std::fs::create_dir_all(&w.dir).unwrap();
    let file = w.dir.join(format!("{}.png", w.stem));
    std::fs::write(&file, b"\x89PNG\r\n\x1a\n").unwrap();
    let (tx, _rx) = unbounded();
    write_fetched(
        &host.paths,
        &tx,
        &[Fetched { app_name: w.app_name, url: w.cover.url, file: file.clone(), dir: w.dir, cover_url: w.cover_url }],
        &[],
    );
    file
}

#[test]
fn a_sync_notes_the_cover_and_its_secret_s_name_and_the_fetched_file_becomes_the_art() {
    let (_d, host, _rx) = host();
    let url = "http://100.101.102.103:8080/covers/1.png?t=abc";
    host.write_store_games(
        EXT,
        "romm",
        vec![entry("1", Some(url), Some("https://cdn.example.org/1.jpg")), entry("2", None, Some("https://cdn.example.org/2.jpg"))],
    )
    .unwrap();
    let record = meta(&host, "1").extra[EXT_COVER_KEY].clone();
    assert_eq!(
        record,
        json!({ "url": url, "auth": { "secret": "token", "scheme": "Bearer" }, "coverUrl": "https://cdn.example.org/1.jpg" }),
        "the secret's name, never a value"
    );
    assert_eq!(art(&host, "1").as_deref(), Some(""), "with a cover, coverUrl is not used");
    assert_eq!(art(&host, "2").as_deref(), Some("https://cdn.example.org/2.jpg#heronite-extension"), "public addresses only");
    assert!(!meta(&host, "2").extra.contains_key(EXT_COVER_KEY));

    let pending = wanted(&host.paths, |e| e == EXT).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].dir, host.paths.root.join("extensions/data").join(EXT).join(COVERS_DIR));
    assert!(wanted(&host.paths, |e| e == "another").unwrap().is_empty());
    let (tx, _rx) = unbounded();
    write_fetched(&host.paths, &tx, &[], &[(pending[0].app_name.clone(), url.to_owned())]);
    assert_eq!(meta(&host, "1").extra[EXT_COVER_KEY]["failed"], true);
    assert!(wanted(&host.paths, |e| e == EXT).unwrap().is_empty(), "a failure waits for the next sync");
    host.write_store_games(EXT, "romm", vec![entry("1", Some(url), Some("https://cdn.example.org/1.jpg"))]).unwrap();
    assert!(meta(&host, "1").extra[EXT_COVER_KEY].get("failed").is_none(), "the sync clears it");

    let file = fetch_by_hand(&host, "1");
    assert_eq!(fetched_file(&meta(&host, "1")), Some(file.to_string_lossy().into_owned()));
    assert_eq!(art(&host, "1"), Some(file.to_string_lossy().into_owned()));
    assert!(wanted(&host.paths, |e| e == EXT).unwrap().is_empty(), "fetched once");

    // The same address again: still fetched. Another one: fetched again, the earlier file goes.
    host.write_store_games(EXT, "romm", vec![entry("1", Some(url), None)]).unwrap();
    assert_eq!(fetched_file(&meta(&host, "1")), Some(file.to_string_lossy().into_owned()));
    assert!(wanted(&host.paths, |e| e == EXT).unwrap().is_empty());
    host.write_store_games(EXT, "romm", vec![entry("1", Some("http://100.101.102.103:8080/covers/1-v2.png"), None)]).unwrap();
    assert_eq!(fetched_file(&meta(&host, "1")), None);
    let newer = fetch_by_hand(&host, "1");
    assert_ne!(newer, file);
    assert!(!file.exists() && newer.exists());
    assert_eq!(art(&host, "1"), Some(newer.to_string_lossy().into_owned()));

    // No cover any more: its file goes. A game removed by its store: its file goes.
    host.write_store_games(EXT, "romm", vec![entry("1", None, None)]).unwrap();
    assert!(!newer.exists());
    host.write_store_games(EXT, "romm", vec![entry("1", Some(url), None)]).unwrap();
    let again = fetch_by_hand(&host, "1");
    assert_eq!(host.delete_owned_games(EXT, &["1".into()]).unwrap(), 1);
    assert!(!again.exists());
}

#[test]
fn the_fetched_cover_never_replaces_art_the_user_chose() {
    let (_d, host, _rx) = host();
    host.write_store_games(EXT, "romm", vec![entry("1", Some("http://nas.lan:8080/c/1.png"), None)]).unwrap();
    // The user's own picture, set in the game's settings.
    json_store::update_value(&host.paths.sideload_library(), |doc| {
        doc["games"][0]["art_square"] = json!("/home/me/Pictures/mine.png");
        Ok(())
    })
    .unwrap();
    let file = fetch_by_hand(&host, "1");
    assert_eq!(art(&host, "1").as_deref(), Some("/home/me/Pictures/mine.png"));
    assert_eq!(fetched_file(&meta(&host, "1")), Some(file.to_string_lossy().into_owned()), "noted, not shown");

    let f = |cover_url: Option<&str>| Fetched {
        app_name: "a".into(),
        url: "http://nas/c.png".into(),
        file: PathBuf::from("/data/extensions/data/x/covers/a-1.png"),
        dir: PathBuf::from("/data/extensions/data/x/covers"),
        cover_url: cover_url.map(str::to_owned),
    };
    assert!(is_store_art("", &f(None)));
    assert!(is_store_art("/data/extensions/data/x/covers/a-0.png", &f(None)));
    assert!(is_store_art("https://cdn/c.jpg#heronite-extension", &f(Some("https://cdn/c.jpg"))));
    assert!(is_store_art("https://cdn/c.jpg", &f(Some("https://cdn/c.jpg"))));
    assert!(!is_store_art("https://cdn/other.jpg", &f(Some("https://cdn/c.jpg"))));
    assert!(!is_store_art("/home/me/Pictures/mine.png", &f(None)));
}

#[test]
fn only_a_file_of_a_covers_folder_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let covers = dir.path().join(COVERS_DIR);
    std::fs::create_dir_all(&covers).unwrap();
    let (ours, other) = (covers.join("a-1.png"), dir.path().join("a-1.png"));
    std::fs::write(&ours, b"x").unwrap();
    std::fs::write(&other, b"x").unwrap();
    remove_files(&[ours.to_string_lossy().into_owned(), other.to_string_lossy().into_owned(), covers.to_string_lossy().into_owned()]);
    assert!(!ours.exists() && other.exists() && covers.is_dir());
}
