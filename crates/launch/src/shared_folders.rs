//! "Folders visible to Proton" (`heroniteSharedFolders`, a Heronite key in
//! Heroic's global defaults): folders outside the ones the Steam Linux
//! Runtime shares by default (home, `/mnt`, `/media`, `/run/media`, `/tmp`)
//! that games and installers run through umu / the runtime should see.
//!
//! * The runtime's container (pressure-vessel) only mounts what it is told
//!   to; `PRESSURE_VESSEL_FILESYSTEMS_RW` adds the folders. umu passes that
//!   variable through untouched (it rewrites `STEAM_COMPAT_MOUNTS`).
//! * Each folder also gets a drive letter in the prefix (`dosdevices/d:` ->
//!   the folder), so Windows file pickers list it next to `C:`. Wine already
//!   shows everything under `Z:\`, the letter is a shortcut.

use std::path::Path;

use serde_json::Value;

pub const KEY: &str = "heroniteSharedFolders";
/// Read by pressure-vessel: extra paths to mount read-write (`:`-separated).
pub const ENV_KEY: &str = "PRESSURE_VESSEL_FILESYSTEMS_RW";

/// The folders of the setting: absolute, without `:` (the list separator),
/// trailing `/` removed, no duplicates, in order.
pub fn parse(v: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(list)) = v else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for item in list {
        let Some(raw) = item.as_str() else { continue };
        let p = raw.trim();
        let p = if p.len() > 1 { p.trim_end_matches('/') } else { p };
        if p.starts_with('/') && p != "/" && !p.contains(':') && !out.iter().any(|o| o == p) {
            out.push(p.to_string());
        }
    }
    out
}

/// `PRESSURE_VESSEL_FILESYSTEMS_RW` with `folders` appended to what is
/// already set (the user's own value first). `None`: nothing to add.
pub fn container_env(folders: &[String], existing: &[Option<String>]) -> Option<String> {
    if folders.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    let all = existing.iter().flatten().flat_map(|v| v.split(':')).map(str::to_string).chain(folders.iter().cloned());
    for p in all {
        if !p.is_empty() && !parts.contains(&p) {
            parts.push(p);
        }
    }
    Some(parts.join(":"))
}

/// Folders the Steam Linux Runtime's container shares without being told.
const CONTAINER_SHARED: [&str; 4] = ["/mnt/", "/media/", "/run/media/", "/tmp/"];

/// Games run by umu or the Steam runtime see the home and a few folders
/// ([`CONTAINER_SHARED`]); a folder a launch needs elsewhere (a Vulkan
/// layer's files) is added to [`ENV_KEY`] in `env`, after what is already set.
pub(crate) fn share_with_container(env: &mut crate::env::Env, dir: &str, probe: &dyn crate::probe::Probe) {
    let home = format!("{}/", probe.home().trim_end_matches('/'));
    let inside = format!("{}/", dir.trim_end_matches('/'));
    if inside.starts_with(&home) || CONTAINER_SHARED.iter().any(|d| inside.starts_with(d)) {
        return;
    }
    let existing = [env.get(ENV_KEY).cloned().or_else(|| probe.env_var(ENV_KEY))];
    if let Some(v) = container_env(&[dir.to_string()], &existing) {
        env.insert(ENV_KEY.into(), v);
    }
}

/// Adds the folder chosen for `store` (`heronite_data::store_folders`: a
/// store client's games folder), and the ones it had before, to the folders
/// `settings` shows to Proton, so umu's container mounts them and the client
/// installs and starts its games there. Only folders that `exists` says are
/// there (an unplugged drive is left out), each once: one inside a folder
/// already shown is not added.
pub fn add_store_folder(
    settings: &mut crate::settings::GameSettings,
    global: &crate::settings::JsonMap,
    store: &str,
    home: &str,
    exists: &dyn Fn(&str) -> bool,
) {
    use heronite_data::store_folders::{before, own};
    for folder in own(global, store, home).into_iter().chain(before(global, store, home)) {
        let folder = if folder.len() > 1 { folder.trim_end_matches('/') } else { &folder }.to_string();
        let shown = settings.shared_folders.iter().any(|f| Path::new(&folder).starts_with(f));
        if folder.starts_with('/') && folder != "/" && !folder.contains(':') && !shown && exists(&folder) {
            settings.shared_folders.push(folder);
        }
    }
}

/// The `dosdevices` folder of a prefix (Proton keeps the Wine prefix in
/// `<prefix>/pfx`). `None` until Wine/Proton has created it.
fn dosdevices(prefix: &str) -> Option<std::path::PathBuf> {
    let base = Path::new(prefix);
    [base.join("pfx/dosdevices"), base.join("dosdevices")].into_iter().find(|d| d.is_dir())
}

/// Gives each folder a drive letter in the prefix (the first free one from
/// `D:`), unless a drive already points at it. Returns the drives added.
/// A prefix that does not exist yet is left alone: the next run maps them.
pub fn map_drive_letters(prefix: &str, folders: &[String]) -> Vec<(char, String)> {
    let mut added = Vec::new();
    if folders.is_empty() || prefix.trim().is_empty() {
        return added;
    }
    let Some(dir) = dosdevices(prefix) else { return added };
    for folder in folders {
        if !Path::new(folder).is_dir() {
            continue;
        }
        let taken = |letter: char| std::fs::symlink_metadata(dir.join(format!("{letter}:"))).is_ok();
        let mapped = ('a'..='y').any(|l| std::fs::read_link(dir.join(format!("{l}:"))).is_ok_and(|t| t == Path::new(folder)));
        if mapped {
            continue;
        }
        let Some(letter) = ('d'..='y').find(|l| !taken(*l)) else { break };
        match heronite_platform::fs::symlink(Path::new(folder), &dir.join(format!("{letter}:"))) {
            Ok(()) => added.push((letter.to_ascii_uppercase(), folder.clone())),
            Err(e) => log::warn!("could not map {folder} to {letter}: in {}: {e}", dir.display()),
        }
    }
    added
}

/// [`map_drive_letters`] for the prefix of `settings` (not CrossOver, whose
/// bottles are not plain prefixes), logging what it added.
pub fn map_for(settings: &crate::settings::GameSettings) {
    if settings.wine_version.kind == "crossover" {
        return;
    }
    for (letter, folder) in map_drive_letters(&settings.wine_prefix, &settings.shared_folders) {
        log::info!("{folder} is drive {letter}: in {}", settings.wine_prefix);
    }
}

/// Before running a program in a prefix that does not exist yet: creates the
/// prefix (`wineboot -u` with the same Wine/Proton) so the drive letters can
/// be added before the program starts. Without shared folders, or with a
/// prefix already there, nothing happens. Blocking (Proton takes a while to
/// build a prefix); `Ok(true)` when a prefix was created. Not run by tests.
pub fn create_prefix_first(
    ctx: &crate::PlanContext,
    probe: &dyn crate::probe::Probe,
    settings: &crate::settings::GameSettings,
) -> Result<bool, String> {
    if settings.shared_folders.is_empty() || settings.wine_version.kind == "crossover" || settings.wine_prefix.trim().is_empty() {
        return Ok(false);
    }
    if dosdevices(&settings.wine_prefix).is_some() {
        return Ok(false);
    }
    let c = crate::wine_tools::wine_command(ctx, probe, settings, vec!["wineboot".into(), "-u".into()])?;
    log::info!("creating the prefix {} before mapping shared folders", settings.wine_prefix);
    let status = std::process::Command::new(&c.program)
        .args(&c.args)
        .envs(&c.env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("Could not start {}: {e}", c.program))?;
    if !status.success() {
        log::warn!("wineboot in {} exited with {status}", settings.wine_prefix);
    }
    map_for(settings);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(unix)]
    use std::fs;

    #[test]
    fn a_folder_outside_the_home_is_shared_with_the_container() {
        use crate::env::Env;
        let probe = crate::probe::FakeProbe::new("/home/u").with_env(ENV_KEY, "/srv");
        let mut env = Env::new();
        share_with_container(&mut env, "/data/Steam/steamapps/common/Lossless Scaling", &probe);
        assert_eq!(env[ENV_KEY], "/srv:/data/Steam/steamapps/common/Lossless Scaling");
        share_with_container(&mut env, "/opt/heronite/tools/mako", &probe);
        assert_eq!(env[ENV_KEY], "/srv:/data/Steam/steamapps/common/Lossless Scaling:/opt/heronite/tools/mako");
        let mut home = Env::new();
        share_with_container(&mut home, "/home/u/.local/share/Steam/steamapps/common/Lossless Scaling", &probe);
        share_with_container(&mut home, "/home/u", &probe);
        share_with_container(&mut home, "/mnt/games/steamapps/common/Lossless Scaling", &probe);
        assert!(home.is_empty());
    }

    #[test]
    fn parses_clean_absolute_folders() {
        let v = json!(["/data", "/data/", " /games ", "relative", "/", "/a:b", 3, "/data"]);
        assert_eq!(parse(Some(&v)), vec!["/data".to_string(), "/games".to_string()]);
        assert!(parse(Some(&json!("x"))).is_empty());
        assert!(parse(None).is_empty());
    }

    #[test]
    fn a_store_clients_folder_is_shown_once() {
        let global = json!({
            "heroniteStoreFolders": {"ea": "/data/Games/EA/", "ubisoft": "/srv/Ubi", "gog": "a:b"},
            "heroniteStoreFoldersBefore": {"ea": ["/old/EA", "/gone/EA"]}
        });
        let global = global.as_object().unwrap();
        let exists = |f: &str| !f.starts_with("/gone");
        let mut s = crate::settings::GameSettings { shared_folders: vec!["/srv".into()], ..Default::default() };
        add_store_folder(&mut s, global, "ea", "/home/u", &exists);
        add_store_folder(&mut s, global, "ea", "/home/u", &exists);
        // Inside a folder shown already.
        add_store_folder(&mut s, global, "ubisoft", "/home/u", &exists);
        add_store_folder(&mut s, global, "gog", "/home/u", &exists);
        add_store_folder(&mut s, global, "rockstar", "/home/u", &exists);
        // The folder it had before is still shown, a missing one is not.
        assert_eq!(s.shared_folders, ["/srv", "/data/Games/EA", "/old/EA"]);
    }

    #[test]
    fn env_keeps_the_users_value() {
        let f = vec!["/data".to_string()];
        assert_eq!(container_env(&f, &[]), Some("/data".into()));
        assert_eq!(container_env(&f, &[Some("/srv:/data".into()), None]), Some("/srv:/data".into()));
        assert_eq!(container_env(&[], &[Some("/srv".into())]), None);
    }

    // Wine's dosdevices are symlinks: a Unix prefix.
    #[cfg(unix)]
    #[test]
    fn drive_letters_skip_used_ones_and_existing_maps() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("pfx-root");
        let dos = prefix.join("pfx/dosdevices");
        fs::create_dir_all(&dos).unwrap();
        std::os::unix::fs::symlink("/", dos.join("z:")).unwrap();
        std::os::unix::fs::symlink("/somewhere", dos.join("d:")).unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let folders = vec![a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned(), "/missing".into()];
        let prefix = prefix.to_string_lossy().into_owned();
        let added = map_drive_letters(&prefix, &folders);
        assert_eq!(added.iter().map(|(l, _)| *l).collect::<Vec<_>>(), vec!['E', 'F']);
        assert_eq!(fs::read_link(dos.join("e:")).unwrap(), a);
        // Already mapped: nothing new.
        assert!(map_drive_letters(&prefix, &folders).is_empty());
    }

    #[test]
    fn a_missing_prefix_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("new");
        assert!(map_drive_letters(&p.to_string_lossy(), &["/tmp".into()]).is_empty());
        assert!(!p.exists());
    }
}
