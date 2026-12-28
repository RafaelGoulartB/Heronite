use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use heronite_data::steam_roots;
use heronite_data::DataPaths;

use crate::types::{WineConfig, WineInstallation};
use crate::vdf;

/// Where detection looks outside the data folder; injectable for tests.
#[derive(Debug, Clone)]
pub struct DetectEnv {
    pub home: PathBuf,
    /// Steam's system-wide library (Heroic always includes `/usr/share/steam`).
    pub system_steam: Option<PathBuf>,
    /// Look for `wine` on `PATH` (runs `wine --version`).
    pub system_wine: bool,
    /// Look in the configured Steam's libraries.
    pub steam: bool,
}

impl DetectEnv {
    /// This PC. `HERONITE_WINE_ONLY_TOOLS=1` (tests and screenshots with a
    /// copy of the data folder) counts only the builds of the data folder,
    /// not the system's Wine nor Steam's or Lutris' builds.
    pub fn real() -> Self {
        if std::env::var_os("HERONITE_WINE_ONLY_TOOLS").is_some_and(|v| v != "0") {
            return Self { home: PathBuf::from("/nonexistent"), system_steam: None, system_wine: false, steam: false };
        }
        Self {
            home: dirs::home_dir().unwrap_or_default(),
            system_steam: Some(PathBuf::from("/usr/share/steam")),
            system_wine: true,
            steam: true,
        }
    }
}

/// Every Wine/Proton the game settings may pick (Heroic's `getWineList` on
/// Linux), in Heroic's order. Blocking (scans folders): call off the UI thread.
pub fn list_installations(data_paths: &DataPaths) -> Vec<WineInstallation> {
    list_installations_with(data_paths, &WineConfig::load(data_paths), &DetectEnv::real())
}

impl WineInstallation {
    /// Custom entries include the whole path in their names. Only the build
    /// folder itself identifies an Xbox build, even under a home named Xodus.
    pub(crate) fn xodus_name(&self) -> Option<&str> {
        let bin = Path::new(&self.bin);
        let dir = bin.parent()?;
        let build = match (self.kind.as_str(), bin.file_name()?.to_str()?) {
            ("proton", "proton") => dir,
            ("wine", "wine" | "wine64") if dir.ends_with("bin") => dir.parent()?,
            ("wine", "wine" | "wine64") => dir,
            _ => return None,
        };
        build.file_name()?.to_str().filter(|name| name.to_ascii_lowercase().contains("xodus"))
    }
}

/// The same managed, Steam and custom builds as the Wine selector. Checking
/// Xbox compatibility never needs to start the system Wine.
pub fn list_xodus_installations(data_paths: &DataPaths) -> Vec<WineInstallation> {
    let env = DetectEnv { system_wine: false, ..DetectEnv::real() };
    xodus_builds(list_installations_with(data_paths, &WineConfig::load(data_paths), &env))
}

fn xodus_builds(mut list: Vec<WineInstallation>) -> Vec<WineInstallation> {
    let executable = |bin: &str| {
        let path = Path::new(bin);
        path.is_absolute() && path.metadata().is_ok_and(|m| heronite_platform::fs::is_executable(path, &m))
    };
    let mut seen = HashSet::new();
    list.retain_mut(|w| {
        if w.xodus_name().is_none() || !executable(&w.bin) || !seen.insert(w.bin.clone()) {
            return false;
        }
        // Xodus must stay alive until all programs in this prefix exit.
        if w.kind == "proton" {
            let base = Path::new(&w.bin).parent().unwrap();
            w.wineserver = ["files", "dist"].into_iter().find_map(|layout| {
                let dir = base.join(layout).join("bin");
                let server = dir.join("wineserver").to_str()?.to_owned();
                (executable(dir.join("wine").to_str()?) && executable(&server)).then_some(server)
            });
        }
        w.wineserver.as_deref().is_some_and(executable)
    });
    list.sort_by(|a, b| crate::default::natural_cmp(b.xodus_name().unwrap(), a.xodus_name().unwrap()));
    list
}

pub fn list_installations_with(data_paths: &DataPaths, cfg: &WineConfig, env: &DetectEnv) -> Vec<WineInstallation> {
    let tools = data_paths.tools_dir();

    // tools/wine/<version>/bin/wine and Lutris runners.
    let mut alt_wine = Vec::new();
    let mut wine_dirs = vec![tools.join("wine")];
    wine_dirs.push(env.home.join(".local/share/lutris/runners/wine"));
    for dir in wine_dirs {
        for version in sorted_children(&dir) {
            if version.starts_with('.') {
                continue;
            }
            let bin = dir.join(&version).join("bin").join("wine");
            if !bin.exists() {
                continue;
            }
            alt_wine.push(wine_install(&bin, version));
        }
    }

    // Proton: tools/proton, Steam compatibilitytools.d (+ Valve's own with showValveProton).
    let mut proton_dirs = vec![tools.join("proton")];
    for lib in steam_libraries(cfg, env) {
        let lib = PathBuf::from(lib);
        if cfg.show_valve_proton {
            proton_dirs.push(lib.join("steam/steamapps/common"));
            proton_dirs.push(lib.join("steamapps/common"));
        }
        proton_dirs.push(lib.join("root/compatibilitytools.d"));
        proton_dirs.push(lib.join("compatibilitytools.d"));
    }
    let mut proton = Vec::new();
    for dir in &proton_dirs {
        for version in sorted_children(dir) {
            // Only relevant to Lutris; hidden folders are our half-extracted installs.
            if version.starts_with("UMU-Latest") || version.starts_with('.') {
                continue;
            }
            let bin = dir.join(&version).join("proton");
            if bin.exists() {
                proton.push(WineInstallation {
                    bin: bin.to_string_lossy().into_owned(),
                    name: version,
                    kind: "proton".into(),
                    ..Default::default()
                });
            }
        }
    }

    let mut out = proton;
    out.extend(alt_wine);
    if env.system_wine {
        if let Some(w) = default_wine() {
            out.push(w);
        }
    }
    for path in &cfg.custom_wine_paths {
        if path.ends_with("proton") {
            out.push(WineInstallation {
                bin: path.clone(),
                name: format!("Custom Proton - {path}"),
                kind: "proton".into(),
                ..Default::default()
            });
        } else {
            out.push(WineInstallation {
                bin: path.clone(),
                name: format!("Custom Wine - {path}"),
                kind: "wine".into(),
                wineserver: wineserver_of(Path::new(path)),
                ..Default::default()
            });
        }
    }

    let mut seen = HashSet::new();
    out.retain(|w| seen.insert((w.bin.clone(), w.name.clone())));
    out
}

fn wine_install(bin: &Path, name: String) -> WineInstallation {
    let dir = bin.parent().unwrap_or(Path::new(""));
    let lib32 = dir.join("../lib");
    let lib = dir.join("../lib64");
    WineInstallation {
        bin: bin.to_string_lossy().into_owned(),
        name,
        kind: "wine".into(),
        lib: lib.exists().then(|| lib.to_string_lossy().into_owned()),
        lib32: lib32.exists().then(|| lib32.to_string_lossy().into_owned()),
        wineserver: wineserver_of(bin),
    }
}

fn wineserver_of(wine_bin: &Path) -> Option<String> {
    let p = wine_bin.parent()?.join("wineserver");
    p.exists().then(|| p.to_string_lossy().into_owned())
}

fn sorted_children(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// `getSteamLibraries`: the system library plus every `path` in the
/// `libraryfolders.vdf` of the default Steam, then of the other Steam
/// installs in the home folder (every folder of
/// [`steam_roots::linux_candidates`]: native, Debian's, Flatpak, Snap): the
/// default one can be a stale install while Steam runs from another, whose
/// extra libraries (a second drive) only its own list names. Existing
/// folders, each once.
pub fn steam_libraries(cfg: &WineConfig, env: &DetectEnv) -> Vec<String> {
    if !env.steam {
        return Vec::new();
    }
    let system = env.system_steam.iter().map(|p| p.to_string_lossy().into_owned());
    // `env.home` alone names the folders: the process's `$XDG_DATA_HOME`
    // says nothing about an injected home.
    let others = steam_roots::linux_candidates(&env.home, None).into_iter().filter(|p| steam_roots::is_valid_install_dir(p));
    let installs = std::iter::once(PathBuf::from(&cfg.default_steam_path)).chain(others);
    let listed = installs.flat_map(|install| {
        let text = fs::read_to_string(install.join("steamapps/libraryfolders.vdf")).ok();
        let paths = text.and_then(|text| vdf::library_paths(&text)).unwrap_or_default();
        let on_host = move |p: String| steam_roots::library_on_host(Path::new(&p), &install, &env.home).to_string_lossy().into_owned();
        paths.into_iter().map(on_host)
    });
    let mut seen = HashSet::new();
    system
        .chain(listed)
        .filter(|p| Path::new(p).exists())
        .filter(|p| seen.insert(fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p))))
        .collect()
}

fn default_wine() -> Option<WineInstallation> {
    let path = std::env::var_os("PATH")?;
    let bin = std::env::split_paths(&path).map(|d| d.join("wine")).find(|p| p.is_file())?;
    let out =
        Command::new(&bin).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())?;
    let name = String::from_utf8_lossy(&out.stdout).lines().next()?.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    Some(WineInstallation {
        bin: bin.to_string_lossy().into_owned(),
        name,
        kind: "wine".into(),
        wineserver: wineserver_of(&bin),
        ..Default::default()
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn env(home: &Path) -> DetectEnv {
        DetectEnv { home: home.to_path_buf(), system_steam: None, system_wine: false, steam: true }
    }

    #[test]
    fn xodus_picks_runnable_builds_from_the_manager_steam_and_custom_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("xodus");
        let paths = DataPaths::at(home.join("heronite"));
        let tools = paths.tools_dir();
        let steam = home.join("Steam");
        let custom = home.join("XODUS-11/proton");
        let managed = tools.join("proton/Xodus-10/proton");
        for path in [&managed, &custom, &steam.join("compatibilitytools.d/Xodus-9/proton")] {
            touch(path);
            touch(&path.with_file_name("files/bin/wine"));
            touch(&path.with_file_name("files/bin/wineserver"));
        }
        touch(&tools.join("proton/Xodus-no-server/proton"));
        touch(&tools.join("wine/Wine-Xodus/bin/wine"));
        touch(&tools.join("wine/Wine-Xodus/bin/wineserver"));
        touch(&tools.join("wine/Xodus-incomplete/bin/wine"));
        touch(&tools.join("proton/Proton-10/proton"));
        let incomplete = tools.join("proton/Xodus-12/proton");
        fs::create_dir_all(incomplete.parent().unwrap()).unwrap();
        fs::write(incomplete, "").unwrap();
        let cfg = WineConfig {
            default_steam_path: steam.display().to_string(),
            custom_wine_paths: vec![managed.display().to_string(), custom.display().to_string()],
            ..Default::default()
        };
        let env = DetectEnv { system_steam: Some(steam), ..env(&home) };
        let builds = list_installations_with(&paths, &cfg, &env);
        assert_eq!(crate::default::best(&builds).unwrap().name, "Proton-10");
        let xbox = xodus_builds(builds);
        assert!(crate::default::best(&xbox).is_none());
        let names: Vec<_> = xbox.iter().map(|w| w.xodus_name().unwrap()).collect();
        assert_eq!(names, ["XODUS-11", "Xodus-10", "Xodus-9", "Wine-Xodus"]);
    }

    #[cfg(unix)]
    #[test]
    fn finds_tools_steam_lutris_and_custom() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("heroic");
        let home = tmp.path().join("home");
        let steam = home.join(".local/share/Steam");
        let lib2 = tmp.path().join("SteamLibrary");
        let data_paths = DataPaths::at(&root);

        touch(&root.join("tools/proton/GE-Proton-latest/proton"));
        fs::create_dir_all(root.join("tools/proton/empty-dir")).unwrap();
        touch(&root.join("tools/wine/Wine-GE-8/bin/wine"));
        touch(&root.join("tools/wine/Wine-GE-8/bin/wineserver"));
        fs::create_dir_all(root.join("tools/wine/Wine-GE-8/lib64")).unwrap();
        touch(&steam.join("compatibilitytools.d/Proton-CachyOS Latest/proton"));
        touch(&steam.join("compatibilitytools.d/UMU-Latest/proton"));
        touch(&lib2.join("compatibilitytools.d/Other/proton"));
        touch(&steam.join("steamapps/common/Proton 9.0/proton"));
        touch(&home.join(".local/share/lutris/runners/wine/lutris-9/bin/wine"));
        fs::write(
            steam.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\"0\"\n{{\n\"path\"\t\"{}\"\n}}\n\"1\"\n{{\n\"path\"\t\"{}\"\n}}\n\"2\"\n{{\n\"path\"\t\"/nonexistent\"\n}}\n}}",
                steam.display(),
                lib2.display()
            ),
        )
        .unwrap();

        let mut cfg = WineConfig {
            default_steam_path: steam.to_string_lossy().into_owned(),
            custom_wine_paths: vec!["/opt/w/bin/wine".into(), "/opt/p/proton".into()],
            ..Default::default()
        };
        let list = list_installations_with(&data_paths, &cfg, &env(&home));
        let names: Vec<_> = list.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "GE-Proton-latest",
                "Proton-CachyOS Latest",
                "Other",
                "Wine-GE-8",
                "lutris-9",
                "Custom Wine - /opt/w/bin/wine",
                "Custom Proton - /opt/p/proton"
            ]
        );
        let ge = &list[0];
        assert_eq!(ge.kind, "proton");
        assert_eq!(ge.bin, root.join("tools/proton/GE-Proton-latest/proton").to_string_lossy());
        let w = &list[3];
        assert_eq!(w.kind, "wine");
        assert!(w.wineserver.as_deref().unwrap().ends_with("bin/wineserver"));
        assert!(w.lib.as_deref().unwrap().ends_with("bin/../lib64"));
        assert!(w.lib32.is_none());

        cfg.show_valve_proton = true;
        let list = list_installations_with(&data_paths, &cfg, &env(&home));
        assert!(list.iter().any(|w| w.name == "Proton 9.0"));
    }
}
