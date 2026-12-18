use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub fn own_appimage() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    appimage_of(std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"), &exe)
}

/// What starts this app again: its AppImage, else its executable.
pub fn own_executable() -> Option<PathBuf> {
    own_appimage().or_else(|| std::env::current_exe().ok())
}

fn appimage_of(appimage: Option<OsString>, appdir: Option<OsString>, exe: &Path) -> Option<PathBuf> {
    let appimage = appimage.filter(|p| !p.is_empty())?;
    let appdir = appdir.filter(|p| !p.is_empty())?;
    exe.starts_with(&appdir).then(|| PathBuf::from(appimage))
}
