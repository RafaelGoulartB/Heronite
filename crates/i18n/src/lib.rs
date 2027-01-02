//! Interface language. The English text is the key: `tr!("Play")` is "Play"
//! in English and its entry in `locales/<lang>/*.json` in the other languages
//! (`pt-BR`, `es`, `de`, `fr`, `zh-CN`, `ru`, `tr`, `ja`, `pl`, `uk`, `it`; English again when there is none, so nothing
//! ever shows up empty).
//!
//! - `tr!("Play")` gives a `&'static str`;
//! - `tr!("{n} of {total} games", n = done, total)` fills named placeholders
//!   (`name` alone stands for `name = name`) and gives a `String`;
//! - `trn!(count, "{n} game", "{n} games")` picks the language-appropriate
//!   plural form, `{n}` being `count` (Polish and Ukrainian have four plural categories);
//! - `trc!("verb", "Play")` is a key with a context, for the rare English text
//!   that needs two translations (`"verb|Play"` in the JSON);
//! - `n_!("Slate")` marks a literal translated later with [`tr()`] (constant
//!   tables), so `tests/coverage.rs` still sees it.
//!
//! `tests/coverage.rs` scans the workspace: every key needs a translation,
//! every translation a key, and placeholders must match.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

include!(concat!(env!("OUT_DIR"), "/locales.rs"));

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    En,
    PtBr,
    Es,
    De,
    Fr,
    ZhCn,
    Ru,
    Tr,
    Ja,
    Pl,
    Uk,
    It,
}

impl Lang {
    pub const ALL: [Lang; 12] =
        [Lang::En, Lang::PtBr, Lang::Es, Lang::De, Lang::Fr, Lang::ZhCn, Lang::Ru, Lang::Tr, Lang::Ja, Lang::Pl, Lang::Uk, Lang::It];
    /// The languages with a `locales/` folder.
    pub const TRANSLATED: [Lang; 11] =
        [Lang::PtBr, Lang::Es, Lang::De, Lang::Fr, Lang::ZhCn, Lang::Ru, Lang::Tr, Lang::Ja, Lang::Pl, Lang::Uk, Lang::It];

    /// BCP 47 tag, also what the settings file stores.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::PtBr => "pt-BR",
            Lang::Es => "es",
            Lang::De => "de",
            Lang::Fr => "fr",
            Lang::ZhCn => "zh-CN",
            Lang::Ru => "ru",
            Lang::Tr => "tr",
            Lang::Ja => "ja",
            Lang::Pl => "pl",
            Lang::Uk => "uk",
            Lang::It => "it",
        }
    }

    /// The name in the language itself (a picker shows it untranslated).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::PtBr => "Português (Brasil)",
            Lang::Es => "Español",
            Lang::De => "Deutsch",
            Lang::Fr => "Français",
            Lang::ZhCn => "简体中文",
            Lang::Ru => "Русский",
            Lang::Tr => "Türkçe",
            Lang::Ja => "日本語",
            Lang::Pl => "Polski",
            Lang::Uk => "Українська",
            Lang::It => "Italiano",
        }
    }

    /// A language or locale code (`pt-BR`, `pt_BR.UTF-8`, `en_US`, `es_MX`,
    /// `de_AT`...); any Portuguese is Brazilian Portuguese, any Spanish the
    /// neutral `es`, any German `de`, any French `fr`, any Chinese `zh-CN`,
    /// any Russian `ru`, any Turkish `tr`, Japanese `ja`, Polish `pl`, Ukrainian `uk` or Italian `it`.
    pub fn parse(code: &str) -> Option<Lang> {
        let base = code.trim().split(['.', '@']).next().unwrap_or("");
        let lang = base.split(['_', '-']).next().unwrap_or("").to_ascii_lowercase();
        match lang.as_str() {
            "en" => Some(Lang::En),
            "pt" => Some(Lang::PtBr),
            "es" => Some(Lang::Es),
            "de" => Some(Lang::De),
            "fr" => Some(Lang::Fr),
            "zh" => Some(Lang::ZhCn),
            "ru" => Some(Lang::Ru),
            "tr" => Some(Lang::Tr),
            "ja" => Some(Lang::Ja),
            "pl" => Some(Lang::Pl),
            "uk" => Some(Lang::Uk),
            "it" => Some(Lang::It),
            _ => None,
        }
    }

    fn from_u8(v: u8) -> Lang {
        match v {
            1 => Lang::PtBr,
            2 => Lang::Es,
            3 => Lang::De,
            4 => Lang::Fr,
            5 => Lang::ZhCn,
            6 => Lang::Ru,
            7 => Lang::Tr,
            8 => Lang::Ja,
            9 => Lang::Pl,
            10 => Lang::Uk,
            11 => Lang::It,
            _ => Lang::En,
        }
    }

    /// Writes weekdays and months in lower case in the middle of a sentence
    /// (German capitalizes them, like English).
    pub fn lowercase_names(self) -> bool {
        // Chinese has no letter case: either answer is a no-op there.
        matches!(self, Lang::PtBr | Lang::Es | Lang::Fr | Lang::ZhCn | Lang::Ru | Lang::Ja | Lang::Pl | Lang::Uk | Lang::It)
    }

    /// Decimal separator (`1.5` / `1,5`).
    pub fn decimal_separator(self) -> char {
        match self {
            Lang::En | Lang::ZhCn | Lang::Ja => '.',
            Lang::PtBr | Lang::Es | Lang::De | Lang::Fr | Lang::Ru | Lang::Tr | Lang::Pl | Lang::Uk | Lang::It => ',',
        }
    }

    /// Uses a 24-hour clock.
    pub fn clock_24h(self) -> bool {
        self != Lang::En
    }
}

/// What the user picked: follow the system, or a fixed language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Preference {
    #[default]
    System,
    Fixed(Lang),
}

impl Preference {
    pub fn as_str(self) -> &'static str {
        match self {
            Preference::System => "system",
            Preference::Fixed(l) => l.code(),
        }
    }

    /// Lenient: anything unknown follows the system.
    pub fn parse(s: &str) -> Preference {
        match s {
            "system" | "" => Preference::System,
            other => Lang::parse(other).map(Preference::Fixed).unwrap_or_default(),
        }
    }

    pub fn resolve(self) -> Lang {
        match self {
            Preference::System => system_lang(),
            Preference::Fixed(l) => l,
        }
    }
}

/// How times of day are written: as the system writes them, or fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TimeFormat {
    #[default]
    Auto,
    H24,
    H12,
}

impl TimeFormat {
    pub const ALL: [TimeFormat; 3] = [TimeFormat::Auto, TimeFormat::H24, TimeFormat::H12];

    pub fn as_str(self) -> &'static str {
        match self {
            TimeFormat::Auto => "auto",
            TimeFormat::H24 => "24h",
            TimeFormat::H12 => "12h",
        }
    }

    /// Lenient: anything unknown is [`TimeFormat::Auto`].
    pub fn parse(s: &str) -> TimeFormat {
        match s {
            "24h" => TimeFormat::H24,
            "12h" => TimeFormat::H12,
            _ => TimeFormat::Auto,
        }
    }

    /// Whether it is a 24-hour clock; `system` is what the system uses
    /// (`None`: unknown, the interface language decides).
    pub fn is_24h(self, system: Option<bool>) -> bool {
        match self {
            TimeFormat::H24 => true,
            TimeFormat::H12 => false,
            TimeFormat::Auto => system.unwrap_or_else(|| current().clock_24h()),
        }
    }
}

/// 0: the interface language decides; 1: 24-hour; 2: 12-hour.
static CLOCK: AtomicU8 = AtomicU8::new(0);

/// Sets the clock of every time written from now on (the caller redraws);
/// `None` leaves it to the interface language.
pub fn set_clock_24h(h24: Option<bool>) {
    CLOCK.store(
        match h24 {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        },
        Ordering::Relaxed,
    );
}

/// Times of day use a 24-hour clock.
pub fn clock_24h() -> bool {
    match CLOCK.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => current().clock_24h(),
    }
}

/// The `strftime` pattern of a time of day: "21:04" or "9:04 PM".
pub fn time_pattern() -> &'static str {
    if clock_24h() {
        "%H:%M"
    } else {
        "%-I:%M %p"
    }
}

/// The language of the session (English when it is not one we have).
pub fn system_lang() -> Lang {
    lang_from_env(|k| std::env::var(k).ok())
}

/// gettext's order: `LANGUAGE` (a `:` list, the first language we have wins)
/// unless the locale is `C`, then `LC_ALL`, `LC_MESSAGES`, `LANG`.
pub fn lang_from_env(get: impl Fn(&str) -> Option<String>) -> Lang {
    let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(get);
    let c_locale = locale.as_deref().is_some_and(|l| matches!(l.split('.').next(), Some("C" | "POSIX")));
    if !c_locale {
        if let Some(list) = get("LANGUAGE") {
            if let Some(l) = list.split(':').find_map(Lang::parse) {
                return l;
            }
        }
    }
    locale.as_deref().and_then(Lang::parse).unwrap_or(Lang::En)
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Lang {
    Lang::from_u8(CURRENT.load(Ordering::Relaxed))
}

/// Switches the language of everything translated from now on (the caller
/// redraws).
pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

fn embedded_table(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "",
        Lang::PtBr => PT_BR_TABLE,
        Lang::Es => ES_TABLE,
        Lang::De => DE_TABLE,
        Lang::Fr => FR_TABLE,
        Lang::ZhCn => ZH_CN_TABLE,
        Lang::Ru => RU_TABLE,
        Lang::Tr => TR_TABLE,
        Lang::Ja => JA_TABLE,
        Lang::Pl => PL_TABLE,
        Lang::Uk => UK_TABLE,
        Lang::It => IT_TABLE,
    }
}

fn translations(lang: Lang) -> Option<&'static HashMap<&'static str, &'static str>> {
    static PT_BR_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static ES_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static DE_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static FR_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static ZH_CN_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static RU_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static TR_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static JA_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static PL_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static UK_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static IT_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let cell = match lang {
        Lang::En => return None,
        Lang::PtBr => &PT_BR_MAP,
        Lang::Es => &ES_MAP,
        Lang::De => &DE_MAP,
        Lang::Fr => &FR_MAP,
        Lang::ZhCn => &ZH_CN_MAP,
        Lang::Ru => &RU_MAP,
        Lang::Tr => &TR_MAP,
        Lang::Ja => &JA_MAP,
        Lang::Pl => &PL_MAP,
        Lang::Uk => &UK_MAP,
        Lang::It => &IT_MAP,
    };
    Some(cell.get_or_init(|| {
        let mut map = HashMap::new();
        for (key, val) in KEYS_TABLE.split('\0').zip(embedded_table(lang).split('\0')) {
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
        map
    }))
}

/// `english` in the current language. Prefer the `tr!` macro, which the
/// coverage test can see; this is for text that went through `n_!`.
pub fn tr(english: &str) -> &str {
    match translations(current()) {
        None => english,
        Some(map) => map.get(english).copied().unwrap_or(english),
    }
}

/// [`tr`] for a `context|text` key; English is `english`.
pub fn tr_ctx<'a>(key: &str, english: &'a str) -> &'a str {
    match translations(current()) {
        None => english,
        Some(map) => map.get(key).copied().unwrap_or(english),
    }
}

/// Replaces `{name}` with the matching argument (`{{` and `}}` are braces).
/// Unknown names stay as they are. No format specs: format the value first.
pub fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        if tail.starts_with('{') {
            if let Some(end) = tail.find('}') {
                let name = &tail[1..end];
                if let Some((_, v)) = args.iter().find(|(k, _)| *k == name) {
                    use std::fmt::Write;
                    let _ = write!(out, "{v}");
                    rest = &tail[end + 1..];
                    continue;
                }
            }
        }
        out.push_str(&tail[..1]);
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

/// A count for [`trn!`], with the singular rule for the interface language.
pub trait Count {
    fn is_one(&self) -> bool;

    fn is_french_singular(&self) -> bool {
        self.is_one()
    }
}

macro_rules! count_ints {
    ($($t:ty),*) => {$(
        impl Count for $t {
            fn is_one(&self) -> bool {
                *self == 1
            }
            fn is_french_singular(&self) -> bool {
                *self == 0 || *self == 1
            }
        }
    )*};
}
count_ints!(u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize);

impl Count for f32 {
    fn is_one(&self) -> bool {
        *self == 1.
    }
    fn is_french_singular(&self) -> bool {
        (0. ..2.).contains(self)
    }
}

impl Count for f64 {
    fn is_one(&self) -> bool {
        *self == 1.
    }
    fn is_french_singular(&self) -> bool {
        (0. ..2.).contains(self)
    }
}

impl<T: Count + ?Sized> Count for &T {
    fn is_one(&self) -> bool {
        (**self).is_one()
    }
    fn is_french_singular(&self) -> bool {
        (**self).is_french_singular()
    }
}

/// Singular or plural: French includes zero in the singular; the others only one.
pub fn plural<'a>(n: &dyn Count, one: &'a str, other: &'a str) -> &'a str {
    let singular = if current() == Lang::Fr { n.is_french_singular() } else { n.is_one() };
    if singular {
        one
    } else {
        other
    }
}

// Polish cardinal plural categories: one, few, many, other.
// Classify the displayed number, including its decimal precision.
fn polish_plural_index(displayed: &str) -> usize {
    let digits = displayed.strip_prefix('-').or_else(|| displayed.strip_prefix('+')).unwrap_or(displayed);

    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return 3;
    }

    let digits = digits.trim_start_matches('0');

    if digits == "1" {
        return 0;
    }

    let mut reversed = digits.bytes().rev();
    let last = reversed.next().unwrap_or(b'0') - b'0';
    let tens = reversed.next().unwrap_or(b'0') - b'0';

    if (2..=4).contains(&last) && tens != 1 {
        1
    } else {
        2
    }
}

type PluralCatalog = HashMap<String, HashMap<String, [String; 4]>>;

static POLISH_PLURALS: std::sync::OnceLock<PluralCatalog> = std::sync::OnceLock::new();

fn polish_plural_catalog() -> &'static PluralCatalog {
    POLISH_PLURALS.get_or_init(|| serde_json::from_str(PL_PLURALS_JSON).expect("valid embedded Polish plural catalog"))
}

static UKRAINIAN_PLURALS: std::sync::OnceLock<PluralCatalog> = std::sync::OnceLock::new();

fn ukrainian_plural_catalog() -> &'static PluralCatalog {
    UKRAINIAN_PLURALS.get_or_init(|| serde_json::from_str(UK_PLURALS_JSON).expect("valid embedded Ukrainian plural catalog"))
}

/// Ukrainian cardinal categories: one, few, many, other.
/// Decimal values use the fourth form; integer rules inspect only the last two digits.
fn ukrainian_plural_index(displayed: &str) -> usize {
    let digits = displayed.strip_prefix('-').or_else(|| displayed.strip_prefix('+')).unwrap_or(displayed);

    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return 3;
    }

    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return 2;
    }

    let mut reversed = digits.bytes().rev();
    let last = reversed.next().unwrap_or(b'0') - b'0';
    let tens = reversed.next().unwrap_or(b'0') - b'0';
    let last_two = tens * 10 + last;

    if last == 1 && last_two != 11 {
        0
    } else if (2..=4).contains(&last) && !(12..=14).contains(&last_two) {
        1
    } else {
        2
    }
}

#[doc(hidden)]
pub fn plural_key<T: Count + std::fmt::Display>(n: &T, one: &'static str, other: &'static str) -> &'static str {
    if current() == Lang::Uk {
        if let Some(forms) = ukrainian_plural_catalog().get(one).and_then(|pairs| pairs.get(other)) {
            return &forms[ukrainian_plural_index(&n.to_string())];
        }
    }
    if current() == Lang::Pl {
        if let Some(forms) = polish_plural_catalog().get(one).and_then(|pairs| pairs.get(other)) {
            return &forms[polish_plural_index(&n.to_string())];
        }
    }

    plural(n, tr(one), tr(other))
}

#[cfg(test)]
mod ukrainian_plural_tests {
    use super::*;

    #[test]
    fn ukrainian_integer_categories() {
        for (number, expected) in [
            ("0", 2),
            ("1", 0),
            ("2", 1),
            ("3", 1),
            ("4", 1),
            ("5", 2),
            ("10", 2),
            ("11", 2),
            ("12", 2),
            ("13", 2),
            ("14", 2),
            ("15", 2),
            ("20", 2),
            ("21", 0),
            ("22", 1),
            ("23", 1),
            ("24", 1),
            ("25", 2),
            ("101", 0),
            ("102", 1),
            ("111", 2),
            ("112", 2),
            ("121", 0),
            ("122", 1),
            ("-1", 0),
            ("-22", 1),
            ("-12", 2),
            ("340282366920938463463374607431768211455", 2),
        ] {
            assert_eq!(ukrainian_plural_index(number), expected, "{number}");
        }
    }

    #[test]
    fn ukrainian_decimal_categories() {
        for number in ["0.5", "1.5", "2.0", "2.5", "1,5", "NaN", "inf"] {
            assert_eq!(ukrainian_plural_index(number), 3, "{number}");
        }
    }

    #[test]
    fn ukrainian_catalog_parses() {
        // The coverage module checks all entries against every trn! pair.
        assert!(!ukrainian_plural_catalog().is_empty());
    }
}

#[cfg(test)]
mod polish_plural_tests {
    use super::*;

    #[test]
    fn polish_integer_categories() {
        for (number, expected) in [
            ("0", 2),
            ("1", 0),
            ("2", 1),
            ("3", 1),
            ("4", 1),
            ("5", 2),
            ("11", 2),
            ("12", 2),
            ("13", 2),
            ("14", 2),
            ("21", 2),
            ("22", 1),
            ("23", 1),
            ("24", 1),
            ("25", 2),
            ("101", 2),
            ("102", 1),
            ("112", 2),
            ("122", 1),
            ("-1", 0),
            ("-22", 1),
            ("-12", 2),
            ("340282366920938463463374607431768211455", 2),
        ] {
            assert_eq!(polish_plural_index(number), expected, "{number}");
        }
    }

    #[test]
    fn polish_decimal_categories() {
        for number in ["0.5", "1.0", "1.5", "2.0", "2.5", "1,0", "2,5", "NaN", "inf"] {
            assert_eq!(polish_plural_index(number), 3, "{number}");
        }
    }

    #[test]
    fn polish_catalog_parses() {
        // `tests/coverage.rs` checks it against the `trn!` pairs of the code.
        assert!(!polish_plural_catalog().is_empty());
    }
}

/// `v` with `digits` decimals and the language's decimal separator
/// (`1.5` / `1,5`).
pub fn decimal(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    match current().decimal_separator() {
        '.' => s,
        sep => s.replace('.', &sep.to_string()),
    }
}

/// An integer with thousands separators (`12,345` / `12.345` / `12 345`).
pub fn grouped(v: i64) -> String {
    grouped_text(&v.to_string(), current())
}

/// Localise the number as JSON represents it. In particular, do not round a
/// wide integer through a float or pick a fixed precision for a fraction.
pub fn grouped_number(v: &serde_json::Number) -> String {
    grouped_text(&v.to_string(), current())
}

fn grouped_text(text: &str, lang: Lang) -> String {
    let sep = match lang {
        Lang::En | Lang::ZhCn | Lang::Ja => ',',
        Lang::PtBr | Lang::Es | Lang::De | Lang::Tr | Lang::It => '.',
        Lang::Fr | Lang::Ru | Lang::Pl | Lang::Uk => '\u{202f}',
    };
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (digits, rest) = unsigned.split_at(unsigned.find(['.', 'e', 'E']).unwrap_or(unsigned.len()));
    let mut out = String::with_capacity(text.len() + digits.len() / 3 * sep.len_utf8());
    if text.starts_with('-') {
        out.push('-');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    if let Some(fraction) = rest.strip_prefix('.') {
        out.push(lang.decimal_separator());
        out.push_str(fraction);
    } else {
        out.push_str(rest);
    }
    out
}

/// Full month name, `month` 1-12 (clamped).
pub fn month_name(month: u32) -> &'static str {
    match month.clamp(1, 12) {
        1 => tr!("January"),
        2 => tr!("February"),
        3 => tr!("March"),
        4 => tr!("April"),
        5 => tr!("May"),
        6 => tr!("June"),
        7 => tr!("July"),
        8 => tr!("August"),
        9 => tr!("September"),
        10 => tr!("October"),
        11 => tr!("November"),
        _ => tr!("December"),
    }
}

/// Month name used within a calendar date.
pub fn date_month_name(month: u32) -> &'static str {
    const UK: [&str; 12] =
        ["січня", "лютого", "березня", "квітня", "травня", "червня", "липня", "серпня", "вересня", "жовтня", "листопада", "грудня"];
    const PL: [&str; 12] = [
        "stycznia",
        "lutego",
        "marca",
        "kwietnia",
        "maja",
        "czerwca",
        "lipca",
        "sierpnia",
        "września",
        "października",
        "listopada",
        "grudnia",
    ];
    let index = (month.clamp(1, 12) - 1) as usize;
    match current() {
        Lang::Uk => UK[index],
        Lang::Pl => PL[index],
        _ => month_name(month),
    }
}

/// Three-letter month, `month` 1-12 (clamped).
pub fn month_short(month: u32) -> &'static str {
    match month.clamp(1, 12) {
        1 => trc!("month", "Jan"),
        2 => trc!("month", "Feb"),
        3 => trc!("month", "Mar"),
        4 => trc!("month", "Apr"),
        5 => trc!("month", "May"),
        6 => trc!("month", "Jun"),
        7 => trc!("month", "Jul"),
        8 => trc!("month", "Aug"),
        9 => trc!("month", "Sep"),
        10 => trc!("month", "Oct"),
        11 => trc!("month", "Nov"),
        _ => trc!("month", "Dec"),
    }
}

/// Weekday name, 0 = Monday (wraps).
pub fn weekday_name(day: u32) -> &'static str {
    match day % 7 {
        0 => tr!("Monday"),
        1 => tr!("Tuesday"),
        2 => tr!("Wednesday"),
        3 => tr!("Thursday"),
        4 => tr!("Friday"),
        5 => tr!("Saturday"),
        _ => tr!("Sunday"),
    }
}

/// Three-letter weekday, 0 = Monday (wraps).
pub fn weekday_short(day: u32) -> &'static str {
    match day % 7 {
        0 => trc!("weekday", "Mon"),
        1 => trc!("weekday", "Tue"),
        2 => trc!("weekday", "Wed"),
        3 => trc!("weekday", "Thu"),
        4 => trc!("weekday", "Fri"),
        5 => trc!("weekday", "Sat"),
        _ => trc!("weekday", "Sun"),
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! __arg {
    ($k:ident) => {
        $k
    };
    ($k:ident, $v:expr) => {
        $v
    };
}

#[macro_export]
macro_rules! tr {
    ($s:literal) => {
        $crate::tr($s)
    };
    ($s:literal, $($k:ident $(= $v:expr)?),+ $(,)?) => {
        $crate::fill($crate::tr($s), &[$((stringify!($k), &$crate::__arg!($k $(, $v)?) as &dyn ::std::fmt::Display)),+])
    };
}

#[macro_export]
macro_rules! trn {
    ($n:expr, $one:literal, $other:literal $(, $k:ident $(= $v:expr)?)* $(,)?) => {{
        let n = $n;
        $crate::fill(
            $crate::plural_key(&n, $one, $other),
            &[("n", &n as &dyn ::std::fmt::Display) $(, (stringify!($k), &$crate::__arg!($k $(, $v)?) as &dyn ::std::fmt::Display))*],
        )
    }};
}

#[macro_export]
macro_rules! trc {
    ($ctx:literal, $s:literal) => {
        $crate::tr_ctx(concat!($ctx, "|", $s), $s)
    };
    ($ctx:literal, $s:literal, $($k:ident $(= $v:expr)?),+ $(,)?) => {
        $crate::fill($crate::tr_ctx(concat!($ctx, "|", $s), $s), &[$((stringify!($k), &$crate::__arg!($k $(, $v)?) as &dyn ::std::fmt::Display)),+])
    };
}

#[macro_export]
macro_rules! n_ {
    ($s:literal) => {
        $s
    };
}

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_i18n;
#[cfg(test)]
#[path = "../tests/coverage.rs"]
mod coverage;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codes_and_locales() {
        assert_eq!(Lang::parse("pt_BR.UTF-8"), Some(Lang::PtBr));
        assert_eq!(Lang::parse("pt-PT"), Some(Lang::PtBr));
        assert_eq!(Lang::parse("PT"), Some(Lang::PtBr));
        assert_eq!(Lang::parse("en_US.UTF-8@euro"), Some(Lang::En));
        assert_eq!(Lang::parse("es_MX.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::parse("es-ES"), Some(Lang::Es));
        assert_eq!(Lang::parse("de_AT.UTF-8"), Some(Lang::De));
        assert_eq!(Lang::parse("de-CH"), Some(Lang::De));
        assert_eq!(Lang::parse("fr_FR.UTF-8"), Some(Lang::Fr));
        assert_eq!(Lang::parse("fr-CA"), Some(Lang::Fr));
        assert_eq!(Lang::parse("FR_ci"), Some(Lang::Fr));
        assert_eq!(Lang::parse("tr_TR.UTF-8"), Some(Lang::Tr));
        assert_eq!(Lang::Tr.native_name(), "Türkçe");
        assert_eq!(Lang::parse("ja_JP"), Some(Lang::Ja));
        assert_eq!(Lang::parse("ja-JP"), Some(Lang::Ja));
        assert_eq!(Lang::Ja.native_name(), "日本語");
        assert_eq!(Lang::parse("uk_UA.UTF-8"), Some(Lang::Uk));
        assert_eq!(Lang::parse("uk-UA"), Some(Lang::Uk));
        assert_eq!(Lang::Uk.native_name(), "Українська");
        assert!(Lang::Uk.lowercase_names());
        assert!(Lang::Uk.clock_24h());
        assert_eq!(Lang::parse("it_IT.UTF-8"), Some(Lang::It));
        assert_eq!(Lang::parse("it-CH"), Some(Lang::It));
        assert_eq!(Lang::parse("C"), None);
        assert_eq!(Preference::parse("pt-BR"), Preference::Fixed(Lang::PtBr));
        assert_eq!(Preference::parse("fr"), Preference::Fixed(Lang::Fr));
        assert_eq!(Preference::parse("de"), Preference::Fixed(Lang::De));
        assert_eq!(Preference::parse("es"), Preference::Fixed(Lang::Es));
        assert_eq!(Preference::parse("uk"), Preference::Fixed(Lang::Uk));
        for p in [Preference::System].into_iter().chain(Lang::ALL.map(Preference::Fixed)) {
            assert_eq!(Preference::parse(p.as_str()), p);
        }
    }

    #[test]
    fn system_language_follows_gettext_order() {
        let env =
            |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert_eq!(lang_from_env(env(&[])), Lang::En);
        assert_eq!(lang_from_env(env(&[("LANG", "pt_BR.UTF-8")])), Lang::PtBr);
        assert_eq!(lang_from_env(env(&[("LANG", "pt_BR.UTF-8"), ("LC_MESSAGES", "en_US.UTF-8")])), Lang::En);
        assert_eq!(lang_from_env(env(&[("LANG", "en_US.UTF-8"), ("LC_ALL", "pt_BR.UTF-8")])), Lang::PtBr);
        assert_eq!(lang_from_env(env(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "ja:pt_BR:en")])), Lang::Ja);
        assert_eq!(lang_from_env(env(&[("LANG", "C.UTF-8"), ("LANGUAGE", "pt_BR")])), Lang::En);
        assert_eq!(lang_from_env(env(&[("LANG", "fr_FR.UTF-8")])), Lang::Fr);
        assert_eq!(lang_from_env(env(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "fr:es:en")])), Lang::Fr);
        assert_eq!(lang_from_env(env(&[("LANG", "fr_CI.UTF-8")])), Lang::Fr);
        assert_eq!(lang_from_env(env(&[("LANG", "C.UTF-8"), ("LANGUAGE", "fr")])), Lang::En);
        assert_eq!(lang_from_env(env(&[("LANG", "de_DE.UTF-8")])), Lang::De);
        assert_eq!(lang_from_env(env(&[("LANG", "es_AR.UTF-8")])), Lang::Es);
        assert_eq!(lang_from_env(env(&[("LANG", "tr_TR.UTF-8")])), Lang::Tr);
        assert_eq!(lang_from_env(env(&[("LANG", "ja_JP.UTF-8")])), Lang::Ja);
        assert_eq!(lang_from_env(env(&[("LANG", "uk_UA.UTF-8")])), Lang::Uk);
        assert_eq!(lang_from_env(env(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "ja:es:en")])), Lang::Ja);
        assert_eq!(lang_from_env(env(&[("LANG", ""), ("LC_ALL", "")])), Lang::En);
    }

    #[test]
    fn grouped_numbers_keep_the_sign_fraction_and_exponent() {
        assert_eq!(grouped_text("0", Lang::ZhCn), "0");
        assert_eq!(grouped_text("-0.0", Lang::De), "-0,0");
        assert_eq!(grouped_text("12345.670089", Lang::De), "12.345,670089");
        assert_eq!(grouped_text("-12345.670089", Lang::Fr), "-12\u{202f}345,670089");
        assert_eq!(grouped_text("-12345.670089", Lang::Uk), "-12\u{202f}345,670089");
        assert_eq!(grouped_text("1.2345678901234567e+120", Lang::Pl), "1,2345678901234567e+120");
        assert_eq!(grouped_text("1e-308", Lang::En), "1e-308");
        assert_eq!(grouped_text(&i64::MIN.to_string(), Lang::En), "-9,223,372,036,854,775,808");
        assert_eq!(grouped_text(&u64::MAX.to_string(), Lang::En), "18,446,744,073,709,551,615");
    }

    /// The language is the program's: one test at a time changes it.
    static LANGUAGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn action_type_label_and_typing_hint_have_distinct_polish_meanings() {
        let _one = LANGUAGE.lock();
        set(Lang::Pl);
        assert_eq!(trc!("console action", "Type"), "Typ");
        assert_eq!(tr!("Type"), "Wpisz");

        set(Lang::En);
        assert_eq!(trc!("console action", "Type"), "Type");
        assert_eq!(tr!("Type"), "Type");
    }

    #[test]
    fn ukrainian_calendar_dates_put_the_day_before_the_genitive_month() {
        let _one = LANGUAGE.lock();
        set(Lang::Uk);
        assert_eq!(date_month_name(1), "січня");
        assert_eq!(date_month_name(12), "грудня");
        let weekday = weekday_name(6);
        let month = date_month_name(7);
        assert_eq!(tr!("{weekday}, {month} {d}", weekday, month, d = 5), "неділя, 5 липня");
        assert_eq!(tr!("{month} {day}, {year}, {time}", month, day = 5, year = 2026, time = "15:30"), "5 липня 2026, 15:30");
        set(Lang::En);
    }

    #[test]
    fn ukrainian_labels_keep_context_out_of_the_display_text() {
        let table = translations(Lang::Uk).unwrap();
        for (&key, &value) in table {
            if key.contains('|') {
                assert!(!value.contains('|'), "{key}: {value}");
            }
            if key.starts_with(' ') {
                assert!(value.starts_with(' '), "{key}: {value}");
            }
        }
        assert_eq!(table["console action|Type"], "Тип");
        assert_eq!(table["Type"], "Ввести");
    }

    #[test]
    fn ukrainian_game_counts_use_the_catalog() {
        let _one = LANGUAGE.lock();
        set(Lang::Uk);
        for (count, expected) in [(11, "11 ігор"), (21, "21 гра"), (22, "22 гри"), (25, "25 ігор")] {
            assert_eq!(trn!(count, "{n} game", "{n} games"), expected);
        }
        // Unlike English, the singular form is also used for 21, 31, etc.
        assert_eq!(trn!(21, "every day", "every {n} days"), "раз на 21 день");
        set(Lang::En);
    }

    #[test]
    fn polish_metadata_review_uses_all_four_plural_categories() {
        let _one = LANGUAGE.lock();
        set(Lang::Pl);
        for (count, expected) in [
            (1.0, "Sprawdź wynik uzupełniania metadanych dla 1 gry"),
            (2.0, "Sprawdź wyniki uzupełniania metadanych dla 2 gier"),
            (5.0, "Sprawdź wyniki uzupełniania metadanych dla 5 gier"),
            (12.0, "Sprawdź wyniki uzupełniania metadanych dla 12 gier"),
            (22.0, "Sprawdź wyniki uzupełniania metadanych dla 22 gier"),
            (1.5, "Sprawdź wyniki uzupełniania metadanych. Liczba gier: 1.5"),
        ] {
            assert_eq!(trn!(count, "Check the metadata result for {n} game", "Check the metadata results for {n} games"), expected);
        }
        set(Lang::En);
    }

    #[test]
    fn macros_fall_back_to_english() {
        let _one = LANGUAGE.lock();
        set(Lang::En);
        let total = 3;
        assert_eq!(tr!("Some text no file has"), "Some text no file has");
        assert_eq!(tr!("{n} of {total}", n = 2, total), "2 of 3");
        assert_eq!(trn!(0usize, "{n} game", "{n} games"), "0 games");
        assert_eq!(trn!(1usize, "{n} game", "{n} games"), "1 game");
        assert_eq!(trn!(&4u32, "{n} game", "{n} games in {where}", where = "x"), "4 games in x");
        assert_eq!(trc!("ctx", "Plain"), "Plain");
        assert_eq!(decimal(1.25, 1), "1.2");
        assert_eq!(grouped(-1234567), "-1,234,567");
        set(Lang::PtBr);
        assert_eq!(tr!("Some text no file has"), "Some text no file has");
        assert_eq!(decimal(1.5, 1), "1,5");
        assert_eq!(grouped(12345), "12.345");
        assert_eq!(grouped(999), "999");
        assert_eq!(current(), Lang::PtBr);
        set(Lang::Es);
        assert_eq!(current(), Lang::Es);
        assert_eq!(decimal(2.5, 1), "2,5");
        assert_eq!(grouped(12345), "12.345");
        set(Lang::De);
        assert_eq!(current(), Lang::De);
        assert_eq!(decimal(2.5, 1), "2,5");
        assert_eq!(grouped(12345), "12.345");
        set(Lang::Fr);
        assert_eq!(current(), Lang::Fr);
        assert_eq!(tr!("Play"), "Jouer");
        assert_eq!(tr!("Some text no file has"), "Some text no file has");
        assert_eq!(decimal(2.5, 1), "2,5");
        assert_eq!(grouped(-1234567), "-1\u{202f}234\u{202f}567");
        assert_eq!(grouped(999), "999");
        assert_eq!(month_name(1), "janvier");
        assert_eq!(weekday_name(0), "lundi");
        assert!(Lang::Fr.lowercase_names());
        assert!(Lang::Fr.clock_24h());
        assert_eq!(Lang::Fr.native_name(), "Français");
        assert_eq!(trn!(0usize, "{n} game", "{n} games"), "0 jeu");
        assert_eq!(trn!(1usize, "{n} game", "{n} games"), "1 jeu");
        assert_eq!(trn!(&2usize, "{n} game", "{n} games"), "2 jeux");
        assert_eq!(plural(&0.5, "one", "other"), "one");
        assert_eq!(plural(&1.5f32, "one", "other"), "one");
        assert_eq!(plural(&-1, "one", "other"), "other");
        set(Lang::Tr);
        assert_eq!(tr!("Play"), "Oyna");
        assert_eq!(trn!(2usize, "{n} game", "{n} games"), "2 oyun");
        assert_eq!(decimal(1.5, 1), "1,5");
        assert_eq!(grouped(12345), "12.345");
        assert!(Lang::Tr.clock_24h());
        set(Lang::Ja);
        assert_eq!(current(), Lang::Ja);
        assert_eq!(decimal(1.5, 1), "1.5");
        assert_eq!(grouped(12345), "12,345");
        assert!(Lang::Ja.clock_24h());
        set(Lang::En);
    }

    #[test]
    fn time_format_round_trip_and_choice() {
        for f in TimeFormat::ALL {
            assert_eq!(TimeFormat::parse(f.as_str()), f);
        }
        assert_eq!(TimeFormat::parse("off"), TimeFormat::Auto);
        assert!(TimeFormat::H24.is_24h(Some(false)));
        assert!(!TimeFormat::H12.is_24h(Some(true)));
        assert!(TimeFormat::Auto.is_24h(Some(true)));
        assert!(!TimeFormat::Auto.is_24h(Some(false)));
        set_clock_24h(Some(false));
        assert_eq!(time_pattern(), "%-I:%M %p");
        set_clock_24h(Some(true));
        assert_eq!(time_pattern(), "%H:%M");
        set_clock_24h(None);
    }

    #[test]
    fn compressed_catalogs_match_source_json() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for lang in Lang::TRANSLATED {
            let mut expected = HashMap::new();
            let dir = root.join("locales").join(lang.code());
            let mut files: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .collect();
            files.sort();
            for f in files {
                let text = std::fs::read_to_string(&f).unwrap();
                let parsed: HashMap<String, String> = serde_json::from_str(&text).unwrap();
                expected.extend(parsed.into_iter().filter(|(_, v)| !v.is_empty()));
            }
            let actual: HashMap<String, String> =
                translations(lang).expect("translated language has map").iter().map(|(&k, &v)| (k.to_owned(), v.to_owned())).collect();
            assert_eq!(actual, expected, "mismatch for {}", lang.code());
        }
        for (code, catalog) in [("pl", polish_plural_catalog()), ("uk", ukrainian_plural_catalog())] {
            let raw = std::fs::read_to_string(root.join(format!("plurals/{code}.json"))).unwrap();
            let expected: PluralCatalog = serde_json::from_str(&raw).unwrap();
            assert_eq!(catalog, &expected, "{code}");
        }
    }
}
