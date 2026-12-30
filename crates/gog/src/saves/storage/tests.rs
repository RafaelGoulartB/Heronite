use super::*;
use crate::cmd::testing::*;
use heronite_launch::cloud::{Choice, Game, Mode, Outcome, Request};
use serde_json::json;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[test]
fn warning_and_timestamp_on_exit_zero_are_not_a_sync_or_a_credential() {
    let (dir, paths) = setup();
    let ts = paths.gog_store("saveTimestamps");
    json_store::write(&ts, &json!({"42": {"saves": "5"}})).unwrap();
    let tool = fake_tool(dir.path()).otherwise(
        Reply::new()
            .err("[SAVES] WARNING: Files in conflict force downloading or uploading of files")
            .err("[SAVES] INFO: Done")
            .out("1700000000.5"),
    );
    let g = gogdl(&tool, &paths);
    assert!(authenticate(&g, "777", "test", "1").is_err());
    assert_eq!(calls_of(&tool), ["auth --client-id 777 --client-secret test"]);
    assert_eq!(json_store::read_value(&ts).unwrap()["42"]["saves"], "5");
    assert_eq!(crate::cmd::redact(&["--client-secret".into(), "test".into()])[1], "<redacted>");
}

#[test]
fn a_scoped_token_must_belong_to_the_same_account() {
    let (dir, paths) = setup();
    let tool = fake_tool(dir.path()).otherwise(Reply::new().out(r#"{"user_id": "1", "access_token":"fixture"}"#));
    let g = gogdl(&tool, &paths);
    assert_eq!(authenticate(&g, "777", "test", "1").unwrap(), "fixture");
    assert!(authenticate(&g, "777", "test", "2").is_err());
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(bytes).unwrap();
    gzip.finish().unwrap()
}

#[test]
fn an_expired_scoped_token_can_refresh_once_when_rechecking_the_cloud_listing() {
    use ureq::http::{Request, Response};
    use ureq::middleware::MiddlewareNext;
    use ureq::{Body, SendBody};

    fn inspect(req: Request<SendBody>, _: MiddlewareNext) -> Result<Response<Body>, ureq::Error> {
        assert_eq!(req.method(), "GET");
        if req.headers()["Authorization"] == "Bearer expired" {
            return Err(ureq::Error::StatusCode(401));
        }
        assert_eq!(req.headers()["Authorization"], "Bearer renewed");
        Ok(Response::builder().status(200).body(Body::builder().data(b"[]".to_vec())).unwrap())
    }

    for replacement in ["expired", "renewed"] {
        let refreshed = std::rc::Rc::new(std::cell::Cell::new(false));
        let called = refreshed.clone();
        let mut storage = Storage {
            agent: ureq::Agent::config_builder().middleware(inspect).build().into(),
            url: "https://example.invalid/v1/1/777".into(),
            token: "expired".into(),
            refresh: Box::new(move || {
                assert!(!called.replace(true), "a second 401 must end the operation");
                Ok(replacement.into())
            }),
            locations: ["saves".to_string()].into(),
            files: Listing::new(),
        };
        assert_eq!(storage.revision().is_ok(), replacement == "renewed");
        assert!(refreshed.get());
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ReplyMode {
    Healthy,
    WrongTag,
    BadGzip,
    WrongBytes,
    PartialObject,
    MissingEncoding,
    PartialListing,
    MarkerAlias,
    TruncatedListing,
    PreconditionFailed,
    UnauthorizedPut,
    UnauthorizedDelete,
    AcceptedButIgnored,
    DeleteSlot,
    IgnoredDelete,
}

impl ReplyMode {
    fn with_old_slot(self) -> bool {
        matches!(
            self,
            Self::PreconditionFailed
                | Self::UnauthorizedPut
                | Self::UnauthorizedDelete
                | Self::AcceptedButIgnored
                | Self::DeleteSlot
                | Self::IgnoredDelete
        )
    }
}

/// The synthetic server can reject a PUT or acknowledge a PUT or DELETE without applying it.
fn serve(listener: TcpListener, mode: ReplyMode, recorded: Arc<Mutex<Vec<String>>>) {
    let mut body = gzip(b"remote");
    let old_slot = gzip(b"cloud only");
    let mut has_old = mode.with_old_slot();
    for stream in listener.incoming().flatten() {
        let mut input = BufReader::new(&stream);
        let mut head = String::new();
        while input.read_line(&mut head).unwrap() > 0 && !head.ends_with("\r\n\r\n") {}
        if head.is_empty() || head.starts_with("GET /stop ") {
            break;
        }
        let head = head.to_lowercase();
        recorded.lock().unwrap().push(head.clone());
        assert!(head.contains("authorization: bearer test"));
        if head.starts_with("get /v1/1/777/saves/") {
            assert!(head.contains("accept-encoding: gzip"));
        }
        let hash = format!("{:x}", Md5::digest(&body));
        let mut status = "200 OK";
        let (headers, content) = if head.starts_with("get /v1/1/777 ") {
            let mut list = json!([
                {"name":"saves/one two.dat", "hash":hash, "last_modified":"2025-01-01T00:00:00Z"},
                {"name":"saves-old/other", "hash":hash, "last_modified":"2025-01-01T00:00:00Z"},
                {"name":"saves/marker", "hash":DONT_SYNC, "last_modified":"2025-01-01T00:00:00Z"}
            ]);
            if has_old {
                let hash = format!("{:x}", Md5::digest(&old_slot));
                list.as_array_mut().unwrap().push(json!({"name":"saves/old","hash":hash,"last_modified":"2025-01-01T00:00:00Z"}));
            }
            let count = if mode == ReplyMode::TruncatedListing { 10 } else { list.as_array().unwrap().len() };
            let range = if mode == ReplyMode::PartialListing { "Content-Range: bytes 0-100/200\r\n" } else { "" };
            (format!("{range}X-Container-Object-Count: {count}\r\n"), list.to_string().into_bytes())
        } else if head.starts_with("get /v1/1/777/saves/old ") {
            assert!(has_old);
            (format!("Content-Encoding: gzip\r\nETag: \"{:x}\"\r\n", Md5::digest(&old_slot)), old_slot.clone())
        } else if head.starts_with("delete /v1/1/777/saves/old ") {
            assert!(has_old);
            assert!(head.contains(&format!("if-match: \"{:x}\"", Md5::digest(&old_slot))));
            has_old = mode != ReplyMode::DeleteSlot;
            status = if mode == ReplyMode::UnauthorizedDelete { "401 Unauthorized" } else { "204 No Content" };
            (String::new(), vec![])
        } else {
            assert!(head.contains(" /v1/1/777/saves/one%20two.dat "));
            assert!(head.contains(&format!("if-match: \"{hash}\"")));
            if head.starts_with("put ") {
                assert!(head.contains("content-encoding: gzip"));
                assert!(head.contains("x-object-meta-locallastmodified: "));
                let len = head.lines().find_map(|l| l.strip_prefix("content-length: ")).unwrap().parse().unwrap();
                let mut data = vec![0; len];
                input.read_exact(&mut data).unwrap();
                assert!(head.contains(&format!("etag: {:x}", Md5::digest(&data))));
                match mode {
                    ReplyMode::PreconditionFailed => status = "412 Precondition Failed",
                    ReplyMode::UnauthorizedPut => status = "401 Unauthorized",
                    ReplyMode::AcceptedButIgnored => {}
                    _ => body = data,
                }
                (String::new(), vec![])
            } else {
                let tag = if mode == ReplyMode::WrongTag { DONT_SYNC } else { &hash };
                let mut data = body.clone();
                if mode == ReplyMode::BadGzip {
                    data.pop();
                } else if mode == ReplyMode::WrongBytes {
                    data = gzip(b"wrong but valid");
                }
                let encoding = if mode == ReplyMode::MissingEncoding { "" } else { "Content-Encoding: gzip\r\n" };
                let range = if mode == ReplyMode::PartialObject { "Content-Range: bytes 0-25/32\r\n" } else { "" };
                (format!("{range}{encoding}ETag: \"{tag}\"\r\n"), data)
            }
        };
        let mut out = &stream;
        write!(out, "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", content.len()).unwrap();
        out.write_all(&content).unwrap();
    }
}

fn exercise(reply: ReplyMode) {
    let (dir, paths) = setup();
    let save = dir.path().join("saves");
    let file = save.join("one two.dat");
    let old = save.join("old");
    let protected = save.join("MARKER");
    if reply == ReplyMode::MarkerAlias {
        fs::create_dir_all(&save).unwrap();
        fs::write(&protected, "private").unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/1/777", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = requests.clone();
    let server = std::thread::spawn(move || serve(listener, reply, recorded));
    let game = Game {
        paths: &paths,
        runner: "gog",
        app: "42",
        account: "1",
        scope: "777",
        folders: [("saves".into(), save)].into(),
        locations_current: &|| true,
        include: &|_| true,
    };
    let run = |mode, choice| {
        let ask = |q: cloud::Question| {
            if mode == Mode::Restore {
                return q.versions.iter().find(|v| v.source == cloud::Source::BackupCloud).unwrap().choice.unwrap();
            }
            assert_eq!(q.reason == cloud::Reason::InterruptedUpload, mode == Mode::BeforePlay);
            choice
        };
        game.run(&Request { session: None, mode, ask: &ask, check: &|| Ok(()) }, || {
            assert_ne!(mode, Mode::Restore);
            Ok(Storage {
                agent: agent(),
                url: url.clone(),
                token: "test".into(),
                refresh: Box::new(|| panic!("never retry an unauthorized write")),
                locations: ["saves".to_string()].into(),
                files: Listing::new(),
            })
        })
    };
    let result = run(Mode::BeforePlay, Choice::Later);
    if reply == ReplyMode::Healthy || reply.with_old_slot() {
        assert_eq!(result.unwrap(), Outcome::Verified);
        assert_eq!(fs::read(&file).unwrap(), b"remote");
        fs::write(&file, "new progress").unwrap();
        if reply.with_old_slot() {
            let journal = fs::read_dir(paths.root.join("cloud-save-protection"))
                .unwrap()
                .flatten()
                .map(|e| e.path().join("state.json"))
                .find(|p| p.is_file())
                .unwrap();
            let base = || json_store::read_value(&journal).unwrap()["confirmed"].clone();
            let before = base();
            fs::remove_file(&old).unwrap();
            let upload = run(Mode::ForceUpload, Choice::UsePc);
            if reply == ReplyMode::DeleteSlot {
                assert_eq!(upload.unwrap(), Outcome::Verified);
                assert_ne!(base(), before);
                assert_eq!(run(Mode::Both, Choice::Later).unwrap(), Outcome::Verified);
            } else {
                assert!(upload.is_err());
                assert_eq!(run(Mode::AfterPlay, Choice::Later).unwrap(), Outcome::Deferred);
                assert_eq!(run(Mode::BeforePlay, Choice::Later).unwrap(), Outcome::Deferred);
                assert_eq!(base(), before);
            }
            let confirmed = base();
            assert_eq!(fs::read(&file).unwrap(), b"new progress");
            assert!(!old.exists());
            assert_eq!(run(Mode::Restore, Choice::Later).unwrap(), Outcome::Restored);
            assert_eq!(fs::read(&file).unwrap(), b"remote");
            assert_eq!(fs::read(&old).unwrap(), b"cloud only");
            assert_eq!(base(), confirmed);
        } else {
            assert_eq!(run(Mode::AfterPlay, Choice::Later).unwrap(), Outcome::Verified);
            assert_eq!(run(Mode::Both, Choice::Later).unwrap(), Outcome::Verified);
        }
    } else {
        assert!(result.is_err(), "{reply:?}");
        assert!(!file.exists());
        if reply == ReplyMode::MarkerAlias {
            assert_eq!(fs::read(protected).unwrap(), b"private");
        }
    }
    let _ = agent().get(url.replace("/v1/1/777", "/stop")).call();
    server.join().unwrap();
    let requests = requests.lock().unwrap();
    assert_eq!(
        requests.iter().filter(|r| r.starts_with("put ")).count(),
        usize::from(reply == ReplyMode::Healthy || reply.with_old_slot())
    );
    if reply == ReplyMode::Healthy {
        assert_eq!(requests.iter().filter(|r| r.starts_with("get /v1/1/777/")).count(), 2);
    }
    let deletes: Vec<_> = requests.iter().enumerate().filter(|(_, r)| r.starts_with("delete ")).collect();
    if matches!(reply, ReplyMode::DeleteSlot | ReplyMode::IgnoredDelete | ReplyMode::UnauthorizedDelete) {
        assert_eq!(deletes.len(), 1);
        let put = requests.iter().position(|r| r.starts_with("put ")).unwrap();
        assert!(requests[put + 1..deletes[0].0].iter().any(|r| r.starts_with("get /v1/1/777/saves/one%20two.dat ")));
    } else {
        assert!(deletes.is_empty());
    }
}

#[test]
fn scoped_gzip_objects_are_preserved_and_verified_in_both_directions() {
    exercise(ReplyMode::Healthy);
}

#[test]
fn unauthorized_writes_are_never_replayed_with_fresh_credentials() {
    exercise(ReplyMode::UnauthorizedPut);
    exercise(ReplyMode::UnauthorizedDelete);
}

#[test]
fn superseded_slots_stay_recoverable_and_delete_requires_readback_before_and_after() {
    exercise(ReplyMode::DeleteSlot);
    exercise(ReplyMode::IgnoredDelete);
}

#[test]
fn incomplete_listings_corrupt_streams_and_mismatched_tags_never_reach_the_game() {
    for reply in [
        ReplyMode::WrongTag,
        ReplyMode::BadGzip,
        ReplyMode::WrongBytes,
        ReplyMode::MissingEncoding,
        ReplyMode::TruncatedListing,
        ReplyMode::PartialObject,
        ReplyMode::PartialListing,
        ReplyMode::MarkerAlias,
    ] {
        exercise(reply);
    }
}

#[test]
fn failed_or_phantom_writes_cannot_delete_the_remaining_slots_or_advance_the_base() {
    for reply in [ReplyMode::PreconditionFailed, ReplyMode::AcceptedButIgnored] {
        exercise(reply);
    }
}
