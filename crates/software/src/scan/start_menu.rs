//! Windows: the shortcuts of the Start menu's folders, with the publisher the
//! installed programs' registry entries name, and the Microsoft Store apps.

use std::path::{Path, PathBuf};

use heronite_data::fuzzy::fold;
use heronite_data::software::{canonical_path, Launch};
use heronite_platform::{apps_folder, known_folders, shortcut};

use super::uninstall::{self, InstalledProgram};
use crate::Candidate;

const MAX_DEPTH: usize = 8;

pub(crate) fn candidates() -> anyhow::Result<Vec<Candidate>> {
    let mut out = Vec::new();
    for root in known_folders::programs()? {
        visit(&root, 0, &mut out);
    }
    attach_publishers(&mut out, &uninstall::installed_programs());
    match apps_folder::packaged() {
        Ok(apps) => out.extend(apps.into_iter().map(|app| Candidate {
            name: app.name,
            detail: Some("Microsoft Store".into()),
            launch: Launch { app_id: Some(app.id), ..Default::default() },
            ..Default::default()
        })),
        Err(e) => log::warn!("software: reading the Microsoft Store apps: {e}"),
    }
    Ok(out)
}

fn visit(dir: &Path, depth: usize, out: &mut Vec<Candidate>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return log::debug!("software: cannot read {}: {e}", dir.display()),
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.is_dir() {
            if depth < MAX_DEPTH {
                visit(&path, depth + 1, out);
            }
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            out.extend(link(&path));
        }
    }
}

fn link(path: &Path) -> Option<Candidate> {
    let link = shortcut::read_resolved(path).map_err(|e| log::debug!("software: {}: {e}", path.display())).ok()?;
    let target = link.target.to_string_lossy().trim().to_string();
    // A folder, a program that is gone, a website, or this app.
    if !link.target.is_file() || link.arguments.trim_start().starts_with("http") || is_heronite(&link.target) {
        return None;
    }
    Some(Candidate {
        name: path.file_stem()?.to_string_lossy().trim().to_string(),
        install_dir: link.target.parent().map(|d| d.to_string_lossy().into_owned()),
        launch: Launch {
            target,
            arguments: link.arguments.trim().to_string(),
            working_dir: link.working_dir.map(|d| d.to_string_lossy().into_owned()),
            entry: Some(path.to_string_lossy().into_owned()),
            app_id: None,
        },
        ..Default::default()
    })
}

fn is_heronite(target: &Path) -> bool {
    target.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("heronite-rs"))
}

/// Gives each candidate the publisher of the installed program it belongs to:
/// the one whose icon is its program, whose folder holds it, or of its name.
fn attach_publishers(candidates: &mut [Candidate], programs: &[InstalledProgram]) {
    let known: Vec<(String, String, String, &str)> = programs
        .iter()
        .filter_map(|p| {
            let icon = p.display_icon.as_deref().map(icon_path).unwrap_or_default();
            let folder = p.install_location.as_deref().map(|l| canonical_path(l.trim_matches('"'))).unwrap_or_default();
            Some((canonical_path(icon), folder, fold(p.display_name.trim()), p.publisher.as_deref()?))
        })
        .collect();
    for candidate in candidates {
        let target = canonical_path(&candidate.launch.target);
        let name = fold(candidate.name.trim());
        let inside = |folder: &str| {
            // Not a folder many programs share (`C:\Program Files`).
            folder.matches('\\').count() >= 2 && target.strip_prefix(folder).is_some_and(|rest| rest.starts_with('\\'))
        };
        let found = known
            .iter()
            .find(|(icon, ..)| *icon == target)
            .or_else(|| known.iter().find(|(_, folder, ..)| inside(folder)))
            .or_else(|| known.iter().find(|(_, _, title, _)| *title == name));
        candidate.detail = found.map(|(.., publisher)| publisher.to_string());
    }
}

/// The file of a `DisplayIcon` value: `"C:\App\app.exe",0`.
fn icon_path(value: &str) -> &str {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('"') {
        return rest.split('"').next().unwrap_or_default();
    }
    match value.rsplit_once(',') {
        Some((path, index)) if index.trim().parse::<i32>().is_ok() => path.trim(),
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_of_an_installed_program_names_its_file() {
        assert_eq!(icon_path(r#""C:\Apps\My app.exe",0"#), r"C:\Apps\My app.exe");
        assert_eq!(icon_path(r"C:\Apps\app.exe,-4"), r"C:\Apps\app.exe");
        assert_eq!(icon_path(r"C:\Apps\a,b.exe"), r"C:\Apps\a,b.exe");
    }

    #[test]
    fn publishers_come_from_the_program_its_folder_or_its_name() {
        let program = |name: &str, publisher: &str, folder: &str, icon: &str| InstalledProgram {
            display_name: name.into(),
            publisher: Some(publisher.into()),
            install_location: Some(folder.into()),
            display_icon: Some(icon.into()),
        };
        let programs = [
            program("Everything", "Shared", r"C:\Program Files", ""),
            program("OBS", "OBS Project", r"C:\Program Files\obs-studio", ""),
            program("Code", "Microsoft", "", r"C:\Code\Code.exe,0"),
            program("Named", "By name", "", ""),
        ];
        let at = |name: &str, target: &str| Candidate {
            name: name.into(),
            launch: Launch { target: target.into(), ..Default::default() },
            ..Default::default()
        };
        let mut found = [
            at("OBS Studio", r"C:\Program Files\obs-studio\bin\obs64.exe"),
            at("VS Code", r"c:\code\code.exe"),
            at("named", r"D:\x\y.exe"),
            at("Other", r"C:\Program Files\Other\o.exe"),
        ];
        attach_publishers(&mut found, &programs);
        let publishers: Vec<_> = found.iter().map(|c| c.detail.as_deref()).collect();
        assert_eq!(publishers, [Some("OBS Project"), Some("Microsoft"), Some("By name"), None]);
    }

    #[test]
    fn shortcuts_are_read_from_the_folders_below_too() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("tool.exe");
        std::fs::write(&exe, "").unwrap();
        std::fs::create_dir(dir.path().join("Maker")).unwrap();
        let link = shortcut::Link { target: exe.clone(), arguments: "--tray".into(), ..Default::default() };
        shortcut::write(&dir.path().join("Maker").join("My tool.lnk"), &link).unwrap();
        std::fs::write(dir.path().join("Site.url"), "[InternetShortcut]\nURL=steam://rungameid/570\n").unwrap();
        let mut found = Vec::new();
        visit(dir.path(), 0, &mut found);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].name.as_str(), found[0].launch.arguments.as_str()), ("My tool", "--tray"));
        assert!(found[0].launch.entry.as_deref().unwrap().ends_with("My tool.lnk"));
    }
}
