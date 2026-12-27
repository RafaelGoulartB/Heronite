//! The consoles recomps come from: one id for each, whatever a catalogue calls it.

use heronite_i18n::tr;

/// Id, name and short name (brands: not translated), and the ids other catalogues use.
const CONSOLES: [(&str, &str, &str, &[&str]); 39] = [
    ("nes", "NES", "NES", &[]),
    ("snes", "Super Nintendo", "SNES", &[]),
    ("n64", "Nintendo 64", "N64", &[]),
    ("gc", "GameCube", "GameCube", &["gcn"]),
    ("wii", "Wii", "Wii", &[]),
    ("wiiu", "Wii U", "Wii U", &[]),
    ("switch", "Nintendo Switch", "Switch", &[]),
    ("switch2", "Nintendo Switch 2", "Switch 2", &[]),
    ("gb", "Game Boy", "GB", &[]),
    ("gbc", "Game Boy Color", "GBC", &[]),
    ("gba", "Game Boy Advance", "GBA", &[]),
    ("vb", "Virtual Boy", "Virtual Boy", &[]),
    ("ds", "Nintendo DS", "DS", &["nds"]),
    ("3ds", "Nintendo 3DS", "3DS", &[]),
    ("ps1", "PlayStation", "PS1", &[]),
    ("ps2", "PlayStation 2", "PS2", &[]),
    ("ps3", "PlayStation 3", "PS3", &[]),
    ("ps4", "PlayStation 4", "PS4", &[]),
    ("ps5", "PlayStation 5", "PS5", &[]),
    ("psp", "PSP", "PSP", &[]),
    ("vita", "PS Vita", "PS Vita", &[]),
    ("xbox", "Xbox", "Xbox", &["og xbox"]),
    ("x360", "Xbox 360", "Xbox 360", &[]),
    ("xone", "Xbox One", "Xbox One", &[]),
    ("xseries", "Xbox Series X|S", "Xbox Series", &["xsx"]),
    ("sms", "Master System", "Master System", &[]),
    ("genesis", "Mega Drive", "Mega Drive", &["gen"]),
    ("segacd", "Mega-CD", "Mega-CD", &[]),
    ("s32x", "32X", "32X", &["32x"]),
    ("gg", "Game Gear", "Game Gear", &[]),
    ("saturn", "Saturn", "Saturn", &[]),
    ("dc", "Dreamcast", "Dreamcast", &["dreamcast"]),
    ("pce", "TurboGrafx-16", "TG-16", &[]),
    ("cdi", "CD-i", "CD-i", &[]),
    ("3do", "3DO", "3DO", &[]),
    ("amiga", "Amiga", "Amiga", &["ami"]),
    ("atari2600", "Atari 2600", "Atari 2600", &[]),
    ("arcade", "Arcade", "Arcade", &[]),
    ("pc", "PC", "PC", &[]),
];

/// Every other id.
pub const OTHER: &str = "other";

/// The id of the console a catalogue calls `id`.
pub fn canonical(id: &str) -> &'static str {
    let id = id.trim().to_ascii_lowercase();
    CONSOLES.iter().find(|(own, _, _, others)| *own == id || others.contains(&id.as_str())).map_or(OTHER, |(own, ..)| own)
}

/// The name of the console `id` ([`canonical`]).
pub fn console_name(id: &str) -> &'static str {
    CONSOLES.iter().find(|(own, ..)| *own == id).map_or_else(|| tr!("Other"), |(_, name, ..)| name)
}

/// A name short enough for a cover ("PS2"); `None` when the console is not known.
pub fn console_short(id: &str) -> Option<&'static str> {
    CONSOLES.iter().find(|(own, ..)| *own == id).map(|(_, _, short, _)| *short)
}

/// The position of `id` in the lists: makers together, oldest console first.
pub fn order(id: &str) -> usize {
    CONSOLES.iter().position(|(own, ..)| *own == id).unwrap_or(CONSOLES.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_catalogues_mean_the_same_console() {
        for (a, b) in [("gc", "gcn"), ("xbox", "og xbox"), ("dc", "dreamcast"), ("genesis", "gen"), ("ds", "NDS")] {
            assert_eq!(canonical(a), canonical(b), "{a}");
        }
        assert_eq!(console_name(canonical("n64")), "Nintendo 64");
        assert_eq!(canonical("a console of tomorrow"), OTHER);
        assert_eq!((console_short("ps2"), console_short(OTHER)), (Some("PS2"), None));
        assert!(order("nes") < order("ps1") && order("pc") < order(OTHER));
    }
}
