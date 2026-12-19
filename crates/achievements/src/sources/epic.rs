//! Epic Games Store: the store's own GraphQL (`launcher.store.epicgames.com`),
//! the one the Epic launcher and legendary (`get_game_achievements*`) use.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use chrono::{DateTime, Utc};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_epic::cmd::Legendary;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{Ctx, Fetch};
use crate::model::{Achievement, AchievementSet, Source};

pub const STORE_BASE: &str = "https://launcher.store.epicgames.com";

const LAUNCHER_USER_AGENT: &str = "EpicGamesLauncher/14.0.8-22004686+++Portal+Release-Live";

const DEFINITIONS_QUERY: &str = "query Achievement($sandboxId: String!, $locale: String!) { \
    Achievement { productAchievementsRecordBySandbox(sandboxId: $sandboxId, locale: $locale) { \
    sandboxId totalAchievements achievements { achievement { \
    name hidden unlockedDisplayName lockedDisplayName unlockedDescription lockedDescription \
    unlockedIconLink lockedIconLink XP rarity { percent } } } } } }";

const PLAYER_QUERY: &str = "query PlayerAchievement($epicAccountId: String!, $sandboxId: String!) { \
    PlayerAchievement { playerAchievementGameRecordsBySandbox(epicAccountId: $epicAccountId, sandboxId: $sandboxId) { \
    records { playerAchievements { playerAchievement { achievementName unlocked unlockDate } } } } } }";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Definition {
    name: String,
    #[serde(default)]
    hidden: bool,
    unlocked_display_name: Option<String>,
    locked_display_name: Option<String>,
    unlocked_description: Option<String>,
    locked_description: Option<String>,
    unlocked_icon_link: Option<String>,
    locked_icon_link: Option<String>,
    #[serde(rename = "XP")]
    xp: Option<f64>,
    rarity: Option<Rarity>,
}

#[derive(Debug, Deserialize)]
struct Rarity {
    percent: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Earned {
    achievement_name: String,
    #[serde(default)]
    unlocked: bool,
    unlock_date: Option<String>,
}

fn data(doc: &Value) -> Result<&Value, String> {
    let errors = doc.get("errors").and_then(Value::as_array).filter(|e| !e.is_empty());
    match (doc.get("data").filter(|d| !d.is_null()), errors) {
        (Some(data), None) => Ok(data),
        (_, Some(_)) => Err("Epic refused the request".into()),
        (None, None) => Err("Epic answered something unexpected".into()),
    }
}

fn parse_definitions(doc: &Value) -> Result<Option<Vec<Definition>>, String> {
    let record = data(doc)?.pointer("/Achievement/productAchievementsRecordBySandbox").filter(|r| !r.is_null());
    let Some(list) = record.and_then(|r| r.get("achievements")).filter(|l| !l.is_null()) else { return Ok(None) };
    let items = list.as_array().ok_or("Epic answered something unexpected")?;
    let defs = items
        .iter()
        .filter_map(|item| item.get("achievement"))
        .map(|a| Definition::deserialize(a).map_err(|e| format!("Epic answered something unexpected: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((!defs.is_empty()).then_some(defs))
}

/// What the account earned, by achievement name.
fn parse_progress(doc: &Value) -> Result<HashMap<String, Earned>, String> {
    let records = data(doc)?.pointer("/PlayerAchievement/playerAchievementGameRecordsBySandbox/records").and_then(Value::as_array);
    let mut earned: HashMap<String, Earned> = HashMap::new();
    for item in records.into_iter().flatten().filter_map(|r| r.get("playerAchievements")).filter_map(Value::as_array).flatten() {
        let Some(entry) = item.get("playerAchievement") else { continue };
        let e = Earned::deserialize(entry).map_err(|e| format!("Epic answered something unexpected: {e}"))?;
        let already = earned.get(&e.achievement_name).is_some_and(|old| old.unlocked);
        if !already {
            earned.insert(e.achievement_name.clone(), e);
        }
    }
    Ok(earned)
}

fn parse_date(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text).ok().map(|d| d.with_timezone(&Utc))
}

fn first_text(a: Option<String>, b: Option<String>) -> String {
    [a, b].into_iter().flatten().find(|t| !t.is_empty()).unwrap_or_default()
}

fn build_set(namespace: &str, defs: Vec<Definition>, mut earned: HashMap<String, Earned>) -> AchievementSet {
    let achievements = defs
        .into_iter()
        .map(|d| {
            let got = earned.remove(&d.name).filter(|e| e.unlocked);
            Achievement {
                name: first_text(d.unlocked_display_name, d.locked_display_name),
                description: first_text(d.unlocked_description, d.locked_description),
                hidden: d.hidden,
                icon: d.unlocked_icon_link.unwrap_or_default(),
                icon_locked: d.locked_icon_link.unwrap_or_default(),
                unlocked: got.is_some(),
                unlocked_at: got.and_then(|e| e.unlock_date).as_deref().and_then(parse_date),
                rarity: d.rarity.and_then(|r| r.percent).map(|p| p as f32),
                points: d.xp.filter(|x| *x >= 0.).map(|x| x.round() as u32),
                id: d.name,
                ..Default::default()
            }
        })
        .collect();
    AchievementSet {
        source: Source::Epic,
        external_id: namespace.into(),
        title: None,
        fetched_at: Utc::now(),
        lang: None,
        achievements,
        groups: Vec::new(),
        unknown: Default::default(),
    }
}

fn locale(lang: &str) -> &'static str {
    let lang = lang.to_ascii_lowercase();
    if lang.starts_with("pt") {
        "pt-BR"
    } else if lang.starts_with("es") {
        "es-ES"
    } else if lang.starts_with("de") {
        "de-DE"
    } else if lang.starts_with("fr") {
        "fr-FR"
    } else if lang.starts_with("zh") {
        "zh-CN"
    } else if lang.starts_with("ru") {
        "ru"
    } else {
        "en-US"
    }
}

fn namespace(paths: &DataPaths, app_name: &str) -> Option<String> {
    let file = paths.legendary_config_dir().join("metadata").join(format!("{app_name}.json"));
    let doc = json_store::read_value(&file).ok()?;
    doc.pointer("/metadata/namespace").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string)
}

struct Session {
    account_id: String,
    token: String,
    fresh: bool,
}

fn read_session(paths: &DataPaths) -> Option<Session> {
    let doc = json_store::read_value(&paths.legendary_config_dir().join("user.json")).ok()?;
    let text = |k: &str| doc.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let fresh = text("expires_at").and_then(|t| parse_date(&t)).is_none_or(|at| at > Utc::now() + chrono::Duration::seconds(60));
    Some(Session { account_id: text("account_id")?, token: text("access_token")?, fresh })
}

fn credentials_with(paths: &DataPaths, renew: impl FnOnce() -> Result<(), String>) -> Result<Option<(String, String)>, String> {
    let mut session = read_session(paths);
    if session.as_ref().is_some_and(|s| !s.fresh) {
        renew()?;
        session = read_session(paths);
    }
    Ok(session.filter(|s| s.fresh).map(|s| (s.account_id, s.token)))
}

fn credentials(paths: &DataPaths) -> Result<Option<(String, String)>, String> {
    credentials_with(paths, || renew(paths))
}

/// `legendary status`, which renews the sign-in.
fn renew(paths: &DataPaths) -> Result<(), String> {
    let legendary = Legendary::locate(paths).map_err(|e| e.to_string())?;
    legendary.run(&["status"], &[]).map(drop).map_err(|e| format!("{e:#}"))
}

fn post(ctx: &Ctx, base: &str, token: &str, query: &str, variables: Value) -> Result<Value, String> {
    let body = json!({ "query": query, "variables": variables }).to_string();
    let response = ctx
        .http
        .post(format!("{base}/graphql"))
        .header("Content-Type", "application/json")
        .header("User-Agent", LAUNCHER_USER_AGENT)
        .header("Authorization", &format!("Bearer {token}"))
        .body(body)
        .send()
        .map_err(|e| format!("Epic: {e:#}"))?;
    if !response.ok() {
        return Err(format!("Epic: HTTP {}", response.status));
    }
    response.json::<Value>().map_err(|_| "Epic answered something unexpected".into())
}

pub fn fetch(ctx: &Ctx, app_name: &str) -> Fetch {
    fetch_from(ctx, STORE_BASE, app_name, credentials)
}

/// The live reads renew an expired sign-in at most this often: renewing
/// runs legendary, and a live read comes every 30 s.
const RENEW_EVERY: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// When a live read last renewed the sign-in.
static LAST_RENEW: Mutex<Option<Instant>> = Mutex::new(None);

/// [`fetch`] while the game runs: with the game's achievements already in
/// `old`, only the account's unlocks are asked (one request), and they are
/// marked on a copy of it.
pub fn fetch_live(ctx: &Ctx, app_name: &str, old: Option<&AchievementSet>) -> Fetch {
    live_from(ctx, STORE_BASE, app_name, old, |paths| live_credentials(paths, &LAST_RENEW, || renew(paths)))
}

/// [`credentials`] that renews an expired sign-in at most once per [`RENEW_EVERY`] (`last`).
fn live_credentials(
    paths: &DataPaths,
    last: &Mutex<Option<Instant>>,
    renew: impl FnOnce() -> Result<(), String>,
) -> Result<Option<(String, String)>, String> {
    match read_session(paths) {
        Some(s) if s.fresh => return Ok(Some((s.account_id, s.token))),
        None => return Ok(None),
        Some(_) => {}
    }
    {
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|at| at.elapsed() < RENEW_EVERY) {
            return Err("the Epic sign-in expired; it is renewed again later".into());
        }
        *last = Some(Instant::now());
    }
    credentials_with(paths, renew)
}

fn live_from(
    ctx: &Ctx,
    base: &str,
    app_name: &str,
    old: Option<&AchievementSet>,
    creds: impl FnOnce(&DataPaths) -> Result<Option<(String, String)>, String>,
) -> Fetch {
    if !heronite_epic::user::is_logged_in(ctx.paths) {
        return Fetch::NeedsAccount;
    }
    let Some(namespace) = namespace(ctx.paths, app_name) else { return Fetch::None };
    let Some(old) = old.filter(|o| o.external_id == namespace && !o.achievements.is_empty()) else {
        return whole(ctx, base, app_name, creds);
    };
    let (account_id, token) = match creds(ctx.paths) {
        Ok(Some(c)) => c,
        Ok(None) => return Fetch::NeedsAccount,
        Err(e) => return Fetch::Failed(e),
    };
    let earned = match post(ctx, base, &token, PLAYER_QUERY, json!({ "sandboxId": namespace, "epicAccountId": account_id }))
        .and_then(|doc| parse_progress(&doc))
    {
        Ok(earned) => earned,
        Err(e) => return Fetch::Failed(e),
    };
    // An achievement the copy does not list (a game update added it) waits for the refresh after the game.
    Fetch::Set(with_unlocks(old, &earned))
}

/// The whole game, in the interface language (as [`super::fetch`] stamps it).
fn whole(ctx: &Ctx, base: &str, app_name: &str, creds: impl FnOnce(&DataPaths) -> Result<Option<(String, String)>, String>) -> Fetch {
    match fetch_from(ctx, base, app_name, creds) {
        Fetch::Set(mut set) => {
            set.lang = Some(ctx.lang.to_string());
            Fetch::Set(set)
        }
        other => other,
    }
}

/// `old` with the unlocks of `earned` it does not have yet (its `fetched_at` stays: the list, rarity and XP were not read again).
fn with_unlocks(old: &AchievementSet, earned: &HashMap<String, Earned>) -> AchievementSet {
    let mut set = old.clone();
    for a in set.achievements.iter_mut().filter(|a| !a.unlocked) {
        if let Some(e) = earned.get(&a.id).filter(|e| e.unlocked) {
            a.unlocked = true;
            a.unlocked_at = e.unlock_date.as_deref().and_then(parse_date);
        }
    }
    set
}

fn fetch_from(ctx: &Ctx, base: &str, app_name: &str, creds: impl FnOnce(&DataPaths) -> Result<Option<(String, String)>, String>) -> Fetch {
    if !heronite_epic::user::is_logged_in(ctx.paths) {
        return Fetch::NeedsAccount;
    }
    let Some(namespace) = namespace(ctx.paths, app_name) else { return Fetch::None };
    let (account_id, token) = match creds(ctx.paths) {
        Ok(Some(c)) => c,
        Ok(None) => return Fetch::NeedsAccount,
        Err(e) => return Fetch::Failed(e),
    };
    let result = (|| {
        let doc = post(ctx, base, &token, DEFINITIONS_QUERY, json!({ "sandboxId": namespace, "locale": locale(ctx.lang) }))?;
        let Some(defs) = parse_definitions(&doc)? else { return Ok(None) };
        let doc = post(ctx, base, &token, PLAYER_QUERY, json!({ "sandboxId": namespace, "epicAccountId": account_id }))?;
        Ok::<_, String>(Some(build_set(&namespace, defs, parse_progress(&doc)?)))
    })();
    match result {
        Ok(Some(set)) => Fetch::Set(set),
        Ok(None) => Fetch::None,
        Err(e) => Fetch::Failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Accounts;
    use chrono::TimeZone;
    use heronite_metadata::Http;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn definitions() -> Value {
        json!({"data": {"Achievement": {"productAchievementsRecordBySandbox": {
            "sandboxId": "sb", "totalAchievements": 3, "achievements": [
            {"achievement": {"name": "ACH_A", "hidden": false,
                "unlockedDisplayName": "Azarao", "lockedDisplayName": "Azarao Locked",
                "unlockedDescription": "Qualify with 1 point", "lockedDescription": "Locked description",
                "unlockedIconLink": "https://cdn/a-on", "lockedIconLink": "https://cdn/a-off",
                "XP": 15, "rarity": {"percent": 3}}},
            {"achievement": {"name": "ACH_B", "hidden": true,
                "unlockedDisplayName": "Secret", "lockedDisplayName": "",
                "unlockedDescription": "Do the secret thing", "lockedDescription": "",
                "unlockedIconLink": "https://cdn/b-on", "lockedIconLink": "https://cdn/b-off",
                "XP": 50, "rarity": {"percent": 0.1}}},
            {"achievement": {"name": "ACH_C", "hidden": false,
                "unlockedDisplayName": "Plain", "lockedDisplayName": "Plain",
                "unlockedDescription": null, "lockedDescription": null,
                "unlockedIconLink": null, "lockedIconLink": null,
                "XP": null, "rarity": null}}]}}}})
    }

    fn progress() -> Value {
        json!({"data": {"PlayerAchievement": {"playerAchievementGameRecordsBySandbox": {"records": [
            {"playerAchievements": [
                {"playerAchievement": {"achievementName": "ACH_A", "unlocked": true, "unlockDate": "2022-07-16T21:57:28.807Z"}},
                {"playerAchievement": {"achievementName": "ACH_B", "unlocked": false, "unlockDate": "N/A"}}]}]}}}})
    }

    #[test]
    fn builds_the_set_from_both_answers() {
        let defs = parse_definitions(&definitions()).unwrap().unwrap();
        let set = build_set("sb", defs, parse_progress(&progress()).unwrap());
        assert_eq!((set.source, set.external_id.as_str(), set.total(), set.unlocked()), (Source::Epic, "sb", 3, 1));
        let [a, b, c] = &set.achievements[..] else { panic!("three achievements") };
        assert_eq!((a.id.as_str(), a.name.as_str(), a.description.as_str()), ("ACH_A", "Azarao", "Qualify with 1 point"));
        assert_eq!((a.icon.as_str(), a.icon_locked.as_str()), ("https://cdn/a-on", "https://cdn/a-off"));
        assert_eq!((a.unlocked, a.hidden, a.rarity, a.points), (true, false, Some(3.), Some(15)));
        assert_eq!(a.unlocked_at, Some(Utc.with_ymd_and_hms(2022, 7, 16, 21, 57, 28).unwrap() + chrono::Duration::milliseconds(807)));
        assert_eq!((b.name.as_str(), b.hidden, b.unlocked, b.unlocked_at, b.rarity), ("Secret", true, false, None, Some(0.1)));
        assert_eq!((c.description.as_str(), c.icon.as_str(), c.points, c.rarity, c.unlocked), ("", "", None, None, false));
        assert_eq!(set.points(), Some((15, 65)));
    }

    fn write_user(paths: &DataPaths, expires_at: &str) {
        std::fs::create_dir_all(paths.legendary_config_dir().join("metadata")).unwrap();
        let user = json!({"account_id": "acc1", "access_token": "tok", "expires_at": expires_at, "displayName": "P"});
        std::fs::write(paths.legendary_config_dir().join("user.json"), user.to_string()).unwrap();
        let meta = json!({"app_name": "Fall", "metadata": {"namespace": "sb"}});
        std::fs::write(paths.legendary_config_dir().join("metadata/Fall.json"), meta.to_string()).unwrap();
    }

    fn future() -> String {
        (Utc::now() + chrono::Duration::hours(2)).to_rfc3339()
    }

    fn serve(bodies: Vec<String>) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (mut stream, body) in listener.incoming().filter_map(Result::ok).zip(bodies) {
                let mut request = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    request.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let Some((head, rest)) = text.split_once("\r\n\r\n") else {
                        if n == 0 {
                            break;
                        }
                        continue;
                    };
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if rest.len() >= length || n == 0 {
                        break;
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&request).into_owned());
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("http://{addr}"), rx)
    }

    fn run(base: &str, paths: &DataPaths, lang: &str) -> Fetch {
        let (http, accounts) = (Http::default(), Accounts::default());
        let ctx = Ctx { paths, http: &http, accounts: &accounts, lang };
        fetch_from(&ctx, base, "Fall", |p| Ok(read_session(p).map(|s| (s.account_id, s.token))))
    }

    fn progress_with(entries: Value) -> Value {
        json!({"data": {"PlayerAchievement": {"playerAchievementGameRecordsBySandbox": {"records": [{"playerAchievements": entries}]}}}})
    }

    fn run_live(base: &str, paths: &DataPaths, old: Option<&AchievementSet>) -> Fetch {
        let (http, accounts) = (Http::default(), Accounts::default());
        let ctx = Ctx { paths, http: &http, accounts: &accounts, lang: "en" };
        live_from(&ctx, base, "Fall", old, |p| Ok(read_session(p).map(|s| (s.account_id, s.token))))
    }

    #[test]
    fn a_live_read_asks_only_for_the_unlocks_of_a_known_game() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, &future());
        let old = build_set("sb", parse_definitions(&definitions()).unwrap().unwrap(), parse_progress(&progress()).unwrap());
        let unlocks = progress_with(json!([
            {"playerAchievement": {"achievementName": "ACH_A", "unlocked": true, "unlockDate": "2022-07-16T21:57:28.807Z"}},
            {"playerAchievement": {"achievementName": "ACH_C", "unlocked": true, "unlockDate": "2026-12-18T10:00:00.000Z"}}]));
        let (base, requests) = serve(vec![unlocks.to_string()]);
        let Fetch::Set(set) = run_live(&base, &paths, Some(&old)) else { panic!("a set") };
        let only = requests.recv().unwrap();
        assert!(only.contains("playerAchievementGameRecordsBySandbox") && !only.contains("productAchievementsRecordBySandbox"), "{only}");
        assert_eq!((set.total(), set.unlocked()), (3, 2));
        let c = set.achievements.iter().find(|a| a.id == "ACH_C").unwrap();
        assert_eq!(c.unlocked_at, Some(Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap()));
        let a = set.achievements.iter().find(|a| a.id == "ACH_A").unwrap();
        assert_eq!(a.unlocked_at, old.achievements[0].unlocked_at, "an unlock already known keeps its time");
    }

    #[test]
    fn a_live_read_reads_a_new_game_whole_and_leaves_unknown_names_for_later() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, &future());
        let (base, requests) = serve(vec![definitions().to_string(), progress().to_string()]);
        let Fetch::Set(set) = run_live(&base, &paths, None) else { panic!("a set") };
        assert_eq!((set.total(), set.lang.as_deref()), (3, Some("en")));
        assert!(requests.recv().unwrap().contains("productAchievementsRecordBySandbox"));

        let old = build_set("sb", parse_definitions(&definitions()).unwrap().unwrap(), HashMap::new());
        let added = progress_with(json!([
            {"playerAchievement": {"achievementName": "ACH_NEW", "unlocked": true, "unlockDate": "2026-12-18T10:00:00.000Z"}}]));
        let (base, requests) = serve(vec![added.to_string()]);
        let Fetch::Set(set) = run_live(&base, &paths, Some(&old)) else { panic!("a set") };
        assert_eq!((set.total(), set.unlocked(), set.fetched_at), (3, 0, old.fetched_at));
        assert!(requests.recv().unwrap().contains("playerAchievementGameRecordsBySandbox"));
        assert!(requests.try_recv().is_err(), "one request only");
    }

    #[test]
    fn a_live_read_renews_the_sign_in_at_most_every_half_hour() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let last = Mutex::new(None);
        let renewed = std::cell::Cell::new(0);
        let renew = || {
            renewed.set(renewed.get() + 1);
            Ok(())
        };
        write_user(&paths, &future());
        assert_eq!(live_credentials(&paths, &last, renew).unwrap(), Some(("acc1".into(), "tok".into())));
        assert_eq!(renewed.get(), 0, "a fresh sign-in is used as it is");
        write_user(&paths, &(Utc::now() - chrono::Duration::minutes(5)).to_rfc3339());
        assert_eq!(live_credentials(&paths, &last, renew).unwrap(), None, "renewed, still expired: no account");
        assert_eq!(renewed.get(), 1);
        assert!(live_credentials(&paths, &last, renew).is_err(), "not renewed again so soon");
        assert_eq!(renewed.get(), 1);
        *last.lock().unwrap() = Instant::now().checked_sub(RENEW_EVERY);
        let _ = live_credentials(&paths, &last, renew);
        assert_eq!(renewed.get(), 2, "renewed again after the wait");
    }

    #[test]
    fn fetches_definitions_then_progress_as_the_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, &future());
        let (base, requests) = serve(vec![definitions().to_string(), progress().to_string()]);
        let Fetch::Set(set) = run(&base, &paths, "pt-BR") else { panic!("a set") };
        assert_eq!((set.external_id.as_str(), set.total(), set.unlocked()), ("sb", 3, 1));
        let first = requests.recv().unwrap();
        let first_lower = first.to_ascii_lowercase();
        assert!(first.starts_with("POST /graphql "), "{first}");
        assert!(first_lower.contains(&format!("user-agent: {}", LAUNCHER_USER_AGENT.to_ascii_lowercase())), "{first}");
        assert!(first_lower.contains("authorization: bearer tok"), "{first}");
        assert!(first.contains(r#""sandboxId":"sb""#) && first.contains(r#""locale":"pt-BR""#), "{first}");
        let second = requests.recv().unwrap();
        assert!(second.contains(r#""epicAccountId":"acc1""#) && second.contains("playerAchievementGameRecordsBySandbox"), "{second}");
    }
}
