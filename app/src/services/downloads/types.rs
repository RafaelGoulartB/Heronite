use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::store_libraries::Source;
use heronite_epic::cmd::Cancel;
use heronite_launch::epic_launcher::installs::Registration;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BusyKind {
    SaveSync,
    SaveRestore,
    Other,
}

#[derive(Clone)]
pub struct Busy {
    pub label: SharedString,
    /// A local restore must never look like a transfer to the store.
    pub kind: BusyKind,
    /// 0..=100 when known.
    pub percent: Option<f32>,
    pub cancel: Option<Arc<Cancel>>,
}

impl From<&str> for Busy {
    fn from(label: &str) -> Self {
        Self { label: label.to_owned().into(), kind: BusyKind::Other, percent: None, cancel: None }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Account {
    pub logged_in: bool,
    pub name: String,
    /// The saved sign-in stopped working: shown as logged out, with "Log in again", until the next login (or logout).
    pub expired: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub owned: usize,
    pub installed: usize,
    /// A journal can outlive the last active install, including during removal.
    pub(super) has_epic_journal: bool,
    /// Facts the Collection's slimmed-down game model leaves out.
    pub(super) flags: Arc<HashMap<String, GameFlags>>,
}

/// What the library file says about a game that [`CollectionGame`] drops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameFlags {
    /// `dlcList` is not empty.
    pub has_dlcs: bool,
    /// EA App / Ubisoft Connect games (`thirdPartyManagedApp`).
    pub third_party: bool,
    /// The Epic Games Launcher lists this exact install.
    pub epic_install: Option<Registration>,
}

impl GameFlags {
    /// Legendary can remove its own record while leaving all of EGLv2's files behind.
    pub fn uninstall_in_epic(self) -> bool {
        self.epic_install == Some(Registration::V2)
    }
}

/// The stores besides Epic: their games install through gogdl / nile / butler but share the download queue, the Collection glue and the pages with Epic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Store {
    Gog,
    Amazon,
    Itch,
}

impl Store {
    pub const ALL: [Store; 3] = [Store::Gog, Store::Amazon, Store::Itch];

    /// The part of the app it is (`heronite_platform::features`).
    pub fn feature(self) -> heronite_platform::Feature {
        match self {
            Store::Gog => heronite_platform::Feature::GogStore,
            Store::Amazon => heronite_platform::Feature::AmazonStore,
            Store::Itch => heronite_platform::Feature::ItchStore,
        }
    }

    pub fn available(self) -> bool {
        heronite_platform::supported(self.feature())
    }

    pub fn source(self) -> Source {
        match self {
            Store::Gog => Source::Gog,
            Store::Amazon => Source::Amazon,
            Store::Itch => Source::Itch,
        }
    }

    /// `GameInfo.runner` of its games.
    pub fn runner(self) -> &'static str {
        self.source().runner()
    }

    pub fn from_runner(runner: &str) -> Option<Store> {
        match runner {
            "gog" => Some(Store::Gog),
            "nile" => Some(Store::Amazon),
            "itch" => Some(Store::Itch),
            _ => None,
        }
    }

    /// The store's name (a brand: not translated).
    pub fn name(self) -> &'static str {
        self.source().name()
    }

    /// Its key in `heronite_data::store_folders`.
    pub fn folder_key(self) -> &'static str {
        self.source().id()
    }
}

/// Account, library counts and updates of a [`Store`].
#[derive(Clone, Debug, Default)]
pub struct StoreState {
    pub account: Account,
    pub owned: usize,
    pub installed: usize,
    pub updates: HashSet<String>,
    /// Games kept on an older build (GOG): no update is looked for.
    pub pinned: HashSet<String>,
    pub refreshing: bool,
    pub logging_in: bool,
    /// Last problem of login / refresh, for the store's page.
    pub last_error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueState {
    Downloading,
    Paused,
    Waiting,
}

/// What the install dialog (or an update) asks the queue for.
#[derive(Clone, Debug)]
pub struct InstallRequest {
    pub game_info: Value,
    pub path: String,
    pub platform: String,
    pub sdl_tags: Vec<String>,
    pub dlcs: Vec<String>,
    pub language: String,
    /// (Download, installed) bytes for the selected content.
    pub sizes: Option<(u64, u64)>,
    /// Wine settings to store for the game (Linux): prefix and wine version.
    pub wine_prefix: Option<String>,
    pub wine_version: Option<Value>,
    /// "Force install" with too little free space: legendary skips its own check (gogdl and nile cannot).
    pub ignore_free_space: bool,
    /// GOG: an older build to install instead of the latest.
    pub build: Option<String>,
    /// itch.io: the file to install.
    pub upload: Option<i64>,
}

#[derive(Clone, Debug)]
pub enum DownloadsEvent {
    /// The Epic library file or the install state changed.
    LibraryChanged,
    Toast(String, bool),
    /// "Enable EOS Overlay" was asked for a game but the overlay is not installed: the Collection offers to install it now.
    EosNotInstalled {
        app_name: String,
    },
}

/// The EOS Overlay as the Epic page shows it.
#[derive(Clone, Debug, Default)]
pub struct EosStatus {
    pub installed: bool,
    pub version: String,
    pub latest: String,
    /// "Check for updates" is running.
    pub checking: bool,
    /// Windows: whether the overlay is on, for every game at once (`None` until read, and on Linux, where it is per prefix).
    pub enabled: Option<bool>,
}

/// Whether the overlay is on for the prefix of one game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EosGame {
    Loading,
    Enabled,
    Disabled,
    /// Not applicable here (the overlay is per prefix on Linux only).
    Unavailable,
}
