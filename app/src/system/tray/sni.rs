//! The tray icon on Linux: a StatusNotifierItem over D-Bus, via `ksni`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use heronite_data::DataPaths;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem, SubMenu};

use heronite_i18n::tr;

use super::common::{click_cmd, icon_images, menu_rows, show_hide, Row};
use super::TrayCmd;
use crate::system::settings::TrayGames;

/// `_` starts a mnemonic in `ksni` labels; `__` is a literal underscore.
fn escape_label(s: &str) -> String {
    s.replace('_', "__")
}

/// ARGB32 (network byte order) pixmaps of the tray icon at 32 and 64 px.
pub fn icon_pixmaps(dark: bool) -> Vec<ksni::Icon> {
    icon_images(dark, &[32, 64])
        .into_iter()
        .map(|scaled| {
            let size = scaled.width();
            let mut data = Vec::with_capacity((size * size * 4) as usize);
            for p in scaled.pixels() {
                data.extend_from_slice(&[p[3], p[0], p[1], p[2]]);
            }
            ksni::Icon { width: size as i32, height: size as i32, data }
        })
        .collect()
}

pub struct HeroniteTray {
    data_paths: DataPaths,
    dark: bool,
    exit_to_tray: bool,
    max_recent: usize,
    window_open: Arc<AtomicBool>,
    /// The StatusNotifierWatcher (the bar's tray) took the icon.
    host_online: Arc<AtomicBool>,
    tx: UnboundedSender<TrayCmd>,
}

impl HeroniteTray {
    fn send(&self, cmd: TrayCmd) {
        let _ = self.tx.unbounded_send(cmd);
    }
}

impl ksni::Tray for HeroniteTray {
    fn watcher_online(&self) {
        log::info!("tray icon: the StatusNotifierWatcher is up");
        self.host_online.store(true, Ordering::Relaxed);
    }

    /// Keeps the service: the icon comes back when the watcher does.
    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        log::info!("tray icon: no StatusNotifierWatcher ({reason:?})");
        self.host_online.store(false, Ordering::Relaxed);
        true
    }

    fn id(&self) -> String {
        "app.heronite.Heronite".into()
    }

    fn title(&self) -> String {
        "Heronite".into()
    }

    fn icon_name(&self) -> String {
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        icon_pixmaps(self.dark)
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(click_cmd(self.exit_to_tray));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let open = self.window_open.load(Ordering::Relaxed);
        let game = |app_name: String, title: &str| -> MenuItem<Self> {
            StandardItem {
                label: escape_label(title),
                activate: Box::new(move |t: &mut Self| t.send(TrayCmd::Launch(app_name.clone()))),
                ..Default::default()
            }
            .into()
        };
        menu_rows(&TrayGames::load(&self.data_paths, self.max_recent), open)
            .into_iter()
            .map(|row| match row {
                Row::Recent { app_name, title } => game(app_name, &title),
                Row::Favourites { games } => SubMenu {
                    label: tr!("Favourites").into(),
                    submenu: games.into_iter().map(|(app_name, title)| game(app_name, &title)).collect(),
                    ..Default::default()
                }
                .into(),
                Row::Separator => MenuItem::Separator,
                Row::ShowHide { window_open } => {
                    let (label, cmd) = show_hide(window_open, self.exit_to_tray);
                    StandardItem { label: label.into(), activate: Box::new(move |t: &mut Self| t.send(cmd.clone())), ..Default::default() }
                        .into()
                }
                Row::Quit => StandardItem {
                    // No icon: bars look `application-exit` up in their own
                    // icon theme, and one without it (Adwaita has only the
                    // symbolic one) draws a missing-file picture instead.
                    label: tr!("Quit").into(),
                    activate: Box::new(|t: &mut Self| t.send(TrayCmd::Quit)),
                    ..Default::default()
                }
                .into(),
            })
            .collect()
    }
}

/// Running tray. Dropping it does not remove the icon: call [`shutdown`](Self::shutdown).
pub struct TrayHandle {
    handle: Handle<HeroniteTray>,
    window_open: Arc<AtomicBool>,
    host_online: Arc<AtomicBool>,
}

impl TrayHandle {
    /// The window was opened or closed: the Show/Hide row changes.
    pub fn set_window_open(&self, open: bool) {
        self.window_open.store(open, Ordering::Relaxed);
        self.refresh();
    }

    /// Re-reads the menu (recent games changed). Off the UI thread: the
    /// handle's calls wait for the tray service.
    pub fn refresh(&self) {
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            handle.update(|_| {});
        });
    }

    /// The bar's tray shows the icon (false while [`spawn`]'s
    /// `wait_for_host` waits for one).
    pub fn host_online(&self) -> bool {
        self.host_online.load(Ordering::Relaxed)
    }

    pub fn shutdown(&self) {
        let handle = self.handle.clone();
        // Waiting would block the UI thread while the service winds down.
        std::thread::spawn(move || handle.shutdown().wait());
    }
}

/// Starts the tray. `None` when there is no StatusNotifier host (no bar with
/// tray support) or D-Bus is unavailable: the caller then behaves as if the
/// tray did not exist, so the app can never end up with no window and no icon.
///
/// `wait_for_host`: a start with the session may come before the bar's tray
/// (the StatusNotifierWatcher). The tray then starts without one, and the
/// icon appears once it does; [`TrayHandle::host_online`] says when. The
/// caller gives up on it after a while.
pub fn spawn(
    data_paths: DataPaths,
    dark: bool,
    exit_to_tray: bool,
    max_recent: usize,
    window_open: bool,
    wait_for_host: bool,
    tx: UnboundedSender<TrayCmd>,
) -> Option<TrayHandle> {
    let window_open = Arc::new(AtomicBool::new(window_open));
    let host_online = Arc::new(AtomicBool::new(true));
    let tray =
        HeroniteTray { data_paths, dark, exit_to_tray, max_recent, window_open: window_open.clone(), host_online: host_online.clone(), tx };
    // A Flatpak may not own the `StatusNotifierItem-<pid>-<n>` name.
    let spawned = tray.disable_dbus_name(heronite_platform::flatpak::active()).assume_sni_available(wait_for_host).spawn();
    match spawned {
        Ok(handle) => Some(TrayHandle { handle, window_open, host_online }),
        Err(e) => {
            log::warn!("no tray icon: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_escape_mnemonics() {
        assert_eq!(escape_label("Half_Life"), "Half__Life");
        assert_eq!(escape_label("Plain"), "Plain");
    }

    #[test]
    fn pixmaps_are_argb32() {
        for dark in [true, false] {
            let icons = icon_pixmaps(dark);
            assert_eq!(icons.len(), 2);
            for i in &icons {
                assert_eq!(i.data.len(), (i.width * i.height * 4) as usize);
            }
            // Something is drawn (not fully transparent).
            assert!(icons[1].data.chunks(4).any(|p| p[0] > 0));
        }
    }
}
