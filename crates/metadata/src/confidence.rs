//! When the games the sources found for a game are safe to save without asking the user
//! ([`judge`]).

use std::collections::HashSet;

use crate::covers::EDITION_WORDS;
use crate::review::ReviewReason;
use crate::types::MatchedBy;
use crate::util::normalize_title;

/// How many independent evidence families must find the same game by a
/// close name for that game to be saved without asking. The one knob of the rule.
pub const AGREEING_GUESSES: usize = 2;

/// How far apart two sources' release years may be for the same game
/// (platforms and regions release a year apart).
pub const YEAR_SLACK: i32 = 1;

fn is_sequel_word(word: &str) -> bool {
    word.chars().all(|c| c.is_ascii_digit())
        || matches!(word, "ii" | "iii" | "iv" | "v" | "vi" | "vii" | "viii" | "ix" | "x" | "xi" | "xii" | "xiii" | "zero")
}

fn is_addon_word(word: &str) -> bool {
    matches!(
        word,
        "soundtrack"
            | "ost"
            | "dlc"
            | "pack"
            | "bundle"
            | "demo"
            | "toolkit"
            | "bonus"
            | "skin"
            | "skins"
            | "expansion"
            | "season"
            | "update"
            | "artbook"
            | "costume"
            | "mod"
    )
}

const SUBTITLE_MARKS: [&str; 5] = [":", " - ", " – ", " — ", "("];

/// Whether `title` has a subtitle mark right after the words that normalize to `main`: "The
/// Witcher 3: Wild Hunt" after "the witcher 3", but not "The Bridge Curse 2: The Extrication"
/// after "the bridge" (its subtitle comes after more of the name).
fn has_subtitle_after(title: &str, main: &str) -> bool {
    SUBTITLE_MARKS.iter().flat_map(|mark| title.match_indices(mark)).any(|(at, _)| normalize_title(&title[..at]) == main)
}

/// Whether two names are the same game's: equal once normalized.
pub fn same_title(a: &str, b: &str) -> bool {
    let (ka, kb) = (normalize_title(a), normalize_title(b));
    if ka.is_empty() || kb.is_empty() {
        return false;
    }
    if ka == kb {
        return true;
    }
    let ((short, _), (long, long_raw)) = if ka.len() <= kb.len() { ((&ka, a), (&kb, b)) } else { ((&kb, b), (&ka, a)) };
    let Some(rest) = long.strip_prefix(short.as_str()).and_then(|r| r.strip_prefix(' ')) else { return false };
    let words = || rest.split(' ');
    if words().all(|w| EDITION_WORDS.contains(&w)) {
        return true;
    }
    has_subtitle_after(long_raw, short) && !words().next().is_some_and(is_sequel_word) && !words().any(is_addon_word)
}

/// Whether two found games are the same one (see the module docs).
pub fn same_game(a_title: &str, a_year: Option<i32>, b_title: &str, b_year: Option<i32>) -> bool {
    let years_agree = match (a_year, b_year) {
        (Some(a), Some(b)) => (a - b).abs() <= YEAR_SLACK,
        _ => true,
    };
    years_agree && same_title(a_title, b_title)
}

/// A game a source found, as the rule sees it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Guess<'a> {
    /// `None` (older data): not said, taken as sure.
    pub matched_by: Option<MatchedBy>,
    pub title: Option<&'a str>,
    pub year: Option<i32>,
    /// Sources that share an underlying catalogue use the same family.
    /// `None` counts as an independent vote, as for unrelated sources.
    /// Only the corroboration of guesses (not sure matches) uses this.
    pub evidence_family: Option<&'a str>,
}

impl Guess<'_> {
    pub fn is_sure(&self) -> bool {
        self.matched_by.is_none_or(MatchedBy::is_sure)
    }

    fn agrees(&self, other: &Guess<'_>) -> bool {
        match (self.title, other.title) {
            (Some(a), Some(b)) => same_game(a, self.year, b, other.year),
            _ => false,
        }
    }
}

/// What to do with a game's candidates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Save(Vec<usize>),
    Review(ReviewReason),
}

/// The rule (see the module docs). `anchors` are sure matches the game
/// already has from sources not among `guesses`.
pub fn judge(guesses: &[Guess<'_>], anchors: &[Guess<'_>]) -> Verdict {
    let known: Vec<&Guess<'_>> = guesses.iter().filter(|g| g.is_sure()).chain(anchors.iter().filter(|a| a.title.is_some())).collect();
    if !known.is_empty() {
        let used = (0..guesses.len()).filter(|&i| guesses[i].is_sure() || known.iter().any(|k| guesses[i].agrees(k))).collect();
        return Verdict::Save(used);
    }
    if guesses.is_empty() {
        return Verdict::Save(Vec::new());
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, g) in guesses.iter().enumerate() {
        match groups.iter_mut().find(|group| guesses[group[0]].agrees(g)) {
            Some(group) => group.push(i),
            None => groups.push(vec![i]),
        }
    }
    let support = |group: &[usize]| {
        let mut families = HashSet::new();
        group.iter().filter(|&&i| guesses[i].evidence_family.is_none_or(|family| families.insert(family))).count()
    };
    // A tie in independent support is never saved, even if the raw
    // number of candidates in one group is larger.
    groups.sort_by_key(|g| std::cmp::Reverse(support(g)));
    let runner_up = groups.get(1).map_or(0, |g| support(g));
    match groups.first() {
        Some(best) if support(best) >= AGREEING_GUESSES && support(best) > runner_up => Verdict::Save(best.clone()),
        Some(best) if groups.len() == 1 && support(best) == 1 => Verdict::Review(ReviewReason::LoneGuess),
        _ => Verdict::Review(ReviewReason::SourcesDisagree),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MatchedBy::*;

    fn g(by: MatchedBy, title: &'static str, year: Option<i32>) -> Guess<'static> {
        Guess { matched_by: Some(by), title: Some(title), year, evidence_family: None }
    }

    #[test]
    fn same_title_takes_subtitles_and_editions_but_not_sequels_or_addons() {
        assert!(same_title("Portal 2", "portal-2"));
        assert!(same_title("The Witcher 3", "The Witcher 3: Wild Hunt"));
        assert!(same_title("Baldur's Gate 3", "Baldur's Gate 3: Deluxe Edition"));
        assert!(same_title("Castlevania - Symphony of the Night", "Castlevania: Symphony of the Night"));
        assert!(!same_title("Portal", "Portal 2"));
        assert!(!same_title("Final Fantasy", "Final Fantasy VII"));
        assert!(!same_title("eFootball PES 2021", "eFootball PES 2021 Season Update"));
        assert!(!same_title("Batman Arkham Knight", "Batman: Arkham Knight - Batman Inc. Skin"));
        assert!(!same_title("NieR:Automata", "Untitled NieR:Automata Project"));
        assert!(!same_title("Hades", "Hades Soundtrack"));
        assert!(!same_title("Portal", "Portal Knights"));
        assert!(same_title("Halo", "Halo: Combat Evolved"));
        assert!(same_title("Halo: Combat Evolved", "Halo: Combat Evolved - Anniversary"));
        assert!(same_title("The Bridge", "The Bridge (Director's Cut)"));
        // #669: the subtitle of a longer name is not the shorter game's.
        assert!(!same_title("The Bridge", "The Bridge Curse 2: The Extrication"));
        assert!(!same_title("Star Wars", "Star Wars Jedi: Fallen Order"));
        assert!(same_title("Tomb Raider", "Tomb Raider Game of the Year"));
        assert!(!same_title("", ""));
    }

    #[test]
    fn a_match_the_record_has_anchors_the_guesses() {
        let anchor = [g(SourceId, "The Witcher 3: Wild Hunt", Some(2015))];
        assert_eq!(judge(&[g(FuzzyTitle, "The Witcher 3", Some(2015))], &anchor), Verdict::Save(vec![0]));
        assert_eq!(judge(&[g(FuzzyTitle, "The Witcher 2", Some(2011))], &anchor), Verdict::Save(vec![]));
        let blind = [Guess { matched_by: Some(SourceId), title: None, year: None, evidence_family: None }];
        assert_eq!(judge(&[g(FuzzyTitle, "The Witcher 3", None)], &blind), Verdict::Review(ReviewReason::LoneGuess));
    }

    #[test]
    fn guesses_alone_are_saved_only_when_enough_sources_agree() {
        let two = [g(FuzzyTitle, "The Witcher 3: Wild Hunt", Some(2015)), g(FuzzyTitle, "The Witcher 3 Wild Hunt", Some(2015))];
        assert_eq!(judge(&two, &[]), Verdict::Save(vec![0, 1]));
        let majority = [
            g(FuzzyTitle, "Hades II", Some(2024)),
            g(FuzzyTitle, "Hades", Some(2020)),
            g(FuzzyTitle, "Hades: Battle out of Hell", Some(2020)),
        ];
        assert_eq!(judge(&majority, &[]), Verdict::Save(vec![1, 2]));
    }

    #[test]
    fn views_of_one_catalogue_count_once_for_corroboration_and_majorities() {
        let catalogue = |title, year| Guess { evidence_family: Some("igdb"), ..g(FuzzyTitle, title, Some(year)) };
        let first = catalogue("Doom", 1993);
        let second = catalogue("Doom", 1993);
        let independent = g(FuzzyTitle, "Doom", Some(1993));
        let remake = g(FuzzyTitle, "Doom", Some(2016));

        assert_eq!(judge(&[first, second], &[]), Verdict::Review(ReviewReason::LoneGuess));
        assert_eq!(judge(&[first, catalogue("Doom", 2016)], &[]), Verdict::Review(ReviewReason::SourcesDisagree));

        assert_eq!(judge(&[first, second, independent], &[]), Verdict::Save(vec![0, 1, 2]));

        assert_eq!(judge(&[first, second, independent, remake, remake], &[]), Verdict::Review(ReviewReason::SourcesDisagree));

        assert_eq!(judge(&[first, second, remake, remake], &[]), Verdict::Save(vec![2, 3]));

        assert_eq!(judge(&[first, second, independent, independent, remake, remake], &[]), Verdict::Save(vec![0, 1, 2, 3]));
    }

    #[test]
    fn a_lone_guess_or_guesses_that_disagree_go_to_review() {
        assert_eq!(judge(&[g(FuzzyTitle, "Portal Knights", None)], &[]), Verdict::Review(ReviewReason::LoneGuess));
        let split = [g(FuzzyTitle, "Doom", Some(1993)), g(FuzzyTitle, "Doom", Some(2016))];
        assert_eq!(judge(&split, &[]), Verdict::Review(ReviewReason::SourcesDisagree));
        let tie = [
            g(FuzzyTitle, "Doom", Some(1993)),
            g(FuzzyTitle, "Doom", Some(1993)),
            g(FuzzyTitle, "Doom", Some(2016)),
            g(FuzzyTitle, "Doom", Some(2016)),
        ];
        assert_eq!(judge(&tie, &[]), Verdict::Review(ReviewReason::SourcesDisagree));
    }
}
