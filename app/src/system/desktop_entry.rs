use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use heronite_data::DataPaths;
use heronite_shortcuts::desktop::{escape_value, quote_exec_arg};

use super::app_icon::PNG;

/// The app id: the entry's name, what the window and the portal are told.
const APP_ID: &str = "app.heronite.Heronite";

/// Marks an entry [`sync`] wrote: only those are rewritten or removed.
const GENERATED: &str = "X-Heronite-Generated=true";

fn file_name() -> String {
    format!("{APP_ID}.desktop")
}

// The desktop cannot look inside an AppImage's mount, which also disappears on exit.
fn launcher_icon(data_dir: &Path) -> std::io::Result<PathBuf> {
    let icon = std::path::absolute(data_dir.join("launcher-icon.png"))?;
    if std::fs::read(&icon).ok().as_deref() != Some(PNG) {
        std::fs::create_dir_all(data_dir)?;
        heronite_data::temps::write_atomic(&icon, PNG, None)?;
    }
    Ok(icon)
}

fn entry_text(exe: &Path, icon: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Heronite\nComment=Every game you own, on Linux, in one native launcher\nExec={} %U\nIcon={}\nTerminal=false\nNoDisplay=true\nMimeType=x-scheme-handler/heronite;x-scheme-handler/heronite-rs;\nStartupWMClass={APP_ID}\n{GENERATED}\n",
        quote_exec_arg(&exe.to_string_lossy()),
        escape_value(icon)
    )
}

/// What [`apply_in`] did.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    None,
    Written,
    Removed,
}

/// Makes the entry in `user_dir` (an `applications` folder) right, given whether an `installed` one exists elsewhere.
fn apply_in(user_dir: &Path, installed: bool, exe: &Path, data_dir: &Path) -> std::io::Result<Change> {
    let file = user_dir.join(file_name());
    let current = match std::fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let ours = current.as_deref().is_some_and(|t| t.lines().any(|l| l.trim() == GENERATED));
    if current.is_some() && !ours {
        return Ok(Change::None);
    }
    if installed {
        if ours {
            std::fs::remove_file(&file)?;
            return Ok(Change::Removed);
        }
        return Ok(Change::None);
    }
    // Keep the protocol handler working even if the icon cannot be saved.
    let icon = launcher_icon(data_dir).inspect_err(|e| log::warn!("saving the launcher icon: {e}")).ok();
    let text = entry_text(exe, icon.as_deref().and_then(Path::to_str).unwrap_or(APP_ID));
    if current.as_deref() == Some(text.as_str()) {
        return Ok(Change::None);
    }
    std::fs::create_dir_all(user_dir)?;
    std::fs::write(&file, text)?;
    Ok(Change::Written)
}

/// The `applications` folders of `$XDG_DATA_DIRS` (the spec's default when unset or empty).
fn system_dirs(xdg_data_dirs: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let dirs = xdg_data_dirs.filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::env::split_paths(&dirs).filter(|d| d.is_absolute()).map(|d| d.join("applications")).collect()
}

/// Keeps a hidden menu entry for this executable while no installed one exists (nothing for a copy of the data folder, nor in a Flatpak).
pub fn sync(data_paths: &DataPaths) {
    if heronite_platform::flatpak::active() {
        return;
    }
    let user_dir = match crate::env::value("HERONITE_APPLICATIONS_DIR") {
        Some(dir) => PathBuf::from(dir),
        None if data_paths.is_default() => match dirs::data_dir() {
            Some(dir) => dir.join("applications"),
            None => return,
        },
        None => return,
    };
    let name = file_name();
    let installed = system_dirs(std::env::var_os("XDG_DATA_DIRS")).iter().any(|d| *d != user_dir && d.join(&name).is_file());
    match apply_in(&user_dir, installed, &super::shortcuts::own_exe(), &data_paths.root) {
        Ok(Change::None) => {}
        Ok(Change::Written) => {
            log::info!("wrote a hidden menu entry in {} (the desktop portal names the app by it)", user_dir.display());
            handle_links(&user_dir, &name);
        }
        Ok(Change::Removed) => log::info!("removed the hidden menu entry in {}: an installed one exists", user_dir.display()),
        Err(e) => log::warn!("menu entry in {}: {e}", user_dir.display()),
    }
}

/// Makes the entry just written in `user_dir` open `heronite://` links (the browser sign-in of itch.io comes back with one), unless the
/// desktop or the user chose another. `xdg-mime` may name ours before it is the default: it also looks in the entries themselves.
fn handle_links(user_dir: &Path, name: &str) {
    const SCHEME: &str = "x-scheme-handler/heronite";
    let run = |cmd: &mut Command| cmd.stdin(Stdio::null()).stderr(Stdio::null()).output();
    let Ok(out) = run(Command::new("xdg-mime").args(["query", "default", SCHEME])) else { return };
    let current = String::from_utf8_lossy(&out.stdout);
    if !current.trim().is_empty() && current.trim() != name {
        return;
    }
    let _ = run(Command::new("xdg-mime").args(["default", name, SCHEME]));
    // Updates the desktop's cache of types; not every system has the tool.
    let _ = run(Command::new("update-desktop-database").arg(user_dir));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_entry_is_written_where_none_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        let data = dir.path().join("My Data");
        let exe = Path::new("/home/me/My Apps/Heronite.AppImage");
        assert_eq!(apply_in(&apps, false, exe, &data).unwrap(), Change::Written);
        let text = std::fs::read_to_string(apps.join("app.heronite.Heronite.desktop")).unwrap();
        assert!(text.contains("Exec=\"/home/me/My Apps/Heronite.AppImage\" %U\n"), "{text}");
        let icon = data.join("launcher-icon.png");
        assert!(text.contains(&format!("Icon={}\n", icon.display())), "{text}");
        assert_eq!(std::fs::read(&icon).unwrap(), PNG);
        assert!(text.contains("MimeType=x-scheme-handler/heronite;x-scheme-handler/heronite-rs;\n"), "{text}");
        assert!(text.contains("NoDisplay=true\n") && text.contains("X-Heronite-Generated=true\n"), "{text}");
        std::fs::remove_file(&icon).unwrap();
        assert_eq!(apply_in(&apps, false, exe, &data).unwrap(), Change::None);
        assert_eq!(std::fs::read(&icon).unwrap(), PNG);
        assert_eq!(apply_in(&apps, false, Path::new("/opt/Heronite.AppImage"), &data).unwrap(), Change::Written);
        assert!(std::fs::read_to_string(apps.join(file_name())).unwrap().contains("Exec=/opt/Heronite.AppImage %U\n"));
    }

    #[test]
    fn an_unwritable_icon_keeps_the_handler_and_is_retried() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        let data = dir.path().join("data");
        let exe = Path::new("/opt/Heronite.AppImage");
        std::fs::write(&data, "blocked").unwrap();
        assert_eq!(apply_in(&apps, false, exe, &data).unwrap(), Change::Written);
        assert_eq!(std::fs::read_to_string(apps.join(file_name())).unwrap(), entry_text(exe, APP_ID));
        std::fs::remove_file(&data).unwrap();
        assert_eq!(apply_in(&apps, false, exe, &data).unwrap(), Change::Written);
        assert!(std::fs::read_to_string(apps.join(file_name())).unwrap().contains("data/launcher-icon.png\n"));
    }

    #[test]
    fn an_installed_entry_replaces_the_hidden_one() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let exe = Path::new("/usr/bin/heronite-rs");
        assert_eq!(apply_in(dir.path(), true, exe, &data).unwrap(), Change::None);
        assert!(!dir.path().join(file_name()).exists());
        assert!(!data.exists());
        assert_eq!(apply_in(dir.path(), false, exe, &data).unwrap(), Change::Written);
        assert_eq!(apply_in(dir.path(), true, exe, &data).unwrap(), Change::Removed);
        assert!(!dir.path().join(file_name()).exists());
    }

    #[test]
    fn a_custom_entry_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let file = dir.path().join(file_name());
        std::fs::write(&file, "Icon=custom\n").unwrap();
        assert_eq!(apply_in(dir.path(), false, Path::new("/opt/Heronite.AppImage"), &data).unwrap(), Change::None);
        assert_eq!(std::fs::read_to_string(file).unwrap(), "Icon=custom\n");
        assert!(!data.exists());
    }
}
