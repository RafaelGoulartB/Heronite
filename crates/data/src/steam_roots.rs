use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Flatpak id of the Steam client (Fedora, Bazzite and other immutable setups).
pub const FLATPAK_STEAM_ID: &str = "com.valvesoftware.Steam";

/// How a Steam client is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamKind {
    /// Steam's own install on Linux (the distribution's package, Valve's `.deb`).
    Native,
    Flatpak,
    Snap,
    Windows,
}

fn unsandboxed() -> SteamKind {
    if cfg!(windows) {
        SteamKind::Windows
    } else {
        SteamKind::Native
    }
}

/// The home of Steam's Flatpak, the one folder in the user's home its sandbox always has.
pub fn flatpak_steam_home(home: &Path) -> PathBuf {
    home.join(".var/app").join(FLATPAK_STEAM_ID)
}

fn snap_home(home: &Path) -> PathBuf {
    home.join("snap/steam/common")
}

/// Steam's folder inside the Flatpak sandbox data.
pub fn flatpak_steam_root(home: &Path) -> PathBuf {
    flatpak_steam_home(home).join(".local/share/Steam")
}

/// Steam's folder under the Flatpak's `$XDG_DATA_HOME` (where ProtonUp-Qt and
/// similar tools place `compatibilitytools.d`, and where some builds store data).
pub fn flatpak_steam_data_root(home: &Path) -> PathBuf {
    flatpak_steam_home(home).join("data/Steam")
}

/// Steam's folder for the Snap (Ubuntu's App Center installs this one):
/// the Snap's home is `~/snap/steam/common`.
pub fn snap_steam_root(home: &Path) -> PathBuf {
    snap_home(home).join(".local/share/Steam")
}

fn dedup(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths.into_iter().filter(|p| seen.insert(p.clone())).collect()
}

/// Every folder a Linux Steam can be in, the usual place first: the native
/// ones (Steam's own links, the data folder, Debian's), then the Flatpak's
/// and the Snap's. `xdg_data_home` is the user's `$XDG_DATA_HOME` when it is
/// set (`None` or empty: not set). Existence is not checked.
pub fn linux_candidates(home: &Path, xdg_data_home: Option<&Path>) -> Vec<PathBuf> {
    let xdg = xdg_data_home.filter(|p| !p.as_os_str().is_empty()).map(|p| p.join("Steam"));
    let mut roots = vec![home.join(".steam/steam"), home.join(".local/share/Steam")];
    roots.extend(xdg);
    roots.extend([
        home.join(".steam/root"),
        home.join(".steam/debian-installation"),
        flatpak_steam_root(home),
        flatpak_steam_data_root(home),
        snap_steam_root(home),
        snap_home(home).join(".steam/steam"),
    ]);
    dedup(roots)
}

fn windows_spelling(path: &Path) -> String {
    let text = path.to_string_lossy().trim().replace('/', "\\");
    let trimmed = text.trim_end_matches('\\');
    if trimmed.ends_with(':') {
        format!("{trimmed}\\")
    } else {
        trimmed.to_string()
    }
}

/// The folders of the `steam.exe` processes that run now.
pub fn windows_running_steam_roots() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use heronite_platform::process::{exe_path, snapshot};
        let mut seen = HashSet::new();
        snapshot()
            .into_iter()
            .filter(|p| p.name.eq_ignore_ascii_case("steam.exe"))
            .filter_map(|p| exe_path(p.pid))
            .filter_map(|exe| exe.parent().map(windows_spelling))
            .filter(|dir| !dir.is_empty() && seen.insert(dir.to_lowercase()))
            .map(PathBuf::from)
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// The ordered Windows candidates: what Steam wrote into the registry
/// (`registry_roots`), where it runs from (`running_roots`), then the usual
/// folders under `%ProgramFiles(x86)%` and `%ProgramFiles%`, and `C:\Steam`.
pub fn windows_candidates_from(
    registry_roots: Vec<PathBuf>,
    running_roots: &[PathBuf],
    program_files_x86: Option<PathBuf>,
    program_files: Option<PathBuf>,
) -> Vec<PathBuf> {
    let x86 = program_files_x86.unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    let mut seen = HashSet::new();
    registry_roots
        .into_iter()
        .chain(running_roots.iter().cloned())
        .chain([x86.join("Steam")])
        .chain(program_files.map(|p| p.join("Steam")))
        .chain([PathBuf::from(r"C:\Steam")])
        .map(|p| windows_spelling(&p))
        .filter(|p| !p.is_empty() && seen.insert(p.to_lowercase()))
        .map(PathBuf::from)
        .collect()
}

/// Where the Steam client is on Windows, the surest answer first: the
/// registry (the user's `SteamPath` and `SteamExe`, then the installer's
/// `InstallPath`), the running client, then the usual folders.
pub fn windows_roots() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use heronite_platform::registry::{string, Hive};
        const USER_KEY: &str = r"Software\Valve\Steam";
        let value = |hive: Hive, key: &str, name: &str| string(hive, key, name).filter(|v| !v.trim().is_empty()).map(PathBuf::from);
        let registry: Vec<PathBuf> = [
            value(Hive::CurrentUser, USER_KEY, "SteamPath"),
            // `SteamExe` names the program: its folder is the install.
            value(Hive::CurrentUser, USER_KEY, "SteamExe").and_then(|exe| exe.parent().map(Path::to_path_buf)),
            value(Hive::LocalMachine, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
            value(Hive::LocalMachine, r"SOFTWARE\Valve\Steam", "InstallPath"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let folder = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        windows_candidates_from(registry, &windows_running_steam_roots(), folder("ProgramFiles(x86)"), folder("ProgramFiles"))
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(not(windows))]
fn xdg_data_home(home: &Path) -> Option<PathBuf> {
    if heronite_platform::dirs::home().as_deref() != Some(home) {
        return None;
    }
    if heronite_platform::flatpak::active() {
        return heronite_platform::flatpak::host_xdg("XDG_DATA_HOME", ".local/share");
    }
    std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Where Steam installs itself on this system, the usual place first: on
/// Linux [`linux_candidates`], on Windows [`windows_roots`].
pub fn platform_roots(home: &Path) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let _ = home;
        windows_roots()
    }
    #[cfg(not(windows))]
    {
        linux_candidates(home, xdg_data_home(home).as_deref())
    }
}

/// Whether `path` is a Steam install and not a leftover or empty folder:
/// it has Steam's `config` folder or its launcher (`steam.sh`; `steam.exe`
/// on Windows).
pub fn is_valid_install_dir(path: &Path) -> bool {
    let launcher = if cfg!(windows) { "steam.exe" } else { "steam.sh" };
    path.join("config").is_dir() || path.join(launcher).is_file()
}

/// Whether `path` is `<home>/.steam/steam`, the value the `defaultSteamPath`
/// setting starts with on every system (written with `/` or `\`). It tells
/// a setting nobody chose from a folder the user picked; on Windows it names
/// no folder Steam uses.
pub fn is_linux_factory_default(path: &Path, home: &Path) -> bool {
    let spelled = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_string();
    spelled(path) == format!("{}/.steam/steam", spelled(home))
}

/// The kind of Steam whose processes are in `cgroup` (the text of
/// `/proc/<pid>/cgroup`): Flatpak puts an app in the systemd scope
/// `app-flatpak-<id>-<n>.scope`, snapd in `snap.steam.<app>-<id>.scope`.
pub fn kind_of_cgroup(cgroup: &str) -> SteamKind {
    if cgroup.contains(&format!("app-flatpak-{FLATPAK_STEAM_ID}-")) {
        SteamKind::Flatpak
    } else if cgroup.contains("snap.steam.") {
        SteamKind::Snap
    } else {
        unsandboxed()
    }
}

/// What kind of Steam install `root` is. Symlinks are resolved first, so a
/// `~/.steam/steam` link into the Flatpak's or the Snap's data counts as
/// what it points at.
pub fn kind_of_root(root: &Path) -> SteamKind {
    #[cfg(windows)]
    {
        let _ = root;
        SteamKind::Windows
    }
    #[cfg(not(windows))]
    {
        let raw = root.to_string_lossy();
        let resolved = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let canon = resolved.to_string_lossy();
        let flatpak_seg = format!("/.var/app/{FLATPAK_STEAM_ID}/");
        if raw.contains(&flatpak_seg) || canon.contains(&flatpak_seg) {
            SteamKind::Flatpak
        } else if raw.starts_with("/snap/") || raw.contains("/snap/steam/") || canon.starts_with("/snap/") || canon.contains("/snap/steam/")
        {
            SteamKind::Snap
        } else {
            SteamKind::Native
        }
    }
}

pub fn translate_sandbox_paths(path: &Path, kind: SteamKind, home: &Path) -> Vec<PathBuf> {
    let same = || vec![path.to_path_buf()];
    let base = match kind {
        SteamKind::Flatpak => flatpak_steam_home(home),
        SteamKind::Snap => snap_home(home),
        SteamKind::Native | SteamKind::Windows => return same(),
    };
    if home.as_os_str().is_empty() || path.starts_with(&base) {
        return same();
    }
    let Ok(rel) = path.strip_prefix(home) else { return same() };
    if kind == SteamKind::Snap {
        return vec![base.join(rel), path.to_path_buf()];
    }
    // Inside the Flatpak, `~/.steam/steam` and `~/.steam/root` are absolute
    // symlinks to `/home/<user>/.local/share/Steam`, which on the host point
    // to a native Steam install. Map them straight to the Flatpak's own data.
    let rel: std::borrow::Cow<'_, Path> = [".steam/steam", ".steam/root"]
        .into_iter()
        .find_map(|link| rel.strip_prefix(link).ok())
        .map(|rest| {
            let mut p = PathBuf::from(".local/share/Steam");
            if !rest.as_os_str().is_empty() {
                p.push(rest);
            }
            std::borrow::Cow::Owned(p)
        })
        .unwrap_or(std::borrow::Cow::Borrowed(rel));
    // The Flatpak's XDG folder comes first for the cache and the settings,
    // which Flatpak always redirects; Steam's data stays under the home it
    // sees unless the build moved it.
    let xdg = [(".local/share", "data", false), (".cache", "cache", true), (".config", "config", true)];
    for (prefix, folder, xdg_first) in xdg {
        if let Ok(rest) = rel.strip_prefix(prefix) {
            if rest.as_os_str().is_empty() {
                break;
            }
            let (as_seen, redirected) = (base.join(rel.as_ref()), base.join(folder).join(rest));
            return if xdg_first { vec![redirected, as_seen] } else { vec![as_seen, redirected] };
        }
    }
    vec![base.join(rel.as_ref())]
}

/// Where the library `path` listed by the Steam install at `install` is on
/// this system. A Flatpak's or a Snap's Steam names a library in its own home
/// as if it were the user's (`/home/u/SteamLibrary`). The one inside the
/// sandbox comes first when it holds a library: a folder with the same name in
/// the user's home may be another Steam's.
pub fn library_on_host(path: &Path, install: &Path, home: &Path) -> PathBuf {
    translate_sandbox_paths(path, kind_of_root(install), home)
        .into_iter()
        .find(|p| p.join("steamapps").is_dir())
        .unwrap_or_else(|| path.to_path_buf())
}

/// Where Chromium's `DevToolsActivePort` of a Steam client can be: in the
/// `config/htmlcache` of each of `installs`, then in the cache and sandbox
/// folders of a Linux Steam under `home`. For when the client's processes
/// cannot be asked (Heronite in a Flatpak sees no host `/proc`).
pub fn htmlcache_port_files(installs: &[PathBuf], home: &Path) -> Vec<PathBuf> {
    const FILE: &str = "DevToolsActivePort";
    let in_install = |root: &Path| root.join("config/htmlcache").join(FILE);
    let in_cache = |cache: PathBuf| cache.join("Steam/htmlcache").join(FILE);
    let mut files: Vec<PathBuf> = installs.iter().map(|root| in_install(root)).collect();
    if !home.as_os_str().is_empty() {
        files.extend([
            in_cache(home.join(".cache")),
            in_install(&flatpak_steam_root(home)),
            in_install(&flatpak_steam_data_root(home)),
            in_cache(flatpak_steam_home(home).join("cache")),
            in_install(&snap_steam_root(home)),
            in_cache(snap_home(home).join(".cache")),
        ]);
    }
    dedup(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn linux_candidates_cover_every_layout_in_order() {
        let expected = paths(&[
            "/h/.steam/steam",
            "/h/.local/share/Steam",
            "/h/.steam/root",
            "/h/.steam/debian-installation",
            "/h/.var/app/com.valvesoftware.Steam/.local/share/Steam",
            "/h/.var/app/com.valvesoftware.Steam/data/Steam",
            "/h/snap/steam/common/.local/share/Steam",
            "/h/snap/steam/common/.steam/steam",
        ]);
        assert_eq!(linux_candidates(Path::new("/h"), None), expected);
        assert_eq!(linux_candidates(Path::new("/h"), Some(Path::new(""))), expected, "an empty variable is not set");
        assert_eq!(linux_candidates(Path::new("/h"), Some(Path::new("/h/.local/share"))), expected);
    }

    #[test]
    fn an_install_has_steams_config_or_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(!is_valid_install_dir(root), "an empty folder is a leftover");
        assert!(!is_valid_install_dir(&root.join("missing")));
        std::fs::create_dir_all(root.join("with-config/config")).unwrap();
        assert!(is_valid_install_dir(&root.join("with-config")));
        let launcher = if cfg!(windows) { "steam.exe" } else { "steam.sh" };
        std::fs::create_dir_all(root.join("with-launcher")).unwrap();
        std::fs::write(root.join("with-launcher").join(launcher), "").unwrap();
        assert!(is_valid_install_dir(&root.join("with-launcher")));
        std::fs::create_dir_all(root.join("library/steamapps")).unwrap();
        assert!(!is_valid_install_dir(&root.join("library")));
        std::fs::create_dir_all(root.join("odd")).unwrap();
        std::fs::write(root.join("odd/config"), "").unwrap();
        assert!(!is_valid_install_dir(&root.join("odd")));
    }

    #[test]
    fn the_factory_default_is_told_whatever_the_separators() {
        assert!(is_linux_factory_default(Path::new("/home/u/.steam/steam"), Path::new("/home/u")));
        assert!(is_linux_factory_default(Path::new("/home/u/.steam/steam/"), Path::new("/home/u/")));
        assert!(is_linux_factory_default(Path::new(r"C:\Users\u/.steam/steam"), Path::new(r"C:\Users\u")));
        assert!(is_linux_factory_default(Path::new(r"C:\Users\u\.steam\steam"), Path::new(r"C:\Users\u")));
        assert!(!is_linux_factory_default(Path::new("/home/u/.local/share/Steam"), Path::new("/home/u")));
        assert!(!is_linux_factory_default(Path::new("/home/other/.steam/steam"), Path::new("/home/u")));
        assert!(!is_linux_factory_default(Path::new("/home/u/.steam/steam/steamapps"), Path::new("/home/u")));
        assert!(!is_linux_factory_default(Path::new(""), Path::new("/home/u")));
    }

    #[test]
    fn a_flatpak_steam_names_paths_under_the_home_it_sees() {
        let home = Path::new("/home/u");
        let base = "/home/u/.var/app/com.valvesoftware.Steam";
        let host = |p: &str| translate_sandbox_paths(Path::new(p), SteamKind::Flatpak, home);
        assert_eq!(host("/home/u/.local/share/Steam"), paths(&[&format!("{base}/.local/share/Steam"), &format!("{base}/data/Steam")]));
        assert_eq!(
            host("/home/u/.cache/Steam/htmlcache"),
            paths(&[&format!("{base}/cache/Steam/htmlcache"), &format!("{base}/.cache/Steam/htmlcache")])
        );
        assert_eq!(host("/home/u/.config/steam"), paths(&[&format!("{base}/config/steam"), &format!("{base}/.config/steam")]));
        assert_eq!(host("/home/u/.steam/steam"), paths(&[&format!("{base}/.local/share/Steam"), &format!("{base}/data/Steam")]));
        assert_eq!(
            host("/home/u/.steam/root/config/htmlcache"),
            paths(&[&format!("{base}/.local/share/Steam/config/htmlcache"), &format!("{base}/data/Steam/config/htmlcache")])
        );
        assert_eq!(host("/home/u/.local/share"), paths(&[&format!("{base}/.local/share")]));
        let inside = format!("{base}/.local/share/Steam/config/htmlcache");
        assert_eq!(host(&inside), paths(&[&inside]));
        assert_eq!(host("/mnt/games/Steam"), paths(&["/mnt/games/Steam"]));
    }

    #[cfg(unix)]
    #[test]
    fn a_library_in_the_sandboxs_home_is_found_there() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let library = home.join("SteamLibrary");
        let inside = home.join(".var/app/com.valvesoftware.Steam/SteamLibrary");
        let (native, flatpak) = (home.join(".local/share/Steam"), flatpak_steam_root(home));
        // Shared with the sandbox: Flatpak leaves an empty folder where it is mounted.
        std::fs::create_dir_all(library.join("steamapps")).unwrap();
        std::fs::create_dir_all(&inside).unwrap();
        assert_eq!(library_on_host(&library, &flatpak, home), library);
        // The sandbox's own, beside a native Steam's of the same name.
        std::fs::create_dir_all(inside.join("steamapps")).unwrap();
        assert_eq!(library_on_host(&library, &flatpak, home), inside);
        assert_eq!(library_on_host(&library, &native, home), library);
        let snap = home.join("snap/steam/common/SteamLibrary");
        std::fs::create_dir_all(snap.join("steamapps")).unwrap();
        assert_eq!(library_on_host(&library, &snap_steam_root(home), home), snap);
        // A drive that is not there keeps its name.
        assert_eq!(library_on_host(Path::new("/mnt/games/Steam"), &flatpak, home), Path::new("/mnt/games/Steam"));
    }
}
