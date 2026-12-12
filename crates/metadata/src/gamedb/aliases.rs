//! Secondary, native-ID-only title variants. They help find a catalogue row
//! but never constitute a sure match to a related or branded game by title.

use std::collections::{BTreeSet, HashSet};

use super::{bucket_of, numeral_key, roman_number, search_score, title_buckets, title_keys, ROMAN};
use crate::util::{normalize_title, re};

// Only these observed/explicitly known leading brand qualifiers may be
// omitted. Preserve other names (e.g. LEGO), subtitles and sequel numbers.
fn without_brand(key: &str) -> Option<&str> {
    ["disney pixar s ", "disney pixar ", "disney s ", "disney ", "nickelodeon s ", "nickelodeon "]
        .into_iter()
        .find_map(|prefix| key.strip_prefix(prefix).filter(|base| !base.is_empty()))
}

fn plain(title: &str) -> String {
    // Marks between letters may be a typographic flourish, while the shared
    // title key makes them word separators. Keep this only as an alias.
    title.replace(['™', '®', '℠'], "").replace('&', " and ")
}

fn folded(title: &str) -> String {
    // Join dotted runs of 3–8 ASCII initials, not whitespace-separated
    // initials or punctuation inside ordinary words. F.E.A.R. → FEAR.
    re!(r"\b(?:[A-Za-z]\.[ \t]*){2,}[A-Za-z]\b\.?")
        .replace_all(&plain(title), |cap: &regex::Captures<'_>| {
            let dotted = &cap[0];
            let letters: String = dotted.chars().filter(char::is_ascii_alphabetic).collect();
            if letters.len() <= 8 {
                letters
            } else {
                dotted.to_owned()
            }
        })
        .into_owned()
}

/// Explicit release-year disambiguators occur in the store catalogue, but
/// the same title in GameDB may not include them. Don't remove bare years
/// from titles (F1 2020), or any other trailing number.
fn without_year(title: &str) -> Option<&str> {
    let title = title.trim_end();
    let suffix = re!(r"[ \t]*(?:\((?:19|20)[0-9]{2}\)|\[(?:19|20)[0-9]{2}\])$").find(title)?;
    let base = title[..suffix.start()].trim_end();
    (!base.is_empty()).then_some(base)
}

fn ordinal(token: &str) -> Option<usize> {
    let token = token.to_ascii_lowercase();
    let n = roman_number(&token).or_else(|| token.parse::<usize>().ok().filter(|n| n.to_string() == token))?;
    (1..=ROMAN.len()).contains(&n).then_some(n)
}

/// Some canonical sequel names omit the ordinal immediately before an
/// explicit subtitle delimiter (sometimes it is wrapped in parentheses).
/// Keep both the title and the full subtitle.
fn without_subtitle_ordinal(title: &str) -> Option<String> {
    let cap = re!(r"(?i)(\b([ivx]+|[0-9]+)\b|\(([ivx]+|[0-9]+)\))([ \t]*:|[ \t]+[-–—][ \t]+)").captures(title)?;
    let wrapped = cap.get(1)?;
    ordinal(cap.get(2).or_else(|| cap.get(3))?.as_str())?;
    let before = title[..wrapped.start()].trim_end();
    if before.is_empty() || before.ends_with(['-', '–', '—']) || title[cap.get(0)?.end()..].trim().is_empty() {
        return None;
    }
    Some(format!("{}{}", &title[..wrapped.start()], &title[wrapped.end()..]))
}

/// Some first instalments are sold with an explicit original-classic
/// marketing label. Drop only that known qualifier and the first ordinal,
/// never a substantive sequel number or an arbitrary subtitle.
fn without_original_label(title: &str) -> Option<&str> {
    let cap = re!(r"(?i)\b(i|1)\b(?:[ \t]*:[ \t]*|[ \t]+[-–—][ \t]+)").captures(title)?;
    let marker = cap.get(0)?;
    let rest = normalize_title(&title[marker.end()..]);
    if !matches!(rest.as_str(), "the original classic" | "original classic") {
        return None;
    }
    let base = title[..marker.start()].trim_end();
    (!normalize_title(base).is_empty()).then_some(base)
}

fn without_terminal_first(title: &str) -> Option<&str> {
    let title = title.trim_end();
    let suffix = re!(r"(?i)[ \t]+(?:i|1|\((?:i|1)\))$").find(title)?;
    let base = title[..suffix.start()].trim_end();
    (!normalize_title(base).is_empty() && !base.ends_with(['-', '–', '—'])).then_some(base)
}

/// A short, explicitly delimited collection range can be written as all
/// its consecutive installments (I-III = I, II, III). Keep every ordinal,
/// the surrounding title, and the original key too; do not expand years,
/// broad ranges or arbitrary tokens. These are native-ID retrieval only.
fn expanded_range(title: &str) -> Option<String> {
    let cap = re!(r"(?i)\b([ivx]+|[0-9]+)[ \t]*[-–—][ \t]*([ivx]+|[0-9]+)\b").captures(title)?;
    let start = ordinal(cap.get(1)?.as_str())?;
    let end = ordinal(cap.get(2)?.as_str())?;
    // Two endpoints alone already have the correct membership.
    if !(2..=3).contains(&end.checked_sub(start)?) {
        return None;
    }
    let range = cap.get(0)?;
    let members = (start..=end).map(|n| n.to_string()).collect::<Vec<_>>().join(" ");
    Some(format!("{}{members}{}", &title[..range.start()], &title[range.end()..]))
}

fn add_title_keys(keys: &mut HashSet<String>, title: &str) {
    keys.extend(title_keys(title));
    keys.extend(title_keys(&folded(title)));
}

pub(super) fn native_keys(title: &str) -> HashSet<String> {
    let mut keys = HashSet::new();
    let base = without_year(title);
    let trailing_the = re!(r"(?i),[ \t]*the[ \t]*$");
    for title in std::iter::once(title).chain(base) {
        add_title_keys(&mut keys, title);
        if let Some(variant) = without_subtitle_ordinal(title) {
            add_title_keys(&mut keys, &variant);
        }
        if let Some(variant) = without_original_label(title) {
            add_title_keys(&mut keys, variant);
        }
        if let Some(variant) = expanded_range(title) {
            add_title_keys(&mut keys, &variant);
        }
        // First instalments can omit their terminal I/1 even without a
        // release-year qualifier. This alternate key never establishes an
        // automatic title-only match.
        if let Some(first) = without_terminal_first(title) {
            add_title_keys(&mut keys, first);
        }
        // Explicit trailing article, as names are sometimes catalogued.
        if let Some(article) = trailing_the.find(title) {
            add_title_keys(&mut keys, title[..article.start()].trim_end());
        }
        // A single franchise/subtitle colon can be reversed in catalogues
        // (Total War: Medieval II / Medieval II: Total War). Retain both
        // components; title_keys removes only known trailing edition words.
        if let Some((a, b)) = title.split_once(':').filter(|(_, b)| !b.contains(':')) {
            let first = normalize_title(a);
            if !first.is_empty() {
                for second in title_keys(b) {
                    add_title_keys(&mut keys, &format!("{second} {first}"));
                }
            }
        }
    }
    let unbranded: Vec<_> = keys.iter().filter_map(|key| without_brand(key).map(str::to_owned)).collect();
    keys.extend(unbranded);
    let articles: Vec<_> =
        keys.iter().filter_map(|key| key.strip_prefix("the ").filter(|base| !base.is_empty()).map(str::to_owned)).collect();
    keys.extend(articles);
    keys
}

/// Bucket variants for explicit search or a native ID recovery. A plain
/// first word can correspond to dotted initials in its one-letter bucket;
/// an unbranded title can correspond to one of the whitelisted brands.
/// The caller bounds the union when also considering a cached store title.
pub(super) fn native_buckets(title: &str) -> BTreeSet<String> {
    let normalized = normalize_title(&folded(title));
    let mut buckets = title_buckets(title);
    for key in native_keys(title) {
        buckets.extend(title_buckets(&key));
        if let Some(word) =
            key.split_whitespace().next().filter(|word| (3..=8).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            buckets.insert(bucket_of(&word[..1]));
        }
    }
    if without_brand(&normalized).is_none() {
        buckets.extend(["di".into(), "ni".into()]);
    }
    if !normalized.starts_with("the ") {
        buckets.insert("th".into());
    }
    buckets
}

fn relation_key(title: &str) -> String {
    numeral_key(&normalize_title(&plain(without_year(title).unwrap_or(title))), true).into_owned()
}

fn relation_forms(title: &str) -> Vec<String> {
    let mut forms = vec![relation_key(title)];
    if let Some(range) = expanded_range(title) {
        forms.push(relation_key(&range));
    }
    forms
}

fn prefix_related(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if short.chars().filter(|c| !c.is_whitespace()).count() < 4 {
        return false;
    }
    let Some(extra) = long.strip_prefix(short).and_then(|s| s.strip_prefix(' ')) else { return false };
    // All recognized Roman tokens have already become their Arabic spelling.
    // Do not consider a shorter title when only a sequel number was omitted.
    extra.split_whitespace().next().is_some_and(|word| !word.bytes().all(|b| b.is_ascii_digit()))
}

/// The shorter title must be the entire prefix before an actual subtitle
/// delimiter, not merely an overlapping sequence of words.
fn explicit_extension(short: &str, long: &str) -> bool {
    let keys = relation_forms(short);
    re!(r":|[ \t]+[-–—][ \t]+").find_iter(long).any(|delimiter| {
        !normalize_title(&long[delimiter.end()..]).is_empty()
            && relation_forms(&long[..delimiter.start()]).iter().any(|prefix| keys.contains(prefix))
    })
}

struct Episode<'a> {
    stem: String,
    number: usize,
    subtitle: &'a str,
}

fn episode(title: &str) -> Option<Episode<'_>> {
    let title = without_year(title).unwrap_or(title);
    let cap = re!(r"(?i)\b(?:episode|ep\.?)[ \t]+([ivx]+|[0-9]+)\b(?:[ \t]*:[ \t]*|[ \t]+[-–—][ \t]+)(.+)$").captures(title)?;
    let stem = relation_key(&title[..cap.get(0)?.start()]);
    let number = ordinal(cap.get(1)?.as_str())?;
    let subtitle = cap.get(2)?.as_str().trim();
    (stem.chars().filter(|c| !c.is_whitespace()).count() >= 4 && !normalize_title(subtitle).is_empty()).then_some(Episode {
        stem,
        number,
        subtitle,
    })
}

/// Abbreviated and expanded episodic titles can carry the same full
/// episode number/subtitle after a longer franchise label. Keep a common
/// whole-word franchise prefix, the number and the complete subtitle; an
/// explicitly delimited subtitle extension is also possible. This handles
/// numeric-start subtitles such as "Episode 5: 8-Bit is Enough" without
/// dropping any sequel or episode number elsewhere.
fn episode_related(a: &str, b: &str) -> bool {
    let (Some(a), Some(b)) = (episode(a), episode(b)) else { return false };
    let stem_prefix = |short: &str, long: &str| long.strip_prefix(short).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '));
    a.number == b.number
        && (stem_prefix(&a.stem, &b.stem) || stem_prefix(&b.stem, &a.stem))
        && (relation_key(a.subtitle) == relation_key(b.subtitle)
            || explicit_extension(a.subtitle, b.subtitle)
            || explicit_extension(b.subtitle, a.subtitle))
}

/// A truncated store title or expanded edition name, in either direction.
/// Use the literal normalized title (not acronym collapse) for the prefix
/// scan, retaining all ordinals except equivalent short range spellings.
/// Explicit episode structure supplies one narrow alternative. The caller
/// restricts retrieval to the same raw title bucket and verifies native ID;
/// none of these related names become an automatic title-only match.
pub(super) fn related(a: &str, b: &str) -> bool {
    let a_forms = relation_forms(a);
    let b_forms = relation_forms(b);
    a_forms.iter().any(|a| b_forms.iter().any(|b| prefix_related(a, b))) || episode_related(a, b)
}

/// When the related set overflows its cap, a complete explicit-subtitle
/// subset can still locate a native ID, without taking an arbitrary prefix
/// of the candidate list.
pub(super) fn explicit_delimiter_related(a: &str, b: &str) -> bool {
    related(a, b) && (explicit_extension(a, b) || explicit_extension(b, a))
}

pub(super) fn manual_score(query: &str, name: &str) -> i32 {
    let strict = search_score(query, name);
    if strict >= 99 {
        return strict;
    }
    if !native_keys(query).is_disjoint(&native_keys(name)) {
        return strict.max(98);
    }
    if episode_related(query, name) || ((expanded_range(query).is_some() || expanded_range(name).is_some()) && related(query, name)) {
        return strict.max(97);
    }
    let query = normalize_title(&folded(query));
    let name = normalize_title(&folded(name));
    let q = without_brand(&query).unwrap_or(&query);
    let n = without_brand(&name).unwrap_or(&name);
    strict.max(search_score(q, n).min(97))
}

#[cfg(test)]
mod tests;
