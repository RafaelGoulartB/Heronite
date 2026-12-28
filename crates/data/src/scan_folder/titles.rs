use std::path::Path;

/// Heroic's title field is limited to 40 characters.
const TITLE_MAX: usize = 40;

/// Heroic's `handleTitle` without its `removeSpecialcharacters` step: control
/// characters go and the title is cut to 40 characters. Punctuation stays
/// (`Tom Clancy's`, `Ratchet & Clank`); what needs a file-safe name (the Wine
/// prefix) strips it itself. Spaces are left alone,
/// as this runs on every keystroke of the title field; saving trims them.
///
/// A ROM's tags stay (`Game (NA)`) and long names are cut, so the Ludusavi
/// save lookup also tries the ROM file name — see
/// `crates/emulation/src/ludusavi/titles.rs`.
pub fn clean_title(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(TITLE_MAX).collect()
}

/// A title from a file or folder name: `_`, `-` and `.` become spaces and the
/// spaces are tidied. A file loses its extension first.
pub fn title_from_name(path: &Path, is_dir: bool) -> String {
    let name = if is_dir { path.file_name() } else { path.file_stem() };
    let name = name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let spaced: String = name.chars().map(|c| if matches!(c, '_' | '-' | '.') { ' ' } else { c }).collect();
    clean_title(&spaced.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Program names that do not name the game ("start.exe", "Launcher.exe"):
/// its folder does.
pub(super) const GENERIC_STEMS: [&str; 14] =
    ["game", "launcher", "launch", "start", "play", "run", "main", "app", "client", "bin", "start game", "play game", "win64", "x64"];

/// Folders between a game's own folder and its program.
pub(super) const GENERIC_DIRS: [&str; 16] = [
    "bin", "bin32", "bin64", "binaries", "win32", "win64", "x86", "x64", "x86_64", "game", "data", "program", "windows", "linux",
    "release", "shipping",
];

const BUILD_SUFFIXES: [&str; 7] = ["-win64-shipping", "-wingdk-shipping", "-linux-shipping", "-shipping", ".x86_64", "_x64", "-x64"];

/// The title an executable gives: its name without what build tools add,
/// or, when that name is generic ("start.exe"), the nearest folder that is
/// not a `bin` / `Win64` one.
pub fn title_from_executable(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = stem.to_lowercase();
    let trimmed = BUILD_SUFFIXES.iter().find(|s| lower.ends_with(*s)).map_or(stem.as_str(), |s| &stem[..stem.len() - s.len()]);
    let own = title_from_name(Path::new(&format!("{trimmed}.x")), false);
    if !own.is_empty() && !GENERIC_STEMS.contains(&own.to_lowercase().as_str()) {
        return own;
    }
    path.ancestors()
        .skip(1)
        .filter_map(|dir| dir.file_name().map(|n| (dir, n.to_string_lossy().to_lowercase())))
        .find(|(_, name)| !GENERIC_DIRS.contains(&name.as_str()))
        .map(|(dir, _)| title_from_name(dir, true))
        .filter(|t| !t.is_empty())
        .unwrap_or(own)
}
