//! What a sandbox shows from the host besides the system folders (those, the devices and the
//! session sockets are in [`super::script`]).

use heronite_i18n::tr;
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;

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
    /// Must exist (created first): `--bind`, not `--bind-try`.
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
        let home = clean(&probe.home()).unwrap_or_default();
        if s.sandbox.system_home && home.is_empty() {
            return Err(tr!("The system home directory could not be determined.").into());
        }
        let private_home = if s.sandbox.system_home { home.clone() } else { private_home(&ctx.paths, owner) };
        let home_access = if s.sandbox.system_home { Access::ReadWrite } else { access(s.filesystem.access(Resource::GameHome)) };
        let mut m = Mounts {
            home: home.clone(),
            private_home: private_home.clone(),
            home_access,
            temporary: access(s.filesystem.access(Resource::Temporary)),
            unset_env: std::env::vars_os()
                .filter_map(|(name, _)| name.into_string().ok())
                .chain(req.env.into_iter().flat_map(|env| env.keys().cloned()))
                .filter(|name| sensitive_env_name(name))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            make: vec![private_home.clone()],
            ..Default::default()
        };
        let mut add = |path: &str, access: Access, required: bool| -> Result<(), String> {
            let Some(path) = clean(path) else { return Ok(()) };
            if too_wide(&path, &home) {
                return Err(tr!(
                    "The sandbox cannot share {path}: it would show your whole home folder. Move the game or the prefix into a folder of its own.",
                    path
                ));
            }
            // Already there, read-only, for every sandbox.
            if access == Access::ReadOnly && SYSTEM.iter().any(|d| inside(&path, d)) {
                return Ok(());
            }
            m.binds.push(Bind { path, access, required, source: None, directory: true, pinned: None });
            Ok(())
        };

        if let Owner::Prefix(prefix) = owner {
            if s.filesystem.access(Resource::WinePrefix) != FsAccess::ReadWrite {
                return Err(tr!("The Wine prefix must be read/write for Wine or Proton to run.").into());
            }
            add(prefix, Access::ReadWrite, true)?;
        }
        if let Some(folder) = req.folder {
            let folder_access = s.filesystem.installation_access(s.sandbox.game_folder);
            if folder_access == FsAccess::Denied {
                return Err(tr!("The game installation is denied, so the game cannot start.").into());
            }
            add(folder, access(folder_access), false)?;
        }
        if s.sandbox.shared_folders && matches!(owner, Owner::Prefix(_)) {
            for f in &s.shared_folders {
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
        add(&wine_root(&s.wine_version.bin, &s.wine_version.kind), Access::ReadOnly, false)?;
        // Also MAKO's `mako-launch`, which runs inside (its `current` link is
        // relative, so it resolves there too).
        add(&ctx.tools_dir(), Access::ReadOnly, false)?;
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
            let path = join(&home, ".cache/winetricks");
            m.binds.push(Bind {
                source: (source != path).then_some(source),
                path,
                access: Access::Throwaway,
                required: false,
                directory: true,
                pinned: None,
            });
        }

        if s.filesystem.access(Resource::HostHome) != FsAccess::Denied {
            return Err(tr!("Use the system home directory switch to share your home.").into());
        }
        if s.filesystem.access(Resource::SystemLibraries) != FsAccess::ReadOnly {
            return Err(tr!("System libraries are available read-only; that permission cannot be changed.").into());
        }
        if s.filesystem.access(Resource::Runtime) == FsAccess::ReadWrite {
            return Err(tr!("Wine and Proton runtimes must stay read-only.").into());
        }
        if matches!(owner, Owner::Prefix(_)) {
            if s.filesystem.access(Resource::Runtime) != FsAccess::ReadOnly {
                return Err(tr!("The selected Wine or Proton runtime must be available read-only.").into());
            }
        }
        if home_access == Access::Denied
            && [Resource::GameSaves, Resource::GameConfig, Resource::GameData, Resource::GameCache]
                .iter()
                .any(|r| s.filesystem.access(*r) != FsAccess::Denied)
        {
            return Err(tr!("Game saves, configuration, data, and cache need the private game home to be available.").into());
        }
        for (resource, relative) in [
            (Resource::GameSaves, "Saves"),
            (Resource::GameConfig, ".config"),
            (Resource::GameData, ".local/share"),
            (Resource::GameCache, ".cache"),
        ] {
            let configured = access(s.filesystem.access(resource));
            let source = join(&m.private_home, relative);
            let path = join(&home, relative);
            if configured != home_access && !home.is_empty() {
                m.make.push(source.clone());
                m.binds.push(Bind { path, access: configured, required: false, source: Some(source), directory: true, pinned: None });
            }
        }
        let mut custom_paths = std::collections::HashSet::new();
        for (index, custom) in s.filesystem.additional_paths.iter().enumerate() {
            if !bwrap.bind_fd_supported() {
                return Err(tr!("Additional paths need bubblewrap 0.10 or newer so the selected path can be pinned safely.").into());
            }
            let canonical = std::fs::canonicalize(&custom.path)
                .map_err(|_| tr!("The additional path {path} is missing or inaccessible.", path = custom.path))?;
            let path = canonical.to_string_lossy().into_owned();
            if !custom_paths.insert(path.clone()) {
                return Err(tr!("The additional path {path} is listed more than once.", path).into());
            }
            if too_wide(&path, &home) {
                return Err(tr!("The additional path {path} is too broad to share safely.", path).into());
            }
            let metadata =
                std::fs::metadata(&canonical).map_err(|_| tr!("The additional path {path} is missing or inaccessible.", path))?;
            let directory = metadata.is_dir();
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
            ];
            if protected.iter().any(|p| inside(&path, p) || (directory && inside(p, &path))) {
                return Err(tr!("The additional path {path} overlaps launcher data or credentials and cannot be shared.", path).into());
            }
            if let Some(folder) = req.folder.and_then(clean) {
                if custom.access == FsAccess::ReadWrite && directory && path != folder && inside(&folder, &path) {
                    return Err(tr!(
                        "The writable additional folder {path} contains the game installation; choose a narrower folder.",
                        path
                    )
                    .into());
                }
            }
            let fd = 100u32
                .checked_add(index as u32)
                .filter(|fd| *fd < 1024)
                .ok_or_else(|| tr!("Too many additional paths are configured for one sandbox."))?;
            m.binds.push(Bind {
                path: path.clone(),
                access: access(custom.access),
                required: true,
                source: Some(path),
                directory,
                pinned: Some((fd, metadata.dev(), metadata.ino())),
            });
        }
        if !home.is_empty() {
            m.make.extend(SHADER_CACHES.iter().map(|(_, dir)| join(&m.private_home, dir)));
        }
        m.binds = order(std::mem::take(&mut m.binds));
        m.make.extend(m.binds.iter().filter(|b| b.required).map(|b| b.path.clone()));
        Ok(m)
    }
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
        if let Some(existing) = out.iter_mut().find(|o| o.path == b.path) {
            // Exact-path rules use last registration. More-specific child
            // mounts are kept and applied after their parents below.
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
        let out = order(vec![bind("/h/Games/Game", Access::ReadOnly), bind("/h/Games/Game", Access::ReadWrite)]);
        let paths: Vec<(&str, Access)> = out.iter().map(|b| (b.path.as_str(), b.access)).collect();
        assert_eq!(paths, [("/h/Games/Game", Access::ReadWrite)]);
    }

    #[test]
    fn nested_rules_are_kept_and_applied_from_broad_to_specific() {
        for (parent, child) in [(Access::ReadWrite, Access::ReadOnly), (Access::ReadOnly, Access::ReadWrite)] {
            let out = order(vec![bind("/h/Games/Game/pfx", child), bind("/h/Games/Game", parent)]);
            let paths: Vec<(&str, Access)> = out.iter().map(|b| (b.path.as_str(), b.access)).collect();
            assert_eq!(paths, [("/h/Games/Game", parent), ("/h/Games/Game/pfx", child)]);
        }
    }
}
