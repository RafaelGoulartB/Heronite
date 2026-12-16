//! Programs hidden from "Add games from a folder" (`DataPaths::scan_hidden`),
//! so searching the same folder again does not offer them.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::models::Extra;
use crate::paths::DataPaths;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HiddenFile {
    /// Full paths, in the order they were hidden.
    #[serde(default)]
    programs: Vec<String>,
    #[serde(flatten)]
    extra: Extra,
}

/// How two paths compare: Windows paths ignore case and the slash used.
pub fn path_key(path: &str) -> String {
    let p = path.trim().trim_end_matches(['/', '\\']);
    if cfg!(windows) {
        p.replace('/', "\\").to_lowercase()
    } else {
        p.to_string()
    }
}

/// The hidden programs' full paths.
pub fn load(paths: &DataPaths) -> Vec<String> {
    json_store::read::<HiddenFile>(&paths.scan_hidden()).map(|f| f.programs).unwrap_or_default()
}

/// Hides `programs` (`hide`) or shows them again. One write, none when
/// nothing changes.
pub fn set(paths: &DataPaths, programs: &[String], hide: bool) -> Result<()> {
    if programs.is_empty() {
        return Ok(());
    }
    let keys: Vec<String> = programs.iter().map(|p| path_key(p)).collect();
    json_store::update_if_changed::<HiddenFile, _>(&paths.scan_hidden(), |file| {
        file.programs.retain(|p| !keys.contains(&path_key(p)));
        if hide {
            file.programs.extend(programs.iter().filter(|p| !p.trim().is_empty()).cloned());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_programs_are_kept_once_and_shown_again() {
        let dir = tempfile::tempdir().unwrap();
        let p = DataPaths::at(dir.path());
        assert!(load(&p).is_empty());
        set(&p, &["/g/A/diag.exe".into(), "/g/B/tool.exe".into()], true).unwrap();
        set(&p, &["/g/A/diag.exe".into()], true).unwrap();
        assert_eq!(load(&p), ["/g/B/tool.exe", "/g/A/diag.exe"]);
        set(&p, &["/g/B/tool.exe/".into()], false).unwrap();
        assert_eq!(load(&p), ["/g/A/diag.exe"]);
    }

    #[test]
    fn other_fields_are_kept_and_a_broken_file_reads_empty() {
        let dir = tempfile::tempdir().unwrap();
        let p = DataPaths::at(dir.path());
        std::fs::create_dir_all(p.scan_hidden().parent().unwrap()).unwrap();
        std::fs::write(p.scan_hidden(), "not json").unwrap();
        assert!(load(&p).is_empty());
        std::fs::write(p.scan_hidden(), r#"{"programs":["/x.exe"],"note":1}"#).unwrap();
        set(&p, &["/y.exe".into()], true).unwrap();
        let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p.scan_hidden()).unwrap()).unwrap();
        assert_eq!(raw["note"], 1);
        assert_eq!(load(&p), ["/x.exe", "/y.exe"]);
    }
}
