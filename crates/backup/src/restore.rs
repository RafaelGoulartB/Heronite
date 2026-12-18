use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local, SecondsFormat, Utc};
use heronite_data::migrate::replace_path_prefix;
use heronite_data::{temps, AppPaths, DataPaths};
use serde::{Deserialize, Serialize};

use crate::catalog::{self, Class, Part, Side};
use crate::manifest::{Manifest, Reason, FORMAT};
use crate::run::Lock;
use crate::snapshot;
use crate::Error;

/// The note [`prepare`] leaves for the next start (in `AppPaths::config`).
pub const PENDING_FILE: &str = "restore-pending.json";
const PENDING_TTL: chrono::Duration = chrono::Duration::minutes(15);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    snapshot: PathBuf,
    parts: Vec<Part>,
    requested_at: String,
}

/// What a restore did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Restored {
    pub snapshot: PathBuf,
    /// RFC 3339 time of the backup.
    pub created_at: String,
    pub parts: Vec<Part>,
    pub written: usize,
    pub removed: usize,
    /// Files whose paths pointed at the backup's folders and were rewritten.
    pub rewritten: usize,
}

struct Source {
    side: Side,
    rel: String,
    path: PathBuf,
    sha256: String,
    size: u64,
}

fn sources(snapshot: &Path, parts: &[Part]) -> Result<(Vec<Source>, Manifest)> {
    let manifest = Manifest::read(snapshot).with_context(|| format!("{} is not a backup", snapshot.display()))?;
    if manifest.format > FORMAT {
        bail!(Error::TooNew);
    }
    let files = manifest
        .files
        .iter()
        .filter(|f| parts.contains(&f.part))
        .map(|f| Source {
            side: f.side,
            rel: f.path.clone(),
            path: snapshot.join(f.side.dir_name()).join(&f.path),
            sha256: f.sha256.clone(),
            size: f.size,
        })
        .collect();
    Ok((files, manifest))
}

fn verify(files: &[Source]) -> Result<()> {
    for f in files {
        let ok = fs::metadata(&f.path).is_ok_and(|m| m.len() == f.size) && snapshot::hash_file(&f.path).is_ok_and(|got| got == f.sha256);
        if !ok {
            bail!(Error::Damaged(f.rel.clone()));
        }
    }
    Ok(())
}

/// The parts of `parts` the backup holds.
pub fn available(info: &snapshot::Info, parts: &[Part]) -> Vec<Part> {
    parts.iter().copied().filter(|p| info.parts.contains(p)).collect()
}

/// Checks the backup, backs up the current data (every part) into
/// `safety_folder` and leaves the note for the next start. Returns the
/// safety backup. The caller restarts the app.
pub fn prepare(data: &DataPaths, app: &AppPaths, snapshot: &Path, parts: &[Part], safety_folder: &Path) -> Result<PathBuf> {
    let Some(_lock) = Lock::acquire() else { bail!("A backup is being made. Try again in a moment.") };
    let (files, _) = sources(snapshot, parts)?;
    verify(&files)?;
    let safety = snapshot::create(data, app, safety_folder, &Part::ALL, Reason::BeforeRestore, Local::now())?;
    let pending = Pending {
        snapshot: snapshot.to_path_buf(),
        parts: parts.to_vec(),
        requested_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    };
    fs::create_dir_all(&app.config)?;
    temps::write_atomic(&app.config.join(PENDING_FILE), serde_json::to_string_pretty(&pending)?.as_bytes(), None)?;
    log::info!("restore of {} prepared; current data backed up to {}", snapshot.display(), safety.path.display());
    Ok(safety.path)
}

/// Drops the note of [`prepare`] (the restart was refused).
pub fn cancel(app: &AppPaths) {
    let _ = fs::remove_file(app.config.join(PENDING_FILE));
}

/// Runs the restore [`prepare`] asked for, if any. Called first thing at
/// start. The note is removed before the copy, so a restore that crashes the
/// app is not tried again at every start (the safety backup is there).
pub fn apply_pending(data: &DataPaths, app: &AppPaths) -> Option<Result<Restored>> {
    let note = app.config.join(PENDING_FILE);
    let text = fs::read_to_string(&note).ok()?;
    let _ = fs::remove_file(&note);
    let pending: Pending = match serde_json::from_str(&text) {
        Ok(p) => p,
        Err(e) => return Some(Err(anyhow::anyhow!("unreadable {PENDING_FILE}: {e}"))),
    };
    let fresh = DateTime::parse_from_rfc3339(&pending.requested_at).is_ok_and(|t| Utc::now() - t.with_timezone(&Utc) < PENDING_TTL);
    if !fresh {
        log::warn!("ignoring a restore of {} asked at {}", pending.snapshot.display(), pending.requested_at);
        return None;
    }
    Some(restore(data, app, &pending.snapshot, &pending.parts))
}

/// Copies the files of `parts` from `snapshot` into the data and app state
/// folders. Only call it while nothing else uses them (see [`apply_pending`]).
pub fn restore(data: &DataPaths, app: &AppPaths, snapshot: &Path, parts: &[Part]) -> Result<Restored> {
    let info = snapshot::read_info(snapshot).with_context(|| format!("{} is not a backup", snapshot.display()))?;
    let parts = available(&info, parts);
    let (files, manifest) = sources(snapshot, &parts)?;
    verify(&files)?;
    let rewrites = rewrites(&manifest, data, app);
    let root = |side: Side| match side {
        Side::Data => &data.root,
        Side::Config => &app.config,
    };
    let mut done =
        Restored { snapshot: snapshot.to_path_buf(), created_at: info.created_at.clone(), parts: parts.clone(), ..Default::default() };
    let sync_prefs = app.sync_prefs();
    let own = own_identity(&sync_prefs);
    let mut kept: HashSet<(Side, String)> = HashSet::new();
    for f in &files {
        let dest = root(f.side).join(&f.rel);
        let bytes = fs::read(&f.path).with_context(|| format!("reading {}", f.path.display()))?;
        let bytes = match rewrite_paths(&f.rel, &bytes, &rewrites) {
            Some(changed) => {
                done.rewritten += 1;
                changed
            }
            None => bytes,
        };
        let bytes = if dest == sync_prefs { with_identity(&bytes, &own) } else { bytes };
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        temps::write_atomic(&dest, &bytes, None).with_context(|| format!("writing {}", dest.display()))?;
        done.written += 1;
        kept.insert((f.side, f.rel.clone()));
    }
    // A backup without the sync's settings (made before it) still leaves
    // this PC its identity.
    if let Ok(rel) = sync_prefs.strip_prefix(&app.config) {
        let rel = rel.to_string_lossy().replace('\\', "/");
        let restored = matches!(catalog::classify_config(&rel), Class::In(part) if parts.contains(&part));
        if restored && !own.is_empty() && kept.insert((Side::Config, rel)) {
            temps::write_atomic(&sync_prefs, &with_identity(b"{}", &own), None)
                .with_context(|| format!("writing {}", sync_prefs.display()))?;
        }
    }
    // The rest of each restored part goes.
    for side in [Side::Data, Side::Config] {
        for found in catalog::walk(root(side), side, false) {
            let Class::In(part) = found.class else { continue };
            if parts.contains(&part) && !kept.contains(&(side, found.rel.clone())) && fs::remove_file(&found.path).is_ok() {
                done.removed += 1;
            }
        }
    }
    log::info!(
        "restored {:?} from {}: {} files written, {} removed, {} with rewritten paths",
        parts,
        snapshot.display(),
        done.written,
        done.removed,
        done.rewritten
    );
    Ok(done)
}

const IDENTITY: [&str; 3] = ["deviceId", "deviceName", "deviceFolder"];

fn own_identity(sync_prefs: &Path) -> serde_json::Map<String, serde_json::Value> {
    let current = fs::read(sync_prefs).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let Some(serde_json::Value::Object(mut current)) = current else { return Default::default() };
    current.retain(|k, _| IDENTITY.contains(&k.as_str()));
    current
}

fn with_identity(bytes: &[u8], own: &serde_json::Map<String, serde_json::Value>) -> Vec<u8> {
    let mut prefs = match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(serde_json::Value::Object(prefs)) => prefs,
        _ => serde_json::Map::new(),
    };
    for key in IDENTITY {
        match own.get(key) {
            Some(v) => prefs.insert(key.to_owned(), v.clone()),
            None => prefs.remove(key),
        };
    }
    serde_json::to_vec_pretty(&prefs).unwrap_or_default()
}

fn rewrites(m: &Manifest, data: &DataPaths, app: &AppPaths) -> Vec<(String, String)> {
    let home = snapshot::dirs_home();
    let pairs = [
        (m.data_root.clone(), data.root.to_string_lossy().into_owned()),
        (m.config_root.clone(), app.config.to_string_lossy().into_owned()),
        (m.home.clone(), home),
    ];
    let mut out = Vec::new();
    for (old, new) in pairs.into_iter().filter(|(old, new)| !old.is_empty() && !new.is_empty() && old != new) {
        let new = new.replace('\\', "/");
        if old.contains('\\') {
            out.push((old.replace('\\', "\\\\"), new.clone()));
        }
        out.push((old, new));
    }
    out
}

fn rewrite_paths(rel: &str, bytes: &[u8], rewrites: &[(String, String)]) -> Option<Vec<u8>> {
    if rewrites.is_empty() || ![".json", ".ini", ".cfg", ".conf", ".txt"].iter().any(|e| rel.ends_with(e)) {
        return None;
    }
    let mut text = std::str::from_utf8(bytes).ok()?.to_owned();
    let mut changed = false;
    for (old, new) in rewrites {
        if let Some(next) = replace_path_prefix(&text, old, new) {
            text = next;
            changed = true;
        }
    }
    changed.then(|| text.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::tests::fixture;

    #[test]
    fn restores_parts_after_checking_and_rewrites_paths() {
        let _s = crate::tests::serial();
        let d = tempfile::tempdir().unwrap();
        let (data, app) = fixture(d.path());
        let folder = d.path().join("backups");
        fs::create_dir(&folder).unwrap();
        let root = data.root.to_string_lossy().into_owned();
        fs::create_dir_all(data.root.join("GamesConfig")).unwrap();
        fs::write(data.root.join("GamesConfig/g.json"), format!(r#"{{"winePrefix":"{root}/prefixes/g"}}"#)).unwrap();
        let made = snapshot::create(&data, &app, &folder, &Part::ALL, Reason::Manual, Local::now()).unwrap();

        fs::write(data.root.join("local_library/library.json"), r#"{"games":{}}"#).unwrap();
        fs::write(data.root.join("GamesConfig/new.json"), "{}").unwrap();
        fs::write(app.config.join("ui-state.json"), r#"{"changed":true}"#).unwrap();
        fs::write(data.root.join("local_library/art/x/hero-1.png"), "new art").unwrap();
        fs::write(data.root.join("tools/proton/new"), "x").unwrap();

        let done = restore(&data, &app, &made.path, &[Part::Collection, Part::Settings]).unwrap();
        assert_eq!(done.parts, [Part::Collection, Part::Settings]);
        assert_eq!(fs::read_to_string(data.root.join("local_library/library.json")).unwrap(), r#"{"games":{"a":{},"b":{}}}"#);
        assert!(!data.root.join("GamesConfig/new.json").exists());
        assert_eq!(fs::read_to_string(app.config.join("ui-state.json")).unwrap(), "{}");
        assert_eq!(fs::read_to_string(data.root.join("local_library/art/x/hero-1.png")).unwrap(), "new art");
        assert!(data.root.join("tools/proton/new").exists());
        assert!(data.root.join("local_library/heroes/1.jpg").exists());
        assert_eq!(done.rewritten, 0);

        let other = DataPaths::at(d.path().join("moved"));
        let other_app = AppPaths { config: d.path().join("moved-config"), cache: d.path().join("moved-cache") };
        let done = restore(&other, &other_app, &made.path, &Part::ALL).unwrap();
        assert!(done.rewritten >= 1);
        let moved = other.root.to_string_lossy().replace('\\', "/");
        assert_eq!(fs::read_to_string(other.root.join("GamesConfig/g.json")).unwrap(), format!(r#"{{"winePrefix":"{moved}/prefixes/g"}}"#));
        assert_eq!(fs::read_to_string(other.root.join("legendaryConfig/legendary/user.json")).unwrap(), "token");
    }

    #[test]
    fn a_backup_from_windows_has_its_escaped_folders_rewritten() {
        let m = Manifest {
            format: FORMAT,
            app_version: String::new(),
            created_at: String::new(),
            reason: Reason::Manual,
            host: String::new(),
            home: r"C:\Users\a".into(),
            data_root: r"C:\Users\a\AppData\Roaming\heronite\data".into(),
            config_root: r"C:\Users\a\AppData\Roaming\heronite\config".into(),
            parts: Vec::new(),
            summary: Default::default(),
            files: Vec::new(),
        };
        let data = DataPaths::at("/new/data");
        let app = AppPaths { config: "/new/config".into(), cache: "/new/cache".into() };
        let text = r#"{"winePrefix":"C:\\Users\\a\\AppData\\Roaming\\heronite\\data\\prefixes\\g","x":"C:\\Users\\a\\Games"}"#;
        let out = String::from_utf8(rewrite_paths("GamesConfig/g.json", text.as_bytes(), &rewrites(&m, &data, &app)).unwrap()).unwrap();
        let home = snapshot::dirs_home().replace('\\', "/");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["winePrefix"], r"/new/data\prefixes\g");
        assert_eq!(value["x"], format!(r"{home}\Games"));
    }

    #[test]
    fn a_damaged_backup_changes_nothing() {
        let _s = crate::tests::serial();
        let d = tempfile::tempdir().unwrap();
        let (data, app) = fixture(d.path());
        let folder = d.path().join("backups");
        fs::create_dir(&folder).unwrap();
        let made = snapshot::create(&data, &app, &folder, &Part::ALL, Reason::Manual, Local::now()).unwrap();
        fs::write(made.path.join("data/config.json"), "{}!").unwrap();
        fs::write(data.root.join("local_library/library.json"), "now").unwrap();
        let err = restore(&data, &app, &made.path, &[Part::Collection]).unwrap_err();
        assert_eq!(err.downcast_ref::<Error>(), Some(&Error::Damaged("config.json".into())));
        assert_eq!(fs::read_to_string(data.root.join("local_library/library.json")).unwrap(), "now");
        assert!(prepare(&data, &app, &made.path, &[Part::Collection], &folder).is_err());
        assert!(!app.config.join(PENDING_FILE).exists());
    }

    #[test]
    fn this_pc_keeps_its_sync_identity() {
        let _s = crate::tests::serial();
        let d = tempfile::tempdir().unwrap();
        let (data, app) = fixture(d.path());
        let folder = d.path().join("backups");
        fs::create_dir(&folder).unwrap();
        let prefs = |path: &Path| serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).unwrap();
        let theirs = r#"{"library":"auto","saves":"auto","deviceId":"other","deviceName":"Desk","deviceFolder":"Desk"}"#;
        fs::write(app.sync_prefs(), theirs).unwrap();
        let made = snapshot::create(&data, &app, &folder, &Part::ALL, Reason::Manual, Local::now()).unwrap();

        fs::write(app.sync_prefs(), r#"{"library":"off","deviceId":"this","deviceFolder":"Deck"}"#).unwrap();
        restore(&data, &app, &made.path, &[Part::Settings]).unwrap();
        let v = prefs(&app.sync_prefs());
        assert_eq!((v["library"].as_str(), v["saves"].as_str()), (Some("auto"), Some("auto")), "the settings come back");
        assert_eq!((v["deviceId"].as_str(), v["deviceFolder"].as_str()), (Some("this"), Some("Deck")));
        assert!(v.get("deviceName").is_none(), "this PC had none");

        fs::remove_file(app.sync_prefs()).unwrap();
        restore(&data, &app, &made.path, &[Part::Settings]).unwrap();
        let v = prefs(&app.sync_prefs());
        assert!(IDENTITY.iter().all(|k| v.get(k).is_none()), "{v}");
        assert_eq!(v["library"], "auto");

        fs::remove_file(app.sync_prefs()).unwrap();
        let before =
            snapshot::create(&data, &app, &folder, &Part::ALL, Reason::Manual, Local::now() + chrono::Duration::minutes(1)).unwrap();
        fs::write(app.sync_prefs(), r#"{"library":"auto","deviceId":"this"}"#).unwrap();
        restore(&data, &app, &before.path, &[Part::Settings]).unwrap();
        assert_eq!(prefs(&app.sync_prefs()), serde_json::json!({"deviceId": "this"}));
        fs::write(app.sync_prefs(), r#"{"library":"auto","deviceId":"this"}"#).unwrap();
        restore(&data, &app, &before.path, &[Part::Collection]).unwrap();
        assert_eq!(prefs(&app.sync_prefs())["library"], "auto");
    }
}
