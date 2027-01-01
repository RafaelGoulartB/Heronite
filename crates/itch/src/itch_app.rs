//! Read the itch app's install receipts without taking ownership of its games.
//! Butler's Install.Locations.Scan also contacts itch.io, rewrites receipts and
//! makes the imports targets for updates and uninstalls in our own database.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use flate2::read::GzDecoder;
use heronite_data::install_health::{is_path_storage_unavailable, MountCache, Mounts};
use heronite_data::install_origins::{canonicalize_prefix, is_within};
use heronite_data::models::{Extra, GameInfo};
use heronite_data::scan_folder::{self, Kind, LaunchTarget};
use heronite_data::scan_hidden::path_key;
use heronite_data::store_libraries::Source;
use heronite_data::{json_store, DataPaths};
use heronite_i18n::tr;
use heronite_launch::itch_launcher::{self, Mark};
use heronite_launch::settings::GlobalSettings;
use heronite_launch::store_launcher::StoreLauncher;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::{self, Cave, Owned, Program};
use crate::{files, library};

const MAX_RECEIPT: u64 = 8 << 20;
const LINK: &str = "itch-app:";

/// The game has at least one file that Heronite must leave to the itch app.
pub fn has_links(game: &GameInfo) -> bool {
    game.runner == "itch" && game.extra.as_ref().and_then(|e| e.get("itchApp")).and_then(Value::as_bool) == Some(true)
}

/// Whether this installation id represents a link to the itch app.
pub fn linked(id: &str) -> bool {
    id.starts_with(LINK)
}

#[derive(Default, Serialize, Deserialize)]
struct Links {
    #[serde(default)]
    installs: Vec<Install>,
    #[serde(flatten)]
    extra: Extra,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Install {
    game: Owned,
    folder: PathBuf,
    program: Program,
    upload: i64,
    file: String,
    size: u64,
}

fn link_id(path: &Path) -> String {
    format!("{LINK}{}", path_key(&path.to_string_lossy()))
}

impl Install {
    fn id(&self) -> String {
        link_id(&self.folder)
    }

    // An unmounted drive can leave an empty, readable directory behind.
    // Remember each games folder separately: two versions may be on different disks.
    fn offline(&self, mounts: &Mounts, cache: &MountCache) -> bool {
        self.folder
            .parent()
            .is_none_or(|root| !root.is_dir() || is_path_storage_unavailable(&self.folder, cache.get(&link_id(root)), mounts))
    }

    fn into_cave(self) -> (Owned, Cave) {
        let cave = Cave {
            id: self.id(),
            game_id: self.game.id,
            upload_id: self.upload,
            file: self.file,
            folder: self.folder,
            tagged_windows: None,
            program: Some(self.program),
            size: self.size,
        };
        (self.game, cave)
    }
}

fn links_file(paths: &DataPaths) -> PathBuf {
    paths.itch_db().with_file_name("linked.json")
}

// Keep the configured path for display and for the rest of the app. Only
// resolve aliases (including Windows short names) when comparing folders.
pub(crate) fn folder_key(folder: &Path) -> String {
    path_key(&canonicalize_prefix(folder).to_string_lossy())
}

/// Only Play and the library see these installations. Operations that change
/// files always get their cave ids directly from Heronite's butler database.
pub(crate) fn installs(paths: &DataPaths, managed: &[Cave]) -> Result<impl Iterator<Item = (Owned, Cave)>> {
    let links: Links = json_store::read(&links_file(paths))?;
    // Heronite may have installed a game in a previously linked folder.
    let taken: HashSet<_> = managed.iter().filter(|_| !links.installs.is_empty()).map(|c| folder_key(&c.folder)).collect();
    Ok(links.installs.into_iter().filter(move |i| taken.is_empty() || !taken.contains(&folder_key(&i.folder))).map(Install::into_cave))
}

/// Forget the association only. It can be restored by scanning again.
pub fn unlink(paths: &DataPaths, app_name: &str, id: &str) -> Result<()> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let gone = json_store::update::<Links, _>(&links_file(paths), |links| {
        let index = links.installs.iter().position(|i| i.game.id == game_id && i.id() == id).context(tr!("The game is not installed"))?;
        Ok(links.installs.remove(index))
    })?;
    let (_, gone) = gone.into_cave();
    files::unpick(paths, std::slice::from_ref(&gone));
    library::after_unlink(paths, app_name, &gone.folder)
}

/// The default folder may not exist until the first download. In particular,
/// re-enabling reading should still restore links from other folders.
pub fn scan_if_available(paths: &DataPaths, root: &Path) -> Result<usize> {
    if root.is_dir() {
        return scan(paths, root);
    }
    if links_file(paths).is_file() && Source::Itch.enabled(paths) {
        library::write_library(paths)?;
    }
    Ok(0)
}

/// A scan may catch the itch app rewriting a receipt or replacing a program.
/// Only keep a missing program when the receipt still names the same game.
#[derive(Debug)]
enum Incomplete {
    Unreadable,
    NoProgram(i64),
}

impl Incomplete {
    fn keep(&self, old: &Install) -> bool {
        match self {
            Self::Unreadable => true,
            Self::NoProgram(id) => old.game.id == *id && !old.program.path.exists(),
        }
    }
}

/// Reconcile only the folder the user chose. Changing the destination of new
/// downloads leaves games on other drives linked. Returns the number of games
/// found here, including ones that were already linked.
pub fn scan(paths: &DataPaths, root: &Path) -> Result<usize> {
    if !Source::Itch.enabled(paths) {
        return Ok(0);
    }
    ensure!(root.is_absolute() && root.is_dir(), tr!("This folder does not exist."));
    let entries = fs::read_dir(root)?;
    let taken: HashSet<_> = butlers(paths)?.iter().map(|c| folder_key(&c.folder)).collect();
    let file = links_file(paths);
    let count = json_store::update_if_changed::<Links, _>(&file, |links| {
        let mut found = Vec::new();
        let mut incomplete = HashMap::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() || entry.file_name().eq_ignore_ascii_case("downloads") {
                continue;
            }
            let folder = entry.path();
            if folder.to_str().is_none() || (!taken.is_empty() && taken.contains(&folder_key(&folder))) {
                continue;
            }
            match read_install(&folder) {
                Ok(Some(install)) => found.push(install),
                Ok(None) => {}
                Err(reason) => {
                    incomplete.insert(folder_key(&folder), reason);
                }
            }
        }
        if !Source::Itch.enabled(paths) {
            return Ok(0);
        }
        let count = found.iter().map(|i| i.game.id).collect::<HashSet<_>>().len();
        let key = folder_key(root);
        if links.installs.is_empty() && found.is_empty() {
            return Ok(0);
        }
        let mounts = Mounts::current();
        let mut cache = MountCache::load(paths);
        links.installs.retain(|i| {
            i.folder.parent().is_none_or(|p| folder_key(p) != key)
                || (!incomplete.is_empty() && incomplete.get(&folder_key(&i.folder)).is_some_and(|reason| reason.keep(i)))
                || (found.is_empty() && i.offline(&mounts, &cache))
        });
        if !found.is_empty() {
            cache.observe(&link_id(root), root, &mounts);
            cache.save(paths);
        }
        links.installs.extend(found);
        links.installs.sort_by(|a, b| a.folder.cmp(&b.folder));
        Ok(count)
    })?;
    if file.is_file() && Source::Itch.enabled(paths) {
        library::write_library(paths)?;
    }
    Ok(count)
}

/// The copies the itch app has in its own database, when it is chosen in place of butler.
pub(crate) struct Listed {
    /// The game and the upload of each folder. `None`: the list could not be read, and the receipts are believed.
    folders: Option<HashMap<String, (i64, i64)>>,
}

impl Listed {
    pub(crate) fn of(paths: &DataPaths) -> Option<Self> {
        if !StoreLauncher::Itch.selected(&GlobalSettings::load(paths)) {
            return None;
        }
        Some(itch_launcher::database().map_or(Self { folders: Some(HashMap::new()) }, |db| Self::read(&db)))
    }

    pub(crate) fn read(db: &Path) -> Self {
        let caves = db::open_file(db).and_then(|conn| db::caves(&conn));
        let caves = caves.inspect_err(|err| log::warn!("itch: reading {}: {err:#}", db.display()));
        Self { folders: caves.ok().map(|list| list.into_iter().map(|c| (folder_key(&c.folder), (c.game_id, c.upload_id))).collect()) }
    }

    /// Whether the app's list has the folder of `cave`. It wins over a record of Heronite's, left by a
    /// copy deleted by hand before the app installed a game (this one or another) in its place.
    fn has_folder(&self, cave: &Cave) -> bool {
        self.folders.as_ref().is_some_and(|list| list.contains_key(&folder_key(&cave.folder)))
    }

    fn has(&self, cave: &Cave) -> bool {
        linked(&cave.id) && (self.folders.is_none() || self.has_folder(cave))
    }

    /// Takes the records of butler's that are not its copies any more out of `caves`.
    pub(crate) fn leave_butlers(&self, caves: &mut Vec<Cave>) {
        caves.retain(|c| !self.has_folder(c));
    }

    /// `main`: the copy Play starts; `others`: the game's other ones.
    pub(crate) fn mark(&self, main: &Cave, others: &[Cave]) -> Option<Mark> {
        if !self.has(main) {
            return None;
        }
        let own = self.folders.as_ref().and_then(|list| list.get(&folder_key(&main.folder)));
        let copies = self.folders.iter().flatten().filter(|(_, (game, _))| *game == main.game_id).count();
        Some(Mark {
            alone: others.iter().all(|c| self.has(c)),
            upload: own.map(|(_, upload)| *upload).filter(|upload| copies > 1 && *upload > 0),
        })
    }
}

/// The copies in butler's database, to show: without the ones in a folder of the chosen itch app.
pub(crate) fn butlers(paths: &DataPaths) -> Result<Vec<Cave>> {
    let mut caves = db::all_caves(paths)?;
    if let Some(app) = (!caves.is_empty()).then(|| Listed::of(paths)).flatten() {
        app.leave_butlers(&mut caves);
    }
    Ok(caves)
}

/// The same, to change or delete: fails when the app's list cannot tell which ones are its own.
pub(crate) fn butlers_to_change(paths: &DataPaths) -> Result<Vec<Cave>> {
    let mut caves = db::all_caves(paths)?;
    let chosen = !caves.is_empty() && StoreLauncher::Itch.selected(&GlobalSettings::load(paths));
    if let Some(db) = chosen.then(itch_launcher::database).flatten() {
        leave_known(&mut caves, &db)?;
    }
    Ok(caves)
}

fn leave_known(caves: &mut Vec<Cave>, db: &Path) -> Result<()> {
    let app = Listed::read(db);
    ensure!(app.folders.is_some(), tr!("The itch app's list of installed games could not be read. Try again."));
    app.leave_butlers(caves);
    Ok(())
}

/// Whether the itch app has a game in `folder` or inside it; `None`: it cannot tell.
pub fn owns_folder(folder: &str) -> Option<bool> {
    let Some(db) = itch_launcher::database() else { return Some(false) };
    owns_folder_in(&db, folder)
}

fn owns_folder_in(db: &Path, folder: &str) -> Option<bool> {
    Some(apps_caves(db)?.iter().any(|c| is_within(&c.folder.to_string_lossy(), folder)))
}

/// Whether the itch app has `app_name` installed, wherever it is: its file `upload`, when one was chosen.
pub fn has_installed(app_name: &str, upload: Option<i64>) -> bool {
    itch_launcher::database().is_some_and(|db| has_installed_in(&db, app_name, upload))
}

fn has_installed_in(db: &Path, app_name: &str, upload: Option<i64>) -> bool {
    let same = |c: &Cave| c.game_id.to_string() == app_name && upload.is_none_or(|id| id == c.upload_id);
    apps_caves(db).is_some_and(|list| list.iter().any(same))
}

fn apps_caves(db: &Path) -> Option<Vec<Cave>> {
    db::open_file(db).and_then(|conn| db::caves(&conn)).ok()
}

/// What [`follow_app`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Followed {
    pub added: usize,
    /// A game was updated or removed by the app.
    pub changed: bool,
    /// A game could not be added: its drive is disconnected, or its receipt or its program is not
    /// there yet. What is no game to start here waits too, which only costs reading the list again.
    pub waiting: bool,
}

/// Adds the games the itch app has in its database `db`, wherever it installed them, and follows its
/// updates and removals. `rewrite`: the library is written again even when none of them changed.
pub fn follow_app(paths: &DataPaths, db: &Path, rewrite: bool) -> Result<Followed> {
    if !Source::Itch.enabled(paths) {
        return Ok(Followed::default());
    }
    let caves = db::caves(&db::open_file(db)?)?;
    // First: the app may have put another game in the folder of one it removed.
    let mut done = Followed { changed: follow_links(paths)?, ..Default::default() };
    done.added = json_store::update_if_changed::<Links, _>(&links_file(paths), |links| {
        let known: HashMap<_, _> = links.installs.iter().map(|i| (folder_key(&i.folder), i.game.id)).collect();
        let mut added = 0;
        for cave in caves.iter().filter(|c| c.folder.to_str().is_some()) {
            if let Some(game) = known.get(&folder_key(&cave.folder)) {
                // Another game's link stays while the receipt of this one cannot be read.
                done.waiting |= *game != cave.game_id;
                continue;
            }
            match read_install(&cave.folder) {
                Ok(Some(install)) if install.game.id == cave.game_id => {
                    links.installs.push(install);
                    added += 1;
                }
                _ => done.waiting = true,
            }
        }
        links.installs.sort_by(|a, b| a.folder.cmp(&b.folder));
        Ok(added)
    })?;
    if rewrite || done.changed || done.added > 0 {
        library::write_library(paths)?;
    }
    Ok(done)
}

/// Follow updates and removals by the itch app without re-importing a game
/// the user unlinked. An offline drive or unreadable receipt can wait.
pub fn refresh(paths: &DataPaths) -> Result<bool> {
    let changed = follow_links(paths)?;
    if changed && Source::Itch.enabled(paths) {
        library::write_library(paths)?;
    }
    Ok(changed)
}

fn follow_links(paths: &DataPaths) -> Result<bool> {
    let file = links_file(paths);
    if !file.is_file() || !Source::Itch.enabled(paths) {
        return Ok(false);
    }
    json_store::update_if_changed::<Links, _>(&file, |links| {
        let mounts = Mounts::current();
        let mut cache = MountCache::load(paths);
        let mut online = HashSet::new();
        let mut changed = false;
        links.installs.retain_mut(|old| match read_install(&old.folder) {
            Ok(Some(new)) if new.game.id == old.game.id => {
                if let Some(root) = old.folder.parent() {
                    online.insert(root.to_owned());
                }
                changed |= *old != new;
                *old = new;
                true
            }
            Ok(None) if old.offline(&mounts, &cache) => true,
            Err(reason) if reason.keep(old) => true,
            _ => {
                changed = true;
                false
            }
        });
        for root in online {
            cache.observe(&link_id(&root), &root, &mounts);
        }
        cache.save(paths);
        Ok(changed)
    })
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Receipt {
    game: Value,
    upload: Value,
    // itch app releases before butler used a plain receipt with a cave.
    cave: Value,
    files: Option<Vec<String>>,
}

fn read_install(folder: &Path) -> Result<Option<Install>, Incomplete> {
    let receipt = read_receipt(folder).map_err(|err| {
        log::warn!("itch: reading the receipt in {}: {err:#}", folder.display());
        Incomplete::Unreadable
    })?;
    let Some(receipt) = receipt else { return Ok(None) };
    let Some(id) = receipt.game_id() else { return Ok(None) };
    receipt.install(folder, id).map(Some).ok_or(Incomplete::NoProgram(id))
}

fn read_receipt(folder: &Path) -> Result<Option<Receipt>> {
    let dir = folder.join(".itch");
    for path in [folder, &dir] {
        match path.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(None),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        }
    }
    for name in ["receipt.json.gz", "receipt.json"] {
        let path = dir.join(name);
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        ensure!(meta.is_file() && meta.len() <= MAX_RECEIPT, "not a regular receipt or too large");
        let file = File::open(path)?;
        let reader: Box<dyn Read> = if name.ends_with(".gz") { Box::new(GzDecoder::new(file)) } else { Box::new(file) };
        let mut bytes = Vec::new();
        reader.take(MAX_RECEIPT + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_RECEIPT as usize, "receipt too large");
        return Ok(Some(serde_json::from_slice(&bytes)?));
    }
    Ok(None)
}

fn text<'a>(obj: &'a Value, key: &str) -> &'a str {
    obj.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default()
}

// Receipts are local files. Never treat arbitrary URLs or file paths from
// them as covers to load or store links to open.
fn itch_url(raw: &str, domain: &str) -> String {
    let Ok(url) = url::Url::parse(raw) else { return String::new() };
    if url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|host| host == domain || host.ends_with(&format!(".{domain}")))
    {
        url.into()
    } else {
        String::new()
    }
}

// Upload scan reports contain every candidate, including redistributables
// and other architectures. Unlike a butler verdict, they are not ranked.
fn launch_target(target: &Value) -> LaunchTarget {
    let windows = target.get("windows_info").unwrap_or(&target["windowsInfo"]);
    if !text(target, "helper").is_empty()
        || !db::runs_here(text(target, "arch"))
        || !text(windows, "installerType").is_empty()
        || windows["uninstaller"] == true
    {
        return LaunchTarget::Skip;
    }
    match text(target, "flavor") {
        "windows" => LaunchTarget::Windows,
        "linux" if !cfg!(windows) => LaunchTarget::Linux,
        "script" if !cfg!(windows) => LaunchTarget::Script,
        _ => LaunchTarget::Skip,
    }
}

// Use only an author's relative play path as a hint. No URLs, commands,
// arguments or other actions from an installation's manifest are run.
fn play_actions(folder: &Path) -> Option<Vec<String>> {
    #[derive(Deserialize)]
    struct Manifest {
        actions: Vec<Action>,
    }
    #[derive(Deserialize)]
    struct Action {
        name: String,
        path: String,
        platform: Option<String>,
    }

    const LIMIT: u64 = 64 * 1024;
    let path = folder.join(".itch.toml");
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut raw = String::new();
    File::open(path).ok()?.take(LIMIT + 1).read_to_string(&mut raw).ok()?;
    if raw.len() > LIMIT as usize {
        return None;
    }
    let manifest: Manifest = toml::from_str(&raw).ok()?;
    let mut actions: Vec<_> = manifest
        .actions
        .into_iter()
        .filter(|a| a.name == "play")
        .filter_map(|action| {
            let priority = match action.platform.as_deref() {
                Some(os) if os == std::env::consts::OS => 0,
                None | Some("") => 1,
                Some("windows") => 2,
                _ => return None,
            };
            Some((priority, action.path))
        })
        .collect();
    actions.sort_by_key(|(priority, _)| *priority);
    Some(actions.into_iter().map(|(_, path)| path).collect())
}

impl Receipt {
    fn game_id(&self) -> Option<i64> {
        self.game["id"].as_i64().or_else(|| self.cave["gameId"].as_i64()).filter(|id| *id > 0)
    }

    fn install(&self, folder: &Path, id: i64) -> Option<Install> {
        if !matches!(text(&self.game, "classification"), "" | "game" | "tool")
            || !matches!(text(&self.upload, "type"), "" | "default")
            || files::foreign(&self.upload)
        {
            return None;
        }
        let targets: HashMap<_, _> = self.upload["launchTargets"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| (text(t, "path").trim_start_matches("./"), launch_target(t)))
            .filter(|(path, _)| !path.is_empty())
            .collect();
        let play = play_actions(folder).unwrap_or_default();
        let chosen = scan_folder::installed_program(folder, self.files.as_deref().unwrap_or_default(), &play, &targets)?;
        let windows = chosen.kind == Kind::Windows;
        let program = Program { path: chosen.path, windows };
        let title = text(&self.game, "title");
        let game = Owned {
            id,
            title: if title.is_empty() { scan_folder::title_from_name(folder, true) } else { title.to_owned() },
            url: itch_url(text(&self.game, "url"), "itch.io"),
            cover: itch_url(text(&self.game, "coverUrl"), "itch.zone"),
            short_text: text(&self.game, "shortText").to_owned(),
            windows,
            linux: !windows,
        };
        let file = [text(&self.upload, "displayName"), text(&self.upload, "filename")].into_iter().find(|f| !f.is_empty());
        Some(Install {
            game,
            folder: folder.to_owned(),
            program,
            upload: self.upload["id"].as_i64().or_else(|| self.cave["uploadId"].as_i64()).unwrap_or_default(),
            file: file.unwrap_or_default().to_owned(),
            size: self.upload["launchTargetsExtractedSize"].as_u64().unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests;
