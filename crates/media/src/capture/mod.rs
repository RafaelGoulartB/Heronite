mod accelerator;

use crate::list::list_game_folders;
use crate::matching::{pick_screenshot_folder, MIN_SCORE};
use chrono::{Datelike, NaiveDateTime, Timelike};
use heronite_i18n::n_;
use std::path::{Path, PathBuf};

pub use accelerator::{
    hyprland_bind_expression_as, hyprland_signal_command, hyprland_unbind_expression, is_bindable, parse_accelerator, to_hyprland_binding,
    to_portal_trigger, to_windows_hotkey, Accelerator, HyprlandBind, HyprlandBinding, WindowsHotkey, MOD_ALT, MOD_CTRL, MOD_SHIFT,
    MOD_SUPER, WIN_MOD_ALT, WIN_MOD_CONTROL, WIN_MOD_NOREPEAT, WIN_MOD_SHIFT, WIN_MOD_WIN,
};

#[cfg(target_os = "linux")]
mod feedback;
#[cfg(target_os = "linux")]
mod grim;
#[cfg(target_os = "linux")]
mod hotkey;
#[cfg(target_os = "linux")]
mod hyprland;
#[cfg(target_os = "linux")]
mod kde;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "linux")]
mod sway;
#[cfg(not(any(target_os = "linux", windows)))]
mod unsupported;
#[cfg(windows)]
mod win;

#[cfg(target_os = "linux")]
pub use grim::game_png;
#[cfg(target_os = "linux")]
pub use hotkey::GlobalHotkey;
#[cfg(target_os = "linux")]
pub use service::CaptureService;
#[cfg(not(any(target_os = "linux", windows)))]
pub use unsupported::{CaptureService, GlobalHotkey};
#[cfg(windows)]
pub use win::{game_png, CaptureService, GlobalHotkey};

/// Description used for the Hyprland bind and the portal shortcut.
pub const BIND_DESCRIPTION: &str = "Heronite game screenshot";

/// A monitor from `hyprctl -j monitors`, in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub focused: bool,
}

/// The monitor containing `(x, y)`, else the focused one, else the first.
pub fn monitor_under_pointer(monitors: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
    monitors
        .iter()
        .find(|m| x >= m.x && x < m.x + m.width && y >= m.y && y < m.y + m.height)
        .or_else(|| monitors.iter().find(|m| m.focused))
        .or_else(|| monitors.first())
}

/// `YYYY-MM-DD_HH-MM-SS-mmm` (local time).
fn timestamp_stem(now: NaiveDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}-{:03}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.nanosecond() / 1_000_000 % 1000
    )
}

/// `uniqueScreenshotPath`: the timestamp name in `folder`, with `-2`, `-3`...
/// before the extension while the file exists.
pub fn unique_screenshot_path(folder: &Path, now: NaiveDateTime) -> PathBuf {
    unique_capture_path(folder, now, "png")
}

/// [`unique_screenshot_path`] for a capture of another kind (`mp4`).
pub fn unique_capture_path(folder: &Path, now: NaiveDateTime, extension: &str) -> PathBuf {
    let stem = timestamp_stem(now);
    let mut candidate = folder.join(format!("{stem}.{extension}"));
    let mut suffix = 2;
    while candidate.exists() {
        candidate = folder.join(format!("{stem}-{suffix}.{extension}"));
        suffix += 1;
    }
    candidate
}

/// Where the replays of `game` go: the `replays` folder inside its
/// captures folder.
pub fn replay_folder(game: &ActiveGame, root: &Path) -> PathBuf {
    capture_folder(game, root).join(crate::list::REPLAYS_FOLDER)
}

/// Write a verified game frame with the usual capture timestamp. A separate
/// suffix and temporary file keep simultaneous manual saves independent.
pub fn save_moment(game: &ActiveGame, root: &Path, png: &[u8]) -> std::io::Result<PathBuf> {
    let root = crate::list::resolve_path(root);
    std::fs::create_dir_all(&root)?;
    let folder = capture_folder(game, &root);
    std::fs::create_dir_all(&folder)?;
    let target = unique_capture_path(&folder, chrono::Local::now().naive_local(), "moment.png");
    heronite_data::temps::write_atomic(&target, png, Some(0o600))?;
    Ok(target)
}

/// Temp file used while the PNG is written (`.<app>-capture.tmp`; hidden so
/// listing never shows it).
pub fn temporary_name(app_name: &str) -> String {
    let safe = sanitize_filename::sanitize(app_name);
    format!(".{}-capture.tmp", if safe.is_empty() { "game" } else { &safe })
}

/// A game that is currently running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveGame {
    pub app_name: String,
    pub runner: String,
    pub title: String,
    /// Other names that may name the captures folder.
    pub aliases: Vec<String>,
    pub steam_app_id: Option<String>,
    /// Orders sessions: the most recent one receives the captures.
    pub started_at: std::time::SystemTime,
}

impl ActiveGame {
    pub fn key(&self) -> String {
        format!("{}:{}", self.runner, self.app_name)
    }
}

/// `captureFolder`: the matched game folder under `root`, else
/// `<root>/<sanitized title>` (falling back to the app name, then `Game`).
pub fn capture_folder(game: &ActiveGame, root: &Path) -> PathBuf {
    let folders = list_game_folders(root);
    let mut queries = vec![game.title.clone()];
    queries.extend(game.aliases.iter().cloned());
    if let Some(m) = pick_screenshot_folder(&queries, &folders, game.steam_app_id.as_deref(), MIN_SCORE) {
        return root.join(m.folder);
    }
    let title = sanitize_filename::sanitize(&game.title);
    let title = title.trim();
    let name = if title.is_empty() { sanitize_filename::sanitize(&game.app_name).trim().to_owned() } else { title.to_owned() };
    root.join(if name.is_empty() { "Game" } else { &name })
}

/// `currentGame`: the most recently started game.
pub fn current_game<'a>(games: impl IntoIterator<Item = &'a ActiveGame>) -> Option<&'a ActiveGame> {
    games.into_iter().max_by_key(|g| g.started_at)
}

/// Settings the service needs (`screenshots.*` of `local_library/settings.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureConfig {
    pub enabled: bool,
    pub folder: PathBuf,
    pub accelerator: String,
}

impl CaptureConfig {
    pub fn from_settings(s: &heronite_data::models::ScreenshotsSettings) -> Self {
        Self {
            enabled: s.capture_enabled,
            folder: PathBuf::from(s.folder.trim()),
            accelerator: if s.capture_accelerator.trim().is_empty() {
                heronite_data::settings::DEFAULT_CAPTURE_ACCELERATOR.to_owned()
            } else {
                s.capture_accelerator.trim().to_owned()
            },
        }
    }
}

/// Why a capture did not happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Disabled,
    NoActiveGame,
    FolderNotConfigured,
    Busy,
}

#[cfg(any(target_os = "linux", windows))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    Shortcut,
    Command,
    Overlay,
}

#[cfg(any(target_os = "linux", windows))]
impl Asked {
    fn needs_the_switch(self) -> bool {
        self == Asked::Shortcut
    }

    fn shows_the_result(self) -> bool {
        self != Asked::Overlay
    }
}

/// Result of one capture attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    Saved(PathBuf),
    Skipped(SkipReason),
    Failed(String),
}

/// Which mechanism delivers the shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutBackend {
    Hyprland,
    Portal,
    #[cfg(windows)]
    Windows,
}

/// Events emitted by the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEvent {
    Saved { app_name: String, runner: String, path: PathBuf },
    Failed { error: String },
    ShortcutRegistered { accelerator: String, backend: ShortcutBackend },
    ShortcutError { error: String },
}

/// `CollectionScreenshotCaptureStatus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureStatus {
    pub registered: bool,
    pub accelerator: String,
    /// `(app_name, runner, title)` of the game receiving captures.
    pub active_game: Option<(String, String, String)>,
    pub error: Option<String>,
    /// Set while a desktop that picks the keys itself (the portal) holds the
    /// shortcut: what it says triggers it, which may not be `accelerator`,
    /// and is empty when it names no key.
    pub desktop_trigger: Option<String>,
}

/// The output (connector name, `DP-1`) a running game's window is on, when
/// the desktop can say. Blocking; called on the capture's thread.
#[derive(Clone)]
pub struct GameOutput(pub std::sync::Arc<dyn Fn(&ActiveGame) -> Option<String> + Send + Sync>);

impl std::fmt::Debug for GameOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GameOutput(..)")
    }
}

/// [`CaptureService`] construction options.
#[derive(Debug, Clone, Default)]
pub struct ServiceOptions {
    /// Reverse-DNS desktop id the portal is told for an app outside a
    /// sandbox (Heronite uses `app.heronite.Heronite`). The portal only
    /// takes it when a `.desktop` file of that name is installed, and
    /// refuses global shortcuts to an app it cannot name.
    pub portal_app_id: Option<String>,
    pub messages: CaptureMessages,
    /// Where the game's window is, so a capture on Hyprland or Sway shows
    /// the game's display; without it (or an answer), the pointer's
    /// (Hyprland) or the focused one (Sway).
    pub game_output: Option<GameOutput>,
}

/// A [`GlobalHotkey`] to register.
#[derive(Debug, Clone)]
pub struct HotkeySpec {
    /// The shortcut's id in its portal session.
    pub id: &'static str,
    /// Shown by the desktop; on Hyprland it also recognises a bind left
    /// behind by a crash.
    pub description: &'static str,
    /// Signal the Hyprland bind sends this process. Not `SIGUSR2`: that is the
    /// screenshot's.
    #[cfg(target_os = "linux")]
    pub signal: i32,
    /// Electron-style (`Super+G`).
    pub accelerator: String,
    /// The focused window (the game) does not get the keys (Hyprland).
    pub consume: bool,
    /// See [`ServiceOptions::portal_app_id`].
    pub portal_app_id: Option<String>,
}

/// Texts of the desktop notifications (`notify.screenshot.*`), in English:
/// they are translated when shown.
#[derive(Debug, Clone)]
pub struct CaptureMessages {
    pub saved_title: String,
    /// `{game}` and `{path}` are replaced.
    pub saved_body: String,
    pub failed_title: String,
    /// `{error}` is replaced.
    pub failed_body: String,
    pub shortcut_failed_title: String,
    /// `{error}` is replaced.
    pub shortcut_failed_body: String,
}

impl Default for CaptureMessages {
    fn default() -> Self {
        Self {
            saved_title: n_!("Screenshot saved").into(),
            saved_body: n_!("{game} screenshot saved to {path}").into(),
            failed_title: n_!("Screenshot failed").into(),
            failed_body: n_!("The screen could not be captured: {error}").into(),
            shortcut_failed_title: n_!("Screenshot shortcut unavailable").into(),
            shortcut_failed_body: n_!("The configured shortcut could not be activated: {error}").into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn game(title: &str) -> ActiveGame {
        ActiveGame {
            app_name: "app".into(),
            runner: "sideload".into(),
            title: title.into(),
            aliases: vec![],
            steam_app_id: None,
            started_at: UNIX_EPOCH,
        }
    }

    #[test]
    fn folder_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Death Stranding - Director's Cut")).unwrap();
        std::fs::create_dir_all(root.join("1245620")).unwrap();
        assert_eq!(capture_folder(&game("Death Stranding"), root), root.join("Death Stranding - Director's Cut"));
        let mut g = game("Something Else");
        g.steam_app_id = Some("1245620".into());
        assert_eq!(capture_folder(&g, root), root.join("1245620"));
        let mut g = game("Unmatched");
        g.aliases = vec!["Death Stranding".into()];
        assert_eq!(capture_folder(&g, root), root.join("Death Stranding - Director's Cut"));
        assert_eq!(capture_folder(&game("New: Game/Title?"), root), root.join("New GameTitle"));
        let mut g = game("???");
        g.app_name = "steam_9".into();
        assert_eq!(capture_folder(&g, root), root.join("steam_9"));
        let mut g = game("???");
        g.app_name = "".into();
        assert_eq!(capture_folder(&g, root), root.join("Game"));
    }
}
