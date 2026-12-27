//! The files of a game (itch.io's uploads): which ones can run here, the one
//! to suggest, the ones installed and the one Play starts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use heronite_data::models::Extra;
use heronite_data::{json_store, DataPaths};
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::archive;
use crate::butler::{Butler, Daemon};
use crate::db::{self, Cave};
use crate::library;
use crate::provenance::{self, LocalProgram};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Linux,
    Windows,
}

/// A file itch.io has for a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFile {
    pub id: i64,
    /// The developer's name for it, else its file name.
    pub name: String,
    filename: String,
    /// The version of its latest build, when the developer gives one.
    pub version: Option<String>,
    /// Bytes.
    pub size: u64,
    /// The system it runs as here; `None` when the developer did not say.
    pub system: Option<System>,
    supports_both: bool,
    /// Made for another processor (ARM): it does not run on this PC.
    pub foreign: bool,
    pub demo: bool,
}

impl GameFile {
    /// Show the original filename when the developer supplied a different label.
    pub fn upload_label(&self) -> String {
        if self.filename.is_empty() || self.name == self.filename {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.filename)
        }
    }

    /// Untagged uploads leave the platform choice to the player.
    pub fn supports(&self, system: System) -> bool {
        self.supports_both || self.system.is_none_or(|tagged| tagged == system)
    }

    /// The platform Butler plans for this upload on Linux. The API selects an
    /// upload, and a dual-platform or untagged upload defaults to native.
    pub fn download_system(&self) -> System {
        self.system.unwrap_or(System::Linux)
    }

    pub fn download_supports(&self, system: System) -> bool {
        self.download_system() == system || self.supports_both
    }
}

/// Associates a local archive with an upload when its name matches uniquely
/// or when the selected platform has just one compatible upload.
pub fn match_zip_upload(files: &[GameFile], system: System, archive: &Path) -> Option<i64> {
    let archive_name = archive.file_name().and_then(|name| name.to_str());
    let mut compatible = files.iter().filter(|file| file.supports(system) && !file.foreign);
    let mut matching = compatible.clone().filter(|file| {
        archive_name
            .is_some_and(|name| file.filename.rsplit(['/', '\\']).next().is_some_and(|filename| filename.eq_ignore_ascii_case(name)))
    });
    if let Some(file) = matching.next() {
        return matching.next().is_none().then_some(file.id);
    }
    let first = compatible.next()?;
    compatible.next().is_none().then_some(first.id)
}

/// An installed file of a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledFile {
    /// Its install (butler's cave id).
    pub cave: String,
    pub name: String,
    /// Bytes.
    pub size: u64,
    pub folder: PathBuf,
    pub system: System,
    pub foreign: bool,
    /// The one Play starts.
    pub main: bool,
}

fn text<'a>(upload: &'a Value, key: &str) -> &'a str {
    upload.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default()
}

pub(crate) fn id_of(upload: &Value) -> Option<i64> {
    upload.get("id").and_then(Value::as_i64)
}

fn tagged(upload: &Value, os: &str) -> bool {
    upload.pointer(&format!("/platforms/{os}")).is_some_and(|v| !v.is_null() && v != "")
}

pub(crate) fn dual_platform(upload: &Value) -> bool {
    tagged(upload, "linux") && tagged(upload, "windows")
}

/// The system `upload` runs as on this one; `None` without any system.
fn system_of(upload: &Value, windows: bool) -> Option<System> {
    if !windows && tagged(upload, "linux") {
        Some(System::Linux)
    } else {
        tagged(upload, "windows").then_some(System::Windows)
    }
}

/// Whether a file or its name says ARM (or another processor PCs do not have) and nothing of a PC's.
/// The developer has no tag for it on itch.io: such a file is just a "Linux" one.
pub(crate) fn named_for_another_cpu(name: &str) -> bool {
    let name = name.to_lowercase();
    if ["x86_64", "x86-64", "amd64", "x64"].iter().any(|pc| name.contains(pc)) {
        return false;
    }
    ["arm64", "aarch64", "arm32", "armhf", "armv6", "armv7", "armv8", "riscv64"].iter().any(|cpu| {
        name.match_indices(cpu).any(|(at, _)| {
            let before = &name[..at];
            // "charm64" is a word; "linuxarm64" is a system and its processor.
            !before.ends_with(char::is_alphabetic) || ["linux", "windows", "win"].iter().any(|os| before.ends_with(os))
        })
    })
}

/// The processors of the programs itch.io found in `upload`; none when it did not look.
fn processors(upload: &Value) -> Vec<&str> {
    let programs = upload.get("launchTargets").and_then(Value::as_array).into_iter().flatten();
    programs.filter(|t| matches!(text(t, "flavor"), "linux" | "windows")).map(|t| text(t, "arch")).filter(|arch| !arch.is_empty()).collect()
}

/// Whether `upload` is made for another processor than a PC's: what itch.io found in it, else its name.
pub(crate) fn foreign(upload: &Value) -> bool {
    let found = processors(upload);
    if found.is_empty() {
        return named_for_another_cpu(text(upload, "filename")) || named_for_another_cpu(text(upload, "displayName"));
    }
    !found.iter().any(|arch| db::runs_here(arch))
}

/// A package of another tool (or system): butler only copies it.
fn is_package(upload: &Value) -> bool {
    let name = text(upload, "filename").to_lowercase();
    [".deb", ".rpm", ".pkg", ".dmg", ".apk"].iter().any(|ext| name.ends_with(ext))
}

/// The files of `Install.GetUploads`' answer that can be installed here, the one to suggest first. butler's own order stays
/// between files as good, but not its first pick: it takes an ARM file for any other Linux one, and without a system Wine
/// (Heronite has its own) it leaves the Windows files out.
pub(crate) fn candidates(found: &Value, windows: bool) -> Vec<Value> {
    let list = |key: &str| found.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut compatible = list("uploads");
    if !windows {
        // HTML uploads can be marked compatible by Butler for its browser player.
        compatible.retain(|upload| text(upload, "type") != "html");
    }
    let playable = |u: &Value| {
        let kind = text(u, "type");
        let other_system = system_of(u, windows).is_none() && (tagged(u, "linux") || tagged(u, "osx"));
        (kind.is_empty() || kind == "default") && !is_package(u) && !other_system
    };
    let mut files: Vec<Value> = compatible.iter().cloned().chain(list("incompatibleUploads")).filter(playable).collect();
    if files.is_empty() {
        return compatible;
    }
    files.sort_by_key(|u| {
        let system = system_of(u, windows);
        let demo = u.get("demo").and_then(Value::as_bool).unwrap_or(false);
        let found = processors(u);
        let bits32 = !found.is_empty() && found.iter().all(|arch| *arch == "386");
        (foreign(u), system.is_none(), demo, !windows && system == Some(System::Windows), bits32)
    });
    files
}

fn game_file(upload: &Value, windows: bool) -> Option<GameFile> {
    let name = [text(upload, "displayName"), text(upload, "filename")].into_iter().find(|n| !n.is_empty()).unwrap_or("???");
    let version = upload.pointer("/build/userVersion").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
    Some(GameFile {
        id: id_of(upload)?,
        name: name.to_string(),
        filename: text(upload, "filename").to_string(),
        version: version.map(str::to_string),
        size: upload.get("size").and_then(Value::as_f64).filter(|v| *v > 0.).unwrap_or(0.) as u64,
        system: system_of(upload, windows),
        supports_both: dual_platform(upload),
        foreign: foreign(upload),
        demo: upload.get("demo").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub(crate) fn game_files(uploads: &[Value]) -> Vec<GameFile> {
    uploads.iter().filter_map(|u| game_file(u, cfg!(windows))).collect()
}

/// Scoped browser credentials can list uploads but cannot call the game
/// details endpoint used by Install.GetUploads. The caller holds the profile lock.
pub(crate) fn fetch_locked(paths: &DataPaths, daemon: &mut Daemon, game_id: i64, profile_id: i64) -> Result<Value> {
    // butler keeps the answer for whoever asks next: not one of an account that signed out meanwhile.
    anyhow::ensure!(db::account(paths).is_some_and(|a| a.profile_id == profile_id), tr!("You are not signed in to itch.io"));
    let reply = daemon.call("Install.GetUploads", json!({ "gameId": game_id, "profileId": profile_id }));
    let err = match reply {
        Ok(listing) => return Ok(listing),
        Err(err) if missing_game_view(&err) => err,
        Err(err) => return Err(err),
    };

    // Fetch.GameUploads and Install.PlanUpload route through the only saved
    // profile. Keep the fallback unavailable for a multi-profile database.
    if crate::user::profiles(daemon)? != [profile_id] {
        return Err(err);
    }
    // The owned-key and collection RPCs both save game records in Butler.
    let game = daemon.call("Fetch.Game", json!({ "gameId": game_id, "fresh": false }))?["game"].clone();
    anyhow::ensure!(game.get("id").and_then(Value::as_i64) == Some(game_id), "itch.io game metadata is not cached");
    let result = daemon.call("Fetch.GameUploads", json!({ "gameId": game_id, "fresh": true, "compatible": false }))?;
    anyhow::ensure!(result.get("stale").and_then(Value::as_bool) != Some(true), "Butler returned stale itch.io uploads");
    let uploads = match result.get("uploads") {
        Some(Value::Array(uploads)) => uploads.as_slice(),
        Some(Value::Null) => &[],
        _ => anyhow::bail!("Butler returned an invalid upload list"),
    };
    let installed: BTreeSet<i64> = caves_of(paths, game_id)?.into_iter().map(|cave| cave.upload_id).collect();
    let available: Vec<_> = uploads.iter().filter(|upload| id_of(upload).is_some_and(|id| !installed.contains(&id))).collect();
    Ok(json!({ "game": game, "uploads": [], "incompatibleUploads": available }))
}

fn missing_game_view(err: &anyhow::Error) -> bool {
    err.downcast_ref::<crate::butler::RpcError>()
        .is_some_and(|e| e.message.contains("(403)") && e.message.contains("api key does not permit `game:view`"))
}

#[cfg(test)]
#[test]
fn scoped_upload_fallback_requires_a_game_view_permission_error() {
    let denied = |message: &str| anyhow::Error::from(crate::butler::RpcError { code: -32603, message: message.into() });
    assert!(missing_game_view(&denied("itch.io API error (403): api key does not permit `game:view`")));
    assert!(!missing_game_view(&denied("itch.io API error (403): api key does not permit `game:view:uploads`")));
    assert!(!missing_game_view(&denied("itch.io API error (403): upload is not available to this account")));
}

/// The files that can still be installed, the best one for this PC first (network).
pub fn available(paths: &DataPaths, app_name: &str) -> Result<Vec<GameFile>> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let butler = Butler::locate_or_install(paths)?;
    let _profile = crate::user::profile_lock(paths)?;
    let (mut daemon, account) = library::signed_in_locked(paths, &butler)?;
    Ok(game_files(&candidates(&fetch_locked(paths, &mut daemon, game_id, account.profile_id)?, cfg!(windows))))
}

/// The installed files, the one Play starts first. Reads the database, runs nothing.
pub fn installed(paths: &DataPaths, app_name: &str) -> Result<Vec<InstalledFile>> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let caves = caves_of(paths, game_id)?;
    Ok(caves
        .into_iter()
        .enumerate()
        .map(|(i, c)| InstalledFile {
            system: if c.windows() { System::Windows } else { System::Linux },
            foreign: named_for_another_cpu(&c.file),
            name: if c.file.is_empty() {
                c.folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            } else {
                c.file
            },
            cave: c.id,
            size: c.size,
            folder: c.folder,
            main: i == 0,
        })
        .collect())
}

/// `itch_config/files.json`: what the user picked among the files of their games.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Picks {
    /// The install Play starts, by game id.
    #[serde(default)]
    main: BTreeMap<String, String>,
    /// Installs of a file the user chose over the suggested one: they get that file's new builds, never another file in its place.
    #[serde(default)]
    kept: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    local: BTreeMap<PathBuf, LocalProgram>,
    /// Managed installs of a dual-platform upload set to run with Wine, by cave ID.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    windows: BTreeSet<String>,
    #[serde(flatten)]
    extra: Extra,
}

impl Picks {
    pub(crate) fn is_local(&self, cave: &Cave) -> bool {
        self.local.contains_key(&cave.folder) || provenance::local_program(cave).is_some()
    }

    pub(crate) fn has_selected_program(&self, cave: &Cave) -> bool {
        self.local_program(cave).is_some_and(|local| local.relative.is_some())
    }

    fn local_program(&self, cave: &Cave) -> Option<LocalProgram> {
        provenance::local_program(cave).or_else(|| self.local.get(&cave.folder).cloned())
    }

    pub(crate) fn read(paths: &DataPaths) -> Self {
        let file = picks_file(paths);
        json_store::read(&file).unwrap_or_else(|err| {
            log::warn!("{}: {err:#}", file.display());
            Self::default()
        })
    }

    pub(crate) fn keeps(&self, cave: &str) -> bool {
        self.kept.contains(cave)
    }
}

fn picks_file(paths: &DataPaths) -> PathBuf {
    paths.itch_db().with_file_name("files.json")
}

/// `caves` with the install Play starts first of its game's.
pub(crate) fn main_first(mut caves: Vec<Cave>, picks: &Picks) -> Vec<Cave> {
    for cave in &mut caves {
        if picks.windows.contains(&cave.id) {
            cave.tagged_windows = Some(true);
            if cave.program.as_ref().is_some_and(|program| !program.windows) {
                // Butler configures managed installs for the host. The library will look for the Windows executable.
                cave.program = None;
            }
        }
        let Some(local) = picks.local_program(cave) else { continue };
        cave.tagged_windows = Some(local.windows);
        let selected = local.relative.as_deref().and_then(|relative| {
            let relative = archive::safe_relative(relative.to_str()?).ok()?;
            let folder = cave.folder.canonicalize().ok()?;
            let path = folder.join(relative).canonicalize().ok()?;
            (path.starts_with(&folder) && path.is_file()).then_some(path)
        });
        if let Some(path) = selected {
            cave.program = Some(db::Program { path, windows: local.windows });
        } else if local.relative.is_some() || cave.program.as_ref().is_some_and(|p| p.windows != local.windows) {
            cave.program = None;
        }
    }
    caves.sort_by_key(|c| (c.game_id, picks.main.get(&c.game_id.to_string()) != Some(&c.id)));
    caves
}

/// The installs of a game, the one Play starts first.
pub(crate) fn caves_of(paths: &DataPaths, game_id: i64) -> Result<Vec<Cave>> {
    let Some(conn) = db::open(paths)? else { return Ok(Vec::new()) };
    let caves = db::caves(&conn)?.into_iter().filter(|c| c.game_id == game_id).collect();
    Ok(main_first(caves, &Picks::read(paths)))
}

/// Play starts the install `cave` of the game from now on.
pub fn set_main(paths: &DataPaths, app_name: &str, cave: &str) -> Result<()> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    anyhow::ensure!(caves_of(paths, game_id)?.iter().any(|c| c.id == cave), tr!("The game is not installed"));
    pick(paths, game_id, cave, false, false)?;
    library::write_library(paths)?;
    Ok(())
}

/// Legacy picks are still read and cleaned up. New installs record their source in the folder.
#[cfg(test)]
pub(crate) fn save_local(paths: &DataPaths, folder: &Path, relative: Option<PathBuf>, windows: bool) -> Result<()> {
    json_store::update::<Picks, _>(&picks_file(paths), |picks| {
        picks.local.insert(folder.to_owned(), LocalProgram { relative, windows });
        Ok(())
    })
}

/// Saves `cave` as the install Play starts and keeps a chosen upload or runtime across updates.
pub(crate) fn pick(paths: &DataPaths, game_id: i64, cave: &str, kept: bool, windows: bool) -> Result<()> {
    json_store::update::<Picks, _>(&picks_file(paths), |picks| {
        picks.main.insert(game_id.to_string(), cave.to_string());
        if kept || windows {
            picks.kept.insert(cave.to_string());
        }
        if windows {
            picks.windows.insert(cave.to_string());
        }
        Ok(())
    })
}

/// Drops what was picked for installs that are gone.
pub(crate) fn unpick(paths: &DataPaths, caves: &[Cave]) {
    if !picks_file(paths).exists() {
        return;
    }
    let gone = |id: &String| caves.iter().any(|c| c.id == *id);
    let saved = json_store::update::<Picks, _>(&picks_file(paths), |picks| {
        picks.main.retain(|_, id| !gone(id));
        picks.kept.retain(|id| !gone(id));
        picks.local.retain(|folder, _| !caves.iter().any(|c| c.folder == *folder));
        picks.windows.retain(|id| !gone(id));
        Ok(())
    });
    if let Err(err) = saved {
        log::warn!("itch: saving the picked files: {err:#}");
    }
}

/// A newer download of an installed file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Update {
    pub game_id: i64,
    pub cave: String,
    pub upload: Value,
    pub build: Value,
}

/// The updates of `CheckUpdate`'s answer to install. A new build of the installed file always is one. A newer file of the game
/// is only butler's guess: not for a file the user chose, never one that is installed too, nor one for another processor.
pub(crate) fn updates(found: &Value, caves: &[Cave], picks: &Picks) -> Vec<Update> {
    let mut taken: BTreeSet<i64> = caves.iter().map(|c| c.upload_id).collect();
    let mut out = Vec::new();
    for update in found.get("updates").and_then(Value::as_array).into_iter().flatten() {
        let Some(cave) = caves.iter().find(|c| c.id == text(update, "caveId") && !picks.is_local(c)) else { continue };
        let choices = update.get("choices").and_then(Value::as_array).into_iter().flatten();
        let pick = choices
            .filter_map(|c| Some((id_of(c.get("upload")?)?, c)))
            .find(|(id, c)| *id == cave.upload_id || (!picks.keeps(&cave.id) && !taken.contains(id) && !foreign(&c["upload"])));
        let Some((id, choice)) = pick else { continue };
        taken.insert(id);
        out.push(Update { game_id: cave.game_id, cave: cave.id.clone(), upload: choice["upload"].clone(), build: choice["build"].clone() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(id: i64, filename: &str, platforms: Value) -> Value {
        json!({ "id": id, "filename": filename, "displayName": "", "type": "default", "size": 10, "platforms": platforms })
    }

    /// A Linux file itch.io looked into, with programs for `arches`.
    fn scanned(filename: &str, arches: &[&str]) -> Value {
        let mut u = upload(1, filename, json!({ "linux": "all" }));
        u["launchTargets"] = arches.iter().map(|a| json!({ "path": "g", "flavor": "linux", "arch": a })).collect();
        u
    }

    fn names(files: &[Value]) -> Vec<&str> {
        files.iter().map(|u| text(u, "filename")).collect()
    }

    fn cave(id: &str, upload_id: i64) -> Cave {
        Cave {
            id: id.into(),
            game_id: 10,
            upload_id,
            file: String::new(),
            folder: "/g".into(),
            program: None,
            tagged_windows: None,
            size: 0,
        }
    }

    #[test]
    fn browser_uploads_are_not_offered_as_linux_installs() {
        let browser = json!({"id": 1, "type": "html", "filename": "browser.zip"});
        let native = json!({"id": 2, "type": "default", "filename": "native.zip", "platforms": {"windows": "all"}});
        assert!(candidates(&json!({"uploads": [browser.clone()]}), false).is_empty());
        assert_eq!(candidates(&json!({"uploads": [browser], "incompatibleUploads": [native.clone()]}), false), [native]);
    }

    #[test]
    fn a_zip_matches_by_filename_or_by_the_only_compatible_upload() {
        let fixture = |id, filename, platform| game_file(&json!({"id": id, "filename": filename, "platforms": platform}), false).unwrap();
        let linux = fixture(1, "Linux.zip", json!({"linux": "all"}));
        let demo = fixture(2, "Demo.zip", json!({"linux": "all"}));
        let win = fixture(3, "Windows.zip", json!({"windows": "all"}));
        let arm = fixture(4, "game-arm64.zip", json!({"linux": "all"}));
        let files = [linux.clone(), demo, win.clone(), arm.clone()];
        assert_eq!(match_zip_upload(&files, System::Linux, Path::new("demo.ZIP")), Some(2));
        assert_eq!(match_zip_upload(&files, System::Windows, Path::new("renamed.zip")), Some(3));
        assert_eq!(match_zip_upload(&files, System::Linux, Path::new("renamed.zip")), None);
        assert_eq!(match_zip_upload(&[linux.clone(), win, arm], System::Linux, Path::new("renamed.zip")), Some(1));
        assert_eq!(
            match_zip_upload(&[linux, fixture(5, "Linux.zip", json!({"linux":"all"}))], System::Linux, Path::new("Linux.zip")),
            None
        );
    }

    #[test]
    fn upload_platforms_keep_dual_and_untagged_files_available() {
        let upload = |platforms| game_file(&json!({ "id": 1, "platforms": platforms }), false).unwrap();
        let dual = upload(json!({ "linux": "all", "windows": "all" }));
        assert!(dual.supports(System::Linux) && dual.supports(System::Windows));
        assert!(dual.download_supports(System::Linux) && dual.download_supports(System::Windows));
        assert_eq!(dual.download_system(), System::Linux);
        let untagged = upload(json!({}));
        assert!(untagged.supports(System::Linux) && untagged.supports(System::Windows));
        assert!(untagged.download_supports(System::Linux) && !untagged.download_supports(System::Windows));
        assert_eq!(untagged.download_system(), System::Linux);
        let windows = upload(json!({ "windows": "all" }));
        assert!(windows.supports(System::Windows) && !windows.supports(System::Linux));
        assert!(windows.download_supports(System::Windows) && !windows.download_supports(System::Linux));
        assert_eq!(windows.download_system(), System::Windows);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_managed_windows_install_overrides_the_native_verdict_and_keeps_updates() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let mut cave = cave("dual", 21);
        cave.folder = dir.path().join("game");
        cave.program = Some(db::Program { path: cave.folder.join("game.sh"), windows: false });
        pick(&paths, cave.game_id, &cave.id, false, true).unwrap();

        let picks = Picks::read(&paths);
        let installed = main_first(vec![cave], &picks).pop().unwrap();
        assert!(installed.windows());
        assert!(installed.program.is_none());
        assert!(!picks.is_local(&installed));
        let found = json!({"updates": [{"caveId": "dual", "choices": [{"upload": {"id": 22}}, {"upload": {"id": 21}}]}]});
        let updates = updates(&found, std::slice::from_ref(&installed), &picks);
        assert_eq!(updates[0].upload["id"], 21);

        unpick(&paths, &[installed]);
        assert!(!Picks::read(&paths).windows.contains("dual"));
    }

    #[test]
    fn a_zip_program_is_saved_for_its_installation_only() {
        let folder = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(folder.path());
        let local_folder = folder.path().join("local");
        std::fs::create_dir(&local_folder).unwrap();
        std::fs::write(local_folder.join("Game.exe"), b"fixture").unwrap();
        save_local(&paths, &local_folder, Some(PathBuf::from("Game.exe")), true).unwrap();
        pick(&paths, 51, "local", true, false).unwrap();
        let picks = Picks::read(&paths);
        let cave = |id: &str| Cave {
            id: id.into(),
            game_id: 51,
            upload_id: 21,
            file: "Game.zip".into(),
            folder: folder.path().join(id),
            program: None,
            tagged_windows: None,
            size: 0,
        };
        let caves = main_first(vec![cave("download"), cave("local")], &picks);
        assert_eq!(caves[0].id, "local");
        assert_eq!(caves[0].program.as_ref().unwrap().path.file_name().unwrap(), "Game.exe");
        assert!(caves[0].windows());
        assert!(picks.is_local(&caves[0]));
        assert!(caves[1].program.is_none());
        assert!(!picks.is_local(&caves[1]));
        std::fs::remove_file(local_folder.join("Game.exe")).unwrap();
        let after = main_first(vec![cave("local")], &picks);
        assert!(picks.has_selected_program(&after[0]));
        assert!(after[0].program.is_none());
    }

    #[test]
    fn the_files_of_tic_80_suggest_the_one_for_this_pc() {
        let linux = || json!({ "linux": "all" });
        // As butler answers on Linux without Wine: the ARM file first, as it is on the game's page.
        let found = json!({
            "uploads": [upload(2, "tic80-linux-arm64-pro", linux()), upload(4, "tic80-linux-pro", linux()), upload(7, "tic80-1.1.2837-linux-pro", linux())],
            "incompatibleUploads": [
                upload(1, "tic80-win-pro.exe", json!({ "windows": "all" })),
                upload(3, "tic80-linux-pro.deb", linux()),
                upload(5, "tic80-mac-pro.zip", json!({ "osx": "all" })),
                upload(6, "tic80-android-pro.apk", json!({})),
            ],
        });
        let on_linux = candidates(&found, false);
        assert_eq!(names(&on_linux), ["tic80-linux-pro", "tic80-1.1.2837-linux-pro", "tic80-win-pro.exe", "tic80-linux-arm64-pro"]);
        assert_eq!(names(&candidates(&found, true)), ["tic80-win-pro.exe"]);
        let file = game_file(&on_linux[3], false).unwrap();
        assert_eq!((file.id, file.name.as_str(), file.system, file.foreign), (2, "tic80-linux-arm64-pro", Some(System::Linux), true));
    }

    #[test]
    fn full_tagged_and_native_files_come_first() {
        let mut demo = upload(1, "demo.zip", json!({ "linux": "all" }));
        demo["demo"] = json!(true);
        let mut soundtrack = upload(5, "ost.zip", json!({}));
        soundtrack["type"] = json!("soundtrack");
        let found = json!({ "uploads": [
            upload(2, "game-win.zip", json!({ "windows": "all" })),
            demo,
            soundtrack.clone(),
            upload(3, "extras.zip", json!({})),
            scanned("game.zip", &["386"]),
            scanned("game64.zip", &["amd64"]),
        ]});
        assert_eq!(names(&candidates(&found, false)), ["game64.zip", "game.zip", "game-win.zip", "demo.zip", "extras.zip"]);
        // Nothing else to install: what butler has.
        assert_eq!(names(&candidates(&json!({ "uploads": [soundtrack] }), false)), ["ost.zip"]);
        assert!(candidates(&json!({ "game": {} }), false).is_empty());
    }

    #[test]
    fn a_file_for_another_processor_is_told_by_its_programs_then_its_name() {
        for name in ["game-linux-arm64.zip", "Game_aarch64.tar.gz", "gamelinuxarm64", "pi-armhf.zip", "game-armv7l", "win-arm64.zip"] {
            assert!(named_for_another_cpu(name), "{name}");
        }
        for name in ["game-linux.zip", "Charm64.zip", "strong-arm.zip", "armada.zip", "game-x64-arm64.zip", "linux-x86_64"] {
            assert!(!named_for_another_cpu(name), "{name}");
        }
        assert!(foreign(&scanned("game.zip", &["arm64"])));
        assert!(!foreign(&scanned("game.zip", &["arm64", "amd64"])));
        assert!(!foreign(&scanned("game-arm64.zip", &["386"])), "what is in it over its name");
        assert!(foreign(&scanned("game-arm64.zip", &[])));
    }

    #[test]
    fn an_update_never_takes_the_place_of_a_file_the_user_chose() {
        let choice = |id: i64, name: &str| json!({ "upload": upload(id, name, json!({ "linux": "all" })), "build": null, "confidence": 1 });
        let update = |cave: &str, choices: Vec<Value>| json!({ "updates": [{ "caveId": cave, "game": { "id": 10 }, "choices": choices }] });
        let ids = |found: &Value, caves: &[Cave], picks: &Picks| {
            updates(found, caves, picks).iter().map(|u| (u.cave.clone(), id_of(&u.upload).unwrap())).collect::<Vec<_>>()
        };
        let caves = [cave("a", 1), cave("b", 2)];
        let none = Picks::default();
        let kept = Picks { kept: ["a".to_string()].into(), ..Default::default() };

        let newer = update("a", vec![choice(8, "game-arm64"), choice(2, "game-2"), choice(9, "game-3")]);
        assert_eq!(ids(&newer, &caves, &none), [("a".to_string(), 9)], "neither ARM nor the one installed as b");
        assert!(ids(&newer, &caves, &kept).is_empty());
        let same_file = update("a", vec![choice(1, "game")]);
        assert_eq!(ids(&same_file, &caves, &kept), [("a".to_string(), 1)], "its own new build");
        assert!(ids(&update("gone", vec![choice(9, "x")]), &caves, &none).is_empty());

        let both = json!({ "updates": [
            { "caveId": "a", "choices": [choice(9, "game-3")] },
            { "caveId": "b", "choices": [choice(9, "game-3")] },
        ]});
        assert_eq!(ids(&both, &caves, &none), [("a".to_string(), 9)], "one file, one install");
    }

    #[test]
    fn play_starts_the_picked_install_else_the_last_one() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.itch_db().parent().unwrap()).unwrap();
        let order =
            |picks: &Picks| main_first(vec![cave("new", 1), cave("old", 2)], picks).iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        assert_eq!(order(&Picks::read(&paths)), ["new", "old"]);
        pick(&paths, 10, "old", true, false).unwrap();
        let picks = Picks::read(&paths);
        assert_eq!(order(&picks), ["old", "new"]);
        assert!(picks.keeps("old") && !picks.keeps("new"));
        unpick(&paths, &[cave("old", 2)]);
        let picks = Picks::read(&paths);
        assert_eq!(order(&picks), ["new", "old"]);
        assert!(!picks.keeps("old"));
    }
}
