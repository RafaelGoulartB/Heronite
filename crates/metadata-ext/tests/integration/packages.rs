use std::io::Write;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::support::{endpoints, example, Resp, Server};
use heronite_data::paths::DataPaths;
use heronite_metadata::MetadataService;
use heronite_metadata_ext::index;
#[cfg(unix)]
use heronite_metadata_ext::lists::ListLocation;
use heronite_metadata_ext::lists::{self, Lists, Origin};
use heronite_metadata_ext::{ExtensionError, ExtensionsExt, InstallOutcome};
use parking_lot::Mutex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

const LIST: &str = "https://lists.example.org/index.json";
const RELEASE: &str = "https://lists.example.org/me/wikipedia/releases/download/v1.0.0/wikipedia-1.0.0.zip";

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn wikipedia_zip(edit: impl Fn(String) -> String) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for file in ["source.toml", "source.js", "README.md"] {
        let mut bytes = std::fs::read(example("wikipedia").join(file)).unwrap();
        if file == "source.toml" {
            bytes = edit(String::from_utf8(bytes).unwrap()).into_bytes();
        }
        w.start_file(format!("wikipedia/{file}"), SimpleFileOptions::default()).unwrap();
        w.write_all(&bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn package_entry(zip: &[u8], url: &str) -> Value {
    let text = std::fs::read_to_string(example("wikipedia").join("../index.json")).unwrap();
    let list: Value = serde_json::from_str(&text).unwrap();
    let mut e = list["extensions"].as_array().unwrap().iter().find(|e| e["id"] == "wikipedia").unwrap().clone();
    e.as_object_mut().unwrap().remove("files");
    e["package"] = json!({ "url": url, "sha256": sha(zip), "size": zip.len() });
    e["repo"] = json!("https://lists.example.org/me/wikipedia");
    e["license"] = json!("MIT");
    e
}

fn list_of(entry: Value) -> Value {
    json!({ "index": 1, "type": "metadata", "name": "Packages", "extensions": [entry] })
}

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    svc: MetadataService,
    list: Arc<Mutex<Value>>,
    served: Arc<Mutex<Vec<(String, Resp)>>>,
    _server: Server,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let list: Arc<Mutex<Value>> = Arc::new(Mutex::new(json!({})));
    let served: Arc<Mutex<Vec<(String, Resp)>>> = Arc::default();
    let (l, s) = (list.clone(), served.clone());
    let server = Server::start(move |req| {
        if req.path() == "/lists.example.org/index.json" {
            return Resp::json(l.lock().clone());
        }
        match s.lock().iter().find(|(p, _)| p == req.path()) {
            Some((_, resp)) => Resp { headers: resp.headers.clone(), body: resp.body.clone(), ..Resp::status(resp.status) },
            None => Resp::status(404),
        }
    });
    let svc = MetadataService::with_endpoints(paths.clone(), endpoints(&server, &["lists.example.org", "cdn.example.net"]));
    Setup { _dir: dir, paths, svc, list, served, _server: server }
}

impl Setup {
    fn serve(&self, path: &str, resp: Resp) {
        self.served.lock().push((path.to_owned(), resp));
    }

    fn release(&self, zip: Vec<u8>) {
        self.serve(
            "/lists.example.org/me/wikipedia/releases/download/v1.0.0/wikipedia-1.0.0.zip",
            Resp::status(302).with_header("location", "https://cdn.example.net/assets/1234?token=x"),
        );
        self.serve("/cdn.example.net/assets/1234", Resp::image(zip));
    }

    fn entry(&self) -> index::IndexEntry {
        let copy = Lists::new(LIST).read(&self.svc, LIST);
        copy.index.unwrap_or_else(|| panic!("{:?}", copy.error)).get("wikipedia").cloned().unwrap()
    }
}

#[test]
fn a_package_is_downloaded_through_its_redirect_checked_and_installed() {
    let s = setup();
    let zip = wikipedia_zip(|t| t);
    *s.list.lock() = list_of(package_entry(&zip, RELEASE));
    s.release(zip.clone());
    let prepared = lists::prepare(&s.svc, LIST, &s.entry()).unwrap();
    assert_eq!((prepared.info.id.as_str(), prepared.info.version.as_str()), ("wikipedia", "1.0.0"));
    assert_eq!(prepared.info.sha256, sha(&zip), "the package is the zip the list names");
    assert!(prepared.info.readme.is_some());
    let InstalledExt(ext) = install(&s, &prepared);
    assert_eq!(ext.from, RELEASE);
    assert_eq!(ext.list.as_deref(), Some(LIST));
    assert_eq!(ext.sha256, sha(&zip));
    assert_eq!(Lists::new(LIST).origin(&s.svc, &ext), Origin::List(LIST.into()));
    drop(prepared);
    let downloads = s.paths.extension_lists_cache_dir().join("downloads");
    assert_eq!(std::fs::read_dir(&downloads).map(|d| d.count()).unwrap_or(0), 0, "the zip goes once used");
    let installed = s.paths.metadata_extensions_dir().join("wikipedia");
    assert!(installed.join("source.js").is_file() && installed.join("README.md").is_file());
}

struct InstalledExt(heronite_metadata_ext::InstalledExtension);

fn install(s: &Setup, prepared: &lists::Prepared) -> InstalledExt {
    match lists::install_prepared(&s.svc, prepared, false).unwrap() {
        InstallOutcome::Installed(ext) => InstalledExt(ext),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_package_that_is_not_the_one_listed_is_refused() {
    let s = setup();
    let zip = wikipedia_zip(|t| t);
    let other = wikipedia_zip(|t| t.replace("description = ", "description = \"x\"\nold_description = "));
    *s.list.lock() = list_of(package_entry(&zip, RELEASE));
    s.release(other);
    assert_eq!(lists::prepare(&s.svc, LIST, &s.entry()).unwrap_err(), ExtensionError::Checksum("wikipedia-1.0.0.zip".into()));

    s.served.lock().clear();
    s.serve(
        "/lists.example.org/me/wikipedia/releases/download/v1.0.0/wikipedia-1.0.0.zip",
        Resp::status(302).with_header("location", "http://cdn.example.net/assets/1234"),
    );
    assert!(matches!(lists::prepare(&s.svc, LIST, &s.entry()), Err(ExtensionError::Download(m)) if m.contains("302")));

    s.served.lock().clear();
    assert!(matches!(lists::prepare(&s.svc, LIST, &s.entry()), Err(ExtensionError::Download(m)) if m.contains("404")));

    let newer = wikipedia_zip(|t| t.replace("version = \"1.0.0\"", "version = \"1.0.1\""));
    *s.list.lock() = list_of(package_entry(&newer, RELEASE));
    s.release(newer);
    assert!(matches!(lists::prepare(&s.svc, LIST, &s.entry()), Err(ExtensionError::NotAsListed(m)) if m.contains("1.0.1")));
    assert!(s.svc.installed_extensions().is_empty());
}

#[cfg(unix)]
fn local_list(dir: &Path, zip: &[u8]) -> PathBuf {
    let path = dir.join("index.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&list_of(package_entry(zip, RELEASE))).unwrap()).unwrap();
    path
}

#[cfg(unix)]
fn offline(data: &Path) -> MetadataService {
    let e = heronite_metadata::Endpoints {
        origins: vec![("https://lists.example.org".into(), "http://127.0.0.1:9".into())],
        ..Default::default()
    };
    MetadataService::with_endpoints(DataPaths::at(data), e)
}

#[cfg(unix)]
#[test]
fn a_zip_or_folder_outside_the_lists_folder_is_not_read() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let svc = offline(data.path());
    let zip = wikipedia_zip(|t| t);
    let list = local_list(folder.path(), &zip);
    let key = ListLocation::File(list).key();
    let entry = Lists::new(key.clone()).read(&svc, &key).index.unwrap().get("wikipedia").cloned().unwrap();
    std::fs::write(outside.path().join("w.zip"), &zip).unwrap();
    std::os::unix::fs::symlink(outside.path().join("w.zip"), folder.path().join("wikipedia-1.0.0.zip")).unwrap();
    assert!(matches!(lists::prepare(&svc, &key, &entry), Err(ExtensionError::UnsafePath(_))));
    std::fs::remove_file(folder.path().join("wikipedia-1.0.0.zip")).unwrap();
    std::fs::create_dir(outside.path().join("wikipedia")).unwrap();
    for file in ["source.toml", "source.js"] {
        std::fs::copy(example("wikipedia").join(file), outside.path().join("wikipedia").join(file)).unwrap();
    }
    std::os::unix::fs::symlink(outside.path().join("wikipedia"), folder.path().join("wikipedia")).unwrap();
    assert!(matches!(lists::prepare(&svc, &key, &entry), Err(ExtensionError::UnsafePath(_))));
}
