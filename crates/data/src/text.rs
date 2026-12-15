//! Text helpers that reproduce the JavaScript behaviour Heronite relies on:
//! `String.prototype.localeCompare`, `facetKey`, `toPlainText`,
//! `formatTimestamp`, `removeSpecialcharacters`.

use std::cmp::Ordering;

use chrono::{DateTime, Datelike, Local, NaiveDate};
use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::{Collator, CollatorBorrowed};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

thread_local! {
    // `CollatorBorrowed` is neither `Send` nor `Sync`, so one per thread.
    static COLLATOR: CollatorBorrowed<'static> =
        Collator::try_new(Default::default(), CollatorOptions::default())
            .expect("compiled collation data");
    static COLLATOR_BASE: CollatorBorrowed<'static> = {
        let mut options = CollatorOptions::default();
        options.strength = Some(Strength::Primary);
        Collator::try_new(Default::default(), options).expect("compiled collation data")
    };
}

/// `a.localeCompare(b)` (ICU root collation, like V8 with an `en` locale).
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    COLLATOR.with(|c| c.compare(a, b))
}

/// `a.localeCompare(b, undefined, { sensitivity: 'base' })`.
pub fn locale_cmp_base(a: &str, b: &str) -> Ordering {
    COLLATOR_BASE.with(|c| c.compare(a, b))
}

/// `facetKey` of `collectionFacets.ts`: NFD, no combining marks, collapsed
/// whitespace, trimmed, lower-cased.
pub fn facet_key(value: &str) -> String {
    let stripped: String = value.nfd().filter(|c| !('\u{0300}'..='\u{036f}').contains(c)).collect();
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.to_lowercase()
}

/// Latin and Greek letters: the scripts whose accents `title_key` folds
/// (Cyrillic `й` and `ё` are letters of their own, not accented `и` and `е`).
fn is_latin_or_greek(c: char) -> bool {
    matches!(c, 'a'..='z' | '\u{00c0}'..='\u{024f}' | '\u{0370}'..='\u{03ff}' | '\u{1e00}'..='\u{1eff}' | '\u{1f00}'..='\u{1fff}')
}

/// Whether `c` is part of a word of a title: a letter or digit of any script,
/// or a mark on one (`é` as `e` and U+0301).
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || is_combining_mark(c)
}

/// The words of a game title in a form two spellings of it share: lower case,
/// accents of Latin and Greek letters folded (`Pokémon` = `Pokemon`, `Straße`
/// = `Strasse`), width and compatibility forms unified (`Ⅱ` = `II`), and every
/// run of characters that are not letters or digits (in any script) one space.
/// Titles with no letter or digit give `""`, which callers must not match
/// against anything.
pub fn title_key(value: &str) -> String {
    // NFKD would turn the trade mark signs into letters (`™` = `TM`).
    let lower = value.to_lowercase().replace(['™', '℠'], " ");
    let mut out = String::with_capacity(lower.len());
    let mut gap = false;
    let mut folds = false;
    // Lower case again: NFKD brings capitals (`№` = `No`, `ℂ` = `C`).
    for c in lower.nfkd().flat_map(char::to_lowercase) {
        if matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}') {
            continue;
        }
        if is_combining_mark(c) {
            // A mark belongs to the letter before it: after a gap it is dropped;
            // accents of Latin and Greek letters are folded.
            if !gap && !out.is_empty() && !(folds && matches!(c, '\u{0300}'..='\u{036f}')) {
                out.push(c);
            }
        } else if c.is_alphanumeric() {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            folds = is_latin_or_greek(c);
            match c {
                'ß' => out.push_str("ss"),
                'æ' => out.push_str("ae"),
                'œ' => out.push_str("oe"),
                'ø' => out.push('o'),
                'ł' => out.push('l'),
                'đ' => out.push('d'),
                c => out.push(c),
            }
        } else {
            gap = true;
        }
    }
    // NFC joins what NFKD took apart and was kept: kana voicing, Hangul, `й`.
    out.nfc().collect()
}

/// `splitNames`: comma separated list, trimmed, empty items dropped.
pub fn split_names(value: Option<&str>) -> Vec<String> {
    value.map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()).unwrap_or_default()
}

/// `uniqueNames`: trims, drops empties, de-duplicates by [`facet_key`].
pub fn unique_names<'a>(items: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in items {
        let value = raw.trim();
        if value.is_empty() {
            continue;
        }
        if seen.insert(facet_key(value)) {
            out.push(value.to_owned());
        }
    }
    out
}

/// Platform names as the app shows them. Lutris and Playnite call the Mac
/// "Macintosh"; IGDB and the stores call it "Mac", so one name keeps a single
/// Platform filter and sorts it with the PC platforms. Keeps the order and
/// drops a name the renaming makes a repeat of.
pub fn platform_names(names: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .into_iter()
        .map(|name| if name.trim().eq_ignore_ascii_case("macintosh") { "Mac".to_owned() } else { name })
        .filter(|name| seen.insert(facet_key(name)))
        .collect()
}

/// `toPlainText` of `CollectionFocus.tsx`: tags become spaces, `&nbsp;` too,
/// whitespace collapsed.
pub fn to_plain_text(value: &str) -> String {
    let mut no_tags = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('<') {
        no_tags.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('>') {
            // `<[^>]+>` needs at least one character before the `>`.
            Some(end) if end > 0 => {
                no_tags.push(' ');
                rest = &after[end + 1..];
            }
            _ => {
                no_tags.push('<');
                rest = after;
            }
        }
    }
    no_tags.push_str(rest);
    no_tags.replace("&nbsp;", " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A description as the Focus shows it: plain text keeps its lines and
/// paragraphs (one blank line between two at most, spaces collapsed within
/// each line); HTML is [`to_plain_text`]'s one line, as its own line breaks
/// are only its source's layout.
pub fn to_plain_paragraphs(value: &str) -> String {
    let bytes = value.as_bytes();
    let html = bytes.windows(2).any(|w| w[0] == b'<' && (w[1].is_ascii_alphabetic() || matches!(w[1], b'/' | b'!')));
    if html {
        return to_plain_text(value);
    }
    let mut out = String::with_capacity(value.len());
    let mut blank = false;
    for line in value.replace("&nbsp;", " ").lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank { "\n\n" } else { "\n" });
        }
        out.push_str(&line);
        blank = false;
    }
    out
}

/// `removeSpecialcharacters` of `backend/utils.ts` (key of the wiki cache).
pub fn remove_special_characters(text: &str) -> String {
    const REMOVED: &str = ":|/*?<>\\&{}%$@`!™+'\"®";
    text.chars().filter(|c| !REMOVED.contains(*c)).collect()
}

/// Which `toLocaleDateString(undefined, numeric)` layout to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DateLocale {
    /// `M/D/YYYY`
    #[default]
    En,
    /// `DD/MM/YYYY`
    Pt,
    /// `D/M/YYYY`
    Es,
    /// `DD/MM/YYYY`
    Fr,
    /// `D.M.YYYY`
    De,
}

impl DateLocale {
    /// From Heroic's `language` setting (`en`, `pt`, `pt-BR`...).
    pub fn from_language(language: &str) -> Self {
        let short = language.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
        match short.as_str() {
            "pt" => Self::Pt,
            "fr" => Self::Fr,
            "es" | "it" => Self::Es,
            "de" | "cs" | "fi" | "hu" => Self::De,
            _ => Self::En,
        }
    }

    pub fn format(self, y: i32, m: u32, d: u32) -> String {
        match self {
            Self::En => format!("{m}/{d}/{y}"),
            Self::Pt | Self::Fr => format!("{d:02}/{m:02}/{y}"),
            Self::Es => format!("{d}/{m}/{y}"),
            Self::De => format!("{d}.{m}.{y}"),
        }
    }
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month_from_name(name: &str) -> Option<u32> {
    let lower = name.trim_end_matches('.').to_ascii_lowercase();
    if lower.len() < 3 {
        return None;
    }
    MONTHS.iter().position(|m| lower.starts_with(m)).map(|i| i as u32 + 1)
}

/// Parses the date formats found in metadata (`2020-05-12`, `2007-9-14`,
/// `19 Sep, 2022`, `Apr 22, 2013`) as a calendar date, without any timezone
/// shift.
pub(crate) fn parse_calendar_date(value: &str) -> Option<(i32, u32, u32)> {
    let value = value.trim();
    let date_part = value.split(['T', ' ']).next().unwrap_or(value);
    let nums: Vec<&str> = date_part.split('-').collect();
    if nums.len() == 3 && nums.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
        let (y, m, d) = (nums[0].parse().ok()?, nums[1].parse().ok()?, nums[2].parse().ok()?);
        NaiveDate::from_ymd_opt(y, m, d)?;
        return Some((y, m, d));
    }
    // "19 Sep, 2022" / "Apr 22, 2013"
    let words: Vec<&str> = value.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()).collect();
    if words.len() == 3 {
        let (day, month, year) = match (month_from_name(words[1]), month_from_name(words[0])) {
            (Some(m), _) => (words[0].parse::<u32>().ok()?, m, words[2].parse::<i32>().ok()?),
            (None, Some(m)) => (words[1].parse::<u32>().ok()?, m, words[2].parse::<i32>().ok()?),
            _ => return None,
        };
        NaiveDate::from_ymd_opt(year, month, day)?;
        return Some((year, month, day));
    }
    None
}

/// `formatTimestamp` of `CollectionFocus.tsx`. Instants with a timezone (the
/// ISO strings Heroic stores for first/last played) are converted to local
/// time; date-only values are shown as written. Unparseable text is returned
/// as is.
///
/// Deviation from the TS: `new Date('2020-05-12')` is parsed as UTC, so
/// Heronite shows the previous day west of UTC. This does not.
pub fn format_timestamp(value: &str, locale: DateLocale) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.len() == 4 && value.bytes().all(|b| b.is_ascii_digit()) {
        return value.to_owned();
    }
    if let Ok(instant) = DateTime::parse_from_rfc3339(value) {
        let local = instant.with_timezone(&Local);
        return locale.format(local.year(), local.month(), local.day());
    }
    match parse_calendar_date(value) {
        Some((y, m, d)) => locale.format(y, m, d),
        None => value.to_owned(),
    }
}

/// `sanitize-filename` (npm) with an empty replacement, as Heroic uses it for
/// shortcut file names (creating and removing them must agree).
pub fn sanitize_filename(input: &str) -> String {
    let mut s: String = input
        .chars()
        .filter(|c| !matches!(c, '/' | '?' | '<' | '>' | '\\' | ':' | '*' | '|' | '"') && !matches!(*c as u32, 0x00..=0x1f | 0x80..=0x9f))
        .collect();
    if !s.is_empty() && s.chars().all(|c| c == '.') {
        s.clear();
    }
    let lower = s.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("");
    let reserved = matches!(stem, "con" | "prn" | "aux" | "nul")
        || ((stem.starts_with("com") || stem.starts_with("lpt")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.clear();
    }
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    // 255 bytes, on a char boundary.
    while s.len() > 255 {
        s.pop();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_compare_matches_icu_expectations() {
        let mut v = vec!["zeta", "Alpha", "alpha", "Ōkami", "okami", "10 Dead", "2 Dead", "A b", "Ab", "Ao"];
        v.sort_by(|a, b| locale_cmp(a, b));
        assert_eq!(v, ["10 Dead", "2 Dead", "A b", "Ab", "alpha", "Alpha", "Ao", "okami", "Ōkami", "zeta"]);
        assert_eq!(locale_cmp_base("Alpha", "alpha"), Ordering::Equal);
        assert_eq!(locale_cmp_base("Ōkami", "okami"), Ordering::Equal);
    }

    #[test]
    fn macintosh_is_mac() {
        let names = |v: &[&str]| platform_names(v.iter().map(|s| s.to_string()).collect());
        assert_eq!(names(&["Linux", "Macintosh", "Windows"]), ["Linux", "Mac", "Windows"]);
        assert_eq!(names(&["Mac", "macintosh", "Linux"]), ["Mac", "Linux"], "no second Mac");
        assert_eq!(names(&["Apple Macintosh II"]), ["Apple Macintosh II"], "only the whole name");
    }

    #[test]
    fn title_key_folds_accents_and_keeps_any_script() {
        assert_eq!(title_key("Pokémon Red"), "pokemon red");
        assert_eq!(title_key("Pokemon  RED"), title_key("Pokémon Red"));
        assert_eq!(title_key("Ünïcode — dash"), "unicode dash");
        assert_eq!(title_key("Straße"), "strasse");
        assert_eq!(title_key("HADES™ 2℠"), "hades 2");
        assert_eq!(title_key("Baldur’s Gate 3"), "baldur s gate 3");
        assert_eq!(title_key("Final Fantasy Ⅶ"), "final fantasy vii");
        assert_eq!(title_key("ファイナルファンタジーVII"), "ファイナルファンタジーvii");
        assert_eq!(title_key("ゲーム: ガ"), "ゲーム ガ");
        assert_eq!(title_key("Ведьмак 3: Дикая Охота"), "ведьмак 3 дикая охота");
        assert_eq!(title_key("한글 게임"), "한글 게임");
        assert_eq!(title_key("เกม: ภาค 2"), "เกม ภาค 2");
        // Marks follow their letter: none after a gap, no variation selectors.
        assert_eq!(title_key("Hades ❤\u{fe0f}"), "hades");
        assert_eq!(title_key("HADES™\u{fe0f}"), "hades");
        // Capitals that only appear when NFKD expands a sign or a styled letter.
        assert_eq!(title_key("№5 ℂ𝐇𝐀𝐎𝐒"), "no5 chaos");
        assert_eq!(title_key("ＨＡＤＥＳ"), "hades");
        assert_eq!(title_key("Hades\u{fe0f} 2"), "hades 2");
        assert_eq!(title_key("\u{0301}Hades"), "hades");
        // Only Latin and Greek accents fold.
        assert_eq!(title_key("Чёрный Ёж: Йод"), "чёрный ёж йод");
        assert_ne!(title_key("Йод"), title_key("Иод"));
        assert_eq!(title_key("Όμως ά"), "ομως α");
        assert_eq!(title_key(" ... "), "");
        assert_eq!(title_key(""), "");
    }

    #[test]
    fn facet_key_strips_accents_and_spacing() {
        assert_eq!(facet_key("  Café   Déjà "), "cafe deja");
        assert_eq!(facet_key("Action"), facet_key("action "));
    }

    #[test]
    fn plain_text_strips_tags() {
        assert_eq!(to_plain_text("<p>Hello&nbsp;<b>world</b></p>\n x"), "Hello world x");
        assert_eq!(to_plain_text("a < b > c <> d"), "a c <> d");
        assert_eq!(to_plain_text("1 <2 and 3> 4"), "1 4");
        // Plain text keeps its paragraphs; HTML is one line.
        assert_eq!(
            to_plain_paragraphs("  First  line\r\nsame paragraph\n\n\n\n Second&nbsp;one \n"),
            "First line\nsame paragraph\n\nSecond one"
        );
        assert_eq!(to_plain_paragraphs("<p>A</p>\n\n<p>B</p>"), "A B");
        assert_eq!(to_plain_paragraphs("1 < 2\n\n3 > 2"), "1 < 2\n\n3 > 2");
        assert_eq!(to_plain_paragraphs(" \n "), "");
    }

    #[test]
    fn special_characters_are_removed_like_heroic() {
        assert_eq!(remove_special_characters("Onimusha: Way of the Sword"), "Onimusha Way of the Sword");
        assert_eq!(remove_special_characters("Tom's Game® 2™ | x"), "Toms Game 2  x");
    }

    #[test]
    fn dates_format_like_intl() {
        assert_eq!(format_timestamp("2024-09-19", DateLocale::En), "9/19/2024");
        assert_eq!(format_timestamp("2007-9-14", DateLocale::En), "9/14/2007");
        assert_eq!(format_timestamp("19 Sep, 2022", DateLocale::Pt), "19/09/2022");
        assert_eq!(format_timestamp("Apr 22, 2013", DateLocale::En), "4/22/2013");
        assert_eq!(format_timestamp("2010", DateLocale::En), "2010");
        assert_eq!(format_timestamp("Coming soon", DateLocale::En), "Coming soon");
        assert_eq!(format_timestamp("", DateLocale::En), "");
        assert_eq!(DateLocale::from_language("pt-BR"), DateLocale::Pt);
        assert_eq!(DateLocale::from_language("en"), DateLocale::En);
    }

    #[test]
    fn sanitize_matches_npm_package() {
        assert_eq!(sanitize_filename("Half-Life: Alyx"), "Half-Life Alyx");
        assert_eq!(sanitize_filename("a/b\\c?d*e|f\"g<h>i"), "abcdefghi");
        assert_eq!(sanitize_filename("Game..."), "Game");
        assert_eq!(sanitize_filename("trailing "), "trailing");
        assert_eq!(sanitize_filename(".."), "");
        assert_eq!(sanitize_filename("CON"), "");
        assert_eq!(sanitize_filename("con.txt"), "");
        assert_eq!(sanitize_filename("COM1"), "");
        assert_eq!(sanitize_filename("com10"), "com10");
        assert_eq!(sanitize_filename("COM0"), "");
        assert_eq!(sanitize_filename("del\u{7f}"), "del\u{7f}");
        assert_eq!(sanitize_filename("The Witcher 3: Wild Hunt"), "The Witcher 3 Wild Hunt");
        assert_eq!(sanitize_filename("tab\there"), "tabhere");
        assert_eq!(sanitize_filename(&"a".repeat(300)).len(), 255);
    }
}
