//! MAKO frame generation in a running game: where it reads its settings.

use std::path::PathBuf;

/// How a running game got MAKO's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mako {
    /// From this file (`MAKO_CONFIG`), which it reads again when it changes.
    File(PathBuf),
    /// From variables (`MAKO_ENV`), read once: they stay until the game ends.
    Fixed,
}

/// MAKO in the game whose process (group leader) is `game_pid`, and for a Steam game
/// (`steam_app_id`) in what Steam runs for it; `None` when the game did not start with it.
/// Blocking (`/proc`).
#[cfg(target_os = "linux")]
pub fn find(game_pid: u32, steam_app_id: Option<&str>) -> Option<Mako> {
    crate::procs::with_steam(game_pid, steam_app_id)
        .into_iter()
        .filter_map(|pid| std::fs::read(format!("/proc/{pid}/environ")).ok())
        .find_map(|env| of_environ(&env))
}

#[cfg(not(target_os = "linux"))]
pub fn find(_game_pid: u32, _steam_app_id: Option<&str>) -> Option<Mako> {
    None
}

/// `ENABLE_MAKO` is what `mako-launch` turns the layer on with: a process without it (the launcher
/// before the game, a script) says nothing.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn of_environ(env: &[u8]) -> Option<Mako> {
    let var = |key: &str| crate::procs::environ_value(env, key);
    var("ENABLE_MAKO")?;
    match var("MAKO_CONFIG").filter(|f| !f.is_empty()) {
        Some(file) if var("MAKO_ENV").is_none() => Some(Mako::File(file.into())),
        _ => Some(Mako::Fixed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variables_win_over_the_file() {
        let file = b"ENABLE_MAKO=1\0MAKO_CONFIG=/d/live/g.toml\0MAKO_PROFILE=Heronite\0".to_vec();
        assert_eq!(of_environ(&file), Some(Mako::File("/d/live/g.toml".into())));
        assert_eq!(of_environ(&[file, b"MAKO_ENV=1\0".to_vec()].concat()), Some(Mako::Fixed));
        assert_eq!(of_environ(b"ENABLE_MAKO=1\0MAKO_ENV=1\0"), Some(Mako::Fixed));
        assert_eq!(of_environ(b"MAKO_CONFIG=/d/live/g.toml\0HOME=/h\0"), None);
    }
}
