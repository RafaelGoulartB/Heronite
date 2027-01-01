//! Games the Amazon Games app installed (Windows): they become nile's installed games without a new download.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use heronite_data::install_origins::{is_within, same_install_path};
use heronite_data::json_store;
use heronite_data::store_libraries::Source;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::amazon_games::{imported_folder, installed_by_app};
use heronite_launch::settings::GlobalSettings;
use heronite_launch::store_launcher::StoreLauncher;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};

use crate::cmd::Nile;
use crate::{installed, library, ops};

const STORE: &str = "amazon_app";

/// One game the app has installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppGame {
    /// Product id (the `app_name` of the library).
    pub id: String,
    pub title: String,
    pub folder: String,
}

/// The app's database of installs on this PC (`None` where the app does not exist or has none).
pub fn database() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(database_in(Path::new(&local))).filter(|db| db.is_file())
}

/// The database under a `%LOCALAPPDATA%` folder.
pub fn database_in(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Amazon Games").join("Data").join("Games").join("Sql").join("GameInstallInfo.sqlite")
}

/// The installs the database lists as installed, read from a copy of it.
pub fn read_installs(db: &Path) -> Result<Vec<AppGame>> {
    let copy = Copy::of(db)?;
    let conn = Connection::open_with_flags(&copy.db, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .with_context(|| format!("opening {}", db.display()))?;
    let mut stmt = conn.prepare("SELECT * FROM DbSet").with_context(|| format!("reading {}", db.display()))?;
    let names: Vec<String> = stmt.column_names().map(str::to_lowercase).collect();
    let col = |name: &str| names.iter().position(|n| n == name);
    let (Some(id), Some(folder)) = (col("id"), col("installdirectory")) else {
        anyhow::bail!("{}: the table of installs has no Id or InstallDirectory", db.display());
    };
    let (title, flag) = (col("producttitle"), col("installed"));
    let text = |row: &rusqlite::Row, i: usize| row.get::<_, Option<String>>(i).ok().flatten().unwrap_or_default().trim().to_string();
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        // A row without the flag counts as installed (older databases).
        let is_installed = flag.is_none_or(|i| row.get::<_, Option<i64>>(i).ok().flatten().unwrap_or(0) != 0);
        let game = AppGame {
            id: text(row, id),
            title: title.map(|i| text(row, i)).unwrap_or_default(),
            folder: text(row, folder).trim_end_matches(['/', '\\']).to_string(),
        };
        if is_installed && !game.id.is_empty() && !game.folder.is_empty() {
            out.push(game);
        }
    }
    Ok(out)
}

/// A private copy of the database (and its journal) in a temp folder, removed when dropped.
struct Copy {
    dir: PathBuf,
    db: PathBuf,
}

impl Copy {
    fn of(db: &Path) -> Result<Self> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("heronite-amazon-app-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let copy = Self { db: dir.join("installs.sqlite"), dir };
        std::fs::copy(db, &copy.db).with_context(|| format!("copying {}", db.display()))?;
        // Changes not yet written into the database itself.
        for ext in ["-wal", "-journal"] {
            let side = PathBuf::from(format!("{}{ext}", db.display()));
            if side.is_file() {
                std::fs::copy(&side, format!("{}{ext}", copy.db.display())).with_context(|| format!("copying {}", side.display()))?;
            }
        }
        Ok(copy)
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What [`import_all`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Titles of the games now installed with nile.
    pub imported: Vec<String>,
    /// Title and nile's reason, for the games it would not take.
    pub failed: Vec<(String, String)>,
    /// Installs left aside: already installed with nile, not in the library, or their folder is gone.
    pub skipped: usize,
    /// Games the app moved or uninstalled since the last time.
    pub changed: usize,
}

/// The installs of `db` that `nile import` can take: in the library, not
/// installed with nile yet, with their folder (and its `fuel.json`) there.
pub fn importable(paths: &DataPaths, db: &Path) -> Result<(Vec<AppGame>, usize)> {
    if !Source::Amazon.enabled(paths) {
        return Ok(Default::default());
    }
    let all = read_installs(db)?;
    let total = all.len();
    let installed = installed::try_load(paths)?;
    let games: Vec<AppGame> = all
        .into_iter()
        .filter(|g| !installed.iter().any(|i| i.id == g.id))
        .filter(|g| library::game_info(paths, &g.id).is_some())
        .filter(|g| Path::new(&g.folder).join("fuel.json").is_file())
        .collect();
    let skipped = total - games.len();
    Ok((games, skipped))
}

/// Everything the app did by itself: its new games are imported (`nile` is only looked for when there
/// are some), the ones it moved are followed and the ones it uninstalled leave the list.
/// Only when nile is not working.
pub fn follow(paths: &DataPaths, db: &Path, nile: impl FnOnce() -> Result<Nile>) -> Result<Report> {
    let Ok(_nile) = installed::lock(paths).try_write() else { anyhow::bail!("nile is working") };
    let changed = follow_folders(paths, db)? + reconcile_uninstalled_from(paths, db, &heronite_data::install_health::Mounts::current());
    if changed > 0 {
        library::sync_logged(paths);
    }
    let (games, skipped) = importable(paths, db)?;
    if games.is_empty() {
        return Ok(Report { skipped, changed, ..Default::default() });
    }
    Ok(Report { changed, ..import_games(paths, &nile()?, games, skipped, &|| false) })
}

/// Games the app has in another folder than the one they were brought in from, and its games that
/// were imported by hand.
fn follow_folders(paths: &DataPaths, db: &Path) -> Result<usize> {
    if !Source::Amazon.enabled(paths) {
        return Ok(0);
    }
    let current = installed::try_load(paths)?;
    let mut changed = 0;
    for game in read_installs(db)? {
        let Some(known) = current.iter().find(|i| i.id == game.id) else { continue };
        if installed_by_app(paths, &game.id, &game.folder) && same_install_path(&known.path, &game.folder) {
            continue;
        }
        if same_install_path(&known.path, &game.folder) {
            remember(paths, &game.id, &known.path)?;
            changed += 1;
        } else if installed_by_app(paths, &game.id, &known.path)
            && Path::new(&game.folder).join("fuel.json").is_file()
            && installed::set_path(paths, &game.id, &game.folder)?
        {
            remember(paths, &game.id, &game.folder)?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Imports every game of [`importable`].
pub fn import_all(paths: &DataPaths, nile: &Nile, db: &Path, cancel: &dyn Fn() -> bool) -> Result<Report> {
    let (games, skipped) = importable(paths, db)?;
    let _nile = installed::in_use(paths);
    Ok(import_games(paths, nile, games, skipped, cancel))
}

fn import_games(paths: &DataPaths, nile: &Nile, games: Vec<AppGame>, skipped: usize, cancel: &dyn Fn() -> bool) -> Report {
    let mut report = Report { skipped, ..Default::default() };
    for game in games {
        if cancel() || !Source::Amazon.enabled(paths) {
            break;
        }
        let title = if game.title.is_empty() { game.id.clone() } else { game.title.clone() };
        log::info!("importing {} from the Amazon Games app ({})", game.id, game.folder);
        match ops::import_now(paths, nile, &game.id, &game.folder) {
            Ok(()) => {
                if let Err(err) = remember(paths, &game.id, &game.folder) {
                    log::warn!("remembering {} as the Amazon Games app's: {err:#}", game.id);
                }
                // The app ran the game's installers when it installed it.
                if let Err(err) = heronite_launch::native_setup::record(paths, "nile", &game.id, &game.folder) {
                    log::warn!("recording the setup of {}: {err:#}", game.id);
                }
                report.imported.push(title);
            }
            Err(err) => report.failed.push((title, format!("{err:#}"))),
        }
    }
    report
}

fn remember(paths: &DataPaths, app_name: &str, folder: &str) -> Result<()> {
    let _ = heronite_data::install_origins::record(paths, "nile", app_name, heronite_data::install_origins::Origin::AmazonApp, folder);
    json_store::update_value(&paths.nile_store(STORE), |doc| {
        let obj = doc.as_object_mut().expect("object");
        let imported = obj.entry("imported").or_insert_with(|| json!({}));
        if !imported.is_object() {
            *imported = json!({});
        }
        imported.as_object_mut().expect("object").insert(app_name.into(), Value::String(folder.into()));
        Ok(())
    })
}

/// Whether the game's files are the Amazon Games app's: it was brought in from the app and nile still has it in that folder.
pub fn is_from_app(paths: &DataPaths, app_name: &str) -> bool {
    installed::get(paths, app_name).is_some_and(|g| installed_by_app(paths, app_name, &g.path))
}

/// The games nile lists whose files are the app's: brought in from it, or in a folder of its database `db`.
pub fn from_app(paths: &DataPaths, db: Option<&Path>) -> Vec<String> {
    let mut of_app = remembered_all(paths);
    match db.map(read_installs).transpose() {
        Ok(list) => of_app.extend(list.into_iter().flatten().map(|g| (g.id, g.folder))),
        Err(err) => log::warn!("reading the Amazon Games app's games: {err:#}"),
    }
    let is = |g: &installed::Installed| of_app.iter().any(|(id, folder)| *id == g.id && same_install_path(folder, &g.path));
    installed::load(paths).into_iter().filter(is).map(|g| g.id).collect()
}

/// With the app chosen, nile must not change files of `folder` that are the app's.
pub(crate) fn ensure_niles(paths: &DataPaths, folder: &str) -> Result<()> {
    if StoreLauncher::Amazon.selected(&GlobalSettings::load(paths)) && owns_folder(paths, folder) != Some(false) {
        anyhow::bail!(tr!("{launcher} installed this game: manage it there", launcher = StoreLauncher::Amazon.name()));
    }
    Ok(())
}

/// Whether the app has a game in `folder` or inside it: brought in from it, or in its database.
/// `None`: that one cannot be read to tell.
pub fn owns_folder(paths: &DataPaths, folder: &str) -> Option<bool> {
    owns_folder_in(paths, database().as_deref(), folder)
}

fn owns_folder_in(paths: &DataPaths, db: Option<&Path>, folder: &str) -> Option<bool> {
    if remembered_all(paths).iter().any(|(_, from)| is_within(from, folder)) {
        return Some(true);
    }
    let Some(db) = db else { return Some(false) };
    read_installs(db).ok().map(|list| list.iter().any(|g| is_within(&g.folder, folder)))
}

/// Whether the app has `app_name` installed, wherever it is.
pub fn has_installed(app_name: &str) -> bool {
    database().is_some_and(|db| read_installs(&db).is_ok_and(|list| list.iter().any(|g| g.id == app_name)))
}

/// Forgets that the game came from the app (it is no longer installed with nile).
pub(crate) fn forget(paths: &DataPaths, app_name: &str) {
    heronite_data::install_origins::forget(paths, "nile", app_name);
    if imported_folder(paths, app_name).is_none() {
        return;
    }
    let res = json_store::update_value(&paths.nile_store(STORE), |doc| {
        if let Some(imported) = doc.get_mut("imported").and_then(Value::as_object_mut) {
            imported.shift_remove(app_name);
        }
        Ok(())
    });
    if let Err(err) = res {
        log::warn!("{}: {err:#}", paths.nile_store(STORE).display());
    }
}

/// All `(app_name, folder)` entries remembered in `amazon_app.json`.
fn remembered_all(paths: &DataPaths) -> Vec<(String, String)> {
    let file = paths.nile_store(STORE);
    let Ok(doc) = json_store::read_value(&file) else { return Vec::new() };
    doc.get("imported")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
        .unwrap_or_default()
}

/// Forgets Amazon Games app-imported installs that the app no longer marks as
/// installed and whose files are gone on a mounted volume.
pub fn reconcile_uninstalled(paths: &DataPaths) -> usize {
    let Some(db) = database() else { return 0 };
    let _nile = installed::in_use(paths);
    reconcile_uninstalled_from(paths, &db, &heronite_data::install_health::Mounts::current())
}

pub fn reconcile_uninstalled_from(paths: &DataPaths, db: &Path, mounts: &heronite_data::install_health::Mounts) -> usize {
    use heronite_data::install_health::{is_path_storage_unavailable, MountCache};

    if !Source::Amazon.enabled(paths) {
        return 0;
    }
    let Ok(present) = read_installs(db) else { return 0 };
    // nile may be writing its list: a game missing from half of it is not forgotten.
    let Ok(current) = installed::try_load(paths) else { return 0 };
    let present_ids: std::collections::HashSet<&str> = present.iter().map(|g| g.id.as_str()).collect();
    let cache = MountCache::load(paths);
    let mut removed = 0;
    for (id, folder) in remembered_all(paths) {
        let Some(inst) = current.iter().find(|i| i.id == id) else {
            forget(paths, &id);
            continue;
        };
        if !same_install_path(&inst.path, &folder) {
            forget(paths, &id);
            continue;
        }
        if present_ids.contains(id.as_str()) {
            continue;
        }
        let key = format!("nile_{id}");
        if is_path_storage_unavailable(Path::new(&inst.path), cache.get(&key), mounts) {
            continue;
        }
        if !Path::new(&inst.path).join("fuel.json").is_file() {
            if let Err(err) = ops::forget_now(paths, &id) {
                log::warn!("forgetting uninstalled Amazon app game {id}: {err:#}");
            } else {
                removed += 1;
            }
        }
    }
    if removed > 0 {
        log::info!("Amazon Games app: {removed} uninstalled game(s) taken off the list");
    }
    removed
}

/// What the user is told after an uninstall that left the app's files alone.
pub(crate) fn kept_files_note(folder: &str) -> String {
    tr!("The game's files belong to the Amazon Games app and were left in {folder}. Uninstall it there to delete them.", folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::Env;

    const LIBRARY: &str = r#"[
        {"id": "e1", "product": {"id": "amzn1.adg.product.AAA", "title": "Cool Game"}},
        {"id": "e2", "product": {"id": "amzn1.adg.product.BBB", "title": "Other Game"}},
        {"id": "e3", "product": {"id": "amzn1.adg.product.CCC", "title": "Third"}}
    ]"#;

    fn app_database(env: &Env, rows: &[(&str, &str, &str, i64)]) -> PathBuf {
        let db = database_in(&env.root().join("app"));
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE DbSet (Id TEXT PRIMARY KEY, InstallDirectory TEXT, Installed INTEGER, ProductTitle TEXT, \
             ProductAsin TEXT, ProductSku TEXT, InstallDate TEXT, ManifestSignature TEXT);",
        )
        .unwrap();
        for (id, folder, title, installed) in rows {
            conn.execute(
                "INSERT INTO DbSet (Id, InstallDirectory, Installed, ProductTitle, ProductAsin) VALUES (?1, ?2, ?3, ?4, 'B0')",
                rusqlite::params![id, folder, installed, title],
            )
            .unwrap();
        }
        db
    }

    fn game_folder(env: &Env, name: &str) -> String {
        let dir = env.root().join("Amazon Games").join("Library").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fuel.json"), r#"{"Main": {"Command": "Game.exe"}}"#).unwrap();
        std::fs::write(dir.join("Game.exe"), "exe").unwrap();
        dir.to_string_lossy().into_owned()
    }

    #[test]
    fn reads_install_columns_by_name_in_an_older_database() {
        let env = Env::new();
        let db = env.root().join("legacy.sqlite");
        Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TABLE DbSet (INSTALLDIRECTORY TEXT, ProductAsin TEXT, id TEXT);
                 INSERT INTO DbSet VALUES ('C:/Games/Example/', 'B0', 'example');",
            )
            .unwrap();
        assert_eq!(
            read_installs(&db).unwrap(),
            [AppGame { id: "example".into(), title: String::new(), folder: "C:/Games/Example".into() }]
        );
    }

    #[test]
    fn disabled_reading_does_not_open_the_amazon_app_database() {
        let env = Env::new();
        let db = env.root().join("missing.db");
        assert!(importable(&env.paths, &db).is_err());
        Source::Amazon.set_enabled(&env.paths, false).unwrap();
        assert_eq!(importable(&env.paths, &db).unwrap(), (Vec::new(), 0));
    }

    #[test]
    fn reconcile_uninstalled_forgets_removed_amazon_app_game_and_protects_offline() {
        use heronite_data::install_health::{MountCache, MountPoint, Mounts};

        let env = Env::new();
        env.write_nile_file("library.json", LIBRARY);
        let (root_mount, offline_mount, offline) = if cfg!(windows) {
            (r"C:\", r"Z:\", r"Z:\Third".to_string())
        } else {
            ("/", "/run/media/offline", "/run/media/offline/Third".to_string())
        };
        let kept = game_folder(&env, "Cool Game");
        let gone = env.root().join("games/Gone").to_string_lossy().into_owned();
        env.write_nile_file(
            "installed.json",
            &json!([
                {"id": "amzn1.adg.product.AAA", "version": "1", "path": kept},
                {"id": "amzn1.adg.product.BBB", "version": "1", "path": gone},
                {"id": "amzn1.adg.product.CCC", "version": "1", "path": offline}
            ])
            .to_string(),
        );
        remember(&env.paths, "amzn1.adg.product.AAA", &kept).unwrap();
        remember(&env.paths, "amzn1.adg.product.BBB", &gone).unwrap();
        remember(&env.paths, "amzn1.adg.product.CCC", &offline).unwrap();
        let mounts_online = Mounts::from_entries(vec![
            MountPoint { point: PathBuf::from(root_mount), fs: "ext4".into(), source: "/dev/root".into() },
            MountPoint { point: PathBuf::from(offline_mount), fs: "ext4".into(), source: "/dev/sdb1".into() },
        ]);
        let mut cache = MountCache::default();
        cache.observe("nile_amzn1.adg.product.CCC", Path::new(&offline), &mounts_online);
        cache.save(&env.paths);

        let db = app_database(&env, &[("amzn1.adg.product.AAA", &kept, "Cool Game", 1), ("amzn1.adg.product.BBB", &gone, "Other Game", 0)]);
        let mounts =
            Mounts::from_entries(vec![MountPoint { point: PathBuf::from(root_mount), fs: "ext4".into(), source: "/dev/root".into() }]);

        Source::Amazon.set_enabled(&env.paths, false).unwrap();
        assert_eq!(reconcile_uninstalled_from(&env.paths, &db, &mounts), 0);
        Source::Amazon.set_enabled(&env.paths, true).unwrap();
        assert_eq!(reconcile_uninstalled_from(&env.paths, &db, &mounts), 1);
        assert!(installed::get(&env.paths, "amzn1.adg.product.AAA").is_some());
        assert!(installed::get(&env.paths, "amzn1.adg.product.BBB").is_none());
        assert!(installed::get(&env.paths, "amzn1.adg.product.CCC").is_some());
    }

    #[test]
    fn moves_and_removals_by_the_app_are_followed_without_nile() {
        let env = Env::new();
        env.write_nile_file("library.json", LIBRARY);
        let (old, new) = (env.root().join("old/Cool Game").to_string_lossy().into_owned(), game_folder(&env, "Cool Game"));
        let (gone, own) = (env.root().join("gone").to_string_lossy().into_owned(), game_folder(&env, "Third"));
        let entry = |id: &str, path: &str| json!({"id": id, "version": "1", "path": path});
        let (a, b, c) = ("amzn1.adg.product.AAA", "amzn1.adg.product.BBB", "amzn1.adg.product.CCC");
        env.write_nile_file("installed.json", &json!([entry(a, &old), entry(b, &gone), entry(c, &own)]).to_string());
        remember(&env.paths, a, &old).unwrap();
        remember(&env.paths, b, &gone).unwrap();
        assert_eq!(from_app(&env.paths, None), [a, b], "nile installed the third");

        // The app has its own copy of the third too: nile's stays nile's.
        let other = game_folder(&env, "Third 2");
        let db = app_database(&env, &[(a, &new, "Cool Game", 1), (c, &other, "Third", 1)]);
        let report = follow(&env.paths, &db, || panic!("nothing to import")).unwrap();
        assert_eq!((report.changed, report.skipped), (2, 2));
        assert_eq!(installed::get(&env.paths, a).unwrap().path, new);
        assert!(installed::get(&env.paths, b).is_none());
        assert_eq!(installed::get(&env.paths, c).unwrap().path, own);
        assert_eq!(from_app(&env.paths, None), [a]);
        assert_eq!(follow(&env.paths, &db, || panic!("nothing to import")).unwrap().changed, 0);

        // nile's list half written: nothing is forgotten, and the next look goes on.
        let list = std::fs::read_to_string(installed::file(&env.paths)).unwrap();
        env.write_nile_file("installed.json", &list[..list.len() / 2]);
        assert!(follow(&env.paths, &db, || panic!("nothing to import")).is_err());
        assert_eq!(reconcile_uninstalled_from(&env.paths, &db, &heronite_data::install_health::Mounts::current()), 0);
        env.write_nile_file("installed.json", &list);
        assert_eq!(from_app(&env.paths, None), [a]);

        // The app's own folder, imported by hand: known at once, and while nile works too.
        let other = Env::new();
        let db = app_database(&other, &[(a, &new, "Cool Game", 1), (c, &own, "Third", 1)]);
        assert!(owns_folder_in(&env.paths, None, &own) == Some(false) && owns_folder_in(&env.paths, Some(&db), &own) == Some(true));
        assert_eq!(owns_folder_in(&env.paths, Some(&db), "/nile/Third"), Some(false), "nile's copy of a game the app has too");
        assert_eq!(from_app(&env.paths, Some(&db)), [a, c]);
        let working = installed::in_use(&env.paths);
        assert!(follow(&env.paths, &db, || panic!("nothing to import")).is_err());
        drop(working);
        assert_eq!(follow(&env.paths, &db, || panic!("nothing to import")).unwrap().changed, 1);
        assert_eq!(from_app(&env.paths, None), [a, c]);
        assert_eq!(owns_folder_in(&env.paths, Some(&env.root().join("no.sqlite")), "/nile/Third"), None, "a list that cannot be read");
    }
}
