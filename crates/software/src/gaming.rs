//! The programs people run beside their games, listed first among the ones
//! found on the computer.

use heronite_data::fuzzy::fold;

/// Lowercase, as the start of the program's name ("mumu player" is also
/// "MuMu Player 12").
const NAMES: &[&str] = &[
    // Recording and streaming.
    "obs",
    "obs studio",
    "streamlabs",
    "tiktok live studio",
    "prism live studio",
    "xsplit",
    "medal",
    "gpu screen recorder",
    "twitch studio",
    // Voice and chat.
    "discord",
    "vesktop",
    "teamspeak",
    "mumble",
    // Android emulators.
    "ldplayer",
    "mumu player",
    "mumuplayer",
    "memu",
    "bluestacks",
    "nox",
    "noxplayer",
    "gameloop",
    "waydroid",
    // Mods and trainers.
    "vortex",
    "mod organizer",
    "nexus mods app",
    "r2modman",
    "thunderstore",
    "curseforge",
    "modrinth",
    "wemod",
    "wand",
    "cheat engine",
    "plitch",
    "bethini",
    "loot",
    // Controllers and peripherals.
    "antimicrox",
    "joytokey",
    "rewasd",
    "ds4windows",
    "gamesir",
    "dualsensex",
    "dsx",
    "x360ce",
    "betterjoy",
    "controller companion",
    "sc controller",
    "input remapper",
    "oversteer",
    "piper",
    "openrgb",
    "logitech g hub",
    "razer synapse",
    "razer cortex",
    "steelseries gg",
    "icue",
    "corsair icue",
    "armoury crate",
    // Hardware, frame rate and upscaling.
    "msi afterburner",
    "rivatuner",
    "nvidia app",
    "geforce experience",
    "amd software",
    "hwinfo",
    "capframex",
    "special k",
    "lossless scaling",
    "corectrl",
    "lact",
    "goverlay",
    "mangojuice",
    // Playing from another device.
    "moonlight",
    "sunshine",
    "parsec",
    "geforce now",
    "chiaki",
    // Launchers and their helpers.
    "steam",
    "epic games launcher",
    "gog galaxy",
    "ubisoft connect",
    "ea",
    "battle.net",
    "rockstar games launcher",
    "itch",
    "xbox",
    "playnite",
    "lutris",
    "heroic",
    "heroic games launcher",
    "bottles",
    "faugus launcher",
    "prism launcher",
    "minecraft launcher",
    "protonup-qt",
    "protonplus",
    "protontricks",
    "steam rom manager",
    "ludusavi",
    "overwolf",
    "wallpaper engine",
];

/// A name of one short word is that word alone, or with a version: "Steam"
/// is not "Steam Link", "EA" is not "EA Desktop Helper".
const SHORT: usize = 5;

pub(crate) fn is_gaming(name: &str) -> bool {
    let name = fold(name.trim());
    NAMES.iter().any(|known| {
        let Some(rest) = name.strip_prefix(known) else { return false };
        let version = rest.trim().trim_start_matches('(').chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ')'));
        version || rest.starts_with(" (") || (known.len() > SHORT && rest.starts_with(' '))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_names_match_with_a_version_or_edition_but_not_inside_other_words() {
        for name in
            ["OBS Studio", "OBS Studio (64bit)", "LDPlayer9", "LDPlayer 9", "MuMu Player 12", "BlueStacks X", "Steam", "MSI Afterburner"]
        {
            assert!(is_gaming(name), "{name}");
        }
        for name in ["Steamworks SDK Browser", "Easy Notes", "Lootbox", "Earth", "Notepad", "Itchy", "Steam Link"] {
            assert!(!is_gaming(name), "{name}");
        }
    }
}
