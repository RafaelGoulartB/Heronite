//! What a sandbox shows from the host besides the system folders (those, the devices and the
//! session sockets are in [`super::script`]).

use heronite_i18n::tr;
use std::collections::BTreeSet;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::filesystem::{Access as FsAccess, Resource};
use super::{private_home, Bwrap, Owner, Request};
use crate::env::join;
use crate::plan::PlanContext;
use crate::probe::Probe;
use crate::settings::GameSettings;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Access {
    Denied,
    #[default]
    ReadOnly,
    ReadWrite,
    /// Writes land in a layer thrown away at the end (Winetricks' downloads: a change would reach
    /// every prefix).
    Throwaway,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Bind {
    /// Where it is, inside and outside.
    pub path: String,
    pub access: Access,
    /// Must exist when bubblewrap starts. Managed directories are created first.
    pub required: bool,
    /// Where it comes from when not from `path`.
    pub source: Option<String>,
    pub directory: bool,
    /// Opened by the launcher shell and pinned into bubblewrap, with its expected identity.
    pub pinned: Option<(u32, u64, u64)>,
}

/// The host folders a sandbox shows, and where its home comes from.
#[derive(Debug, Clone, Default)]
pub struct Mounts {
    /// The user's home folder (`$HOME`), hidden behind `private_home`.
    pub home: String,
    pub private_home: String,
    /// A second spelling of the system home used by getcwd and absolute paths.
    pub(super) home_alias: Option<String>,
    pub(super) home_access: Access,
    pub(super) temporary: Access,
    pub(super) unset_env: Vec<String>,
    pub(super) binds: Vec<Bind>,
    /// Folders created before `bwrap` starts (it needs the sources).
    pub make: Vec<String>,
}

const HOME_READ: [&str; 5] = [".local/share/vulkan", ".config/MangoHud", ".config/pulse/cookie", ".Xauthority", ".config/lsfg-vk"];

/// The shader caches DXVK and VKD3D-Proton write next to the game's program unless told where: in
/// the sandbox that folder is read-only, so they go in its home (the variable, and the folder in
/// the home).
pub(super) const SHADER_CACHES: [(&str, &str); 2] =
    [("DXVK_STATE_CACHE_PATH", ".cache/dxvk"), ("VKD3D_SHADER_CACHE_PATH", ".cache/vkd3d-proton")];

/// The system folders every sandbox shows read-only (see [`super::script`]).
pub(super) const SYSTEM: [&str; 4] = ["/usr", "/etc", "/opt", "/nix"];

impl Mounts {
    pub fn build(
        ctx: &PlanContext,
        probe: &dyn Probe,
        s: &GameSettings,
        owner: Owner,
        req: &Request,
        bwrap: &Bwrap,
    ) -> Result<Self, String> {
        let policy = &s.filesystem;
        if let Some(error) = policy.error() {
            return Err(error.into());
        }
        let home = clean(&probe.home()).unwrap_or_default();
        if s.sandbox.system_home && home.is_empty() {
            return Err(tr!("The system home directory could not be determined.").into());
        }
        let private_home = if s.sandbox.system_home { home.clone() } else { private_home(&ctx.paths, owner) };
        let home_access = if s.sandbox.system_home { Access::ReadWrite } else { access(policy.access(Resource::GameHome)) };
        let mut m = Mounts {
            home: home.clone(),
            private_home: private_home.clone(),
            home_access,
            temporary: access(policy.access(Resource::Temporary)),
            unset_env: sensitive_env(req.env).into_iter().collect(),
            make: vec![private_home.clone()],
            ..Default::default()
        };
        let runtime = wine_root(&s.wine_version.bin, &s.wine_version.kind);
        let tools = ctx.tools_dir();
        let fixed_read_only = SYSTEM
            .iter()
            .copied()
            .chain(["/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", runtime.as_str(), tools.as_str()])
            .flat_map(protected_locations)
            .collect::<Vec<_>>();
        let game_folder = req.folder.and_then(clean);
        let game_paths = game_folder.as_deref().into_iter().flat_map(protected_locations).collect::<Vec<_>>();
        let game_access = policy.installation_access(s.sandbox.game_folder);
        // Bubblewrap mounts the real home at $HOME, even on systems
        // where /home itself points to /var/home. Resolve links inside
        // it, then put restrictions under the same mount as the files.
        let real_home = s.sandbox.system_home.then(|| Path::new(&home).canonicalize().ok()).flatten();
        m.home_alias = real_home.as_ref().and_then(|p| p.to_str()).filter(|p| *p != home).map(String::from);
        let destination = |path: String| {
            let Some(root) = &real_home else { return path };
            if !inside(&path, &home) && !Path::new(&path).starts_with(root) {
                return path;
            }
            let resolved = resolved_destination(&path).unwrap_or(path);
            match Path::new(&resolved).strip_prefix(root) {
                Ok(relative) if relative.as_os_str().is_empty() => home.clone(),
                Ok(relative) => Path::new(&home).join(relative).to_string_lossy().into_owned(),
                Err(_) => resolved,
            }
        };
        let mut add = |path: &str, access: Access, required: bool| -> Result<(), String> {
            let Some(path) = clean(path) else { return Ok(()) };
            let path = destination(path);
            if too_wide(&path, &home) {
                return Err(tr!(
                    "The sandbox cannot share {path}: it would show your whole home folder. Move the game or the prefix into a folder of its own.",
                    path
                ));
            }
            if access == Access::ReadWrite {
                let locations = protected_locations(&path);
                check_read_only(&locations, &fixed_read_only, &path)?;
            }
            // Already there, read-only, for every sandbox.
            if access == Access::ReadOnly && SYSTEM.iter().any(|d| inside(&path, d)) {
                return Ok(());
            }
            m.binds.push(Bind { path, access, required, source: None, directory: true, pinned: None });
            Ok(())
        };

        if let Owner::Prefix(prefix) = owner {
            if policy.access(Resource::WinePrefix) != FsAccess::ReadWrite {
                return Err(tr!("The Wine prefix must be read/write for Wine or Proton to run.").into());
            }
            add(prefix, Access::ReadWrite, true)?;
        }
        if let Some(folder) = game_folder.as_deref() {
            if game_access == FsAccess::Denied {
                return Err(tr!("The game installation is denied, so the game cannot start.").into());
            }
            add(folder, access(game_access), false)?;
            // getcwd uses the physical path even if the game was configured
            // through a symlink. Give both spellings the same access.
            if let Some(real) = resolved_destination(folder).filter(|p| p != folder) {
                add(&real, access(game_access), false)?;
            }
        }
        if s.sandbox.shared_folders && matches!(owner, Owner::Prefix(_)) {
            for f in &s.shared_folders {
                if game_access != FsAccess::ReadWrite {
                    check_game_mount(&protected_locations(f), &game_paths, true, f)?;
                }
                add(f, Access::ReadWrite, false)?;
            }
        }
        for r in &req.read {
            add(r, Access::ReadOnly, false)?;
        }
        // The programs alongside the game join its sandbox later.
        for c in &s.companions {
            add(&crate::emulators::node_dirname(&c.path), Access::ReadOnly, false)?;
        }
        add(&runtime, Access::ReadOnly, false)?;
        // Also MAKO's `mako-launch`, which runs inside (its `current` link is
        // relative, so it resolves there too).
        add(&tools, Access::ReadOnly, false)?;
        if let Some(env) = req.env {
            for key in ["LSFGVK_DLL_PATH", "LSFG_DLL_PATH"] {
                if let Some(dll) = env.get(key).filter(|v| v.starts_with('/')) {
                    add(&crate::emulators::node_dirname(dll), Access::ReadOnly, false)?;
                }
            }
            if env.keys().any(|k| k.starts_with("LSFG")) {
                add(&join(&home, ".local/lib"), Access::ReadOnly, false)?;
            }
            // Proton without umu starts the game through its `steam.exe`, which needs the Steam
            // client's libraries (only those: not the account files next to them).
            if let Some(steam) = env.get("STEAM_COMPAT_CLIENT_INSTALL_PATH").filter(|v| v.starts_with('/')) {
                for sdk in [".steam/sdk32", ".steam/sdk64"] {
                    add(&join(&home, sdk), Access::ReadOnly, false)?;
                }
                add(&join(steam, "legacycompat"), Access::ReadOnly, false)?;
            }
        }
        for f in HOME_READ {
            add(&join(&home, f), Access::ReadOnly, false)?;
        }
        // Winetricks finds what it already downloaded (the sandbox may have no network).
        let cache = probe.env_var("XDG_CACHE_HOME").filter(|d| d.starts_with('/')).unwrap_or_else(|| join(&home, ".cache"));
        let source = join(&cache, "winetricks");
        // `--overlay-src` must exist.
        if !home.is_empty() && bwrap.overlay() && probe.exists(&source) {
            let path = destination(join(&home, ".cache/winetricks"));
            m.binds.push(Bind {
                source: (source != path).then_some(source),
                path,
                access: Access::Throwaway,
                required: false,
                directory: true,
                pinned: None,
            });
        }

        if policy.access(Resource::HostHome) != FsAccess::Denied {
            return Err(tr!("Use the system home directory switch to share your home.").into());
        }
        if policy.access(Resource::SystemLibraries) != FsAccess::ReadOnly {
            return Err(tr!("System libraries are available read-only; that permission cannot be changed.").into());
        }
        if policy.access(Resource::Runtime) == FsAccess::ReadWrite {
            return Err(tr!("Wine and Proton runtimes must stay read-only.").into());
        }
        if matches!(owner, Owner::Prefix(_)) && policy.access(Resource::Runtime) != FsAccess::ReadOnly {
            return Err(tr!("The selected Wine or Proton runtime must be available read-only.").into());
        }
        if home_access == Access::Denied
            && [Resource::GameSaves, Resource::GameConfig, Resource::GameData, Resource::GameCache]
                .iter()
                .any(|r| policy.access(*r) != FsAccess::Denied)
        {
            return Err(tr!("Game saves, configuration, data, and cache need the private game home to be available.").into());
        }
        for (resource, relative) in [
            (Resource::GameSaves, "Saves"),
            (Resource::GameConfig, ".config"),
            (Resource::GameData, ".local/share"),
            (Resource::GameCache, ".cache"),
        ] {
            let configured = access(policy.access(resource));
            let source = join(&m.private_home, relative);
            let path = destination(join(&home, relative));
            if configured != home_access && !home.is_empty() {
                m.make.push(source.clone());
                m.binds.push(Bind { path, access: configured, required: false, source: Some(source), directory: true, pinned: None });
            }
        }
        #[cfg(not(unix))]
        if !policy.additional_paths.is_empty() {
            return Err(tr!("This game cannot run in the sandbox. Turn it off for this game.").into());
        }
        #[cfg(unix)]
        {
            let protected = [
                join(&home, ".ssh"),
                join(&home, ".gnupg"),
                join(&home, ".aws"),
                join(&home, ".config/heronite"),
                join(&home, ".local/share/heronite"),
                join(&home, ".config/itch"),
                join(&home, ".config/legendary"),
                join(&home, ".local/share/Steam"),
                join(&home, ".steam"),
                heronite_data::AppPaths::for_data(&ctx.paths).config.to_string_lossy().into_owned(),
                ctx.paths.root.to_string_lossy().into_owned(),
            ]
            .iter()
            .flat_map(|path| protected_locations(path))
            .collect::<Vec<_>>();
            let reserved = ["/dev", "/proc", "/sys"].iter().flat_map(|path| protected_locations(path)).collect::<Vec<_>>();
            let runtime_paths = protected_locations("/run");
            let home_locations = protected_locations(&home);
            let mut custom_paths = std::collections::HashSet::new();
            let mut fd = 100u32;
            // Match rules against each mount source. System paths are
            // mounted separately and can also be aliases (e.g. /opt -> /var/opt).
            let mounts = m.binds.iter().filter(|b| b.source.is_none()).map(|b| b.path.as_str());
            let aliases: Vec<_> = mounts
                .chain(SYSTEM)
                .filter_map(|path| {
                    let root = Path::new(path).canonicalize().ok()?;
                    (root != Path::new(path)).then(|| (root, PathBuf::from(path)))
                })
                .collect();
            for custom in &policy.additional_paths {
                if !bwrap.bind_fd_supported() {
                    return Err(tr!("Additional paths need bubblewrap 0.10 or newer so the selected path can be pinned safely.").into());
                }
                let unavailable = || tr!("The additional path {path} is missing or inaccessible.", path = custom.path);
                let canonical = std::fs::canonicalize(&custom.path).map_err(|_| unavailable())?;
                let path = canonical.to_str().ok_or_else(unavailable)?.to_owned();
                if !custom_paths.insert(path.clone()) {
                    return Err(tr!("The additional path {path} is listed more than once.", path));
                }
                let locations = [PathBuf::from(&custom.path), canonical.clone()];
                if locations.iter().any(|p| p == Path::new("/") || home_locations.iter().any(|home| home.starts_with(p))) {
                    return Err(tr!("The additional path {path} is too broad to share safely.", path));
                }
                let metadata = std::fs::metadata(&canonical).map_err(|_| unavailable())?;
                let directory = metadata.is_dir();
                if !directory && !metadata.is_file() {
                    return Err(unavailable());
                }
                if overlaps(&locations, &reserved)
                    || locations.iter().any(|p| p == Path::new("/tmp") || overlaps_runtime(p, &runtime_paths))
                {
                    return Err(tr!("The additional path {path} overlaps a system-managed sandbox path.", path));
                }
                if custom.access != FsAccess::Denied && overlaps(&locations, &protected) {
                    return Err(tr!("The additional path {path} overlaps launcher data or credentials and cannot be shared.", path));
                }
                if custom.access == FsAccess::ReadWrite {
                    check_read_only(&locations, &fixed_read_only, &path)?;
                    check_game_mount(&locations, &game_paths, game_access != FsAccess::ReadWrite, &path)?;
                }
                let mut targets = BTreeSet::from([destination(path.clone())]);
                for (root, alias) in &aliases {
                    if let Ok(relative) = canonical.strip_prefix(root) {
                        let target = if relative.as_os_str().is_empty() { alias.clone() } else { alias.join(relative) };
                        targets.insert(target.to_str().ok_or_else(unavailable)?.to_owned());
                    }
                }
                for target in targets {
                    if fd >= 1024 {
                        return Err(tr!("Too many additional paths are configured for one sandbox.").into());
                    }
                    m.binds.push(Bind {
                        path: target,
                        access: access(custom.access),
                        required: true,
                        source: Some(path.clone()),
                        directory,
                        pinned: Some((fd, metadata.dev(), metadata.ino())),
                    });
                    fd += 1;
                }
            }
        }
        if !home.is_empty() {
            m.make.extend(SHADER_CACHES.iter().map(|(_, dir)| join(&m.private_home, dir)));
        }
        m.binds = order(std::mem::take(&mut m.binds));
        m.make.extend(m.binds.iter().filter(|b| b.required && b.pinned.is_none() && b.directory).map(|b| b.path.clone()));
        Ok(m)
    }
}

// A new Wine prefix may not exist yet. Resolve the existing parent
// before appending the missing components.
fn resolved_destination(path: &str) -> Option<String> {
    let path = Path::new(path);
    let ancestor = path.ancestors().find(|p| p.exists())?;
    let resolved = ancestor.canonicalize().ok()?;
    let suffix = path.strip_prefix(ancestor).ok()?;
    let dest = if suffix.as_os_str().is_empty() { resolved } else { resolved.join(suffix) };
    dest.into_os_string().into_string().ok()
}

// Compare the configured path and its resolved location. Either can refer to a
// protected mount, and configuration may name a directory not created yet.
fn protected_locations(path: &str) -> Vec<PathBuf> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Vec::new();
    }
    let mut locations = vec![path.to_path_buf()];
    if let Ok(resolved) = path.canonicalize() {
        locations.push(resolved);
    }
    locations
}

fn overlaps(locations: &[PathBuf], protected: &[PathBuf]) -> bool {
    locations.iter().any(|path| protected.iter().any(|root| path.starts_with(root) || root.starts_with(path)))
}

#[cfg(unix)]
fn overlaps_runtime(path: &Path, runtime_paths: &[PathBuf]) -> bool {
    runtime_paths.iter().any(|root| {
        if root.starts_with(path) {
            return true;
        }
        // Desktop mounts use /run/media/<user>/<volume>. A specific volume or
        // a path inside it can be pinned without sharing the host runtime tree.
        path.strip_prefix(root)
            .is_ok_and(|relative| relative.strip_prefix("media").map_or(true, |media| media.components().nth(1).is_none()))
    })
}

fn check_read_only(locations: &[PathBuf], fixed: &[PathBuf], path: &str) -> Result<(), String> {
    if overlaps(locations, fixed) {
        return Err(tr!("The writable path {path} overlaps a read-only system, runtime or launcher tools folder.", path));
    }
    Ok(())
}

fn check_game_mount(locations: &[PathBuf], game: &[PathBuf], read_only: bool, path: &str) -> Result<(), String> {
    for location in locations {
        for folder in game {
            if location == folder && read_only {
                return Err(tr!("Enable writing to the game's folder before sharing {path} as read/write.", path));
            }
            if location != folder && folder.starts_with(location) {
                return Err(tr!("The writable additional folder {path} contains the game installation; choose a narrower folder.", path));
            }
        }
    }
    Ok(())
}

pub(super) fn sensitive_env(env: Option<&crate::env::Env>) -> BTreeSet<String> {
    std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .chain(env.into_iter().flat_map(|env| env.keys().cloned()))
        .filter(|name| sensitive_env_name(name))
        .collect()
}

fn sensitive_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.contains("TOKEN")
        || upper.contains("SECRET")
        || upper.contains("PASSWORD")
        || upper.contains("CREDENTIAL")
        || upper.contains("AUTHORIZATION")
        || upper.contains("ACCESS_KEY")
        || upper.ends_with("_API_KEY")
}

fn wine_root(bin: &str, kind: &str) -> String {
    let dir = crate::emulators::node_dirname(bin);
    if kind != "proton" && dir.ends_with("/bin") {
        return crate::emulators::node_dirname(&dir);
    }
    dir
}

fn access(access: FsAccess) -> Access {
    match access {
        FsAccess::Denied => Access::Denied,
        FsAccess::ReadOnly => Access::ReadOnly,
        FsAccess::ReadWrite => Access::ReadWrite,
    }
}

/// Absolute, without `.`/`..` or a trailing `/`; `None` for anything else.
pub(crate) fn clean(p: &str) -> Option<String> {
    let p = p.trim();
    if !p.starts_with('/') || p.split('/').any(|c| c == "." || c == "..") {
        return None;
    }
    let p = p.trim_end_matches('/');
    Some(if p.is_empty() { "/".into() } else { p.to_string() })
}

pub(crate) fn inside(path: &str, dir: &str) -> bool {
    path == dir || dir == "/" || path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'))
}

fn too_wide(path: &str, home: &str) -> bool {
    path == "/" || (!home.is_empty() && inside(home, path))
}

fn order(binds: Vec<Bind>) -> Vec<Bind> {
    let mut out: Vec<Bind> = Vec::new();
    for b in binds {
        // Implicit reads for helpers and installed programs must not
        // downgrade a writable prefix or game. Explicit path rules win.
        if b.access == Access::ReadOnly
            && b.source.is_none()
            && out.iter().any(|o| o.access == Access::ReadWrite && inside(&b.path, &o.path))
        {
            continue;
        }
        if let Some(existing) = out.iter_mut().find(|o| o.path == b.path) {
            *existing = b;
        } else {
            out.push(b);
        }
    }
    out.sort_by(|a, b| a.path.matches('/').count().cmp(&b.path.matches('/').count()).then(a.path.cmp(&b.path)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(path: &str, access: Access) -> Bind {
        Bind { path: path.into(), access, required: false, source: None, directory: true, pinned: None }
    }

    #[test]
    fn paths_are_cleaned_and_wide_ones_refused() {
        assert_eq!(clean("/a/b/"), Some("/a/b".into()));
        assert_eq!(clean("relative"), None);
        assert_eq!(clean("/a/../etc"), None);
        assert!(too_wide("/", "/home/u"));
        assert!(too_wide("/home", "/home/u"));
        assert!(too_wide("/home/u", "/home/u"));
        assert!(!too_wide("/home/u/Games", "/home/u"));
        assert!(!too_wide("/home/user2", "/home/u"));
    }

    #[cfg(unix)]
    #[test]
    fn only_individual_media_volumes_can_be_shared_under_the_runtime_root() {
        let roots = [PathBuf::from("/run"), PathBuf::from("/srv/runtime")];
        for path in ["/run", "/run/user/1000", "/run/udev", "/run/media", "/run/media/player", "/srv", "/srv/runtime/user"] {
            assert!(overlaps_runtime(Path::new(path), &roots), "{path} must stay reserved");
        }
        for path in [
            "/run/media/player/Games",
            "/run/media/player/Games/ROMs/game.rvz",
            "/srv/runtime/media/player/Games/game.rvz",
            "/media/Games/game.rvz",
        ] {
            assert!(!overlaps_runtime(Path::new(path), &roots), "{path} may be pinned by an explicit rule");
        }
    }

    #[test]
    fn likely_secrets_are_selected_for_environment_scrubbing_without_matching_display_auth() {
        for key in ["MY_API_TOKEN", "AWS_SECRET_ACCESS_KEY", "SERVICE_PASSWORD", "ITCHIO_API_KEY", "AUTHORIZATION"] {
            assert!(sensitive_env_name(key), "{key}");
        }
        assert!(!sensitive_env_name("XAUTHORITY"));
        assert!(!sensitive_env_name("WAYLAND_DISPLAY"));
        assert!(!sensitive_env_name("STEAM_COMPAT_DATA_PATH"));
    }

    #[test]
    fn a_writable_folder_wins_over_the_same_one_read_only() {
        let out = order(vec![
            bind("/h/Games/Game", Access::ReadOnly),
            bind("/h/Games/Game", Access::ReadWrite),
            bind("/h/Games/Game", Access::ReadOnly),
        ]);
        let paths: Vec<(&str, Access)> = out.iter().map(|b| (b.path.as_str(), b.access)).collect();
        assert_eq!(paths, [("/h/Games/Game", Access::ReadWrite)]);
    }

    #[test]
    fn nested_rules_are_kept_and_applied_from_broad_to_specific() {
        for (parent, child) in [(Access::ReadWrite, Access::ReadOnly), (Access::ReadOnly, Access::ReadWrite)] {
            let mut rule = bind("/h/Games/Game/pfx", child);
            rule.source = Some(rule.path.clone());
            rule.pinned = Some((100, 1, 1));
            let out = order(vec![bind("/h/Games/Game", parent), rule]);
            let paths: Vec<(&str, Access)> = out.iter().map(|b| (b.path.as_str(), b.access)).collect();
            assert_eq!(paths, [("/h/Games/Game", parent), ("/h/Games/Game/pfx", child)]);
        }
    }
}
