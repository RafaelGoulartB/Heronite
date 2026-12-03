//! butler's database (`itch_config/butler.db`, SQLite), read without butler,
//! read only: the signed-in account (`profiles`, `users`), the games it owns
//! (`download_keys`, `games`) and the installed ones (`caves`,
//! `install_locations`). Times are RFC 3339 text; an installed game's folder
//! is its install location's path and the cave's folder name (butler's
//! `Cave.GetInstallFolder`), and the programs butler found in it are the
//! cave's `verdict` (paths relative to the folder).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use heronite_data::DataPaths;
use rusqlite::{Connection, OpenFlags, Row};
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

/// A game the account owns.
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

/// An installed game (a cave).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cave {
    pub id: String,
    pub game_id: i64,
    pub folder: PathBuf,
    /// The program it starts here, when butler found one for this system.
    pub program: Option<Program>,
    /// Bytes.
    pub size: u64,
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

/// The games `user_id` owns (its download keys) that are games or tools,
/// by title.
pub fn owned(conn: &Connection, user_id: i64) -> Result<Vec<Owned>> {
    games(
        conn,
        "FROM download_keys k JOIN games g ON g.id = k.game_id
         WHERE k.owner_id = ?1 AND COALESCE(g.classification, 'game') IN ('game', 'tool')",
        [user_id],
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

/// The installed games, one per game: of a game installed twice (two of its
/// uploads), the one the itch app would pick (butler's `caveFreshness`: last
/// played here, else last played, else installed).
pub fn caves(conn: &Connection) -> Result<Vec<Cave>> {
    // `c.*`: the columns an older butler lacks (`local_last_run_at`) read as none.
    let mut stmt =
        conn.prepare("SELECT c.*, l.path AS location FROM caves c LEFT JOIN install_locations l ON l.id = c.install_location_id")?;
    let mut found: Vec<(String, Cave)> = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let fresh = ["local_last_run_at", "last_touched_at", "installed_at"].iter().find_map(|c| text(row, c)).unwrap_or_default();
        if let Some(cave) = cave(row) {
            found.push((fresh, cave));
        }
    }
    found.sort_by(|(fa, a), (fb, b)| a.game_id.cmp(&b.game_id).then_with(|| fb.cmp(fa)));
    found.dedup_by(|(_, later), (_, kept)| later.game_id == kept.game_id);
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
    Some(Cave { id, game_id, folder, program, size })
}

/// The program of `verdict` (butler's `Verdict`: candidates with a path
/// relative to the game's `folder`, `/` between its parts) that runs here:
/// a native program (64-bit first), on Linux else a shell script, then a
/// Windows program for Wine. Of equals, butler's first.
pub fn program_in(verdict: &Value, folder: &Path) -> Option<Program> {
    let (path, windows) = program(verdict)?;
    Some(Program { path: path.split('/').fold(folder.to_path_buf(), |p, part| p.join(part)), windows })
}

fn program(verdict: &Value) -> Option<(String, bool)> {
    let flavors: &[&str] = if cfg!(windows) { &["windows"] } else { &["linux", "script", "windows"] };
    verdict
        .get("candidates")?
        .as_array()?
        .iter()
        .filter_map(|c| {
            let path = c.get("path")?.as_str()?;
            let flavor = c.get("flavor").and_then(Value::as_str)?;
            let rank = flavors.iter().position(|f| *f == flavor)?;
            let arch = match c.get("arch").and_then(Value::as_str) {
                Some("amd64") => 0,
                Some("386") => 1,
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

    /// butler 15.32's tables (dumped from a database it made).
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
               CREATE TABLE "games" ("id" INTEGER NOT NULL, "url" TEXT, "title" TEXT, "short_text" TEXT, "type" TEXT,
                 "classification" TEXT, "cover_url" TEXT, "still_cover_url" TEXT, "created_at" DATETIME, "published_at" DATETIME,
                 "min_price" INTEGER, "can_be_bought" BOOLEAN, "has_demo" BOOLEAN, "in_press_system" BOOLEAN, "windows" TEXT,
                 "linux" TEXT, "osx" TEXT, "scanned_platforms" TEXT, "user_id" INTEGER, PRIMARY KEY ("id"));
               CREATE TABLE "profiles" ("id" INTEGER NOT NULL, "api_key" TEXT, "last_connected" DATETIME, "user_id" INTEGER,
                 "developer" BOOLEAN, "press_user" BOOLEAN, PRIMARY KEY ("id"));
               CREATE TABLE "users" ("id" INTEGER NOT NULL, "username" TEXT, "display_name" TEXT, "url" TEXT, "cover_url" TEXT,
                 "still_cover_url" TEXT, PRIMARY KEY ("id"));
               CREATE TABLE "download_keys" ("id" INTEGER NOT NULL, "game_id" INTEGER, "created_at" DATETIME, "updated_at" DATETIME,
                 "owner_id" INTEGER, PRIMARY KEY ("id"));"#,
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
        // A demo installed first, the full game after: the one played last wins.
        let custom = dir.path().join("Elsewhere").join("two-uploads");
        let script = verdict(&[("run.sh", "script", ""), ("Game.exe", "windows", "amd64")]);
        cave(&conn, "c4", 40, ("two-uploads-demo", ""), &script, "2026-01-01T00:00:00Z");
        cave(&conn, "c5", 40, ("", &custom.to_string_lossy()), &script, "2026-05-01T00:00:00Z");
        // A web game, a program out of its folder and a Windows game butler
        // on Linux found nothing in (`"candidates": null`): installed, with no
        // program here.
        cave(&conn, "c6", 30, ("soundtrack", ""), &verdict(&[("index.html", "html", "")]), "2026-01-01T00:00:00Z");
        cave(&conn, "c7", 50, ("escapes", ""), &verdict(&[("../../bin/sh", "linux", "")]), "2026-01-01T00:00:00Z");
        let none = json!({"basePath": "/x", "totalSize": 1, "candidates": null}).to_string();
        cave(&conn, "c8", 60, ("nothing-found", ""), &none, "2026-01-01T00:00:00Z");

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
        assert_eq!(ids, ["c1", "c2", "c6", "c5", "c7", "c8"]);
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
        assert_eq!((program(2), program(4), program(5)), (None, None, None));
    }
}
