//! The program that opens a store launcher's links (`itch:`, `amazon-games:`...).

/// The command line registered for `scheme:` links, its program first. Looks at the registry on
/// Windows and runs `xdg-mime` on Linux: call it off the UI thread there.
#[cfg(windows)]
pub(crate) fn command(scheme: &str) -> Option<Vec<String>> {
    use heronite_platform::registry::{string, Hive};

    let association = format!(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{scheme}\UserChoice");
    let choice = string(Hive::CurrentUser, &association, "ProgId");
    let handler = choice.as_deref().filter(|s| !s.is_empty()).unwrap_or(scheme);
    let key = format!(r"Software\Classes\{handler}\shell\open\command");
    // A per-user association overrides the machine's, even when it belongs
    // to a different client or points at a launcher that was removed.
    let line = [Hive::CurrentUser, Hive::LocalMachine].into_iter().find_map(|hive| string(hive, &key, ""))?;
    Some(crate::args::split_windows_args(&line)).filter(|argv| !argv.is_empty())
}

#[cfg(not(windows))]
pub(crate) fn command(scheme: &str) -> Option<Vec<String>> {
    heronite_platform::desktop_entry::link_handler(scheme)?.argv()
}

/// The program of a command line and what follows it, `env` and its variables left out.
pub(crate) fn program(argv: &[String]) -> Option<(&str, &[String])> {
    let (first, rest) = argv.split_first()?;
    if file_name(first) != "env" {
        return Some((first, rest));
    }
    let at = rest.iter().position(|w| !w.contains('='))?;
    Some((&rest[at], &rest[at + 1..]))
}

pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Whether `program` is there. An AppImage can be deleted and leave its entry behind. The sandbox
/// of Heronite's Flatpak does not see the host's programs: there the entry is believed.
pub(crate) fn exists(program: &str) -> bool {
    use crate::probe::Probe;

    let path = std::path::Path::new(program);
    heronite_platform::flatpak::active()
        || if path.is_absolute() { path.is_file() } else { crate::probe::SystemProbe.which(program).is_some() }
}
