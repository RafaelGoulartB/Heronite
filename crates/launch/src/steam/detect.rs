//! Which Steam folder is the one in use. Several can be there at once: a
//! native install left beside the Flatpak or the Snap, an empty
//! `~/.steam/steam`, a registry value that outlived a move to another drive.
//! A folder counts when it holds Steam's own files, and the client that runs
//! settles the rest.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::steam_roots::{is_linux_factory_default, is_valid_install_dir};

use super::SteamLocator;
use crate::probe::Probe;
use crate::settings::GlobalSettings;

/// How surely `root` is a Steam install, by the files of Steam's in it; 0
/// when it has none (a leftover or empty folder). On Windows (`windows`) a
/// folder with both `steam.exe` and `config` is 2 and one with either is 1:
/// an uninstall or a move to another drive leaves `config` behind. On Linux
/// `config` or `steam.sh` makes it 1.
fn marker_rank(probe: &dyn Probe, root: &Path, windows: bool) -> u8 {
    let has = |name: &str| probe.exists(&root.join(name).to_string_lossy());
    let unix = u8::from(has("config") || has("steam.sh"));
    if windows {
        unix.max(u8::from(has("steam.exe")) + u8::from(has("config")))
    } else {
        unix
    }
}

/// Whether `root` holds Steam's own files (`config`, `steam.sh`, and
/// `steam.exe` on Windows), as `probe` sees them.
#[cfg(test)]
fn has_steam_markers(probe: &dyn Probe, root: &Path) -> bool {
    marker_rank(probe, root, cfg!(windows)) > 0
}

/// Whether `a` and `b` name one folder: through links, and on Windows
/// whatever the case and the slashes.
fn same_dir(a: &Path, b: &Path, windows: bool) -> bool {
    let key = |p: &Path| {
        let real = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if !windows {
            return real;
        }
        let text = real.to_string_lossy().replace('/', "\\").to_lowercase();
        PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text).trim_end_matches('\\'))
    };
    key(a) == key(b)
}

/// The folder in use among the setting (`configured`) and `platform_roots`,
/// with `running` the folder of the client that runs now. See
/// [`SteamLocator::detect`] for the order.
fn choose(
    probe: &dyn Probe,
    configured: Option<PathBuf>,
    running: Option<&Path>,
    platform_roots: &[PathBuf],
    home: &Path,
    windows: bool,
) -> PathBuf {
    let rank = |p: &Path| marker_rank(probe, p, windows);
    // The setting starts as a Linux folder on every system: on Windows it is
    // nobody's choice, and no place Steam uses.
    let configured = configured.filter(|c| !(windows && is_linux_factory_default(c, home) && rank(c) == 0));
    let candidates: Vec<PathBuf> = configured.iter().chain(platform_roots).cloned().collect();
    let installs: Vec<(&PathBuf, u8)> = candidates.iter().map(|c| (c, rank(c))).filter(|(_, r)| *r > 0).collect();

    let top = installs.iter().map(|(_, r)| *r).max();
    let running_rank = running.map_or(0, rank);
    if let Some(chosen) =
        configured.as_ref().filter(|c| !is_linux_factory_default(c, home) && rank(c) > 0 && (!windows || rank(c) >= running_rank))
    {
        return chosen.clone();
    }
    if let Some(running) = running.filter(|r| rank(r) > 0 && (!windows || rank(r) >= top.unwrap_or(0))) {
        // The same folder under the name an earlier candidate gives it
        // (`~/.steam/steam` links to it) keeps that name, so paths saved
        // with it stay the same.
        let known = installs.iter().map(|(c, _)| *c).find(|c| same_dir(c, running, windows));
        return known.cloned().unwrap_or_else(|| running.to_path_buf());
    }
    if let Some((best, _)) = top.and_then(|top| installs.iter().find(|(_, r)| *r == top)) {
        return (*best).clone();
    }
    // No folder has Steam's files (not installed yet, or a probe that only
    // knows folders): the first one that exists.
    let usual = platform_roots.first().cloned().unwrap_or_else(|| home.join(".steam/steam"));
    candidates.iter().find(|p| probe.exists(&p.to_string_lossy())).cloned().or(configured).unwrap_or(usual)
}

/// Why `path` is not a Steam install.
fn rejection(path: &Path) -> &'static str {
    match fs::symlink_metadata(path) {
        Err(_) => "missing",
        Ok(meta) if meta.file_type().is_symlink() && !path.exists() => "dangling symlink",
        Ok(_) => "no config/steam.sh/steam.exe",
    }
}

impl SteamLocator {
    /// Finds the Steam folder in use, by the first of these that names one:
    ///
    /// 1. `HERONITE_STEAM_DIR`, whatever is in it;
    /// 2. the `defaultSteamPath` setting, when the user changed it and it
    ///    holds Steam's files;
    /// 3. the folder of the client that runs now, under the name of the
    ///    first candidate that is the same folder;
    /// 4. the first candidate (the setting, then the platform's) that holds
    ///    Steam's files; on Windows one with both `steam.exe` and `config`
    ///    before one with either;
    /// 5. the first candidate that exists, else the setting, else the first
    ///    platform candidate (an empty probe falls back under its home).
    ///
    /// The running client's folder joins the captured candidates, so the
    /// later scans read its libraries too.
    pub fn detect(global: &GlobalSettings, probe: &dyn Probe) -> Self {
        Self::detect_on(global, probe, cfg!(windows))
    }

    /// [`detect`](Self::detect) by the rules of Windows (`windows`) or of
    /// Linux, whatever this system is.
    fn detect_on(global: &GlobalSettings, probe: &dyn Probe, windows: bool) -> Self {
        let home = PathBuf::from(probe.home());
        let running = probe.running_steam_root();
        let mut platform_roots = probe.steam_roots();
        if let Some(root) = running.as_ref().filter(|r| !platform_roots.iter().any(|p| same_dir(p, r, windows))) {
            platform_roots.push(root.clone());
        }
        let steam_path = match probe.env_var("HERONITE_STEAM_DIR").filter(|dir| !dir.trim().is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => {
                let configured = global.default_steam_path().filter(|p| !p.is_empty()).map(PathBuf::from);
                choose(probe, configured, running.as_deref(), &platform_roots, &home, windows)
            }
        };
        let system_roots = probe.steam_system_roots();
        Self { home, steam_path, system_roots, platform_roots }
    }

    /// One line for the log: the folder in use, the installs found, and
    /// every other candidate with why it is not one.
    pub fn diagnostic_summary(&self) -> String {
        let list = |items: Vec<String>| if items.is_empty() { "none".to_string() } else { items.join(", ") };
        let installs = self.installs().iter().map(|p| p.display().to_string()).collect();
        let mut seen = HashSet::new();
        let rejected = std::iter::once(&self.steam_path)
            .chain(&self.platform_roots)
            .filter(|p| seen.insert(*p) && !is_valid_install_dir(p))
            .map(|p| format!("{} ({})", p.display(), rejection(p)))
            .collect();
        format!("Steam folder: {}; installs: {}; rejected: {}", self.steam_path.display(), list(installs), list(rejected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;
    use heronite_data::steam_roots::{flatpak_steam_root, linux_candidates, snap_steam_root};
    // The layouts with links are Unix's: Windows makes symlinks only in
    // Developer Mode or as an administrator.
    #[cfg(unix)]
    use heronite_data::steam_roots::{flatpak_steam_data_root, platform_roots};

    /// The real filesystem under a home of the test's own.
    struct Disk {
        home: PathBuf,
        roots: Vec<PathBuf>,
        running: Option<PathBuf>,
        steam_dir: Option<String>,
    }

    impl Disk {
        fn new(home: &Path) -> Self {
            Self { home: home.to_path_buf(), roots: linux_candidates(home, None), running: None, steam_dir: None }
        }
        fn running(mut self, root: &Path) -> Self {
            self.running = Some(root.to_path_buf());
            self
        }
    }

    impl Probe for Disk {
        fn exists(&self, path: &str) -> bool {
            !path.is_empty() && Path::new(path).exists()
        }
        fn read_head(&self, _path: &str, _n: usize) -> Option<Vec<u8>> {
            None
        }
        fn which(&self, _name: &str) -> Option<String> {
            None
        }
        fn env_var(&self, key: &str) -> Option<String> {
            self.steam_dir.clone().filter(|_| key == "HERONITE_STEAM_DIR")
        }
        fn home(&self) -> String {
            self.home.to_string_lossy().into_owned()
        }
        fn steam_roots(&self) -> Vec<PathBuf> {
            self.roots.clone()
        }
        fn steam_system_roots(&self) -> Vec<PathBuf> {
            Vec::new()
        }
        fn running_steam_root(&self) -> Option<PathBuf> {
            self.running.clone()
        }
    }

    /// A Steam install at `root`.
    fn install(root: &Path) {
        fs::create_dir_all(root.join("config")).unwrap();
    }

    #[cfg(unix)]
    fn link(target: &Path, link: &Path) {
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    fn setting(path: &Path) -> GlobalSettings {
        let mut global = GlobalSettings::default();
        global.defaults.insert("defaultSteamPath".into(), path.to_string_lossy().into_owned().into());
        global
    }

    fn pick(global: &GlobalSettings, probe: &dyn Probe) -> PathBuf {
        SteamLocator::detect_on(global, probe, false).steam_path
    }

    /// The plainest rule there is: the setting when it exists, else the
    /// first candidate that exists. Wherever it lands on a Steam install,
    /// [`SteamLocator::detect`] must land on the same folder.
    fn first_existing(global: &GlobalSettings, probe: &dyn Probe) -> PathBuf {
        let configured = global.default_steam_path().filter(|p| !p.is_empty()).map(PathBuf::from);
        let roots = probe.steam_roots();
        let usual = roots.first().cloned().unwrap_or_else(|| PathBuf::from(probe.home()).join(".steam/steam"));
        let found = configured.iter().cloned().chain(roots.iter().cloned()).find(|p| probe.exists(&p.to_string_lossy()));
        found.or(configured).unwrap_or(usual)
    }

    #[test]
    fn detection_preserves_candidate_order_and_missing_path_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second, configured) = (dir.path().join("first"), dir.path().join("second"), dir.path().join("configured"));
        let roots = vec![first.clone(), second.clone()];
        let probe = FakeProbe::new(dir.path().to_str().unwrap()).with_steam_roots(roots.clone());
        let empty = GlobalSettings::default();
        assert_eq!(SteamLocator::detect(&empty, &probe).steam_path, first);
        let global = setting(&configured);
        assert_eq!(SteamLocator::detect(&global, &probe).steam_path, configured, "missing configured folder is the fallback");
        let probe = probe.with_path(second.to_str().unwrap());
        assert_eq!(SteamLocator::detect(&global, &probe).steam_path, second, "an existing candidate beats a missing configured folder");
        let probe = probe.with_path(first.to_str().unwrap());
        assert_eq!(SteamLocator::detect(&empty, &probe).steam_path, first, "platform ordering is kept");
        let probe = probe.with_path(configured.to_str().unwrap());
        let locator = SteamLocator::detect(&global, &probe);
        assert_eq!(locator.steam_path, configured, "existing configured folder wins");
        assert_eq!(locator.platform_roots, roots);
        assert!(locator.system_roots.is_empty());
    }

    // Linux Steam folders (native, Flatpak, Snap).
    #[cfg(unix)]
    #[test]
    fn flatpak_steam_is_found_when_the_native_one_is_missing() {
        let flatpak = "/h/.var/app/com.valvesoftware.Steam/.local/share/Steam";
        let roots = platform_roots(Path::new("/h"));
        let probe = FakeProbe::new("/h").with_steam_roots(roots.clone()).with_path(flatpak);
        let global = GlobalSettings::default();
        assert_eq!(SteamLocator::detect(&global, &probe).steam_path, PathBuf::from(flatpak));
        // A native install wins.
        let probe = probe.with_path("/h/.steam/steam");
        assert_eq!(SteamLocator::detect(&global, &probe).steam_path, PathBuf::from("/h/.steam/steam"));
        // Nothing installed: the usual default.
        assert_eq!(
            SteamLocator::detect(&global, &FakeProbe::new("/h").with_steam_roots(roots.clone())).steam_path,
            PathBuf::from("/h/.steam/steam")
        );
        // The Snap is found too.
        let snap = "/h/snap/steam/common/.local/share/Steam";
        assert_eq!(
            SteamLocator::detect(&global, &FakeProbe::new("/h").with_steam_roots(roots).with_path(snap)).steam_path,
            PathBuf::from(snap)
        );
    }

    /// Every layout where the first existing candidate is a Steam install:
    /// checking the folders for Steam's files changes nothing there.
    #[cfg(unix)]
    #[test]
    fn a_working_setup_keeps_its_folder() {
        type Layout = fn(&Path) -> (GlobalSettings, Disk);
        fn none() -> GlobalSettings {
            GlobalSettings::default()
        }
        let layouts: [(&str, Layout); 14] = [
            ("native, with Steam's own links", |home| {
                install(&home.join(".local/share/Steam"));
                link(&home.join(".local/share/Steam"), &home.join(".steam/steam"));
                link(&home.join(".local/share/Steam"), &home.join(".steam/root"));
                (none(), Disk::new(home))
            }),
            ("the same, the setting at its default", |home| {
                install(&home.join(".local/share/Steam"));
                link(&home.join(".local/share/Steam"), &home.join(".steam/steam"));
                (setting(&home.join(".steam/steam")), Disk::new(home))
            }),
            ("the same, while that client runs", |home| {
                install(&home.join(".local/share/Steam"));
                link(&home.join(".local/share/Steam"), &home.join(".steam/steam"));
                (setting(&home.join(".steam/steam")), Disk::new(home).running(&home.join(".local/share/Steam")))
            }),
            ("native, a folder of its own at ~/.steam/steam", |home| {
                fs::create_dir_all(home.join(".steam/steam")).unwrap();
                fs::write(home.join(".steam/steam/steam.sh"), "").unwrap();
                (none(), Disk::new(home))
            }),
            ("native, without Steam's links", |home| {
                install(&home.join(".local/share/Steam"));
                (none(), Disk::new(home))
            }),
            ("Debian's package", |home| {
                install(&home.join(".steam/debian-installation"));
                link(&home.join(".steam/debian-installation"), &home.join(".steam/steam"));
                link(&home.join(".steam/debian-installation"), &home.join(".steam/root"));
                (setting(&home.join(".steam/steam")), Disk::new(home).running(&home.join(".steam/debian-installation")))
            }),
            ("the Flatpak", |home| {
                install(&flatpak_steam_root(home));
                link(&flatpak_steam_root(home), &home.join(".var/app/com.valvesoftware.Steam/.steam/steam"));
                (setting(&home.join(".steam/steam")), Disk::new(home).running(&flatpak_steam_root(home)))
            }),
            ("the Flatpak, in its data folder", |home| {
                install(&flatpak_steam_data_root(home));
                (none(), Disk::new(home))
            }),
            ("the Snap", |home| {
                install(&snap_steam_root(home));
                link(&snap_steam_root(home), &home.join("snap/steam/common/.steam/steam"));
                (setting(&home.join(".steam/steam")), Disk::new(home).running(&snap_steam_root(home)))
            }),
            ("native beside the Flatpak, none running", |home| {
                install(&home.join(".local/share/Steam"));
                link(&home.join(".local/share/Steam"), &home.join(".steam/steam"));
                install(&flatpak_steam_root(home));
                (setting(&home.join(".steam/steam")), Disk::new(home))
            }),
            ("native beside the Snap, the native one running", |home| {
                install(&home.join(".steam/steam"));
                install(&snap_steam_root(home));
                (none(), Disk::new(home).running(&home.join(".steam/steam")))
            }),
            ("a folder the user chose", |home| {
                install(&home.join("Games/Steam"));
                install(&home.join(".local/share/Steam"));
                link(&home.join(".local/share/Steam"), &home.join(".steam/steam"));
                (setting(&home.join("Games/Steam")), Disk::new(home))
            }),
            ("a folder the user chose, another client running", |home| {
                install(&home.join("Games/Steam"));
                install(&flatpak_steam_root(home));
                (setting(&home.join("Games/Steam")), Disk::new(home).running(&flatpak_steam_root(home)))
            }),
            ("a custom $XDG_DATA_HOME", |home| {
                install(&home.join("xdg/Steam"));
                let mut probe = Disk::new(home);
                probe.roots = linux_candidates(home, Some(&home.join("xdg")));
                (none(), probe)
            }),
        ];
        for (name, layout) in layouts {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home/u");
            fs::create_dir_all(&home).unwrap();
            let (global, probe) = layout(&home);
            let plain = first_existing(&global, &probe);
            assert!(is_valid_install_dir(&plain), "{name}: {} is the install of this layout", plain.display());
            assert_eq!(pick(&global, &probe), plain, "{name}");
        }
    }

    #[test]
    fn an_empty_folder_does_not_hide_the_real_install() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        // `~/.steam/steam` left empty by a removed package; Steam is the Flatpak.
        fs::create_dir_all(home.join(".steam/steam")).unwrap();
        install(&flatpak_steam_root(home));
        let probe = Disk::new(home);
        assert_eq!(first_existing(&GlobalSettings::default(), &probe), home.join(".steam/steam"));
        assert_eq!(pick(&GlobalSettings::default(), &probe), flatpak_steam_root(home));
        // The setting's default names the same empty folder.
        assert_eq!(pick(&setting(&home.join(".steam/steam")), &probe), flatpak_steam_root(home));
        // A chosen folder without Steam's files (a game library) gives way too.
        fs::create_dir_all(home.join("Games/SteamLibrary/steamapps")).unwrap();
        assert_eq!(pick(&setting(&home.join("Games/SteamLibrary")), &probe), flatpak_steam_root(home));
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        // The native package is gone; its links stay.
        link(&home.join(".local/share/Steam"), &home.join(".steam/steam"));
        link(&home.join(".local/share/Steam"), &home.join(".steam/root"));
        install(&snap_steam_root(home));
        let probe = Disk::new(home);
        assert_eq!(pick(&setting(&home.join(".steam/steam")), &probe), snap_steam_root(home));
        let locator = SteamLocator::detect_on(&GlobalSettings::default(), &probe, false);
        assert_eq!(locator.installs(), [snap_steam_root(home)]);
    }

    #[test]
    fn each_linux_layout_is_found_alone() {
        for place in [
            ".steam/steam",
            ".local/share/Steam",
            ".steam/root",
            ".steam/debian-installation",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            ".var/app/com.valvesoftware.Steam/data/Steam",
            "snap/steam/common/.local/share/Steam",
            "snap/steam/common/.steam/steam",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            install(&home.join(place));
            assert_eq!(pick(&GlobalSettings::default(), &Disk::new(home)), home.join(place), "{place}");
        }
    }

    #[test]
    fn the_environment_override_wins_whatever_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        install(&home.join(".steam/steam"));
        install(&home.join("Games/Steam"));
        let mut probe = Disk::new(home).running(&home.join(".steam/steam"));
        probe.steam_dir = Some(home.join("not/there").to_string_lossy().into_owned());
        let locator = SteamLocator::detect_on(&setting(&home.join("Games/Steam")), &probe, false);
        assert_eq!(locator.steam_path, home.join("not/there"));
        assert_eq!(locator.platform_roots, linux_candidates(home, None), "the candidates are still captured");
        // Set to nothing: not set.
        probe.steam_dir = Some("  ".into());
        assert_eq!(pick(&setting(&home.join("Games/Steam")), &probe), home.join("Games/Steam"));
    }

    #[test]
    fn the_running_client_beats_an_install_that_does_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        // A native Steam still on disk; the Flatpak is the one in use.
        install(&home.join(".steam/steam"));
        install(&flatpak_steam_root(home));
        let global = setting(&home.join(".steam/steam"));
        assert_eq!(pick(&global, &Disk::new(home)), home.join(".steam/steam"));
        assert_eq!(pick(&global, &Disk::new(home).running(&flatpak_steam_root(home))), flatpak_steam_root(home));
        // A client whose folder holds none of Steam's files (not visible
        // from here) says nothing.
        assert_eq!(pick(&global, &Disk::new(home).running(&snap_steam_root(home))), home.join(".steam/steam"));
        // A folder the user chose stays theirs.
        install(&home.join("Games/Steam"));
        let chosen = setting(&home.join("Games/Steam"));
        assert_eq!(pick(&chosen, &Disk::new(home).running(&flatpak_steam_root(home))), home.join("Games/Steam"));
    }

    #[test]
    fn a_running_client_outside_the_usual_folders_joins_the_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let elsewhere = dir.path().join("mnt/ssd/Steam");
        install(&elsewhere);
        fs::create_dir_all(elsewhere.join("steamapps")).unwrap();
        let probe = Disk::new(&home).running(&elsewhere);
        let locator = SteamLocator::detect_on(&GlobalSettings::default(), &probe, false);
        assert_eq!(locator.steam_path, elsewhere);
        assert_eq!(locator.platform_roots.last(), Some(&elsewhere));
        assert_eq!(locator.platform_roots.len(), linux_candidates(&home, None).len() + 1);
        assert_eq!(locator.installs(), std::slice::from_ref(&elsewhere));
        assert_eq!(locator.library_roots(), [elsewhere]);
        // One that is a candidate already is listed once.
        install(&home.join(".local/share/Steam"));
        let probe = Disk::new(&home).running(&home.join(".local/share/Steam"));
        assert_eq!(SteamLocator::detect_on(&GlobalSettings::default(), &probe, false).platform_roots, linux_candidates(&home, None));
    }

    #[cfg(unix)]
    #[test]
    fn the_running_client_keeps_the_name_its_folder_already_has() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let real = home.join(".local/share/Steam");
        install(&real);
        link(&real, &home.join(".steam/steam"));
        // The client's program is in the real folder; the link is the name in use.
        let probe = Disk::new(home).running(&real);
        assert_eq!(pick(&GlobalSettings::default(), &probe), home.join(".steam/steam"));
        assert_eq!(pick(&setting(&home.join(".steam/steam")), &probe), home.join(".steam/steam"));
        let locator = SteamLocator::detect_on(&GlobalSettings::default(), &probe, false);
        assert_eq!(locator.installs(), [home.join(".steam/steam")], "one install, whatever its names");
    }

    /// A Windows machine as a probe sees it: `files` are the ones of Steam's
    /// in each folder.
    fn windows_probe(roots: &[&str], files: &[(&str, &[&str])]) -> FakeProbe {
        let mut probe = FakeProbe::new(r"C:\Users\u").with_steam_roots(roots.iter().map(PathBuf::from).collect());
        for (root, names) in files {
            probe = probe.with_path(root);
            for name in *names {
                probe = probe.with_path(&Path::new(root).join(name).to_string_lossy());
            }
        }
        probe
    }

    fn pick_on_windows(global: &GlobalSettings, probe: &FakeProbe) -> PathBuf {
        SteamLocator::detect_on(global, probe, true).steam_path
    }

    const BOTH: &[&str] = &["steam.exe", "config"];

    #[test]
    fn on_windows_a_complete_install_beats_what_a_move_left_behind() {
        let none = GlobalSettings::default();
        let (stale, real) = (r"C:\Program Files (x86)\Steam", r"D:\Steam");
        // `SteamPath` still names the folder Steam moved away from: empty.
        let probe = windows_probe(&[stale, real], &[(stale, &[]), (real, BOTH)]);
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(real));
        // The old folder kept its `config`: the one with the program too wins.
        let probe = windows_probe(&[stale, real], &[(stale, &["config"]), (real, BOTH)]);
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(real));
        // Two complete installs: the registry's order.
        let probe = windows_probe(&[stale, real], &[(stale, BOTH), (real, BOTH)]);
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(stale));
        // Only leftovers: one of Steam's files is better than none.
        let probe = windows_probe(&[stale, real], &[(stale, &[]), (real, &["steam.exe"])]);
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(real));
        // Linux has no such ranking: the first folder with Steam's files.
        let probe = windows_probe(&[stale, real], &[(stale, &["config"]), (real, BOTH)]);
        assert_eq!(pick(&none, &probe), PathBuf::from(stale));
    }

    #[test]
    fn on_windows_the_running_client_is_found_without_the_registry() {
        let none = GlobalSettings::default();
        let (usual, portable) = (r"C:\Program Files (x86)\Steam", r"E:\Portable\Steam");
        let probe = windows_probe(&[usual], &[(portable, BOTH)]).with_running_steam_root(PathBuf::from(portable));
        let locator = SteamLocator::detect_on(&none, &probe, true);
        assert_eq!(locator.steam_path, PathBuf::from(portable));
        assert_eq!(locator.platform_roots, [PathBuf::from(usual), PathBuf::from(portable)]);
        // It beats a complete install that does not run.
        let probe = windows_probe(&[usual], &[(usual, BOTH), (portable, BOTH)]).with_running_steam_root(PathBuf::from(portable));
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(portable));
        // The registry spells the folder its own way: that name stays, and the
        // candidate list is not duplicated.
        let probe = windows_probe(&[usual], &[(usual, BOTH), (r"c:\program files (x86)\steam", BOTH)])
            .with_running_steam_root(PathBuf::from(r"c:\program files (x86)\steam"));
        let locator = SteamLocator::detect_on(&none, &probe, true);
        assert_eq!(locator.steam_path, PathBuf::from(usual));
        assert_eq!(locator.platform_roots, [PathBuf::from(usual)]);
        // A user-chosen folder that only has a leftover `config` gives way to a
        // complete running install on another drive.
        let moved_from = r"D:\OldSteam";
        let probe =
            windows_probe(&[usual], &[(moved_from, &["config"]), (portable, BOTH)]).with_running_steam_root(PathBuf::from(portable));
        assert_eq!(pick_on_windows(&setting(Path::new(moved_from)), &probe), PathBuf::from(portable));
    }

    #[test]
    fn on_windows_the_settings_linux_default_is_nobodys_choice() {
        let usual = r"C:\Program Files (x86)\Steam";
        let default = setting(Path::new(r"C:\Users\u/.steam/steam"));
        // No Steam anywhere: the usual folder, not a Linux path.
        assert_eq!(pick_on_windows(&default, &windows_probe(&[usual], &[])), PathBuf::from(usual));
        assert_eq!(pick_on_windows(&default, &windows_probe(&[usual], &[(usual, BOTH)])), PathBuf::from(usual));
        // On Linux the same setting is the usual folder itself.
        assert_eq!(pick(&default, &windows_probe(&[usual], &[])), PathBuf::from(r"C:\Users\u/.steam/steam"));
        // A folder the user chose is theirs, with Steam's files in it.
        let custom = r"D:\Games\Steam";
        let probe = windows_probe(&[usual], &[(usual, BOTH), (custom, &["steam.exe"])]);
        assert_eq!(pick_on_windows(&setting(Path::new(custom)), &probe), PathBuf::from(custom));
        // Without them it gives way to an install; with none, it stands.
        let probe = windows_probe(&[usual], &[(usual, BOTH), (custom, &[])]);
        assert_eq!(pick_on_windows(&setting(Path::new(custom)), &probe), PathBuf::from(usual));
        let probe = windows_probe(&[usual], &[(custom, &[])]);
        assert_eq!(pick_on_windows(&setting(Path::new(custom)), &probe), PathBuf::from(custom));
    }

    #[test]
    fn steams_files_are_seen_through_the_probe() {
        let inside = |root: &str, name: &str| Path::new(root).join(name).to_string_lossy().into_owned();
        let probe = FakeProbe::new("/h").with_path("/h/a").with_path(&inside("/h/b", "config")).with_path(&inside("/h/c", "steam.sh"));
        assert!(!has_steam_markers(&probe, Path::new("/h/a")));
        assert!(has_steam_markers(&probe, Path::new("/h/b")));
        assert!(has_steam_markers(&probe, Path::new("/h/c")));
        assert!(!has_steam_markers(&probe, Path::new("/h/missing")));
    }

    #[cfg(unix)]
    #[test]
    fn the_summary_names_the_installs_and_why_the_rest_are_none() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        install(&flatpak_steam_root(home));
        fs::create_dir_all(home.join(".local/share/Steam")).unwrap();
        link(&home.join("gone"), &home.join(".steam/steam"));
        let roots = vec![home.join(".steam/steam"), home.join(".local/share/Steam"), flatpak_steam_root(home), snap_steam_root(home)];
        let locator =
            SteamLocator { home: home.to_path_buf(), steam_path: flatpak_steam_root(home), system_roots: vec![], platform_roots: roots };
        let show = |p: PathBuf| p.display().to_string();
        assert_eq!(
            locator.diagnostic_summary(),
            format!(
                "Steam folder: {flatpak}; installs: {flatpak}; rejected: {link} (dangling symlink), {empty} (no config/steam.sh/steam.exe), {snap} (missing)",
                flatpak = show(flatpak_steam_root(home)),
                link = show(home.join(".steam/steam")),
                empty = show(home.join(".local/share/Steam")),
                snap = show(snap_steam_root(home)),
            )
        );
        let none = SteamLocator { home: home.to_path_buf(), steam_path: home.join("x"), system_roots: vec![], platform_roots: vec![] };
        assert_eq!(
            none.diagnostic_summary(),
            format!("Steam folder: {x}; installs: none; rejected: {x} (missing)", x = show(home.join("x")))
        );
    }
}
