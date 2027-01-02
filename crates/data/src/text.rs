use std::cmp::Ordering;

use chrono::{DateTime, Datelike, Local, NaiveDate};
use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::CollatorBorrowed;
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};
use icu_properties::{CodePointMapData, CodePointMapDataBorrowed};

// Root-only baked collators: zero per-locale tailoring tables in the binary.
const COLLATOR: CollatorBorrowed<'static> = CollatorBorrowed::new_root(CollatorOptions::default());
const COLLATOR_BASE: CollatorBorrowed<'static> = {
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Primary);
    CollatorBorrowed::new_root(options)
};
const NFD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfd();
const NFKD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfkd();
const NFC: ComposingNormalizerBorrowed<'static> = ComposingNormalizerBorrowed::new_nfc();
const GENERAL_CATEGORY: CodePointMapDataBorrowed<'static, GeneralCategory> = CodePointMapData::<GeneralCategory>::new();

pub(crate) fn nfd_chars(s: &str) -> impl Iterator<Item = char> + '_ {
    NFD.normalize_iter(s.chars())
}

pub(crate) fn nfc_chars(iter: impl Iterator<Item = char>) -> impl Iterator<Item = char> {
    NFC.normalize_iter(iter)
}

fn is_combining_mark(c: char) -> bool {
    GeneralCategoryGroup::Mark.contains(GENERAL_CATEGORY.get(c))
}

/// `a.localeCompare(b)` (ICU root collation, like V8 with an `en` locale).
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    COLLATOR.compare(a, b)
}

/// `a.localeCompare(b, undefined, { sensitivity: 'base' })`.
pub fn locale_cmp_base(a: &str, b: &str) -> Ordering {
    COLLATOR_BASE.compare(a, b)
}

/// `facetKey` of `collectionFacets.ts`: NFD, no combining marks, collapsed
/// whitespace, trimmed, lower-cased.
pub fn facet_key(value: &str) -> String {
    let stripped: String = nfd_chars(value).filter(|c| !('\u{0300}'..='\u{036f}').contains(c)).collect();
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.to_lowercase()
}

fn is_latin_or_greek(c: char) -> bool {
    matches!(c, 'a'..='z' | '\u{00c0}'..='\u{024f}' | '\u{0370}'..='\u{03ff}' | '\u{1e00}'..='\u{1eff}' | '\u{1f00}'..='\u{1fff}')
}

/// Whether `c` is part of a word of a title: a letter or digit of any script,
/// or a mark on one (`é` as `e` and U+0301).
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || is_combining_mark(c)
}

/// Put the article of a dump name back before its title, leaving any subtitle
/// and the tags that distinguish versions in place.
pub fn rom_article_first(title: &str) -> String {
    const ARTICLES: &[&str] = &["The", "A", "An", "Die", "Der", "Das", "Le", "La", "Les", "L'", "El", "Los", "Las", "Il", "Lo", "Gli"];
    for (at, _) in title.match_indices(", ") {
        let head = &title[..at];
        if head.is_empty() || head.contains(['(', '[']) {
            continue;
        }
        for &article in ARTICLES {
            let Some(rest) = title[at + 2..].strip_prefix(article) else { continue };
            if rest.is_empty() || [" - ", ": ", " (", " ["].iter().any(|sep| rest.starts_with(sep)) {
                let space = if article.ends_with('\'') { "" } else { " " };
                return format!("{article}{space}{head}{rest}");
            }
        }
    }
    title.to_owned()
}

/// The words of a game title in a form two spellings of it share: lower case,
/// accents of Latin and Greek letters folded (`Pokémon` = `Pokemon`, `Straße`
/// = `Strasse`), width and compatibility forms unified (`Ⅱ` = `II`), and every
/// run of characters that are not letters or digits (in any script) one space.
pub fn title_key(value: &str) -> String {
    // NFKD would turn the trade mark signs into letters (`™` = `TM`).
    let lower = value.to_lowercase().replace(['™', '℠'], " ");
    let mut out = String::with_capacity(lower.len());
    let mut gap = false;
    let mut folds = false;
    // Lower case again: NFKD brings capitals (`№` = `No`, `ℂ` = `C`).
    for c in NFKD.normalize_iter(lower.chars()).flat_map(char::to_lowercase) {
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
    NFC.normalize(&out).into_owned()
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
            Some(_) => {
                no_tags.push('<');
                rest = after;
            }
            // No tag ends from here on.
            None => {
                rest = &rest[start..];
                break;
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

/// Numeric dates shared by the library and session editor. Keep the order
/// explicit so the editor can read back the same day it displayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateLocale {
    MonthFirst,
    DayFirst(char),
    YearFirst(char),
}

// Read the system once per preference change, never while drawing a frame.
static SYSTEM_DATE: std::sync::RwLock<Option<DateLocale>> = std::sync::RwLock::new(None);

impl DateLocale {
    pub fn current() -> Self {
        SYSTEM_DATE.read().unwrap().unwrap_or_else(|| Self::for_language(heronite_i18n::current()))
    }

    pub fn follow_system(enabled: bool) {
        let pattern = enabled.then(heronite_platform::locale::date_pattern).flatten();
        *SYSTEM_DATE.write().unwrap() = pattern.as_deref().and_then(Self::from_pattern);
    }

    // Only accept numeric layouts the session editor can read back. Always
    // show four year digits, even when the system asks for a two-digit year.
    fn from_pattern(pattern: &str) -> Option<Self> {
        let sep = pattern.chars().find(|c| matches!(c, '/' | '-' | '.'))?;
        let mut fields = pattern.split(sep).map(|field| match field.trim() {
            "%d" | "%e" | "d" | "dd" => 'd',
            "%m" | "M" | "MM" => 'm',
            "%Y" | "%y" | "yy" | "yyyy" => 'y',
            _ => '?',
        });
        match (fields.next()?, fields.next()?, fields.next()?, fields.next()) {
            ('m', 'd', 'y', None) if sep == '/' => Some(Self::MonthFirst),
            ('d', 'm', 'y', None) => Some(Self::DayFirst(sep)),
            ('y', 'm', 'd', None) => Some(Self::YearFirst(sep)),
            _ => None,
        }
    }

    fn for_language(lang: heronite_i18n::Lang) -> Self {
        use heronite_i18n::Lang;
        match lang {
            Lang::En => Self::MonthFirst,
            Lang::PtBr | Lang::Es | Lang::Fr | Lang::It => Self::DayFirst('/'),
            Lang::De | Lang::Ru | Lang::Tr | Lang::Pl | Lang::Uk => Self::DayFirst('.'),
            Lang::Ja | Lang::ZhCn => Self::YearFirst('/'),
        }
    }

    /// Date without the year for compact clocks and overlay labels.
    pub fn short(self, date: NaiveDate) -> String {
        let (m, d) = (date.month(), date.day());
        match self {
            Self::MonthFirst => format!("{m:02}/{d:02}"),
            Self::DayFirst(s) => format!("{d:02}{s}{m:02}"),
            Self::YearFirst(s) => format!("{m:02}{s}{d:02}"),
        }
    }

    /// A stored instant in local time. Leave unrecognized values intact.
    pub fn format_instant(self, value: &str) -> String {
        match DateTime::parse_from_rfc3339(value) {
            Ok(at) => self.date_time(at.with_timezone(&Local)),
            Err(_) => value.to_owned(),
        }
    }

    pub fn date_time(self, at: DateTime<Local>) -> String {
        self.with_time(at, heronite_i18n::time_pattern())
    }

    pub fn date_time_seconds(self, at: DateTime<Local>) -> String {
        self.with_time(at, if heronite_i18n::clock_24h() { "%H:%M:%S" } else { "%-I:%M:%S %p" })
    }

    fn with_time(self, at: DateTime<Local>, pattern: &str) -> String {
        let date = self.format(at.year(), at.month(), at.day());
        format!("{date}, {}", at.format(pattern))
    }

    pub fn format(self, y: i32, m: u32, d: u32) -> String {
        match self {
            Self::MonthFirst => format!("{m}/{d}/{y:04}"),
            Self::DayFirst(s) => format!("{d:02}{s}{m:02}{s}{y:04}"),
            Self::YearFirst(s) => format!("{y:04}{s}{m:02}{s}{d:02}"),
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

/// `value` with up to `digits` decimals, none that are zeros, and the interface language's
/// separator.
pub fn decimal(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    text.replace('.', heronite_i18n::current().decimal_separator().encode_utf8(&mut [0; 4]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_that_never_ends_is_text_once() {
        assert_eq!(to_plain_text("Press <Enter"), "Press <Enter");
        assert_eq!(to_plain_paragraphs("<b>Press</b> <Enter now"), "Press <Enter now");
    }

    #[test]
    fn locale_compare_matches_icu_expectations() {
        let mut v = vec!["zeta", "Alpha", "alpha", "Ōkami", "okami", "10 Dead", "2 Dead", "A b", "Ab", "Ao"];
        v.sort_by(|a, b| locale_cmp(a, b));
        assert_eq!(v, ["10 Dead", "2 Dead", "A b", "Ab", "alpha", "Alpha", "Ao", "okami", "Ōkami", "zeta"]);
        assert_eq!(locale_cmp_base("Alpha", "alpha"), Ordering::Equal);
        assert_eq!(locale_cmp_base("Ōkami", "okami"), Ordering::Equal);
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

#[cfg(test)]
mod date_tests {
    use super::*;
    use heronite_i18n::Lang;

    #[test]
    fn reads_numeric_short_dates_from_windows_and_linux() {
        for (pattern, expected) in [
            ("dd.MM.yyyy", "03.02.2025"),
            ("%d.%m.%Y", "03.02.2025"),
            ("M/d/yyyy", "2/3/2025"),
            ("%m/%d/%y", "2/3/2025"),
            ("%d/%m/%Y", "03/02/2025"),
            ("yyyy-MM-dd", "2025-02-03"),
            ("%Y/%m/%d", "2025/02/03"),
        ] {
            let locale = DateLocale::from_pattern(pattern).unwrap();
            assert_eq!(locale.format(2025, 2, 3), expected);
            assert_eq!(crate::sessions::parse_date(expected, locale), NaiveDate::from_ymd_opt(2025, 2, 3));
        }
        for pattern in ["", "dd MMM yyyy", "dd/mm", "d/d/d", "%x", "%Y-%m-%d %H:%M"] {
            assert_eq!(DateLocale::from_pattern(pattern), None);
        }
    }

    #[test]
    fn dates_round_trip_in_every_interface_language() {
        let cases = [
            ("en_US", "4/27/2024", "2/3/2025"),
            ("pt-BR", "27/04/2024", "03/02/2025"),
            ("es", "27/04/2024", "03/02/2025"),
            ("fr", "27/04/2024", "03/02/2025"),
            ("de", "27.04.2024", "03.02.2025"),
            ("ru_RU.UTF-8", "27.04.2024", "03.02.2025"),
            ("tr-TR", "27.04.2024", "03.02.2025"),
            ("pl-PL", "27.04.2024", "03.02.2025"),
            ("uk-UA", "27.04.2024", "03.02.2025"),
            ("it-IT", "27/04/2024", "03/02/2025"),
            ("ja-JP", "2024/04/27", "2025/02/03"),
            ("zh-CN", "2024/04/27", "2025/02/03"),
        ];
        assert_eq!(cases.len(), Lang::ALL.len());
        for (code, played, session) in cases {
            let locale = DateLocale::for_language(Lang::parse(code).unwrap());
            assert_eq!(format_timestamp("2024-04-27", locale), played, "{code}");
            assert_eq!(locale.format(2025, 2, 3), session, "{code}");
            assert_eq!(crate::sessions::parse_date(session, locale), NaiveDate::from_ymd_opt(2025, 2, 3), "{code}");
            assert_eq!(format_timestamp("2024", locale), "2024");
            assert_eq!(format_timestamp("TBA", locale), "TBA");
        }
    }
}
