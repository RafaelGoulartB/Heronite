pub mod achievements;
pub(crate) mod addon_updates;
pub mod clients;
pub mod cloud_saves;
pub mod compression;
#[cfg(target_os = "linux")]
pub mod controllers;
pub mod downloads;
pub mod emulator_installs;
pub mod extensions;
pub mod game_folders;
pub mod hidden_lock;
pub mod hooks;
pub mod install_health;
pub mod launch_blocker;
pub mod launcher_imports;
pub mod mods;
pub mod outside_games;
pub mod proton_setup;
pub mod recomps;
pub mod replay;
pub mod script_install;
pub mod session;
pub mod software;
pub mod steam_library;
pub mod steam_watch;
pub mod store_libraries;
pub mod sunshine;
pub mod sync;
pub mod themes;
pub mod update;
pub mod upkeep;
pub mod widgets;
pub mod xbox_library;

use gpui_kit::*;
use heronite_data::DataPaths;

pub use downloads::Downloads;
#[allow(unused_imports, reason = "the themes dialog and Settings → Appearance reach the service through these")]
pub use themes::{themes, themes_started};

struct DownloadsGlobal(Entity<Downloads>);
impl Global for DownloadsGlobal {}

/// The Epic service when something started it already (read-only callers that must not start it, e.g. the command palette's listing).
pub fn downloads_started(cx: &App) -> Option<Entity<Downloads>> {
    cx.try_global::<DownloadsGlobal>().map(|g| g.0.clone())
}

/// The Epic service: download queue, account, library refresh and game operations (see [`Downloads`]).
pub fn downloads(cx: &mut App) -> Entity<Downloads> {
    if let Some(g) = cx.try_global::<DownloadsGlobal>() {
        return g.0.clone();
    }
    let data_paths = DataPaths::detect();
    store_libraries::get(cx);
    let entity = cx.new(|cx| Downloads::new(data_paths, cx));
    cx.set_global(DownloadsGlobal(entity.clone()));
    entity
}

struct LauncherImportsGlobal(Entity<launcher_imports::LauncherImports>);
impl Global for LauncherImportsGlobal {}

/// The other launchers' games (created, and its first look started, on first use).
pub fn launcher_imports(cx: &mut App) -> Entity<launcher_imports::LauncherImports> {
    if let Some(g) = cx.try_global::<LauncherImportsGlobal>() {
        return g.0.clone();
    }
    let entity = cx.new(|cx| launcher_imports::LauncherImports::new(DataPaths::detect(), cx));
    cx.set_global(LauncherImportsGlobal(entity.clone()));
    entity
}

struct SteamLibraryGlobal(Entity<steam_library::SteamLibrary>);
impl Global for SteamLibraryGlobal {}

/// The Steam library service when something started it already.
pub fn steam_library_started(cx: &App) -> Option<Entity<steam_library::SteamLibrary>> {
    cx.try_global::<SteamLibraryGlobal>().map(|g| g.0.clone())
}

/// The Steam library service (created, and its timer started, on first use).
pub fn steam_library(cx: &mut App) -> Entity<steam_library::SteamLibrary> {
    if let Some(g) = cx.try_global::<SteamLibraryGlobal>() {
        return g.0.clone();
    }
    let entity = cx.new(|cx| steam_library::SteamLibrary::new(DataPaths::detect(), cx));
    cx.set_global(SteamLibraryGlobal(entity.clone()));
    entity
}

struct XboxLibraryGlobal(Entity<xbox_library::XboxLibrary>);
impl Global for XboxLibraryGlobal {}

/// The Xbox games service when something started it already.
pub fn xbox_library_started(cx: &App) -> Option<Entity<xbox_library::XboxLibrary>> {
    cx.try_global::<XboxLibraryGlobal>().map(|g| g.0.clone())
}

/// The Xbox games service (created, and its timer started, on first use).
pub fn xbox_library(cx: &mut App) -> Entity<xbox_library::XboxLibrary> {
    if let Some(g) = cx.try_global::<XboxLibraryGlobal>() {
        return g.0.clone();
    }
    store_libraries::get(cx);
    let entity = cx.new(|cx| xbox_library::XboxLibrary::new(DataPaths::detect(), cx));
    cx.set_global(XboxLibraryGlobal(entity.clone()));
    entity
}

struct SoftwareGlobal(Entity<software::Software>);
impl Global for SoftwareGlobal {}

/// The user's software tools when something read them already.
pub fn software_started(cx: &App) -> Option<Entity<software::Software>> {
    cx.try_global::<SoftwareGlobal>().map(|g| g.0.clone())
}

/// The user's software tools (read on first use).
pub fn software(cx: &mut App) -> Entity<software::Software> {
    if let Some(g) = cx.try_global::<SoftwareGlobal>() {
        return g.0.clone();
    }
    let entity = cx.new(|cx| software::Software::new(DataPaths::detect(), cx));
    cx.set_global(SoftwareGlobal(entity.clone()));
    entity
}

/// The Epic service if something already created it.
pub fn try_downloads(cx: &App) -> Option<Entity<Downloads>> {
    cx.try_global::<DownloadsGlobal>().map(|g| g.0.clone())
}

struct ClientsGlobal(Entity<clients::Clients>);
impl Global for ClientsGlobal {}

/// The store clients service when something started it already.
pub fn clients_started(cx: &App) -> Option<Entity<clients::Clients>> {
    cx.try_global::<ClientsGlobal>().map(|g| g.0.clone())
}

/// The store clients service (created on first use).
pub fn clients(cx: &mut App) -> Entity<clients::Clients> {
    if let Some(g) = cx.try_global::<ClientsGlobal>() {
        return g.0.clone();
    }
    store_libraries::get(cx);
    let entity = cx.new(|cx| clients::Clients::new(DataPaths::detect(), cx));
    cx.set_global(ClientsGlobal(entity.clone()));
    entity
}

struct InstallHealthGlobal(Entity<install_health::InstallHealth>);
impl Global for InstallHealthGlobal {}

pub fn install_health_started(cx: &App) -> Option<Entity<install_health::InstallHealth>> {
    cx.try_global::<InstallHealthGlobal>().map(|g| g.0.clone())
}

/// The install health cache (created on first use).
pub fn install_health(cx: &mut App) -> Entity<install_health::InstallHealth> {
    if let Some(g) = cx.try_global::<InstallHealthGlobal>() {
        return g.0.clone();
    }
    let entity = cx.new(|_| install_health::InstallHealth::new(DataPaths::detect()));
    cx.set_global(InstallHealthGlobal(entity.clone()));
    entity
}
