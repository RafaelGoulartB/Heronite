//! Steam: the stats files the Steam client keeps on this PC (no key, works
//! offline), the Web API for the share of players that have each
//! achievement, and, for the games the client has no stats of, the Web API
//! with the user's key or else the game's public list on Steam Community
//! (every achievement locked: the local copy keeps what was seen unlocked).

mod community;
mod kv;
pub(crate) mod local;
pub(crate) mod web;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use chrono::Utc;
use heronite_launch::probe::SystemProbe;
use heronite_launch::settings::GlobalSettings;
use heronite_launch::steam::SteamLocator;

use self::local::{Entry, Schema, Unlocks};
use super::{Ctx, Fetch};
use crate::accounts::Accounts;
use crate::model::{Achievement, AchievementSet, GameAchievements, Progress, Source};

pub const API_BASE: &str = "https://api.steampowered.com";
pub const CDN_BASE: &str = "https://cdn.cloudflare.steamstatic.com";

struct Bases<'a> {
    api: &'a str,
    cdn: &'a str,
    community: &'a str,
}

/// One snapshot per refresh. Use the same player for the cached copy, every
/// Steam installation and the Web API, even when a lookup fails.
pub(crate) struct Reader {
    roots: Vec<PathBuf>,
    pub(crate) client: Option<ClientAccount>,
}

impl Reader {
    pub(crate) fn detect(ctx: &Ctx) -> Self {
        let locator = SteamLocator::detect(&GlobalSettings::load(ctx.paths), &SystemProbe);
        Self::from_locator(&locator, ctx.accounts)
    }

    fn from_locator(locator: &SteamLocator, accounts: &Accounts) -> Self {
        let roots = locator.installs();
        let client = if selected_account(accounts).is_none() { ClientAccount::find(locator, &roots) } else { None };
        Self { roots, client }
    }

    pub(crate) fn fetch(&self, ctx: &Ctx, app_id: &str) -> Fetch {
        fetch_from(ctx, &Bases { api: API_BASE, cdn: CDN_BASE, community: community::COMMUNITY_BASE }, self, app_id)
    }
}

pub fn fetch(ctx: &Ctx, app_id: &str) -> Fetch {
    Reader::detect(ctx).fetch(ctx, app_id)
}

#[cfg(target_os = "linux")]
pub(crate) fn watched_files(locator: &SteamLocator, accounts: &Accounts, app_id: &str) -> Vec<PathBuf> {
    // Use the same player as fetch_from across all installs. The client
    // can finish writing the definitions after the first unlock.
    let reader = Reader::from_locator(locator, accounts);
    let Some(player) = selected_account(accounts).or_else(|| reader.client.map(|p| p.id)) else { return Vec::new() };
    if ![app_id, &player].iter().all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) {
        return Vec::new();
    }
    reader.roots.iter().flat_map(|root| [local::user_file(root, &player, app_id), local::schema_file(root, app_id)]).collect()
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn watched_files(locator: &SteamLocator, accounts: &Accounts, app_id: &str) -> Vec<PathBuf> {
    locator
        .installs()
        .into_iter()
        .filter_map(|root| {
            let account = selected_account(accounts).or_else(|| heronite_steam::files::current_user(&root, &locator.home))?;
            Some(local::user_file(&root, &account, app_id))
        })
        .collect()
}

/// The account number used by Steam's local stats files. The configured
/// Web player may differ from the current client user.
fn selected_account(accounts: &Accounts) -> Option<String> {
    accounts
        .steam_web
        .as_ref()
        .filter(|web| web.library)
        .and_then(|web| heronite_data::steam_owned::account_id(&web.steam_id))
        .map(|id| id.to_string())
}

/// Network responses can arrive out of order. The latest player seen in
/// Steam's files wins, even if an earlier read finishes last.
#[derive(Clone, Debug)]
pub struct ClientAccount {
    pub id: String,
    pub observed: std::time::Instant,
}

impl ClientAccount {
    fn find(locator: &SteamLocator, roots: &[PathBuf]) -> Option<Self> {
        let observed = std::time::Instant::now();
        let id = roots.iter().find_map(|root| heronite_steam::files::current_user(root, &locator.home))?;
        Some(Self { id, observed })
    }
}

/// Reads the Steam login files on the worker that loads the saved copy.
pub fn client_account(paths: &heronite_data::DataPaths) -> Option<ClientAccount> {
    let locator = SteamLocator::detect(&GlobalSettings::load(paths), &SystemProbe);
    ClientAccount::find(&locator, &locator.installs())
}

const PLAYER: &str = "steamAccountId";

/// A recent cache may still be for the previous player. Only filter the
/// in-memory copy: keep the offline record until a new read succeeds.
pub fn discard_other_player(game: &mut GameAchievements, accounts: &Accounts, client: Option<&str>) -> bool {
    let Some(set) = game.set(Source::Steam) else { return false };
    let cached = set.unknown.get(PLAYER).and_then(|v| v.as_str());
    // Web setup names the player explicitly. The PC may be offline or
    // reading a pre-migration record. Only reject a known mismatch there.
    let matches = match selected_account(accounts) {
        Some(id) => cached == Some(id.as_str()),
        None => cached.zip(client).is_none_or(|(a, b)| a == b),
    };
    if matches {
        return false;
    }
    game.sets.retain(|s| s.source != Source::Steam);
    game.empty_at.remove(&Source::Steam);
    true
}

/// The PC can also switch users. Losing access temporarily must not erase
/// offline progress when no Web account has been selected.
pub(crate) fn same_player(old: &AchievementSet, fresh: &AchievementSet) -> bool {
    old.unknown.get(PLAYER).zip(fresh.unknown.get(PLAYER)).is_none_or(|(a, b)| a == b)
}

fn fetch_from(ctx: &Ctx, bases: &Bases, reader: &Reader, app_id: &str) -> Fetch {
    let selected = selected_account(ctx.accounts);
    let account = selected.as_deref().or(reader.client.as_ref().map(|p| p.id.as_str()));
    let protected = ctx.accounts.steam_web.is_some();
    let credentials = || {
        let player = account?;
        Some((ctx.accounts.steam_key(ctx.paths)?, player))
    };
    let web_lang = local::web_language(ctx.lang);

    let (schema, unlocks) = match read_schema(&reader.roots, app_id, ctx.lang) {
        Some(schema) => {
            let mut unlocks = account.and_then(|id| read_unlocks(&reader.roots, id, &schema, app_id));
            if let Some((key, account)) = unlocks.is_none().then(credentials).flatten() {
                match web::player(ctx.http, bases.api, &key, account, app_id, web_lang) {
                    Ok(web) => unlocks = Some(web),
                    Err(e) => return Fetch::Failed(format!("Steam: {e}")),
                }
            }
            if protected && unlocks.is_none() {
                return Fetch::NeedsAccount;
            }
            (schema, unlocks)
        }
        None => match credentials() {
            Some((key, account)) => {
                let schema = match web::schema(ctx.http, bases.api, &key, app_id, web_lang) {
                    Ok(schema) if schema.entries.is_empty() => return Fetch::None,
                    Ok(schema) => schema,
                    Err(e) => return Fetch::Failed(format!("Steam: {e}")),
                };
                match web::player(ctx.http, bases.api, &key, account, app_id, web_lang) {
                    Ok(unlocks) => (schema, Some(unlocks)),
                    Err(e) => return Fetch::Failed(format!("Steam: {e}")),
                }
            }
            None if protected => return Fetch::NeedsAccount,
            None => match community::schema(ctx.http, bases.community, app_id, web_lang) {
                Ok(schema) => (schema, None),
                Err(e) => return Fetch::Failed(format!("Steam Community: {e}")),
            },
        },
    };
    if schema.entries.is_empty() {
        return Fetch::None;
    }
    let rarity = web::rarity(ctx.http, bases.api, app_id);
    let mut set = build(Source::Steam, app_id, &schema, unlocks.as_ref(), &rarity, bases.cdn);
    if let Some(id) = account {
        set.unknown.insert(PLAYER.into(), id.into());
    }
    Fetch::Set(set)
}

/// The list of a game's achievements wherever Steam has it, for a source
/// that knows the unlocks but not the names: the client's files on this
/// PC, else the Web API with the user's key, else the game's public page on
/// Steam Community.
pub(crate) fn schema_of(ctx: &Ctx, app_id: &str) -> Result<Option<Schema>, String> {
    let locator = SteamLocator::detect(&GlobalSettings::load(ctx.paths), &SystemProbe);
    let bases = Bases { api: API_BASE, cdn: CDN_BASE, community: community::COMMUNITY_BASE };
    schema_from(ctx, &bases, &locator, app_id)
}

fn schema_from(ctx: &Ctx, bases: &Bases, locator: &SteamLocator, app_id: &str) -> Result<Option<Schema>, String> {
    let web_lang = local::web_language(ctx.lang);
    let schema = match read_schema(&locator.installs(), app_id, ctx.lang) {
        Some(schema) => schema,
        None => match ctx.accounts.steam_key(ctx.paths) {
            Some(key) => web::schema(ctx.http, bases.api, &key, app_id, web_lang).map_err(|e| format!("Steam: {e}"))?,
            None => community::schema(ctx.http, bases.community, app_id, web_lang).map_err(|e| format!("Steam Community: {e}"))?,
        },
    };
    Ok((!schema.entries.is_empty()).then_some(schema))
}

fn read_schema(installs: &[PathBuf], app_id: &str, lang: &str) -> Option<Schema> {
    installs.iter().find_map(|root| {
        let file = local::schema_file(root, app_id);
        let bytes = fs::read(&file).ok()?;
        match local::parse_schema(&bytes, lang) {
            Ok(schema) => Some(schema),
            Err(e) => {
                log::warn!("{}: {e}", file.display());
                None
            }
        }
    })
}

fn read_unlocks(installs: &[PathBuf], account: &str, schema: &Schema, app_id: &str) -> Option<Unlocks> {
    installs.iter().find_map(|root| {
        let file = local::user_file(root, account, app_id);
        let bytes = fs::read(&file).ok()?;
        match local::parse_user(&bytes, schema) {
            Ok(unlocks) => Some(unlocks),
            Err(e) => {
                log::warn!("{}: {e}", file.display());
                None
            }
        }
    })
}

/// An icon file name of the client's schema becomes its CDN URL; the Web API
/// already gives URLs.
pub(crate) fn icon_url(cdn: &str, app_id: &str, icon: &str) -> String {
    // A file of the game's own (game files) stays a file.
    if icon.is_empty() || icon.starts_with("http") || std::path::Path::new(icon).is_absolute() {
        icon.to_string()
    } else {
        format!("{cdn}/steamcommunity/public/images/apps/{app_id}/{icon}")
    }
}

fn achievement(entry: &Entry, app_id: &str, unlocks: Option<&Unlocks>, rarity: &HashMap<String, f32>, cdn: &str) -> Achievement {
    let done = unlocks.and_then(|u| u.done.get(&entry.api));
    let progress = entry.progress.as_ref().map(|(stat, max)| {
        let current =
            if done.is_some() { *max } else { unlocks.and_then(|u| u.stats.get(stat)).map_or(0, |v| (*v).clamp(0, *max as i64) as u32) };
        Progress { current, max: *max }
    });
    Achievement {
        id: entry.api.clone(),
        name: entry.name.clone(),
        description: entry.description.clone(),
        hidden: entry.hidden,
        icon: icon_url(cdn, app_id, &entry.icon),
        icon_locked: icon_url(cdn, app_id, &entry.icon_gray),
        unlocked: done.is_some(),
        unlocked_at: done.copied().flatten(),
        rarity: rarity.get(&entry.api).copied(),
        progress,
        group: entry.group.clone(),
        ..Default::default()
    }
}

/// A set of `source` from a Steam schema and what is unlocked.
pub(crate) fn build(
    source: Source,
    app_id: &str,
    schema: &Schema,
    unlocks: Option<&Unlocks>,
    rarity: &HashMap<String, f32>,
    cdn: &str,
) -> AchievementSet {
    let achievements = schema.entries.iter().map(|e| achievement(e, app_id, unlocks, rarity, cdn)).collect();
    AchievementSet {
        source,
        external_id: app_id.into(),
        title: None,
        fetched_at: Utc::now(),
        lang: None,
        achievements,
        groups: schema.groups.clone(),
        unknown: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::kv::build::{file, group, int, string};
    use super::*;
    use crate::accounts::Accounts;
    use heronite_data::paths::DataPaths;
    use heronite_metadata::Http;
    use std::path::Path;

    const ACCOUNT: &str = "314512607";

    fn schema_bytes() -> Vec<u8> {
        let item = |bit: &str, api: &str, name: &str, hidden: i32, progress: Vec<Vec<u8>>| {
            let mut children = vec![
                string("name", api),
                group(
                    "display",
                    &[
                        group("name", &[string("english", name)]),
                        group("desc", &[string("english", "d")]),
                        int("hidden", hidden),
                        string("icon", "on.jpg"),
                        string("icon_gray", "off.jpg"),
                    ],
                ),
            ];
            children.extend(progress);
            group(bit, &children)
        };
        let counted =
            vec![group("progress", &[int("max_val", 10), group("value", &[string("operation", "statvalue"), string("operand1", "runs")])])];
        let bits = group("bits", &[item("0", "A", "Alpha", 0, vec![]), item("1", "B", "Beta", 1, counted)]);
        let runs = group("2", &[string("type", "INT"), string("name", "runs")]);
        file(group("620", &[group("stats", &[group("1", &[bits]), runs])]))
    }

    fn user_bytes(mask: i32) -> Vec<u8> {
        let times = group("AchievementTimes", &[int("0", 1_700_000_000)]);
        file(group("cache", &[group("1", &[int("data", mask), times]), group("2", &[int("data", 6)])]))
    }

    fn steam_with(user_mask: Option<i32>) -> (tempfile::TempDir, SteamLocator) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam");
        fs::create_dir_all(root.join("config")).unwrap();
        fs::create_dir_all(root.join("userdata").join(ACCOUNT).join("config")).unwrap();
        fs::create_dir_all(local::stats_dir(&root)).unwrap();
        fs::write(local::schema_file(&root, "620"), schema_bytes()).unwrap();
        if let Some(mask) = user_mask {
            fs::write(local::user_file(&root, ACCOUNT, "620"), user_bytes(mask)).unwrap();
        }
        let locator = SteamLocator { home: dir.path().to_path_buf(), steam_path: root, system_roots: vec![], platform_roots: vec![] };
        (dir, locator)
    }

    const OFFLINE: Bases = Bases { api: "http://127.0.0.1:9", cdn: "https://cdn.test", community: "http://127.0.0.1:9" };

    #[cfg(target_os = "linux")]
    #[test]
    fn the_live_cache_follows_one_player_and_game_across_installs() {
        let (dir, mut locator) = steam_with(None);
        let second = dir.path().join("second");
        fs::create_dir_all(second.join("config")).unwrap();
        fs::create_dir_all(second.join("userdata/7/config")).unwrap();
        locator.platform_roots.push(second.clone());
        let expected = |player| {
            [&locator.steam_path, &second]
                .into_iter()
                .flat_map(|root| [local::user_file(root, player, "620"), local::schema_file(root, "620")])
                .collect::<Vec<_>>()
        };
        assert_eq!(watched_files(&locator, &Accounts::default(), "620"), expected(ACCOUNT));
        let web = serde_json::from_str(r#"{"steamWeb":{"steamId":"76561197960287930","library":true,"slot":1}}"#).unwrap();
        assert_eq!(watched_files(&locator, &web, "620"), expected("22202"));
        assert!(watched_files(&locator, &web, "../620").is_empty());
    }

    fn run(dir: &Path, locator: &SteamLocator, key: Option<&str>, app_id: &str) -> Fetch {
        let paths = DataPaths::at(dir);
        let http = Http::default();
        let accounts = Accounts { steam_web_api_key: key.map(str::to_string), ..Default::default() };
        fetch_from(
            &Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" },
            &OFFLINE,
            &Reader::from_locator(locator, &accounts),
            app_id,
        )
    }

    #[test]
    fn the_public_achievement_list_belongs_to_the_client_player_too() {
        use crate::sources::retro::test_support::{serve, Env};
        use serde_json::json;

        let (dir, locator) = steam_with(None);
        let query = json!({"queries": [{
            "queryKey": ["achievements", 400, "schema"],
            "state": {"data": {"groups": [{"id": 0, "achievements": [{"api_name": "A", "name": "Alpha"}]}]}}
        }]});
        let data = json!({"renderContext": {"queryData": query.to_string()}});
        let html = format!(r#"<script id="valve-ssr-data">{data}</script>"#);
        let server = serve(vec![("achievements/400", 200, html), ("GetGlobalAchievementPercentagesForApp", 200, "{}".into())]);
        let bases = Bases { api: &server.base, community: &server.base, ..OFFLINE };
        let env = Env::new(dir.path());
        let accounts = Accounts::default();
        let reader = Reader::from_locator(&locator, &accounts);
        let Fetch::Set(set) = fetch_from(&env.ctx(&accounts), &bases, &reader, "400") else { panic!("expected Steam Community list") };
        assert_eq!(set.unknown[PLAYER], ACCOUNT);
        assert_eq!((set.total(), set.unlocked()), (1, 0));
        let mut web = set.clone();
        web.unknown.insert(PLAYER.into(), "22202".into());
        web.achievements[0].unlocked = true;
        assert!(!same_player(&web, &set));
    }

    #[test]
    fn the_selected_web_account_works_without_the_client_and_never_puts_the_key_in_a_url() {
        use crate::accounts::SteamWeb;
        use crate::sources::retro::test_support::{serve, Env};
        let dir = tempfile::tempdir().unwrap();
        let locator =
            SteamLocator { home: dir.path().into(), steam_path: dir.path().join("absent"), system_roots: vec![], platform_roots: vec![] };
        let server = serve(vec![
            ("GetSchemaForGame", 200, r#"{"game":{"availableGameStats":{"achievements":[{"name":"A","displayName":"Alpha"}]}}}"#.into()),
            ("GetPlayerAchievements", 200, r#"{"playerstats":{"success":true,"achievements":[{"apiname":"A","achieved":1}]}}"#.into()),
            ("GetGlobalAchievementPercentagesForApp", 200, "{}".into()),
        ]);
        let bases = Bases { api: &server.base, ..OFFLINE };
        let env = Env::new(dir.path());
        let accounts = Accounts { steam_web: Some(SteamWeb::fixture("76561197960287930", "example-secret")), ..Default::default() };
        let Fetch::Set(set) = fetch_from(&env.ctx(&accounts), &bases, &Reader::from_locator(&locator, &accounts), "620") else {
            panic!("expected Web API achievements")
        };
        assert_eq!((set.total(), set.unlocked()), (1, 1));
        assert_eq!(set.unknown[PLAYER], "22202");
        let mut other = set.clone();
        other.unknown.insert(PLAYER.into(), "7".into());
        assert!(!same_player(&other, &set));
        let mut copy = GameAchievements { sets: vec![other], ..Default::default() };
        assert!(discard_other_player(&mut copy, &accounts, None));
        assert!(copy.set(Source::Steam).is_none());
        copy.sets.push(set);
        assert!(!discard_other_player(&mut copy, &accounts, None));
        assert!(!discard_other_player(&mut copy, &Accounts::default(), None), "preserve the offline copy");
        assert!(!discard_other_player(&mut copy, &Accounts::default(), Some("22202")));
        assert!(discard_other_player(&mut copy.clone(), &Accounts::default(), Some("7")), "different PC player");
        copy.sets[0].unknown.remove(PLAYER);
        assert!(!discard_other_player(&mut copy, &Accounts::default(), Some("7")), "keep an unstamped PC copy");
        assert!(discard_other_player(&mut copy, &accounts, None), "recheck an unstamped copy with a Web account");
        let sent = server.requests();
        assert_eq!(sent.len(), 3);
        assert!(sent[1].contains("steamid=76561197960287930"));
        for request in &sent[..2] {
            assert!(!request.lines().next().unwrap().contains("example-secret"));
            assert!(request.to_lowercase().contains("x-webapi-key: example-secret"));
        }
        assert!(!sent[2].contains("example-secret"));
    }

    #[test]
    fn build_keeps_the_groups_and_membership_of_the_schema() {
        let mut schema = Schema::from_entries(vec![
            Entry { api: "A".into(), icon: "on.jpg".into(), group: Some("2".into()), ..Default::default() },
            Entry { api: "B".into(), group: None, ..Default::default() },
        ]);
        schema.groups = vec![crate::model::AchievementGroup { id: "2".into(), name: "Single Player".into(), ..Default::default() }];
        let set = build(Source::Steam, "620", &schema, None, &HashMap::new(), "https://cdn.test");
        assert_eq!(set.groups, schema.groups);
        assert_eq!(set.achievements[0].group.as_deref(), Some("2"));
        assert_eq!(set.achievements[0].icon, "https://cdn.test/steamcommunity/public/images/apps/620/on.jpg");
        assert_eq!(set.achievements[1].group, None);
    }

    #[test]
    fn reads_the_clients_files_and_survives_a_failing_rarity_call() {
        let (dir, locator) = steam_with(Some(1));
        let Fetch::Set(set) = run(dir.path(), &locator, None, "620") else { panic!("expected a set") };
        assert_eq!((set.source, set.external_id.as_str(), set.total(), set.unlocked()), (Source::Steam, "620", 2, 1));
        let (a, b) = (&set.achievements[0], &set.achievements[1]);
        assert_eq!((a.id.as_str(), a.name.as_str(), a.unlocked, a.rarity), ("A", "Alpha", true, None));
        assert_eq!(a.unlocked_at.unwrap().timestamp(), 1_700_000_000);
        assert_eq!(a.icon, "https://cdn.test/steamcommunity/public/images/apps/620/on.jpg");
        assert_eq!(a.icon_locked, "https://cdn.test/steamcommunity/public/images/apps/620/off.jpg");
        assert_eq!((b.unlocked, b.hidden, b.progress), (false, true, Some(Progress { current: 6, max: 10 })));
    }

    #[test]
    fn a_failing_web_fallback_fails_without_leaking_the_key() {
        let (dir, locator) = steam_with(None);
        let Fetch::Failed(message) = run(dir.path(), &locator, Some("SECRETKEY"), "620") else { panic!("expected a failure") };
        assert!(message.starts_with("Steam: "), "{message}");
        assert!(!message.contains("SECRETKEY"), "{message}");
    }
}
