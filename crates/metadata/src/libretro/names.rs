//! The file names libretro-thumbnails keys its pictures by, and the names tried for a game.

use heronite_i18n::Lang;

use crate::rom_names::{dump_title, strip_extension};

const SCRUBBED: &[char] = &['&', '*', '/', ':', '`', '"', '<', '>', '?', '\\', '|'];

/// The file name (without `.png`) the collection uses for the name `name`.
pub fn file_name(name: &str) -> String {
    name.chars().map(|c| if SCRUBBED.contains(&c) { '_' } else { c }).collect()
}

const REGIONS: &[&str] = &[
    "Argentina",
    "Asia",
    "Australia",
    "Austria",
    "Belgium",
    "Brazil",
    "Canada",
    "China",
    "Croatia",
    "Czech",
    "Denmark",
    "Europe",
    "Finland",
    "France",
    "Germany",
    "Greece",
    "Hong Kong",
    "Hungary",
    "India",
    "Ireland",
    "Israel",
    "Italy",
    "Japan",
    "Korea",
    "Latin America",
    "Mexico",
    "Netherlands",
    "New Zealand",
    "Norway",
    "Poland",
    "Portugal",
    "Russia",
    "Scandinavia",
    "Singapore",
    "South Africa",
    "Spain",
    "Sweden",
    "Switzerland",
    "Taiwan",
    "Turkey",
    "UK",
    "Ukraine",
    "United Arab Emirates",
    "Unknown",
    "USA",
    "World",
];

/// The regions to try for a game whose own are not known, best first, for
/// the interface language: its own country, the wide releases, then Japan
/// (a third of a console's collection is Japanese-only). The names are
/// the ones the collection's files carry (`USA, Europe` is one tag).
pub fn regions_for(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::En => &["USA", "Europe", "USA, Europe", "World", "Japan"],
        Lang::De => &["Germany", "Europe", "USA", "USA, Europe", "World", "Japan"],
        Lang::Fr => &["France", "Europe", "USA", "USA, Europe", "World", "Japan"],
        Lang::Es => &["Spain", "Europe", "USA", "USA, Europe", "World", "Japan"],
        Lang::PtBr => &["Brazil", "USA", "Europe", "USA, Europe", "World", "Japan"],
        Lang::ZhCn => &["China", "Taiwan", "Hong Kong", "USA", "Europe", "USA, Europe", "World", "Japan"],
        Lang::Ru => &["Russia", "Europe", "USA, Europe", "USA", "World", "Japan"],
        Lang::Tr => &["Turkey", "Europe", "USA, Europe", "USA", "World", "Japan"],
    }
}

fn is_region_group(group: &str) -> bool {
    group.split(',').map(str::trim).all(|part| REGIONS.contains(&part))
}

/// The single region explicitly tagged in a No-Intro or Redump filename.
/// A multi-region release has no unique region to prefer.
pub(crate) fn single_rom_region(file: &str) -> Option<&str> {
    let mut groups = split(strip_extension(file)).groups.into_iter().filter(|group| is_region_group(group));
    let region = groups.next()?.trim();
    (groups.next().is_none() && !region.contains(',') && region != "Unknown").then_some(region)
}

fn is_language_group(group: &str) -> bool {
    group.split(',').map(str::trim).all(|part| {
        let (code, script) = part.split_once('-').map_or((part, None), |(c, s)| (c, Some(s)));
        let mut chars = code.chars();
        matches!((chars.next(), chars.next(), chars.next()), (Some(a), Some(b), None) if a.is_ascii_uppercase() && b.is_ascii_lowercase())
            && script.is_none_or(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic()))
    })
}

/// A name's title and its `(…)` groups, without the brackets (`[!]`, `[b]`
/// are dump flags and never part of a picture's name).
struct Split<'a> {
    title: &'a str,
    groups: Vec<&'a str>,
}

fn split(name: &str) -> Split<'_> {
    let name = name.trim();
    let at = name.find(['(', '[']).unwrap_or(name.len());
    let (title, mut rest) = (name[..at].trim_end(), &name[at..]);
    let mut groups = Vec::new();
    while let Some(open) = rest.find(['(', '[']) {
        let (opener, closer) = if rest.as_bytes()[open] == b'(' { ('(', ')') } else { ('[', ']') };
        let mut depth = 0u32;
        let mut end = None;
        for (i, c) in rest[open..].char_indices() {
            if c == opener {
                depth += 1;
            } else if c == closer {
                depth -= 1;
                if depth == 0 {
                    end = Some(open + i);
                    break;
                }
            }
        }
        let Some(end) = end else { break };
        if opener == '(' {
            groups.push(&rest[open + 1..end]);
        }
        rest = &rest[end + 1..];
    }
    Split { title, groups }
}

fn article_last(title: &str) -> String {
    for article in ["The", "An", "A"] {
        let Some(rest) = title.strip_prefix(article).and_then(|r| r.strip_prefix(' ')) else { continue };
        return match rest.find(" - ") {
            Some(at) => format!("{}, {article}{}", &rest[..at], &rest[at..]),
            None => format!("{rest}, {article}"),
        };
    }
    title.to_owned()
}

fn no_intro_title(title: &str) -> String {
    article_last(&title.trim().replace(": ", " - "))
}

fn tagged(title: &str, groups: &[&str]) -> String {
    groups.iter().fold(title.to_owned(), |name, group| format!("{name} ({group})"))
}

/// One name to ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// The file name, without `.png`, as the collection spells it.
    pub name: String,
    /// The game's title as people write it (article first, no tags).
    pub title: String,
    /// The dump's own name: a hit is that game on its platform. Only the
    /// first attempt, and only when it is a file's name.
    pub exact: bool,
}

/// The names to ask for, best first, for a game whose ROM is `file` (its title when it has none):.
pub fn attempts(file: Option<&str>, title: &str, regions: &[&str]) -> Vec<Attempt> {
    let file = file.map(str::trim).filter(|f| !f.is_empty());
    let stem = strip_extension(file.unwrap_or(title.trim()));
    let parts = split(stem);
    let mut out: Vec<Attempt> = Vec::new();
    let mut add = |name: String, exact: bool| {
        let title = dump_title(&name);
        let name = file_name(&name);
        if !name.trim().is_empty() && !out.iter().any(|a| a.name == name) {
            out.push(Attempt { name, title, exact });
        }
    };
    add(stem.to_owned(), file.is_some());
    let kept = parts.groups.iter().take_while(|g| is_region_group(g) || is_language_group(g)).count();
    if kept > 0 {
        add(tagged(parts.title, &parts.groups[..kept]), false);
    }
    if let Some(region) = parts.groups.iter().find(|g| is_region_group(g)) {
        add(tagged(parts.title, &[region]), false);
    }
    let own = split(title).title;
    let title = no_intro_title(if parts.groups.is_empty() && !own.is_empty() { own } else { parts.title });
    for region in regions {
        add(tagged(&title, &[region]), false);
    }
    add(title, false);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(file: &str) -> Vec<String> {
        attempts(Some(file), "", regions_for(Lang::En)).into_iter().map(|a| a.name).collect()
    }

    fn names_of(file: Option<&str>, title: &str) -> Vec<String> {
        attempts(file, title, regions_for(Lang::En)).into_iter().map(|a| a.name).collect()
    }

    #[test]
    fn the_names_the_collection_scrubs() {
        for (dump, file) in [
            ("Sonic & Knuckles (World)", "Sonic _ Knuckles (World)"),
            ("Joe & Mac (USA)", "Joe _ Mac (USA)"),
            ("Puzzle & Action - Tanto-R (Japan)", "Puzzle _ Action - Tanto-R (Japan)"),
            ("Q*bert's Qubes (USA)", "Q_bert's Qubes (USA)"),
            ("Zork Zero: The Revenge of Megaboz", "Zork Zero_ The Revenge of Megaboz"),
            ("Legend of Zelda, The - A Link to the Past (USA)", "Legend of Zelda, The - A Link to the Past (USA)"),
            ("Super Mario World 2 - Yoshi's Island (USA)", "Super Mario World 2 - Yoshi's Island (USA)"),
            ("Is it a/b? <yes>|\"no\" `x` \\", "Is it a_b_ _yes___no_ _x_ _"),
        ] {
            assert_eq!(file_name(dump), file, "{dump}");
        }
    }

    #[test]
    fn unique_region_of_a_release_ignores_language_and_revision_tags() {
        for (file, region) in [
            ("Game (Japan) (En,Ja) (Rev 2).gba", Some("Japan")),
            ("Game (USA) [!].nes", Some("USA")),
            ("Game (Europe) (Disc 2).chd", Some("Europe")),
            ("Game (Japan, USA).sfc", None),
            ("Game (Europe) (Japan).sfc", None),
            ("Game (En,Fr).iso", None),
            ("Game [USA].nes", None),
            ("Game (Unknown).gba", None),
            ("Game.nes", None),
        ] {
            assert_eq!(single_rom_region(file), region, "{file}");
        }
    }

    #[test]
    fn a_dump_name_tries_itself_then_shorter_forms() {
        assert_eq!(
            names("Super Metroid (Europe) (En,Fr,De) (Rev 1).sfc")[..4],
            [
                "Super Metroid (Europe) (En,Fr,De) (Rev 1)",
                "Super Metroid (Europe) (En,Fr,De)",
                "Super Metroid (Europe)",
                "Super Metroid (USA)",
            ]
        );
        let list = attempts(Some("Super Metroid (Europe) (En,Fr,De) (Rev 1).sfc"), "", &["USA"]);
        assert_eq!(list.iter().filter(|a| a.exact).count(), 1);
        assert!(list[0].exact);
        assert_eq!(
            names("Sonic The Hedgehog (USA).md")[..3],
            ["Sonic The Hedgehog (USA)", "Sonic The Hedgehog (Europe)", "Sonic The Hedgehog (USA, Europe)"]
        );
        assert_eq!(names("Castlevania - Symphony of the Night (USA) (Track 1).bin")[1], "Castlevania - Symphony of the Night (USA)");
        assert_eq!(names("Game (Japan) [!].zip")[..2], ["Game (Japan) [!]", "Game (Japan)"]);
    }

    #[test]
    fn a_plain_title_is_written_as_the_collection_writes_it() {
        assert_eq!(
            names_of(None, "The Legend of Zelda: A Link to the Past")[..3],
            [
                "The Legend of Zelda_ A Link to the Past",
                "Legend of Zelda, The - A Link to the Past (USA)",
                "Legend of Zelda, The - A Link to the Past (Europe)"
            ]
        );
        assert_eq!(*names_of(None, "The Legend of Zelda: A Link to the Past").last().unwrap(), "Legend of Zelda, The - A Link to the Past");
        assert_eq!(article_last("The Sims"), "Sims, The");
        assert_eq!(article_last("A Bug's Life"), "Bug's Life, A");
        assert_eq!(article_last("The Addams Family - Pugsley's Scavenger Hunt"), "Addams Family, The - Pugsley's Scavenger Hunt");
        assert_eq!(article_last("Theme Park"), "Theme Park");
        assert_eq!(article_last("Anna's Quest"), "Anna's Quest");
        let tetris = names("Tetris.gb");
        assert_eq!(tetris[0], "Tetris");
        assert_eq!(tetris.iter().filter(|n| *n == "Tetris").count(), 1);
        assert_eq!(
            names_of(Some("sonic.md"), "Sonic The Hedgehog")[..3],
            ["sonic", "Sonic The Hedgehog (USA)", "Sonic The Hedgehog (Europe)"]
        );
        assert_eq!(names_of(Some("Super_Mario_World.smc"), "Super Mario World")[1], "Super Mario World (USA)");
        assert_eq!(names_of(Some("Super Metroid (Europe).sfc"), "Metroid 3")[1], "Super Metroid (USA)");
    }
}
