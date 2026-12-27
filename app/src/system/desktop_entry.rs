use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use heronite_data::DataPaths;
use heronite_shortcuts::desktop::quote_exec_arg;

/// The app id: the entry's name, what the window and the portal are told.
const APP_ID: &str = "app.heronite.Heronite";

/// Marks an entry [`sync`] wrote: only those are rewritten or removed.
const GENERATED: &str = "X-Heronite-Generated=true";

fn file_name() -> String {
    format!("{APP_ID}.desktop")
}

fn entry_text(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Heronite\nComment=Every game you own, on Linux, in one native launcher\nExec={} %U\nIcon={APP_ID}\nTerminal=false\nNoDisplay=true\nMimeType=x-scheme-handler/heronite;x-scheme-handler/heronite-rs;\nStartupWMClass={APP_ID}\n{GENERATED}\n",
        quote_exec_arg(&exe.to_string_lossy())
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
fn apply_in(user_dir: &Path, installed: bool, exe: &Path) -> std::io::Result<Change> {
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
    let text = entry_text(exe);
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
    match apply_in(&user_dir, installed, &super::shortcuts::own_exe()) {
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
        let exe = Path::new("/home/me/My Apps/Heronite.AppImage");
        assert_eq!(apply_in(&apps, false, exe).unwrap(), Change::Written);
        let text = std::fs::read_to_string(apps.join("app.heronite.Heronite.desktop")).unwrap();
        assert!(text.contains("Exec=\"/home/me/My Apps/Heronite.AppImage\" %U\n"), "{text}");
        assert!(text.contains("MimeType=x-scheme-handler/heronite;x-scheme-handler/heronite-rs;\n"), "{text}");
        assert!(text.contains("NoDisplay=true\n") && text.contains("X-Heronite-Generated=true\n"), "{text}");
        assert_eq!(apply_in(&apps, false, exe).unwrap(), Change::None);
        assert_eq!(apply_in(&apps, false, Path::new("/opt/Heronite.AppImage")).unwrap(), Change::Written);
        assert!(std::fs::read_to_string(apps.join(file_name())).unwrap().contains("Exec=/opt/Heronite.AppImage %U\n"));
    }

    #[test]
    fn an_installed_entry_replaces_the_hidden_one() {
        let dir = tempfile::tempdir().unwrap();
        let exe = Path::new("/usr/bin/heronite-rs");
        assert_eq!(apply_in(dir.path(), true, exe).unwrap(), Change::None);
        assert!(!dir.path().join(file_name()).exists());
        assert_eq!(apply_in(dir.path(), false, exe).unwrap(), Change::Written);
        assert_eq!(apply_in(dir.path(), true, exe).unwrap(), Change::Removed);
        assert!(!dir.path().join(file_name()).exists());
    }
}
