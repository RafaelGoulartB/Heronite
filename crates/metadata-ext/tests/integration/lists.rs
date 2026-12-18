use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::support::{endpoints, fixture, Resp, Server};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_metadata::*;
use heronite_metadata_ext::index::{self, IndexError};
use heronite_metadata_ext::lists::{self, ListError, Lists, Origin};
use heronite_metadata_ext::manifest::Manifest;
use heronite_metadata_ext::InstallOutcome;
use parking_lot::Mutex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const LIST: &str = "https://lists.example.org/index.json";
const FILES: &str = "https://lists.example.org/ext/";

fn repo_extensions() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sources")
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn list_json() -> Value {
    let text = std::fs::read_to_string(repo_extensions().join("index.json")).unwrap();
    let mut v: Value = serde_json::from_str(&text).unwrap();
    for e in v["extensions"].as_array_mut().unwrap() {
        let id = e["id"].as_str().unwrap().to_owned();
        for file in ["source.toml", "source.js"] {
            e["files"][file]["url"] = json!(format!("{FILES}{id}/{file}"));
        }
    }
    v
}

fn entry_mut<'a>(list: &'a mut Value, id: &str) -> &'a mut Value {
    list["extensions"].as_array_mut().unwrap().iter_mut().find(|e| e["id"] == id).unwrap()
}

#[test]
fn the_committed_list_matches_the_folders() {
    let text = std::fs::read(repo_extensions().join("index.json")).unwrap();
    let list = index::parse(&text).expect("the official sources' list reads");
    let raw: Value = serde_json::from_slice(&text).unwrap();
    assert_eq!(raw["type"], "metadata", "the committed list says what it holds");
    let mut folders: Vec<PathBuf> =
        std::fs::read_dir(repo_extensions()).unwrap().flatten().map(|e| e.path()).filter(|p| p.join("source.toml").is_file()).collect();
    folders.sort();
    let ids: Vec<String> = folders.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    let listed: Vec<&str> = list.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(listed, ids, "one entry per folder, in order: rebuild it with heronite-addons' scripts/addons.py mirror");
    for (dir, entry) in folders.iter().zip(&list.entries) {
        let toml = std::fs::read(dir.join("source.toml")).unwrap();
        let js = std::fs::read(dir.join("source.js")).unwrap();
        let m = Manifest::parse(std::str::from_utf8(&toml).unwrap()).unwrap();
        let stale = format!("{} is out of date: rebuild it with heronite-addons' scripts/addons.py mirror", entry.id);
        assert_eq!(entry.version, m.version, "{stale}");
        assert_eq!((entry.manifest.sha256.as_str(), entry.manifest.size), (sha(&toml).as_str(), toml.len() as u64), "{stale}");
        assert_eq!((entry.script.sha256.as_str(), entry.script.size), (sha(&js).as_str(), js.len() as u64), "{stale}");
        assert_eq!(entry.fields, m.provides, "{stale}");
        assert_eq!(entry.hosts, m.network.hosts.iter().map(|h| h.text()).collect::<Vec<_>>(), "{stale}");
        assert_eq!((entry.kind, entry.adult, &entry.name), (m.kind, m.adult, &m.name), "{stale}");
        assert_eq!(entry.id_example, m.id_example, "{stale}");
        assert!(entry.manifest.url.starts_with("https://raw.githubusercontent.com/"), "{stale}");
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    _server: Server,
    svc: MetadataService,
    list: Arc<Mutex<Value>>,
    _files: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
    lists: Lists,
}

fn write(path: &Path, v: Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    json_store::write(path, &v).unwrap();
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let games = json!({
        "portal2": {"appName": "portal2", "runner": "sideload", "title": "Portal 2", "playniteId": "", "source": "manual", "launchKind": "executable"},
    });
    write(&paths.local_meta(), json!({ "games": games }));
    write(&paths.collection_settings(), json!({"metadata": {}}));
    let list = Arc::new(Mutex::new(list_json()));
    let files: Arc<Mutex<Vec<(String, Vec<u8>)>>> = Arc::default();
    let (served, swapped) = (list.clone(), files.clone());
    let server = Server::start(move |req| {
        let path = req.path();
        if path == "/lists.example.org/index.json" || path == "/other.example.net/heronite.json" {
            return Resp::json(served.lock().clone());
        }
        if let Some(rest) = path.strip_prefix("/lists.example.org/ext/") {
            if let Some((_, bytes)) = swapped.lock().iter().find(|(p, _)| p == rest) {
                return Resp::image(bytes.clone());
            }
            return match std::fs::read(repo_extensions().join(rest)) {
                Ok(bytes) => Resp::image(bytes),
                Err(_) => Resp::status(404),
            };
        }
        match path {
            "/en.wikipedia.org/w/rest.php/v1/search/title" if req.query("q").as_deref() == Some("Portal 2") => {
                Resp::raw_json(fixture("wikipedia_search_portal2.json"))
            }
            "/en.wikipedia.org/api/rest_v1/page/summary/Portal_2" => Resp::raw_json(fixture("wikipedia_summary_en_portal2.json")),
            "/lutris/api/games" => Resp::json(json!({"results": []})),
            _ => Resp::status(404),
        }
    });
    let svc = MetadataService::with_endpoints(
        paths.clone(),
        endpoints(&server, &["lists.example.org", "other.example.net", "en.wikipedia.org", "pt.wikipedia.org"]),
    );
    Setup { _dir: dir, paths, _server: server, svc, list, _files: files, lists: Lists::new(LIST) }
}

impl Setup {
    fn entry(&self, id: &str) -> index::IndexEntry {
        let copy = self.lists.read(&self.svc, LIST);
        copy.index.unwrap().get(id).cloned().unwrap()
    }
}

#[test]
fn what_a_list_may_not_be() {
    let s = setup();
    assert_eq!(lists::fetch_list(&s.svc.http, "http://lists.example.org/index.json").unwrap_err(), ListError::NotHttps);
    assert_eq!(s.lists.add(&s.svc, "http://other.example.net/heronite.json"), Err(ListError::NotHttps));
    assert_eq!(s.lists.add(&s.svc, LIST), Err(ListError::AlreadyAdded));
    assert_eq!(lists::fetch_list(&s.svc.http, "https://lists.example.org/nothing.json").unwrap_err(), ListError::Status(404));

    let mut big = list_json();
    big["padding"] = json!("x".repeat(index::MAX_INDEX_BYTES as usize));
    *s.list.lock() = big;
    assert_eq!(lists::fetch_list(&s.svc.http, LIST).unwrap_err(), ListError::TooLarge);

    *s.list.lock() = json!({"index": 2, "extensions": []});
    assert_eq!(lists::fetch_list(&s.svc.http, LIST).unwrap_err(), ListError::Invalid(IndexError::NewerFormat(2)));
    let mut other = list_json();
    other["type"] = json!("themes");
    *s.list.lock() = other;
    assert_eq!(lists::fetch_list(&s.svc.http, LIST).unwrap_err(), ListError::Invalid(IndexError::WrongType("themes".into())));
    let mut wrong = list_json();
    entry_mut(&mut wrong, "wikipedia")["files"]["source.js"]["url"] = json!("http://lists.example.org/ext/wikipedia/source.js");
    *s.list.lock() = wrong;
    assert!(matches!(lists::fetch_list(&s.svc.http, LIST).unwrap_err(), ListError::Invalid(IndexError::Invalid(_))));
}

#[test]
fn an_entry_installs_as_a_file_would_and_answers_through_the_gather() {
    let s = setup();
    let entry = s.entry("wikipedia");
    let prepared = lists::prepare(&s.svc, LIST, &entry).unwrap();
    assert_eq!((prepared.info.id.as_str(), prepared.info.version.as_str()), ("wikipedia", "1.0.0"));
    assert_eq!(prepared.info.hosts, ["*.wikipedia.org"]);
    assert!(s.svc.sources().get("wikipedia").is_none(), "nothing is installed before the user confirms");

    let out = lists::install_prepared(&s.svc, &prepared, false).unwrap();
    let InstallOutcome::Installed(ext) = out else { panic!("{out:?}") };
    assert_eq!(ext.list.as_deref(), Some(LIST));
    assert!(ext.from.ends_with("/wikipedia/source.toml"));
    assert_eq!(s.lists.origin(&s.svc, &ext), Origin::List(LIST.into()));
    drop(prepared);
    let downloads = s.paths.extension_lists_cache_dir().join("downloads");
    assert_eq!(std::fs::read_dir(&downloads).map(|d| d.count()).unwrap_or(0), 0, "the downloaded files go once used");

    assert!(s.svc.sources().get("wikipedia").is_some());
    let saved = s
        .svc
        .apply_game_metadata(&MetadataApplyArgs {
            app_name: "portal2".into(),
            runner: "sideload".into(),
            title: "Portal 2".into(),
            ..Default::default()
        })
        .unwrap();
    assert!(saved.description.as_deref().unwrap().starts_with("Portal 2 is a 2011 first person puzzle-platform game"));
    assert_eq!(saved.field_sources["description"], "wikipedia");
}
