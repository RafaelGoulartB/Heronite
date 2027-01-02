//! Store-plugin (library extension) sync types, deterministic app naming, and
//! removed-game tombstone persistence.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use heronite_data::temps::write_atomic;
use parking_lot::Mutex;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::ExtError;

/// Filename storing tombstoned store game IDs inside an extension's data directory.
pub const REMOVED_STORE_GAMES_FILE: &str = "removed.json";

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a_64(parts: &[&[u8]]) -> u64 {
    let mut hash = FNV1A_OFFSET_BASIS;
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            hash ^= 0u64;
            hash = hash.wrapping_mul(FNV1A_PRIME);
        }
        for &b in *part {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(FNV1A_PRIME);
        }
    }
    hash
}

/// Deterministic, cross-platform `app_name` for an extension-owned store game.
pub fn ext_store_app_name(store: &str, store_game_id: &str) -> String {
    let store_norm = store.trim().to_ascii_lowercase();
    let hash = fnv1a_64(&[store_norm.as_bytes(), store_game_id.as_bytes()]);
    format!("ext-{store_norm}-{hash:016x}")
}

/// How an extension-provided store game is launched.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum StoreLaunchKind {
    Exec {
        path: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    Uri {
        uri: String,
    },
    /// A ROM one of the user's emulators starts (`emulators.list` gives the ids).
    Emulator {
        emulator_id: String,
        profile_id: String,
        /// A folder the user granted to the extension.
        handle_id: String,
        /// The ROM's path inside that folder, `/`-separated; it may not be there yet.
        rom_path: String,
        /// Where the ROM is: set by the broker once it checked `rom_path` stays
        /// inside the granted folder, never read from the extension.
        #[serde(skip)]
        rom_file: Option<PathBuf>,
    },
    Steam {
        app_id: u32,
    },
    #[default]
    None,
}

/// How an uninstalled store game can be installed by Heronite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum InstallPlan {
    /// One file Heronite downloads from the extension's server: the ROM of the
    /// entry's `emulator` launch (where it goes is not in the plan).
    Download {
        url: String,
        /// 64 hexadecimal digits: the file is checked against it before it takes the ROM's place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
        /// Bytes: for the progress and the free-space check when the server sends no length.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth: Option<DownloadAuth>,
    },
    /// The extension resolves a fresh download for one of these platforms
    /// only when the user installs the game. No signed address is kept here.
    #[serde(rename = "pc-download")]
    PcDownload {
        platforms: Vec<String>,
    },
    Script {
        handler: String,
        #[serde(default)]
        args: Value,
    },
    Handoff {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, rename = "productId", skip_serializing_if = "Option::is_none")]
        product_id: Option<String>,
    },
    Copy {
        handle_id: String,
        rel: String,
    },
}

impl InstallPlan {
    /// The plan's `kind`, as the extension writes it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Download { .. } => "download",
            Self::PcDownload { .. } => "pc-download",
            Self::Script { .. } => "script",
            Self::Handoff { .. } => "handoff",
            Self::Copy { .. } => "copy",
        }
    }
}

/// The header of a `download` plan (or a [`StoreCover`]) that carries one of
/// the extension's secrets: only its name is in the plan, Heronite reads the
/// value from the keyring when the download starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadAuth {
    /// The name of the secret (`secrets.set`, or a `secret` setting).
    pub secret: String,
    /// `Authorization` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Written before the value, with a space (`Bearer`); the value alone when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
}

impl DownloadAuth {
    pub fn header_name(&self) -> &str {
        self.header.as_deref().unwrap_or("Authorization")
    }

    /// The header's value for the secret `value`.
    pub fn header_value(&self, value: &str) -> String {
        match self.scheme.as_deref() {
            Some(scheme) => format!("{scheme} {value}"),
            None => value.to_owned(),
        }
    }
}

/// Checks the kind, launch and fields of a plan. The sync broker also checks
/// that the store declared the host of any handoff link.
pub fn check_install_plan(entry: &StoreGameEntry, listed: &[crate::manifest::InstallMethod]) -> Result<(), String> {
    use crate::manifest::InstallMethod;
    let Some(plan) = &entry.install_plan else { return Ok(()) };
    let shown = crate::manifest::shown;
    let fail = |why: String| format!("game \"{}\": installPlan: {why}", shown(&entry.store_game_id));
    let method = match plan {
        InstallPlan::Download { .. } => Some(InstallMethod::Download),
        InstallPlan::PcDownload { .. } => Some(InstallMethod::PcDownload),
        InstallPlan::Handoff { .. } => Some(InstallMethod::Handoff),
        InstallPlan::Script { .. } | InstallPlan::Copy { .. } => None,
    };
    if !method.is_some_and(|m| listed.contains(&m)) {
        return Err(fail(format!("the manifest's [library] install does not list \"{}\"", plan.kind())));
    }
    match plan {
        InstallPlan::Download { url, sha256, auth, .. } => {
            if !matches!(entry.launch, StoreLaunchKind::Emulator { .. }) {
                return Err(fail(
                    "a download plan needs an \"emulator\" launch: the file it downloads is the game's ROM, rom_path in handle_id".into(),
                ));
            }
            check_download_fields(url, sha256.as_deref(), auth.as_ref()).map_err(fail)?;
        }
        InstallPlan::PcDownload { platforms } => {
            if !matches!(entry.launch, StoreLaunchKind::None) {
                return Err(fail("a pc-download plan needs a \"none\" launch".into()));
            }
            let valid = match platforms.as_slice() {
                [one] => pc_platform(one),
                [one, two] => one != two && pc_platform(one) && pc_platform(two),
                _ => false,
            };
            if !valid {
                return Err(fail("platforms must list windows, linux or both, without duplicates".into()));
            }
        }
        InstallPlan::Handoff { uri, label, provider, product_id } => {
            if !handoff_uri(uri) {
                return Err(fail("handoff needs an HTTPS link without credentials, a query or a fragment".into()));
            }
            if let Some(text) = label {
                heronite_package::id::check_text("label", text, 64, false).map_err(fail)?;
                if text.trim().is_empty() {
                    return Err(fail("label is blank".into()));
                }
            }
            match (provider.as_deref(), product_id.as_deref()) {
                (None, None) => {}
                (Some("steam" | "gog"), Some(id))
                    if id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok_and(|n| n > 0) => {}
                _ => return Err(fail("provider (steam or gog) and a positive numeric productId must be given together".into())),
            }
        }
        InstallPlan::Script { .. } | InstallPlan::Copy { .. } => unreachable!(),
    }
    Ok(())
}

pub(crate) fn pc_platform(platform: &str) -> bool {
    matches!(platform, "windows" | "linux")
}

/// A handoff is kept in the library and passed directly to the browser.
/// Signed URLs belong only in the transient install resolution.
pub(crate) fn handoff_uri(uri: &str) -> bool {
    uri.len() <= 2048 && !uri.contains('?') && safe_https(uri)
}

/// Reject ambiguous spellings before passing an address to a browser or
/// HTTP client. URL parsing alone silently repairs e.g. backslashes and tabs.
pub(crate) fn safe_https(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    scheme.eq_ignore_ascii_case("https")
        && !authority.is_empty()
        && !authority.contains(['@', '%'])
        && !uri.contains(['\\', '#'])
        && !uri.chars().any(|c| c.is_control() || c.is_whitespace() || heronite_package::id::is_format_char(c))
        && url::Url::parse(uri).is_ok_and(|u| {
            u.scheme() == "https" && u.domain().is_some() && u.port().is_none() && u.username().is_empty() && u.password().is_none()
        })
}

/// The fields of a `download` plan: `url` an http(s) address with no
/// credentials, `sha256` 64 hexadecimal digits, `auth` a secret's name and a
/// header extensions may set.
pub fn check_download_fields(url: &str, sha256: Option<&str>, auth: Option<&DownloadAuth>) -> Result<(), String> {
    check_url(url)?;
    if let Some(sum) = sha256 {
        if sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("sha256 is not 64 hexadecimal digits".into());
        }
    }
    auth.map_or(Ok(()), check_auth)
}

/// The fields of a [`StoreCover`], checked as a `download` plan's.
pub fn check_cover_fields(cover: &StoreCover) -> Result<(), String> {
    check_url(&cover.url)?;
    cover.auth.as_ref().map_or(Ok(()), check_auth)
}

/// Checks the `cover` of `entry` as `store.sync` takes it. Whys are for the extension's developer.
pub fn check_cover(entry: &StoreGameEntry) -> Result<(), String> {
    let Some(cover) = &entry.cover else { return Ok(()) };
    check_cover_fields(cover).map_err(|why| format!("game \"{}\": cover: {why}", crate::manifest::shown(&entry.store_game_id)))
}

/// An http(s) address with no credentials.
fn check_url(url: &str) -> Result<(), String> {
    let shown = heronite_package::net::shown;
    let parsed = url::Url::parse(url.trim()).map_err(|_| format!("url \"{}\" is not an address", shown(url)))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(format!("url \"{}\" is not an http or https address", shown(url)));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!("url \"{}\" has a user name or password in it: send the token with auth", shown(url)));
    }
    Ok(())
}

/// A secret's name and a header extensions may set.
fn check_auth(auth: &DownloadAuth) -> Result<(), String> {
    let name = &auth.secret;
    if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return Err(format!("auth.secret \"{}\" is not a secret's name", crate::manifest::shown(name)));
    }
    let header = auth.header_name();
    if header.is_empty() || !header.bytes().all(is_token_byte) {
        return Err(format!("auth.header \"{}\" is not a header name", crate::manifest::shown(header)));
    }
    if crate::net_broker::is_forbidden_request_header(header) {
        return Err(format!("auth.header \"{header}\" is a header extensions may not set"));
    }
    if let Some(scheme) = auth.scheme.as_deref() {
        if scheme.is_empty() || !scheme.bytes().all(is_token_byte) {
            return Err(format!("auth.scheme \"{}\" is not one word such as Bearer", crate::manifest::shown(scheme)));
        }
    }
    Ok(())
}

/// A character of an HTTP token (a header's name, an auth scheme).
fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// A game's cover on the extension's own server: Heronite fetches it itself,
/// after the sync, through the extension's brokers, with the header `auth`
/// names (as a `download` plan's), and keeps it in the extension's data folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreCover {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<DownloadAuth>,
}

/// One game entry reported by a store extension during sync.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreGameEntry {
    pub store_game_id: String,
    pub title: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime_mins: Option<u64>,
    /// When the store last saw the game played: read as RFC 3339, kept in the
    /// library's own form (UTC, milliseconds: `2026-11-07T12:00:00.000Z`).
    /// One that is not a date and time, or is more than a day ahead, is
    /// ignored ([`ignored_last_played`] says so), the entry still taken.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "last_played")]
    pub last_played: Option<String>,
    /// A public `https://` picture the app's image loader fetches (no token).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// A picture Heronite fetches from the extension's own server; used in
    /// place of `cover_url` when both are given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<StoreCover>,
    /// `windows`, `linux` or `browser` for an `exec` game; one of the app's
    /// platform ids (`sony_playstation4`) for a game Heronite does not start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default)]
    pub launch: StoreLaunchKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_plan: Option<InstallPlan>,
    #[serde(default)]
    pub extra: BTreeMap<String, Value>,
}

impl StoreGameEntry {
    /// Deterministic `ext-<store>-<hex16>` app name for this entry.
    pub fn app_name(&self, store: &str) -> String {
        ext_store_app_name(store, &self.store_game_id)
    }
}

/// A day of leeway for a store whose clock runs ahead: a date later than that
/// would stay the game's last play until it is really played past it.
const MAX_FUTURE_SECS: i64 = 24 * 60 * 60;

/// `lastPlayed` of a [`StoreGameEntry`] as the library keeps it (a date and
/// time that is not in the future, in UTC), or why it is not one.
fn last_played_of(value: &Value) -> Result<Option<String>, String> {
    let text = match value {
        Value::Null => return Ok(None),
        Value::String(text) => text.as_str(),
        other => {
            return Err(format!(
                "lastPlayed {} is not a date and time such as 2026-11-07T12:00:00.000Z",
                crate::manifest::shown(&other.to_string())
            ))
        }
    };
    let shown = crate::manifest::shown(text);
    let at = DateTime::parse_from_rfc3339(text.trim())
        .map_err(|_| format!("lastPlayed \"{shown}\" is not a date and time such as 2026-11-07T12:00:00.000Z"))?
        .with_timezone(&Utc);
    if (at - Utc::now()).num_seconds() > MAX_FUTURE_SECS {
        return Err(format!("lastPlayed \"{shown}\" is in the future"));
    }
    Ok(Some(at.to_rfc3339_opts(SecondsFormat::Millis, true)))
}

/// A `lastPlayed` that is not one is ignored: the rest of its entry is taken.
fn last_played<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(last_played_of(&Value::deserialize(d)?).unwrap_or(None))
}

/// The `lastPlayed` values of `games` (the list a `store.sync` call gives)
/// that are ignored: how many, and why the first one is.
pub(crate) fn ignored_last_played(games: &Value) -> Option<(usize, String)> {
    let mut why = games.as_array()?.iter().filter_map(|g| last_played_of(g.get("lastPlayed")?).err());
    let first = why.next()?;
    Some((1 + why.count(), first))
}

/// Summary of what a `sync_store_games` call applied.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreSyncReport {
    pub added: usize,
    pub updated: usize,
    pub skipped_removed: usize,
    pub removed: usize,
    /// `emulator` games written as not playable: the user has no such emulator or profile.
    #[serde(default)]
    pub not_playable: Vec<NotPlayable>,
    /// The `storeGameId`s of `emulator` games given as `installed` whose ROM is not in
    /// the folder: written as not installed.
    #[serde(default)]
    pub missing_rom: Vec<String>,
}

/// An entry of [`StoreSyncReport::not_playable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotPlayable {
    pub store_game_id: String,
    /// What the user does not have: `emulator` or `profile`.
    pub missing: String,
    /// The same in a sentence, for a log.
    pub message: String,
}

/// Persisted set of user-removed store game IDs (`<data_dir>/removed.json`) so
/// explicitly deleted store games do not reappear on subsequent syncs.
pub struct RemovedStoreGames {
    file: PathBuf,
    ids: Mutex<BTreeSet<String>>,
}

impl RemovedStoreGames {
    pub fn open(data_dir: &Path) -> Self {
        let file = data_dir.join(REMOVED_STORE_GAMES_FILE);
        let ids: BTreeSet<String> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { file, ids: Mutex::new(ids) }
    }

    fn save_locked(&self, ids: &BTreeSet<String>) -> Result<(), ExtError> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(ids).map_err(|e| ExtError::Io(e.to_string()))?;
        write_atomic(&self.file, text.as_bytes(), Some(0o600))?;
        Ok(())
    }

    pub fn mark_removed(&self, store_game_id: &str) -> Result<bool, ExtError> {
        let mut ids = self.ids.lock();
        let inserted = ids.insert(store_game_id.to_owned());
        if inserted {
            self.save_locked(&ids)?;
        }
        Ok(inserted)
    }

    pub fn restore(&self, store_game_id: &str) -> Result<bool, ExtError> {
        let mut ids = self.ids.lock();
        let removed = ids.remove(store_game_id);
        if removed {
            self.save_locked(&ids)?;
        }
        Ok(removed)
    }

    pub fn is_removed(&self, store_game_id: &str) -> bool {
        self.ids.lock().contains(store_game_id)
    }

    pub fn all(&self) -> BTreeSet<String> {
        self.ids.lock().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ext_store_app_name_is_deterministic_and_collision_resistant() {
        let a1 = ext_store_app_name("romm", "42");
        let a2 = ext_store_app_name("ROMM", "42");
        let b = ext_store_app_name("romm", "43");
        let c = ext_store_app_name("itch", "42");

        assert_eq!(a1, a2);
        assert!(a1.starts_with("ext-romm-"));
        assert_eq!(a1.len(), "ext-romm-".len() + 16);
        assert_ne!(a1, b);
        assert_ne!(a1, c);
        assert_ne!(ext_store_app_name("ab", "c"), ext_store_app_name("a", "bc"));
    }

    #[test]
    fn last_played_is_a_date_in_the_library_form() {
        let entry = |last: Value| {
            serde_json::from_value::<StoreGameEntry>(serde_json::json!({ "storeGameId": "1", "title": "A", "lastPlayed": last }))
        };
        assert_eq!(entry(Value::Null).unwrap().last_played, None);
        assert_eq!(entry("2026-11-07T12:00:00Z".into()).unwrap().last_played.as_deref(), Some("2026-11-07T12:00:00.000Z"));
        assert_eq!(entry("2026-11-07T14:30:00.5+02:00".into()).unwrap().last_played.as_deref(), Some("2026-11-07T12:30:00.500Z"));
        let absent: StoreGameEntry = serde_json::from_value(serde_json::json!({ "storeGameId": "1", "title": "A" })).unwrap();
        assert_eq!(absent.last_played, None);

        // One that is not a date, or is ahead, is ignored: the entry is still taken, and the call says why.
        let bad: [Value; 4] = ["yesterday".into(), "2026-11-07".into(), 1_700_000_000.into(), "2999-01-01T00:00:00Z".into()];
        for last in &bad {
            let e = entry(last.clone()).unwrap();
            assert_eq!((e.store_game_id.as_str(), e.last_played), ("1", None), "{last}");
        }
        let games: Value = bad
            .iter()
            .chain([&Value::from("2026-11-07T12:00:00Z"), &Value::Null])
            .map(|l| serde_json::json!({ "lastPlayed": l }))
            .collect();
        let (n, why) = ignored_last_played(&games).unwrap();
        assert_eq!(n, 4);
        assert!(why.contains("lastPlayed \"yesterday\" is not a date and time"), "{why}");
        assert!(last_played_of(&bad[3]).unwrap_err().contains("in the future"));
        assert!(last_played_of(&bad[2]).unwrap_err().contains("lastPlayed 1700000000 is not a date"));
        assert_eq!(ignored_last_played(&serde_json::json!([{ "lastPlayed": "2026-11-07T12:00:00Z" }, {}])), None);
    }

    #[test]
    fn an_emulator_launch_names_its_profile_and_folder_and_never_its_file() {
        let launch = |v: Value| serde_json::from_value::<StoreLaunchKind>(v);
        let got = launch(serde_json::json!({ "kind": "emulator", "emulator_id": "e", "profile_id": "p", "handle_id": "h",
            "rom_path": "a.sfc", "rom_file": "/etc/passwd" }))
        .unwrap();
        let StoreLaunchKind::Emulator { profile_id, rom_file, .. } = got else { panic!() };
        assert_eq!((profile_id.as_str(), rom_file), ("p", None), "only the broker sets the file");
        assert!(launch(serde_json::json!({ "kind": "emulator", "emulator_id": "e", "handle_id": "h", "rom_path": "a" })).is_err());
        assert!(launch(serde_json::json!({ "kind": "emulator", "emulator_id": "e", "profile_id": "p", "rom_path": "/a" })).is_err());
    }

    #[test]
    fn a_download_plan_is_checked_when_it_arrives() {
        use crate::manifest::InstallMethod::{Download, Handoff};
        let entry = |launch: Value, plan: Value| {
            serde_json::from_value::<StoreGameEntry>(
                serde_json::json!({ "storeGameId": "7", "title": "A", "launch": launch, "installPlan": plan }),
            )
        };
        let rom = serde_json::json!({ "kind": "emulator", "emulator_id": "e", "profile_id": "p", "handle_id": "h", "rom_path": "a.sfc" });
        let check = |launch: &Value, plan: Value, listed: &[crate::manifest::InstallMethod]| {
            check_install_plan(&entry(launch.clone(), plan).unwrap(), listed)
        };
        let good = serde_json::json!({ "kind": "download", "url": "http://192.168.1.10:8080/api/roms/42/content", "sha256": "AB".repeat(32),
            "size": 1_048_576, "auth": { "secret": "token", "header": "Authorization", "scheme": "Bearer" } });
        assert_eq!(check(&rom, good.clone(), &[Download]), Ok(()));
        let plan = entry(rom.clone(), good.clone()).unwrap().install_plan.unwrap();
        let InstallPlan::Download { size, auth: Some(auth), .. } = &plan else { panic!("{plan:?}") };
        assert_eq!((*size, auth.header_value("v")), (Some(1_048_576), "Bearer v".to_owned()));
        // Kept as written: no value, only the secret's name.
        assert_eq!(serde_json::to_value(&plan).unwrap(), good);

        let why = |launch: &Value, plan: Value, listed: &[crate::manifest::InstallMethod]| check(launch, plan, listed).unwrap_err();
        let with = |key: &str, value: Value| {
            let mut p = good.clone();
            p[key] = value;
            p
        };
        assert_eq!(
            why(&rom, good.clone(), &[Handoff]),
            "game \"7\": installPlan: the manifest's [library] install does not list \"download\""
        );
        assert_eq!(why(&rom, good.clone(), &[]), "game \"7\": installPlan: the manifest's [library] install does not list \"download\"");
        let script = serde_json::json!({ "kind": "script", "handler": "get" });
        assert_eq!(
            why(&rom, script, &[Download, Handoff]),
            "game \"7\": installPlan: the manifest's [library] install does not list \"script\""
        );
        let exec = serde_json::json!({ "kind": "exec", "path": "game.exe" });
        assert!(why(&exec, good.clone(), &[Download]).contains("a download plan needs an \"emulator\" launch"));
        assert_eq!(
            why(&rom, with("url", "ftp://server/rom".into()), &[Download]),
            "game \"7\": installPlan: url \"ftp://server/rom\" is not an http or https address"
        );
        assert_eq!(
            why(&rom, with("url", "http://me:pw@server/rom?k=secret".into()), &[Download]),
            "game \"7\": installPlan: url \"http://server/rom\" has a user name or password in it: send the token with auth"
        );
        assert!(why(&rom, with("url", "not an address".into()), &[Download]).ends_with("is not an address"));
        assert_eq!(why(&rom, with("sha256", "abc".into()), &[Download]), "game \"7\": installPlan: sha256 is not 64 hexadecimal digits");
        assert!(why(&rom, with("sha256", "g".repeat(64).into()), &[Download]).ends_with("sha256 is not 64 hexadecimal digits"));
        assert!(
            why(&rom, with("auth", serde_json::json!({ "secret": "" })), &[Download]).ends_with("auth.secret \"\" is not a secret's name")
        );
        assert_eq!(
            why(&rom, with("auth", serde_json::json!({ "secret": "t", "header": "Cookie" })), &[Download]),
            "game \"7\": installPlan: auth.header \"Cookie\" is a header extensions may not set"
        );
        assert!(why(&rom, with("auth", serde_json::json!({ "secret": "t", "header": "Bad Header" })), &[Download])
            .ends_with("auth.header \"Bad Header\" is not a header name"));
        assert!(why(&rom, with("auth", serde_json::json!({ "secret": "t", "scheme": "Bearer x" })), &[Download])
            .ends_with("auth.scheme \"Bearer x\" is not one word such as Bearer"));
        // The old fields are gone: a plan without `url` does not parse.
        assert!(entry(rom.clone(), serde_json::json!({ "kind": "download", "urls": ["http://a/b"] })).is_err());
        // No plan, nothing to check.
        assert_eq!(check_install_plan(&entry(rom, Value::Null).unwrap(), &[]), Ok(()));
    }

    #[test]
    fn a_cover_is_checked_as_a_download_plan_is() {
        let entry = |cover: Value| {
            serde_json::from_value::<StoreGameEntry>(serde_json::json!({ "storeGameId": "7", "title": "A", "cover": cover })).unwrap()
        };
        let good = serde_json::json!({ "url": "http://100.101.102.103:8080/assets/covers/7.png?t=1", "auth": { "secret": "token", "scheme": "Bearer" } });
        let e = entry(good.clone());
        assert_eq!(check_cover(&e), Ok(()));
        let cover = e.cover.clone().unwrap();
        assert_eq!(
            (cover.auth.as_ref().unwrap().header_name(), cover.auth.as_ref().unwrap().header_value("v")),
            ("Authorization", "Bearer v".to_owned())
        );
        // Kept as written: the secret's name, never a value.
        assert_eq!(serde_json::to_value(&cover).unwrap(), good);
        assert_eq!(check_cover(&entry(serde_json::json!({ "url": "https://romm.example.org/c.jpg" }))), Ok(()));
        assert_eq!(check_cover(&entry(Value::Null)), Ok(()), "no cover, nothing to check");

        let why = |cover: Value| check_cover(&entry(cover)).unwrap_err();
        assert_eq!(
            why(serde_json::json!({ "url": "file:///etc/passwd" })),
            "game \"7\": cover: url \"file:///etc/passwd\" is not an http or https address"
        );
        assert_eq!(
            why(serde_json::json!({ "url": "http://me:pw@nas/c.png?k=secret" })),
            "game \"7\": cover: url \"http://nas/c.png\" has a user name or password in it: send the token with auth"
        );
        assert_eq!(
            why(serde_json::json!({ "url": "http://nas/c.png", "auth": { "secret": "t", "header": "Cookie" } })),
            "game \"7\": cover: auth.header \"Cookie\" is a header extensions may not set"
        );
        assert!(why(serde_json::json!({ "url": "http://nas/c.png", "auth": { "secret": "" } }))
            .ends_with("auth.secret \"\" is not a secret's name"));
        assert!(serde_json::from_value::<StoreGameEntry>(
            serde_json::json!({ "storeGameId": "7", "title": "A", "cover": "http://nas/c.png" })
        )
        .is_err());
    }

    #[test]
    fn removed_store_games_persists_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let store = RemovedStoreGames::open(dir.path());
        assert!(store.mark_removed("rom-101").unwrap());
        assert!(!store.mark_removed("rom-101").unwrap());
        assert!(store.is_removed("rom-101"));

        let reloaded = RemovedStoreGames::open(dir.path());
        assert!(reloaded.is_removed("rom-101"));
        assert!(reloaded.restore("rom-101").unwrap());
        assert!(!RemovedStoreGames::open(dir.path()).is_removed("rom-101"));
    }
}
