use super::*;
use crate::saves::Filters;
use heronite_launch::cloud::{Choice, Game, Mode, Outcome, Request};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::Read;

// Synthetic "progress.dat" and "slot/save.bin", packed by Legendary 0.21.1 SaveGameHelper.
const MANIFEST: &str = "manifests/2026.11.22-22.22.22.manifest";
const MANIFEST_DATA: &[u8] = include_bytes!("../../../tests/fixtures/cloud/2026.11.22-22.22.22.manifest");
const CHUNK: &str = "ChunksV4/09/CE7D7F3172468993_9891181AB1E3436AAB6EF8804FC45201.chunk";
const CHUNK_DATA: &[u8] = include_bytes!("../../../tests/fixtures/cloud/CE7D7F3172468993_9891181AB1E3436AAB6EF8804FC45201.chunk");
const PREFIX: &str = "savesync/test/Synthetic/";

#[derive(Default)]
struct Fixture {
    data: RefCell<BTreeMap<String, Vec<u8>>>,
    writes: RefCell<Vec<String>>,
    fail_write: Cell<bool>,
    truncate_write: Cell<bool>,
    new_save_on_reservation: Cell<bool>,
}

impl Fixture {
    fn legendary() -> Self {
        let result = Self::default();
        result.data.borrow_mut().insert(MANIFEST.into(), MANIFEST_DATA.into());
        result.data.borrow_mut().insert(CHUNK.into(), CHUNK_DATA.into());
        result
    }

    fn connect(&self) -> Storage<&Self> {
        Storage {
            api: self,
            prefix: PREFIX.into(),
            app_id: "Synthetictest".into(),
            folders: vec![("CloudSaveFolder".into(), "{AppData}/Game".into())],
            files: BTreeMap::new(),
            latest: None,
            revision: String::new(),
        }
    }
}

impl Api for &Fixture {
    fn list(&self) -> Result<Listing> {
        let files = self
            .data
            .borrow()
            .keys()
            .map(|name| {
                let time = if name == MANIFEST { 1000 } else { 2000 };
                (
                    format!("{PREFIX}{name}"),
                    Object { last_modified: DateTime::from_timestamp(time, 0), read_link: Some(name.clone()), write_link: None },
                )
            })
            .collect();
        Ok(Listing { files })
    }

    fn read(&self, link: &str, _: usize) -> Result<Vec<u8>> {
        self.data.borrow().get(link).cloned().context("HTTP 503")
    }

    fn reserve(&self, names: &[&str]) -> Result<Listing> {
        assert!(!names.is_empty());
        if self.new_save_on_reservation.get() && names.iter().any(|n| n.starts_with("manifests/")) {
            self.data.borrow_mut().insert("manifests/2026.12.01-11.22.33.manifest".into(), MANIFEST_DATA.to_vec());
        }
        let files = names
            .iter()
            .map(|&name| (name.into(), Object { last_modified: None, read_link: None, write_link: Some(name.into()) }))
            .collect();
        Ok(Listing { files })
    }

    fn write(&self, link: &str, mut file: File) -> Result<()> {
        self.writes.borrow_mut().push(link.to_owned());
        ensure!(!self.fail_write.get(), "HTTP 503");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if self.truncate_write.get() {
            bytes.truncate(100);
        }
        assert!(self.data.borrow_mut().insert(link.into(), bytes).is_none());
        Ok(())
    }
}

#[test]
fn legendary_save_is_staged_before_any_replacement_and_an_upload_commits_its_manifest_last() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("pc");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("progress.dat"), b"pc").unwrap();
    fs::write(root.join("unrelated.log"), b"untouched").unwrap();
    let filters =
        Filters::parse(&json!({"CloudIncludeList": {"value":"*.dat,slot/,*.bin"}, "CloudExcludeList":{"value":"skip.bin"}})).unwrap();
    assert!(!filters.accepts("slot/skip.bin"));
    assert!(filters.accepts("slot/deep/file"));
    let game = Game {
        paths: &paths,
        runner: "legendary",
        account: "test",
        app: "Synthetic",
        scope: "test",
        folders: [("saves".into(), root.clone())].into(),
        locations_current: &|| true,
        include: &|name| filters.accepts(name),
    };
    let fixture = Fixture::legendary();
    let run = |mode, ask: &dyn Fn(cloud::Question) -> Choice| {
        game.run(&Request { session: None, mode, ask, check: &|| Ok(()) }, || Ok(fixture.connect()))
    };
    assert_eq!(
        run(Mode::BeforePlay, &|q: cloud::Question| {
            assert_eq!(q.versions[1].files, 2);
            assert_eq!(fs::read(root.join("progress.dat")).unwrap(), b"pc");
            assert!(fixture.writes.borrow().is_empty());
            Choice::UseCloud
        })
        .unwrap(),
        Outcome::Verified
    );
    assert_eq!(fs::read(root.join("progress.dat")).unwrap(), b"cloud from Legendary");
    assert_eq!(fs::read(root.join("slot/save.bin")).unwrap(), [1, 2, 3]);
    assert_eq!(fs::read(root.join("unrelated.log")).unwrap(), b"untouched");
    fs::write(root.join("slot/posição.bin"), vec![7; WINDOW + 39]).unwrap();
    assert_eq!(run(Mode::AfterPlay, &|_| unreachable!()).unwrap(), Outcome::Verified);
    let writes = fixture.writes.borrow();
    assert_eq!(writes.len(), 3);
    assert!(writes[0].starts_with("ChunksV4/"));
    assert!(writes[1].starts_with("ChunksV4/"));
    assert!(writes[2].starts_with("manifests/"));
    assert!(fixture.data.borrow().contains_key(MANIFEST));
    assert_eq!(run(Mode::Both, &|_| unreachable!()).unwrap(), Outcome::Verified);
}

#[test]
fn an_empty_epic_directory_is_skipped_but_zero_byte_markers_have_a_downloadable_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("pc");
    fs::create_dir(&root).unwrap();
    let game = Game {
        paths: &paths,
        runner: "legendary",
        account: "test",
        app: "Synthetic",
        scope: "test",
        folders: [("saves".into(), root.clone())].into(),
        locations_current: &|| true,
        include: &|_| true,
    };
    let fixture = Fixture::default();
    let sync =
        || game.run(&Request { session: None, mode: Mode::Both, ask: &|_| unreachable!(), check: &|| Ok(()) }, || Ok(fixture.connect()));
    assert_eq!(sync().unwrap(), Outcome::Skipped);
    assert!(fixture.writes.borrow().is_empty());
    fs::write(root.join("completed.flag"), []).unwrap();
    assert_eq!(sync().unwrap(), Outcome::Verified);
    let writes = fixture.writes.borrow();
    assert_eq!(writes.len(), 2);
    assert!(writes[0].starts_with("ChunksV4/"));
    assert!(writes[1].starts_with("manifests/"));
    let files = fixture.data.borrow();
    let manifest = Manifest::parse(&files[&writes[1]]).unwrap();
    assert_eq!(manifest.objects().collect::<Vec<_>>(), [writes[0].as_str()]);
    assert_eq!(fs::metadata(root.join("completed.flag")).unwrap().len(), 0);
}

#[test]
fn missing_or_corrupt_chunks_never_clear_the_local_directory() {
    for missing in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let root = dir.path().join("pc");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("progress.dat"), b"local").unwrap();
        let game = Game {
            paths: &paths,
            runner: "legendary",
            account: "test",
            app: "Synthetic",
            scope: "test",
            folders: [("saves".into(), root.clone())].into(),
            locations_current: &|| true,
            include: &|_| true,
        };
        let fixture = Fixture::legendary();
        if missing {
            fixture.data.borrow_mut().remove(CHUNK);
        } else {
            fixture.data.borrow_mut().get_mut(CHUNK).unwrap().truncate(90);
        }
        let req = Request { session: None, mode: Mode::ForceDownload, ask: &|_| unreachable!(), check: &|| Ok(()) };
        assert!(game.run(&req, || Ok(fixture.connect())).is_err());
        assert!(fixture.writes.borrow().is_empty());
        assert_eq!(fs::read(root.join("progress.dat")).unwrap(), b"local");
    }
}

#[test]
fn failed_chunk_upload_cannot_publish_a_broken_manifest() {
    for fail in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let root = dir.path().join("pc");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("progress.dat"), b"local").unwrap();
        let game = Game {
            paths: &paths,
            runner: "legendary",
            account: "test",
            app: "Synthetic",
            scope: "test",
            folders: [("saves".into(), root.clone())].into(),
            locations_current: &|| true,
            include: &|_| true,
        };
        let fixture = Fixture::legendary();
        fixture.fail_write.set(fail);
        fixture.truncate_write.set(!fail);
        let req = Request { session: None, mode: Mode::ForceUpload, ask: &|_| Choice::UsePc, check: &|| Ok(()) };
        assert!(game.run(&req, || Ok(fixture.connect())).is_err());
        assert_eq!(fixture.writes.borrow().len(), 1);
        assert!(fixture.writes.borrow()[0].starts_with("ChunksV4/"));
        assert_eq!(fixture.data.borrow()[MANIFEST], MANIFEST_DATA);
        assert_eq!(fs::read(root.join("progress.dat")).unwrap(), b"local");
    }
}

#[test]
fn truncated_manifests_and_unexpected_objects_fail_closed() {
    for i in 0..MANIFEST_DATA.len() {
        assert!(Manifest::parse(&MANIFEST_DATA[..i]).is_err());
    }
    let fixture = Fixture::legendary();
    fixture.data.borrow_mut().insert("other.manifest".into(), vec![1]);
    assert!(fixture.connect().revision().is_err());
    let fixture = Fixture::legendary();
    let mut other = fixture.connect();
    other.app_id = "different".into();
    assert!(other.revision().is_err());
    for name in ["a", "b"] {
        fixture.data.borrow_mut().insert(format!("manifests/{name}.manifest"), MANIFEST_DATA.to_vec());
    }
    assert!(fixture.connect().revision().is_err());
}

#[test]
fn a_save_appearing_during_manifest_reservation_remains_the_latest() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("pc");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("progress.dat"), b"new local").unwrap();
    let game = Game {
        paths: &paths,
        runner: "legendary",
        account: "test",
        app: "Synthetic",
        scope: "test",
        folders: [("saves".into(), root.clone())].into(),
        locations_current: &|| true,
        include: &|_| true,
    };
    let fixture = Fixture::legendary();
    fixture.new_save_on_reservation.set(true);
    let request = Request { mode: Mode::ForceUpload, session: None, ask: &|_| Choice::UsePc, check: &|| Ok(()) };
    assert!(game.run(&request, || Ok(fixture.connect())).is_err());
    assert_eq!(fixture.writes.borrow().len(), 1);
    assert!(fixture.writes.borrow()[0].starts_with("ChunksV4/"));
    assert!(fixture.data.borrow().contains_key("manifests/2026.12.01-11.22.33.manifest"));
    assert_eq!(fs::read(root.join("progress.dat")).unwrap(), b"new local");
}

#[test]
fn requests_keep_account_credentials_off_signed_object_links_and_require_fresh_writes() {
    use ureq::http::Response;
    use ureq::middleware::MiddlewareNext;
    use ureq::{Body, SendBody};

    fn inspect(req: ureq::http::Request<SendBody>, _: MiddlewareNext) -> Result<Response<Body>, ureq::Error> {
        let (req, body) = req.into_parts();
        let mut bytes = Vec::new();
        body.into_reader().read_to_end(&mut bytes).unwrap();
        let response = if req.uri.host().unwrap() == "objects.invalid" {
            assert!(!req.headers.contains_key("Authorization"));
            if req.method == "PUT" {
                assert_eq!(req.headers["If-None-Match"], "*");
                assert_eq!(bytes, b"staged");
            }
            b"readback".to_vec()
        } else {
            assert_eq!(req.uri.to_string(), format!("{BASE}/{PREFIX}"));
            assert_eq!(req.headers["Authorization"], "bearer example");
            if req.method == "POST" {
                assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), json!({"files": [MANIFEST]}));
            }
            br#"{"files":{}}"#.to_vec()
        };
        Ok(Response::builder().status(200).body(Body::builder().data(response)).unwrap())
    }

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    fs::create_dir_all(paths.legendary_config_dir()).unwrap();
    fs::write(paths.legendary_config_dir().join("user.json"), r#"{"account_id":"test","access_token":"example"}"#).unwrap();
    let agent = ureq::Agent::config_builder().middleware(inspect).build().into();
    let api = Epic::for_game(&paths, "Synthetic", "test", agent);
    assert!(api.list().unwrap().files.is_empty());
    assert!(api.reserve(&[MANIFEST]).unwrap().files.is_empty());
    let file = dir.path().join("staged");
    fs::write(&file, "staged").unwrap();
    api.write("https://objects.invalid/write", File::open(file).unwrap()).unwrap();
    assert_eq!(api.read("https://objects.invalid/read", 128).unwrap(), b"readback");
    assert!(api.read("http://objects.invalid/read", 128).is_err());
}

#[cfg(unix)]
#[test]
fn expired_legendary_session_refreshes_only_credentials_and_must_keep_the_same_account() {
    use crate::cmd::testing::{calls, fake};

    for id in ["test", "other"] {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(paths.legendary_config_dir()).unwrap();
        let user = paths.legendary_config_dir().join("user.json");
        fs::write(&user, r#"{"account_id":"test","access_token":"old","expires_at":"2021-01-01T00:00:00Z"}"#).unwrap();
        let lg = fake(
            dir.path(),
            &format!(
                r#"echo '{{"account_id":"{id}","access_token":"renewed"}}' > "{}"
echo '{{"token_type":"bearer","access_token":"renewed","account_id":"{id}"}}'"#,
                user.display()
            ),
        );
        let api = Epic::for_game(&paths, "Synthetic", "test", ureq::Agent::new_with_defaults());
        let auth = api.authorization(|| Ok(lg));
        if id == "test" {
            assert_eq!(auth.unwrap(), "bearer renewed");
            assert_eq!(api.authorization(|| unreachable!()).unwrap(), "bearer renewed");
        } else {
            assert!(auth.is_err());
            assert!(api.authorization(|| unreachable!()).is_err());
        }
        assert_eq!(calls(dir.path()), ["--api-timeout 15 get-token --bearer"]);
    }
}
