use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;

use parking_lot::Mutex;
use ureq::http::Uri;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;
use ureq::Agent;

use super::*;
use crate::manifest::parse;
use crate::net_broker::{CookieJarStore, MemorySecretBackend};
use crate::store_sync::DownloadAuth;

const TOKEN: &str = "s3cret-token-value";

/// What a route of the fake server answers.
#[derive(Clone)]
enum Answer {
    File(Vec<u8>),
    /// The file in pieces of `chunk` bytes, `pause_ms` apart.
    Slow(Vec<u8>, usize, u64),
    /// Announces `length` bytes, sends `body` and closes.
    Short(usize, Vec<u8>),
    /// The body with no length: it ends when the connection closes.
    Unsized(Vec<u8>),
    /// Announces `length` bytes, sends `body`, then sends nothing more and keeps the connection open for a while.
    Stall(usize, Vec<u8>),
    Redirect(String),
    Status(u16),
}

/// A server on this computer that answers `routes` and notes each request:
/// `"<path> host=<host> auth=<Authorization> key=<X-Api-Key>"`.
struct Server {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(routes: Vec<(&str, Answer)>) -> Self {
        let routes: HashMap<String, Answer> = routes.into_iter().map(|(p, a)| (p.to_owned(), a)).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (routes, log) = (routes.clone(), log.clone());
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                        head.push(byte[0]);
                    }
                    let text = String::from_utf8_lossy(&head).to_string();
                    let path = text.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let header = |name: &str| {
                        text.lines()
                            .find_map(|l| {
                                l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_owned())
                            })
                            .unwrap_or_default()
                    };
                    log.lock().push(format!("{path} host={} auth={} key={}", header("host"), header("authorization"), header("x-api-key")));
                    let ok = |len: usize| format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
                    let _ = match routes.get(&path).cloned().unwrap_or(Answer::Status(404)) {
                        Answer::File(body) => stream.write_all(ok(body.len()).as_bytes()).and_then(|()| stream.write_all(&body)),
                        Answer::Slow(body, chunk, pause) => {
                            let _ = stream.write_all(ok(body.len()).as_bytes());
                            for piece in body.chunks(chunk) {
                                if stream.write_all(piece).is_err() {
                                    break;
                                }
                                std::thread::sleep(std::time::Duration::from_millis(pause));
                            }
                            Ok(())
                        }
                        Answer::Short(length, body) => stream.write_all(ok(length).as_bytes()).and_then(|()| stream.write_all(&body)),
                        Answer::Stall(length, body) => {
                            let sent = stream.write_all(ok(length).as_bytes()).and_then(|()| stream.write_all(&body));
                            std::thread::sleep(std::time::Duration::from_secs(10));
                            sent
                        }
                        Answer::Unsized(body) => {
                            stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").and_then(|()| stream.write_all(&body))
                        }
                        Answer::Redirect(to) => stream.write_all(
                            format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
                        ),
                        Answer::Status(code) => {
                            stream.write_all(format!("HTTP/1.1 {code} No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes())
                        }
                    };
                });
            }
        });
        Self { addr, seen }
    }

    fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().clone()
    }
}

/// Resolves the test's host names to servers on this computer, as if they were public.
#[derive(Debug)]
struct ByName(HashMap<String, SocketAddr>);

impl Resolver for ByName {
    fn resolve(&self, uri: &Uri, _: &ureq::config::Config, _: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut out = self.empty();
        out.push(*self.0.get(uri.host().unwrap_or("")).ok_or(ureq::Error::HostNotFound)?);
        Ok(out)
    }
}

const MANIFEST: &str = r#"
api = 1
id = "romm-test"
name = "RomM test"
version = "1.0.0"
author = "Tests"
main = "main.js"

[permissions.library]
store = true

[permissions.network]
hosts = ["http://store.test", "http://other.test"]
rate = "10/s"
local = { origins_from = ["serverUrl"] }

[permissions.files]
pick = [
  { id = "roms", kind = "folder", access = "read-write", purpose = "ROMs" },
  { id = "shelf", kind = "folder", access = "read", purpose = "Read only" },
]

[library]
store = "romm"
name = "RomM"
install = ["download"]

[[settings]]
key = "serverUrl"
label = "Server"
type = "local-origin"
"#;

/// An extension's grants, folders, brokers and secrets, with the folder `roms`
/// granted read-write (`rw`) and `shelf` read-only (`ro`).
struct Rig {
    dir: tempfile::TempDir,
    manifest: Manifest,
    grants: Arc<GrantStore>,
    fs: ConfinedFsBroker,
    public: PublicHttpBroker,
    local: LocalHttpBroker,
    settings: ExtSettingsStore,
    rw: String,
    ro: String,
}

impl Rig {
    fn new(public_names: &[(&str, &Server)]) -> Self {
        Self::with_manifest(MANIFEST, public_names)
    }

    fn with_manifest(text: &str, public_names: &[(&str, &Server)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let manifest = parse(text).unwrap();
        let grants = Arc::new(GrantStore::open(&dir.path().join("data")));
        for sub in ["roms", "shelf"] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        let rw = grants.grant_handle(&manifest, "roms", &dir.path().join("roms"), None, None).unwrap().0;
        let ro = grants.grant_handle(&manifest, "shelf", &dir.path().join("shelf"), None, None).unwrap().0;
        let cookies = Arc::new(CookieJarStore::new(Arc::new(MemorySecretBackend::new())));
        let names = public_names.iter().map(|(n, s)| ((*n).to_owned(), s.addr)).collect();
        let agent = Agent::with_parts(
            Agent::config_builder().http_status_as_error(false).max_redirects(0).max_redirects_will_error(false).proxy(None).build(),
            ureq::unversioned::transport::DefaultConnector::default(),
            ByName(names),
        );
        let public = PublicHttpBroker::from_manifest(&manifest, grants.clone(), cookies.clone(), None).with_test_agent(agent);
        let local = LocalHttpBroker::from_manifest(&manifest, grants.clone(), cookies, None);
        let settings = ExtSettingsStore::open("romm-test", &dir.path().join("data"), Arc::new(MemorySecretBackend::new()));
        settings.set_secret("token", TOKEN).unwrap();
        let fs = ConfinedFsBroker::new("romm-test", grants.clone());
        Self { dir, manifest, grants, fs, public, local, settings, rw, ro }
    }

    fn target(&self) -> DownloadTarget<'_> {
        DownloadTarget {
            manifest: &self.manifest,
            grants: &self.grants,
            fs: &self.fs,
            public: &self.public,
            local: &self.local,
            settings: &self.settings,
        }
    }

    fn grant_local(&self, server: &Server) {
        self.grants.grant_local_origin(&server.origin(), "serverUrl").unwrap();
    }

    fn get(&self, plan: &InstallPlan, handle: &str, rom: &str) -> Result<PathBuf, DownloadError> {
        download_rom(&self.target(), plan, handle, rom, &Cancel::new(), &mut |_| {})
    }

    fn roms(&self) -> PathBuf {
        self.dir.path().join("roms")
    }

    /// Every file under the ROM folder, `/`-separated.
    fn files(&self) -> Vec<String> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    out.push(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.roms(), &self.roms(), &mut out);
        out.sort();
        out
    }
}

fn plan(url: &str, sha256: Option<&str>, auth: Option<DownloadAuth>) -> InstallPlan {
    InstallPlan::Download { url: url.into(), sha256: sha256.map(str::to_owned), size: None, auth }
}

fn bearer() -> Option<DownloadAuth> {
    Some(DownloadAuth { secret: "token".into(), header: None, scheme: Some("Bearer".into()) })
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn rom_bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

#[test]
fn a_local_server_s_file_lands_in_the_folder_with_the_token_and_its_checksum() {
    let body = rom_bytes(700_000);
    let server = Server::start(vec![("/api/roms/42/content", Answer::File(body.clone()))]);
    let rig = Rig::new(&[]);
    rig.grant_local(&server);
    let url = format!("{}/api/roms/42/content", server.origin());
    let mut reports = Vec::new();
    let got = download_rom(&rig.target(), &plan(&url, Some(&sha(&body)), bearer()), &rig.rw, "snes/Chrono.sfc", &Cancel::new(), &mut |p| {
        reports.push(p)
    })
    .unwrap();
    assert_eq!(got, std::fs::canonicalize(rig.roms()).unwrap().join("snes/Chrono.sfc"));
    assert_eq!(std::fs::read(&got).unwrap(), body);
    assert_eq!(rig.files(), ["snes/Chrono.sfc"], "the folder was made, no .part left");
    assert_eq!(server.seen(), [format!("/api/roms/42/content host={} auth=Bearer {TOKEN} key=", server.addr)]);
    let last = reports.last().unwrap();
    assert_eq!((last.done, last.total), (700_000, Some(700_000)));
    assert_eq!(reports[0].done, 0);

    // A second download replaces the file, and the header may be another one.
    let auth = Some(DownloadAuth { secret: "token".into(), header: Some("X-Api-Key".into()), scheme: None });
    rig.get(&plan(&url, None, auth), &rig.rw, "snes/Chrono.sfc").unwrap();
    assert_eq!(server.seen()[1], format!("/api/roms/42/content host={} auth= key={TOKEN}", server.addr));
}

#[test]
fn a_public_host_s_file_comes_through_the_public_broker() {
    let body = rom_bytes(300_000);
    let server = Server::start(vec![("/rom", Answer::File(body.clone()))]);
    let rig = Rig::new(&[("store.test", &server)]);
    let got = rig.get(&plan("http://store.test/rom", Some(&sha(&body)), bearer()), &rig.rw, "Game.sfc").unwrap();
    assert_eq!(std::fs::read(got).unwrap(), body);
    assert_eq!(server.seen(), [format!("/rom host=store.test auth=Bearer {TOKEN} key=")]);
}

#[test]
fn the_token_never_follows_a_redirect_to_another_origin() {
    // Public: the other host is allowed and gets the request, without the header, whatever its name.
    let other = Server::start(vec![("/file", Answer::File(b"ROM".to_vec()))]);
    let store = Server::start(vec![("/rom", Answer::Redirect("http://other.test/file".into()))]);
    let rig = Rig::new(&[("store.test", &store), ("other.test", &other)]);
    for auth in [bearer(), Some(DownloadAuth { secret: "token".into(), header: Some("X-Api-Key".into()), scheme: None })] {
        rig.get(&plan("http://store.test/rom", None, auth), &rig.rw, "a.sfc").unwrap();
    }
    assert_eq!(store.seen(), [format!("/rom host=store.test auth=Bearer {TOKEN} key="), format!("/rom host=store.test auth= key={TOKEN}")]);
    assert_eq!(other.seen(), ["/file host=other.test auth= key=", "/file host=other.test auth= key="]);

    // Local: a redirect off the granted origin is an error, and nothing reaches the other server.
    let elsewhere = Server::start(vec![("/file", Answer::File(b"ROM".to_vec()))]);
    let granted = Server::start(vec![("/rom", Answer::Redirect(format!("{}/file", elsewhere.origin())))]);
    rig.grant_local(&granted);
    let err = rig.get(&plan(&format!("{}/rom", granted.origin()), None, bearer()), &rig.rw, "b.sfc").unwrap_err();
    assert!(matches!(&err, DownloadError::Network(m) if m.contains("leaves the granted local origin")), "{err:?}");
    assert!(elsewhere.seen().is_empty());
    assert_eq!(rig.files(), ["a.sfc"]);
}

#[test]
fn an_address_neither_broker_allows_is_refused_before_anything_is_sent() {
    let server = Server::start(vec![("/rom", Answer::File(b"ROM".to_vec()))]);
    let rig = Rig::new(&[("store.test", &server), ("nope.test", &server)]);
    for url in [format!("{}/rom?token=abc", server.origin()), "http://nope.test/rom?token=abc".into()] {
        let err = rig.get(&plan(&url, None, bearer()), &rig.rw, "a.sfc").unwrap_err();
        assert!(matches!(&err, DownloadError::NotAllowed(shown) if !shown.contains("token=")), "{url}: {err:?}");
    }
    assert!(server.seen().is_empty());
    assert!(rig.files().is_empty());
}

#[test]
fn a_wrong_checksum_leaves_neither_the_part_nor_a_file_and_keeps_the_old_one() {
    let server = Server::start(vec![("/rom", Answer::File(rom_bytes(50_000)))]);
    let rig = Rig::new(&[("store.test", &server)]);
    let wrong = "0".repeat(64);
    assert_eq!(rig.get(&plan("http://store.test/rom", Some(&wrong), None), &rig.rw, "a.sfc").unwrap_err(), DownloadError::Checksum);
    assert!(rig.files().is_empty());
    std::fs::write(rig.roms().join("a.sfc"), b"old").unwrap();
    assert_eq!(rig.get(&plan("http://store.test/rom", Some(&wrong), None), &rig.rw, "a.sfc").unwrap_err(), DownloadError::Checksum);
    assert_eq!(std::fs::read(rig.roms().join("a.sfc")).unwrap(), b"old");
    assert_eq!(rig.files(), ["a.sfc"]);
}

#[test]
fn a_cancel_mid_download_removes_the_part() {
    let server = Server::start(vec![("/rom", Answer::Slow(rom_bytes(2_000_000), 64 * 1024, 40))]);
    let rig = Rig::new(&[("store.test", &server)]);
    let cancel = Cancel::new();
    let mut saw_part = false;
    let part = rig.roms().join("a.sfc.part");
    let err = download_rom(&rig.target(), &plan("http://store.test/rom", None, None), &rig.rw, "a.sfc", &cancel, &mut |p| {
        if p.done > 0 {
            saw_part |= part.exists();
            cancel.request();
        }
    })
    .unwrap_err();
    assert_eq!(err, DownloadError::Cancelled);
    assert!(saw_part, "it was writing");
    assert!(rig.files().is_empty());
}

/// A body that gives `first`, then blocks in its next read until the test drops the sender it was given with.
struct Quiet {
    first: Option<Vec<u8>>,
    until: std::sync::mpsc::Receiver<()>,
}

impl Read for Quiet {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(first) = self.first.take() {
            buf[..first.len()].copy_from_slice(&first);
            return Ok(first.len());
        }
        let _ = self.until.recv();
        Ok(0)
    }
}

fn quiet_stream(first: &[u8], length: Option<u64>) -> (HttpStream, std::sync::mpsc::Sender<()>) {
    let (hold, until) = std::sync::mpsc::channel();
    let body = Quiet { first: Some(first.to_vec()), until };
    (HttpStream { status: 200, length, url: "http://store.test/rom".into(), body: Box::new(body) }, hold)
}

#[test]
fn a_stall_or_broken_connection_keeps_only_a_checksummed_pc_prefix() {
    struct Reset;
    impl Read for Reset {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::ConnectionReset.into())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("package");
    for stalled in [true, false] {
        for checked in [true, false] {
            let (mut stream, _hold) = quiet_stream(b"abc", Some(6));
            if !stalled {
                stream.body = Box::new((&b"abc"[..]).chain(Reset));
            }
            let digest = checked.then(|| sha(b"abcdef"));
            let package = PackageTransfer { offset: 0, max_bytes: 6, free: None, allowed: &|| true };
            let err =
                write_from(stream, &file, Some(6), digest.as_deref(), &Cancel::new(), CANCEL_POLL, &mut |_| {}, Some(package)).unwrap_err();
            assert!(matches!(err, DownloadError::Stalled { .. } | DownloadError::Network(_)));
            assert_eq!(part_of(&file).exists(), checked);
            if checked {
                assert_eq!(fs::read(part_of(&file)).unwrap(), b"abc");
            }
        }
    }
}

#[test]
fn a_server_that_stops_sending_fails_the_download_in_time_and_leaves_no_part() {
    let rig = Rig::new(&[]);
    let (stream, _hold) = quiet_stream(b"the first bytes", Some(1_000_000));
    let started = Instant::now();
    let mut reports = Vec::new();
    let err = write_file(stream, &rig.roms().join("a.sfc"), Some(1_000_000), None, &Cancel::new(), Duration::from_millis(400), &mut |p| {
        reports.push(p.done)
    })
    .unwrap_err();
    assert_eq!(err, DownloadError::Stalled { secs: 0 });
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(400) && took < Duration::from_secs(3), "{took:?}");
    assert!(rig.files().is_empty(), "{:?}", rig.files());
}

#[test]
fn a_cancel_takes_effect_while_a_read_waits_for_the_server() {
    let rig = Rig::new(&[]);
    let (stream, _hold) = quiet_stream(b"the first bytes", None);
    let cancel = Cancel::new();
    let asks = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        asks.request();
    });
    let started = Instant::now();
    let err = write_file(stream, &rig.roms().join("a.sfc"), None, None, &cancel, STALL_TIMEOUT, &mut |_| {}).unwrap_err();
    assert_eq!(err, DownloadError::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert!(rig.files().is_empty(), "{:?}", rig.files());
}

#[test]
fn a_cancel_stops_a_download_whose_server_went_quiet() {
    let server = Server::start(vec![("/rom", Answer::Stall(1_000_000, rom_bytes(10_000)))]);
    let rig = Rig::new(&[("store.test", &server)]);
    let cancel = Cancel::new();
    let asks = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        asks.request();
    });
    let started = Instant::now();
    let err = download_rom(&rig.target(), &plan("http://store.test/rom", None, None), &rig.rw, "a.sfc", &cancel, &mut |_| {}).unwrap_err();
    assert_eq!(err, DownloadError::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    assert!(rig.files().is_empty(), "{:?}", rig.files());
}

#[test]
fn every_failure_removes_the_part_and_a_stale_one_is_replaced() {
    let server = Server::start(vec![
        ("/short", Answer::Short(100_000, rom_bytes(10_000))),
        ("/gone", Answer::Status(404)),
        ("/denied", Answer::Status(401)),
        ("/ok", Answer::File(b"NEW".to_vec())),
    ]);
    let rig = Rig::new(&[("store.test", &server)]);
    std::fs::write(rig.roms().join("a.sfc.part"), b"stale from an earlier failure").unwrap();
    let err = rig.get(&plan("http://store.test/short", None, None), &rig.rw, "a.sfc").unwrap_err();
    assert!(matches!(err, DownloadError::Incomplete { expected: 100_000, .. } | DownloadError::Network(_)), "{err:?}");
    assert!(rig.files().is_empty(), "{:?}", rig.files());
    assert_eq!(rig.get(&plan("http://store.test/gone", None, None), &rig.rw, "a.sfc").unwrap_err(), DownloadError::Status(404));
    assert_eq!(rig.get(&plan("http://store.test/denied", None, None), &rig.rw, "a.sfc").unwrap_err(), DownloadError::Status(401));
    assert!(rig.files().is_empty());
    std::fs::write(rig.roms().join("a.sfc.part"), b"stale").unwrap();
    rig.get(&plan("http://store.test/ok", None, None), &rig.rw, "a.sfc").unwrap();
    assert_eq!(rig.files(), ["a.sfc"]);
    assert_eq!(std::fs::read(rig.roms().join("a.sfc")).unwrap(), b"NEW");
}

#[test]
fn a_part_that_is_a_link_is_replaced_without_touching_what_it_leads_to() {
    #[cfg(unix)]
    {
        let server = Server::start(vec![("/ok", Answer::File(b"NEW".to_vec()))]);
        let rig = Rig::new(&[("store.test", &server)]);
        let outside = rig.dir.path().join("outside.txt");
        std::fs::write(&outside, b"keep").unwrap();
        std::os::unix::fs::symlink(&outside, rig.roms().join("a.sfc.part")).unwrap();
        rig.get(&plan("http://store.test/ok", None, None), &rig.rw, "a.sfc").unwrap();
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
        assert_eq!(std::fs::read(rig.roms().join("a.sfc")).unwrap(), b"NEW");
    }
}

#[test]
fn a_read_only_folder_a_missing_secret_or_a_bad_place_send_nothing() {
    let server = Server::start(vec![("/rom", Answer::File(b"ROM".to_vec()))]);
    let rig = Rig::new(&[("store.test", &server)]);
    let url = "http://store.test/rom";
    assert_eq!(rig.get(&plan(url, None, bearer()), &rig.ro, "a.sfc").unwrap_err(), DownloadError::ReadOnly);
    let missing = Some(DownloadAuth { secret: "nope".into(), header: None, scheme: None });
    assert_eq!(rig.get(&plan(url, None, missing), &rig.rw, "a.sfc").unwrap_err(), DownloadError::SecretMissing("nope".into()));
    rig.settings.set_secret("broken", "line\r\nX-Evil: 1").unwrap();
    let broken = Some(DownloadAuth { secret: "broken".into(), header: None, scheme: None });
    assert_eq!(rig.get(&plan(url, None, broken), &rig.rw, "a.sfc").unwrap_err(), DownloadError::SecretUnusable("broken".into()));
    for rom in ["../escape.sfc", "", "/etc/a.sfc"] {
        assert!(matches!(rig.get(&plan(url, None, None), &rig.rw, rom).unwrap_err(), DownloadError::Place(_)), "{rom}");
    }
    assert!(matches!(rig.get(&plan(url, None, None), "h-revoked", "a.sfc").unwrap_err(), DownloadError::Place(_)));
    std::fs::create_dir(rig.roms().join("dir.sfc")).unwrap();
    assert!(matches!(rig.get(&plan(url, None, None), &rig.rw, "dir.sfc").unwrap_err(), DownloadError::Place(_)));
    assert!(server.seen().is_empty());
}

#[test]
fn a_plan_the_manifest_does_not_list_is_refused() {
    let server = Server::start(vec![("/rom", Answer::File(b"ROM".to_vec()))]);
    let rig = Rig::with_manifest(&MANIFEST.replace("install = [\"download\"]", "install = [\"handoff\"]"), &[("store.test", &server)]);
    let err = rig.get(&plan("http://store.test/rom", None, None), &rig.rw, "a.sfc").unwrap_err();
    assert_eq!(err, DownloadError::Plan("the manifest's [library] install does not list \"download\"".into()));
    assert!(server.seen().is_empty());
}

#[test]
fn a_known_size_larger_than_the_free_room_is_refused_before_writing() {
    let server = Server::start(vec![("/rom", Answer::Short(usize::MAX / 2, Vec::new()))]);
    let rig = Rig::new(&[("store.test", &server)]);
    let err = rig.get(&plan("http://store.test/rom", None, None), &rig.rw, "a.sfc").unwrap_err();
    assert!(matches!(err, DownloadError::NoSpace { .. }), "{err:?}");
    assert!(rig.files().is_empty());
}

#[test]
fn uninstall_removes_the_file_only() {
    let rig = Rig::new(&[]);
    std::fs::create_dir_all(rig.roms().join("snes")).unwrap();
    std::fs::write(rig.roms().join("snes/a.sfc"), b"rom").unwrap();
    std::fs::write(rig.roms().join("snes/a.sfc.part"), b"half").unwrap();
    std::fs::write(rig.roms().join("snes/b.sfc"), b"other").unwrap();
    assert_eq!(remove_rom(&rig.target(), &rig.rw, "snes/a.sfc"), Ok(true));
    assert_eq!(remove_rom(&rig.target(), &rig.rw, "snes/a.sfc"), Ok(false));
    assert_eq!(rig.files(), ["snes/b.sfc"]);
    assert_eq!(remove_rom(&rig.target(), &rig.ro, "a.sfc"), Err(DownloadError::ReadOnly));
    #[cfg(unix)]
    {
        let outside = rig.dir.path().join("outside.sfc");
        std::fs::write(&outside, b"keep").unwrap();
        std::os::unix::fs::symlink(&outside, rig.roms().join("link.sfc")).unwrap();
        assert!(matches!(remove_rom(&rig.target(), &rig.rw, "link.sfc"), Err(DownloadError::Place(_))));
        assert!(outside.exists());
    }
}

fn png(n: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(n, 7);
    bytes
}

fn cover(url: &str, auth: Option<DownloadAuth>) -> StoreCover {
    StoreCover { url: url.into(), auth }
}

/// Every file of `dir`, by name.
fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> =
        std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    out.sort();
    out
}

#[test]
fn a_cover_comes_from_the_granted_server_with_the_token_and_lands_in_the_folder() {
    let jpeg = [&[0xff, 0xd8, 0xff, 0xe0][..], &[1; 100]].concat();
    let server = Server::start(vec![("/covers/1.png?v=2", Answer::File(png(2_000))), ("/covers/2", Answer::File(jpeg.clone()))]);
    let rig = Rig::new(&[]);
    rig.grant_local(&server);
    let dir = rig.dir.path().join("data/covers");
    let url = format!("{}/covers/1.png?v=2", server.origin());
    let stem = cover_stem("ext-romm-1", &url);
    assert!(stem.starts_with("ext-romm-1-") && stem.len() == "ext-romm-1-".len() + 12, "{stem}");
    assert_eq!(cover_stem("ext-romm-1", &url), stem, "the same address, the same file");
    assert_ne!(cover_stem("ext-romm-1", &format!("{url}0")), stem, "another address, another file");
    assert_eq!(existing_cover(&dir, &stem), None);

    let got = fetch_cover(&rig.target(), &cover(&url, bearer()), &dir, &stem).unwrap();
    assert_eq!(got, dir.join(format!("{stem}.png")));
    assert_eq!(std::fs::read(&got).unwrap(), png(2_000));
    assert_eq!(existing_cover(&dir, &stem), Some(got));
    assert_eq!(server.seen(), [format!("/covers/1.png?v=2 host={} auth=Bearer {TOKEN} key=", server.addr)]);
    // The type is the picture's, not the address's.
    let got = fetch_cover(&rig.target(), &cover(&format!("{}/covers/2", server.origin()), None), &dir, "b").unwrap();
    assert_eq!(got, dir.join("b.jpg"));
    assert_eq!(names(&dir), ["b.jpg".into(), format!("{stem}.png")], "no .part left");
}

#[test]
fn a_broken_jxl_download_keeps_the_cached_cover() {
    let bytes = include_bytes!("../../images/tests/fixtures/opaque-4x3.jxl");
    let server = Server::start(vec![("/good", Answer::File(bytes.to_vec())), ("/broken", Answer::File(bytes[..bytes.len() - 1].to_vec()))]);
    let rig = Rig::new(&[("store.test", &server)]);
    let dir = rig.dir.path().join("data/covers");
    let fetch = |path: &str| fetch_cover(&rig.target(), &cover(&format!("http://store.test{path}"), None), &dir, "c");
    let saved = fetch("/good").unwrap();
    assert_eq!(existing_cover(&dir, "c").as_ref(), Some(&saved));
    assert_eq!(fetch("/broken"), Err(CoverError::NotAnImage));
    assert_eq!(std::fs::read(saved).unwrap(), bytes);
}

#[test]
fn a_cover_that_is_too_large_not_a_picture_or_refused_leaves_no_file() {
    let server = Server::start(vec![
        ("/big", Answer::Short(5 * 1024 * 1024, Vec::new())),
        ("/big-unsized", Answer::Unsized(png(MAX_COVER_BYTES as usize + 10))),
        ("/just-right", Answer::Unsized(png(MAX_COVER_BYTES as usize))),
        ("/html", Answer::File(b"<html>not found</html>".to_vec())),
        ("/gone", Answer::Status(404)),
        ("/short", Answer::Short(10_000, png(100))),
    ]);
    let rig = Rig::new(&[("store.test", &server)]);
    let dir = rig.dir.path().join("data/covers");
    let fetch = |path: &str| fetch_cover(&rig.target(), &cover(&format!("http://store.test{path}"), None), &dir, "c");
    assert_eq!(fetch("/big"), Err(CoverError::TooLarge), "refused by its length");
    assert_eq!(fetch("/big-unsized"), Err(CoverError::TooLarge), "not read past the cap");
    assert_eq!(fetch("/html"), Err(CoverError::NotAnImage));
    assert_eq!(fetch("/gone"), Err(CoverError::Fetch(DownloadError::Status(404))));
    assert!(matches!(fetch("/short"), Err(CoverError::Fetch(DownloadError::Incomplete { .. } | DownloadError::Network(_)))));
    assert!(names(&dir).is_empty(), "{:?}", names(&dir));
    assert_eq!(fetch("/just-right").unwrap(), dir.join("c.png"));
    assert_eq!(CoverError::NotAnImage.to_string(), "the answer is not a PNG, JPEG, WebP, GIF or JPEG XL picture");
    for kind in [&b"GIF89a..."[..], b"RIFF\0\0\0\0WEBPVP8 "] {
        assert!(picture_type(kind).is_some());
    }
    assert_eq!(picture_type(b"RIFF\0\0\0\0WAVE"), None);
}

#[test]
fn a_cover_on_an_origin_not_granted_or_with_a_missing_secret_sends_nothing() {
    let server = Server::start(vec![("/c.png", Answer::File(png(100)))]);
    let rig = Rig::new(&[("store.test", &server)]);
    let dir = rig.dir.path().join("data/covers");
    let err = fetch_cover(&rig.target(), &cover(&format!("{}/c.png?token=abc", server.origin()), bearer()), &dir, "c").unwrap_err();
    assert!(matches!(&err, CoverError::Fetch(DownloadError::NotAllowed(shown)) if !shown.contains("token=")), "{err:?}");
    assert!(!err.to_string().contains(TOKEN) && !err.to_string().contains("abc"), "{err}");
    let missing = Some(DownloadAuth { secret: "nope".into(), header: None, scheme: None });
    let err = fetch_cover(&rig.target(), &cover("http://store.test/c.png", missing), &dir, "c").unwrap_err();
    assert_eq!(err, CoverError::Fetch(DownloadError::SecretMissing("nope".into())));
    let err = fetch_cover(&rig.target(), &cover("http://me:pw@store.test/c.png", None), &dir, "c").unwrap_err();
    assert!(matches!(err, CoverError::Fetch(DownloadError::Plan(_))), "{err:?}");
    assert!(server.seen().is_empty());
    assert!(names(&dir).is_empty());
}
