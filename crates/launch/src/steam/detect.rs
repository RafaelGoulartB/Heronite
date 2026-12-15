//! Which Steam folder is the one in use.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::steam_roots::{is_linux_factory_default, is_valid_install_dir};

use super::SteamLocator;
use crate::probe::Probe;
use crate::settings::GlobalSettings;

fn marker_rank(probe: &dyn Probe, root: &Path, windows: bool) -> u8 {
    let has = |name: &str| probe.exists(&root.join(name).to_string_lossy());
    let unix = u8::from(has("config") || has("steam.sh"));
    if windows {
        unix.max(u8::from(has("steam.exe")) + u8::from(has("config")))
    } else {
        unix
    }
}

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
        // The same folder under the name an earlier candidate gives it (`~/.steam/steam` links to
        // it) keeps that name, so paths saved with it stay the same.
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

fn rejection(path: &Path) -> &'static str {
    match fs::symlink_metadata(path) {
        Err(_) => "missing",
        Ok(meta) if meta.file_type().is_symlink() && !path.exists() => "dangling symlink",
        Ok(_) => "no config/steam.sh/steam.exe",
    }
}

impl SteamLocator {
    /// Finds the Steam folder in use, by the first of these that names one:
    pub fn detect(global: &GlobalSettings, probe: &dyn Probe) -> Self {
        Self::detect_on(global, probe, cfg!(windows))
    }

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

    /// One line for the log: the folder in use, the installs found, and every other candidate with
    /// why it is not one.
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

    fn install(root: &Path) {
        fs::create_dir_all(root.join("config")).unwrap();
    }

    fn setting(path: &Path) -> GlobalSettings {
        let mut global = GlobalSettings::default();
        global.defaults.insert("defaultSteamPath".into(), path.to_string_lossy().into_owned().into());
        global
    }

    fn pick(global: &GlobalSettings, probe: &dyn Probe) -> PathBuf {
        SteamLocator::detect_on(global, probe, false).steam_path
    }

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

    #[test]
    fn an_empty_folder_does_not_hide_the_real_install() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::create_dir_all(home.join(".steam/steam")).unwrap();
        install(&flatpak_steam_root(home));
        let probe = Disk::new(home);
        assert_eq!(first_existing(&GlobalSettings::default(), &probe), home.join(".steam/steam"));
        assert_eq!(pick(&GlobalSettings::default(), &probe), flatpak_steam_root(home));
        assert_eq!(pick(&setting(&home.join(".steam/steam")), &probe), flatpak_steam_root(home));
        fs::create_dir_all(home.join("Games/SteamLibrary/steamapps")).unwrap();
        assert_eq!(pick(&setting(&home.join("Games/SteamLibrary")), &probe), flatpak_steam_root(home));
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
        probe.steam_dir = Some("  ".into());
        assert_eq!(pick(&setting(&home.join("Games/Steam")), &probe), home.join("Games/Steam"));
    }

    #[test]
    fn the_running_client_beats_an_install_that_does_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        install(&home.join(".steam/steam"));
        install(&flatpak_steam_root(home));
        let global = setting(&home.join(".steam/steam"));
        assert_eq!(pick(&global, &Disk::new(home)), home.join(".steam/steam"));
        assert_eq!(pick(&global, &Disk::new(home).running(&flatpak_steam_root(home))), flatpak_steam_root(home));
        assert_eq!(pick(&global, &Disk::new(home).running(&snap_steam_root(home))), home.join(".steam/steam"));
        install(&home.join("Games/Steam"));
        let chosen = setting(&home.join("Games/Steam"));
        assert_eq!(pick(&chosen, &Disk::new(home).running(&flatpak_steam_root(home))), home.join("Games/Steam"));
    }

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
        let probe = windows_probe(&[stale, real], &[(stale, &[]), (real, BOTH)]);
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(real));
        let probe = windows_probe(&[stale, real], &[(stale, &["config"]), (real, BOTH)]);
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(real));
        let probe = windows_probe(&[stale, real], &[(stale, BOTH), (real, BOTH)]);
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(stale));
        let probe = windows_probe(&[stale, real], &[(stale, &[]), (real, &["steam.exe"])]);
        assert_eq!(pick_on_windows(&none, &probe), PathBuf::from(real));
        let probe = windows_probe(&[stale, real], &[(stale, &["config"]), (real, BOTH)]);
        assert_eq!(pick(&none, &probe), PathBuf::from(stale));
    }
}
