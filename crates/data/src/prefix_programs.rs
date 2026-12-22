//! The programs run in a Wine prefix with "Run .exe in prefix"
//! (`local_library/prefix-programs.json`), so the button can offer them
//! again: `{ "prefixes": { "<prefix folder>": ["<program>", ...] } }`, the
//! newest first, at most [`MAX`] a prefix. Kept by prefix, not by game: a
//! prefix that several games share shares its list. Other fields in the file
//! are kept on write.

use anyhow::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::models::Extra;
use crate::paths::DataPaths;

/// The global setting (`config.json`'s `defaultSettings`) that turns the list
/// on; on when missing.
pub const KEY: &str = "rememberPrefixPrograms";
/// Programs kept for each prefix.
pub const MAX: usize = 8;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    prefixes: IndexMap<String, Vec<String>>,
    #[serde(flatten)]
    extra: Extra,
}

/// The same folder written with or without a trailing slash is one prefix.
fn key(prefix: &str) -> &str {
    let t = prefix.trim();
    match t.trim_end_matches(['/', '\\']) {
        "" => t,
        k => k,
    }
}

/// The programs run in `prefix`, the newest first.
pub fn recent(paths: &DataPaths, prefix: &str) -> Vec<String> {
    let file: File = json_store::read(&paths.prefix_programs()).unwrap_or_default();
    file.prefixes.get(key(prefix)).cloned().unwrap_or_default()
}

/// Puts `program` first in `prefix`'s list, keeping [`MAX`].
pub fn record(paths: &DataPaths, prefix: &str, program: &str) -> Result<()> {
    let (prefix, program) = (key(prefix), program.trim());
    if prefix.is_empty() || program.is_empty() {
        return Ok(());
    }
    json_store::update::<File, _>(&paths.prefix_programs(), |file| {
        let list = file.prefixes.entry(prefix.to_owned()).or_default();
        list.retain(|p| p != program);
        list.insert(0, program.to_owned());
        list.truncate(MAX);
        Ok(())
    })
}

/// Empties `prefix`'s list.
pub fn clear(paths: &DataPaths, prefix: &str) -> Result<()> {
    json_store::update::<File, _>(&paths.prefix_programs(), |file| {
        file.prefixes.shift_remove(key(prefix));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_first_once_each_and_at_most_max() {
        let dir = tempfile::tempdir().unwrap();
        let p = DataPaths::at(dir.path());
        assert!(recent(&p, "/pfx").is_empty());
        record(&p, "/pfx", "/g/a.exe").unwrap();
        record(&p, "/pfx/", "/g/b.exe").unwrap();
        record(&p, "/pfx", "/g/a.exe").unwrap();
        assert_eq!(recent(&p, "/pfx/"), ["/g/a.exe", "/g/b.exe"]);
        for i in 0..MAX + 2 {
            record(&p, "/pfx", &format!("/g/{i}.exe")).unwrap();
        }
        let list = recent(&p, "/pfx");
        assert_eq!(list.len(), MAX);
        assert_eq!(list[0], format!("/g/{}.exe", MAX + 1));
        // Another prefix has its own list.
        assert!(recent(&p, "/other").is_empty());
    }

    #[test]
    fn clear_empties_one_prefix_and_keeps_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let p = DataPaths::at(dir.path());
        std::fs::create_dir_all(p.prefix_programs().parent().unwrap()).unwrap();
        std::fs::write(p.prefix_programs(), r#"{"prefixes": {"/a": ["/x.exe"], "/b": ["/y.exe"]}, "other": 1}"#).unwrap();
        clear(&p, "/a").unwrap();
        assert!(recent(&p, "/a").is_empty());
        assert_eq!(recent(&p, "/b"), ["/y.exe"]);
        let raw = std::fs::read_to_string(p.prefix_programs()).unwrap();
        assert!(raw.contains("\"other\""), "{raw}");
    }

    #[test]
    fn nothing_is_kept_without_a_prefix_or_a_program() {
        let dir = tempfile::tempdir().unwrap();
        let p = DataPaths::at(dir.path());
        record(&p, " ", "/g/a.exe").unwrap();
        record(&p, "/pfx", "  ").unwrap();
        assert!(!p.prefix_programs().exists());
    }
}
