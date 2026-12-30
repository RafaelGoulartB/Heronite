//! Steam helpers: `steam://` URIs, installed-app detection from `libraryfolders.vdf` +
//! `appmanifest_*.acf`, and Steam's log files (port of `steam.ts`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use heronite_data::steam_roots::kind_of_root;
pub use heronite_data::steam_roots::{flatpak_steam_root, platform_roots, snap_steam_root, FLATPAK_STEAM_ID};
use heronite_i18n::tr;
use regex::Regex;

use crate::probe::Probe;
use crate::procs::Procs;
use crate::runtime::Spawner;
use crate::steam_launcher::install_commands;
use crate::vdf::Vdf;

mod detect;
pub mod hidden;

/// `StateFlags` bit meaning "fully installed".
pub const STEAM_FULLY_INSTALLED: u64 = 4;

const STEAM_UPDATING_MASK: u64 = 256        // UpdateRunning
    | 65_536     // Reconfiguring
    | 131_072    // Validating
    | 262_144    // AddingFiles
    | 524_288    // Preallocating
    | 1_048_576  // Downloading
    | 2_097_152  // Staging
    | 4_194_304; // Committing

const STEAM_UPDATE_STOPPED_MASK: u64 = 512        // UpdatePaused
    | 2_048      // Uninstalling
    | 8_388_608; // UpdateStopping

/// Proton, runtimes and tools that appear as Steam apps but are not games.
pub const SKIP_STEAM_APP_IDS: &[&str] = &[
    "228980", "858280", "961940", "1070560", "1113280", "1161040", "1245040", "1391110", "1420170", "1493710", "1580130", "1628350",
    "1826330", "1887720", "2180100", "2230260", "2348590", "2805730", "3658110",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamInstalledGame {
    pub app_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamManifest {
    pub app_id: String,
    pub name: String,
    pub fully_installed: bool,
}

/// `steam://<action>/<id>`.
pub fn steam_uri(action: &str, app_id: &str) -> String {
    format!("steam://{action}/{app_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamAction {
    Install,
    Uninstall,
    /// The game's Properties window.
    Properties,
}

impl SteamAction {
    pub fn as_str(self) -> &'static str {
        match self {
            SteamAction::Install => "install",
            SteamAction::Uninstall => "uninstall",
            SteamAction::Properties => "gameproperties",
        }
    }
}

/// `steam` (or `steam-runtime`) on `$PATH`, else the Flatpak's or the Snap's launcher; `steam.exe`
/// of the Steam folder on Windows.
pub fn find_steam_binary(probe: &dyn Probe) -> Option<String> {
    if cfg!(windows) {
        return probe
            .steam_roots()
            .into_iter()
            .map(|root| root.join("steam.exe").to_string_lossy().into_owned())
            .find(|exe| probe.exists(exe));
    }
    ["steam", "steam-runtime", FLATPAK_STEAM_ID].iter().find_map(|n| probe.which(n)).or_else(|| {
        // Flatpak's and snapd's launchers, which are not always on `$PATH`.
        let user = format!("{}/.local/share/flatpak/exports/bin/{FLATPAK_STEAM_ID}", probe.home().trim_end_matches('/'));
        [user, format!("/var/lib/flatpak/exports/bin/{FLATPAK_STEAM_ID}"), "/snap/bin/steam".to_string()]
            .into_iter()
            .find(|p| probe.exists(p))
    })
}

/// Why a game Steam starts cannot start: no Steam client.
pub fn not_found_message() -> String {
    if cfg!(windows) {
        tr!("Steam client was not found").into()
    } else {
        tr!("Steam client was not found on PATH").into()
    }
}

/// Opens `steam://install/<id>` or `steam://uninstall/<id>` in the Steam client.
pub fn open_steam_client_uri(
    spawner: &dyn Spawner,
    probe: &dyn Probe,
    steam: &SteamLocator,
    action: SteamAction,
    app_id: &str,
) -> Result<(), String> {
    if find_steam_binary(probe).is_none() {
        return Err(tr!("Steam client was not found").into());
    }
    spawner.open_steam_uri(&steam_uri(action.as_str(), app_id), steam.uri_install(app_id, probe).as_deref()).map_err(|e| e.to_string())
}

const ENV_BLOCK_EXACT: &[&str] = &[
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "LD_AUDIT",
    "APPIMAGE",
    "APPDIR",
    "OWD",
    "WINEDLLOVERRIDES",
    "WINEPREFIX",
    "GI_TYPELIB_PATH",
    "GTK_PATH",
    "QT_PLUGIN_PATH",
    "PYTHONPATH",
];

const ENV_BLOCK_PREFIX: &[&str] = &[
    "ELECTRON_",
    "CHROME_",
    "GIO_LAUNCHED_DESKTOP_FILE",
    "MANGOHUD",
    "ENABLE_VKBASALT",
    "OBS_VKCAPTURE",
    "STEAM_RUNTIME",
    "STEAM_COMPAT_",
    "PRESSURE_VESSEL_",
    "PROTON_",
    "DXVK_",
    "VKD3D_",
    "GST_PLUGIN_",
    "NODE_",
];

/// Whether `key` must not leak into the desktop's protocol handler (it would break Steam's own
/// runtime).
pub fn is_blocked_protocol_env(key: &str) -> bool {
    ENV_BLOCK_EXACT.contains(&key) || ENV_BLOCK_PREFIX.iter().any(|p| key.starts_with(p))
}

/// The cleaned environment used to run `xdg-open steam://...`.
pub fn desktop_protocol_env(env: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    env.into_iter().filter(|(k, _)| !is_blocked_protocol_env(k)).collect()
}

/// Where Steam lives on this machine.
#[derive(Debug, Clone)]
pub struct SteamLocator {
    pub home: PathBuf,
    /// The Steam folder in use ([`SteamLocator::detect`] chooses it).
    pub steam_path: PathBuf,
    /// Always-checked system roots (`/usr/share/steam`).
    pub system_roots: Vec<PathBuf>,
    /// Ordered installation candidates captured at detection.
    pub platform_roots: Vec<PathBuf>,
}

impl SteamLocator {
    /// `steamLibraryRoots`: system roots, the libraries listed in the `libraryfolders.vdf` of every
    /// Steam install (the chosen one first), then the captured installation candidates,
    /// deduplicated and existing.
    pub fn library_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self.system_roots.clone();
        // The chosen folder's list as before, then those of the other Steam installs (folders with
        // Steam's `config` or `steam.sh`, not any leftover folder).
        let installs = std::iter::once(self.steam_path.clone()).chain(self.installs()).collect();
        for install in dedup_existing(installs) {
            roots.extend(self.libraries_of(&install));
        }
        roots.extend(self.platform_roots.iter().cloned());
        dedup_existing(roots)
    }

    /// Libraries listed in `libraryfolders.vdf` whose volume is currently unmounted
    /// (`StorageUnavailable`).
    pub fn unmounted_library_apps(&self, mounts: &heronite_data::install_health::Mounts) -> (bool, HashSet<String>) {
        let mut unknown = false;
        let mut apps = HashSet::new();
        let installs = std::iter::once(self.steam_path.clone()).chain(self.installs()).collect();
        for install in dedup_existing(installs) {
            for (path, ids) in self.libraries_with_apps(&install) {
                if !path.exists() && heronite_data::install_health::is_path_storage_unavailable(&path, None, mounts) {
                    match ids {
                        Some(set) => apps.extend(set),
                        None => unknown = true,
                    }
                }
            }
        }
        (unknown, apps)
    }

    /// The libraries `install` lists, where they are on this system (a sandboxed Steam names those
    /// in its own home as it sees them), each with the apps it is said to hold.
    fn libraries_with_apps(&self, install: &Path) -> Vec<(PathBuf, Option<HashSet<String>>)> {
        let mut listed = library_folders_with_apps(&install.join("steamapps").join("libraryfolders.vdf"));
        for (path, _) in &mut listed {
            *path = heronite_data::steam_roots::library_on_host(path, install, &self.home);
        }
        listed
    }

    fn libraries_of(&self, install: &Path) -> Vec<PathBuf> {
        self.libraries_with_apps(install).into_iter().map(|(path, _)| path).collect()
    }

    /// Every Steam install on this machine: the chosen folder, then the captured candidates, when
    /// they hold Steam's own files (each once, symlinks resolved).
    pub fn installs(&self) -> Vec<PathBuf> {
        let all = std::iter::once(self.steam_path.clone()).chain(self.platform_roots.iter().cloned());
        let mut seen = Vec::new();
        all.filter(|p| heronite_data::steam_roots::is_valid_install_dir(p))
            .filter(|p| {
                let real = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
                let new = !seen.contains(&real);
                seen.push(real);
                new
            })
            .collect()
    }

    /// The Steam install whose libraries hold `app_id` (a fully installed manifest beats a leftover
    /// partial one), else `self.steam_path`.
    pub fn install_for_app(&self, app_id: &str) -> PathBuf {
        self.install_with_app(app_id).unwrap_or_else(|| self.steam_path.clone())
    }

    /// The Steam install a `steam://` URI about `app_id` is for, when Steam is installed in more
    /// than one way (natively and as a Flatpak): the one with the app, else the one that runs, else
    /// the chosen one. `None` when it is installed in one way: the desktop's handler, which always
    /// opens the same client, is right then.
    pub fn uri_install(&self, app_id: &str, probe: &dyn Probe) -> Option<PathBuf> {
        let has_client = |root: &PathBuf| !install_commands(probe, root).is_empty();
        let kinds: Vec<_> = self.installs().iter().filter(|root| has_client(root)).map(|root| kind_of_root(root)).collect();
        if kinds.iter().all(|kind| *kind == kinds[0]) {
            return None;
        }
        let install = self.install_with_app(app_id).or_else(|| probe.running_steam_root()).unwrap_or_else(|| self.steam_path.clone());
        Some(install).filter(has_client)
    }

    fn install_with_app(&self, app_id: &str) -> Option<PathBuf> {
        let valid_id = !app_id.is_empty() && app_id.bytes().all(|b| b.is_ascii_digit());
        if !valid_id {
            return None;
        }
        let manifest = format!("appmanifest_{app_id}.acf");
        let installs = dedup_existing(std::iter::once(self.steam_path.clone()).chain(self.installs()).collect());
        let mut partial: Option<PathBuf> = None;
        for install in installs {
            for lib in std::iter::once(install.clone()).chain(self.libraries_of(&install)) {
                let Ok(text) = fs::read_to_string(lib.join("steamapps").join(&manifest)) else {
                    continue;
                };
                if parse_app_manifest(&text, app_id).fully_installed {
                    return Some(install);
                }
                if partial.is_none() {
                    partial = Some(install.clone());
                }
            }
        }
        partial
    }

    /// Steam's `userdata` folder that keeps `app_id`'s saves.
    pub fn userdata_dir(&self, app_id: &str) -> Option<PathBuf> {
        let installs: Vec<PathBuf> = dedup_existing(std::iter::once(self.steam_path.clone()).chain(self.installs()).collect())
            .into_iter()
            .filter(|i| i.join("userdata").is_dir())
            .collect();
        let valid_id = !app_id.is_empty() && app_id.bytes().all(|b| b.is_ascii_digit());
        let has_game_folder = |install: &&PathBuf| {
            fs::read_dir(install.join("userdata")).is_ok_and(|rd| rd.flatten().any(|account| account.path().join(app_id).is_dir()))
        };
        let holds_game = |install: &&PathBuf| {
            let manifest = format!("appmanifest_{app_id}.acf");
            std::iter::once(install.to_path_buf())
                .chain(self.libraries_of(install))
                .any(|lib| lib.join("steamapps").join(&manifest).is_file())
        };
        let found = valid_id.then(|| {
            let holders: Vec<&PathBuf> = installs.iter().filter(|i| holds_game(i)).collect();
            if holders.is_empty() {
                installs.iter().find(has_game_folder)
            } else {
                holders.iter().copied().find(has_game_folder).or(holders.first().copied())
            }
        });
        found.flatten().or(installs.first()).map(|i| i.join("userdata"))
    }

    fn app_manifests(&self, app_id: &str) -> Vec<(PathBuf, String)> {
        Self::manifests_in(&self.library_roots(), app_id)
    }

    fn manifests_in(roots: &[PathBuf], app_id: &str) -> Vec<(PathBuf, String)> {
        if app_id.is_empty() || !app_id.bytes().all(|b| b.is_ascii_digit()) {
            return Vec::new();
        }
        let mut found: Vec<(PathBuf, String)> = roots
            .iter()
            .filter_map(|root| {
                let apps = root.join("steamapps");
                let text = fs::read_to_string(apps.join(format!("appmanifest_{app_id}.acf"))).ok()?;
                Some((apps, text))
            })
            .collect();
        found.sort_by_key(|(_, text)| !parse_app_manifest(text, app_id).fully_installed);
        found
    }

    /// Folder of an installed Steam game: `steamapps/common/<installdir>` of the first library
    /// whose `appmanifest_<id>.acf` lists it (a fully installed one first).
    pub fn install_dir(&self, app_id: &str) -> Option<PathBuf> {
        Self::install_dir_in(&self.library_roots(), app_id)
    }

    /// Indexing the Collection needs to read libraryfolders.vdf only once.
    pub(crate) fn install_dir_in(roots: &[PathBuf], app_id: &str) -> Option<PathBuf> {
        Self::manifests_in(roots, app_id).into_iter().find_map(|(apps, text)| {
            let doc = Vdf::parse(&text).ok()?;
            let dir = doc.get("AppState")?.str_of("installdir").filter(|d| !d.is_empty())?;
            Some(apps.join("common").join(dir)).filter(|p| p.is_dir())
        })
    }

    /// `SizeOnDisk` of an installed Steam game's `appmanifest_<id>.acf`, in bytes.
    pub fn size_on_disk(&self, app_id: &str) -> Option<u64> {
        self.app_manifests(app_id).into_iter().find_map(|(_, text)| {
            let doc = Vdf::parse(&text).ok()?;
            doc.get("AppState")?.str_of("SizeOnDisk")?.parse::<u64>().ok().filter(|n| *n > 0)
        })
    }

    /// Whether any library's manifest for `app_id` currently reports an active update (downloading,
    /// staging, committing, validating, or reconfiguring).
    pub fn is_app_updating(&self, app_id: &str) -> bool {
        self.app_manifests(app_id).iter().any(|(_, text)| is_manifest_updating(text))
    }

    fn log_files_named(&self, names: &[&str]) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self.library_roots().into_iter().map(|r| r.join("logs")).collect();
        dirs.extend(self.platform_roots.iter().map(|r| r.join("logs")));
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for dir in dirs {
            for name in names {
                let file = dir.join(name);
                if file.exists() {
                    let key = fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
                    if seen.insert(key) {
                        out.push(file);
                    }
                }
            }
        }
        out
    }

    /// Steam console logs that mention game processes and `GameAction` steps.
    pub fn log_files(&self) -> Vec<PathBuf> {
        self.log_files_named(&["console_log.txt", "console-linux.txt", "console-windows.txt"])
    }

    /// Steam content logs (`content_log.txt`) that report app updates and queuing.
    pub fn content_log_files(&self) -> Vec<PathBuf> {
        self.log_files_named(&["content_log.txt"])
    }

    /// Whether the client of `install` runs; any Steam client without one
    /// ([`uri_install`](Self::uri_install) names one only when there are several).
    pub fn install_running(&self, procs: &dyn Procs, install: Option<&Path>) -> bool {
        match install {
            Some(root) => procs.steam_kind_running(kind_of_root(root)),
            None => self.client_running(procs),
        }
    }

    /// Whether the Steam client runs: the platform's client check, or on Linux a
    /// native/Flatpak/Snap `steam.pid` naming a live `steam` process.
    pub fn client_running(&self, procs: &dyn Procs) -> bool {
        if cfg!(windows) {
            return procs.steam_client_running();
        }
        if procs.steam_client_running() {
            return true;
        }
        let mut files = vec![self.steam_path.join("steam.pid"), self.home.join(".steam/steam.pid")];
        files.extend(self.steam_path.parent().map(|p| p.join("steam.pid")));
        files.push(self.home.join(".var/app").join(FLATPAK_STEAM_ID).join(".steam/steam.pid"));
        files.push(self.home.join("snap/steam/common/.steam/steam.pid"));
        files.iter().any(|f| {
            fs::read_to_string(f)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .is_some_and(|pid| procs.is_alive(pid) && procs.comm(pid).as_deref() == Some("steam"))
        })
    }
}

/// Global setting: start Steam silently (in the background, without its main window) when Heronite
/// opens it for a game.
pub const KEY_START_SILENT: &str = "heroniteStartSteamSilent";

/// Global setting: close Steam once the game that made Heronite open it ends.
pub const KEY_CLOSE_AFTER_GAME: &str = "heroniteCloseSteamAfterGame";

fn library_folders_with_apps(vdf_file: &Path) -> Vec<(PathBuf, Option<HashSet<String>>)> {
    let Ok(text) = fs::read_to_string(vdf_file) else {
        return Vec::new();
    };
    let doc = match Vdf::parse(&text) {
        Ok(doc) => doc,
        Err(e) => {
            log::warn!("{}: {e}", vdf_file.display());
            return Vec::new();
        }
    };
    let Some(folders) = doc.get("libraryfolders") else {
        return Vec::new();
    };
    folders
        .entries()
        .iter()
        .filter_map(|(_, folder)| match folder {
            // Modern files nest `path` and `apps`; very old ones map index -> path.
            Vdf::Obj(_) => {
                let p = folder.str_of("path").filter(|p| Path::new(p).is_absolute())?;
                let apps = folder
                    .get("apps")
                    .map(|a| a.entries().iter().map(|(id, _)| id.clone()).filter(|id| id.bytes().all(|b| b.is_ascii_digit())).collect());
                Some((PathBuf::from(p), apps))
            }
            Vdf::Str(s) if Path::new(s).is_absolute() => Some((PathBuf::from(s), None)),
            _ => None,
        })
        .collect()
}

fn dedup_existing(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        if !p.exists() {
            continue;
        }
        let key = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if seen.insert(key) {
            out.push(p);
        }
    }
    out
}

fn non_game_regexes() -> &'static [Regex; 3] {
    static RE: OnceLock<[Regex; 3]> = OnceLock::new();
    RE.get_or_init(|| {
        [
            Regex::new(r"(?i)^(proton(\s|$|\d)|steam linux runtime|steamworks common redistributables|steam runtime)").unwrap(),
            Regex::new(r"(?i)\b(proton experimental|proton hotfix|easyanticheat runtime|battleye runtime)\b").unwrap(),
            Regex::new(r"(?i)\b(dedicated server|sdk|soundtrack|ost)\b").unwrap(),
        ]
    })
}

/// Proton builds, runtimes, SDKs, soundtracks and servers are not games.
pub fn is_non_game_steam_app(name: &str, app_id: &str) -> bool {
    SKIP_STEAM_APP_IDS.contains(&app_id) || non_game_regexes().iter().any(|r| r.is_match(name))
}

/// Whether an `appmanifest_<id>.acf`'s `StateFlags` report an active update.
pub fn is_manifest_updating(text: &str) -> bool {
    let Ok(doc) = Vdf::parse(text) else {
        return false;
    };
    let Some(flags) = doc.get("AppState").and_then(|s| s.str_of("StateFlags")).and_then(|f| f.trim().parse::<u64>().ok()) else {
        return false;
    };
    (flags & STEAM_UPDATING_MASK) != 0 && (flags & STEAM_UPDATE_STOPPED_MASK) == 0
}

/// Steam names of things that are not games to play: test servers, playtests, benchmarks (plus [`is_non_game_steam_app`]).
pub fn not_a_game(name: &str, app_id: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)(\btest server\b|\bplaytest\b|\bbenchmark\b|\bpublic test\b)").unwrap());
    is_non_game_steam_app(name, app_id) || re.is_match(name)
}

/// Parses an `appmanifest_<id>.acf`.
pub fn parse_app_manifest(text: &str, fallback_app_id: &str) -> SteamManifest {
    let Ok(doc) = Vdf::parse(text) else {
        return SteamManifest { app_id: fallback_app_id.into(), name: String::new(), fully_installed: true };
    };
    let state = doc.get("AppState");
    let app_id = state.and_then(|s| s.str_of("appid")).filter(|s| !s.is_empty()).unwrap_or(fallback_app_id).to_string();
    let flags = match state.and_then(|s| s.str_of("StateFlags")) {
        Some(f) => f.trim().parse::<u64>().ok(),
        None => Some(STEAM_FULLY_INSTALLED),
    };
    SteamManifest {
        app_id,
        name: state.and_then(|s| s.str_of("name")).unwrap_or("").trim().to_string(),
        fully_installed: flags.map(|f| f & STEAM_FULLY_INSTALLED == STEAM_FULLY_INSTALLED).unwrap_or(false),
    }
}

/// Every `appmanifest_*.acf` in every library, one per id: the first fully installed one, else the
/// first one.
pub fn read_manifests(locator: &SteamLocator) -> Vec<SteamManifest> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<SteamManifest> = Vec::new();
    for root in locator.library_roots() {
        let steamapps = root.join("steamapps");
        let Ok(rd) = fs::read_dir(&steamapps) else {
            continue;
        };
        let mut names: Vec<String> = rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for name in names {
            let lower = name.to_lowercase();
            let Some(id) = lower.strip_prefix("appmanifest_").and_then(|r| r.strip_suffix(".acf")) else {
                continue;
            };
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let text = fs::read_to_string(steamapps.join(&name)).unwrap_or_default();
            let mut manifest = parse_app_manifest(&text, id);
            // If the manifest names an `installdir` whose folder is gone on a mounted library
            // (manually deleted leaving an orphan `.acf`), do not treat it as installed.
            if manifest.fully_installed {
                if let Ok(doc) = Vdf::parse(&text) {
                    if let Some(dir) = doc.get("AppState").and_then(|s| s.str_of("installdir")).filter(|d| !d.is_empty()) {
                        if !steamapps.join("common").join(dir).exists() {
                            manifest.fully_installed = false;
                        }
                    }
                }
            }
            match seen.get(&manifest.app_id) {
                None => {
                    seen.insert(manifest.app_id.clone(), out.len());
                    out.push(manifest);
                }
                Some(&i) if !out[i].fully_installed && manifest.fully_installed => out[i] = manifest,
                Some(_) => {}
            }
        }
    }
    out
}

/// The DLC with files of their own in `app_id`'s install, by app id; `None` without its manifest.
pub fn installed_dlc_ids(locator: &SteamLocator, app_id: &str) -> Option<HashSet<String>> {
    let name = format!("appmanifest_{app_id}.acf");
    let text = locator.library_roots().into_iter().find_map(|root| fs::read_to_string(root.join("steamapps").join(&name)).ok())?;
    dlc_ids_of(&text)
}

fn dlc_ids_of(manifest: &str) -> Option<HashSet<String>> {
    let doc = Vdf::parse(manifest).ok()?;
    let depots = doc.get("AppState")?.get("InstalledDepots")?;
    Some(depots.entries().iter().filter_map(|(_, depot)| depot.str_of("dlcappid")).map(str::to_string).collect())
}

/// Ids of fully installed Steam apps (games, tools and runtimes alike).
pub fn installed_app_ids(locator: &SteamLocator) -> HashSet<String> {
    read_manifests(locator).into_iter().filter(|m| m.fully_installed).map(|m| m.app_id).collect()
}

/// Installed Steam *games*, without Proton/runtimes/SDKs/soundtracks.
pub fn list_installed_games(locator: &SteamLocator) -> Vec<SteamInstalledGame> {
    read_manifests(locator)
        .into_iter()
        .filter(|m| m.fully_installed && !m.name.is_empty() && !is_non_game_steam_app(&m.name, &m.app_id))
        .map(|m| SteamInstalledGame { app_id: m.app_id, name: m.name })
        .collect()
}

pub fn is_steam_app_installed(locator: &SteamLocator, app_id: &str) -> bool {
    !app_id.is_empty() && installed_app_ids(locator).contains(app_id)
}

/// Steam CDN covers used for games detected from manifests.
pub fn steam_cdn_covers(app_id: &str) -> (String, String) {
    (
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/header.jpg"),
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/library_600x900_2x.jpg"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::GlobalSettings;
    use std::path::Path;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn vdf_path(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
    }

    #[test]
    fn later_scans_use_only_the_captured_roots() {
        use crate::probe::FakeProbe;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let (steam, extra, system) = (home.join(".steam/steam"), dir.path().join("extra"), dir.path().join("system"));
        for root in [&steam, &extra, &system] {
            fs::create_dir_all(root.join("config")).unwrap();
            write(&root.join("logs/console-windows.txt"), "");
            write(&root.join("steamapps/appmanifest_400.acf"), &acf("400", "Portal", "4"));
        }
        let mut probe = FakeProbe::new(home.to_str().unwrap()).with_steam_roots(vec![steam.clone(), extra.clone(), steam.clone()]);
        probe.steam_system_roots = vec![system.clone()];
        let locator = SteamLocator::detect(&GlobalSettings::default(), &probe);
        probe.steam_roots.clear();
        probe.steam_system_roots.clear();
        assert_eq!(locator.library_roots(), [system.clone(), steam.clone(), extra.clone()]);
        assert_eq!(locator.installs(), [steam.clone(), extra.clone()]);
        assert_eq!(
            locator.log_files(),
            [system.join("logs/console-windows.txt"), steam.join("logs/console-windows.txt"), extra.join("logs/console-windows.txt")]
        );
        let empty = SteamLocator { home: home.clone(), steam_path: home.join("missing"), system_roots: vec![], platform_roots: vec![] };
        assert!(empty.library_roots().is_empty());
        assert!(empty.installs().is_empty());
        assert!(empty.log_files().is_empty());
        assert!(installed_app_ids(&empty).is_empty());
        let empty = SteamLocator::detect(&GlobalSettings::default(), &FakeProbe::new(dir.path().to_str().unwrap()));
        assert!(empty.platform_roots.is_empty());
        assert!(empty.system_roots.is_empty());
        assert!(empty.library_roots().is_empty());
    }

    fn acf(id: &str, name: &str, flags: &str) -> String {
        format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n}}\n")
    }

    #[test]
    fn a_manifest_names_the_dlc_it_installed() {
        let text = r#""AppState" { "appid" "1118310" "InstalledDepots" {
            "1118314" { "manifest" "1" "size" "9" }
            "1829871" { "manifest" "2" "size" "9" "dlcappid" "1829870" }
            "2079440" { "manifest" "3" "size" "9" "dlcappid" "2010121" }
        } }"#;
        assert_eq!(dlc_ids_of(text), Some(HashSet::from(["1829870".to_string(), "2010121".to_string()])));
        assert_eq!(dlc_ids_of(&acf("400", "Portal", "4")), None, "nothing to tell from a manifest without depots");
    }

    #[test]
    fn manifest_flags_and_fallbacks() {
        assert!(parse_app_manifest(&acf("400", "Portal", "4"), "400").fully_installed);
        assert!(parse_app_manifest(&acf("400", "Portal", "6"), "400").fully_installed);
        assert!(!parse_app_manifest(&acf("400", "Portal", "1026"), "400").fully_installed);
        assert!(!parse_app_manifest(&acf("400", "Portal", "nope"), "400").fully_installed);
        assert!(parse_app_manifest("\"AppState\" { \"appid\" \"7\" }", "7").fully_installed);
        let broken = parse_app_manifest("\"AppState\" {", "9");
        assert_eq!((broken.app_id.as_str(), broken.name.as_str(), broken.fully_installed), ("9", "", true));
        assert_eq!(parse_app_manifest(&acf("12", "  Spaced  ", "4"), "1").name, "Spaced");

        assert!(!is_manifest_updating(&acf("400", "Portal", "4")));
        assert!(!is_manifest_updating(&acf("400", "Portal", "6"))); // UpdateRequired | FullyInstalled
        assert!(!is_manifest_updating(&acf("400", "Portal", "1026"))); // UpdateRequired | UpdateStarted
        assert!(is_manifest_updating(&acf("400", "Portal", "260"))); // UpdateRunning | FullyInstalled
        assert!(is_manifest_updating(&acf("400", "Portal", "1048836"))); // Downloading | UpdateRunning | FullyInstalled
        assert!(is_manifest_updating(&acf("400", "Portal", "2097412"))); // Staging | UpdateRunning | FullyInstalled
        assert!(is_manifest_updating(&acf("400", "Portal", "4194564"))); // Committing | UpdateRunning | FullyInstalled
        assert!(!is_manifest_updating(&acf("400", "Portal", "772"))); // UpdatePaused | UpdateRunning | FullyInstalled
        assert!(!is_manifest_updating(&acf("400", "Portal", "8388868"))); // UpdateStopping | UpdateRunning | FullyInstalled
        assert!(!is_manifest_updating(&acf("400", "Portal", "2308"))); // Uninstalling | UpdateRunning | FullyInstalled
        assert!(!is_manifest_updating("\"AppState\" {"));
    }

    #[test]
    fn non_game_filters() {
        assert!(is_non_game_steam_app("Proton 9.0", "2805730"));
        assert!(is_non_game_steam_app("Proton Experimental", "1493710"));
        assert!(is_non_game_steam_app("Proton", "1"));
        assert!(is_non_game_steam_app("Steam Linux Runtime 3.0 (sniper)", "1628350"));
        assert!(is_non_game_steam_app("Steamworks Common Redistributables", "228980"));
        assert!(is_non_game_steam_app("Portal Dedicated Server", "5"));
        assert!(is_non_game_steam_app("Some Game Soundtrack", "6"));
        assert!(is_non_game_steam_app("Source SDK Base 2013", "243730"));
        assert!(is_non_game_steam_app("Anything", "1493710"));
        assert!(!is_non_game_steam_app("Portal", "400"));
        assert!(!is_non_game_steam_app("Protonmail Simulator", "9")); // "proton" followed by a letter
        assert!(!is_non_game_steam_app("Frostpunk", "323190"));
    }

    #[test]
    fn install_dir_follows_the_manifest_of_any_library() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let steam = home.join(".steam").join("steam");
        let extra = dir.path().join("SteamLibrary");
        write(
            &steam.join("steamapps/libraryfolders.vdf"),
            &format!("\"libraryfolders\" {{ \"1\" {{ \"path\" \"{}\" }} }}", vdf_path(&extra)),
        );
        write(
            &extra.join("steamapps/appmanifest_1245620.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\"1245620\"\n\t\"installdir\"\t\"ELDEN RING\"\n}\n",
        );
        fs::create_dir_all(extra.join("steamapps/common/ELDEN RING")).unwrap();
        write(&steam.join("steamapps/appmanifest_400.acf"), "\"AppState\" { \"installdir\" \"Portal\" }");
        let loc = SteamLocator { home, steam_path: steam.clone(), system_roots: vec![], platform_roots: vec![steam] };
        assert_eq!(loc.install_dir("1245620"), Some(extra.join("steamapps/common/ELDEN RING")));
        assert_eq!(loc.install_dir("400"), None);
        assert_eq!(loc.install_dir("9"), None);
        assert_eq!(loc.install_dir("../x"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_uri_is_for_the_install_with_the_app_when_steam_is_installed_twice() {
        use crate::probe::FakeProbe;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let (native, flatpak) = (home.join(".local/share/Steam"), flatpak_steam_root(&home));
        for root in [&native, &flatpak] {
            fs::create_dir_all(root.join("config")).unwrap();
        }
        write(&native.join("steamapps/appmanifest_400.acf"), &acf("400", "Portal", "4"));
        write(&flatpak.join("steamapps/appmanifest_620.acf"), &acf("620", "Portal 2", "4"));
        let roots = vec![native.clone(), flatpak.clone()];
        let loc = SteamLocator { home: home.clone(), steam_path: native.clone(), system_roots: vec![], platform_roots: roots };
        let mut probe =
            FakeProbe::new(home.to_str().unwrap()).with_bin("steam", "/usr/bin/steam").with_bin(FLATPAK_STEAM_ID, "/exports/steam");
        assert_eq!(loc.uri_install("400", &probe), Some(native.clone()));
        assert_eq!(loc.uri_install("620", &probe), Some(flatpak.clone()));
        assert_eq!(loc.uri_install("730", &probe), Some(native.clone()), "installed nowhere: the chosen Steam");
        probe.running_steam_root = Some(flatpak.clone());
        assert_eq!(loc.uri_install("730", &probe), Some(flatpak.clone()), "installed nowhere: the Steam that runs");
        assert_eq!(loc.uri_install("400", &probe), Some(native.clone()));

        // What a removed native Steam left behind is no second Steam.
        let probe = FakeProbe::new(home.to_str().unwrap()).with_bin(FLATPAK_STEAM_ID, "/exports/steam");
        assert_eq!(loc.uri_install("620", &probe), None);
        fs::remove_dir_all(&flatpak).unwrap();
        let probe = FakeProbe::new(home.to_str().unwrap()).with_bin("steam", "/usr/bin/steam");
        assert_eq!(loc.uri_install("400", &probe), None, "one Steam: the desktop's handler");
    }

    #[test]
    fn scans_libraries_from_libraryfolders() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let steam = home.join(".steam").join("steam");
        let extra = dir.path().join("games").join("SteamLibrary");
        write(
            &steam.join("steamapps/libraryfolders.vdf"),
            &format!(
                "\"libraryfolders\" {{ \"0\" {{ \"path\" \"{}\" }} \"1\" {{ \"path\" \"{}\" }} \"2\" {{ \"path\" \"/does/not/exist\" }} }}",
                vdf_path(&steam),
                vdf_path(&extra)
            ),
        );
        write(&steam.join("steamapps/appmanifest_400.acf"), &acf("400", "Portal", "4"));
        write(&steam.join("steamapps/appmanifest_1493710.acf"), &acf("1493710", "Proton Experimental", "4"));
        write(&steam.join("steamapps/appmanifest_620.acf"), &acf("620", "Portal 2", "1026"));
        write(&extra.join("steamapps/appmanifest_730.acf"), &acf("730", "Counter-Strike 2", "4"));
        write(&extra.join("steamapps/appmanifest_400.acf"), &acf("400", "Portal (dup)", "4"));
        write(&extra.join("steamapps/appmanifest_abc.acf"), &acf("1", "ignored", "4"));
        write(&extra.join("steamapps/readme.txt"), "x");

        let loc = SteamLocator { home: home.clone(), steam_path: steam.clone(), system_roots: vec![], platform_roots: vec![steam.clone()] };
        let roots = loc.library_roots();
        assert!(roots.contains(&steam) && roots.contains(&extra));
        assert!(!roots.iter().any(|r| r.ends_with("exist")));

        let ids = installed_app_ids(&loc);
        assert_eq!(ids, ["400", "1493710", "730"].iter().map(|s| s.to_string()).collect());
        let games = list_installed_games(&loc);
        let names: Vec<_> = games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Portal", "Counter-Strike 2"]);
        assert!(is_steam_app_installed(&loc, "730"));
        assert!(!is_steam_app_installed(&loc, "620"));
        assert!(!is_steam_app_installed(&loc, ""));
    }

    #[test]
    fn protocol_env_drops_runtime_variables() {
        let kept = desktop_protocol_env(
            [
                ("HOME", "/h"),
                ("PATH", "/bin"),
                ("LD_LIBRARY_PATH", "/x"),
                ("LD_PRELOAD", ""),
                ("ELECTRON_RUN_AS_NODE", "1"),
                ("STEAM_COMPAT_DATA_PATH", "/p"),
                ("PROTON_LOG", "1"),
                ("DISPLAY", ":0"),
                ("WINEPREFIX", "/w"),
                ("XDG_SESSION_TYPE", "wayland"),
            ]
            .map(|(k, v)| (k.to_string(), v.to_string())),
        );
        let keys: Vec<_> = kept.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["HOME", "PATH", "DISPLAY", "XDG_SESSION_TYPE"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_library_in_the_flatpaks_home_is_scanned() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let flatpak = flatpak_steam_root(&home);
        fs::create_dir_all(flatpak.join("config")).unwrap();
        // As Steam names it, from inside its sandbox.
        let named = home.join("SteamLibrary");
        write(
            &flatpak.join("steamapps/libraryfolders.vdf"),
            &format!("\"libraryfolders\" {{ \"1\" {{ \"path\" \"{}\" }} }}", vdf_path(&named)),
        );
        let library = home.join(".var/app").join(FLATPAK_STEAM_ID).join("SteamLibrary");
        write(&library.join("steamapps/appmanifest_400.acf"), &acf("400", "Portal", "4"));
        let native = home.join(".local/share/Steam");
        fs::create_dir_all(native.join("config")).unwrap();
        let roots = vec![native.clone(), flatpak.clone()];
        let loc = SteamLocator { home, steam_path: native, system_roots: vec![], platform_roots: roots };
        assert!(loc.library_roots().contains(&library));
        assert!(is_steam_app_installed(&loc, "400"));
        assert_eq!(loc.install_for_app("400"), flatpak);
    }
}
