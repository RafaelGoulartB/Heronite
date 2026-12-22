//! Linux: the `.desktop` entries the desktop's menu shows, Flatpak's and
//! Snap's included.

use heronite_data::software::Launch;
use heronite_platform::desktop_entry::DesktopEntry;

use crate::Candidate;

#[cfg(not(windows))]
pub(crate) fn candidates() -> anyhow::Result<Vec<Candidate>> {
    Ok(heronite_platform::desktop_entry::installed().iter().filter_map(candidate).collect())
}

/// Categories that say a program is more than a game (Steam is
/// `Network;FileTransfer;Game;`).
const TOOL_CATEGORIES: &[&str] =
    &["AudioVideo", "Development", "Emulator", "FileTransfer", "Network", "PackageManager", "Settings", "System", "Utility"];

fn candidate(entry: &DesktopEntry) -> Option<Candidate> {
    // A terminal program needs a terminal to be picked for it.
    if entry.hidden || entry.terminal {
        return None;
    }
    let argv = entry.argv()?;
    let (target, args) = argv.split_first()?;
    if target.ends_with("heronite-rs") || args.iter().any(|a| a == "app.heronite.Heronite") {
        return None;
    }
    let has = |c: &str| entry.categories.iter().any(|e| e == c);
    Some(Candidate {
        name: entry.name.trim().to_string(),
        detail: Some(entry.comment.trim()).filter(|c| !c.is_empty()).map(str::to_owned),
        launch: Launch {
            target: target.clone(),
            arguments: shlex::try_join(args.iter().map(String::as_str)).unwrap_or_else(|_| args.join(" ")),
            working_dir: entry.working_dir.clone(),
            entry: Some(entry.path.to_string_lossy().into_owned()),
            app_id: None,
        },
        icon: Some(entry.icon.clone()).filter(|i| !i.is_empty()),
        game: has("Game") && !TOOL_CATEGORIES.iter().any(|c| has(c)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn read(name: &str, lines: &str) -> Option<Candidate> {
        let text = format!("[Desktop Entry]\nType=Application\nName={name}\n{lines}\n");
        candidate(&DesktopEntry::parse(Path::new("/usr/share/applications/x.desktop"), &text, &[]).unwrap())
    }

    #[test]
    fn an_entry_gives_its_command_icon_and_whether_it_is_a_game() {
        let obs =
            read("OBS", "Exec=flatpak run --command=obs com.obsproject.Studio %U\nIcon=com.obsproject.Studio\nComment=Record").unwrap();
        assert_eq!((obs.launch.target.as_str(), obs.launch.arguments.as_str()), ("flatpak", "run '--command=obs' com.obsproject.Studio"));
        assert_eq!((obs.icon.as_deref(), obs.detail.as_deref()), (Some("com.obsproject.Studio"), Some("Record")));
        assert_eq!(obs.launch.key(), "entry:x.desktop");
        assert!(!obs.game);
        assert!(read("Chess", "Exec=chess\nCategories=Game;BoardGame;").unwrap().game);
        assert!(!read("Steam", "Exec=steam %U\nCategories=Network;FileTransfer;Game;").unwrap().game);
    }

    #[test]
    fn hidden_and_terminal_entries_and_heronite_itself_are_not_listed() {
        assert!(read("A", "Exec=a\nNoDisplay=true").is_none());
        assert!(read("htop", "Exec=htop\nTerminal=true").is_none());
        assert!(read("Heronite", "Exec=/usr/bin/heronite-rs").is_none());
        assert!(read("Heronite", "Exec=flatpak run app.heronite.Heronite").is_none());
    }
}
