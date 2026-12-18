pub mod desktop;
pub mod ico;
#[cfg(windows)]
pub mod lnk;
pub mod menu;
pub mod pe_icon;
pub mod steam;
pub mod steam_client;
pub mod steam_running;
pub mod sweep;
pub mod vdf;

pub use sweep::sweep_stale_temps_at_startup;

/// Identity of a game for shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameId {
    pub runner: String,
    pub app_name: String,
    pub title: String,
}

/// Command line pieces of a launch request for this app.
pub fn launch_url(scheme: &str, runner: &str, app_name: &str) -> String {
    format!("{scheme}://launch?appName={app_name}&runner={runner}")
}
