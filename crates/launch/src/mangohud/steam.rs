//! MangoHud in Steam games. Steam starts its games with its own launch options, which Game
//! defaults cannot reach: with [`KEY`] on, each one gets, once, a line that points MangoHud at
//! [`path`]. Whether the HUD starts hidden, and how it looks, change in that file only (MangoHud
//! reads it again even in a running game).

use std::path::{Path, PathBuf};

use crate::fps_limit::KEY_MANGOHUD_HIDDEN;
use crate::probe::Probe;
use crate::settings::GlobalSettings;

use super::conf;

/// Game defaults: their MangoHud reaches Steam games too.
pub const KEY: &str = "heroniteMangohudSteam";
/// The settings Steam games read, beside the user's: Steam's Flatpak may read that folder.
pub const FILE_NAME: &str = "heronite-steam.conf";

const HEADER: &str = "# MangoHud settings of Steam games (Game defaults → MangoHud → Also in Steam games), written by\n# Heronite from MangoHud.conf (Settings → MangoHud): changes made here are replaced.";

/// What Game defaults ask of Steam games: MangoHud in them, starting hidden (`Some(true)`) or
/// shown, or not (`None`).
pub fn wanted(global: &GlobalSettings) -> Option<bool> {
    (global.flag(KEY) && global.flag("showMangohud")).then(|| global.flag(KEY_MANGOHUD_HIDDEN))
}

/// [`FILE_NAME`] in the host's MangoHud folder (Steam reads it, not Heronite's sandbox).
pub fn path(probe: &dyn Probe) -> PathBuf {
    let dir = match heronite_platform::flatpak::active() {
        true => heronite_platform::flatpak::host_xdg("XDG_CONFIG_HOME", ".config").unwrap_or_else(|| conf::config_dir(probe)),
        false => conf::config_dir(probe),
    };
    dir.join("MangoHud").join(FILE_NAME)
}

/// The file's text: the user's settings (`user`, without what the in-game overlay adds) and,
/// starting hidden, `no_display`.
pub fn text(user: &str, hidden: bool) -> String {
    let mut out = format!("{HEADER}\n");
    let user = conf::without_blocks(user);
    let user = user.trim_end();
    if !user.is_empty() {
        out.push_str(user);
        out.push('\n');
    }
    if hidden {
        out.push_str("no_display=1\n");
    }
    out
}

/// Writes the file from the user's settings (else `/etc/MangoHud.conf`, as MangoHud would read).
pub fn write(probe: &dyn Probe, hidden: bool) -> std::io::Result<PathBuf> {
    let user = conf::user_config_path(probe);
    let source = if user.is_file() { user } else { PathBuf::from("/etc/MangoHud.conf") };
    let target = path(probe);
    write_from(&source, &target, hidden)?;
    Ok(target)
}

fn write_from(source: &Path, target: &Path, hidden: bool) -> std::io::Result<()> {
    let old = conf::read_text(target).unwrap_or_default();
    let mut new = text(&conf::read_text(source).unwrap_or_default(), hidden);
    // What the in-game overlay put in it for a running game stays until that game ends (the
    // overlay takes it out then).
    new.push_str(&conf::blocks(&old));
    if old == new {
        return Ok(());
    }
    conf::write_in_place(target, &new)
}

/// Writes the file again when Steam games use it (the user's settings or Game defaults changed).
pub fn refresh(global: &GlobalSettings, probe: &dyn Probe) -> std::io::Result<()> {
    match wanted(global) {
        Some(hidden) if path(probe).is_file() => write(probe, hidden).map(|_| ()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_the_users_settings_and_whether_it_starts_hidden() {
        let user = "fps\ngpu_stats\n# Heronite: HUD shown or hidden by the in-game overlay (removed when the game ends)\nno_display=1\n";
        assert_eq!(text(user, false), format!("{HEADER}\nfps\ngpu_stats\n"));
        assert_eq!(text(user, true), format!("{HEADER}\nfps\ngpu_stats\nno_display=1\n"));
        assert_eq!(text("", true), format!("{HEADER}\nno_display=1\n"));
    }

    #[test]
    fn only_game_defaults_with_mangohud_on_reach_steam() {
        let g = |pairs: &[(&str, bool)]| {
            GlobalSettings::from_defaults(pairs.iter().map(|(k, v)| (k.to_string(), serde_json::Value::Bool(*v))).collect())
        };
        assert_eq!(wanted(&g(&[(KEY, true), ("showMangohud", true), (KEY_MANGOHUD_HIDDEN, true)])), Some(true));
        assert_eq!(wanted(&g(&[(KEY, true), ("showMangohud", true)])), Some(false));
        assert_eq!(wanted(&g(&[(KEY, true)])), None);
        assert_eq!(wanted(&g(&[("showMangohud", true)])), None);
    }

    #[test]
    fn the_file_is_written_in_place_and_only_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (source, target) = (dir.path().join("MangoHud.conf"), dir.path().join(FILE_NAME));
        std::fs::write(&source, "fps\n").unwrap();
        write_from(&source, &target, true).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), text("fps\n", true));
        write_from(&source, &target, false).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), text("fps\n", false));
        write_from(&dir.path().join("none.conf"), &target, false).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), text("", false));
    }

    #[test]
    fn what_the_overlay_shows_or_hides_in_a_running_game_stays_when_it_is_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let (source, target) = (dir.path().join("MangoHud.conf"), dir.path().join(FILE_NAME));
        std::fs::write(&source, "fps\n").unwrap();
        write_from(&source, &target, true).unwrap();
        // The overlay shows the HUD of a Steam game that reads this file.
        let block = "# Heronite: HUD shown or hidden by the in-game overlay (removed when the game ends)\nno_display=0\n";
        let mut now = std::fs::read_to_string(&target).unwrap();
        now.push_str(block);
        std::fs::write(&target, &now).unwrap();
        // The look changes meanwhile (Settings → MangoHud).
        std::fs::write(&source, "fps\nram\n").unwrap();
        write_from(&source, &target, true).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), format!("{}{block}", text("fps\nram\n", true)));
    }
}
