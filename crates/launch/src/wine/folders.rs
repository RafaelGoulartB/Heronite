//! Resolve Windows known folders for installed games, including Wine and Proton.

use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use heronite_platform::dirs::{self, WindowsFolder};

use crate::cloud;
use crate::settings::GameSettings;

pub fn prefix(settings: &GameSettings) -> PathBuf {
    let mut root = PathBuf::from(&settings.wine_prefix);
    if settings.wine_version.kind == "proton" {
        root.push("pfx");
    }
    root
}

/// Wine records the Windows user's actual directories, which can differ from $USER.
pub fn known(prefix: Option<&Path>, folder: WindowsFolder) -> Result<PathBuf> {
    let Some(root) = prefix else {
        return dirs::windows_folder(folder).context("Unknown Windows folder");
    };
    ensure!(root.is_absolute(), "Missing Wine prefix");
    let key = match folder {
        WindowsFolder::LocalAppData => "Local AppData",
        WindowsFolder::LocalAppDataLow => "{A520A1A4-1780-4FF6-BD18-167343C5AF16}",
        WindowsFolder::RoamingAppData => "AppData",
        WindowsFolder::Documents => "Personal",
        WindowsFolder::SavedGames => "{4C5C32FF-BB9D-43B0-B5B4-2D72E54EAAA4}",
    };
    let reg = std::fs::read_to_string(root.join("user.reg"))?;
    let mut shell = false;
    for line in reg.lines() {
        if line.starts_with('[') {
            shell = line.split_once(']').is_some_and(|(section, _)| {
                section.eq_ignore_ascii_case(r"[Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Shell Folders")
            });
        } else if shell {
            let Some((name, value)) = line.split_once('=') else { continue };
            if name.trim_matches('"').eq_ignore_ascii_case(key) {
                let path =
                    value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).context("Malformed Wine shell folder")?.replace(r"\\", "/");
                let rel = path.strip_prefix("C:/").or_else(|| path.strip_prefix("c:/")).context("Unknown Wine drive")?;
                ensure!(cloud::valid_relative(rel), "Invalid Wine shell folder");
                return Ok(root.join("drive_c").join(rel));
            }
        }
    }
    bail!("No Wine shell folder for {key}")
}
