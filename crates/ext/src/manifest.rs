//! `extension.toml`: what a general extension is and what it asks for,
//! read and checked before anything of it runs.

use std::time::Duration;

use heronite_package::id::{check_text, https_url, valid_id};
use heronite_package::net::HostRule;
use heronite_package::ui_parts::UiPart;
use serde::{Deserialize, Serialize};

use crate::schema::{self, SettingsSchema};
use crate::ExtError;

/// The version of the contract (manifest and script API) this build speaks.
pub const API_VERSION: u32 = 1;
/// The manifest's file name in a package.
pub const MANIFEST_FILE: &str = "extension.toml";
/// The engine's memory when the manifest does not say.
pub const DEFAULT_MEMORY: u64 = 32 * MB;
/// The most memory a manifest may ask for.
pub const MAX_MEMORY: u64 = 128 * MB;
/// The least memory a manifest may ask for.
pub const MIN_MEMORY: u64 = 8 * MB;
/// The least time between two background runs.
pub const MIN_BACKGROUND_EVERY: Duration = Duration::from_secs(15 * 60);
/// The least time between two runs while a game runs (`playing`).
pub const MIN_BACKGROUND_PLAYING: Duration = Duration::from_secs(10);
/// The most time between two runs while a game runs (`playing`).
pub const MAX_BACKGROUND_PLAYING: Duration = Duration::from_secs(10 * 60);
/// The fastest rate a manifest may ask for (requests a second).
pub const MAX_RATE_PER_SECOND: f64 = 10.0;

const MB: u64 = 1024 * 1024;
const MAX_HOSTS: usize = 16;
const MAX_PICKS: usize = 8;
const MAX_WEB_LOGINS: usize = 4;
const MAX_CONTRIBUTIONS: usize = 32;
const MAX_MENU_ITEMS: usize = 16;
const MAX_DATA: usize = 64;
const MAX_ENUM_VALUES: usize = 32;
const MAX_ACTIVATION: usize = 32;
/// The most ids each list of `[permissions.extensions]` may name.
const MAX_OTHER_EXTENSIONS: usize = 16;

pub(crate) fn err(msg: impl Into<String>) -> ExtError {
    ExtError::Manifest(msg.into())
}

pub(crate) fn line(field: &str, value: &str, max: usize) -> Result<String, ExtError> {
    let value = value.trim();
    check_text(field, value, max, false).map_err(err)?;
    Ok(value.to_owned())
}

pub(crate) fn opt_line(field: &str, value: Option<&str>, max: usize) -> Result<Option<String>, ExtError> {
    value.map(|v| line(field, v, max)).transpose()
}

pub(crate) fn handler_name(field: &str, value: &str) -> Result<String, ExtError> {
    let ok = !value.is_empty() && value.len() <= 128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b));
    if ok {
        Ok(value.to_owned())
    } else {
        Err(err(format!("{field}: \"{}\" is not a name such as importGame", shown(value))))
    }
}

pub(crate) fn local_id(field: &str, value: &str) -> Result<String, ExtError> {
    let ok = !value.is_empty()
        && value.len() <= 40
        && value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(value.to_owned())
    } else {
        Err(err(format!("{field}: \"{}\" is not an id such as import-game", shown(value))))
    }
}

pub(crate) fn icon(field: &str, value: Option<&str>) -> Result<Option<String>, ExtError> {
    let Some(value) = value else { return Ok(None) };
    let ok = !value.is_empty() && value.len() <= 40 && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(Some(value.to_owned()))
    } else {
        Err(err(format!("{field}: \"{}\" is not an icon name such as folder-plus", shown(value))))
    }
}

/// A `when`, `checked`, `visible` or `enabled` expression: one line of at
/// most 200 characters (evaluated by the host's `WhenExpr`, never by JS).
pub(crate) fn expression(field: &str, value: Option<&str>) -> Result<Option<String>, ExtError> {
    opt_line(field, value, 200)
}

pub(crate) fn shown(text: &str) -> String {
    heronite_package::id::one_line(&text.chars().take(80).collect::<String>())
}

pub(crate) fn unique<'a>(field: &str, ids: impl IntoIterator<Item = &'a str>) -> Result<(), ExtError> {
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        if !seen.insert(id.to_ascii_lowercase()) {
            return Err(err(format!("{field}: \"{}\" is given twice", shown(id))));
        }
    }
    Ok(())
}

/// The systems an extension runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Linux,
    Windows,
}

impl Os {
    /// The system this build runs on, when it is one an extension can name.
    pub fn current() -> Option<Self> {
        if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else if cfg!(windows) {
            Some(Self::Windows)
        } else {
            None
        }
    }
}

/// What starts an extension's process (`[activation] on`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ActivationEvent {
    Startup,
    Command(String),
    Event(String),
    Uri,
}

impl ActivationEvent {
    fn parse(text: &str) -> Result<Self, ExtError> {
        let at = "activation.on";
        match text {
            "startup" => Ok(Self::Startup),
            "uri" => Ok(Self::Uri),
            _ => {
                if let Some(name) = text.strip_prefix("command:") {
                    return Ok(Self::Command(handler_name(at, name)?));
                }
                if let Some(name) = text.strip_prefix("event:") {
                    let ok = !name.is_empty()
                        && name.len() <= 128
                        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._".contains(&b));
                    if ok {
                        return Ok(Self::Event(name.to_owned()));
                    }
                    return Err(err(format!("{at}: \"{}\" is not an event such as event:library.loaded", shown(text))));
                }
                Err(err(format!("{at}: \"{}\" is not startup, uri, command:<name> or event:<name>", shown(text))))
            }
        }
    }

    /// As written in a manifest.
    pub fn text(&self) -> String {
        match self {
            Self::Startup => "startup".into(),
            Self::Uri => "uri".into(),
            Self::Command(c) => format!("command:{c}"),
            Self::Event(e) => format!("event:{e}"),
        }
    }
}

/// How often the host lets an extension send a request: `count` per `per`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub count: u32,
    pub per: Duration,
}

impl Rate {
    /// One request a second, when the manifest does not say.
    pub const DEFAULT: Rate = Rate { count: 1, per: Duration::from_secs(1) };

    /// The time between two requests.
    pub fn interval(&self) -> Duration {
        self.per / self.count.max(1)
    }

    /// `2/s`, `30/min`, `1/2s`, `1/5m`, `100/h`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = || format!("network.rate \"{}\" is not a rate such as \"2/s\", \"1/2s\" or \"30/min\"", shown(text));
        let (n, unit) = text.trim().split_once('/').ok_or_else(bad)?;
        let count: u32 = n.trim().parse().ok().filter(|n| *n > 0).ok_or_else(bad)?;
        let unit = unit.trim();
        let digits = unit.bytes().take_while(u8::is_ascii_digit).count();
        let times: u32 = if digits == 0 { 1 } else { unit[..digits].parse().ok().filter(|n| *n > 0).ok_or_else(bad)? };
        let one = match &unit[digits..] {
            "s" | "sec" | "second" => Duration::from_secs(1),
            "m" | "min" | "minute" => Duration::from_secs(60),
            "h" | "hour" => Duration::from_secs(3600),
            _ => return Err(bad()),
        };
        let rate = Rate { count, per: one * times };
        if f64::from(count) / rate.per.as_secs_f64() > MAX_RATE_PER_SECOND {
            return Err(format!("network.rate \"{}\" is faster than {MAX_RATE_PER_SECOND} requests a second", shown(text)));
        }
        Ok(rate)
    }

    /// As written in a manifest (`2/s`, `1/2s`, `30/min`).
    pub fn text(&self) -> String {
        let secs = self.per.as_secs();
        let unit = match secs {
            1 => "s".to_owned(),
            60 => "min".to_owned(),
            3600 => "h".to_owned(),
            s if s % 3600 == 0 => format!("{}h", s / 3600),
            s if s % 60 == 0 => format!("{}m", s / 60),
            s => format!("{s}s"),
        };
        format!("{}/{unit}", self.count)
    }
}

/// How a local origin's certificate is trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TlsPolicy {
    #[default]
    System,
    /// A self-signed certificate is shown to the user and its SHA-256 kept
    /// on first use; another one later must be approved again.
    PinFirstUse,
}

/// `[permissions.network] local`: addresses on this computer or the local
/// network, only the ones the user types into the named settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalNetwork {
    pub origins_from: Vec<String>,
    pub tls: TlsPolicy,
}

/// `[permissions.network]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkPermission {
    pub hosts: Vec<HostRule>,
    pub rate: Rate,
    pub cookies: bool,
    pub local: Option<LocalNetwork>,
}

impl Default for NetworkPermission {
    fn default() -> Self {
        Self { hosts: Vec::new(), rate: Rate::DEFAULT, cookies: false, local: None }
    }
}

/// What a picked handle is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PickKind {
    Folder,
    File,
}

/// What an extension may do inside a folder or file the user picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileAccess {
    #[serde(rename = "read")]
    Read,
    #[serde(rename = "read-write")]
    ReadWrite,
    /// Read, and send to the trash (never delete).
    #[serde(rename = "read+trash")]
    ReadTrash,
}

impl FileAccess {
    /// Whether this access includes all of `other`.
    pub fn covers(self, other: FileAccess) -> bool {
        self == other || other == FileAccess::Read
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ReadWrite => "read-write",
            Self::ReadTrash => "read+trash",
        }
    }
}

/// What picking a file grants: the file itself, or the folder it is in
/// (`grant = "parent"`, for a file that comes with others beside it, such
/// as a game's executable).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileGrantTarget {
    #[default]
    #[serde(rename = "self")]
    Self_,
    Parent,
}

/// One `[permissions.files] pick` entry: a folder or file the user will be
/// asked to choose, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilePick {
    pub id: String,
    pub kind: PickKind,
    pub access: FileAccess,
    pub purpose: String,
    #[serde(default)]
    pub grant: FileGrantTarget,
}

impl FilePick {
    /// What the handle it grants is: the folder for a `grant = "parent"` pick.
    pub fn granted_kind(&self) -> PickKind {
        match self.grant {
            FileGrantTarget::Parent => PickKind::Folder,
            FileGrantTarget::Self_ => self.kind,
        }
    }
}

/// `[permissions.files]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilesPermission {
    pub pick: Vec<FilePick>,
    pub export: bool,
}

impl FilesPermission {
    pub fn pick(&self, id: &str) -> Option<&FilePick> {
        self.pick.iter().find(|p| p.id == id)
    }
}

/// What of the library an extension may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LibraryReadScope {
    Games,
    Playtime,
    Activity,
    Art,
    Notes,
    Paths,
    Hidden,
    /// The user's emulators and their profiles (`emulators.list`), not the games.
    Emulators,
}

/// What of the library an extension may change (never what runs a game).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LibraryWriteScope {
    Status,
    Categories,
    Metadata,
    Favourite,
    Rating,
    Notes,
    /// Achievements for games (`games.setAchievements`), kept apart from the
    /// ones Heronite's own sources read and shown only where they have none.
    Achievements,
    /// Unlocks and progress of the achievements the extension imported, while
    /// a game is played (`games.updateAchievements`), announced as Heronite
    /// announces its own; only with [`Self::Achievements`].
    Unlocks,
    /// Games' play history (`games.addSessions`): past play sessions, the
    /// time played and when, kept apart from the sessions Heronite records.
    Playtime,
    /// Games' pictures (`games.setArt`): covers, backgrounds and logos read
    /// from a folder the user granted, copied into Heronite's art store.
    Art,
    /// Which games are hidden (`games.applyBatch`'s `hidden`): only with
    /// [`LibraryReadScope::Hidden`] too, and never while the hidden games are
    /// locked behind a PIN.
    Hidden,
    /// The library's own lists (`games.renameCategory`, `deleteCategory`,
    /// `createSmartGroup`, `deleteSmartGroup`, `createStatus`, and
    /// `createCategory` as `categories` allows it too), apart from the
    /// scopes that change games.
    Structure,
}

/// What an extension may add to the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LibraryCreateScope {
    Sideload,
}

/// `[permissions.library]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryPermission {
    #[serde(default)]
    pub read: Vec<LibraryReadScope>,
    #[serde(default)]
    pub write: Vec<LibraryWriteScope>,
    #[serde(default)]
    pub create: Vec<LibraryCreateScope>,
    #[serde(default)]
    pub store: bool,
    /// `app.removeGame`: opens Heronite's own "Remove from Collection" for a
    /// game, which the user confirms or cancels.
    #[serde(default)]
    pub remove: bool,
}

impl LibraryPermission {
    pub fn is_empty(&self) -> bool {
        self.read.is_empty() && self.write.is_empty() && self.create.is_empty() && !self.store && !self.remove
    }
}

/// `[permissions.launch]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchPermission {
    #[serde(default)]
    pub observe: bool,
    /// Runs before a game starts (safe environment, companions): the
    /// extension exports `onBeforeLaunch({ game, key })` and may answer
    /// `{ env: { NAME: "value" } }`, environment variables added to the
    /// game's process (`[A-Z_][A-Z0-9_]{0,63}`, one line of at most 1024
    /// characters, never `PATH`, `LD_*`, `WINE*`, `PROTON*`, `STEAM*`,
    /// `DXVK*`, `VKD3D*`, `HOME`, `USER`, `DISPLAY`, `WAYLAND_DISPLAY` or
    /// `XDG_*`). It has 3 seconds, and never holds the launch back.
    #[serde(default)]
    pub hook: bool,
    #[serde(default)]
    pub veto: bool,
    #[serde(default)]
    pub control: bool,
}

/// One `[permissions.auth] web_login` entry: a sign-in page shown by the
/// host; its cookies stay with the host and go only to `session_for`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebLoginSpec {
    pub id: String,
    pub start: String,
    pub done: String,
    pub session_for: String,
}

/// `[permissions.auth]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthPermission {
    pub web_login: Vec<WebLoginSpec>,
    pub secrets: bool,
    pub oauth: bool,
}

/// `[permissions.images]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImagesPermission {
    #[serde(default)]
    pub render: bool,
    #[serde(default)]
    pub palette: bool,
}

/// `[permissions.background]`: `every`, `playing` or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackgroundPermission {
    /// The scheduled run, at least [`MIN_BACKGROUND_EVERY`] apart.
    pub every: Option<Duration>,
    /// The scheduled run goes on while a game runs.
    pub while_playing: bool,
    /// A run while a game runs, this far apart (from
    /// [`MIN_BACKGROUND_PLAYING`] to [`MAX_BACKGROUND_PLAYING`]); only with
    /// `[permissions.launch] observe`, as it names the games that run.
    pub playing: Option<Duration>,
}

/// `[permissions.ui]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiPermission {
    #[serde(default)]
    pub layout: bool,
    /// Desktop view state, presets and user-triggered native actions.
    /// Kept separate from the older grid policy grant.
    #[serde(default)]
    pub desktop: bool,
    /// `ui.notify` with `system: true` also shows a notification of the
    /// system's, outside Heronite's window (at most one every 30 seconds).
    #[serde(default)]
    pub notifications: bool,
}

/// `[permissions.system]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemPermission {
    #[serde(default)]
    pub hardware: bool,
}

/// `[permissions.downloads]`: Heronite's download queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadsPermission {
    /// `downloads.list` and the `downloads.changed` event.
    #[serde(default)]
    pub observe: bool,
    /// `downloads.pause` and `downloads.resume` (only with `observe`).
    #[serde(default)]
    pub control: bool,
}

/// `[permissions.extensions]`: the other extensions it builds on, by id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionsPermission {
    /// `data.read`: what these extensions publish with `expose = true`.
    #[serde(default)]
    pub read: Vec<String>,
    /// `ext.run`: the commands these extensions mark `expose = true`.
    #[serde(default)]
    pub run: Vec<String>,
}

impl ExtensionsPermission {
    pub fn is_empty(&self) -> bool {
        self.read.is_empty() && self.run.is_empty()
    }
}

/// The optional-permission keys that stand for a whole list
/// (`network.hosts`, `extensions.read`): each entry of the list is a key of
/// its own under it (`network.hosts.api.example.org`, `extensions.read.<id>`).
pub const LIST_KEYS: [&str; 3] = ["network.hosts", "extensions.read", "extensions.run"];

/// The list key `key` is an entry of ([`LIST_KEYS`]), if it is one.
pub fn list_key_of(key: &str) -> Option<&'static str> {
    LIST_KEYS.into_iter().find(|list| key.strip_prefix(list).is_some_and(|rest| rest.starts_with('.') && rest.len() > 1))
}

/// `[permissions]`, checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions {
    pub network: NetworkPermission,
    pub files: FilesPermission,
    pub library: LibraryPermission,
    pub launch: LaunchPermission,
    pub auth: AuthPermission,
    pub images: ImagesPermission,
    pub background: Option<BackgroundPermission>,
    pub ui: UiPermission,
    pub system: SystemPermission,
    pub downloads: DownloadsPermission,
    pub extensions: ExtensionsPermission,
    pub optional: Vec<String>,
}

impl Permissions {
    /// The names [`Self::optional`] may hold: one per permission declared.
    pub fn keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        if !self.network.hosts.is_empty() {
            keys.push("network.hosts".to_owned());
        }
        for h in &self.network.hosts {
            keys.push(format!("network.hosts.{}", h.text()));
        }
        if self.network.cookies {
            keys.push("network.cookies".to_owned());
        }
        if self.network.local.is_some() {
            keys.push("network.local".to_owned());
        }
        keys.extend(self.files.pick.iter().map(|p| format!("files.pick.{}", p.id)));
        if self.files.export {
            keys.push("files.export".to_owned());
        }
        keys.extend(self.library.read.iter().map(|s| format!("library.read.{}", enum_text(s))));
        keys.extend(self.library.write.iter().map(|s| format!("library.write.{}", enum_text(s))));
        keys.extend(self.library.create.iter().map(|s| format!("library.create.{}", enum_text(s))));
        if self.library.store {
            keys.push("library.store".to_owned());
        }
        if self.library.remove {
            keys.push("library.remove".to_owned());
        }
        for (on, name) in [
            (self.launch.observe, "launch.observe"),
            (self.launch.hook, "launch.hook"),
            (self.launch.veto, "launch.veto"),
            (self.launch.control, "launch.control"),
            (self.auth.secrets, "auth.secrets"),
            (self.auth.oauth, "auth.oauth"),
            (self.images.render, "images.render"),
            (self.images.palette, "images.palette"),
            (self.background.is_some_and(|b| b.every.is_some()), "background"),
            (self.background.is_some_and(|b| b.while_playing), "background.while_playing"),
            (self.background.is_some_and(|b| b.playing.is_some()), "background.playing"),
            (self.ui.layout, "ui.layout"),
            (self.ui.desktop, "ui.desktop"),
            (self.ui.notifications, "ui.notifications"),
            (self.system.hardware, "system.hardware"),
            (self.downloads.observe, "downloads.observe"),
            (self.downloads.control, "downloads.control"),
        ] {
            if on {
                keys.push(name.to_owned());
            }
        }
        keys.extend(self.auth.web_login.iter().map(|w| format!("auth.web_login.{}", w.id)));
        for (list, ids) in [("extensions.read", &self.extensions.read), ("extensions.run", &self.extensions.run)] {
            if !ids.is_empty() {
                keys.push(list.to_owned());
            }
            keys.extend(ids.iter().map(|id| format!("{list}.{id}")));
        }
        keys
    }

    /// Whether `key` (one of [`Self::keys`]) is asked only at run time.
    pub fn is_optional(&self, key: &str) -> bool {
        self.optional.iter().any(|o| o == key)
    }

    /// Whether `key` is asked at run time: listed in `optional`, or one entry
    /// of a list (`network.hosts.<host>`, `extensions.read.<id>`) while the
    /// list as a whole is listed.
    pub fn covers_optional(&self, key: &str) -> bool {
        self.is_optional(key) || list_key_of(key).is_some_and(|list| self.is_optional(list))
    }
}

pub(crate) fn enum_text<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

/// An entry of a contributed list that runs a command when clicked
/// (`sidebar`, `library_add_menu`, `header_actions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub command: String,
    #[serde(default)]
    pub when: Option<String>,
}

/// `[contributes] commands`: the command palette's entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandContribution {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    /// Other extensions with this one in `[permissions.extensions] run` may
    /// run it (`ext.run`).
    #[serde(default)]
    pub expose: bool,
    /// A desktop library workflow that invokes this command instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

impl CommandContribution {
    pub fn replaced(&self) -> Option<heronite_package::desktop_action::DesktopAction> {
        heronite_package::desktop_action::DesktopAction::parse(self.replaces.as_deref()?).filter(|a| a.workflow().is_some())
    }
}

/// `[contributes] nav_pages`: a page of its own in the navigation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavPage {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub surface: String,
    /// A page of Heronite ([`heronite_package::ui_parts::Route`], `stats`)
    /// this page takes the place of while the extension runs: every way to
    /// that page opens this one. The user can switch it off in Settings →
    /// Extensions → UI & Activity.
    #[serde(default)]
    pub replaces: Option<String>,
}

impl NavPage {
    /// The page of Heronite it replaces, once [`parse`] has checked the
    /// manifest.
    pub fn replaced(&self) -> Option<heronite_package::ui_parts::Route> {
        heronite_package::ui_parts::Route::parse(self.replaces.as_deref()?)
    }
}

/// `[contributes] game_menu`: an item of a game's context menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    /// Shown only when this is true.
    #[serde(default)]
    pub when: Option<String>,
    #[serde(default)]
    pub checked: Option<String>,
    #[serde(default)]
    pub items: Vec<MenuItem>,
}

/// Where a widget may be placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WidgetTarget {
    Focus,
    Drawer,
    Shell,
    Toolbar,
    Footer,
    Console,
}

impl WidgetTarget {
    pub const ALL: [Self; 6] = [Self::Focus, Self::Drawer, Self::Shell, Self::Toolbar, Self::Footer, Self::Console];

    /// As written in the manifest and given to the surface (`props.target`).
    pub fn text(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::Drawer => "drawer",
            Self::Shell => "shell",
            Self::Toolbar => "toolbar",
            Self::Footer => "footer",
            Self::Console => "console",
        }
    }

    /// A full-width desktop region, independent of the selected game.
    pub fn is_desktop_bar(self) -> bool {
        matches!(self, Self::Toolbar | Self::Footer)
    }
}

/// `[contributes] widgets`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Widget {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    pub targets: Vec<WidgetTarget>,
    #[serde(default)]
    pub default_anchor: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
    /// A native information panel this widget may take over in Focus or the drawer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

impl Widget {
    pub const REPLACEABLE: [UiPart; 4] = [UiPart::Overview, UiPart::Details, UiPart::Related, UiPart::Hltb];

    /// An allowlist even when a caller has deserialized an unchecked manifest.
    pub fn replaced(&self) -> Option<UiPart> {
        let id = self.replaces.as_deref()?;
        Self::REPLACEABLE.into_iter().find(|part| part.id() == id)
    }
}

/// `[contributes] console_shelves`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleShelf {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub surface: Option<String>,
}

/// The theme colour of a badge or a game field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Accent,
    Info,
    Success,
    Warning,
    Danger,
    Muted,
}

/// `[contributes] card_badges`: a badge on a game's card, drawn from a
/// game-scoped `[[data]]` key, no script involved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardBadge {
    pub from: String,
    #[serde(default)]
    pub when: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    pub tone: Tone,
    #[serde(default)]
    pub text: Option<String>,
}

/// The native game sections that accept extra rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameFieldTarget {
    #[serde(rename = "game.quick_facts")]
    QuickFacts,
    #[serde(rename = "game.details")]
    Details,
}

/// A theme colour, or the tone published with this field's status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameFieldTone {
    Status,
    #[serde(untagged)]
    Fixed(Tone),
}

/// Display only. Filters and sort orders always see the original value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameFieldFormat {
    Grouped,
}

/// One native row backed by a game-scoped `[[data]]` key of this extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameField {
    pub id: String,
    pub label: String,
    pub target: GameFieldTarget,
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<GameFieldTone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<GameFieldFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    /// A second game-scoped key, supplying one line of plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip_from: Option<String>,
    /// A local `[[contributes.commands]]` id, invoked only on user action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// `[[contributes.hide]]`: a part of Heronite's interface the extension
/// hides while it runs ([`heronite_package::ui_parts`]). The user can show
/// each one again in Settings → Extensions → UI & Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HideContribution {
    /// A [`heronite_package::ui_parts::UiPart`] id, `action.play`.
    pub target: String,
    /// Hidden only while this holds, read against the extension's own
    /// global data (never a game's).
    #[serde(default)]
    pub when: Option<String>,
}

impl HideContribution {
    /// The part, once [`parse`] has checked the manifest.
    pub fn part(&self) -> Option<heronite_package::ui_parts::UiPart> {
        heronite_package::ui_parts::UiPart::parse(&self.target)
    }
}

/// `[[contributes.nav_tabs]]`: a tab in the header of the desktop window
/// that opens a page: one of Heronite's ([`heronite_package::ui_parts::Route`])
/// or one of the extension's own `nav_pages` (`ext:<its id>/<page id>`). The
/// user can switch each off and order them in Settings → Extensions → UI &
/// Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavTab {
    pub id: String,
    pub route: String,
    /// Required for its own page; a page of Heronite has its translated title.
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    /// Shown only while this holds, read against the extension's own global
    /// data (never a game's).
    #[serde(default)]
    pub when: Option<String>,
}

impl NavTab {
    /// The page of Heronite it opens, once [`parse`] has checked the
    /// manifest; `None` for one of the extension's own pages.
    pub fn route(&self) -> Option<heronite_package::ui_parts::Route> {
        heronite_package::ui_parts::Route::parse(&self.route)
    }

    /// The id of the extension's own page it opens (`ext:<id>/<page id>`).
    pub fn own_page(&self) -> Option<&str> {
        self.route.strip_prefix(heronite_package::ui_parts::EXT_ROUTE_PREFIX)?.split_once('/').map(|(_, page)| page)
    }
}

/// `[[contributes.keybindings]]`: a keyboard shortcut of the desktop that
/// runs one of the extension's `commands`, as its palette entry does. `key`
/// is kept as [`crate::keybinding::Chord::text`] writes it
/// (`ctrl+alt+shift+<key>`). The user can switch each off in Settings →
/// Extensions → UI & Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyBinding {
    pub command: String,
    pub key: String,
    /// Fires only while this holds, read against the extension's own global
    /// data (never a game's).
    #[serde(default)]
    pub when: Option<String>,
}

/// `[[contributes.search]]`: a search of the extension's own in the command
/// palette. Typing `keyword` and a space puts the palette in its scope: what
/// follows is given to `onSearch` ([`crate::search`]), and its answer is
/// listed. The user can switch each off in Settings → Extensions → UI &
/// Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchContribution {
    pub id: String,
    pub label: String,
    pub keyword: String,
    #[serde(default)]
    pub icon: Option<String>,
    /// Shown while nothing is typed after the keyword.
    #[serde(default)]
    pub placeholder: Option<String>,
    /// Offered only while this holds, read against the extension's own
    /// global data (never a game's).
    #[serde(default)]
    pub when: Option<String>,
}

/// `[[contributes.collections]]`: a collection of the desktop Collection's
/// filters whose games are the list the script publishes under `from`
/// (`data.publishList`), in its order. The user can switch each off in
/// Settings → Extensions → UI & Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionContribution {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    /// The id of a list of `data.publishList`.
    pub from: String,
    /// Offered only while this holds, read against the extension's own
    /// global data (never a game's).
    #[serde(default)]
    pub when: Option<String>,
}

/// `[[contributes.filters]]`: a filter of the desktop Collection on a
/// game-scoped `[[data]]` key `from`: a `bool` key is one switch, an `enum`
/// or `status` key one choice per value. The user can switch each off in
/// Settings → Extensions → UI & Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterContribution {
    pub id: String,
    pub label: String,
    pub from: String,
    /// Offered only while this holds, read against the extension's own
    /// global data (never a game's).
    #[serde(default)]
    pub when: Option<String>,
}

/// `[[contributes.sorts]]`: a sort order of the desktop Collection on a
/// game-scoped `number` or `string` `[[data]]` key `from`. The user can
/// switch each off in Settings → Extensions → UI & Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SortContribution {
    pub id: String,
    pub label: String,
    pub from: String,
    /// Offered only while this holds, read against the extension's own
    /// global data (never a game's).
    #[serde(default)]
    pub when: Option<String>,
}

/// When a [`Moment`] happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MomentKind {
    Boot,
    #[serde(rename = "console_enter")]
    ConsoleEnter,
}

impl MomentKind {
    /// As written in a manifest and given to the surface (`props.moment`).
    pub fn text(self) -> &'static str {
        match self {
            Self::Boot => "boot",
            Self::ConsoleEnter => "console_enter",
        }
    }
}

/// Which interface a [`Moment`] is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MomentMode {
    Desktop,
    Console,
}

/// `[[contributes.moments]]`: a time in the app's life when the host opens
/// one of the extension's surfaces by itself (an `overlay` frame covers the
/// whole window).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moment {
    pub on: MomentKind,
    pub surface: String,
    #[serde(default)]
    pub modes: Vec<MomentMode>,
    #[serde(default)]
    pub when_setting: Option<String>,
}

impl Moment {
    /// Whether it is for `mode`.
    pub fn for_mode(&self, mode: MomentMode) -> bool {
        self.modes.is_empty() || self.modes.contains(&mode)
    }
}

/// `[contributes]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contributes {
    #[serde(default)]
    pub commands: Vec<CommandContribution>,
    #[serde(default)]
    pub sidebar: Vec<ActionItem>,
    #[serde(default)]
    pub library_add_menu: Vec<ActionItem>,
    #[serde(default)]
    pub header_actions: Vec<ActionItem>,
    #[serde(default)]
    pub nav_pages: Vec<NavPage>,
    #[serde(default)]
    pub game_menu: Vec<MenuItem>,
    #[serde(default)]
    pub widgets: Vec<Widget>,
    #[serde(default)]
    pub console_shelves: Vec<ConsoleShelf>,
    #[serde(default)]
    pub card_badges: Vec<CardBadge>,
    #[serde(default)]
    pub game_fields: Vec<GameField>,
    #[serde(default)]
    pub uri: bool,
    #[serde(default)]
    pub moments: Vec<Moment>,
    #[serde(default)]
    pub hide: Vec<HideContribution>,
    #[serde(default)]
    pub nav_tabs: Vec<NavTab>,
    #[serde(default)]
    pub keybindings: Vec<KeyBinding>,
    #[serde(default)]
    pub search: Vec<SearchContribution>,
    #[serde(default)]
    pub collections: Vec<CollectionContribution>,
    #[serde(default)]
    pub filters: Vec<FilterContribution>,
    #[serde(default)]
    pub sorts: Vec<SortContribution>,
}

impl Contributes {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Whose a `[[data]]` value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataScope {
    Global,
    Game,
}

/// What a `[[data]]` value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataType {
    Bool,
    Number,
    String,
    Enum,
    Color,
    List,
    Status,
}

/// `[[data]]`: a typed value the extension publishes for themes, menus and
/// badges to read (`ext.<id>.<key>`, `ext.<id>.game.<key>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataKey {
    pub key: String,
    pub scope: DataScope,
    #[serde(rename = "type")]
    pub kind: DataType,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub sync: bool,
    /// Other extensions' scripts with this one in `[permissions.extensions]
    /// read` may read it (`data.read`). Themes and expressions read every
    /// value whatever it says.
    #[serde(default)]
    pub expose: bool,
}

/// How a store's playtime meets the library's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaytimePolicy {
    #[default]
    Raise,
    /// Taken only for a game never played.
    Initial,
}

/// How a store's game is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallMethod {
    Download,
    #[serde(rename = "pc-download")]
    PcDownload,
    Handoff,
}

/// `[library]`: a library (store) plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryPlugin {
    pub store: String,
    pub name: String,
    #[serde(default)]
    pub playtime: PlaytimePolicy,
    #[serde(default)]
    pub install: Vec<InstallMethod>,
}

/// A checked `extension.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub api: u32,
    pub id: String,
    pub name: String,
    pub version: semver::Version,
    pub author: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub description: Option<String>,
    pub main: String,
    pub memory: u64,
    pub platforms: Vec<Os>,
    pub activation: Vec<ActivationEvent>,
    pub permissions: Permissions,
    pub permissions_json: serde_json::Value,
    pub contributes: Contributes,
    pub data: Vec<DataKey>,
    pub library: Option<LibraryPlugin>,
    pub settings: SettingsSchema,
    /// `[translations.<language>]`, checked: the texts Heronite draws from
    /// the manifest in other languages ([`Self::localized`]).
    pub translations: crate::translations::Translations,
}

impl Manifest {
    /// The manifest as the interface shows it in `language` (a code of
    /// [`heronite_i18n::Lang::code`]): each text it draws (labels, the
    /// description, settings' labels...) in that language when
    /// `[translations]` has it, else in its base language (`pt` for
    /// `pt-BR`), else as written. Ids, keys, `when` expressions and `name`
    /// are never translated. The result has no `translations` left.
    pub fn localized(&self, language: &str) -> Manifest {
        crate::translations::localized(self, language)
    }

    /// Whether it runs on this system.
    pub fn supports_current_os(&self) -> bool {
        self.platforms.is_empty() || Os::current().is_some_and(|os| self.platforms.contains(&os))
    }

    pub fn data_key(&self, key: &str) -> Option<&DataKey> {
        self.data.iter().find(|d| d.key == key)
    }

    /// Whether `[activation]` names `event`.
    pub fn activates_on(&self, event: &ActivationEvent) -> bool {
        self.activation.contains(event)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    api: toml::Value,
    id: String,
    name: String,
    version: String,
    author: String,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    description: Option<String>,
    main: String,
    #[serde(default)]
    memory: Option<toml::Value>,
    #[serde(default)]
    platforms: Option<RawPlatforms>,
    #[serde(default)]
    activation: Option<RawActivation>,
    #[serde(default)]
    permissions: Option<RawPermissions>,
    #[serde(default)]
    contributes: Option<Contributes>,
    #[serde(default)]
    data: Vec<DataKey>,
    #[serde(default)]
    library: Option<LibraryPlugin>,
    #[serde(default)]
    settings: Option<toml::Value>,
    #[serde(default)]
    translations: crate::translations::Translations,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlatforms {
    #[serde(default)]
    os: Vec<Os>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawActivation {
    #[serde(default)]
    on: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawPermissions {
    #[serde(default)]
    network: Option<RawNetwork>,
    #[serde(default)]
    files: Option<RawFiles>,
    #[serde(default)]
    library: Option<LibraryPermission>,
    #[serde(default)]
    launch: Option<LaunchPermission>,
    #[serde(default)]
    auth: Option<RawAuth>,
    #[serde(default)]
    images: Option<ImagesPermission>,
    #[serde(default)]
    background: Option<RawBackground>,
    #[serde(default)]
    ui: Option<UiPermission>,
    #[serde(default)]
    system: Option<SystemPermission>,
    #[serde(default)]
    downloads: Option<DownloadsPermission>,
    #[serde(default)]
    extensions: Option<ExtensionsPermission>,
    #[serde(default)]
    optional: Option<RawOptional>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNetwork {
    #[serde(default)]
    hosts: Vec<String>,
    #[serde(default)]
    rate: Option<String>,
    #[serde(default)]
    cookies: bool,
    #[serde(default)]
    local: Option<RawLocal>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLocal {
    origins_from: Vec<String>,
    #[serde(default)]
    tls: TlsPolicy,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFiles {
    #[serde(default)]
    pick: Vec<FilePick>,
    #[serde(default)]
    export: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAuth {
    #[serde(default)]
    web_login: Vec<WebLoginSpec>,
    #[serde(default)]
    secrets: bool,
    #[serde(default)]
    oauth: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBackground {
    #[serde(default)]
    every: Option<String>,
    #[serde(default)]
    while_playing: bool,
    #[serde(default)]
    playing: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOptional {
    #[serde(default)]
    list: Vec<String>,
}

/// `30m`, `1h`, `1h30m`, `2d`: a duration of whole units.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut total = 0u64;
    let mut rest = text;
    while !rest.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let n: u64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let unit = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let secs = match &rest[..unit] {
            "s" => 1,
            "m" | "min" => 60,
            "h" => 3600,
            "d" => 86_400,
            _ => return None,
        };
        rest = &rest[unit..];
        total = total.checked_add(n.checked_mul(secs)?)?;
    }
    Some(Duration::from_secs(total))
}

fn parse_memory(value: &toml::Value) -> Result<u64, ExtError> {
    let bad = || err(format!("memory must be a size such as \"32MB\", from {} to {} MB", MIN_MEMORY / MB, MAX_MEMORY / MB));
    let mb = match value {
        toml::Value::Integer(n) => u64::try_from(*n).map_err(|_| bad())?,
        toml::Value::String(s) => {
            let s = s.trim();
            let digits = s.bytes().take_while(u8::is_ascii_digit).count();
            let n: u64 = s[..digits].parse().map_err(|_| bad())?;
            match s[digits..].trim() {
                "MB" | "MiB" | "M" | "mb" => n,
                _ => return Err(bad()),
            }
        }
        _ => return Err(bad()),
    };
    let bytes = mb.checked_mul(MB).ok_or_else(bad)?;
    if !(MIN_MEMORY..=MAX_MEMORY).contains(&bytes) {
        return Err(bad());
    }
    Ok(bytes)
}

fn api_of(table: &toml::Table) -> Result<u32, ExtError> {
    match table.get("api") {
        Some(toml::Value::Integer(n)) if *n >= 1 => {
            let n = u32::try_from(*n).unwrap_or(u32::MAX);
            if n > API_VERSION {
                Err(ExtError::NewerApi(n))
            } else {
                Ok(n)
            }
        }
        Some(_) => Err(err("api must be a contract version such as 1")),
        None => Err(err("api is missing (write api = 1)")),
    }
}

/// Reads and checks `extension.toml`.
pub fn parse(text: &str) -> Result<Manifest, ExtError> {
    let table: toml::Table = toml::from_str(text).map_err(|e| err(e.message().to_owned()))?;
    let api = api_of(&table)?;
    let raw: RawManifest = toml::from_str(text).map_err(|e| err(e.to_string().trim().to_owned()))?;
    let _ = &raw.api;
    let permissions_json = match table.get("permissions") {
        Some(p) => serde_json::to_value(p).map_err(|e| err(format!("permissions: {e}")))?,
        None => serde_json::Value::Object(Default::default()),
    };

    let id = raw.id.trim().to_owned();
    if !valid_id(&id) {
        return Err(err(format!("id \"{}\" must be 2 to 40 lowercase letters, digits and single dashes", shown(&id))));
    }
    let name = line("name", &raw.name, 40)?;
    let version_text = line("version", &raw.version, 64)?;
    let version = semver::Version::parse(&version_text).map_err(|e| err(format!("version \"{}\": {e}", shown(&version_text))))?;
    let author = line("author", &raw.author, 80)?;
    let license = opt_line("license", raw.license.as_deref(), 64)?;
    let homepage = match raw.homepage.as_deref().map(str::trim) {
        None => None,
        Some(h) if https_url(h) => Some(h.to_owned()),
        Some(h) => return Err(err(format!("homepage \"{}\" is not an https address", shown(h)))),
    };
    let description = match raw.description.as_deref() {
        Some(d) => {
            let d = d.trim();
            check_text("description", d, 300, true).map_err(err)?;
            Some(d.to_owned())
        }
        None => None,
    };
    let main = raw.main.trim().to_owned();
    heronite_ext_runtime::loader::check_path(&main).map_err(|e| err(format!("main: {e}")))?;
    if !heronite_ext_runtime::loader::is_module_path(&main) {
        return Err(err(format!("main \"{}\" must be a .js or .mjs file", shown(&main))));
    }
    let memory = raw.memory.as_ref().map(parse_memory).transpose()?.unwrap_or(DEFAULT_MEMORY);

    let mut platforms = raw.platforms.map(|p| p.os).unwrap_or_default();
    platforms.sort();
    platforms.dedup();

    let on = raw.activation.map(|a| a.on).unwrap_or_default();
    if on.len() > MAX_ACTIVATION {
        return Err(err(format!("activation.on lists more than {MAX_ACTIVATION} events")));
    }
    let mut activation: Vec<ActivationEvent> = Vec::new();
    for text in &on {
        let event = ActivationEvent::parse(text.trim())?;
        if !activation.contains(&event) {
            activation.push(event);
        }
    }

    let mut contributes = raw.contributes.unwrap_or_default();
    let permissions = permissions(&id, raw.permissions.unwrap_or_default())?;
    let data = check_data(raw.data)?;
    check_contributes(&id, &contributes, &data)?;
    check_keybindings(&mut contributes)?;
    check_search(&contributes.search)?;
    crate::library_views::check(&mut contributes, &data)?;
    if activation.contains(&ActivationEvent::Uri) && !contributes.uri {
        return Err(err("activation.on has uri, but [contributes] uri is not true"));
    }
    let library = match raw.library {
        Some(lib) => {
            if !permissions.library.store {
                return Err(err("[library] declares a store, but [permissions.library] store is not true"));
            }
            let store = lib.store.trim().to_owned();
            if !valid_id(&store) || store.len() > 24 {
                return Err(err(format!("library.store \"{}\" must be 2 to 24 lowercase letters, digits and dashes", shown(&store))));
            }
            let mut install = lib.install.clone();
            install.dedup();
            Some(LibraryPlugin { store, name: line("library.name", &lib.name, 40)?, playtime: lib.playtime, install })
        }
        None if permissions.library.store => return Err(err("[permissions.library] store = true needs a [library] table")),
        None => None,
    };

    let settings = match raw.settings {
        Some(value) => schema::parse(value, &schema::Context { permissions: &permissions, homepage: homepage.as_deref() })?,
        None => SettingsSchema::default(),
    };
    check_cross(&permissions, &settings, &data)?;
    check_moments(&contributes, &settings)?;
    let translations = crate::translations::parse(raw.translations)?;

    let mut manifest = Manifest {
        api,
        id,
        name,
        version,
        author,
        license,
        homepage,
        description,
        main,
        memory,
        platforms,
        activation,
        permissions,
        permissions_json,
        contributes,
        data,
        library,
        settings,
        translations,
    };
    crate::translations::check(&mut manifest)?;
    Ok(manifest)
}

fn permissions(ext_id: &str, raw: RawPermissions) -> Result<Permissions, ExtError> {
    let network = match raw.network {
        Some(n) => {
            if n.hosts.len() > MAX_HOSTS {
                return Err(err(format!("permissions.network.hosts lists more than {MAX_HOSTS} hosts")));
            }
            let mut hosts: Vec<HostRule> = Vec::new();
            for h in &n.hosts {
                let rule = HostRule::parse(h).map_err(|e| err(format!("permissions.network.hosts: {e}")))?;
                if !hosts.contains(&rule) {
                    hosts.push(rule);
                }
            }
            let rate = n.rate.as_deref().map(Rate::parse).transpose().map_err(err)?.unwrap_or(Rate::DEFAULT);
            let local = match n.local {
                Some(l) => {
                    if l.origins_from.is_empty() {
                        return Err(err("permissions.network.local.origins_from names no local-origin setting"));
                    }
                    let origins_from = l.origins_from.iter().map(|k| k.trim().to_owned()).collect::<Vec<_>>();
                    unique("permissions.network.local.origins_from", origins_from.iter().map(String::as_str))?;
                    Some(LocalNetwork { origins_from, tls: l.tls })
                }
                None => None,
            };
            NetworkPermission { hosts, rate, cookies: n.cookies, local }
        }
        None => NetworkPermission::default(),
    };

    let files = match raw.files {
        Some(f) => {
            if f.pick.len() > MAX_PICKS {
                return Err(err(format!("permissions.files.pick lists more than {MAX_PICKS} entries")));
            }
            let mut pick = Vec::new();
            for p in f.pick {
                if p.grant == FileGrantTarget::Parent && p.kind != PickKind::File {
                    return Err(err(format!(
                        "permissions.files.pick \"{}\": grant = \"parent\" is only for kind = \"file\"",
                        shown(p.id.trim())
                    )));
                }
                pick.push(FilePick {
                    id: local_id("permissions.files.pick.id", p.id.trim())?,
                    kind: p.kind,
                    access: p.access,
                    purpose: line("permissions.files.pick.purpose", &p.purpose, 120)?,
                    grant: p.grant,
                });
            }
            unique("permissions.files.pick", pick.iter().map(|p| p.id.as_str()))?;
            FilesPermission { pick, export: f.export }
        }
        None => FilesPermission::default(),
    };

    let mut library = raw.library.unwrap_or_default();
    for list in [&mut library.read as &mut dyn SortDedup, &mut library.write, &mut library.create] {
        list.sort_dedup();
    }
    // Hiding and showing games is for an extension that sees them: one that
    // could not would probe them, or flip a game it cannot tell is hidden.
    if library.write.contains(&LibraryWriteScope::Hidden) && !library.read.contains(&LibraryReadScope::Hidden) {
        return Err(err(
            "permissions.library write = [\"hidden\"] needs read = [\"hidden\"] too: an extension hides and shows only games it can see",
        ));
    }

    let auth = match raw.auth {
        Some(a) => {
            if a.web_login.len() > MAX_WEB_LOGINS {
                return Err(err(format!("permissions.auth.web_login lists more than {MAX_WEB_LOGINS} entries")));
            }
            let mut web_login = Vec::new();
            for w in a.web_login {
                let id = local_id("permissions.auth.web_login.id", w.id.trim())?;
                let at = format!("permissions.auth.web_login.{id}");
                for (key, url) in [("start", &w.start), ("done", &w.done)] {
                    if !https_url(url.trim()) {
                        return Err(err(format!("{at}.{key} \"{}\" is not an https address", shown(url))));
                    }
                }
                let session = HostRule::parse(&w.session_for).map_err(|e| err(format!("{at}.session_for: {e}")))?;
                if session.subdomains || session.http {
                    return Err(err(format!("{at}.session_for names one host, such as example.org")));
                }
                if heronite_package::net::check(&format!("https://{}/", session.host), &network.hosts).is_err() {
                    return Err(err(format!("{at}.session_for: {} is not in [permissions.network] hosts", session.host)));
                }
                web_login.push(WebLoginSpec {
                    id,
                    start: w.start.trim().to_owned(),
                    done: w.done.trim().to_owned(),
                    session_for: session.host,
                });
            }
            unique("permissions.auth.web_login", web_login.iter().map(|w| w.id.as_str()))?;
            AuthPermission { web_login, secrets: a.secrets, oauth: a.oauth }
        }
        None => AuthPermission::default(),
    };

    let background = match raw.background {
        Some(b) => {
            if b.every.is_none() && b.playing.is_none() {
                return Err(err("permissions.background needs every (such as \"1h\"), playing (such as \"30s\") or both"));
            }
            let every = match &b.every {
                Some(text) => {
                    let every = parse_duration(text).ok_or_else(|| {
                        err(format!("permissions.background.every \"{}\" is not a duration such as \"30m\" or \"1h\"", shown(text)))
                    })?;
                    if every < MIN_BACKGROUND_EVERY {
                        return Err(err(format!(
                            "permissions.background.every must be at least {} minutes",
                            MIN_BACKGROUND_EVERY.as_secs() / 60
                        )));
                    }
                    Some(every)
                }
                None if b.while_playing => {
                    return Err(err("permissions.background.while_playing is for every: it needs every too (playing runs while you play)"))
                }
                None => None,
            };
            let playing = match &b.playing {
                Some(text) => {
                    let playing = parse_duration(text).ok_or_else(|| {
                        err(format!("permissions.background.playing \"{}\" is not a duration such as \"30s\" or \"1m\"", shown(text)))
                    })?;
                    if !(MIN_BACKGROUND_PLAYING..=MAX_BACKGROUND_PLAYING).contains(&playing) {
                        return Err(err(format!(
                            "permissions.background.playing must be from {} seconds to {} minutes",
                            MIN_BACKGROUND_PLAYING.as_secs(),
                            MAX_BACKGROUND_PLAYING.as_secs() / 60
                        )));
                    }
                    Some(playing)
                }
                None => None,
            };
            Some(BackgroundPermission { every, while_playing: b.while_playing, playing })
        }
        None => None,
    };

    let mut permissions = Permissions {
        network,
        files,
        library,
        launch: raw.launch.unwrap_or_default(),
        auth,
        images: raw.images.unwrap_or_default(),
        background,
        ui: raw.ui.unwrap_or_default(),
        system: raw.system.unwrap_or_default(),
        downloads: raw.downloads.unwrap_or_default(),
        extensions: check_extensions(ext_id, raw.extensions.unwrap_or_default())?,
        optional: Vec::new(),
    };
    if permissions.launch.veto && !permissions.launch.hook {
        return Err(err("permissions.launch.veto needs hook = true"));
    }
    if permissions.downloads.control && !permissions.downloads.observe {
        return Err(err("permissions.downloads.control needs observe = true"));
    }
    // The run names the games that run, which only `launch.observe` tells.
    if permissions.background.is_some_and(|b| b.playing.is_some()) && !permissions.launch.observe {
        return Err(err("permissions.background.playing needs [permissions.launch] observe = true: it names the games that run"));
    }
    let writes = &permissions.library.write;
    if writes.contains(&LibraryWriteScope::Unlocks) && !writes.contains(&LibraryWriteScope::Achievements) {
        return Err(err(
            "permissions.library write = [\"unlocks\"] needs \"achievements\" too: it unlocks only achievements the extension imported",
        ));
    }
    let keys = permissions.keys();
    let mut optional = Vec::new();
    for key in raw.optional.map(|o| o.list).unwrap_or_default() {
        let key = key.trim().to_owned();
        if !keys.contains(&key) {
            return Err(err(format!("permissions.optional.list: \"{}\" names no permission this manifest asks for", shown(&key))));
        }
        if !optional.contains(&key) {
            optional.push(key);
        }
    }
    permissions.optional = optional;
    Ok(permissions)
}

/// `[permissions.extensions]`: valid ids, each once per list, never its own.
fn check_extensions(ext_id: &str, mut p: ExtensionsPermission) -> Result<ExtensionsPermission, ExtError> {
    for (name, ids) in [("read", &mut p.read), ("run", &mut p.run)] {
        let at = format!("permissions.extensions.{name}");
        if ids.len() > MAX_OTHER_EXTENSIONS {
            return Err(err(format!("{at} lists more than {MAX_OTHER_EXTENSIONS} extensions")));
        }
        for id in ids.iter_mut() {
            *id = id.trim().to_owned();
            if !valid_id(id) {
                return Err(err(format!("{at}: \"{}\" is not an extension id", shown(id))));
            }
            if id == ext_id {
                return Err(err(format!("{at}: \"{id}\" is this extension's own id")));
            }
        }
        unique(&at, ids.iter().map(String::as_str))?;
    }
    Ok(p)
}

trait SortDedup {
    fn sort_dedup(&mut self);
}

impl<T: Ord> SortDedup for Vec<T> {
    fn sort_dedup(&mut self) {
        self.sort();
        self.dedup();
    }
}

fn check_data(data: Vec<DataKey>) -> Result<Vec<DataKey>, ExtError> {
    if data.len() > MAX_DATA {
        return Err(err(format!("[[data]] lists more than {MAX_DATA} keys")));
    }
    let mut out = Vec::new();
    for mut d in data {
        let key = d.key.trim().to_owned();
        let ok = !key.is_empty()
            && key.len() <= 64
            && key.starts_with(|c: char| c.is_ascii_lowercase())
            && key.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));
        if !ok {
            return Err(err(format!("data.key \"{}\" is not a key such as stats.month_h", shown(&key))));
        }
        match d.kind {
            DataType::Enum => {
                if d.values.is_empty() || d.values.len() > MAX_ENUM_VALUES {
                    return Err(err(format!("data.{key}: an enum lists 1 to {MAX_ENUM_VALUES} values")));
                }
                for v in &mut d.values {
                    *v = line(&format!("data.{key}.values"), v, 40)?;
                }
                unique(&format!("data.{key}.values"), d.values.iter().map(String::as_str))?;
            }
            _ if !d.values.is_empty() => return Err(err(format!("data.{key}: only an enum has values"))),
            _ => {}
        }
        d.key = key;
        out.push(d);
    }
    unique("[[data]]", out.iter().map(|d| d.key.as_str()))?;
    Ok(out)
}

fn check_action_items(at: &str, items: &[ActionItem]) -> Result<(), ExtError> {
    if items.len() > MAX_CONTRIBUTIONS {
        return Err(err(format!("{at} lists more than {MAX_CONTRIBUTIONS} entries")));
    }
    for item in items {
        local_id(&format!("{at}.id"), &item.id)?;
        line(&format!("{at}.{}.label", item.id), &item.label, 60)?;
        icon(&format!("{at}.{}.icon", item.id), item.icon.as_deref())?;
        handler_name(&format!("{at}.{}.command", item.id), &item.command)?;
        expression(&format!("{at}.{}.when", item.id), item.when.as_deref())?;
    }
    unique(at, items.iter().map(|i| i.id.as_str()))
}

fn check_menu(at: &str, items: &[MenuItem], depth: usize) -> Result<(), ExtError> {
    if items.len() > MAX_MENU_ITEMS {
        return Err(err(format!("{at} lists more than {MAX_MENU_ITEMS} items")));
    }
    for item in items {
        local_id(&format!("{at}.id"), &item.id)?;
        let here = format!("{at}.{}", item.id);
        line(&format!("{here}.label"), &item.label, 60)?;
        icon(&format!("{here}.icon"), item.icon.as_deref())?;
        expression(&format!("{here}.when"), item.when.as_deref())?;
        expression(&format!("{here}.checked"), item.checked.as_deref())?;
        match (&item.command, item.items.is_empty()) {
            (Some(c), true) => {
                handler_name(&format!("{here}.command"), c)?;
            }
            (None, false) => {
                if depth >= 1 {
                    return Err(err(format!("{here}: a sub-item cannot open more items (menus have one level of sub-items)")));
                }
                if item.checked.is_some() {
                    return Err(err(format!("{here}: an item that opens sub-items cannot be checked")));
                }
                check_menu(&format!("{here}.items"), &item.items, depth + 1)?;
            }
            (Some(_), false) => return Err(err(format!("{here}: an item runs a command or opens items, not both"))),
            (None, true) => return Err(err(format!("{here}: an item needs a command or items"))),
        }
    }
    unique(at, items.iter().map(|i| i.id.as_str()))
}

fn check_contributes(ext_id: &str, c: &Contributes, data: &[DataKey]) -> Result<(), ExtError> {
    if c.commands.len() > MAX_CONTRIBUTIONS {
        return Err(err(format!("contributes.commands lists more than {MAX_CONTRIBUTIONS} entries")));
    }
    for cmd in &c.commands {
        handler_name("contributes.commands.id", &cmd.id)?;
        line(&format!("contributes.commands.{}.label", cmd.id), &cmd.label, 80)?;
        icon(&format!("contributes.commands.{}.icon", cmd.id), cmd.icon.as_deref())?;
        if cmd.replaces.is_some() && cmd.replaced().is_none() {
            let ids = heronite_package::desktop_action::DesktopAction::REPLACEABLE.iter().map(|(id, _)| *id).collect::<Vec<_>>().join(", ");
            return Err(err(format!("contributes.commands.{}.replaces must name one of {ids}", cmd.id)));
        }
    }
    unique("contributes.commands", c.commands.iter().map(|i| i.id.as_str()))?;
    unique("contributes.commands.replaces", c.commands.iter().filter_map(|cmd| cmd.replaces.as_deref()))?;
    check_action_items("contributes.sidebar", &c.sidebar)?;
    check_action_items("contributes.library_add_menu", &c.library_add_menu)?;
    check_action_items("contributes.header_actions", &c.header_actions)?;
    if c.nav_pages.len() > 4 {
        return Err(err("contributes.nav_pages lists more than 4 pages"));
    }
    for p in &c.nav_pages {
        local_id("contributes.nav_pages.id", &p.id)?;
        line(&format!("contributes.nav_pages.{}.label", p.id), &p.label, 40)?;
        icon(&format!("contributes.nav_pages.{}.icon", p.id), p.icon.as_deref())?;
        handler_name(&format!("contributes.nav_pages.{}.surface", p.id), &p.surface)?;
    }
    unique("contributes.nav_pages", c.nav_pages.iter().map(|i| i.id.as_str()))?;
    check_menu("contributes.game_menu", &c.game_menu, 0)?;
    if c.widgets.len() > MAX_CONTRIBUTIONS {
        return Err(err(format!("contributes.widgets lists more than {MAX_CONTRIBUTIONS} widgets")));
    }
    for w in &c.widgets {
        local_id("contributes.widgets.id", &w.id)?;
        let at = format!("contributes.widgets.{}", w.id);
        opt_line(&format!("{at}.label"), w.label.as_deref(), 60)?;
        if w.targets.is_empty() {
            let names = WidgetTarget::ALL.map(WidgetTarget::text).join(", ");
            return Err(err(format!("{at}.targets names no place ({names})")));
        }
        if w.targets.iter().copied().any(WidgetTarget::is_desktop_bar) {
            if w.surface.is_none() {
                return Err(err(format!("{at}.surface is required for toolbar and footer widgets")));
            }
            unique(&format!("{at}.targets"), w.targets.iter().copied().map(WidgetTarget::text))?;
        }
        if w.replaces.is_some() {
            let Some(part) = w.replaced() else {
                let ids = Widget::REPLACEABLE.map(UiPart::id).join(", ");
                return Err(err(format!("{at}.replaces must name one of {ids}")));
            };
            if w.surface.is_none() || w.default_anchor.is_some() {
                return Err(err(format!("{at}.replaces needs a live surface and cannot be combined with default_anchor")));
            }
            if !w.targets.iter().all(|t| matches!(t, WidgetTarget::Focus | WidgetTarget::Drawer)) {
                return Err(err(format!("{at}.replaces is only for focus and drawer widgets")));
            }
            unique(&format!("{at}.targets"), w.targets.iter().copied().map(WidgetTarget::text))?;
            if c.hide.iter().any(|h| h.part() == Some(part)) {
                return Err(err(format!("{at}.replaces cannot also hide {}", part.id())));
            }
        }
        if let Some(anchor) = &w.default_anchor {
            let region = anchor.strip_prefix("after:").or_else(|| anchor.strip_prefix("before:"));
            let ok = region
                .is_some_and(|r| !r.is_empty() && r.len() <= 64 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)));
            if !ok {
                return Err(err(format!("{at}.default_anchor \"{}\" is not after:<region> or before:<region>", shown(anchor))));
            }
        }
        if let Some(s) = &w.surface {
            handler_name(&format!("{at}.surface"), s)?;
        }
    }
    unique("contributes.widgets", c.widgets.iter().map(|i| i.id.as_str()))?;
    if c.console_shelves.len() > 8 {
        return Err(err("contributes.console_shelves lists more than 8 shelves"));
    }
    for s in &c.console_shelves {
        local_id("contributes.console_shelves.id", &s.id)?;
        // The list a shelf shows is published under its id (`publish_list`
        // takes lowercase ids only).
        if s.id.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(err(format!("contributes.console_shelves.{}: a shelf id is lowercase (letters, digits, - and _)", shown(&s.id))));
        }
        line(&format!("contributes.console_shelves.{}.label", s.id), &s.label, 40)?;
        if let Some(surface) = &s.surface {
            handler_name(&format!("contributes.console_shelves.{}.surface", s.id), surface)?;
        }
    }
    unique("contributes.console_shelves", c.console_shelves.iter().map(|i| i.id.as_str()))?;
    if c.card_badges.len() > 4 {
        return Err(err("contributes.card_badges lists more than 4 badges"));
    }
    for b in &c.card_badges {
        let at = format!("contributes.card_badges.{}", shown(&b.from));
        match data.iter().find(|d| d.key == b.from) {
            Some(d) if d.scope == DataScope::Game => {}
            Some(_) => return Err(err(format!("{at}: from names a [[data]] key whose scope is not game"))),
            None => return Err(err(format!("{at}: from names no [[data]] key"))),
        }
        expression(&format!("{at}.when"), b.when.as_deref())?;
        icon(&format!("{at}.icon"), b.icon.as_deref())?;
        opt_line(&format!("{at}.text"), b.text.as_deref(), 24)?;
    }
    for target in [WidgetTarget::Focus, WidgetTarget::Drawer] {
        let replacements = c.widgets.iter().filter(|w| w.targets.contains(&target)).filter_map(|w| w.replaces.as_deref());
        unique(&format!("contributes.widgets.replaces on {}", target.text()), replacements)?;
    }
    check_hide(&c.hide)?;
    check_replaces(&c.nav_pages, &c.hide)?;
    check_nav_tabs(ext_id, &c.nav_tabs, &c.nav_pages)
}

/// Checks each `[[contributes.nav_pages]] replaces`: a page of Heronite that
/// may be replaced ([`heronite_package::ui_parts::check_replace`]), named by
/// one page at most, and not also hidden by the same manifest.
fn check_replaces(pages: &[NavPage], hide: &[HideContribution]) -> Result<(), ExtError> {
    for p in pages {
        let Some(replaces) = &p.replaces else { continue };
        let at = format!("contributes.nav_pages.{}.replaces", p.id);
        let route = heronite_package::ui_parts::check_replace(&shown(replaces)).map_err(|why| err(format!("{at}: {why}")))?;
        if let Some(h) = hide.iter().find(|h| h.part().is_some_and(|part| route.part() == Some(part))) {
            return Err(err(format!(
                "{at}: \"{}\" is also hidden by contributes.hide (\"{}\"); a page cannot both take the place of a page and hide it",
                route.id(),
                h.target
            )));
        }
    }
    unique("contributes.nav_pages.replaces", pages.iter().filter_map(|p| p.replaces.as_deref()))
}

fn check_nav_tabs(ext_id: &str, tabs: &[NavTab], pages: &[NavPage]) -> Result<(), ExtError> {
    use heronite_package::ui_parts::{check_tab, EXT_ROUTE_PREFIX};
    if tabs.len() > MAX_CONTRIBUTIONS {
        return Err(err(format!("contributes.nav_tabs lists more than {MAX_CONTRIBUTIONS} tabs")));
    }
    for t in tabs {
        local_id("contributes.nav_tabs.id", &t.id)?;
        let at = format!("contributes.nav_tabs.{}", t.id);
        opt_line(&format!("{at}.label"), t.label.as_deref(), 24)?;
        icon(&format!("{at}.icon"), t.icon.as_deref())?;
        if t.route.starts_with(EXT_ROUTE_PREFIX) {
            let own = format!("{EXT_ROUTE_PREFIX}{ext_id}/");
            let Some(page) = t.route.strip_prefix(&own) else {
                return Err(err(format!(
                    "{at}.route: \"{}\" is not one of this extension's pages; a tab opens a page of Heronite or one of its own, {own}<page id>",
                    shown(&t.route)
                )));
            };
            let Some(own_page) = pages.iter().find(|p| p.id == page) else {
                let ids: Vec<&str> = pages.iter().map(|p| p.id.as_str()).collect();
                let has = if ids.is_empty() { "it has none".to_owned() } else { format!("it has {}", ids.join(", ")) };
                return Err(err(format!("{at}.route: \"{}\" names no page of contributes.nav_pages ({has})", shown(&t.route))));
            };
            // Its tab is the replaced page's, which opens it while it replaces it.
            if let Some(route) = own_page.replaced() {
                return Err(err(format!(
                    "{at}.route: the page \"{page}\" takes the place of \"{}\"; name route = \"{}\", whose tab opens it",
                    route.id(),
                    route.id()
                )));
            }
            if t.label.is_none() {
                return Err(err(format!("{at}.label is required for a tab that opens one of the extension's own pages")));
            }
        } else if let Err(why) = check_tab(&shown(&t.route)) {
            let why = if t.route == "collection" {
                why
            } else {
                format!("{why}, or {EXT_ROUTE_PREFIX}{ext_id}/<page id> for one of its own pages")
            };
            return Err(err(format!("{at}.route: {why}")));
        }
        let when = format!("{at}.when");
        expression(&when, t.when.as_deref())?;
        if t.when.as_deref().is_some_and(reads_game) {
            return Err(err(format!(
                "{when} reads a game; the header's tabs are the same for every game, so it may read only the extension's data"
            )));
        }
    }
    unique("contributes.nav_tabs", tabs.iter().map(|t| t.id.as_str()))?;
    unique("contributes.nav_tabs.route", tabs.iter().map(|t| t.route.as_str()))
}

const MAX_KEYBINDINGS: usize = 16;

/// Checks `[[contributes.keybindings]]` and keeps each `key` in one order
/// (`ctrl+alt+shift+<key>`). One of Heronite's own shortcuts
/// ([`crate::keybinding::RESERVED`]) is not refused here: the list grows
/// with Heronite, and an installed extension must still load when a later
/// release takes its key (the shortcut then never fires). `ext check`
/// refuses it ([`crate::devtools::check`]).
fn check_keybindings(c: &mut Contributes) -> Result<(), ExtError> {
    use crate::keybinding::Chord;
    if c.keybindings.len() > MAX_KEYBINDINGS {
        return Err(err(format!("contributes.keybindings lists more than {MAX_KEYBINDINGS} shortcuts")));
    }
    for (i, b) in c.keybindings.iter_mut().enumerate() {
        let at = format!("contributes.keybindings[{i}]");
        let chord = Chord::parse(&shown(&b.key)).map_err(|why| err(format!("{at}.key: {why}")))?;
        let key = chord.text();
        if !c.commands.iter().any(|cmd| cmd.id == b.command) {
            let ids: Vec<&str> = c.commands.iter().map(|cmd| cmd.id.as_str()).collect();
            let has = if ids.is_empty() { "it has none".to_owned() } else { format!("it has {}", ids.join(", ")) };
            return Err(err(format!("{at}.command: \"{}\" names no command of contributes.commands ({has})", shown(&b.command))));
        }
        let when = format!("{at}.when");
        expression(&when, b.when.as_deref())?;
        if b.when.as_deref().is_some_and(reads_game) {
            return Err(err(format!(
                "{when} reads a game; a shortcut is the same for every game, so it may read only the extension's data"
            )));
        }
        b.key = key;
    }
    unique("contributes.keybindings.key", c.keybindings.iter().map(|b| b.key.as_str()))
}

/// Checks `[[contributes.search]]` ([`crate::search::check_keyword`] for
/// each `keyword`).
fn check_search(searches: &[SearchContribution]) -> Result<(), ExtError> {
    use crate::search::MAX_SEARCHES;
    if searches.len() > MAX_SEARCHES {
        return Err(err(format!("contributes.search lists more than {MAX_SEARCHES} searches")));
    }
    for s in searches {
        local_id("contributes.search.id", &s.id)?;
        let at = format!("contributes.search.{}", s.id);
        line(&format!("{at}.label"), &s.label, 60)?;
        crate::search::check_keyword(&s.keyword).map_err(|why| err(format!("{at}.keyword: {why}")))?;
        icon(&format!("{at}.icon"), s.icon.as_deref())?;
        opt_line(&format!("{at}.placeholder"), s.placeholder.as_deref(), 120)?;
        let when = format!("{at}.when");
        expression(&when, s.when.as_deref())?;
        if s.when.as_deref().is_some_and(reads_game) {
            return Err(err(format!("{when} reads a game; a search is the same for every game, so it may read only the extension's data")));
        }
    }
    unique("contributes.search", searches.iter().map(|s| s.id.as_str()))?;
    unique("contributes.search.keyword", searches.iter().map(|s| s.keyword.as_str()))
}

fn check_hide(hide: &[HideContribution]) -> Result<(), ExtError> {
    if hide.len() > MAX_CONTRIBUTIONS {
        return Err(err(format!("contributes.hide lists more than {MAX_CONTRIBUTIONS} parts")));
    }
    for h in hide {
        if h.part().is_none() {
            // Checked as shown, so the error quotes it safely; no part's id
            // changes by being shown.
            let why = heronite_package::ui_parts::check(&shown(&h.target)).err().unwrap_or_default();
            return Err(err(format!("contributes.hide.target: {why}")));
        }
        let at = format!("contributes.hide.{}.when", h.target);
        expression(&at, h.when.as_deref())?;
        if h.when.as_deref().is_some_and(reads_game) {
            return Err(err(format!(
                "{at} reads a game; what is hidden is the same for every game, so it may read only the extension's data"
            )));
        }
    }
    unique("contributes.hide", hide.iter().map(|h| h.target.as_str()))
}

/// Whether an expression names a game's flag (`game.installed`), as opposed
/// to a key that merely ends in `game.`.
pub(crate) fn reads_game(expr: &str) -> bool {
    expr.match_indices("game.")
        .any(|(i, _)| expr[..i].chars().next_back().is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')))
}

fn check_status_binds(settings: &SettingsSchema, data: &[DataKey]) -> Result<(), ExtError> {
    for f in settings.all_fields() {
        let schema::FieldKind::Status { bind } = &f.kind else { continue };
        let key = bind.strip_prefix("data:").unwrap_or(bind);
        match data.iter().find(|d| d.key == key) {
            None => return Err(err(format!("setting {}: bind \"{}\" names no [[data]] key", f.key, shown(bind)))),
            Some(d) if d.scope != DataScope::Global => {
                return Err(err(format!("setting {}: bind \"{}\" must be a [[data]] key with scope = \"global\"", f.key, shown(bind))))
            }
            Some(d) if !matches!(d.kind, DataType::Status | DataType::String) => {
                return Err(err(format!("setting {}: bind \"{}\" must be a [[data]] key of type status (or string)", f.key, shown(bind))))
            }
            Some(_) => {}
        }
    }
    Ok(())
}

const MAX_MOMENTS: usize = 4;

fn check_moments(c: &Contributes, settings: &SettingsSchema) -> Result<(), ExtError> {
    if c.moments.len() > MAX_MOMENTS {
        return Err(err(format!("contributes.moments lists more than {MAX_MOMENTS} moments")));
    }
    let mut seen = std::collections::HashSet::new();
    for (i, m) in c.moments.iter().enumerate() {
        let at = format!("contributes.moments[{i}]");
        handler_name(&format!("{at}.surface"), &m.surface)?;
        if let Some(key) = &m.when_setting {
            match settings.field(key) {
                Some(f) if f.kind.has_value() && f.kind != schema::FieldKind::Secret => {}
                _ => return Err(err(format!("{at}.when_setting: \"{}\" is no setting with a value", shown(key)))),
            }
        }
        // Entering console mode only ever happens in console mode.
        let modes = match (m.on, m.modes.is_empty()) {
            (MomentKind::ConsoleEnter, _) => vec![MomentMode::Console],
            (_, true) => vec![MomentMode::Desktop, MomentMode::Console],
            (_, false) => m.modes.clone(),
        };
        for mode in modes {
            if !seen.insert((m.on, mode)) {
                return Err(err(format!("{at}: another moment is already for {} in {:?} mode", m.on.text(), mode).to_lowercase()));
            }
        }
    }
    Ok(())
}

fn check_cross(permissions: &Permissions, settings: &SettingsSchema, data: &[DataKey]) -> Result<(), ExtError> {
    check_status_binds(settings, data)?;
    let origins: Vec<&str> =
        settings.all_fields().filter(|f| matches!(f.kind, schema::FieldKind::LocalOrigin)).map(|f| f.key.as_str()).collect();
    match &permissions.network.local {
        Some(local) => {
            for key in &local.origins_from {
                if !origins.contains(&key.as_str()) {
                    return Err(err(format!("permissions.network.local.origins_from: \"{}\" is no local-origin setting", shown(key))));
                }
            }
            if let Some(extra) = origins.iter().find(|k| !local.origins_from.iter().any(|o| o == *k)) {
                return Err(err(format!("setting {extra}: a local-origin setting must be in permissions.network.local.origins_from")));
            }
        }
        None if !origins.is_empty() => {
            return Err(err(format!("setting {}: a local-origin setting needs [permissions.network] local", origins[0])));
        }
        None => {}
    }
    Ok(())
}

#[cfg(test)]
#[path = "manifest_tests.rs"]
mod tests;
