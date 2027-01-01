//! The classic launcher keeps one .item per install. EGLv2 appends every change
//! to a journal, including removals, and inherits the GUID of migrated games.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use heronite_data::json_store;
use serde_json::Value;

/// The Linux launcher's Flatpak.
pub(super) const FLATPAK_ID: &str = "com.epicgames.launcher";
const DATA: &str = "com.epicgames.eglv2";

fn text(doc: &Value, key: &str) -> String {
    doc.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherGame {
    pub app_name: String,
    pub title: String,
    pub install_location: String,
    pub version: String,
    pub v2: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Registration {
    Classic,
    V2,
    Pending,
}

#[derive(Default)]
pub struct Installs {
    pub games: Vec<LauncherGame>,
    /// A pending update can temporarily leave the game without an executable.
    pub pending: HashMap<String, String>,
    /// A partial read must never be taken as evidence of an uninstall.
    pub read_error: bool,
}

impl Installs {
    pub(super) fn has(&self, app: &str) -> bool {
        self.pending.contains_key(app) || self.games.iter().any(|g| g.app_name == app)
    }
}

#[derive(Default)]
pub struct Sources {
    pub manifests: Option<PathBuf>,
    pub journal: Option<PathBuf>,
}

impl Sources {
    pub fn detect() -> Option<Self> {
        if !cfg!(windows) {
            let [package, flatpak] = linux_data_dirs()?;
            // Only the list of the launcher that gets Epic's links: the other one's games are not
            // there to start or remove.
            let journal = newest_journal(match super::found() {
                Some(true) => vec![flatpak],
                Some(false) => vec![package],
                None => vec![package, flatpak],
            });
            return journal.map(|journal| Self { manifests: None, journal: Some(journal) });
        }
        let program_data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let manifests = program_data.join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests");
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let journal = journal_path(registered_data_path(), local);
        let manifests = manifests.is_dir().then_some(manifests);
        (manifests.is_some() || journal.is_some()).then_some(Self { manifests, journal })
    }

    /// The lists of every Epic launcher here, also of one that does not open Epic's links.
    pub(super) fn all() -> Vec<Self> {
        if cfg!(windows) {
            return Self::detect().into_iter().collect();
        }
        linux_data_dirs().map(Self::in_folders).unwrap_or_default()
    }

    fn in_folders(data: [PathBuf; 2]) -> Vec<Self> {
        let journals = data.into_iter().filter_map(|dir| newest_journal(vec![dir]));
        journals.map(|journal| Self { manifests: None, journal: Some(journal) }).collect()
    }

    pub fn read(&self) -> Installs {
        let mut installs = Installs::default();
        let mut seen_ids = HashSet::new();
        let mut seen_apps = HashSet::new();
        if let Some(path) = &self.journal {
            if let Err(err) = installs.read_journal(path, &mut seen_ids, &mut seen_apps) {
                log::warn!("reading {}: {err}", path.display());
                installs.read_error = true;
            }
        }
        if let Some(dir) = &self.manifests {
            if let Err(err) = installs.read_classic(dir, &seen_ids, &mut seen_apps) {
                log::warn!("reading {}: {err}", dir.display());
                installs.read_error = true;
            }
        }
        installs.games.sort_by(|a, b| a.title.cmp(&b.title));
        installs
    }
}

/// The launcher's data as a package or AppImage, and as a Flatpak.
fn linux_data_dirs() -> Option<[PathBuf; 2]> {
    let home = heronite_platform::dirs::home()?;
    let own = if heronite_platform::flatpak::active() {
        heronite_platform::flatpak::host_xdg("XDG_DATA_HOME", ".local/share")
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
    };
    let own = own.unwrap_or_else(|| home.join(".local/share"));
    Some([own.join(DATA), home.join(".var/app").join(FLATPAK_ID).join("data").join(DATA)])
}

/// The launcher rewrites its journal when it starts: the newest one is of the
/// launcher used last.
fn newest_journal(data: Vec<PathBuf>) -> Option<PathBuf> {
    let files = data.into_iter().map(|dir| dir.join("installations.jsonl"));
    files.filter_map(|f| Some((f.metadata().ok().filter(|m| m.is_file())?.modified().ok()?, f))).max().map(|(_, f)| f)
}

#[cfg(windows)]
fn registered_data_path() -> Option<PathBuf> {
    use heronite_platform::registry::{string, Hive};
    let path = string(Hive::CurrentUser, r"Software\Epic Games\EpicGamesLauncher", "AppDataPath")?;
    Some(PathBuf::from(path.trim().trim_matches('"'))).filter(|p| p.is_absolute())
}

#[cfg(not(windows))]
fn registered_data_path() -> Option<PathBuf> {
    None
}

fn journal_path(registered: Option<PathBuf>, local: Option<PathBuf>) -> Option<PathBuf> {
    registered.into_iter().chain(local.map(|p| p.join(DATA))).map(|p| p.join("installations.jsonl")).find(|p| p.is_file())
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && !id.starts_with('-') && !id.contains(['/', '\\', ':', '\0']) && !matches!(id, "." | "..")
}

impl Installs {
    /// Match the folder too. Another copy, even of the same game, can
    /// belong to Legendary or a different launcher.
    pub fn registration(&self, app: &str, folder: &str) -> Option<Registration> {
        use heronite_data::install_origins::same_install_path;
        if self.pending.get(app).is_some_and(|path| same_install_path(path, folder)) {
            return Some(Registration::Pending);
        }
        let game = self.games.iter().find(|g| g.app_name == app && same_install_path(&g.install_location, folder))?;
        Some(if game.v2 { Registration::V2 } else { Registration::Classic })
    }

    fn read_journal(&mut self, path: &Path, seen_ids: &mut HashSet<String>, seen_apps: &mut HashSet<String>) -> std::io::Result<()> {
        let mut latest = HashMap::new();
        let mut header_entries = None;
        for (index, line) in BufReader::new(File::open(path)?).lines().enumerate() {
            let line = line?;
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() {
                continue;
            }
            let Ok(doc) = serde_json::from_str::<Value>(line) else {
                self.read_error = true;
                continue;
            };
            let id = text(&doc, "installationId");
            if valid_id(&id) {
                latest.insert(id.to_ascii_lowercase(), (index, doc));
            } else if latest.is_empty() && doc["version"] == 1 && doc["entries"].is_u64() {
                header_entries = doc["entries"].as_u64();
            } else {
                self.read_error = true;
            }
        }
        // The header only counts ids at compaction. Appends can add more,
        // but fewer (or an empty file) means we caught a rewrite in progress.
        if (latest.len() as u64) < header_entries.unwrap_or(1) {
            self.read_error = true;
        }
        // Different installs of the same game have different ids. Prefer the
        // newest live install, irrespective of the journal's header count.
        let mut records: Vec<_> = latest.into_iter().collect();
        records.sort_unstable_by_key(|(_, (index, _))| std::cmp::Reverse(*index));
        for (id, (_, doc)) in records {
            seen_ids.insert(id);
            if doc["deleted"] == true
                || doc["platform"] != "Windows"
                || doc["isFab"] == true
                || !text(&doc, "parentInstallationId").is_empty()
            {
                continue;
            }
            let app = text(&doc, "artifactId");
            let main = text(&doc, "mainArtifactId");
            if !valid_id(&app) || (!main.is_empty() && main != app) {
                continue;
            }
            let location = text(&doc, "dir");
            if doc["complete"] != true || !Path::new(&location).is_absolute() || !Path::new(&location).is_dir() {
                self.pending.entry(app).or_insert(location);
                continue;
            }
            if seen_apps.insert(app.clone()) {
                self.games.push(LauncherGame {
                    title: app.clone(),
                    app_name: app,
                    install_location: location,
                    version: text(&doc, "version"),
                    v2: true,
                });
            }
        }
        Ok(())
    }

    fn read_classic(&mut self, dir: &Path, seen_ids: &HashSet<String>, seen_apps: &mut HashSet<String>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("item")) {
                continue;
            }
            let Ok(doc) = json_store::read_value(&path) else {
                self.read_error = true;
                continue;
            };
            let (app, main) = (text(&doc, "AppName"), text(&doc, "MainGameAppName"));
            let guid = text(&doc, "InstallationGuid");
            if !valid_id(&app) || (!main.is_empty() && main != app) || !valid_id(&guid) || seen_ids.contains(&guid.to_ascii_lowercase()) {
                continue;
            }
            if doc["bIsIncompleteInstall"] == true {
                self.pending.entry(app).or_insert_with(|| text(&doc, "InstallLocation"));
                continue;
            }
            let location = text(&doc, "InstallLocation");
            if self.pending.contains_key(&app) || !Path::new(&location).join(".egstore").join(format!("{guid}.manifest")).is_file() {
                continue;
            }
            if seen_apps.insert(app.clone()) {
                let title = text(&doc, "DisplayName");
                self.games.push(LauncherGame {
                    title: if title.is_empty() { app.clone() } else { title },
                    app_name: app,
                    install_location: location,
                    version: text(&doc, "AppVersionString"),
                    v2: false,
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn registered_data_folder_then_the_per_user_default() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("Epic Data");
        let usual = dir.path().join("com.epicgames.eglv2");
        let find = || journal_path(Some(other.clone()), Some(dir.path().to_path_buf()));
        assert_eq!(find(), None);
        for folder in [&usual, &other] {
            fs::create_dir_all(folder).unwrap();
            let file = folder.join("installations.jsonl");
            fs::write(&file, "").unwrap();
            assert_eq!(find(), Some(file));
        }
    }

    #[test]
    fn the_journal_of_the_linux_launcher_used_last_wins_over_a_leftover() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = || ["package", "flatpak"].map(|d| dir.path().join(d)).to_vec();
        assert_eq!(newest_journal(dirs()), None);
        for (folder, age) in [("flatpak", 60), ("package", 5)] {
            let file = dir.path().join(folder).join("installations.jsonl");
            fs::create_dir(file.parent().unwrap()).unwrap();
            fs::write(&file, "").unwrap();
            let at = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
            assert_eq!(newest_journal(dirs()), Some(file));
        }
    }

    #[test]
    fn a_game_of_the_launcher_without_the_links_still_has_an_owner() {
        let dir = tempfile::tempdir().unwrap();
        let [package, flatpak] = ["package", "flatpak"].map(|d| dir.path().join(d));
        for data in [&package, &flatpak] {
            fs::create_dir(data).unwrap();
        }
        let game = json!({"installationId":"A", "artifactId":"Fortnite", "dir":dir.path(), "complete":true, "platform":"Windows"});
        fs::write(package.join("installations.jsonl"), game.to_string()).unwrap();
        fs::write(flatpak.join("installations.jsonl"), r#"{"version":1,"entries":0}"#).unwrap();
        let folder = dir.path().to_string_lossy();
        let owners = |app: &str| {
            Sources::in_folders([package.clone(), flatpak.clone()]).iter().filter_map(|s| s.read().registration(app, &folder)).count()
        };
        assert_eq!((owners("Fortnite"), owners("Other")), (1, 0));
    }

    #[test]
    fn only_the_latest_complete_windows_base_games_survive_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("installations.jsonl");
        let record = |id: &str, app: &str| {
            json!({
                "installationId": id, "complete": true, "dir": dir.path(),
                "platform": "Windows", "artifactId": app, "version": "1"
            })
        };
        let mut lines =
            vec![json!({"version":1, "entries":0}), record("A", "Fortnite"), record("B", "Uninstalled"), record("C", "Updating")];
        for (id, app, key, value) in [
            ("A", "Fortnite", "version", json!("2")),
            ("C", "Updating", "complete", json!(false)),
            ("D", "Extra", "parentInstallationId", json!("A")),
            ("E", "Other", "mainArtifactId", json!("Fortnite")),
            ("F", "Mac", "platform", json!("Mac")),
            ("G", "Fab", "isFab", json!(true)),
            ("H", "Missing", "dir", json!(dir.path().join("missing"))),
            ("I", "Relative", "dir", json!(".")),
            ("J", "../Unrelated", "version", json!("1")),
        ] {
            let mut game = record(id, app);
            game[key] = value;
            lines.push(game);
        }
        lines.push(json!({"installationId":"B","deleted":true}));
        lines.push(record("K", "Reinstalled"));
        lines.push(record("L", "Reinstalled"));
        lines.push(json!({"installationId":"K","deleted":true}));
        let data = lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\r\n");
        fs::write(&path, format!("\u{feff}{data}\r\n")).unwrap();
        let source = Sources { journal: Some(path.clone()), ..Default::default() };
        let snapshot = source.read();
        assert!(!snapshot.read_error);
        assert_eq!(
            snapshot.games.iter().map(|g| (g.app_name.as_str(), g.version.as_str())).collect::<Vec<_>>(),
            [("Fortnite", "2"), ("Reinstalled", "1")]
        );
        assert!(snapshot.pending.contains_key("Updating"));
        assert!(snapshot.has("Updating") && !snapshot.has("Nothing"), "one being installed counts");
        assert_eq!(snapshot.registration("Fortnite", &dir.path().to_string_lossy()), Some(Registration::V2));
        assert_eq!(snapshot.registration("Updating", &dir.path().to_string_lossy()), Some(Registration::Pending));
        assert_eq!(snapshot.registration("Updating", &dir.path().join("Other").to_string_lossy()), None);
        fs::write(path, format!("bad line\n{data}\n{{\"installationId\":")).unwrap();
        let partial = source.read();
        assert!(partial.read_error);
        assert_eq!(partial.games, snapshot.games);
    }

    #[test]
    fn a_journal_being_rewritten_is_not_an_empty_library() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("installations.jsonl");
        let source = Sources { journal: Some(file.clone()), ..Default::default() };
        for data in ["", "{}", r#"{"version":1,"entries":2}"#] {
            fs::write(&file, data).unwrap();
            assert!(source.read().read_error);
        }
        fs::write(file, r#"{"version":1,"entries":0}"#).unwrap();
        assert!(!source.read().read_error);
    }
}
