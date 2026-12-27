use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use heronite_data::DataPaths;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row};
use serde_json::Value;

/// The signed-in account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub profile_id: i64,
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
}

impl Account {
    /// The name to show: the display name, else the username.
    pub fn name(&self) -> &str {
        if self.display_name.trim().is_empty() {
            &self.username
        } else {
            &self.display_name
        }
    }
}

/// A game of the library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Owned {
    pub id: i64,
    pub title: String,
    /// Its page on itch.io.
    pub url: String,
    /// 315 × 250.
    pub cover: String,
    pub short_text: String,
    /// It has a download for Windows, for Linux.
    pub windows: bool,
    pub linux: bool,
}

/// An installed file of a game (a cave). A game can have several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cave {
    pub id: String,
    pub game_id: i64,
    pub upload_id: i64,
    /// The name of the file it was installed from.
    pub file: String,
    pub folder: PathBuf,
    /// The program it starts here, when butler found one for this system.
    pub program: Option<Program>,
    /// itch.io lists the file for Windows (and not for Linux), or for Linux; `None`: for neither.
    pub tagged_windows: Option<bool>,
    /// Bytes.
    pub size: u64,
}

impl Cave {
    /// It is a Windows game: its program's, else what itch.io says of its file.
    pub fn windows(&self) -> bool {
        cfg!(windows) || self.program.as_ref().map(|p| p.windows).or(self.tagged_windows).unwrap_or(false)
    }
}

/// A game's program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Its full path.
    pub path: PathBuf,
    /// A Windows one.
    pub windows: bool,
}

/// The database, when there is one.
pub fn open(paths: &DataPaths) -> Result<Option<Connection>> {
    let db = paths.itch_db();
    if !db.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .with_context(|| format!("opening {}", db.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    Ok(Some(conn))
}

/// The account signed in last; `None` without a database or a sign-in.
pub fn account(paths: &DataPaths) -> Option<Account> {
    let conn = open(paths).ok().flatten()?;
    account_in(&conn).unwrap_or_else(|e| {
        log::warn!("itch: reading the account: {e:#}");
        None
    })
}

fn account_in(conn: &Connection) -> Result<Option<Account>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.user_id, u.username, u.display_name FROM profiles p LEFT JOIN users u ON u.id = p.user_id
         WHERE COALESCE(p.api_key, '') <> '' ORDER BY p.last_connected DESC LIMIT 1",
    )?;
    let mut rows = stmt.query([])?;
    let Some(row) = rows.next()? else { return Ok(None) };
    Ok(Some(Account {
        profile_id: row.get(0)?,
        user_id: row.get::<_, Option<i64>>(1)?.unwrap_or_default(),
        username: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        display_name: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
    }))
}

/// Butler can fall back to other cached profiles. Include rows that its profile list hides.
pub(crate) fn only_profile(paths: &DataPaths, profile_id: i64) -> Result<bool> {
    let Some(conn) = open(paths)? else { return Ok(false) };
    Ok(conn.query_row(
        "SELECT COUNT(*) = 1 AND COALESCE(MAX(id) = ?1, 0) FROM profiles WHERE COALESCE(api_key, '') <> ''",
        [profile_id],
        |row| row.get(0),
    )?)
}

/// The games `user_id` owns (its download keys) that are games or tools, by title.
pub fn owned(conn: &Connection, user_id: i64) -> Result<Vec<Owned>> {
    games(
        conn,
        "FROM download_keys k JOIN games g ON g.id = k.game_id
         WHERE k.owner_id = ?1 AND COALESCE(g.classification, 'game') IN ('game', 'tool')",
        [user_id],
    )
}

/// When the account got each game (bought or claimed): the day its first
/// key was made, as butler saved it, by game id.
pub fn acquired(conn: &Connection, user_id: i64) -> Result<HashMap<i64, String>> {
    let mut stmt = conn.prepare(
        "SELECT game_id, MIN(created_at) AS created_at FROM download_keys WHERE owner_id = ?1 AND game_id IS NOT NULL GROUP BY game_id",
    )?;
    let mut out = HashMap::new();
    let mut rows = stmt.query([user_id])?;
    while let Some(row) = rows.next()? {
        if let (Some(game), Some(at)) = (row.get::<_, Option<i64>>(0).ok().flatten(), text(row, "created_at")) {
            out.insert(game, at);
        }
    }
    Ok(out)
}

/// The account's collections in butler's last reading of the list: id and name, in their order on itch.io.
///
/// An answer of itch.io with one row or none can leave rows of an older one in butler's tables, and take out good ones of another
/// collection. What it found is told by its time: butler saves the same one for the list and for each collection in it.
pub fn collections(conn: &Connection, profile_id: i64) -> Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare(
        "SELECT c.id, COALESCE(c.title, '') FROM profile_collections p JOIN collections c ON c.id = p.collection_id
           JOIN fetch_infos list ON list.object_type = 'profile_collections' AND list.object_id = CAST(p.profile_id AS TEXT)
           JOIN fetch_infos one ON one.object_type = 'collection' AND one.object_id = CAST(c.id AS TEXT)
         WHERE p.profile_id = ?1 AND one.fetched_at = list.fetched_at ORDER BY p.position, c.id",
    )?;
    let found = stmt.query_map([profile_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

/// When butler last read the games of a collection, `None` when it has to again.
pub fn collection_read_at(conn: &Connection, id: i64) -> Result<Option<String>> {
    let sql = "SELECT fetched_at FROM fetch_infos WHERE object_type = 'collection_games' AND object_id = CAST(?1 AS TEXT)";
    Ok(conn.query_row(sql, [id], |row| row.get(0)).optional()?.flatten())
}

/// The games butler found in a collection it just read (see [`collections`]: its older rows are not all right).
pub fn collection_games(conn: &Connection, id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT m.game_id FROM collection_games m
           JOIN fetch_infos list ON list.object_type = 'collection_games' AND list.object_id = CAST(m.collection_id AS TEXT)
           JOIN fetch_infos one ON one.object_type = 'game' AND one.object_id = CAST(m.game_id AS TEXT)
         WHERE m.collection_id = ?1 AND one.fetched_at = list.fetched_at",
    )?;
    let found = stmt.query_map([id], |row| row.get(0))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

/// The games and tools of `ids`, by title.
pub fn games_and_tools(conn: &Connection, ids: &[i64]) -> Result<Vec<Owned>> {
    games(
        conn,
        "FROM games g WHERE g.id IN (SELECT value FROM json_each(?1)) AND COALESCE(g.classification, 'game') IN ('game', 'tool')",
        [serde_json::to_string(ids)?],
    )
}

/// The installed games (signed out, they stay: their files are on disk), by title.
pub fn installed(conn: &Connection) -> Result<Vec<Owned>> {
    games(conn, "FROM games g WHERE g.id IN (SELECT game_id FROM caves)", [])
}

/// The games `from` (an SQL `FROM ... WHERE ...` naming them `g`) selects.
fn games(conn: &Connection, from: &str, params: impl rusqlite::Params) -> Result<Vec<Owned>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT DISTINCT g.id, g.title, g.url, g.cover_url, g.short_text, g.windows, g.linux {from} ORDER BY g.title COLLATE NOCASE, g.id"
    ))?;
    let text = |row: &Row, i: usize| row.get::<_, Option<String>>(i).map(|t| t.unwrap_or_default().trim().to_string());
    let rows = stmt.query_map(params, |row| {
        Ok(Owned {
            id: row.get(0)?,
            title: text(row, 1)?,
            url: text(row, 2)?,
            cover: text(row, 3)?,
            short_text: text(row, 4)?,
            windows: !text(row, 5)?.is_empty(),
            linux: !text(row, 6)?.is_empty(),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Every installed file, by game, the one last used first.
pub fn caves(conn: &Connection) -> Result<Vec<Cave>> {
    // `c.*`: the columns an older butler lacks (`local_last_run_at`) read as none.
    let mut stmt = conn.prepare(
        "SELECT c.*, l.path AS location, u.filename AS upload_filename, u.display_name AS upload_name,
           u.windows AS upload_windows, u.linux AS upload_linux
         FROM caves c LEFT JOIN install_locations l ON l.id = c.install_location_id LEFT JOIN uploads u ON u.id = c.upload_id",
    )?;
    let mut found: Vec<(String, Cave)> = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let fresh = ["local_last_run_at", "last_touched_at", "installed_at"].iter().find_map(|c| text(row, c)).unwrap_or_default();
        if let Some(cave) = cave(row) {
            found.push((fresh, cave));
        }
    }
    found.sort_by(|(fa, a), (fb, b)| a.game_id.cmp(&b.game_id).then_with(|| fb.cmp(fa)));
    Ok(found.into_iter().map(|(_, c)| c).collect())
}

/// A text column, trimmed; none when empty or missing.
fn text(row: &Row, column: &str) -> Option<String> {
    row.get::<_, Option<String>>(column).ok().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn cave(row: &Row) -> Option<Cave> {
    let id = text(row, "id")?;
    let game_id = row.get::<_, Option<i64>>("game_id").ok().flatten()?;
    let folder = text(row, "custom_install_folder")
        .map(PathBuf::from)
        .or_else(|| Some(Path::new(&text(row, "location")?).join(text(row, "install_folder_name")?)))
        .filter(|f| f.is_absolute())?;
    let verdict: Value = text(row, "verdict").and_then(|v| serde_json::from_str(&v).ok()).unwrap_or(Value::Null);
    let program = program_in(&verdict, &folder);
    let size = row.get::<_, Option<i64>>("installed_size").ok().flatten().unwrap_or(0).max(0) as u64;
    let upload_id = row.get::<_, Option<i64>>("upload_id").ok().flatten().unwrap_or(0);
    let file = text(row, "upload_name").or_else(|| text(row, "upload_filename")).unwrap_or_default();
    let tagged_windows = match (text(row, "upload_linux"), text(row, "upload_windows")) {
        (Some(_), _) => Some(false),
        (None, windows) => windows.map(|_| true),
    };
    Some(Cave { id, game_id, upload_id, file, folder, program, tagged_windows, size })
}

pub fn program_in(verdict: &Value, folder: &Path) -> Option<Program> {
    let (path, windows) = program(verdict, None, None)?;
    Some(Program { path: path.split('/').fold(folder.to_path_buf(), |p, part| p.join(part)), windows })
}

/// Whether a program butler says is for `arch` starts on this PC ("": it could not tell).
pub(crate) fn runs_here(arch: &str) -> bool {
    // butler itself comes for x86-64 only.
    !matches!(arch, "arm64" | "arm" | "riscv64")
}

pub(crate) fn zip_program(verdict: &Value, windows: bool, selected: Option<&str>) -> Option<String> {
    program(verdict, Some(windows), selected).map(|(path, _)| path)
}

fn program(verdict: &Value, windows: Option<bool>, selected: Option<&str>) -> Option<(String, bool)> {
    let flavors: &[&str] = match windows {
        Some(true) => &["windows"],
        Some(false) => &["linux", "script"],
        None if cfg!(windows) => &["windows"],
        None => &["linux", "script", "windows"],
    };
    verdict
        .get("candidates")?
        .as_array()?
        .iter()
        .filter_map(|c| {
            let path = c.get("path")?.as_str()?;
            let flavor = c.get("flavor").and_then(Value::as_str)?;
            if selected.is_some_and(|selected| selected != path) {
                return None;
            }
            let rank = flavors.iter().position(|f| *f == flavor)?;
            let arch = c.get("arch").and_then(Value::as_str).unwrap_or_default();
            if !runs_here(arch) {
                return None;
            }
            let arch = match arch {
                "amd64" => 0,
                "386" => 1,
                _ => 2,
            };
            // Never out of the game's folder (whichever separator it has).
            let inside = !path.is_empty()
                && Path::new(path).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir))
                && !path.split(['/', '\\']).any(|p| p == "..");
            inside.then(|| ((rank, arch), (path.to_string(), flavor == "windows")))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, program)| program)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn library(paths: &DataPaths) -> Connection {
        let db = paths.itch_db();
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let conn = Connection::open(db).unwrap();
        conn.execute_batch(
            r#"CREATE TABLE "caves" ("id" TEXT NOT NULL, "game_id" INTEGER, "external_game_id" INTEGER, "upload_id" INTEGER,
                 "build_id" INTEGER, "morphing" BOOLEAN, "pinned" BOOLEAN, "installed_at" DATETIME, "last_touched_at" DATETIME,
                 "seconds_run" INTEGER, "local_seconds_run" INTEGER, "local_last_run_at" DATETIME, "snoozed_at" DATETIME,
                 "verdict" TEXT, "settings" TEXT, "installed_size" INTEGER, "install_location_id" TEXT, "install_folder_name" TEXT,
                 "custom_install_folder" TEXT, PRIMARY KEY ("id"));
               CREATE TABLE "install_locations" ("id" TEXT NOT NULL, "path" TEXT, PRIMARY KEY ("id"));
               CREATE TABLE "uploads" ("id" INTEGER NOT NULL, "filename" TEXT, "display_name" TEXT, "windows" TEXT, "linux" TEXT,
                 PRIMARY KEY ("id"));
               CREATE TABLE "games" ("id" INTEGER NOT NULL, "url" TEXT, "title" TEXT, "short_text" TEXT, "type" TEXT,
                 "classification" TEXT, "cover_url" TEXT, "still_cover_url" TEXT, "created_at" DATETIME, "published_at" DATETIME,
                 "min_price" INTEGER, "can_be_bought" BOOLEAN, "has_demo" BOOLEAN, "in_press_system" BOOLEAN, "windows" TEXT,
                 "linux" TEXT, "osx" TEXT, "scanned_platforms" TEXT, "user_id" INTEGER, PRIMARY KEY ("id"));
               CREATE TABLE "profiles" ("id" INTEGER NOT NULL, "api_key" TEXT, "last_connected" DATETIME, "user_id" INTEGER,
                 "developer" BOOLEAN, "press_user" BOOLEAN, PRIMARY KEY ("id"));
               CREATE TABLE "users" ("id" INTEGER NOT NULL, "username" TEXT, "display_name" TEXT, "url" TEXT, "cover_url" TEXT,
                 "still_cover_url" TEXT, PRIMARY KEY ("id"));
               CREATE TABLE "download_keys" ("id" INTEGER NOT NULL, "game_id" INTEGER, "created_at" DATETIME, "updated_at" DATETIME,
                 "owner_id" INTEGER, PRIMARY KEY ("id"));
               CREATE TABLE "collections" ("id" INTEGER NOT NULL, "title" TEXT, PRIMARY KEY ("id"));
               CREATE TABLE "profile_collections" ("collection_id" INTEGER NOT NULL, "profile_id" INTEGER NOT NULL, "position" INTEGER,
                 PRIMARY KEY ("collection_id", "profile_id"));
               CREATE TABLE "collection_games" ("collection_id" INTEGER NOT NULL, "game_id" INTEGER NOT NULL, "position" INTEGER,
                 PRIMARY KEY ("collection_id", "game_id"));
               CREATE TABLE "fetch_infos" ("object_type" TEXT NOT NULL, "object_id" TEXT NOT NULL, "fetched_at" DATETIME,
                 PRIMARY KEY ("object_type", "object_id"));"#,
        )
        .unwrap();
        conn
    }

    pub(crate) fn verdict(candidates: &[(&str, &str, &str)]) -> String {
        let list: Vec<Value> =
            candidates.iter().map(|(path, flavor, arch)| json!({"path": path, "flavor": flavor, "arch": arch})).collect();
        json!({"basePath": "/old/place", "totalSize": 1, "candidates": list}).to_string()
    }

    pub(crate) fn cave(conn: &Connection, id: &str, game: i64, folder: (&str, &str), verdict: &str, installed: &str) {
        conn.execute(
            "INSERT INTO caves (id, game_id, install_location_id, install_folder_name, custom_install_folder, verdict, installed_at, installed_size)
             VALUES (?1, ?2, 'heronite', ?3, ?4, ?5, ?6, 2048)",
            rusqlite::params![id, game, folder.0, folder.1, verdict, installed],
        )
        .unwrap();
    }

    #[test]
    fn zip_programs_follow_an_explicit_runtime_and_selection() {
        let result = json!({"candidates": [
            {"path": "game", "flavor": "linux", "arch": "amd64"},
            {"path": "game.exe", "flavor": "windows", "arch": "amd64"},
            {"path": "setup.exe", "flavor": "windows", "arch": "386"}
        ]});
        assert_eq!(zip_program(&result, false, None).as_deref(), Some("game"));
        assert_eq!(zip_program(&result, true, None).as_deref(), Some("game.exe"));
        assert_eq!(zip_program(&result, true, Some("setup.exe")).as_deref(), Some("setup.exe"));
        assert!(zip_program(&result, true, Some("game")).is_none());
    }

    #[test]
    fn the_account_owned_games_and_installs() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert_eq!(account(&paths), None, "no database");
        let conn = library(&paths);
        assert_eq!(account(&paths), None, "no sign-in");
        let games = dir.path().join("Games");
        conn.execute("INSERT INTO install_locations (id, path) VALUES ('heronite', ?1)", [games.to_string_lossy()]).unwrap();
        conn.execute_batch(
            "INSERT INTO profiles (id, api_key, last_connected, user_id) VALUES (7, 'key', '2026-12-03T05:32:50Z', 7);
             INSERT INTO users (id, username, display_name) VALUES (7, 'heron', '');
             INSERT INTO games (id, title, url, cover_url, short_text, classification, windows, linux) VALUES
               (10, 'Celeste Classic', 'https://maddy.itch.io/celeste', 'https://img.itch.zone/c.png', 'Climb', 'game', 'all', 'all'),
               (20, 'windows only', '', '', '', 'game', 'amd64', NULL),
               (30, 'A Soundtrack', '', '', '', 'soundtrack', NULL, NULL),
               (40, 'Two Uploads', '', '', '', 'game', '', 'all'),
               (50, 'Someone else''s', '', '', '', 'game', 'all', NULL);
             INSERT INTO download_keys (id, game_id, owner_id) VALUES (1, 10, 7), (2, 20, 7), (3, 30, 7), (4, 40, 7), (5, 50, 99), (6, 10, 7);",
        )
        .unwrap();
        let both = verdict(&[("celeste.exe", "windows", "386"), ("bin/celeste", "linux", "amd64")]);
        cave(&conn, "c1", 10, ("celeste-classic", ""), &both, "2026-01-01T10:00:00.123456789Z");
        let windows = verdict(&[("x86/game.exe", "windows", "386"), ("x64/game.exe", "windows", "amd64")]);
        cave(&conn, "c2", 20, ("windows-only", ""), &windows, "2026-01-01T00:00:00Z");
        let custom = dir.path().join("Elsewhere").join("two-uploads");
        let script = verdict(&[("run.sh", "script", ""), ("Game.exe", "windows", "amd64")]);
        cave(&conn, "c4", 40, ("two-uploads-demo", ""), &script, "2026-01-01T00:00:00Z");
        cave(&conn, "c5", 40, ("", &custom.to_string_lossy()), &script, "2026-05-01T00:00:00Z");
        cave(&conn, "c6", 30, ("soundtrack", ""), &verdict(&[("index.html", "html", "")]), "2026-01-01T00:00:00Z");
        cave(&conn, "c7", 50, ("escapes", ""), &verdict(&[("../../bin/sh", "linux", "")]), "2026-01-01T00:00:00Z");
        let none = json!({"basePath": "/x", "totalSize": 1, "candidates": null}).to_string();
        cave(&conn, "c8", 60, ("nothing-found", ""), &none, "2026-01-01T00:00:00Z");
        let arm = verdict(&[("game.arm64", "linux", "arm64"), ("game.x86_64", "linux", "amd64")]);
        cave(&conn, "c9", 70, ("two-processors", ""), &arm, "2026-01-01T00:00:00Z");
        cave(&conn, "ca", 80, ("arm-only", ""), &verdict(&[("game", "linux", "arm64")]), "2026-01-01T00:00:00Z");
        conn.execute_batch(
            "INSERT INTO uploads (id, filename, display_name, windows, linux) VALUES (1, 'two.zip', 'Two', 'all', ''), (2, 'demo.zip', '', '', 'all');
             UPDATE caves SET upload_id = 1 WHERE id IN ('c5', 'c8'); UPDATE caves SET upload_id = 2 WHERE id = 'c4';",
        )
        .unwrap();

        let me = account(&paths).unwrap();
        assert_eq!((me.profile_id, me.user_id, me.name()), (7, 7, "heron"));
        let conn = open(&paths).unwrap().unwrap();
        let owned = owned(&conn, me.user_id).unwrap();
        let titles: Vec<_> = owned.iter().map(|o| o.title.as_str()).collect();
        assert_eq!(titles, ["Celeste Classic", "Two Uploads", "windows only"]);
        assert_eq!((owned[0].url.as_str(), owned[0].windows, owned[0].linux), ("https://maddy.itch.io/celeste", true, true));
        assert_eq!((owned[1].windows, owned[1].linux), (false, true));

        let caves = caves(&conn).unwrap();
        let ids: Vec<_> = caves.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["c1", "c2", "c6", "c5", "c4", "c7", "c8", "c9", "ca"], "a game's installs, the last one first");
        let program = |i: usize| caves[i].program.clone().map(|p| (p.path, p.windows));
        assert_eq!((caves[0].folder.clone(), caves[0].size), (games.join("celeste-classic"), 2048));
        if cfg!(windows) {
            assert_eq!(program(0), Some((games.join("celeste-classic").join("celeste.exe"), true)));
            assert_eq!(program(3), Some((custom.join("Game.exe"), true)));
        } else {
            assert_eq!(program(0), Some((games.join("celeste-classic").join("bin").join("celeste"), false)));
            assert_eq!(program(3), Some((custom.join("run.sh"), false)));
        }
        assert_eq!(program(1), Some((games.join("windows-only").join("x64").join("game.exe"), true)));
        assert_eq!((program(2), program(5), program(6)), (None, None, None));
        assert_eq!(program(7).map(|p| p.0), (!cfg!(windows)).then(|| games.join("two-processors").join("game.x86_64")));
        assert_eq!(program(8), None, "a program for ARM does not start here");
        assert_eq!(
            (caves[3].upload_id, caves[3].file.as_str(), caves[4].file.as_str(), caves[0].file.as_str()),
            (1, "Two", "demo.zip", "")
        );
        assert!(caves[6].windows(), "no program found: what itch.io says of the file");
        assert_eq!((caves[3].windows(), caves[8].windows()), (cfg!(windows), cfg!(windows)));
    }
}
