//! Where the app keeps its files.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The file next to the program that makes a copy portable (Windows).
pub const PORTABLE_MARKER: &str = "portable.txt";

/// The subfolder of a Windows copy (portable or installed) that holds the
/// programs the app starts itself, like the stores' login window, so that
/// the program the user starts is the only one at the top.
pub const HELPERS_DIR: &str = "helpers";

/// The folder of this portable copy: the program's own folder when it holds
/// a [`PORTABLE_MARKER`], or the folder above for a program in its
/// [`HELPERS_DIR`] (Windows only; `None` elsewhere and for installed
/// copies).
pub fn portable_root() -> Option<PathBuf> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(|| {
        if !cfg!(windows) {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        portable_for(exe.parent()?)
    })
    .clone()
}

fn portable_for(dir: &Path) -> Option<PathBuf> {
    let helpers = || dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(HELPERS_DIR));
    portable_in(dir).or_else(|| helpers().then(|| dir.parent()).flatten().and_then(portable_in))
}

fn portable_in(dir: &Path) -> Option<PathBuf> {
    dir.join(PORTABLE_MARKER).is_file().then(|| dir.to_path_buf())
}

/// The data folder of `app` (the games, the Collection, the stores' files).
pub fn data(app: &str) -> Option<PathBuf> {
    if let Some(root) = portable_root() {
        return Some(root.join("data"));
    }
    if cfg!(windows) {
        ::dirs::data_dir().map(|d| d.join(app).join("data"))
    } else {
        ::dirs::data_dir().map(|d| d.join(app))
    }
}

/// The folder where another program keeps its data, by the name it gives it.
pub fn data_of(program: &str) -> Option<PathBuf> {
    ::dirs::data_dir().map(|d| d.join(program))
}

/// The settings and UI state of `app`.
pub fn config(app: &str) -> Option<PathBuf> {
    if let Some(root) = portable_root() {
        return Some(root.join("config"));
    }
    if cfg!(windows) {
        ::dirs::config_dir().map(|d| d.join(app).join("config"))
    } else {
        ::dirs::config_dir().map(|d| d.join(app))
    }
}

/// Caches of `app`: anything in it can be thrown away.
pub fn cache(app: &str) -> Option<PathBuf> {
    if let Some(root) = portable_root() {
        return Some(root.join("cache"));
    }
    if cfg!(windows) {
        ::dirs::cache_dir().map(|d| d.join(app).join("cache"))
    } else {
        ::dirs::cache_dir().map(|d| d.join(app))
    }
}

/// Where captures go until the user picks a folder: `Screenshots` in a
/// portable copy (it travels with it), else `<title>` in the user's
/// Pictures folder (`$XDG_PICTURES_DIR` on Linux, the Pictures library on
/// Windows, wherever OneDrive moved it).
pub fn screenshots(title: &str) -> Option<PathBuf> {
    if let Some(root) = portable_root() {
        return Some(root.join("Screenshots"));
    }
    let pictures = ::dirs::picture_dir().or_else(|| home().map(|h| h.join("Pictures")))?;
    Some(pictures.join(title))
}

/// A folder of the temp folder that only this user uses, for `name`.
pub fn user_temp(name: &str) -> PathBuf {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions.
        std::env::temp_dir().join(format!("{name}-{}", unsafe { libc::getuid() }))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join(name)
    }
}

/// The user's home folder (`C:\Users\<name>` on Windows).
pub fn home() -> Option<PathBuf> {
    ::dirs::home_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_and_settings_never_hold_one_another() {
        let (data, config) = (data("heronite").unwrap(), config("heronite").unwrap());
        assert!(!data.starts_with(&config) && !config.starts_with(&data), "{data:?} {config:?}");
        let cache = cache("heronite").unwrap();
        assert!(!cache.starts_with(&data) && !cache.starts_with(&config));
    }

    #[test]
    fn a_marker_next_to_the_program_makes_it_portable() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(portable_in(d.path()), None);
        std::fs::write(d.path().join(PORTABLE_MARKER), "").unwrap();
        assert_eq!(portable_in(d.path()).as_deref(), Some(d.path()));
        assert_eq!(portable_root(), None);
    }
}
