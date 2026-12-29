//! Playnite 10's Backup.cs writes library\*.db, libraryfiles\… and
//! extensiondata\… separately. Read just the members the library references.
//! Neither ZIP paths nor database paths ever become paths on the host.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::{ensure, Context, Result};
use heronite_data::launchers::Launcher;
use heronite_data::DataPaths;
use heronite_metadata::providers::PLAYNITE_IMAGE_MAX_BYTES;
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use super::{activity, library, library_game};
use crate::{collection, litedb, Game, Include, Report};

const MIB: u64 = 1024 * 1024;
const MAX_GAMES_DB: u64 = 512 * MIB;
const MAX_NAMES_DB: u64 = 64 * MIB;
const MAX_ACTIVITY: u64 = 32 * MIB;
const MAX_ENTRIES: usize = 500_000;
const MAX_TOTAL: u64 = 32 * 1024 * MIB;

/// A read-only preview. The open file stays with the preview until the user
/// confirms or cancels. No pictures or extension data are read before then.
pub struct Backup {
    files: Files,
    games: Vec<Game>,
}

impl Backup {
    pub fn open(path: &Path) -> Result<Self> {
        let mut files = Files::open(path)?;
        let db = files.database("games.db", MAX_GAMES_DB)?.context("missing Playnite library/games.db")?;
        let docs = litedb::documents(&db).context("reading Playnite games.db")?;
        drop(db);
        let names = library::Names::from_files(|name| files.database(name, MAX_NAMES_DB))?;
        let mut games: Vec<_> = docs.into_iter().filter_map(|d| library_game(&d, &names)).collect();
        let mut seen = HashSet::new();
        for game in &games {
            let id = &game.id;
            ensure!(
                !id.is_empty() && id.len() <= 64 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
                "invalid Playnite game ID"
            );
            ensure!(seen.insert(id), "duplicate Playnite game ID");
        }
        games.sort_by_cached_key(|g| g.title.to_lowercase());
        Ok(Self { files, games })
    }

    /// Installation and store filters refer to the original Playnite library.
    pub fn count(&self, include: Include) -> usize {
        self.games.iter().filter(|g| include.takes(g)).count()
    }

    /// Don't offer games the user explicitly removed from the Collection.
    pub fn skip_removed(&mut self, removed: &BTreeSet<String>) {
        if !removed.is_empty() {
            self.games.retain(|g| !removed.contains(&collection::app_name(Launcher::Playnite, &g.id)));
        }
    }

    pub fn import(mut self, paths: &DataPaths, removed: &BTreeSet<String>, include: Include) -> Result<Report> {
        self.skip_removed(removed);
        self.games.retain(|g| include.takes(g));
        if self.games.is_empty() {
            return Ok(Report::default());
        }
        // Stage beside metadata-art so its normal hard links survive cleanup
        // without making a second copy of a large artwork collection.
        std::fs::create_dir_all(paths.local_library())?;
        let stage = tempfile::Builder::new().prefix(".playnite-").tempdir_in(paths.local_library())?;
        for game in &mut self.games {
            game.not_installed = true;
            if let Some(bytes) = self.files.activity(&game.id)? {
                game.sessions = activity::sessions(&bytes, &game.id);
            }
            let t = game.transfer.as_mut().expect("Playnite game");
            t.library = stage.path().to_owned();
            t.details.backup_images = true;
            t.details.cover_image = self.files.picture(stage.path(), t.details.cover_image.as_deref())?;
            t.details.background_image = self.files.picture(stage.path(), t.details.background_image.as_deref())?;
            t.details.links.retain(|link| heronite_metadata::images::is_remote_image(Some(link)));
        }
        // Free the archive index before loading the current Collection.
        drop(self.files);
        collection::import_playnite_backup(paths, &self.games)
    }
}

struct Files {
    zip: ZipArchive<BufReader<File>>,
    index: HashMap<String, usize>,
    root: String,
    library: String,
    left: u64,
}

/// Windows paths in a .NET ZIP may use either separator, even on Linux.
fn key(name: &str) -> Option<String> {
    let name = name.replace('\\', "/").to_lowercase();
    if name.contains([':', '\0']) || name.split('/').any(|p| matches!(p, "" | "." | "..")) {
        return None;
    }
    Some(name)
}

impl Files {
    fn open(path: &Path) -> Result<Self> {
        let zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
        ensure!(zip.len() <= MAX_ENTRIES, "too many entries in Playnite ZIP");
        ensure!(!zip.has_duplicate_names(), "duplicate entries in Playnite ZIP");
        let mut index = HashMap::new();
        let mut library = None;
        for i in 0..zip.len() {
            let file = zip.by_index_data(i)?;
            if file.is_dir() {
                continue;
            }
            let name = key(&file.name()?).context("unsafe path in Playnite ZIP")?;
            if name.starts_with("__macosx/") {
                continue;
            }
            ensure!(file.is_file() && !file.encrypted(), "link or encrypted file in Playnite ZIP");
            if let Some(dir) = name.strip_suffix("games.db").filter(|s| s.is_empty() || *s == "library/" || s.ends_with("/library/")) {
                ensure!(library.replace(dir.to_owned()).is_none(), "multiple Playnite libraries in ZIP");
            }
            ensure!(index.insert(name, i).is_none(), "ambiguous file name in Playnite ZIP");
        }
        let library = library.context("missing Playnite library/games.db")?;
        let root = library.strip_suffix("library/").unwrap_or_default().to_owned();
        Ok(Self { zip, index, root, library, left: MAX_TOTAL })
    }

    fn read(&mut self, name: &str, max: u64) -> Result<Option<Vec<u8>>> {
        let Some(&i) = self.index.get(name) else { return Ok(None) };
        let file = self.zip.by_index(i)?;
        let size = file.size();
        ensure!(size <= max && size <= self.left, "Playnite ZIP exceeds the import size limit");
        let mut bytes = Vec::new();
        file.take(size + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "incorrect file size in Playnite ZIP");
        self.left -= size;
        Ok(Some(bytes))
    }

    fn database(&mut self, name: &str, max: u64) -> Result<Option<Vec<u8>>> {
        self.read(&format!("{}{name}", self.library), max)
    }

    fn activity(&mut self, id: &str) -> Result<Option<Vec<u8>>> {
        for folder in ["extensiondata", "extensionsdata"] {
            let path = format!("{}{folder}/{}/gameactivity/{id}.json", self.root, activity::ADD_ON);
            if let Some(bytes) = self.read(&path, MAX_ACTIVITY)? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }

    fn picture(&mut self, stage: &Path, value: Option<&str>) -> Result<Option<String>> {
        let Some(value) = value else { return Ok(None) };
        if heronite_metadata::images::is_remote_image(Some(value)) {
            return Ok(Some(value.to_owned()));
        }
        let Some(name) = key(value) else { return Ok(None) };
        let relative = name.strip_prefix("{playnitedir}/").unwrap_or(&name);
        let relative = relative.strip_prefix("library/files/").or_else(|| relative.strip_prefix("files/")).unwrap_or(relative);
        for path in [format!("{}libraryfiles/{relative}", self.root), format!("{}files/{relative}", self.library)] {
            let Some(&i) = self.index.get(&path) else { continue };
            if self.zip.by_index_data(i)?.size() > PLAYNITE_IMAGE_MAX_BYTES {
                continue;
            }
            let Some(bytes) = self.read(&path, PLAYNITE_IMAGE_MAX_BYTES)? else { continue };
            let Some(ext) = heronite_metadata::util::sniff_image_ext(&bytes, true) else { continue };
            let file = format!("{:x}.{ext}", Sha256::digest(&bytes));
            let dest = stage.join(&file);
            if !dest.exists() {
                std::fs::write(dest, bytes)?;
            }
            return Ok(Some(file));
        }
        Ok(None)
    }
}
