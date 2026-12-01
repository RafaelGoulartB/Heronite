//! The moments ([`crate::manifest::Moment`]) due at boot, found before the
//! first window draws: only small files are read (each installed
//! extension's `install.json` and `extension.toml`, and its
//! `settings.json` when a moment depends on a setting), never its modules
//! or assets, and no process starts. What is found here is only a promise:
//! the extension is loaded, checked and started as usual, and a moment
//! whose extension does not load (or answers no frame) simply never shows.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::manifest::{self, Manifest, MomentKind, MomentMode};
use crate::package::RECORD;
use crate::storage::SETTINGS_FILE;
use crate::store::{InstallRecord, DATA_DIR, PACKAGES_DIR};

/// An extension with a moment due now, and the surface the host opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueMoment {
    pub ext_id: String,
    pub surface: String,
}

/// The `boot` moments for `mode` (see [`due_moments`]).
pub fn boot_moments(root: &Path, dev: &[PathBuf], mode: MomentMode) -> Vec<DueMoment> {
    due_moments(root, dev, MomentKind::Boot, mode)
}

/// The moments `kind` for `mode` of the extensions installed under the data
/// folder `root` (enabled, not stopped) and of the development folders
/// `dev` (which win over an installed copy of the same id), in id order.
pub fn due_moments(root: &Path, dev: &[PathBuf], kind: MomentKind, mode: MomentMode) -> Vec<DueMoment> {
    let mut found: Vec<(String, Manifest)> = Vec::new();
    for dir in dev {
        if let Some(m) = read_manifest(dir) {
            found.push((m.id.clone(), m));
        }
    }
    let packages = root.join(PACKAGES_DIR);
    let mut installed: Vec<PathBuf> = std::fs::read_dir(&packages)
        .map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    installed.sort();
    for dir in installed {
        let Some(id) = dir.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
        if id.starts_with('.') || found.iter().any(|(f, _)| *f == id) {
            continue;
        }
        let record: Option<InstallRecord> = std::fs::read_to_string(dir.join(RECORD)).ok().and_then(|t| serde_json::from_str(&t).ok());
        if !record.is_some_and(|r| r.enabled && r.stopped_reason.is_none()) {
            continue;
        }
        if let Some(m) = read_manifest(&dir).filter(|m| m.id == id) {
            found.push((id, m));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::new();
    for (id, m) in found {
        if !m.supports_current_os() {
            continue;
        }
        let due = m.contributes.moments.iter().find(|x| x.on == kind && (kind == MomentKind::ConsoleEnter || x.for_mode(mode)));
        let Some(moment) = due else { continue };
        if let Some(key) = &moment.when_setting {
            if !setting_set(&root.join(DATA_DIR).join(&id), &m, key) {
                continue;
            }
        }
        out.push(DueMoment { ext_id: id, surface: moment.surface.clone() });
    }
    out
}

fn read_manifest(dir: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(dir.join(manifest::MANIFEST_FILE)).ok()?;
    manifest::parse(&text).ok()
}

/// Whether setting `key` of `m` has a value: stored in its `settings.json`,
/// else its default. `false`, `null`, `""`, `0` and `[]` are no value.
fn setting_set(data_dir: &Path, m: &Manifest, key: &str) -> bool {
    let stored = std::fs::read_to_string(data_dir.join(SETTINGS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Map<String, Value>>(&t).ok())
        .and_then(|map| map.get(key).cloned());
    let value = stored.or_else(|| m.settings.field(key).and_then(|f| f.default.clone()));
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"
api = 1
id = "intro"
name = "Intro"
version = "1.0.0"
author = "Someone"
main = "main.js"

[[settings]]
key = "desktopVideo"
type = "text"
label = "Desktop video"

[[settings]]
key = "console"
type = "switch"
label = "In console mode"
default = true

[[contributes.moments]]
on = "boot"
surface = "intro"
modes = ["console"]
when_setting = "console"

[[contributes.moments]]
on = "boot"
surface = "intro"
modes = ["desktop"]
when_setting = "desktopVideo"
"#;

    fn install(root: &Path, enabled: bool) {
        let dir = root.join(PACKAGES_DIR).join("intro");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(manifest::MANIFEST_FILE), MANIFEST).unwrap();
        let record = InstallRecord { enabled, version: "1.0.0".into(), ..Default::default() };
        std::fs::write(dir.join(RECORD), serde_json::to_string(&record).unwrap()).unwrap();
    }

    fn settings(root: &Path, json: &str) {
        let dir = root.join(DATA_DIR).join("intro");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SETTINGS_FILE), json).unwrap();
    }

    #[test]
    fn a_moment_is_due_by_mode_and_setting() {
        let t = tempfile::tempdir().unwrap();
        install(t.path(), true);
        // The console one is on by default; the desktop one needs its file.
        assert_eq!(boot_moments(t.path(), &[], MomentMode::Console).len(), 1);
        assert!(boot_moments(t.path(), &[], MomentMode::Desktop).is_empty());
        settings(t.path(), r#"{"desktopVideo":"h1","console":false}"#);
        assert!(boot_moments(t.path(), &[], MomentMode::Console).is_empty());
        assert_eq!(boot_moments(t.path(), &[], MomentMode::Desktop), vec![DueMoment { ext_id: "intro".into(), surface: "intro".into() }]);
    }

    #[test]
    fn entering_console_mode_is_a_moment_of_its_own() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join(PACKAGES_DIR).join("intro");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!("{MANIFEST}\n[[contributes.moments]]\non = \"console_enter\"\nsurface = \"intro\"\n");
        std::fs::write(dir.join(manifest::MANIFEST_FILE), manifest).unwrap();
        let record = InstallRecord { enabled: true, version: "1.0.0".into(), ..Default::default() };
        std::fs::write(dir.join(RECORD), serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(due_moments(t.path(), &[], MomentKind::ConsoleEnter, MomentMode::Console).len(), 1);
        assert_eq!(boot_moments(t.path(), &[], MomentMode::Console).len(), 1);
        assert!(
            due_moments(t.path(), &[], MomentKind::ConsoleEnter, MomentMode::Desktop).len() == 1,
            "console_enter is console's whatever the mode asked"
        );
    }

    #[test]
    fn a_disabled_extension_has_no_moment() {
        let t = tempfile::tempdir().unwrap();
        install(t.path(), false);
        assert!(boot_moments(t.path(), &[], MomentMode::Console).is_empty());
        assert!(boot_moments(Path::new("/nonexistent"), &[], MomentMode::Console).is_empty());
    }

    #[test]
    fn moments_are_checked_in_the_manifest() {
        let twice = MANIFEST.replace("modes = [\"desktop\"]", "modes = [\"console\"]");
        assert!(manifest::parse(&twice).unwrap_err().to_string().contains("another moment"));
        let unknown = MANIFEST.replace("when_setting = \"console\"", "when_setting = \"nope\"");
        assert!(manifest::parse(&unknown).unwrap_err().to_string().contains("no setting"));
    }
}
