use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::steam_roots::{kind_of_root, SteamKind};
use heronite_data::DataPaths;
use heronite_launch::settings::GlobalSettings;
use heronite_launch::steam::SteamLocator;
use heronite_launch::SystemProbe;

use crate::types::WineConfig;

const PREFIX: &str = "heronite-";
const MANIFEST: &str = "compatibilitytool.vdf";
const MARK: &str = "// Written by Heronite";

/// Brings the registrations in line with `tools/proton` and the setting.
/// Blocking (a few small files).
pub fn sync(data_paths: &DataPaths) {
    let cfg = WineConfig::load(data_paths);
    let Some(steam_tools) = steam_folder(data_paths).as_deref().and_then(steam_tools_dir) else { return };
    let proton = data_paths.tools_dir().join("proton");
    let builds = if cfg.download_proton_to_steam { builds(&proton) } else { Vec::new() };
    if let Err(e) = sync_into(&steam_tools, &proton, &builds) {
        log::warn!("Could not register Heronite's Proton builds with Steam in {}: {e}", steam_tools.display());
    }
}

/// The Steam folder in use: the chosen one, else the one of the Steam that runs or is found. `None`
/// when no Steam is installed.
pub fn steam_folder(data_paths: &DataPaths) -> Option<PathBuf> {
    let steam = SteamLocator::detect(&GlobalSettings::load(data_paths), &SystemProbe).steam_path;
    steam.join("steam.sh").exists().then_some(steam)
}

/// Where builds are registered for `steam`. `None` for a Flatpak's, which does not see Heronite's
/// folder: only the builds installed in its own reach it ([`crate::install::install_dir_for`]).
fn steam_tools_dir(steam: &Path) -> Option<PathBuf> {
    (kind_of_root(steam) != SteamKind::Flatpak).then(|| steam.join("compatibilitytools.d"))
}

/// Whether the Steam in use is a Flatpak, which gets only the builds installed from now on.
pub fn steam_is_flatpak(data_paths: &DataPaths) -> bool {
    steam_folder(data_paths).is_some_and(|steam| kind_of_root(&steam) == SteamKind::Flatpak)
}

fn builds(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let path = e.path();
            (!name.starts_with('.') && path.join("proton").is_file() && path.join("toolmanifest.vdf").is_file()).then_some((name, path))
        })
        .collect();
    out.sort();
    out
}

fn sync_into(steam_tools: &Path, proton: &Path, builds: &[(String, PathBuf)]) -> std::io::Result<()> {
    let wanted: Vec<(String, String)> = builds.iter().map(|(name, path)| (format!("{PREFIX}{name}"), manifest(name, path))).collect();
    if let Ok(rd) = fs::read_dir(steam_tools) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(PREFIX) && !wanted.iter().any(|(w, _)| *w == name) && is_ours(&e.path()) && is_here(&e.path(), proton) {
                fs::remove_file(e.path().join(MANIFEST))?;
                fs::remove_dir(e.path())?;
            }
        }
    }
    for (name, text) in &wanted {
        let dir = steam_tools.join(name);
        let file = dir.join(MANIFEST);
        if fs::read_to_string(&file).is_ok_and(|t| t == *text) {
            continue;
        }
        if dir.exists() && !is_ours(&dir) {
            log::warn!("{} is not Heronite's; leaving it alone", dir.display());
            continue;
        }
        if dir.exists() && !is_here(&dir, proton) {
            log::info!("{} belongs to another Heronite data folder; leaving it alone", dir.display());
            continue;
        }
        fs::create_dir_all(&dir)?;
        heronite_data::temps::write_atomic(&file, text.as_bytes(), None)?;
    }
    Ok(())
}

fn is_ours(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else { return false };
    let names: Vec<_> = rd.flatten().map(|e| e.file_name()).collect();
    names.len() == 1 && names[0] == MANIFEST && fs::read_to_string(dir.join(MANIFEST)).is_ok_and(|t| t.starts_with(MARK))
}

fn is_here(dir: &Path, proton: &Path) -> bool {
    let Ok(text) = fs::read_to_string(dir.join(MANIFEST)) else { return true };
    let doc = crate::vdf::parse(&text);
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let path =
        doc.get("compatibilitytools").and_then(|c| c.get("compat_tools")).and_then(|t| t.get(&name)).and_then(|t| t.get("install_path"));
    path.and_then(|p| p.as_str()).map(Path::new).is_none_or(|p| p.starts_with(proton) || !p.exists())
}

fn manifest(name: &str, path: &Path) -> String {
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "{MARK} for its Wine Manager; removed with the build.\n\
         \"compatibilitytools\"\n{{\n  \"compat_tools\"\n  {{\n    \"{PREFIX}{tool}\"\n    {{\n      \
         \"install_path\" \"{path}\"\n      \"display_name\" \"{tool} (Heronite)\"\n      \
         \"from_oslist\" \"windows\"\n      \"to_oslist\" \"linux\"\n    }}\n  }}\n}}\n",
        tool = quote(name),
        path = quote(&path.to_string_lossy()),
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn build(tools: &Path, name: &str) -> PathBuf {
        let dir = tools.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("proton"), "").unwrap();
        fs::write(dir.join("toolmanifest.vdf"), "").unwrap();
        dir
    }

    #[test]
    fn a_flatpak_steam_gets_builds_in_its_own_folder_and_no_registration() {
        use crate::install::install_dir_for;
        use crate::types::WineVersionInfo;
        let paths = DataPaths::at("/data");
        let ge = WineVersionInfo { kind: "GE-Proton".into(), ..Default::default() };
        let to_steam = WineConfig { download_proton_to_steam: true, ..Default::default() };
        let native = Path::new("/home/u/.local/share/Steam");
        let flatpak = Path::new("/home/u/.var/app/com.valvesoftware.Steam/.local/share/Steam");
        for steam in [native, flatpak] {
            assert_eq!(install_dir_for(&paths, &to_steam, Some(steam), &ge), steam.join("compatibilitytools.d"));
            assert_eq!(install_dir_for(&paths, &WineConfig::default(), Some(steam), &ge), paths.tools_dir().join("proton"));
        }
        assert_eq!(install_dir_for(&paths, &to_steam, None, &ge), paths.tools_dir().join("proton"));
        assert_eq!(steam_tools_dir(native), Some(native.join("compatibilitytools.d")));
        assert_eq!(steam_tools_dir(flatpak), None);
    }

    #[cfg(unix)]
    #[test]
    fn registers_builds_and_removes_only_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let tools = dir.path().join("tools/proton");
        let steam = dir.path().join("Steam/compatibilitytools.d");
        let ge = build(&tools, "GE-Proton-latest");
        fs::create_dir_all(tools.join("half-extracted")).unwrap();
        fs::create_dir_all(steam.join("heronite-other")).unwrap();
        fs::write(steam.join("heronite-other").join(MANIFEST), "\"compatibilitytools\" {}").unwrap();

        sync_into(&steam, &tools, &builds(&tools)).unwrap();
        let text = fs::read_to_string(steam.join("heronite-GE-Proton-latest").join(MANIFEST)).unwrap();
        assert!(text.starts_with(MARK));
        assert!(text.contains("\"heronite-GE-Proton-latest\""));
        assert!(text.contains(&format!("\"install_path\" \"{}\"", ge.display())));
        assert!(text.contains("\"display_name\" \"GE-Proton-latest (Heronite)\""));
        assert!(!steam.join("heronite-half-extracted").exists());

        fs::remove_dir_all(&ge).unwrap();
        sync_into(&steam, &tools, &builds(&tools)).unwrap();
        assert!(!steam.join("heronite-GE-Proton-latest").exists());
        assert!(steam.join("heronite-other").join(MANIFEST).exists());
    }
}
