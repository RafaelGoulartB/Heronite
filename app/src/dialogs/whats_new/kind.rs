use crate::icons::Icon;
use crate::services::update::changelog::Item;

/// An icon, the name an author asks for it by (`<!-- icon: palette -->`) and
/// the words of a title that mean it: each is the start of a word, or a whole
/// one when it ends in a space. The first row that matches wins.
const KINDS: &[(Icon, &str, &[&str])] = &[
    (Icon::SportsEsports, "controller", &["controller", "gamepad", "mouse", "button"]),
    (
        Icon::Language,
        "language",
        &["language", "translat", "japanese", "french", "polish", "russian", "turkish", "chinese", "german", "spanish"],
    ),
    (Icon::AccessTime, "time", &["play time", "playtime", "session", "players now"]),
    (Icon::Image, "image", &["image", "picture", "screenshot"]),
    (Icon::Animation, "animation", &["animat", "trailer", "video"]),
    (Icon::ViewCovers, "covers", &["cover"]),
    (Icon::Trophy, "trophy", &["achievement", "troph"]),
    (Icon::Extension, "extension", &["extension", "add on", "plugin", "mod ", "mods "]),
    (Icon::DeveloperBoard, "emulator", &["emulat", "xenia", "rom ", "roms ", "retroarch", "memory card"]),
    (Icon::Tv, "tv", &["console mode", "viewer", "oled", "hdr", "zoom", "tv ", "game mode"]),
    (Icon::Palette, "palette", &["look", "theme", "colour", "top bar", "app icon", "interface", "clean", "reshade", "renodx"]),
    (Icon::BarChart, "chart", &["statistic", "stats", "performance", "memory", "faster", "mangohud", "frame generation"]),
    (Icon::Tune, "tune", &["overlay", "setting", "option", "simplified", "customi", "what play does"]),
    (Icon::CloudSync, "cloud", &["cloud", "sync", "backup", "back up", "move in", "import"]),
    (Icon::Shield, "shield", &["safe", "security", "pin ", "hidden", "reviewed", "privacy", "sandbox", "age rating"]),
    (Icon::Star, "star", &["rating", "half star"]),
    (Icon::FaHardDrive, "storage", &["storage", "disk"]),
    (Icon::Label, "label", &["field", "tag ", "tags ", "categor", "metadata"]),
    (Icon::GridView, "grid", &["browse", "library", "group", "collection"]),
    (Icon::FaSearch, "search", &["search", "quick launch", "command"]),
    (Icon::Download, "download", &["recomp", "install", "download", "nix", "flatpak", "package", "version"]),
    (Icon::Storefront, "store", &["store", "steam", "gog ", "itch", "epic", "ubisoft", "xbox", "ea ", "amazon", "dlc", "account"]),
    (Icon::Computer, "computer", &["pc check", "windows", "linux", "software", "sunshine", "moonlight"]),
    (Icon::ViewList, "table", &["list view", "table"]),
    (Icon::VolumeUp, "audio", &["audio", "sound", "mixer", "volume", "microphone"]),
    (Icon::Keyboard, "keyboard", &["keyboard", "shortcut"]),
    (Icon::Videocam, "video", &["replay"]),
    (Icon::Notes, "notes", &["journal", "note"]),
    (Icon::Checklist, "list", &["backlog", "queue"]),
    (Icon::WineBar, "wine", &["wine", "proton"]),
    (Icon::PlayArrow, "play", &["launch", "play "]),
];

/// What stands for a line with no better icon.
const OTHER: Icon = Icon::AutoAwesome;

fn by_name(name: &str) -> Option<Icon> {
    KINDS.iter().find(|(_, n, _)| n.eq_ignore_ascii_case(name)).map(|(ic, ..)| *ic)
}

fn by_title(title: &str) -> Icon {
    // " animated covers ": every word starts after a space and ends with one.
    let mut words = String::from(" ");
    for word in title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        words.push_str(&word.to_lowercase());
        words.push(' ');
    }
    KINDS.iter().find(|(_, _, keys)| keys.iter().any(|k| words.contains(&format!(" {k}")))).map_or(OTHER, |(ic, ..)| *ic)
}

/// The icon of a highlight: the one its author asked for, else what its title is about.
pub(super) fn icon_of(item: &Item) -> Icon {
    item.icon.as_deref().and_then(by_name).unwrap_or_else(|| by_title(&item.title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_comes_from_its_name_else_from_the_title() {
        let of = |title: &str, icon: Option<&str>| icon_of(&Item { title: title.into(), icon: icon.map(str::to_owned), ..Item::default() });
        assert_eq!(of("Animated covers", None), Icon::Animation);
        assert_eq!(of("Animated covers", Some("palette")), Icon::Palette);
        assert_eq!(of("Animated covers", Some("no-such-icon")), Icon::Animation);
        assert_eq!(of("Controller profiles (Linux)", None), Icon::SportsEsports);
        assert_eq!(of("Your whole EA library", None), Icon::GridView);
        assert_eq!(of("Easy to manage", None), OTHER, "\"ea \" is a whole word");
        assert_eq!(of("PlayStation memory cards", None), Icon::DeveloperBoard);
        assert_eq!(of("Much less memory", None), Icon::BarChart);
        assert_eq!(of("Audio mixer channels", None), Icon::VolumeUp);
        assert_eq!(of("Age ratings", None), Icon::Shield);
        assert_eq!(of("Xbox account (Windows)", None), Icon::Storefront);
        assert_eq!(of("Mod manager", None), Icon::Extension);
        assert_eq!(of("Something else", None), OTHER);
    }
}
