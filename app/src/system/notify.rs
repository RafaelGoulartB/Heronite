/// Shows one notification: through the portal inside a Flatpak.
fn show(title: &str, body: &str) -> Result<(), String> {
    if heronite_platform::flatpak::active() {
        return heronite_platform::flatpak::notify(title, body);
    }
    let mut notification = notify_rust::Notification::new();
    notification.appname("Heronite").summary(title).body(body);
    // The app's icon and launcher entry (what the packages install), else the notification daemon shows a generic icon.
    #[cfg(all(unix, not(target_os = "macos")))]
    notification.icon(APP_ID).hint(notify_rust::Hint::DesktopEntry(APP_ID.into()));
    // Windows shows an id it does not know as nothing at all: without the registration, PowerShell's (notify-rust's default).
    #[cfg(windows)]
    if windows::registered() {
        notification.app_id(APP_ID);
    }
    notification.show().map(|_| ()).map_err(|e| e.to_string())
}

/// The name of the app's icon and `.desktop` entry on Linux, and of its notifications on Windows.
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
const APP_ID: &str = "app.heronite.Heronite";

/// Gives Windows' notifications the app's name and icon (Windows; nothing elsewhere, nor for a copy of the data folder or a portable copy): without it they show as "Windows PowerShell".
pub fn register(data_paths: &heronite_data::DataPaths) {
    #[cfg(windows)]
    if data_paths.is_default() && heronite_platform::dirs::portable_root().is_none() {
        if let Err(e) = windows::register(&data_paths.root) {
            log::warn!("registering the notifications' name and icon: {e}");
        }
    }
    #[cfg(not(windows))]
    let _ = data_paths;
}

/// An unpackaged app's notification identity: `HKEY_CURRENT_USER\Software\Classes\AppUserModelId\<id>` with its name and a picture file (no shortcut needed). The process's own id stays as it is, so the taskbar groups and pins as before.
#[cfg(windows)]
mod windows {
    use std::path::Path;

    use heronite_platform::registry::{set_string, string, Hive};

    use super::APP_ID;

    fn key() -> String {
        format!(r"Software\Classes\AppUserModelId\{APP_ID}")
    }

    /// Whether this app's id is registered (by this copy, or an installed one).
    pub(super) fn registered() -> bool {
        string(Hive::CurrentUser, &key(), "DisplayName").is_some_and(|n| !n.is_empty())
    }

    /// Writes the icon next to the data and the id's values, only what differs.
    pub(super) fn register(data_root: &Path) -> std::io::Result<()> {
        let icon = data_root.join("notification-icon.png");
        if std::fs::read(&icon).ok().as_deref() != Some(crate::system::app_icon::PNG) {
            std::fs::create_dir_all(data_root)?;
            std::fs::write(&icon, crate::system::app_icon::PNG)?;
        }
        let key = key();
        for (name, value) in [("DisplayName", "Heronite".to_string()), ("IconUri", icon.display().to_string())] {
            if string(Hive::CurrentUser, &key, name).as_deref() != Some(value.as_str()) {
                set_string(Hive::CurrentUser, &key, name, &value)?;
            }
        }
        Ok(())
    }
}

/// Shows a notification; never blocks the caller and never fails loudly.
pub fn send(title: impl Into<String>, body: impl Into<String>) {
    let (title, body) = (title.into(), body.into());
    log::info!("[notify] {title}: {body}");
    if crate::env::flag("HERONITE_DEBUG_NO_NOTIFY") {
        return;
    }
    let spawned = std::thread::Builder::new().name("notify".into()).spawn(move || {
        if let Err(e) = show(&title, &body) {
            log::warn!("desktop notification failed: {e}");
        }
    });
    if let Err(e) = spawned {
        log::warn!("could not start the notification thread: {e}");
    }
}

/// Like [`send`], but waits (at most `wait`) for the notification to be handed to the desktop: for a process that exits right after.
pub fn send_and_wait(title: impl Into<String>, body: impl Into<String>, wait: std::time::Duration) {
    let (title, body) = (title.into(), body.into());
    log::info!("[notify] {title}: {body}");
    if crate::env::flag("HERONITE_DEBUG_NO_NOTIFY") {
        return;
    }
    let (done, finished) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("notify".into()).spawn(move || {
        if let Err(e) = show(&title, &body) {
            log::warn!("desktop notification failed: {e}");
        }
        let _ = done.send(());
    });
    if spawned.is_ok() {
        let _ = finished.recv_timeout(wait);
    }
}
