//! A throwaway local server that behaves like Sunshine's app API: basic
//! auth, the list sorted by name after a save, deletions by index, the
//! `index` key taken off what is stored and unknown keys kept. In its
//! Apollo flavour it refuses basic auth, signs in with `POST /api/login`
//! (a session cookie) and saves and deletes applications by `uuid`. It is
//! stricter than Apollo 0.4.6 on purpose: it refuses an `index` (Apollo
//! drops it) and sorts the list by name like Sunshine (Apollo appends), so
//! an application addressed by index by mistake lands somewhere else.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use base64::Engine;
use serde_json::{json, Value};

use crate::api::{Client, Dialect, Error, Place};
use crate::entry::{Entry, MARKER};
use crate::sync::{remove_all, sync, Report};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Flavor {
    #[default]
    Sunshine,
    Apollo,
}

#[derive(Default)]
struct State {
    apps: Vec<Value>,
    /// Request lines (`GET /api/apps`), in order.
    log: Vec<String>,
    /// Answers every request with this status instead (redirects send a `Location`).
    force: Option<u16>,
    flavor: Flavor,
    /// The last `uuid` handed out to a new application (Apollo).
    next_uuid: usize,
}

struct Mock {
    address: String,
    state: Arc<Mutex<State>>,
}

const USER: &str = "sunny";
const PASS: &str = "p@ss:word";

impl Mock {
    fn start(apps: Vec<Value>) -> Self {
        Self::start_with(apps, Flavor::Sunshine)
    }

    fn start_apollo(apps: Vec<Value>) -> Self {
        Self::start_with(apps, Flavor::Apollo)
    }

    fn start_with(apps: Vec<Value>, flavor: Flavor) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State { apps, flavor, ..Default::default() }));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(stream, &shared);
            }
        });
        Self { address, state }
    }

    fn client(&self) -> Client {
        Client::new(&self.address, USER, PASS).unwrap()
    }

    fn apps(&self) -> Vec<Value> {
        self.state.lock().unwrap().apps.clone()
    }

    fn names(&self) -> Vec<String> {
        self.apps().iter().map(|a| a["name"].as_str().unwrap_or("").to_string()).collect()
    }

    fn log(&self) -> Vec<String> {
        self.state.lock().unwrap().log.clone()
    }

    fn force(&self, status: u16) {
        self.state.lock().unwrap().force = Some(status);
    }
}

fn answer(mut stream: std::net::TcpStream, state: &Mutex<State>) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let header = |name: &str| {
        head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    };
    let length = header("content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    let mut body = vec![0u8; length];
    if stream.read_exact(&mut body).is_err() {
        return;
    }
    let line = head.lines().next().unwrap_or("").to_string();
    let mut parts = line.split(' ');
    let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let mut st = state.lock().unwrap();
    st.log.push(format!("{method} {path}"));
    let expected = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{PASS}")));
    let (status, reply, extra) = if let Some(code) = st.force {
        (code, json!({ "status": false, "error": "forced" }), if code == 307 { "Location: /welcome\r\n" } else { "" })
    } else if st.flavor == Flavor::Apollo {
        apollo(&mut st, &method, &path, &body, header("content-type"), header("cookie"))
    } else if header("authorization").as_deref() != Some(expected.as_str()) {
        (401, json!({ "status_code": 401, "status": false, "error": "Unauthorized" }), "")
    } else {
        let (s, r) = route(&mut st, &method, &path, &body, header("content-type"));
        (s, r, "")
    };
    // A null reply stands for an empty body (Apollo's login answer).
    let text = if reply.is_null() { String::new() } else { reply.to_string() };
    let out = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(out.as_bytes());
}

fn bad(msg: &str) -> (u16, Value) {
    (400, json!({ "status_code": 400, "status": false, "error": msg }))
}

fn route(st: &mut State, method: &str, path: &str, body: &[u8], content_type: Option<String>) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/apps") => (200, json!({ "env": {}, "apps": st.apps })),
        ("POST", "/api/apps") => {
            if content_type.as_deref() != Some("application/json") {
                return bad("Content type mismatch");
            }
            let Ok(mut app) = serde_json::from_slice::<Value>(body) else { return bad("bad json") };
            let index = app["index"].as_i64().unwrap_or(-2);
            app.as_object_mut().unwrap().remove("index");
            if index == -1 {
                st.apps.push(app);
            } else if index >= 0 && (index as usize) < st.apps.len() {
                st.apps[index as usize] = app;
            } else {
                return bad("index");
            }
            st.apps.sort_by(|a, b| a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")));
            (200, json!({ "status": true }))
        }
        ("DELETE", p) if p.starts_with("/api/apps/") => {
            let Ok(i) = p["/api/apps/".len()..].parse::<usize>() else { return bad("index") };
            if i >= st.apps.len() {
                return bad("out of range");
            }
            st.apps.remove(i);
            (200, json!({ "status": true, "result": format!("application {i} deleted") }))
        }
        _ => (404, json!({ "status_code": 404, "error": "Not Found" })),
    }
}

/// The session cookie the Apollo flavour hands out at its login, named
/// the way Apollo 0.4.6 names it.
const SESSION: &str = "auth=test-session";

/// Apollo's side of the mock: the login, and the app routes behind the
/// session cookie. Basic auth (and anything without the cookie) is a 401.
fn apollo(
    st: &mut State,
    method: &str,
    path: &str,
    body: &[u8],
    content_type: Option<String>,
    cookie: Option<String>,
) -> (u16, Value, &'static str) {
    if (method, path) == ("POST", "/api/login") {
        let creds = serde_json::from_slice::<Value>(body).unwrap_or(Value::Null);
        if creds["username"].as_str() == Some(USER) && creds["password"].as_str() == Some(PASS) {
            // Real Apollo answers its login with an empty body (a null
            // reply below) and the `auth` cookie; the cookie is the answer.
            return (200, Value::Null, "Set-Cookie: auth=test-session; Path=/; HttpOnly\r\n");
        }
        return (401, json!({ "status_code": 401, "status": false, "error": "Unauthorized" }), "");
    }
    if cookie.as_deref() != Some(SESSION) {
        return (401, json!({ "status_code": 401, "status": false, "error": "Unauthorized" }), "");
    }
    let (s, r) = route_apollo(st, method, path, body, content_type);
    (s, r, "")
}

fn route_apollo(st: &mut State, method: &str, path: &str, body: &[u8], content_type: Option<String>) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/apps") => (200, json!({ "env": {}, "apps": st.apps })),
        ("POST", "/api/apps") => {
            if content_type.as_deref() != Some("application/json") {
                return bad("Content type mismatch");
            }
            let Ok(mut app) = serde_json::from_slice::<Value>(body) else { return bad("bad json") };
            if app.get("index").is_some() {
                return bad("index");
            }
            let found = app["uuid"].as_str().and_then(|u| st.apps.iter().position(|a| a["uuid"].as_str() == Some(u)));
            match found {
                // The application of that `uuid` is replaced.
                Some(i) => st.apps[i] = app,
                None => {
                    st.next_uuid += 1;
                    app["uuid"] = json!(format!("uuid-{}", st.next_uuid));
                    st.apps.push(app);
                }
            }
            st.apps.sort_by(|a, b| a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")));
            (200, json!({ "status": true }))
        }
        ("POST", "/api/apps/delete") => {
            let Ok(what) = serde_json::from_slice::<Value>(body) else { return bad("bad json") };
            let Some(uuid) = what["uuid"].as_str() else { return bad("uuid") };
            let Some(i) = st.apps.iter().position(|a| a["uuid"].as_str() == Some(uuid)) else { return bad("uuid") };
            st.apps.remove(i);
            (200, json!({ "status": true }))
        }
        _ => (404, json!({ "status_code": 404, "error": "Not Found" })),
    }
}

fn game(id: &str, name: &str) -> Entry {
    Entry {
        id: id.into(),
        name: name.into(),
        cmd: format!("heronite --launch {id}"),
        image_path: Some(format!("/covers/{id}.png")),
        undo: Some(format!("heronite --stop {id}")),
    }
}

fn users_apps() -> Vec<Value> {
    vec![
        json!({ "name": "Desktop", "image-path": "desktop.png" }),
        json!({ "name": "Steam Big Picture", "detached": ["steam://open/bigpicture"], "image-path": "steam.png" }),
    ]
}

#[test]
fn first_sync_adds_entries_and_leaves_the_users_apps_alone() {
    let mock = Mock::start(users_apps());
    let report = sync(&mock.client(), &[game("gog_1", "Zeta"), game("legendary_2", "Alpha")]).unwrap();
    assert_eq!(report, Report { added: 2, updated: 0, removed: 0 });
    assert_eq!(mock.names(), ["Alpha", "Desktop", "Steam Big Picture", "Zeta"]);
    let apps = mock.apps();
    assert_eq!(apps[1], users_apps()[0]);
    assert_eq!(apps[2], users_apps()[1]);
    assert_eq!(apps[0][MARKER], "legendary_2");
    assert_eq!(apps[0]["cmd"], "heronite --launch legendary_2");
    assert_eq!(apps[0]["prep-cmd"][0]["undo"], "heronite --stop legendary_2");
    assert!(apps[0].get("index").is_none());
}

#[test]
fn a_second_sync_with_nothing_new_only_reads() {
    let mock = Mock::start(users_apps());
    let wanted = [game("gog_1", "Zeta"), game("legendary_2", "Alpha")];
    sync(&mock.client(), &wanted).unwrap();
    let before = mock.log().len();
    let report = sync(&mock.client(), &wanted).unwrap();
    assert!(!report.changed());
    assert_eq!(mock.log()[before..], ["GET /api/apps"]);
}

#[test]
fn renames_update_in_place_and_keep_keys_the_user_added() {
    let mock = Mock::start(users_apps());
    let client = mock.client();
    sync(&client, &[game("gog_1", "Zeta"), game("legendary_2", "Alpha"), game("nile_3", "Mid")]).unwrap();
    // The user gave one entry a log file in Sunshine's web UI.
    {
        let mut st = mock.state.lock().unwrap();
        let i = st.apps.iter().position(|a| a[MARKER] == "gog_1").unwrap();
        st.apps[i]["output"] = json!("zeta.log");
    }
    // Both renames move their entries across the sorted list.
    let report = sync(&client, &[game("gog_1", "Aardvark"), game("legendary_2", "Zulu"), game("nile_3", "Mid")]).unwrap();
    assert_eq!(report, Report { added: 0, updated: 2, removed: 0 });
    assert_eq!(mock.names(), ["Aardvark", "Desktop", "Mid", "Steam Big Picture", "Zulu"]);
    let apps = mock.apps();
    assert_eq!(apps[0][MARKER], "gog_1");
    assert_eq!(apps[0]["output"], "zeta.log");
    assert_eq!(apps[4][MARKER], "legendary_2");
}

#[test]
fn games_that_leave_are_removed_but_the_users_apps_stay() {
    let mut apps = users_apps();
    // An app of the user's that looks like one of Heronite's but has no marker.
    apps.push(json!({ "name": "Hand-made", "cmd": "heronite --launch gog_9" }));
    let mock = Mock::start(apps);
    let client = mock.client();
    sync(&client, &[game("a_1", "B"), game("a_2", "Ha"), game("a_3", "Zz")]).unwrap();
    let report = sync(&client, &[game("a_2", "Ha")]).unwrap();
    assert_eq!(report, Report { added: 0, updated: 0, removed: 2 });
    assert_eq!(mock.names(), ["Desktop", "Ha", "Hand-made", "Steam Big Picture"]);
    assert_eq!(remove_all(&client).unwrap(), 1);
    assert_eq!(mock.names(), ["Desktop", "Hand-made", "Steam Big Picture"]);
}

#[test]
fn duplicate_entries_of_one_game_are_cleaned_up() {
    let [desktop, steam] = <[Value; 2]>::try_from(users_apps()).unwrap();
    let apps = vec![desktop, game("gog_1", "Quail").to_app(), game("gog_1", "Quail").to_app(), steam];
    let mock = Mock::start(apps);
    let report = sync(&mock.client(), &[game("gog_1", "Quail"), game("gog_1", "Quail")]).unwrap();
    assert_eq!(report, Report { added: 0, updated: 0, removed: 1 });
    assert_eq!(mock.names(), ["Desktop", "Quail", "Steam Big Picture"]);
}

#[test]
fn errors_say_what_is_wrong() {
    let mock = Mock::start(users_apps());
    let wrong = Client::new(&mock.address, USER, "nope").unwrap();
    assert_eq!(sync(&wrong, &[game("gog_1", "Q")]), Err(Error::Unauthorized));
    // Nothing was changed by the refused attempt.
    assert_eq!(mock.apps(), users_apps());

    mock.force(307);
    assert_eq!(mock.client().apps(), Err(Error::NotSetUp));
    mock.force(403);
    assert_eq!(mock.client().apps(), Err(Error::Forbidden));
    mock.force(500);
    assert!(matches!(mock.client().apps(), Err(Error::Api(e)) if e.contains("500") && e.contains("forced")));

    // Nothing listens on a port that was just freed.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let gone = Client::new(&format!("http://127.0.0.1:{port}"), USER, PASS).unwrap();
    assert!(matches!(gone.apps(), Err(Error::Unreachable(_))));
    assert_eq!(Client::new("ftp://x", USER, PASS).err(), Some(Error::BadAddress));
}

#[test]
fn an_empty_or_missing_list_reads_as_no_apps() {
    let mock = Mock::start(Vec::new());
    assert!(mock.client().apps().unwrap().is_empty());
    let report = sync(&mock.client(), &[game("gog_1", "Quail")]).unwrap();
    assert_eq!(report.added, 1);
}

#[test]
fn sunshine_is_found_out_on_the_first_read() {
    let mock = Mock::start(users_apps());
    let client = mock.client();
    assert_eq!(client.dialect(), None);
    client.apps().unwrap();
    assert_eq!(client.dialect(), Some(Dialect::Sunshine));
}

#[test]
fn a_host_that_does_not_let_the_request_through_stays_unknown() {
    // Nothing answering, or an answer Sunshine and Apollo both give before
    // looking at the sign-in, says nothing about which one it is.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let gone = Client::new(&format!("http://127.0.0.1:{port}"), USER, PASS).unwrap();
    assert!(matches!(gone.apps(), Err(Error::Unreachable(_))));
    assert_eq!(gone.dialect(), None);

    let mock = Mock::start(users_apps());
    let client = mock.client();
    mock.force(307);
    assert_eq!(client.apps(), Err(Error::NotSetUp));
    mock.force(403);
    assert_eq!(client.apps(), Err(Error::Forbidden));
    assert_eq!(client.dialect(), None);
    // Once the host lets a request through, the same client finds out.
    mock.state.lock().unwrap().force = None;
    client.apps().unwrap();
    assert_eq!(client.dialect(), Some(Dialect::Sunshine));
}

/// The user's own applications on an Apollo: every one carries a `uuid`.
fn apollo_users_apps() -> Vec<Value> {
    vec![
        json!({ "name": "Desktop", "image-path": "desktop.png", "uuid": "43269E78-52ED-6F2F-0E97-E47EA126B919" }),
        json!({ "name": "Steam Big Picture", "detached": ["steam://open/bigpicture"], "image-path": "steam.png", "uuid": "9B0C1D2E-3F4A-4B5C-8D6E-7F8091A2B3C4" }),
    ]
}

#[test]
fn apollo_is_found_out_and_synced_by_uuid() {
    let mock = Mock::start_apollo(apollo_users_apps());
    let client = mock.client();
    let report = sync(&client, &[game("gog_1", "Zeta"), game("legendary_2", "Alpha")]).unwrap();
    assert_eq!(report, Report { added: 2, updated: 0, removed: 0 });
    assert_eq!(client.dialect(), Some(Dialect::Apollo));
    assert_eq!(mock.names(), ["Alpha", "Desktop", "Steam Big Picture", "Zeta"]);
    // The user's own applications kept their uuids and were not touched.
    let apps = mock.apps();
    assert_eq!(apps[1], apollo_users_apps()[0]);
    assert_eq!(apps[2], apollo_users_apps()[1]);
    // Heronite's were given uuids by Apollo.
    assert_eq!(apps[0][MARKER], "legendary_2");
    assert!(apps[0]["uuid"].as_str().is_some_and(|u| !u.is_empty()));
    assert_eq!(apps[3][MARKER], "gog_1");
    // One login served the whole sync, and nothing was deleted by index.
    let log = mock.log();
    assert_eq!(log.iter().filter(|l| l.as_str() == "POST /api/login").count(), 1, "{log:?}");
    assert!(log.iter().all(|l| !l.starts_with("DELETE")), "{log:?}");
}

#[test]
fn apollo_a_second_sync_with_nothing_new_only_reads() {
    let mock = Mock::start_apollo(apollo_users_apps());
    let wanted = [game("gog_1", "Zeta")];
    sync(&mock.client(), &wanted).unwrap();
    let before = mock.log().len();
    let report = sync(&mock.client(), &wanted).unwrap();
    assert!(!report.changed());
    // A fresh client finds Apollo out — basic auth refused, the login,
    // the read — and then only reads.
    assert_eq!(mock.log()[before..], ["GET /api/apps", "POST /api/login", "GET /api/apps"]);
}

#[test]
fn apollo_updates_and_removals_go_by_uuid() {
    let mock = Mock::start_apollo(apollo_users_apps());
    let client = mock.client();
    sync(&client, &[game("gog_1", "Zeta"), game("legendary_2", "Alpha"), game("nile_3", "Mid")]).unwrap();
    let zeta_uuid = mock.apps().iter().find(|a| a[MARKER] == "gog_1").unwrap()["uuid"].clone();
    // Rename one entry and drop the other two.
    let report = sync(&client, &[game("gog_1", "Aardvark")]).unwrap();
    assert_eq!(report, Report { added: 0, updated: 1, removed: 2 });
    assert_eq!(mock.names(), ["Aardvark", "Desktop", "Steam Big Picture"]);
    // The rename replaced the application of the same uuid, not a new one.
    let renamed = mock.apps().into_iter().find(|a| a[MARKER] == "gog_1").unwrap();
    assert_eq!(renamed["uuid"], zeta_uuid);
    assert_eq!(remove_all(&client).unwrap(), 1);
    assert_eq!(mock.names(), ["Desktop", "Steam Big Picture"]);
    assert!(mock.log().iter().any(|l| l == "POST /api/apps/delete"));
}

#[test]
fn apollo_saves_by_the_place_not_by_what_the_application_carries() {
    let mock = Mock::start_apollo(apollo_users_apps());
    let client = mock.client();
    let apps = client.apps().unwrap();
    // An application without its `uuid` still replaces the one at its place.
    client.save(&json!({ "name": "My Desktop" }), Some(&Place::of(0, &apps[0]))).unwrap();
    // A copy that carries a `uuid`, saved as a new one, leaves the original alone.
    client.save(&apps[1], None).unwrap();
    let after = mock.apps();
    assert_eq!(after.len(), 3);
    assert!(after.iter().any(|a| a["name"] == "My Desktop" && a["uuid"] == apps[0]["uuid"]));
    assert!(!after.iter().any(|a| a["name"] == "Desktop"));
    let steam: Vec<&Value> = after.iter().filter(|a| a["name"] == "Steam Big Picture").collect();
    assert_eq!(steam.len(), 2);
    assert_ne!(steam[0]["uuid"], steam[1]["uuid"]);
    // A place without a `uuid` is refused rather than saved as a new application.
    let nowhere = Place::of(0, &json!({ "name": "Desktop" }));
    assert!(matches!(client.save(&json!({ "name": "X" }), Some(&nowhere)), Err(Error::Api(_))));
    assert_eq!(mock.apps().len(), 3);
}

#[test]
fn apollo_refuses_a_wrong_password_like_sunshine() {
    let mock = Mock::start_apollo(apollo_users_apps());
    let wrong = Client::new(&mock.address, USER, "nope").unwrap();
    assert_eq!(sync(&wrong, &[game("gog_1", "Q")]), Err(Error::Unauthorized));
    assert_eq!(mock.apps(), apollo_users_apps());
}
