//! Galaxy 2.0 and 2.1 use the same SQLite filename. LibraryReleases is
//! account-specific. GamePieces also holds the rest of the catalogue.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::time::SystemTime;

use anyhow::{ensure, Result};
use chrono::{DateTime, NaiveDateTime, SecondsFormat};
use heronite_data::{categories, ratings};
use rusqlite::{Connection, OpenFlags, Row};
use serde_json::Value;

use super::{local, Accounts, Details, Game, DATABASE};

const WAL_HEADER_BYTES: u64 = 32;

/// Opening even a read-only WAL database can create sidecars. Read a private
/// copy including committed WAL frames, letting SQLite rebuild its own index.
pub(super) struct Snapshot(tempfile::TempDir);

impl Snapshot {
    pub(super) fn open(&self) -> Result<Connection> {
        let db = Connection::open_with_flags(self.0.path().join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.pragma_update(None, "trusted_schema", false)?;
        let check: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        ensure!(check == "ok", "Inconsistent Galaxy database");
        Ok(db)
    }
}

/// On Windows an open writer may not update the modification time until
/// it closes. A WAL reset can reuse the same bytes with new header salts.
#[derive(PartialEq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    header: Vec<u8>,
}

fn stamp(path: &Path, bytes: u64) -> Result<Option<Stamp>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Expected a Galaxy database file");
    let mut header = Vec::new();
    file.take(bytes).read_to_end(&mut header)?;
    Ok(Some(Stamp { len: meta.len(), modified: meta.modified()?, header }))
}

pub(super) fn snapshot(path: &Path) -> Result<Snapshot> {
    let wal = path.with_file_name(format!("{DATABASE}-wal"));
    let journal = path.with_file_name(format!("{DATABASE}-journal"));
    let stamps = || -> Result<_> { Ok((stamp(path, 100)?, stamp(&wal, WAL_HEADER_BYTES)?, stamp(&journal, 8)?)) };
    for attempt in 0..3 {
        if attempt != 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let before = stamps()?;
        // PERSIST journals have a zeroed header after a commit. A hot
        // rollback journal requires recovery by Galaxy itself.
        if before.2.as_ref().is_some_and(|s| s.header.iter().any(|&byte| byte != 0)) {
            continue;
        }
        let temp = tempfile::tempdir()?;
        fs::copy(path, temp.path().join(DATABASE))?;
        if before.1.is_some() {
            let copy = fs::copy(&wal, temp.path().join(format!("{DATABASE}-wal")));
            if copy.as_ref().is_err_and(|e| e.kind() == ErrorKind::NotFound) {
                continue;
            }
            copy?;
        }
        if before == stamps()? {
            return Ok(Snapshot(temp));
        }
    }
    anyhow::bail!("Galaxy is updating its library")
}

pub(super) fn accounts(db: &Connection, requested: Option<i64>) -> Result<Accounts> {
    let mut rows = db.prepare("SELECT DISTINCT userId FROM LibraryReleases ORDER BY userId")?;
    let available = rows.query_map([], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let selected = match (requested, available.as_slice()) {
        (None, [only]) => Some(*only),
        (Some(user), _) if available.contains(&user) => Some(user),
        _ => None,
    };
    Ok(Accounts { available, selected })
}

struct Release {
    game: Game,
    details: Details,
}

type Library = BTreeMap<String, Release>;

/// All inputs to the query are fixed column and table names. Tables added by
/// particular client versions are optional, but SQL errors abort the snapshot
/// rather than making the next sync mark the whole library uninstalled.
fn owned(db: &Connection, user: i64) -> Result<Library> {
    let mut sql = String::from("SELECT DISTINCT l.releaseKey FROM LibraryReleases l WHERE l.userId = ?1");
    if db.table_exists(None, "LicensedReleases")? {
        sql.push_str(
            " AND COALESCE((SELECT c.isOwned FROM LicensedReleases c WHERE c.libraryId = l.id),
                           l.releaseKey GLOB 'generic_*') = 1",
        );
    }
    if db.table_exists(None, "ReleaseProperties")? {
        let invisible =
            if db.column_exists(None, "ReleaseProperties", "isVisibleInLibrary")? { " OR p.isVisibleInLibrary = 0" } else { "" };
        sql.push_str(&format!(
            " AND NOT EXISTS
            (SELECT 1 FROM ReleaseProperties p WHERE p.releaseKey = l.releaseKey AND (p.isDlc = 1{invisible}))"
        ));
    }
    let mut library = Library::new();
    let mut statement = db.prepare(&sql)?;
    for key in statement.query_map([user], |r| r.get::<_, String>(0))? {
        let key = key?;
        let Some((platform, _)) = heronite_data::launchers::galaxy_release(&key) else { continue };
        let game = Game {
            id: format!("{user}_{}", escaped_key(&key)),
            windows: true,
            not_installed: true,
            store: !matches!(platform, "gog" | "generic"),
            ..Default::default()
        };
        library.insert(key.clone(), Release { game, details: Details { release: key, ..Default::default() } });
    }
    Ok(library)
}

/// Collection names keep letters, digits and hyphens only besides '_'.
/// Avoid conflating e.g. an EA id containing dots with one containing '_'.
fn escaped_key(key: &str) -> String {
    key.replace('-', "--").replace('.', "-d").replace(':', "-c").replace('@', "-a")
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn date(value: &str) -> Option<String> {
    // SQLite's 'YYYY-MM-DD HH:MM:SS' is UTC in Galaxy.
    let at = if let Ok(seconds) = value.parse::<i64>() {
        if seconds >= 1_000_000_000_000 {
            DateTime::from_timestamp_millis(seconds)?
        } else {
            DateTime::from_timestamp(seconds, 0)?
        }
    } else if let Ok(at) = DateTime::parse_from_rfc3339(value) {
        at.to_utc()
    } else {
        NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f").ok()?.and_utc()
    };
    (at.timestamp() > 0).then(|| at.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn pieces(db: &Connection, user: i64, library: &mut Library) -> Result<()> {
    // IDs change across client builds. Original and shared titles are
    // fallbacks for the account's own (possibly renamed) title.
    let mut stmt = db.prepare(
        "SELECT g.releaseKey, t.type, g.value FROM GamePieces g
         JOIN LibraryReleases l ON l.releaseKey = g.releaseKey AND l.userId = ?1
         JOIN GamePieceTypes t ON t.id = g.gamePieceTypeId
         WHERE (g.userId = ?1 OR g.userId IS NULL)
           AND t.type IN ('title','originalTitle','myRating','summary','meta','dlcs')
         ORDER BY t.type = 'title', g.userId IS NOT NULL",
    )?;
    let mut rows = stmt.query([user])?;
    let mut dlcs = HashSet::new();
    while let Some(row) = rows.next()? {
        let key = row.get_ref(0)?.as_str()?;
        let Some(Release { game, details }) = library.get_mut(key) else { continue };
        let Ok(v) = serde_json::from_slice::<Value>(row.get_ref(2)?.as_bytes()?) else { continue };
        match row.get_ref(1)?.as_str()? {
            "title" | "originalTitle" => {
                if let Some(title) = text(&v["title"]) {
                    game.title = title;
                }
            }
            "myRating" => {
                game.rating = v["myRating"].as_f64().filter(|n| *n <= 5.).and_then(ratings::from_stars);
            }
            "summary" => details.description = text(&v["summary"]),
            "meta" => {
                let list = |name: &str| v[name].as_array().into_iter().flatten().filter_map(text).collect::<Vec<_>>();
                let developers = list("developers");
                details.developer = (!developers.is_empty()).then(|| developers.join(", "));
                details.genres = list("genres");
                details.release_date =
                    v["releaseDate"].as_i64().and_then(|s| DateTime::from_timestamp(s, 0)).map(|d| d.date_naive().to_string());
            }
            "dlcs" => dlcs.extend(v["dlcs"].as_array().into_iter().flatten().filter_map(text)),
            _ => {}
        }
    }
    library.retain(|key, _| !dlcs.contains(key));
    Ok(())
}

fn user_data(db: &Connection, user: i64, library: &mut Library) -> Result<()> {
    // Separate scans keep multiple tags from multiplying play times or covers.
    let mut read = |table: &str, sql: &str, apply: fn(&mut Release, &Row<'_>) -> Result<()>| -> Result<()> {
        if db.table_exists(None, table)? {
            let mut stmt = db.prepare(sql)?;
            let mut rows = stmt.query([user])?;
            while let Some(row) = rows.next()? {
                if let Some(game) = library.get_mut(row.get_ref(0)?.as_str()?) {
                    apply(game, row)?;
                }
            }
        }
        Ok(())
    };
    read("GameTimes", "SELECT releaseKey, minutesInGame FROM GameTimes WHERE userId = ?1", |r, row| {
        r.game.minutes = r.game.minutes.max(row.get::<_, f64>(1)?.round() as u64);
        Ok(())
    })?;
    read("LastPlayedDates", "SELECT gameReleaseKey, CAST(lastPlayedDate AS TEXT) FROM LastPlayedDates WHERE userId = ?1", |r, row| {
        r.game.last_played = row.get::<_, Option<String>>(1)?.as_deref().and_then(date);
        Ok(())
    })?;
    read("UserReleaseProperties", "SELECT releaseKey FROM UserReleaseProperties WHERE userId = ?1 AND isHidden = 1", |r, _| {
        r.details.hidden = true;
        Ok(())
    })?;
    if let Err(error) = read("UserReleaseTags", "SELECT releaseKey, tag FROM UserReleaseTags WHERE userId = ?1", |r, row| {
        if let Ok(tag) = categories::checked_name(row.get_ref(1)?.as_str()?) {
            r.details.tags.push(tag);
        }
        Ok(())
    }) {
        log::warn!("Reading Galaxy tags: {error:#}");
    }
    let added =
        if db.column_exists(None, "ProductPurchaseDates", "addedDate")? { "COALESCE(purchaseDate, addedDate)" } else { "purchaseDate" };
    read(
        "ProductPurchaseDates",
        &format!("SELECT gameReleaseKey, CAST({added} AS TEXT) FROM ProductPurchaseDates WHERE userId = ?1"),
        |r, row| {
            r.details.acquired = row.get::<_, Option<String>>(1)?.as_deref().and_then(date);
            Ok(())
        },
    )
}

fn installs(db: &Connection, user: i64, library: &mut Library) -> Result<()> {
    if db.table_exists(None, "InstalledBaseProducts")? {
        let sql = if db.table_exists(None, "ProductsToReleaseKeys")? {
            "SELECT COALESCE(k.releaseKey, 'gog_' || i.productId), i.installationPath
             FROM InstalledBaseProducts i LEFT JOIN ProductsToReleaseKeys k ON k.gogId = i.productId"
        } else {
            "SELECT 'gog_' || productId, installationPath FROM InstalledBaseProducts"
        };
        let mut stmt = db.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let Some(r) = library.get_mut(row.get_ref(0)?.as_str()?) else { continue };
            let folder = Path::new(row.get_ref(1)?.as_str()?);
            if local(folder) && folder.parent().is_some() && folder.is_dir() {
                r.game.folder = Some(folder.to_string_lossy().into_owned());
                r.game.not_installed = false;
            }
        }
    }
    if db.table_exists(None, "InstalledExternalProducts")? && db.table_exists(None, "Platforms")? {
        let sql = if db.column_exists(None, "ProductsToReleaseKeys", "externalId")? {
            "SELECT COALESCE(k.releaseKey, p.name || '_' || i.productId) FROM InstalledExternalProducts i
             JOIN Platforms p ON p.id = i.platformId LEFT JOIN ProductsToReleaseKeys k ON k.externalId = i.id"
        } else {
            "SELECT p.name || '_' || i.productId FROM InstalledExternalProducts i JOIN Platforms p ON p.id = i.platformId"
        };
        let mut stmt = db.prepare(sql)?;
        for key in stmt.query_map([], |r| r.get::<_, String>(0))? {
            if let Some(r) = library.get_mut(&key?).filter(|r| r.game.store) {
                r.game.not_installed = false;
            }
        }
    }
    // A game added by hand may have only a play task. Its path can
    // identify the folder for session tracking. Never copy an executable
    // or arguments into a command: Galaxy resolves the release at launch.
    if db.table_exists(None, "PlayTasks")? && db.table_exists(None, "PlayTaskLaunchParameters")? {
        let mut stmt = db.prepare(
            "SELECT t.gameReleaseKey, p.executablePath FROM PlayTasks t JOIN PlayTaskLaunchParameters p ON p.playTaskId = t.id
             WHERE t.isPrimary = 1 AND (t.userId = ?1 OR t.userId IS NULL) AND p.executablePath IS NOT NULL
             ORDER BY t.userId IS NULL",
        )?;
        let mut rows = stmt.query([user])?;
        while let Some(row) = rows.next()? {
            let key = row.get_ref(0)?.as_str()?;
            let Some(r) = library.get_mut(key) else { continue };
            if r.game.folder.is_some() || (r.game.not_installed && !key.starts_with("generic_")) {
                continue;
            }
            let path = Path::new(row.get_ref(1)?.as_str()?);
            if local(path) && path.is_file() {
                r.game.not_installed = false;
                r.game.folder = path.parent().filter(|dir| dir.parent().is_some()).map(|dir| dir.to_string_lossy().into_owned());
            }
        }
    }
    Ok(())
}

fn artwork(db: &Connection, user: i64, root: &Path, library: &mut Library) -> Result<()> {
    let cache = root.join("webcache").join(user.to_string());
    let Ok(base) = cache.canonicalize() else { return Ok(()) };
    for table in ["WebCache", "WebCacheResources", "WebCacheResourceTypes"] {
        if !db.table_exists(None, table)? {
            return Ok(());
        }
    }
    let mut stmt = db.prepare(
        "SELECT w.releaseKey, t.type, r.filename FROM WebCache w
         JOIN WebCacheResources r ON r.webCacheId = w.id
         JOIN WebCacheResourceTypes t ON t.id = r.webCacheResourceTypeId
         WHERE w.userId = ?1 AND t.type IN ('verticalCover','background','squareIcon') AND r.filename IS NOT NULL",
    )?;
    let mut rows = stmt.query([user])?;
    while let Some(row) = rows.next()? {
        let key = row.get_ref(0)?.as_str()?;
        let Some(r) = library.get_mut(key) else { continue };
        let Some((platform, id)) = key.split_once('_') else { continue };
        let name = row.get_ref(2)?.as_str()?;
        if name.contains(['/', '\\', ':']) || name.is_empty() || matches!(name, "." | "..") || id.contains(':') {
            continue;
        }
        let file = cache.join(platform).join(id).join(name);
        if !file.is_file() || !file.canonicalize().is_ok_and(|f| f.starts_with(&base)) {
            continue;
        }
        let path = Some(file.to_string_lossy().into_owned());
        match row.get_ref(1)?.as_str()? {
            "background" => r.game.banner = path,
            "verticalCover" => r.game.cover = path,
            "squareIcon" if r.game.cover.is_none() => r.game.cover = path,
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn games(db: &Connection, user: i64, root: &Path) -> Result<Vec<Game>> {
    let mut library = owned(db, user)?;
    pieces(db, user, &mut library)?;
    ensure!(library.is_empty() || library.values().any(|r| !r.game.title.is_empty()), "Galaxy has no readable titles yet");
    library.retain(|_, r| !r.game.title.is_empty());
    user_data(db, user, &mut library)?;
    installs(db, user, &mut library)?;
    if let Err(error) = artwork(db, user, root, &mut library) {
        log::warn!("Reading Galaxy artwork: {error:#}");
    }
    let mut games: Vec<_> = library
        .into_values()
        .map(|mut r| {
            r.game.galaxy = Some(Box::new(r.details));
            r.game
        })
        .collect();
    games.sort_by_cached_key(|game| game.title.to_lowercase());
    Ok(games)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wal_reset_changes_the_stamp_even_with_the_same_size_and_modification_time() {
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("galaxy-2.0.db-wal");
        let mut bytes = [0u8; 256];
        fs::write(&wal, bytes).unwrap();
        let before = stamp(&wal, WAL_HEADER_BYTES).unwrap().unwrap();
        bytes[16] = 1; // WAL salt 1 changes on checkpoint.
        fs::write(&wal, bytes).unwrap();
        let mut after = stamp(&wal, WAL_HEADER_BYTES).unwrap().unwrap();
        after.modified = before.modified;
        assert!(before != after);
    }
}
