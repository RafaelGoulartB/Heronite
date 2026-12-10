//! LizardByte's static IGDB-derived catalogue. Native store IDs are preferred;
//! an unambiguous exact PC title can supplement stores without an ID mapping.

mod aliases;
mod bucket_cache;
mod localized;
mod model;
mod store_index;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use heronite_data::age_rating::AgeRating;
use heronite_data::json_store;
use heronite_data::models::LocalGameMeta;
use parking_lot::Mutex;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::confidence::YEAR_SLACK;
use crate::http::APP_UA;
use crate::sources::{MetadataSource, SourceContext, SourceDescriptor, SourceGame};
use crate::store_media::StoreMedia;
use crate::types::{Lookup, MatchedBy, MetadataApplyArgs, MetadataCandidate, SourceHit};
use crate::util::{normalize_title, score_title, MIN_MATCH_SCORE};
pub(crate) use model::image_id_from_url;
use model::{Game, OwnId, Platforms};
use store_index::Indexed;

pub(crate) const ID: &str = "gamedb";
const MAX_CANDIDATES: usize = 8;
const MAX_EXACT_NATIVE: usize = 24;
const MAX_RELATED: usize = 24;
const MAX_ALIAS_BUCKETS: usize = 8;
const MAX_SEARCH: usize = 12;
const GAP: Duration = Duration::from_millis(500);
const FRESH: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MISS_FRESH: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Clone, Deserialize, Serialize)]
struct BucketHit {
    name: String,
}

type Bucket = BTreeMap<u64, BucketHit>;

/// Same bucket as GameDB's generator: first two characters, non-alphanumerics
/// removed, then lowercase ASCII. The `@` bucket holds the other names.
fn bucket_of(title: &str) -> String {
    let bucket: String = title.chars().take(2).filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    if !bucket.is_empty() && bucket.bytes().all(|b| b.is_ascii_alphanumeric()) {
        bucket
    } else {
        "@".into()
    }
}

/// The ordinary canonical Roman numerals used in game sequels. Keep the
/// mapping small and whole-word: a numeral is never deleted or replaced
/// inside a word, and arbitrary strings of Roman letters are not parsed.
const ROMAN: [&str; 39] = [
    "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv", "xv", "xvi", "xvii", "xviii", "xix", "xx",
    "xxi", "xxii", "xxiii", "xxiv", "xxv", "xxvi", "xxvii", "xxviii", "xxix", "xxx", "xxxi", "xxxii", "xxxiii", "xxxiv", "xxxv", "xxxvi",
    "xxxvii", "xxxviii", "xxxix",
];

fn roman_number(word: &str) -> Option<usize> {
    ROMAN.iter().position(|r| *r == word).map(|at| at + 1)
}

/// A secondary key only. Single-letter numerals are ambiguous words or
/// brands (Mega Man X is not Mega Man 10); those aliases require an ID or a
/// deliberate search. Even a unique multi-letter alias is a fuzzy match.
fn numeral_key(key: &str, single_letters: bool) -> Cow<'_, str> {
    let number = |word: &str| (single_letters || word.len() > 1).then(|| roman_number(word)).flatten();
    if !key.split_whitespace().any(|word| number(word).is_some()) {
        return Cow::Borrowed(key);
    }
    Cow::Owned(
        key.split_whitespace().map(|word| number(word).map_or_else(|| word.to_owned(), |n| n.to_string())).collect::<Vec<_>>().join(" "),
    )
}

/// A leading numeral changes the catalogue's prefix bucket. Add only its
/// counterpart to the ordinary raw/normalized buckets (at most three).
fn title_buckets(title: &str) -> BTreeSet<String> {
    let key = normalize_title(title);
    let mut buckets = BTreeSet::from([bucket_of(title), bucket_of(&key)]);
    if let Some(first) = key.split_whitespace().next() {
        let alternate = roman_number(first).map(|n| n.to_string()).or_else(|| {
            let n: usize = first.parse().ok()?;
            (n.to_string() == first).then_some(())?;
            ROMAN.get(n.checked_sub(1)?).map(|roman| (*roman).to_owned())
        });
        if let Some(alternate) = alternate {
            buckets.insert(bucket_of(&alternate));
        }
    }
    buckets
}

/// Explicit edition suffixes and numeral spellings are available while
/// searching for a native ID. Only that ID can select these aliases as sure.
fn title_keys(title: &str) -> HashSet<String> {
    let key = normalize_title(title);
    let mut keys = HashSet::new();
    for suffix in [
        " game of the year edition",
        " game of the year",
        " goty edition",
        " goty",
        " definitive edition",
        " complete edition",
        " anniversary edition",
        " deluxe edition",
        " gold edition",
        " ultimate edition",
        " standard edition",
    ] {
        if let Some(base) = key.strip_suffix(suffix).filter(|s| !s.is_empty()) {
            keys.insert(base.to_owned());
        }
    }
    if !key.is_empty() {
        keys.insert(key);
    }
    let numbered: Vec<String> = keys
        .iter()
        .filter_map(|key| match numeral_key(key, true) {
            Cow::Owned(n) => Some(n),
            Cow::Borrowed(_) => None,
        })
        .collect();
    keys.extend(numbered);
    keys
}

/// Explicit searches can show ambiguous numeral aliases, ranked just below
/// exact titles. The user chooses the catalogue record, not the alias key.
fn search_score(query: &str, name: &str) -> i32 {
    let exact = score_title(query, name);
    if exact == 100 {
        return exact;
    }
    let query = normalize_title(query);
    let name = normalize_title(name);
    exact.max(score_title(&numeral_key(&query, true), &numeral_key(&name, true)).min(99))
}

/// A native numeric Steam or GOG id, not an id of a linked store copy.
pub(crate) fn store_key(args: &MetadataApplyArgs, overlay: Option<&LocalGameMeta>) -> Option<String> {
    OwnId::own(args, overlay).map(OwnId::cache_key)
}

fn own_id(game: &SourceGame) -> Option<OwnId> {
    if game.emulated {
        return None;
    }
    game.metadata_store_id.as_deref().and_then(OwnId::from_key)
}

/// Existing Steam details often preserve the full store title even when
/// the local Steam library label truncates several expansions to one name.
/// Read only the title of this exact native ID; never ask another provider.
fn cached_steam_title(ctx: &SourceContext<'_>, game: &SourceGame, own: Option<OwnId>) -> Option<String> {
    let OwnId::Steam(id) = own? else { return None };
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CachedTitle {
        steam_app_id: String,
        name: String,
    }
    let id = id.to_string();
    let language = heronite_data::focus::steam_language(game.language.as_deref().unwrap_or(heronite_i18n::current().code()));
    ["english", language].into_iter().find_map(|language| {
        let raw = std::fs::read(ctx.paths.steam_details(&id, language)).ok()?;
        let row: CachedTitle = serde_json::from_slice(&raw).ok()?;
        let title = row.name.trim();
        (row.steam_app_id == id && !normalize_title(title).is_empty()).then(|| title.to_owned())
    })
}

/// A same-game library label may still name an expansion after Steam's
/// current store title has become the parent title. Keep its raw spelling
/// for bucket lookup, and use it only to discover a verified native ID.
fn alternate_overlay_title<'a>(game: &'a SourceGame, own: Option<OwnId>, steam_title: Option<&str>) -> Option<&'a str> {
    own?;
    game.overlay_title
        .as_deref()
        .map(str::trim)
        .filter(|title| *title != game.title.trim() && Some(*title) != steam_title && !normalize_title(title).is_empty())
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Decision {
    id: u64,
    how: MatchedBy,
}

fn compatible_year(game: &SourceGame, candidate: &Game) -> bool {
    match (game.year, candidate.year()) {
        (Some(a), Some(b)) => a.abs_diff(b) <= YEAR_SLACK as u32,
        _ => true,
    }
}

/// Unlike decorative punctuation, '+' can distinguish a port or collection
/// from its base game (Cave Story+, DOOM + DOOM II). Without an ID, preserve
/// those boundaries even when the shared title key regards them as spaces.
fn compatible_plus(a: &str, b: &str) -> bool {
    let parts =
        |title: &str| title.split(['+', '＋']).map(|part| numeral_key(&normalize_title(part), false).into_owned()).collect::<Vec<_>>();
    !(a.contains(['+', '＋']) || b.contains(['+', '＋'])) || parts(a) == parts(b)
}

/// The caller has fetched the bounded candidate set. Prefer a unique actual
/// store ID, then a previously matched official IGDB ID, then a unique exact
/// PC title, then a fuzzy multi-letter numeral alias. If a game has its own
/// store ID, title-only matches are guesses, not native proof; the regular
/// confidence rule requires corroboration or review. A contradictory ID
/// from the same store never becomes a title match, and a release-year
/// conflict needs a deliberate source selection.
fn choose(game: &SourceGame, own: Option<OwnId>, rows: &[Game]) -> Option<Decision> {
    if let Some(own) = own {
        let mut matches = rows.iter().filter(|row| own.matches(row));
        if let Some(row) = matches.next() {
            return matches.next().is_none().then_some(Decision { id: row.id, how: own.matched_by() });
        }
    }
    let not_conflicting = |row: &&Game| own.is_none_or(|id| !id.contradicts(row));
    if let Some(id) = game.igdb_id.and_then(|id| u64::try_from(id).ok()).filter(|id| *id > 0) {
        if let Some(row) = rows.iter().find(|row| row.id == id && not_conflicting(row)) {
            return Some(Decision { id: row.id, how: MatchedBy::SourceId });
        }
    }
    let title = normalize_title(&game.title);
    if title.is_empty() {
        return None;
    }
    // A same-name row tied to another product ID is important evidence
    // against an otherwise plausible title-only row. The Steam catalogue
    // can name a parent and several expansions identically. Don't choose an
    // unlinked parent/sibling just because it is the remaining exact name.
    if let Some(id) = own {
        let keys = title_keys(&game.title);
        if rows.iter().any(|row| id.contradicts(row) && !keys.is_disjoint(&title_keys(&row.name))) {
            return None;
        }
    }
    let eligible = || {
        rows.iter()
            .filter(not_conflicting)
            .filter(|row| row.is_pc() && compatible_year(game, row) && compatible_plus(&game.title, &row.name))
    };
    let mut exact = eligible().filter(|row| normalize_title(&row.name) == title);
    if let Some(row) = exact.next() {
        // Store names can describe bundles or be renamed without a catalogue
        // link. Never save those independently as a sure title match when a
        // native ID is available. For other stores keep the exact-title rule.
        let how = if own.is_some() { MatchedBy::FuzzyTitle } else { MatchedBy::ExactTitle };
        return exact.next().is_none().then_some(Decision { id: row.id, how });
    }
    // Only multi-character Roman/Arabic differences can become candidates
    // without an exact store ID. Let the existing fuzzy-match review rule
    // decide whether other sources corroborate them.
    let key = numeral_key(&title, false);
    let mut aliases = eligible().filter(|row| numeral_key(&normalize_title(&row.name), false) == key);
    let row = aliases.next()?;
    aliases.next().is_none().then_some(Decision { id: row.id, how: MatchedBy::FuzzyTitle })
}

#[derive(PartialEq, Eq, Deserialize, Serialize)]
struct MatchKey {
    identity: String,
    /// The raw punctuation matters to bucket selection and acronym aliases.
    title: String,
    year: Option<i32>,
    igdb_id: Option<i64>,
    /// A newly available authoritative title must invalidate an earlier miss.
    steam_title: Option<String>,
    /// The existing library's own label can differ from both store and metadata.
    overlay_title: Option<String>,
    /// Localised buckets depend on the effective catalogue/UI language.
    localized_language: String,
}

#[derive(Deserialize, Serialize)]
struct MatchCache {
    key: MatchKey,
    value: Option<Decision>,
}

fn root(ctx: &SourceContext<'_>) -> PathBuf {
    // Raw typed records are shared by metadata, media and age ratings.
    ctx.paths.source_cache_dir(ID).join("v1")
}

fn match_path(ctx: &SourceContext<'_>, key: &MatchKey, own: Option<OwnId>) -> PathBuf {
    // Stable hash, like the Steam title cache. The full key in the document
    // checks collisions and no library title/app name is used as a path.
    let name = own.map(OwnId::cache_key).unwrap_or_else(|| {
        let hash = key.identity.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
        format!("pc-{hash:016x}")
    });
    root(ctx).join("matches-v1").join(format!("{name}.json"))
}

fn detail_path(ctx: &SourceContext<'_>, id: u64) -> PathBuf {
    root(ctx).join("games").join(format!("{id}.json"))
}

fn fresh<T: DeserializeOwned>(path: &Path, age_limit: Duration) -> Option<T> {
    (path.metadata().ok()?.modified().ok()?.elapsed().ok()? < age_limit).then_some(())?;
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn save(path: &Path, value: &impl Serialize) {
    if let Err(e) = json_store::write(path, value) {
        log::warn!("GameDB cache: {e:#}");
    }
}

#[derive(Default)]
struct Gate {
    next: Option<Instant>,
    blocked: Option<Instant>,
    title_cache: bucket_cache::BucketCache,
}

enum Recovery {
    Missing,
    Found(Box<Game>),
    Ambiguous,
}

impl Gate {
    fn json<T: DeserializeOwned>(&mut self, ctx: &SourceContext<'_>, path: &str, limit: u64) -> Result<Option<T>> {
        if self.blocked.is_some_and(|until| until > Instant::now()) {
            bail!("GameDB cooldown");
        }
        if let Some(wait) = self.next.and_then(|next| next.checked_duration_since(Instant::now())) {
            std::thread::sleep(wait);
        }
        let result = ctx
            .http
            .get(format!("{}{}", ctx.http.endpoints.gamedb.trim_end_matches('/'), path))
            .header("User-Agent", APP_UA)
            .max_bytes(limit)
            .timeout_secs(20)
            .send()
            .and_then(|response| {
                if response.status == 404 {
                    Ok(None)
                } else if response.ok() {
                    response.json().map(Some)
                } else {
                    Err(response.error())
                }
            });
        self.next = Some(Instant::now() + GAP);
        if let Err(e) = &result {
            log::warn!("GameDB lookup: {e:#}");
            self.blocked = Some(Instant::now() + crate::http::busy_for(e).unwrap_or(Duration::from_secs(30)));
        }
        result
    }

    fn cached_bucket(&mut self, ctx: &SourceContext<'_>, path: PathBuf, route: &str) -> Result<Arc<Bucket>> {
        if let Some(cached) = self.title_cache.cached(&path) {
            return Ok(cached);
        }
        let entries: Bucket = self.json(ctx, route, 8 * 1024 * 1024)?.unwrap_or_default();
        save(&path, &entries);
        Ok(self.title_cache.fetched(path, entries))
    }

    fn bucket(&mut self, ctx: &SourceContext<'_>, bucket: &str) -> Result<Arc<Bucket>> {
        if bucket != "@" && (!(1..=2).contains(&bucket.len()) || !bucket.bytes().all(|c| c.is_ascii_alphanumeric())) {
            bail!("Invalid GameDB title bucket");
        }
        let path = root(ctx).join("buckets").join(format!("{bucket}.json"));
        self.cached_bucket(ctx, path, &format!("/buckets/{bucket}.json"))
    }

    fn localized_bucket(&mut self, ctx: &SourceContext<'_>, locale: &str, bucket: &str) -> Result<Arc<Bucket>> {
        if !matches!(locale, "eu" | "ja-jp" | "ko-kr")
            || (bucket != "@"
                && (!(1..=2).contains(&bucket.chars().count())
                    || !bucket.chars().next().is_some_and(char::is_alphanumeric)
                    || !bucket.chars().all(|c| c.is_alphanumeric() || c == '\u{0307}')))
        {
            bail!("Invalid GameDB localized title bucket");
        }
        let path = root(ctx).join("buckets/localized").join(locale).join(format!("{bucket}.json"));
        // No spaces or path separators survive validation; UTF-8 bytes
        // are encoded (including the dot from lowercasing Turkish İ).
        let segment: String = url::form_urlencoded::byte_serialize(bucket.as_bytes()).collect();
        self.cached_bucket(ctx, path, &format!("/buckets/localized/{locale}/{segment}.json"))
    }

    fn candidates_in(&mut self, ctx: &SourceContext<'_>, buckets: BTreeSet<String>, accept: impl Fn(&str) -> bool) -> Result<Bucket> {
        let mut hits = BTreeMap::new();
        for bucket in buckets {
            hits.extend(
                self.bucket(ctx, &bucket)?.iter().filter(|(id, hit)| **id > 0 && accept(&hit.name)).map(|(id, hit)| (*id, hit.clone())),
            );
        }
        Ok(hits)
    }

    fn candidates(&mut self, ctx: &SourceContext<'_>, title: &str, accept: impl Fn(&str) -> bool) -> Result<Bucket> {
        self.candidates_in(ctx, title_buckets(title), accept)
    }

    fn detail(&mut self, ctx: &SourceContext<'_>, id: u64) -> Result<Option<Game>> {
        let path = detail_path(ctx, id);
        if let Some(cached) = fresh::<Game>(&path, FRESH).filter(|game| game.id == id) {
            return Ok(Some(cached));
        }
        self.fetch_detail(ctx, id)
    }

    fn fetch_detail(&mut self, ctx: &SourceContext<'_>, id: u64) -> Result<Option<Game>> {
        let Some(game): Option<Game> = self.json(ctx, &format!("/games/{id}.json"), 1024 * 1024)? else { return Ok(None) };
        if game.id != id || game.name.trim().is_empty() {
            bail!("GameDB returned a different or unnamed game for ID {id}");
        }
        save(&detail_path(ctx, id), &game);
        Ok(Some(game))
    }

    fn title_detail(
        &mut self,
        ctx: &SourceContext<'_>,
        id: u64,
        hit: &BucketHit,
        own: Option<OwnId>,
        accept: impl Fn(&str) -> bool,
    ) -> Result<Game> {
        // A verified native ID is stronger than either cached spelling.
        let matches = |row: &Game| own.is_some_and(|id| id.matches(row)) || accept(&row.name);
        let path = detail_path(ctx, id);
        if let Some(cached) = fresh::<Game>(&path, FRESH).filter(|row| row.id == id) {
            if matches(&cached) {
                return Ok(cached);
            }
            // Buckets refresh after seven days, details after thirty. A
            // renamed bucket row can invalidate an older detail. Refresh
            // it once; if the newer record still disagrees, do not hammer
            // the same endpoint until its bucket changes again.
            let bucket = root(ctx).join("buckets").join(format!("{}.json", bucket_of(&hit.name)));
            let modified = |path: &Path| path.metadata().and_then(|m| m.modified()).ok();
            if modified(&path).zip(modified(&bucket)).is_some_and(|(detail, bucket)| detail >= bucket) {
                bail!("GameDB bucket and game record disagree for ID {id}");
            }
        }
        let Some(row) = self.fetch_detail(ctx, id)? else { bail!("GameDB bucket lists missing game {id}") };
        if !matches(&row) {
            bail!("GameDB bucket and game record disagree for ID {id}");
        }
        Ok(row)
    }

    fn platforms(&mut self, ctx: &SourceContext<'_>, needed: bool) -> Platforms {
        if !needed {
            return Platforms::new();
        }
        let path = root(ctx).join("platforms.json");
        if let Some(cached) = fresh(&path, FRESH) {
            return cached;
        }
        // A single small index: individual platform endpoints contain all
        // their game IDs and can be tens of megabytes.
        match self.json::<Platforms>(ctx, "/platforms/all.json", 2 * 1024 * 1024) {
            Ok(Some(value)) => {
                save(&path, &value);
                value
            }
            _ => Platforms::new(), // the other fields remain useful
        }
    }

    /// Fetch a complete bounded set, not an arbitrarily truncated prefix of
    /// it, and inspect ONLY the native ID. No secondary title is eligible as
    /// exact/fuzzy fallback, even when it has no conflicting store links.
    fn recover_in(
        &mut self,
        ctx: &SourceContext<'_>,
        own: OwnId,
        hits: Bucket,
        seen: &mut BTreeSet<u64>,
        limit: usize,
        accept: impl Fn(&str) -> bool,
    ) -> Result<Recovery> {
        let ids: Vec<_> = hits.into_iter().filter(|(id, _)| !seen.contains(id)).collect();
        if ids.len() > limit {
            return Ok(Recovery::Missing);
        }
        let mut found = None;
        for (id, hit) in ids {
            let row = self.title_detail(ctx, id, &hit, Some(own), &accept)?;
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

    fn recover_exact_native(
        &mut self,
        ctx: &SourceContext<'_>,
        own: OwnId,
        title: &str,
        hits: Bucket,
        seen: &mut BTreeSet<u64>,
    ) -> Result<Recovery> {
        let title = normalize_title(title);
        let exact = |name: &str| normalize_title(name) == title;
        let hits: Bucket = hits.into_iter().filter(|(_, hit)| exact(&hit.name)).collect();
        if hits.len() > MAX_EXACT_NATIVE {
            return Ok(Recovery::Missing);
        }
        self.recover_in(ctx, own, hits, seen, MAX_EXACT_NATIVE, exact)
    }

    fn recover_titles(
        &mut self,
        ctx: &SourceContext<'_>,
        own: OwnId,
        direct_title: Option<&str>,
        titles: &[&str],
        language: &str,
        seen: &mut BTreeSet<u64>,
    ) -> Result<Recovery> {
        // A second, directly observed title is more useful than guessing
        // which of many possible expansions the game is.
        if let Some(title) = direct_title {
            let keys = title_keys(title);
            let accept = |name: &str| !keys.is_disjoint(&title_keys(name));
            let hits = self.candidates(ctx, title, accept)?;
            let recovery = if hits.keys().filter(|id| !seen.contains(*id)).count() > MAX_CANDIDATES {
                self.recover_exact_native(ctx, own, title, hits, seen)?
            } else {
                self.recover_in(ctx, own, hits, seen, MAX_CANDIDATES, accept)?
            };
            match recovery {
                Recovery::Missing => {}
                result => return Ok(result),
            }
        }

        // Prefer the localised index for Japanese/Korean-script names, but
        // supplement the already useful canonical aliases for Latin names
        // only afterwards. A failed optional index is not a cached miss.
        let early = localized::prefers_early(titles);
        let mut locale_error = None;
        if early {
            match localized::recover(self, ctx, own, titles, language, seen) {
                Ok(Recovery::Missing) => {}
                Ok(result) => return Ok(result),
                Err(e) => locale_error = Some(e),
            }
        }
        let keys: HashSet<_> = titles.iter().flat_map(|title| aliases::native_keys(title)).collect();
        let buckets: BTreeSet<_> = titles.iter().flat_map(|title| aliases::native_buckets(title)).collect();
        if buckets.len() <= MAX_ALIAS_BUCKETS {
            let accept = |name: &str| !keys.is_disjoint(&aliases::native_keys(name));
            let hits = self.candidates_in(ctx, buckets, accept)?;
            match self.recover_in(ctx, own, hits, seen, MAX_CANDIDATES, accept)? {
                Recovery::Missing => {}
                result => return Ok(result),
            }
        }

        // The last resort is a literal whole-word prefix of the title in
        // its own raw bucket--not the much broader folded acronym buckets.
        // For the F.E.A.R. expansions, this keeps the scan in "f", not "fe".
        let buckets = titles.iter().map(|title| bucket_of(title)).collect();
        let accept = |name: &str| titles.iter().any(|title| aliases::related(title, name));
        let hits = self.candidates_in(ctx, buckets, accept)?;
        let recovery = if hits.keys().filter(|id| !seen.contains(*id)).count() > MAX_RELATED {
            // Common franchises can have more than 24 related names. An
            // explicit subtitle delimiter narrows that entire set (e.g.
            // DOOM II: ...), rather than arbitrarily taking its first 24.
            // Inspect every member of the narrowed tier or none; only the
            // native ID can verify it, and duplicates remain ambiguous.
            let delimited = |name: &str| titles.iter().any(|title| aliases::explicit_delimiter_related(title, name));
            let hits: Bucket = hits.into_iter().filter(|(_, hit)| delimited(&hit.name)).collect();
            if hits.len() > MAX_RELATED {
                Recovery::Missing
            } else {
                self.recover_in(ctx, own, hits, seen, MAX_RELATED, delimited)?
            }
        } else {
            self.recover_in(ctx, own, hits, seen, MAX_RELATED, accept)?
        };
        match recovery {
            Recovery::Missing => {}
            result => return Ok(result),
        }
        if !early {
            return localized::recover(self, ctx, own, titles, language, seen);
        }
        locale_error.map_or(Ok(Recovery::Missing), Err)
    }

    fn recover_native(
        &mut self,
        ctx: &SourceContext<'_>,
        game: &SourceGame,
        own: OwnId,
        steam_title: Option<&str>,
        language: &str,
        seen: &mut BTreeSet<u64>,
    ) -> Result<Recovery> {
        let steam_title = steam_title.filter(|title| *title != game.title.trim());
        let titles: Vec<_> = std::iter::once(game.title.as_str()).chain(steam_title).collect();
        self.recover_titles(ctx, own, steam_title, &titles, language, seen)
    }

    fn recover_extra(
        &mut self,
        ctx: &SourceContext<'_>,
        game: &SourceGame,
        own: OwnId,
        steam_title: Option<&str>,
        language: &str,
        seen: &mut BTreeSet<u64>,
    ) -> Result<Recovery> {
        let overlay_title = alternate_overlay_title(game, Some(own), steam_title);
        if let Some(title) = overlay_title {
            // Keep this separate from the existing primary/store-title
            // search so a third spelling cannot overflow its bucket cap
            // or enlarge its earlier candidate sets.
            match self.recover_titles(ctx, own, Some(title), &[title], language, seen)? {
                Recovery::Missing => {}
                result => return Ok(result),
            }
        }

        // The provider puts names starting with accented/non-ASCII letters
        // in the special @ bucket, even if their ordinary normalized name
        // is ASCII (Ōkami HD / Okami HD). Inspect only exact normalized
        // names, not related titles or edition aliases in this bucket;
        // examine the complete capped set and require an own store ID.
        let names: HashSet<_> = std::iter::once(game.title.as_str())
            .chain(steam_title)
            .chain(overlay_title)
            .map(normalize_title)
            .filter(|title| !title.is_empty())
            .collect();
        let exact = |name: &str| names.contains(&normalize_title(name));
        let hits = self.candidates_in(ctx, BTreeSet::from(["@".to_owned()]), exact)?;
        if hits.len() > MAX_EXACT_NATIVE {
            return Ok(Recovery::Missing);
        }
        self.recover_in(ctx, own, hits, seen, MAX_EXACT_NATIVE, exact)
    }

    fn resolve(
        &mut self,
        ctx: &SourceContext<'_>,
        game: &SourceGame,
        own: Option<OwnId>,
        steam_title: Option<&str>,
        language: &str,
    ) -> Result<Option<(Game, MatchedBy)>> {
        let title = normalize_title(&game.title);
        let known_id = game.igdb_id.and_then(|id| u64::try_from(id).ok()).filter(|id| *id > 0);
        let mut rows = Vec::new();
        if let Some(id) = known_id {
            if let Some(row) = self.detail(ctx, id)? {
                // The known catalogue ID suffices without a native store ID,
                // or when it confirms that ID. Otherwise search the title
                // bucket so an exact native ID can outrank the old match.
                if own.is_none_or(|own| own.matches(&row)) {
                    let how = own.filter(|own| own.matches(&row)).map_or(MatchedBy::SourceId, OwnId::matched_by);
                    return Ok(Some((row, how)));
                }
                rows.push(row);
            }
        }
        // The store index names the record of a native ID directly, without
        // the title buckets. A uid the complete index lacks is on no record,
        // so the native-ID recovery below could not verify one either.
        let mut unindexed = false;
        if let Some(own) = own {
            match self.indexed(ctx, own) {
                Indexed::Ids(ids) if ids.len() <= MAX_CANDIDATES => {
                    let mut found = None;
                    for id in ids {
                        let Some(row) = self.detail(ctx, id)? else { continue };
                        if own.matches(&row) {
                            if found.is_some() {
                                return Ok(None); // several records claim this store ID
                            }
                            found = Some(row);
                        }
                    }
                    if let Some(row) = found {
                        return Ok(Some((row, own.matched_by())));
                    }
                    // An index older than its records: search as without one.
                }
                Indexed::Absent => unindexed = true,
                Indexed::Ids(_) | Indexed::Unknown => {}
            }
        }
        let own_recovery = own.filter(|_| !unindexed);
        if title.is_empty() {
            return Ok(
                choose(game, own, &rows).and_then(|chosen| rows.into_iter().find(|row| row.id == chosen.id).map(|row| (row, chosen.how)))
            );
        }
        let keys = title_keys(&game.title);
        let numbered = numeral_key(&title, false);
        let accept = |name: &str| {
            if own.is_some() {
                title_keys(name).iter().any(|key| keys.contains(key))
            } else {
                numeral_key(&normalize_title(name), false) == numbered
            }
        };
        let hits = self.candidates(ctx, &game.title, accept)?;
        let mut seen: BTreeSet<_> = rows.iter().map(|row| row.id).collect();
        // A huge strict set cannot provide safe title fallbacks, but an
        // authoritative cached store title can still narrow a native search.
        if hits.len() <= MAX_CANDIDATES {
            for (id, hit) in hits {
                if rows.iter().any(|row| row.id == id) {
                    continue;
                }
                let row = self.title_detail(ctx, id, &hit, own, accept)?;
                seen.insert(id);
                rows.push(row);
            }
        } else if let Some(own) = own_recovery {
            // A crowded catalogue title such as DOOM can exceed the usual
            // eight candidates even before aliases. Retry the full literal
            // normalized-title set up to a hard cap; unlike the ordinary
            // candidate set, none of these rows are used for title guesses.
            match self.recover_exact_native(ctx, own, &game.title, hits, &mut seen)? {
                Recovery::Missing => {}
                Recovery::Found(row) => return Ok(Some((*row, own.matched_by()))),
                Recovery::Ambiguous => return Ok(None),
            }
        }
        if let Some(own) = own_recovery {
            // Strict native-ID candidates, including duplicates, decide
            // before widening. Related rows must never become title guesses.
            if !rows.iter().any(|row| own.matches(row)) {
                match self.recover_native(ctx, game, own, steam_title, language, &mut seen)? {
                    Recovery::Missing => {}
                    Recovery::Found(row) => return Ok(Some((*row, own.matched_by()))),
                    Recovery::Ambiguous => return Ok(None),
                }
                match self.recover_extra(ctx, game, own, steam_title, language, &mut seen) {
                    Ok(Recovery::Missing) => {}
                    Ok(Recovery::Found(row)) => return Ok(Some((*row, own.matched_by()))),
                    Ok(Recovery::Ambiguous) => return Ok(None),
                    Err(e) => {
                        // The new supplementary lookup is incomplete.
                        // Keep an existing authoritative catalogue ID,
                        // but never cache a miss or a title guess from
                        // only part of the native-ID recovery.
                        if !choose(game, Some(own), &rows).is_some_and(|found| found.how == MatchedBy::SourceId) {
                            return Err(e);
                        }
                        log::debug!("GameDB supplementary recovery unavailable: {e:#}");
                    }
                }
            }
        }
        Ok(choose(game, own, &rows).and_then(|chosen| rows.into_iter().find(|row| row.id == chosen.id).map(|row| (row, chosen.how))))
    }

    fn lookup(&mut self, ctx: &SourceContext<'_>, game: &SourceGame, own: Option<OwnId>) -> Result<Option<(Game, MatchedBy)>> {
        let steam_title = cached_steam_title(ctx, game, own);
        let localized_language = localized::game_language(game);
        let key = MatchKey {
            identity: own.map(OwnId::cache_key).unwrap_or_else(|| format!("{}\0{}", game.runner, game.app_name)),
            title: game.title.trim().to_owned(),
            year: game.year,
            igdb_id: game.igdb_id,
            steam_title: steam_title.clone(),
            overlay_title: alternate_overlay_title(game, own, steam_title.as_deref()).map(str::to_owned),
            localized_language: localized_language.clone(),
        };
        let path = match_path(ctx, &key, own);
        if let Some(cache) = fresh::<MatchCache>(&path, FRESH).filter(|cache| cache.key == key) {
            if let Some(decision) = cache.value {
                if let Some(row) = fresh::<Game>(&detail_path(ctx, decision.id), FRESH).filter(|row| {
                    row.id == decision.id
                        && choose(game, own, std::slice::from_ref(row))
                            .is_some_and(|found| found.id == decision.id && found.how == decision.how)
                }) {
                    return Ok(Some((row, decision.how)));
                }
            } else if fresh::<MatchCache>(&path, MISS_FRESH).is_some() {
                return Ok(None);
            }
        }
        let result = self.resolve(ctx, game, own, steam_title.as_deref(), &localized_language)?;
        save(&path, &MatchCache { key, value: result.as_ref().map(|(game, how)| Decision { id: game.id, how: *how }) });
        Ok(result)
    }
}

fn as_lookup<T>(result: Result<Option<T>>) -> Lookup<T> {
    match result {
        Ok(Some(value)) => Lookup::Found(value),
        Ok(None) => Lookup::NotFound,
        Err(e) => {
            log::debug!("GameDB unavailable: {e:#}");
            Lookup::Unreachable
        }
    }
}

/// All lookup paths share the same cached details, queue and cooldown.
#[derive(Default)]
pub(crate) struct GameDbState {
    gate: Mutex<Gate>,
}

impl GameDbState {
    /// Artwork for an existing GameDB match: reuse the same detail cache as
    /// metadata and media, without searching titles or loading platforms.
    pub(crate) fn artwork(&self, ctx: &SourceContext<'_>, id: u64) -> Lookup<(Option<String>, Option<String>)> {
        if id == 0 {
            return Lookup::Skipped;
        }
        as_lookup(self.gate.lock().detail(ctx, id)).map(|game| {
            if !ctx.settings().allow_adult_covers && game.adult() {
                (None, None)
            } else {
                game.artwork_urls()
            }
        })
    }

    pub(crate) fn media(&self, ctx: &SourceContext<'_>, id: u64) -> Lookup<StoreMedia> {
        if id == 0 {
            return Lookup::Skipped;
        }
        as_lookup(self.gate.lock().detail(ctx, id)).map(|game| game.media(ctx.settings().allow_adult_covers))
    }

    pub(crate) fn age_ratings(&self, ctx: &SourceContext<'_>, id: u64) -> Lookup<Vec<AgeRating>> {
        if id == 0 {
            return Lookup::Skipped;
        }
        as_lookup(self.gate.lock().detail(ctx, id)).map(|game| game.ratings())
    }
}

pub(crate) struct GameDbSource {
    descriptor: &'static SourceDescriptor,
    state: Arc<GameDbState>,
}

impl GameDbSource {
    pub(crate) fn new(descriptor: &'static SourceDescriptor, state: Arc<GameDbState>) -> Self {
        Self { descriptor, state }
    }
}

impl MetadataSource for GameDbSource {
    fn descriptor(&self) -> &SourceDescriptor {
        self.descriptor
    }

    fn lookup(&self, ctx: &SourceContext<'_>, game: &SourceGame) -> Lookup<MetadataCandidate> {
        if game.emulated || (normalize_title(&game.title).is_empty() && game.igdb_id.is_none()) {
            return Lookup::Skipped;
        }
        let mut gate = self.state.gate.lock();
        as_lookup(gate.lookup(ctx, game, own_id(game))).map(|(row, how)| {
            let platforms = gate.platforms(ctx, !row.platforms.is_empty());
            row.candidate(&game.app_name, &game.runner, how, &platforms)
        })
    }

    fn lookup_id(&self, ctx: &SourceContext<'_>, game: &SourceGame, id: &str) -> Lookup<MetadataCandidate> {
        let Ok(id) = id.parse::<u64>() else { return Lookup::Skipped };
        if id == 0 {
            return Lookup::Skipped;
        }
        let mut gate = self.state.gate.lock();
        as_lookup(gate.detail(ctx, id)).map(|row| {
            let platforms = gate.platforms(ctx, !row.platforms.is_empty());
            row.candidate(&game.app_name, &game.runner, MatchedBy::SourceId, &platforms)
        })
    }

    fn search(&self, ctx: &SourceContext<'_>, query: &str) -> Lookup<Vec<SourceHit>> {
        if normalize_title(query).is_empty() {
            return Lookup::Found(Vec::new());
        }
        let mut gate = self.state.gate.lock();
        let result = (|| -> Result<Option<Vec<SourceHit>>> {
            let buckets = aliases::native_buckets(query);
            let buckets = if buckets.len() <= MAX_ALIAS_BUCKETS { buckets } else { title_buckets(query) };
            let hits = gate.candidates_in(ctx, buckets, |name| aliases::manual_score(query, name) >= MIN_MATCH_SCORE)?;
            // Reserve some of the one detail-fetch budget for localized
            // names. Fetch canonical results first so an optional locale
            // outage cannot throw them away. The remaining slots are
            // ranked across both indexes, deduplicated by catalogue ID.
            let mut ranked: BTreeMap<u64, (i32, Option<String>)> =
                hits.into_iter().map(|(id, hit)| (id, (aliases::manual_score(query, &hit.name), None))).collect();
            let language = localized::language_tag(heronite_i18n::current().code());
            let canonical_limit = if localized::can_search(query, &language) { MAX_SEARCH - 4 } else { MAX_SEARCH };
            let order = |ranked: &BTreeMap<u64, (i32, Option<String>)>| {
                let mut ids: Vec<_> = ranked.iter().map(|(id, (score, _))| (std::cmp::Reverse(*score), *id)).collect();
                ids.sort_unstable();
                ids
            };
            let mut rows = Vec::new();
            let mut tried = BTreeSet::new();
            for (_, id) in order(&ranked).into_iter().take(canonical_limit) {
                tried.insert(id);
                if let Some(row) = gate.detail(ctx, id)? {
                    if row.is_pc() {
                        rows.push(row);
                    }
                }
            }
            let localized_hits = match localized::manual_hits(&mut gate, ctx, query, &language) {
                Ok(hits) => Some(hits),
                Err(e) if !rows.is_empty() => {
                    log::debug!("GameDB localized search unavailable: {e:#}");
                    None
                }
                Err(e) => return Err(e),
            };
            if let Some(hits) = localized_hits {
                for (id, hit) in hits {
                    let entry = ranked.entry(id).or_default();
                    entry.0 = entry.0.max(hit.score);
                    entry.1 = Some(hit.name);
                }
                for (_, id) in order(&ranked).into_iter().filter(|(_, id)| !tried.contains(id)).take(MAX_SEARCH - tried.len()) {
                    match gate.detail(ctx, id) {
                        Ok(Some(row)) if row.is_pc() => rows.push(row),
                        Ok(_) => {}
                        Err(e) if !rows.is_empty() && ranked.get(&id).is_some_and(|(_, alt)| alt.is_some()) => {
                            log::debug!("GameDB localized detail unavailable: {e:#}");
                            break;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            rows.sort_by_key(|row| (std::cmp::Reverse(ranked.get(&row.id).map_or(0, |(score, _)| *score)), row.id));
            let platforms = gate.platforms(ctx, rows.iter().any(|row| !row.platforms.is_empty()));
            Ok(Some(
                rows.into_iter()
                    .map(|row| {
                        let mut hit = row.candidate("", "", MatchedBy::SourceId, &platforms).hit();
                        hit.matched_by = None; // a search hit, not a match until selected
                        hit.alt_title = ranked
                            .remove(&row.id)
                            .and_then(|(_, alt)| alt)
                            .filter(|name| normalize_title(name) != normalize_title(&row.name));
                        hit
                    })
                    .collect(),
            ))
        })();
        as_lookup(result)
    }
}

#[cfg(test)]
mod overlay_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod tests;
