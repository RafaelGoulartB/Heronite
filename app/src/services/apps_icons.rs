//! Icons of the imported apps: cut once from their program (or from the icon
//! their shortcut names) and kept as PNG files in the app cache, one per app.

use std::path::{Path, PathBuf};

use heronite_data::apps::{canonical_path, AppCandidate};
use heronite_data::{AppPaths, DataPaths};

/// Pixels cut from the program; the page draws them at 28 points.
const SIZE: u32 = 64;

fn dir(paths: &DataPaths) -> PathBuf {
    AppPaths::for_data(paths).cache.join("app-icons")
}

/// The cached icon of the app `id`, when there is one.
pub fn file(paths: &DataPaths, id: &str) -> Option<PathBuf> {
    let file = dir(paths).join(format!("{id}.png"));
    file.is_file().then_some(file)
}

/// Cuts the icons that are missing or older than their program. Slow (a file
/// read per app), so call it off the UI thread.
pub fn ensure<'a>(paths: &DataPaths, candidates: impl IntoIterator<Item = &'a AppCandidate>) {
    if !cfg!(windows) {
        return;
    }
    let dir = dir(paths);
    if let Err(error) = std::fs::create_dir_all(&dir) {
        log::warn!("Apps icons: cannot create {}: {error}", dir.display());
        return;
    }
    for candidate in candidates {
        ensure_one(&dir, candidate);
    }
}

fn ensure_one(dir: &Path, candidate: &AppCandidate) {
    let png = dir.join(format!("{}.png", candidate.id));
    let sources = sources(candidate);
    let newest = sources.iter().filter_map(|(source, _)| modified(source)).max();
    if let (Some(made), Some(newest)) = (modified(&png), newest) {
        if made >= newest {
            return;
        }
    } else if png.is_file() {
        return;
    }
    for (source, index) in sources {
        let Some(icon) = heronite_platform::icon::extract(&source, index, SIZE) else { continue };
        match encode(icon.width, icon.height, icon.rgba) {
            Some(bytes) => {
                if let Err(error) = heronite_data::temps::write_atomic(&png, &bytes, None) {
                    log::warn!("Apps icons: writing {}: {error}", png.display());
                }
                return;
            }
            None => continue,
        }
    }
}

/// Where the icon can come from, best first: the icon the shortcut names (what
/// the Start Menu shows), then the program, then the shortcut's target.
fn sources(candidate: &AppCandidate) -> Vec<(PathBuf, i32)> {
    let named = candidate.icon.as_deref().map(|icon| (icon, candidate.icon_index.unwrap_or(0)));
    let exe = candidate.exe.as_deref().map(|exe| (exe, 0));
    let target = Some(candidate.launch.target.as_str()).filter(|target| !target.trim().is_empty()).map(|target| (target, 0));
    [named, exe, target]
        .into_iter()
        .flatten()
        .map(|(path, index)| (PathBuf::from(canonical_path(path)), index))
        .filter(|(path, _)| path.is_file())
        .collect()
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

fn encode(width: u32, height: u32, rgba: Vec<u8>) -> Option<Vec<u8>> {
    let image = image::RgbaImage::from_raw(width, height, rgba)?;
    let mut png = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

#[cfg(test)]
mod tests {
    use heronite_data::apps::{AppLaunch, AppOrigin};

    use super::*;

    #[test]
    fn sources_prefer_the_named_icon_then_the_program_and_skip_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let (icon, exe) = (dir.path().join("app.ico"), dir.path().join("app.exe"));
        std::fs::write(&icon, "").unwrap();
        std::fs::write(&exe, "").unwrap();
        let mut candidate =
            AppCandidate::new("App", AppLaunch { target: exe.to_string_lossy().into(), ..Default::default() }, AppOrigin::StartMenu);
        candidate.exe = Some(exe.to_string_lossy().into());
        candidate.icon = Some(icon.to_string_lossy().into());
        candidate.icon_index = Some(3);
        let found = sources(&candidate);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].1, 3);
        assert!(found[0].0.to_string_lossy().ends_with("app.ico"));

        candidate.icon = Some(dir.path().join("missing.ico").to_string_lossy().into());
        assert_eq!(sources(&candidate).len(), 2);
    }

    #[test]
    fn pixels_become_a_png() {
        let bytes = encode(1, 1, vec![255, 0, 0, 255]).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        assert!(encode(2, 2, vec![0; 4]).is_none());
    }
}
