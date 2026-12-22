//! What the sandbox of an installed Flatpak app may reach.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The permissions of an installed app, with the user's own changes to them (`flatpak override`,
/// Flatseal) applied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions {
    app: String,
    /// Folders, as Flatpak writes them (`xdg-music:ro`, `~/games`, `!home`).
    filesystems: Vec<String>,
    /// Names on the session bus the app may talk to or own.
    session_bus: Vec<String>,
}

/// Asks Flatpak for the permissions of `app`; `None` when it cannot say. Blocking.
pub fn permissions(app: &str) -> Option<Permissions> {
    let mut cmd = Command::new("flatpak");
    cmd.args(["info", "--show-permissions", app]).stdin(Stdio::null()).stderr(Stdio::null());
    let out = crate::flatpak::host(cmd).output().ok().filter(|o| o.status.success())?;
    Some(Permissions::parse(app, &String::from_utf8_lossy(&out.stdout)))
}

/// Folders a sandbox has its own of, whatever part of the system it is given.
const SANDBOX_OWN: [&str; 14] =
    ["/app", "/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/proc", "/root", "/run", "/sbin", "/tmp", "/usr"];

impl Permissions {
    /// From the text of `flatpak info --show-permissions`.
    pub fn parse(app: &str, text: &str) -> Self {
        let mut out = Self { app: app.to_string(), ..Self::default() };
        let mut section = "";
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name;
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            match (section, key) {
                ("Context", "filesystems") => {
                    out.filesystems = value.split(';').filter(|f| !f.is_empty()).map(str::to_string).collect();
                }
                ("Session Bus Policy", name) if matches!(value, "talk" | "own") => out.session_bus.push(name.to_string()),
                _ => {}
            }
        }
        out
    }

    /// Whether the app may talk to `name` on the session bus.
    pub fn talks_to(&self, name: &str) -> bool {
        self.session_bus.iter().any(|n| n == name || n.strip_suffix('*').is_some_and(|prefix| name.starts_with(prefix)))
    }

    /// Whether the app sees `path` of the user whose home is `home`, at that same path.
    pub fn sees(&self, path: &Path, home: &Path) -> bool {
        if path.starts_with(home.join(".var/app").join(&self.app)) {
            return true;
        }
        // The most specific folder decides: `home` with `!~/private` hides only that one.
        let given = self.filesystems.iter().filter_map(|entry| folder_of(entry, home)).filter(|(folder, _)| path.starts_with(folder));
        match given.max_by_key(|(folder, _)| folder.components().count()) {
            Some((folder, true)) if folder == Path::new("/") => {
                path.starts_with(home) || path.starts_with("/run/media") || !SANDBOX_OWN.iter().any(|own| path.starts_with(own))
            }
            Some((_, shared)) => shared,
            None => false,
        }
    }
}

/// The folder an entry of `filesystems` is about, and whether it is shared (`!` takes it away).
/// `None` for one that has no place in the user's files (`host-etc`, `xdg-run/…`).
fn folder_of(entry: &str, home: &Path) -> Option<(PathBuf, bool)> {
    let (entry, shared) = match entry.strip_prefix('!') {
        Some(rest) => (rest, false),
        None => (entry, true),
    };
    let name = [":ro", ":rw", ":create", ":reset"].iter().find_map(|mode| entry.strip_suffix(mode)).unwrap_or(entry);
    if name.starts_with('/') {
        return Some((PathBuf::from(name), shared));
    }
    let (first, rest) = name.split_once('/').unwrap_or((name, ""));
    let user_folder = |known: Option<PathBuf>, usual: &str| known.unwrap_or_else(|| home.join(usual));
    let base = match first {
        "host" => PathBuf::from("/"),
        "home" | "~" => home.to_path_buf(),
        "xdg-config" => home.join(".config"),
        "xdg-data" => home.join(".local/share"),
        "xdg-cache" => home.join(".cache"),
        "xdg-desktop" => user_folder(::dirs::desktop_dir(), "Desktop"),
        "xdg-documents" => user_folder(::dirs::document_dir(), "Documents"),
        "xdg-download" => user_folder(::dirs::download_dir(), "Downloads"),
        "xdg-music" => user_folder(::dirs::audio_dir(), "Music"),
        "xdg-pictures" => user_folder(::dirs::picture_dir(), "Pictures"),
        "xdg-videos" => user_folder(::dirs::video_dir(), "Videos"),
        _ => return None,
    };
    Some((if rest.is_empty() { base } else { base.join(rest) }, shared))
}

// The paths are Linux's.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const STEAM: &str = "com.valvesoftware.Steam";

    fn with(filesystems: &str) -> Permissions {
        Permissions::parse(STEAM, &format!("[Context]\nshared=network;\nfilesystems={filesystems}\n"))
    }

    fn sees(p: &Permissions, path: &str) -> bool {
        p.sees(Path::new(path), Path::new("/home/u"))
    }

    #[test]
    fn a_path_is_seen_in_the_folders_the_app_is_given() {
        let default = with("xdg-config/MangoHud:ro;xdg-run/app/com.discordapp.Discord:create;/run/udev:ro;/run/media;/mnt;/media;");
        for path in
            ["/mnt/games/a.sh", "/run/media/u/disk/a.sh", "/home/u/.config/MangoHud/x", "/home/u/.var/app/com.valvesoftware.Steam/a.sh"]
        {
            assert!(sees(&default, path), "{path}");
        }
        for path in ["/home/u/a.sh", "/home/u/.config/other", "/mnt2/a.sh", "/opt/a.sh", "/home/u/.var/app/com.other/a.sh"] {
            assert!(!sees(&default, path), "{path}");
        }
        let home = with("/mnt;home;!~/private;~/private/scripts:ro;");
        assert!(sees(&home, "/home/u/a.sh") && sees(&home, "/home/u/private/scripts/a.sh"));
        assert!(!sees(&home, "/home/u/private/a.sh"));
        let host = with("host;");
        assert!(sees(&host, "/home/u/a.sh") && sees(&host, "/opt/a.sh") && sees(&host, "/run/media/u/a.sh"));
        assert!(!sees(&host, "/usr/bin/a") && !sees(&host, "/tmp/a.sh"));
    }

    #[test]
    fn the_session_bus_names_are_read() {
        let text = "[Context]\nshared=ipc;\n\n[Session Bus Policy]\ncom.steampowered.*=own\norg.freedesktop.Notifications=talk\norg.x=see\n\n[System Bus Policy]\norg.freedesktop.Flatpak=talk\n";
        let p = Permissions::parse(STEAM, text);
        assert!(p.talks_to("org.freedesktop.Notifications") && p.talks_to("com.steampowered.PressureVessel"));
        assert!(!p.talks_to("org.freedesktop.Flatpak") && !p.talks_to("org.x"));
        assert!(Permissions::parse(STEAM, "[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n").talks_to("org.freedesktop.Flatpak"));
    }
}
