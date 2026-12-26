//! Backing up one game: scan its saves, copy them into a dated backup
//! folder with a `manifest.json`, record the last backup.

pub use heronite_saves::engine::backup::*;

use heronite_i18n::tr;

/// The desktop notification `(title, body)` for a finished backup.
pub fn notification(result: &SavesBackupResult, title: &str) -> Option<(String, String)> {
    if !result.ran {
        return None;
    }
    let body = match &result.backup_path {
        Some(p) => tr!("Saved {name} to {path}", name = title, path = p),
        None => tr!("Saved a backup for {name}", name = title),
    };
    Some(("Heronite".into(), body))
}
