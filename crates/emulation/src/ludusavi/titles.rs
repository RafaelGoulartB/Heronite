//! How Ludusavi names an emulated game.

use regex::Regex;
use std::sync::OnceLock;

/// `strip_tags` of the generator: `re.sub(r"(\s*[(\[][^)\]]*[)\]])+\s*$", "", name)`.
fn tags_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\s*[(\[][^)\]]*[)\]])+\s*$").ok()).as_ref()
}

fn strip_trailing_tags(name: &str) -> String {
    let Some(re) = tags_re() else { return name.to_string() };
    let stripped = re.replace(name, "");
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        name.to_string()
    } else {
        trimmed.to_string()
    }
}

fn rom_title(rom_path: &str) -> Option<String> {
    let file = rom_path.rsplit(['/', '\\']).next()?;
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let title = strip_trailing_tags(stem);
    (!title.trim().is_empty()).then_some(title)
}

/// The names Ludusavi may know an emulated game by, from the catalog id of its
/// emulator ([`super::backup::emulator_engine`]).
pub(super) fn emulator_names(engine: Option<&str>, title: &str, rom_path: Option<&str>) -> Vec<String> {
    let title = title.trim();
    if title.is_empty() {
        return Vec::new();
    }
    let suffixes: &[&str] = match engine.unwrap_or_default() {
        "retroarch" => &["RetroArch"],
        "duckstation" => &["PS1"],
        "pcsx2" => &["PS2"],
        "rpcs3" => &["PS3"],
        "shadps4" => &["PS4"],
        "ppsspp" => &["PSP"],
        "vita3k" => &["Vita"],
        "dolphin" => &["GameCube", "Wii"],
        "cemu" => &["Wii U"],
        "azahar" => &["3DS"],
        "scummvm" => &["ScummVM"],
        _ => return Vec::new(),
    };
    let stripped = strip_trailing_tags(title);
    let mut bases: Vec<&str> = vec![title];
    if stripped != title {
        bases.push(stripped.as_str());
    }
    let rom = rom_path.and_then(rom_title);
    if let Some(rom) = rom.as_deref() {
        if !bases.contains(&rom) {
            bases.push(rom);
        }
    }
    let mut out: Vec<String> = Vec::new();
    for base in bases {
        for suffix in suffixes {
            // Never "Game (RetroArch) (RetroArch)".
            if base.ends_with(&format!("({suffix})")) {
                continue;
            }
            let name = format!("{base} ({suffix})");
            // The bare title is tried before these.
            if name == title || out.contains(&name) {
                continue;
            }
            out.push(name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_only_trailing_tags() {
        let cases = [
            ("Turbo Goose Racer (World)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA, Europe)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (Japan, USA, Europe)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (Latin America)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (Japan) (En,Ja)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (Rev A)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (Rev 1) (Beta)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (Rev 1) (Kiosk)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (Japan) (Virtual Console)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (eShop) (Rev 1)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (Unl)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (Proto) (1994-01-01)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (Disc 1) (Rev 1)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (Europe) (Disc 3)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (Japan) (Alt)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (Rerelease)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) [!]", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) [b1]", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) [o1]", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) [a1]", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) [f1]", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) [p1]", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) [h1C]", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) [T+Eng1.0]", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (PRG 0)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (USA) (Hack)", "Turbo Goose Racer"),
            ("Robot Gardener (Unl) (1993)", "Robot Gardener"),
            ("Robot Gardener [b] (USA) (Rev A)", "Robot Gardener"),
            ("Robot Gardener (USA) [b1] [!]", "Robot Gardener"),
            ("Turbo Goose Racer (1993)(Nintendo)(USA)(En)", "Turbo Goose Racer"),
            ("Turbo Goose Racer (1993)(Nintendo)(Europe)(En,Fr,De)", "Turbo Goose Racer"),
            ("Robot Gardener (USA)(Rev 1)", "Robot Gardener"),
            ("Robot Gardener (USA) (Disc 1) (Side A)", "Robot Gardener"),
            ("Robot Gardener (v1.1)", "Robot Gardener"),
            ("Robot Gardener ()", "Robot Gardener"),
            ("Robot Gardener []", "Robot Gardener"),
            ("Robot Gardener  (USA)  ", "Robot Gardener"),
            ("\tRobot Gardener (USA)\t", "Robot Gardener"),
            ("Robot Gardener - Turbo Edition (USA)", "Robot Gardener - Turbo Edition"),
            ("Turbo Goose Racer: Turbo Edition (USA)", "Turbo Goose Racer: Turbo Edition"),
            ("Robot Gardener, Inc. (Turbo Microgame$!)", "Robot Gardener, Inc."),
            ("Turbo Goose Racer (USA) v1.2", "Turbo Goose Racer (USA) v1.2"),
            ("Turbo Goose Racer (USA) v1.2 (Hack)", "Turbo Goose Racer (USA) v1.2"),
            ("Robot Gardener (USA) Extra", "Robot Gardener (USA) Extra"),
            ("Robot Gardener (USA) 2", "Robot Gardener (USA) 2"),
            ("(USA)", "(USA)"),
            ("   ", "   "),
            ("Robot Gardener ((USA))", "Robot Gardener ((USA))"),
            ("Robot Gardener (a)b)", "Robot Gardener (a)b)"),
            ("Robot Gardener (USA", "Robot Gardener (USA"),
            ("A Very Long Game Name Cut At Fo", "A Very Long Game Name Cut At Fo"),
        ];
        for (name, expected) in cases {
            assert_eq!(strip_trailing_tags(name), expected, "{name:?}");
        }
    }
}
