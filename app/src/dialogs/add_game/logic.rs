use crate::icons::Icon;
use std::path::Path;

use heronite_data::sideload::{self, SideloadPlatform};
use heronite_data::text::remove_special_characters;
use heronite_data::{game_config, DataPaths};
use heronite_i18n::tr;
use heronite_launch::native::{detect_executable_kind, ExecutableKind};
use heronite_launch::Probe;
use heronite_wine::WineInstallation;

use crate::dialogs::settings_panel::logic::{wine_of, wine_to_value};

/// Heroic's title field is limited to 40 characters.
pub const TITLE_MAX: usize = 40;

/// Heroic's `handleTitle` without its `removeSpecialcharacters` step: control
/// characters go and the title is cut to 40 characters. Punctuation stays
/// (`Tom Clancy's`, `Ratchet & Clank`); what needs a file-safe name (the Wine
/// prefix, see [`suggested_prefix`]) strips it itself. Spaces are left alone,
/// as this runs on every keystroke of the title field; saving trims them.
///
/// A ROM's tags stay (`Game (NA)`) and long names are cut, so the Ludusavi
/// save lookup also tries the ROM file name — see
/// `crates/emulation/src/ludusavi/titles.rs`.
pub fn clean_title(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(TITLE_MAX).collect()
}

/// The title to store as the Collection title when editing: the typed one,
/// only if it differs from the one the game was showing. The shown title comes
/// from the metadata first, so the sideload title alone would change nothing.
pub fn changed_title(shown: Option<&str>, typed: &str) -> Option<String> {
    shown.is_some_and(|s| s.trim() != typed.trim()).then(|| typed.trim().to_string())
}

/// `file://` URL of a local image the way Heroic stores it (`file://${path}`),
/// with the few characters that would break the URL percent-encoded.
pub fn file_url(path: &str) -> String {
    let mut out = String::from("file://");
    for c in path.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            c => out.push(c),
        }
    }
    out
}

/// What goes into `art_square` / `art_cover` for a text typed or picked in an
/// art field: URLs and `file:` URLs stay as they are, a plain absolute path
/// (`/…`, or `C:\…` on Windows) becomes a `file://` URL.
pub fn art_value(text: &str) -> String {
    let t = text.trim();
    if t.starts_with('/') || Path::new(t).is_absolute() {
        file_url(t)
    } else {
        t.to_string()
    }
}

/// Heroic stores `heroUrl || imageUrl` and `imageUrl || heroUrl`: one image
/// fills both slots when the other is empty. Returns `(art_cover, art_square)`.
pub fn art_pair(square: &str, hero: &str) -> (String, String) {
    let (square, hero) = (art_value(square), art_value(hero));
    let cover = if hero.is_empty() { square.clone() } else { hero.clone() };
    let sq = if square.is_empty() { hero } else { square };
    (cover, sq)
}

/// Whether an art field holding `current` may take a search's art: it is
/// empty, or holds what the last search (`found`) put there, art found for
/// an earlier title. An image the user chose stays.
pub fn art_replaceable(current: &str, found: &str) -> bool {
    current.trim().is_empty() || current == found
}

/// `handleGameUrl`: the browser URL always starts with `https://` (`http://`
/// addresses are kept as typed).
pub fn normalize_url(url: &str) -> String {
    let u = url.trim();
    if u.is_empty() || u.starts_with("https://") || u.starts_with("http://") {
        u.to_string()
    } else {
        format!("https://{u}")
    }
}

/// `${defaultWinePrefixDir}/${removeSpecialcharacters(title)}` of the Wine
/// selector (the shared prefix replaces it when that toggle is on).
pub fn suggested_prefix(prefix_dir: &str, title: &str, app_name: &str) -> String {
    let name = remove_special_characters(if title.trim().is_empty() { app_name } else { title.trim() });
    format!("{}/{}", prefix_dir.trim_end_matches('/'), name)
}

/// The platform the file itself says it needs (ELF / `#!` script / AppImage
/// -> Linux, MZ / `.exe` -> Windows); `None` when it cannot tell.
pub fn detect_platform(path: &str, probe: &dyn Probe) -> Option<SideloadPlatform> {
    match detect_executable_kind(path.trim(), probe) {
        ExecutableKind::Linux => Some(SideloadPlatform::Linux),
        ExecutableKind::Windows => Some(SideloadPlatform::Windows),
        ExecutableKind::Unknown => None,
    }
}

/// `runAs` to store so the chosen platform sticks: when it differs from what
/// detection says, the Collection's "Run as" override pins it; when it agrees
/// an existing override is reset to `auto`; otherwise nothing is touched.
pub fn run_as_for(chosen: SideloadPlatform, detected: Option<SideloadPlatform>, existing: Option<&str>) -> Option<String> {
    let name = |p: SideloadPlatform| match p {
        SideloadPlatform::Linux => Some("linux"),
        SideloadPlatform::Windows => Some("windows"),
        SideloadPlatform::Browser => None,
    };
    let chosen_name = name(chosen)?;
    match detected {
        Some(d) if d != chosen => Some(chosen_name.to_string()),
        Some(_) | None => match existing {
            Some(e) if e != "auto" && !e.is_empty() => Some("auto".to_string()),
            _ => None,
        },
    }
}

/// `WineSelector`'s pick: the configured version, else the first one
/// installed. A configured one that is not installed anymore (its folder is
/// gone) is replaced too: one with the same name, else the first.
pub fn default_wine(current: Option<&WineInstallation>, list: &[WineInstallation]) -> Option<WineInstallation> {
    match current {
        Some(w) if list.iter().any(|l| l.bin == w.bin) => Some(w.clone()),
        Some(w) => list.iter().find(|l| l.name.replace(' ', "-").eq_ignore_ascii_case(&w.name.replace(' ', "-"))).or(list.first()).cloned(),
        None => list.first().cloned(),
    }
}

/// Gives the Windows games `(app_name, title)` just added their Wine settings: the Wine version
/// the form would pick, and a prefix of their own when `own_prefixes`, else the shared one.
/// Nothing where Windows programs run as they are.
pub fn init_wine(paths: &DataPaths, games: &[(&str, &str)], own_prefixes: bool) -> anyhow::Result<()> {
    if games.is_empty() || !heronite_platform::supported(heronite_platform::Feature::Wine) {
        return Ok(());
    }
    let home = crate::env::home().unwrap_or_else(|| "/".into());
    let global = game_config::load_global(paths, &home);
    let current = global.get("wineVersion").is_some().then(|| wine_of(&global));
    let wine = default_wine(current.as_ref(), &heronite_wine::list_installations(paths)).map(|w| wine_to_value(&w));
    let prefix_dir = global.get("defaultWinePrefixDir").and_then(serde_json::Value::as_str).unwrap_or("");
    for (app_name, title) in games {
        let prefix = if own_prefixes { suggested_prefix(prefix_dir, title, app_name) } else { String::new() };
        sideload::init_game_config(paths, &home, app_name, &prefix, wine.clone(), "")?;
    }
    Ok(())
}

/// What the form still needs before it can be saved.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Missing {
    Title,
    Url,
    Executable,
    Folder,
    Command,
}

/// How a Linux or Windows game starts: a program, or (Linux) a command run
/// inside the game's folder.
#[derive(Clone, Copy, Debug)]
pub enum Start<'a> {
    Executable(&'a str),
    Command {
        folder: &'a str,
        command: &'a str,
    },
    /// Nothing starts it yet: only the name is added.
    NameOnly,
}

/// What is missing first, in the form's order: how the game starts (it
/// gives the title), then the title.
pub fn missing(title: &str, platform: SideloadPlatform, start: Start, url: &str) -> Option<Missing> {
    let start_missing = match (platform, start) {
        (_, Start::NameOnly) => None,
        (SideloadPlatform::Browser, _) if url.trim().is_empty() => Some(Missing::Url),
        (SideloadPlatform::Browser, _) => None,
        (_, Start::Executable(exe)) if exe.trim().is_empty() => Some(Missing::Executable),
        (_, Start::Command { folder, .. }) if folder.trim().is_empty() => Some(Missing::Folder),
        (_, Start::Command { command, .. }) if command.trim().is_empty() => Some(Missing::Command),
        _ => None,
    };
    start_missing.or_else(|| title.trim().is_empty().then_some(Missing::Title))
}

/// Why the form cannot be saved yet (empty when it can).
pub fn missing_field(title: &str, platform: SideloadPlatform, start: Start, url: &str) -> Option<&'static str> {
    missing(title, platform, start, url).map(|m| match m {
        Missing::Title => tr!("Add a title"),
        Missing::Url => tr!("Add the game URL"),
        Missing::Executable => tr!("Select the executable"),
        Missing::Folder => tr!("Select the game folder"),
        Missing::Command => tr!("Type the command that starts the game"),
    })
}

/// [`missing_field`] as a sentence for the status line.
pub fn missing_hint(title: &str, platform: SideloadPlatform, start: Start, url: &str) -> Option<&'static str> {
    missing(title, platform, start, url).map(|m| match m {
        Missing::Title => tr!("Add a title to continue."),
        Missing::Url => tr!("Add the game URL to continue."),
        Missing::Executable => tr!("Select the executable to continue."),
        Missing::Folder => tr!("Select the game folder to continue."),
        Missing::Command => tr!("Type the command that starts the game to continue."),
    })
}

/// Parent folder shown as "Install folder" (Heroic's `folder_name`).
pub fn install_folder(executable: &str) -> Option<String> {
    let e = executable.trim();
    if e.is_empty() {
        return None;
    }
    Path::new(e).parent().filter(|p| !p.as_os_str().is_empty()).map(|p| p.to_string_lossy().into_owned())
}

pub fn platform_label(p: SideloadPlatform) -> &'static str {
    match p {
        SideloadPlatform::Linux => "Linux",
        SideloadPlatform::Windows => "Windows",
        SideloadPlatform::Browser => tr!("Browser"),
    }
}

pub fn platform_icon(p: SideloadPlatform) -> Icon {
    match p {
        SideloadPlatform::Linux => Icon::Terminal,
        SideloadPlatform::Windows => Icon::Computer,
        SideloadPlatform::Browser => Icon::Language,
    }
}

pub const PLATFORMS: [SideloadPlatform; 3] = [SideloadPlatform::Linux, SideloadPlatform::Windows, SideloadPlatform::Browser];

/// The platforms a game can be added for here: Linux programs do not run
/// on Windows.
pub fn platforms() -> &'static [SideloadPlatform] {
    if cfg!(windows) {
        &PLATFORMS[1..]
    } else {
        &PLATFORMS
    }
}

/// Whether a Windows game gets Wine options (its version and prefix): not
/// on Windows, where it runs as it is.
pub fn uses_wine() -> bool {
    heronite_platform::supported(heronite_platform::Feature::Wine)
}

/// What Esc does, outermost layer first: the image picker, a confirmation,
/// else it asks before throwing away what was typed.
#[derive(Debug, PartialEq, Eq)]
pub enum Escape {
    ClosePicker,
    KeepEditing,
    BackFromRemove,
    AskDiscard,
    Close,
}

pub fn escape(picker: bool, discard: bool, remove: bool, dirty: bool) -> Escape {
    if picker {
        Escape::ClosePicker
    } else if discard {
        Escape::KeepEditing
    } else if remove {
        Escape::BackFromRemove
    } else if dirty {
        Escape::AskDiscard
    } else {
        Escape::Close
    }
}

/// What the X button, a click outside and Cancel do.
#[derive(Debug, PartialEq, Eq)]
pub enum CloseRequest {
    AskDiscard,
    Stay,
    Close,
}

pub fn close_request(dirty: bool, asking: bool, saving: bool) -> CloseRequest {
    if saving || !dirty {
        CloseRequest::Close
    } else if asking {
        CloseRequest::Stay
    } else {
        CloseRequest::AskDiscard
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_launch::probe::FakeProbe;

    #[test]
    fn local_images_become_encoded_file_urls() {
        assert_eq!(file_url("/home/u/My Pics/a#b%c.png"), "file:///home/u/My%20Pics/a%23b%25c.png");
        assert_eq!(art_value("  /x/y.png "), "file:///x/y.png");
        assert_eq!(art_value("https://x/y.png"), "https://x/y.png");
        let url = file_url("/a b/c%d.png");
        let back = heronite_data::paths::percent_decode(url.strip_prefix("file://").unwrap());
        assert_eq!(back, "/a b/c%d.png");
        assert_eq!(art_pair("S", "H"), ("H".to_string(), "S".to_string()));
        assert_eq!(art_pair("", "H"), ("H".to_string(), "H".to_string()));
        assert!(art_replaceable(" ", ""));
        assert!(art_replaceable("https://found/a.jpg", "https://found/a.jpg"));
        assert!(!art_replaceable("file:///mine.png", "https://found/a.jpg"));
        assert!(!art_replaceable("file:///mine.png", ""));
        assert_eq!(normalize_url("example.com/play"), "https://example.com/play");
        assert_eq!(suggested_prefix("/h/Games/Heroic/Prefixes/", "Half-Life: 2", "abc"), "/h/Games/Heroic/Prefixes/Half-Life 2");
        assert_eq!(suggested_prefix("/p", "", "abc"), "/p/abc");
        assert_eq!(clean_title("Sonic: The Hedgehog™ 2?"), "Sonic: The Hedgehog™ 2?");
        assert_eq!(clean_title(&"a".repeat(60)).chars().count(), 40);
        assert_eq!(changed_title(Some("Portal 2"), "Portal Two").as_deref(), Some("Portal Two"));
        assert_eq!(changed_title(Some("Portal 2"), " Portal 2 "), None);
    }

    #[test]
    fn platform_detection_and_run_as() {
        let probe = FakeProbe::new("/h")
            .with_file("/g/elf", b"\x7fELF\x02")
            .with_file("/g/pe", b"MZ\x90")
            .with_file("/g/blob", b"\x00\x01\x02\x03");
        assert_eq!(detect_platform("/g/elf", &probe), Some(SideloadPlatform::Linux));
        assert_eq!(detect_platform("/g/pe", &probe), Some(SideloadPlatform::Windows));
        assert_eq!(detect_platform("/g/game.exe", &probe), Some(SideloadPlatform::Windows));

        use SideloadPlatform::*;
        assert_eq!(run_as_for(Linux, Some(Linux), None), None);
        assert_eq!(run_as_for(Linux, Some(Linux), Some("windows")), Some("auto".into()));
        assert_eq!(run_as_for(Windows, Some(Linux), None), Some("windows".into()));
        assert_eq!(run_as_for(Linux, Some(Windows), Some("auto")), Some("linux".into()));
        assert_eq!(run_as_for(Windows, None, None), None);
        assert_eq!(run_as_for(Browser, None, Some("linux")), None);
    }

    #[test]
    fn form_needs_title_and_what_to_run() {
        use SideloadPlatform::*;
        let exe = Start::Executable;
        assert_eq!(missing_field(" ", Linux, exe("/x"), ""), Some(tr!("Add a title")));
        assert_eq!(missing_field("G", Windows, exe(" "), ""), Some(tr!("Select the executable")));
        assert_eq!(missing_field("G", Browser, exe(""), ""), Some(tr!("Add the game URL")));
        assert_eq!(missing_field("G", Browser, exe(""), "x.com"), None);
        let cmd = |folder, command| Start::Command { folder, command };
        assert_eq!(missing_field("G", Linux, cmd("", "./run"), ""), Some(tr!("Select the game folder")));
        assert_eq!(missing_field("G", Linux, cmd("/g", " "), ""), Some(tr!("Type the command that starts the game")));
        assert_eq!(missing_field("G", Linux, cmd("/g", "./run"), ""), None);
        assert_eq!(missing_field("G", Browser, Start::NameOnly, ""), None);
        assert_eq!(missing_field(" ", Windows, Start::NameOnly, ""), Some(tr!("Add a title")));
    }

    #[test]
    fn the_wine_picked_is_the_configured_one_while_installed() {
        let w =
            |name: &str, bin: &str| WineInstallation { name: name.into(), bin: bin.into(), kind: "proton".into(), ..Default::default() };
        let list = [w("GE-Proton10-1", "/a/proton"), w("Proton Experimental", "/b/proton")];
        assert_eq!(default_wine(None, &list), Some(list[0].clone()));
        assert_eq!(default_wine(Some(&list[1]), &list), Some(list[1].clone()));
        assert_eq!(default_wine(Some(&w("Proton-Experimental", "/old")), &list), Some(list[1].clone()));
        assert_eq!(default_wine(Some(&w("Wine 9", "/old")), &list), Some(list[0].clone()));
    }

    #[test]
    fn esc_peels_one_layer_at_a_time() {
        assert_eq!(escape(true, true, true, true), Escape::ClosePicker);
        assert_eq!(escape(false, true, true, true), Escape::KeepEditing);
        assert_eq!(escape(false, false, false, true), Escape::AskDiscard);
        assert_eq!(escape(false, false, false, false), Escape::Close);
        assert_eq!(close_request(false, false, false), CloseRequest::Close);
        assert_eq!(close_request(true, true, false), CloseRequest::Stay);
        assert_eq!(close_request(true, false, true), CloseRequest::Close);
    }
}
