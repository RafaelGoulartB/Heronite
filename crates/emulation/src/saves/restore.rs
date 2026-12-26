//! Restoring a backup into the game's folders as they are now, with an undo
//! copy of what the restore overwrites.

#[cfg(not(windows))]
use std::fs;
#[cfg(not(windows))]
use std::path::Path;

use heronite_i18n::tr;

pub use heronite_saves::engine::restore::{
    plan_restore, target_for_game, undo, wine_user, PlannedFile, RestoreError, RestoreOutcome, RestorePlan, RestoreStatus, RestoreTarget,
};

/// Whether Steam is running the game: on Linux its launch command carries
/// `AppId=<id>` (`reaper SteamLaunch AppId=<id> -- ...`); on Windows Steam
/// keeps it in `HKCU\Software\Valve\Steam\RunningAppID` while it runs.
pub fn steam_game_running(app_id: &str) -> bool {
    #[cfg(windows)]
    {
        use heronite_platform::registry::{dword, Hive};
        let running = dword(Hive::CurrentUser, r"Software\Valve\Steam", "RunningAppID");
        running.is_some_and(|id| id != 0 && app_id.parse::<u32>() == Ok(id))
    }
    #[cfg(not(windows))]
    {
        steam_game_running_in(Path::new("/proc"), app_id)
    }
}

#[cfg(not(windows))]
fn steam_game_running_in(proc_dir: &Path, app_id: &str) -> bool {
    if app_id.is_empty() {
        return false;
    }
    let needle = format!("AppId={app_id}");
    let Ok(entries) = fs::read_dir(proc_dir) else { return false };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .any(|e| fs::read(e.path().join("cmdline")).is_ok_and(|raw| raw.split(|b| *b == 0).any(|arg| arg == needle.as_bytes())))
}

/// Restores the selected files of `plan`, mapping engine errors to the UI's
/// messages.
pub fn apply_restore(plan: &RestorePlan, undo_root: &Path, app_name: &str) -> Result<RestoreOutcome, String> {
    heronite_saves::engine::restore::apply_restore(plan, undo_root, app_name).map_err(|e| match e {
        RestoreError::Busy => tr!("A backup is already being made.").to_string(),
        RestoreError::NoFiles => tr!("Choose at least one file to restore.").to_string(),
        RestoreError::Message(m) => m,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn steam_running_detection_checks_app_id_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let proc_dir = dir.path().join("proc");
        fs::create_dir_all(proc_dir.join("1234")).unwrap();
        fs::write(proc_dir.join("1234/cmdline"), b"reaper\0SteamLaunch\0AppId=42\0--\0").unwrap();
        fs::create_dir_all(proc_dir.join("self")).unwrap();
        assert!(steam_game_running_in(&proc_dir, "42"));
        assert!(!steam_game_running_in(&proc_dir, "4"));
        assert!(!steam_game_running_in(&proc_dir, "420"));
        assert!(!steam_game_running_in(&proc_dir, ""));
        assert!(!steam_game_running_in(&dir.path().join("missing"), "42"));
    }
}
