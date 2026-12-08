//! The localised name indexes actually published by GameDB. These names
//! can locate an ID, but don't establish a game's identity by themselves.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::{bail, Result};

use super::{Gate, OwnId, Recovery, MAX_CANDIDATES};
use crate::sources::{SourceContext, SourceGame};
use crate::util::{normalize_title, score_title, MIN_MATCH_SCORE};

/// Only the regions currently present in the published `buckets/localized`
/// directory. No caller-supplied language becomes a path segment.
const EU: &str = "eu";
const JA: &str = "ja-jp";
const KO: &str = "ko-kr";
const MAX_BUCKETS: usize = 6;

pub(super) fn language_tag(language: &str) -> String {
    language.trim().split(['.', '@']).next().unwrap_or_default().replace('_', "-").to_ascii_lowercase()
}

pub(super) fn game_language(game: &SourceGame) -> String {
    language_tag(game.language.as_deref().unwrap_or(heronite_i18n::current().code()))
}

fn language_region(language: &str) -> Option<&'static str> {
    let (base, region) = language.split_once('-').unwrap_or((language, ""));
    match base {
        "ja" => Some(JA),
        "ko" => Some(KO),
        // IGDB uses a region here, not a separate directory per language.
        "de" | "fr" | "es" | "it" | "nl" | "pl" | "sv" | "da" | "fi" | "no" | "nb" | "nn" | "cs" | "sk" | "hu" | "ro" | "bg" | "hr"
        | "sl" | "et" | "lv" | "lt" | "el" | "eu" | "ca" | "gl" | "is" => Some(EU),
        "pt" if region.is_empty() || region == "pt" => Some(EU),
        "en" if matches!(region, "gb" | "ie" | "eu") => Some(EU),
        _ => None,
    }
}

fn has_kana(title: &str) -> bool {
    title.chars().any(|c| matches!(c as u32, 0x3040..=0x30ff | 0x31f0..=0x31ff | 0xff66..=0xff9f | 0x1b000..=0x1b16f))
}

fn has_hangul(title: &str) -> bool {
    title.chars().any(|c| matches!(c as u32, 0x1100..=0x11ff | 0x3130..=0x318f | 0xa960..=0xa97f | 0xac00..=0xd7ff))
}

fn has_han(title: &str) -> bool {
    title.chars().any(|c| matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2ffff | 0x30000..=0x323af))
}

pub(super) fn prefers_early(titles: &[&str]) -> bool {
    titles.iter().any(|title| has_kana(title) || has_hangul(title) || has_han(title))
}

/// A Japanese/Korean title can be present even when the user's interface
/// language is English. Han-only names may be Japanese; this only makes a
/// lookup possible, never establishes a match without the native ID.
fn regions(title: &str, language: &str) -> Vec<&'static str> {
    let ko = has_hangul(title);
    let ja = has_kana(title) || (!ko && has_han(title));
    let mut regions = Vec::new();
    if ja {
        regions.push(JA);
    }
    if ko {
        regions.push(KO);
    }
    if regions.is_empty() {
        regions.extend(language_region(language));
        // The European index includes alternate UK English names too.
        // For a Latin-script query a bounded EU lookup is useful even when
        // no European language is configured (still native-ID-only or a
        // deliberate search).
        if regions.is_empty()
            && title.chars().any(|c| matches!(c, 'A'..='Z' | 'a'..='z' | '\u{00c0}'..='\u{024f}' | '\u{1e00}'..='\u{1eff}'))
        {
            regions.push(EU);
        }
    }
    regions
}

/// The generator's localized rule differs from its original-name rule:
/// take the first two Unicode alphanumerics anywhere in the title, lower
/// case first (an expanding lowercase mapping consumes two positions).
fn prefix(title: &str) -> String {
    let key: String = title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).take(2).collect();
    if key.is_empty() {
        "@".into()
    } else {
        key
    }
}

type Plan = (&'static str, String);

fn plans(titles: &[&str], language: &str) -> BTreeSet<Plan> {
    let mut plans = BTreeSet::new();
    for title in titles {
        let normalized = normalize_title(title);
        if normalized.is_empty() {
            continue;
        }
        let prefixes = BTreeSet::from([prefix(title), prefix(&normalized)]);
        for region in regions(title, language) {
            plans.extend(prefixes.iter().map(|prefix| (region, prefix.clone())));
        }
    }
    // Do not arbitrarily truncate a possible identity search.
    if plans.len() > MAX_BUCKETS {
        BTreeSet::new()
    } else {
        plans
    }
}

pub(super) fn can_search(query: &str, language: &str) -> bool {
    !plans(&[query], language).is_empty()
}

/// The locale bucket maps each published alternate name to the canonical
/// record ID. Fetch only a bounded complete set of matching records; the
/// ordinary record's name will often be different, and its own store ID is
/// what confirms the identity. Related/no-ID rows never become title guesses.
pub(super) fn recover(
    gate: &mut Gate,
    ctx: &SourceContext<'_>,
    own: OwnId,
    titles: &[&str],
    language: &str,
    seen: &mut BTreeSet<u64>,
) -> Result<Recovery> {
    let names: HashSet<_> = titles.iter().map(|title| normalize_title(title)).filter(|title| !title.is_empty()).collect();
    let mut ids = BTreeSet::new();
    for (locale, bucket) in plans(titles, language) {
        for (id, hit) in gate.localized_bucket(ctx, locale, &bucket)?.iter() {
            if *id > 0 && !seen.contains(id) && names.contains(&normalize_title(&hit.name)) {
                ids.insert(*id);
            }
        }
    }
    if ids.len() > MAX_CANDIDATES {
        return Ok(Recovery::Missing);
    }
    let mut found = None;
    for id in ids {
        let Some(row) = gate.detail(ctx, id)? else { bail!("GameDB localized bucket lists missing game {id}") };
        seen.insert(id);
        if own.matches(&row) {
            if found.is_some() {
                return Ok(Recovery::Ambiguous);
            }
            found = Some(Box::new(row));
        }
    }
    Ok(found.map_or(Recovery::Missing, Recovery::Found))
}

pub(super) struct Hit {
    pub(super) name: String,
    pub(super) score: i32,
}

/// Localized names also appear in explicit source search. Keep the name and
/// score only; the caller shares its ordinary detail-fetch limit and shows
/// the canonical game alongside the alternate name before the user pins it.
pub(super) fn manual_hits(gate: &mut Gate, ctx: &SourceContext<'_>, query: &str, language: &str) -> Result<BTreeMap<u64, Hit>> {
    let mut hits: BTreeMap<u64, Hit> = BTreeMap::new();
    for (locale, bucket) in plans(&[query], language) {
        for (id, hit) in gate.localized_bucket(ctx, locale, &bucket)?.iter() {
            let score = score_title(query, &hit.name);
            if *id > 0 && score >= MIN_MATCH_SCORE && hits.get(id).is_none_or(|old| score > old.score) {
                hits.insert(*id, Hit { score, name: hit.name.clone() });
            }
        }
    }
    Ok(hits)
}

#[cfg(test)]
mod tests;
