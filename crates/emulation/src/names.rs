//! ROM name cleanup (port of `emulation/names.ts`).

use regex::Regex;
use std::sync::OnceLock;

fn props_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[(.*?)\]|\((.*?)\)").unwrap())
}

fn ws_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn ext_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\.[^.]+$").unwrap())
}

/// `sanitizeRomName`.
pub fn sanitize_rom_name(name: &str) -> String {
    let no_props = props_re().replace_all(name, "");
    let mut s = String::with_capacity(no_props.len());
    for c in no_props.chars() {
        match c {
            '\u{2019}' | '`' => s.push('\''),
            '\u{2122}' | '\u{00AE}' | '\u{00A9}' => {}
            '_' => s.push(' '),
            c => s.push(c),
        }
    }
    heronite_data::text::rom_article_first(ws_re().replace_all(&s, " ").trim())
}

/// `romProperties`: the comma-separated parts of every `(...)` / `[...]`.
pub fn rom_properties(original: &str) -> Vec<String> {
    let mut out = Vec::new();
    for caps in props_re().captures_iter(original) {
        let value =
            caps.get(1).map(|m| m.as_str()).filter(|s| !s.is_empty()).or_else(|| caps.get(2).map(|m| m.as_str()).filter(|s| !s.is_empty()));
        let Some(value) = value else { continue };
        for part in value.split(',') {
            let t = part.trim();
            if !t.is_empty() {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// `romDiscLabel`: the first property that starts with disc/disk/side.
pub fn rom_disc_label(original: &str) -> Option<String> {
    rom_properties(original).into_iter().find(|p| {
        let lower = p.to_lowercase();
        ["disc", "disk", "side"].iter().any(|w| {
            lower.strip_prefix(w).is_some_and(|rest| rest.chars().next().map(|c| !(c.is_alphanumeric() || c == '_')).unwrap_or(true))
        })
    })
}

/// The name of a ROM file without its extension and its disc/disk/side
/// property (`FF7 (USA) (Disc 2).bin` → `FF7 (USA)`): what the discs of one
/// game share, while regions and revisions stay apart.
pub fn name_without_disc(file_name: &str) -> String {
    let base = strip_ext(file_name);
    let kept = props_re().replace_all(&base, |caps: &regex::Captures| {
        let whole = caps.get(0).map_or("", |m| m.as_str());
        if rom_disc_label(whole).is_some() {
            String::new()
        } else {
            whole.to_string()
        }
    });
    ws_re().replace_all(&kept, " ").trim().to_string()
}

/// A folder's name without the disc it is for (`FF7 (USA) (Disc 2)` →
/// `FF7 (USA)`, `CD1` → nothing); `None` when it names no disc.
pub fn folder_without_disc(folder: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)(?:^|[\s_\-(\[]+)(?:disc|disk|cd)[\s_\-]*\d{1,2}\s*[)\]]?\s*$").unwrap());
    let found = re.find(folder)?;
    Some(folder[..found.start()].trim().to_string())
}

/// `titleFromRomPath(fileName)`.
pub fn title_from_rom_path(file_name: &str) -> String {
    let base = ext_re().replace(file_name, "").to_string();
    let clean = sanitize_rom_name(&base);
    if clean.is_empty() {
        base
    } else {
        clean
    }
}

/// `fileName.replace(/\.[^.]+$/, '')`.
pub fn strip_ext(file_name: &str) -> String {
    ext_re().replace(file_name, "").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_like_ts() {
        assert_eq!(sanitize_rom_name("Tony Hawk_s Underground (USA) [!]"), "Tony Hawk s Underground");
        assert_eq!(sanitize_rom_name("Mario\u{2019}s Game\u{2122}"), "Mario's Game");
        assert_eq!(sanitize_rom_name("(USA)"), "");
    }

    #[test]
    fn a_folder_of_one_disc_is_named_by_its_game() {
        let of = |folder: &str| folder_without_disc(folder);
        for folder in ["FF7 (USA) (Disc 2)", "FF7 (USA) [CD2]", "FF7 (USA) - Disc 2", "FF7 (USA) disk_2"] {
            assert_eq!(of(folder).as_deref(), Some("FF7 (USA)"), "{folder}");
        }
        assert_eq!(of("Disc 1").as_deref(), Some(""));
        for folder in ["FF7", "Discovery 2", "ABCD2", "Disc 1 extras"] {
            assert_eq!(of(folder), None, "{folder}");
        }
    }

    #[test]
    fn discs_share_a_name_regions_do_not() {
        assert_eq!(name_without_disc("FF7 (USA) (Disc 2).bin"), "FF7 (USA)");
        assert_eq!(name_without_disc("FF7 (USA) [Disk 1] (Rev 1).bin"), "FF7 (USA) (Rev 1)");
        assert_eq!(name_without_disc("Zelda (Europe).iso"), "Zelda (Europe)");
        assert_eq!(name_without_disc("Game (Discovery).iso"), "Game (Discovery)");
    }
}
