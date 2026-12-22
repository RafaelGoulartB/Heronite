//! Where the builds Heronite downloads go: a folder of the data folder, or the one the user
//! picked. Each emulator gets a `<catalog id>` folder there. Changing the folder moves nothing:
//! the emulators downloaded before stay where they are and keep working.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use heronite_data::{json_store, AppPaths, DataPaths};
use heronite_i18n::tr;
use serde_json::json;

const FOLDER: &str = "downloadsFolder";

/// Where downloads go unless the user picked a folder: `<data>/tools/emulators`.
pub fn default_downloads_dir(paths: &DataPaths) -> PathBuf {
    paths.tools_dir().join("emulators")
}

/// The folder the user picked, when there is one.
pub fn chosen_downloads_dir(app: &AppPaths) -> Option<PathBuf> {
    let value = json_store::read_value(&app.emulator_install_prefs()).ok()?;
    let folder = PathBuf::from(value.get(FOLDER)?.as_str()?);
    folder.is_absolute().then_some(folder)
}

/// Where the next download goes.
pub fn downloads_dir(paths: &DataPaths, app: &AppPaths) -> PathBuf {
    chosen_downloads_dir(app).unwrap_or_else(|| default_downloads_dir(paths))
}

/// Remembers `folder` for the next downloads; `None` goes back to the default.
pub fn set_downloads_dir(app: &AppPaths, folder: Option<&Path>) -> Result<()> {
    json_store::update_value(&app.emulator_install_prefs(), |doc| {
        if !doc.is_object() {
            *doc = json!({});
        }
        match folder {
            Some(folder) => doc[FOLDER] = json!(folder.to_string_lossy()),
            None => {
                doc.as_object_mut().map(|o| o.remove(FOLDER));
            }
        }
        Ok(())
    })
}

/// Whether emulators can be downloaded into `folder` and run from there: it is made when missing,
/// written to, and on Linux a file there must keep the permission to run (a FAT or exFAT disk
/// does not). The error is translated. Blocking.
pub fn check_downloads_dir(folder: &Path) -> Result<(), String> {
    let cannot_write = |e: &dyn std::fmt::Display| tr!("Heronite cannot write to {path}: {error}", path = folder.display(), error = e);
    if !folder.is_absolute() {
        return Err(cannot_write(&"not a full path"));
    }
    fs::create_dir_all(folder).map_err(|e| cannot_write(&e))?;
    let probe = folder.join(format!(".heronite-{}", uuid::Uuid::new_v4()));
    fs::write(&probe, b"").map_err(|e| cannot_write(&e))?;
    // Windows runs a program from any folder.
    let runs = cfg!(windows)
        || (heronite_platform::fs::make_executable(&probe).is_ok()
            && fs::metadata(&probe).is_ok_and(|m| heronite_platform::fs::is_executable(&probe, &m)));
    let _ = fs::remove_file(&probe);
    if runs {
        Ok(())
    } else {
        Err(tr!("Programs cannot run from {path}. Choose a folder on another disk.", path = folder.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_picked_is_remembered_until_it_is_reset() {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path().join("data"));
        let app = AppPaths::for_data(&paths);
        assert_eq!(downloads_dir(&paths, &app), paths.tools_dir().join("emulators"));
        let picked = d.path().join("Applications");
        set_downloads_dir(&app, Some(&picked)).unwrap();
        assert_eq!(chosen_downloads_dir(&app), Some(picked.clone()));
        assert_eq!(downloads_dir(&paths, &app), picked);
        set_downloads_dir(&app, None).unwrap();
        assert_eq!(chosen_downloads_dir(&app), None);
        assert_eq!(downloads_dir(&paths, &app), default_downloads_dir(&paths));
    }

    #[test]
    fn a_folder_is_made_and_tried_before_it_is_accepted() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("a/b");
        check_downloads_dir(&folder).unwrap();
        assert!(folder.is_dir());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "the probe file is gone");
        assert!(check_downloads_dir(Path::new("relative")).is_err());
        // A file is in the way.
        fs::write(d.path().join("file"), b"").unwrap();
        assert!(check_downloads_dir(&d.path().join("file/inside")).unwrap_err().contains("cannot write"));
    }
}
