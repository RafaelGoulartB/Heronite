//! Fetching one game: what the sources found (`gather`) that is sure enough to save ([`decide`],
//! the rule of [`crate::confidence`]).

use std::collections::HashSet;

use anyhow::{bail, Result};
use heronite_data::cover_family::CoverFamilies;
use heronite_data::field_names::NameRules;
use heronite_data::library::metadata_key;
use heronite_data::models::{CollectionGameMetadata, MetadataSettings};
use heronite_data::settings::{ALL_FIELDS, METADATA_FIELDS};
use heronite_i18n::tr;
use indexmap::IndexMap;

use super::gather::{Asked, Gathered};
use super::{rom_titles, MetadataService, Offline, NO_DATA};
use crate::confidence::{judge, same_game, Guess, Verdict};
use crate::images::materialize_metadata_image;
use crate::launchbox;
use crate::merge::{clear_field, copy_field, merge_metadata, with_preferred_source, MergeArgs, MergeCandidate, CLEAR};
use crate::record::{self, SourceMatch};
use crate::review::ReviewReason;
use crate::sources::extra_fields::ROM_TITLE;
use crate::sources::{ids, is_field_on, is_on, SourceKind, SourceRegistry};
use crate::store::{as_runner, current_or_blank, get_game_metadata};
use crate::types::*;
use crate::util::now_iso;

/// An automatic fetch saved nothing: the sources were not sure which game
/// this is, and the game waits in the review queue. A diagnostic: the UI
/// words the [`ReviewReason`].
#[derive(Debug)]
pub struct SentToReview(pub ReviewReason);

impl std::fmt::Display for SentToReview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the sources are not sure which game this is ({:?}); it waits for review", self.0)
    }
}

impl std::error::Error for SentToReview {}

#[derive(Debug)]
pub(super) struct NoSourceAsked;

impl std::fmt::Display for NoSourceAsked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no metadata source was asked for this game")
    }
}

impl std::error::Error for NoSourceAsked {}

#[derive(Debug)]
pub(super) struct SourceUnreachable;

impl std::fmt::Display for SourceUnreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a metadata source that could have this game did not answer")
    }
}

impl std::error::Error for SourceUnreachable {}

/// The reason, when `err` is [`SentToReview`].
pub fn is_sent_to_review(err: &anyhow::Error) -> Option<ReviewReason> {
    err.downcast_ref::<SentToReview>().map(|s| s.0)
}

pub(super) struct Decision {
    pub(super) used: Vec<MetadataCandidate>,
    pub(super) review: Option<ReviewReason>,
}

/// [`judge`] over the candidates of details sources, anchored by the matches `current` has of
/// sources that did not answer this time: the sure ones.
pub(super) fn decide(
    candidates: &[MetadataCandidate],
    current: Option<&CollectionGameMetadata>,
    is_picture: &dyn Fn(&str) -> bool,
) -> Decision {
    let (pictures, details): (Vec<&MetadataCandidate>, Vec<&MetadataCandidate>) = candidates.iter().partition(|c| is_picture(&c.source));
    let guesses: Vec<Guess<'_>> = details
        .iter()
        .map(|c| Guess {
            matched_by: c.matched_by,
            title: c.match_name.as_deref(),
            year: c.match_year,
            evidence_family: matches!(c.source.as_str(), "igdb" | crate::gamedb::ID).then_some("igdb"),
        })
        .collect();
    let known: Vec<SourceMatch> = current
        .map(|md| {
            record::source_matches(md)
                .into_iter()
                .filter(|(source, m)| (m.is_sure() || m.matched_by.is_none()) && !candidates.iter().any(|c| &c.source == source))
                .map(|(_, m)| SourceMatch {
                    title: m.title.clone().or_else(|| md.title.clone()),
                    year: m.year.or_else(|| release_year(md.release_date.as_deref())),
                    ..m
                })
                .collect()
        })
        .unwrap_or_default();
    let anchors: Vec<Guess<'_>> = known
        .iter()
        .map(|m| Guess { matched_by: Some(MatchedBy::SourceId), title: m.title.as_deref(), year: m.year, evidence_family: None })
        .collect();
    match judge(&guesses, &anchors) {
        Verdict::Save(used) => {
            let used: Vec<&MetadataCandidate> = used.into_iter().map(|i| details[i]).collect();
            let known: Vec<(&str, Option<i32>)> = used
                .iter()
                .filter_map(|c| Some((c.match_name.as_deref()?, c.match_year)))
                .chain(anchors.iter().filter_map(|a| Some((a.title?, a.year))))
                .collect();
            let agrees = |c: &MetadataCandidate| {
                c.matched_by.is_none_or(MatchedBy::is_sure)
                    || c.match_name.as_deref().is_some_and(|name| known.iter().any(|(t, y)| same_game(name, c.match_year, t, *y)))
            };
            let pictures = pictures.into_iter().filter(|c| agrees(c));
            Decision { used: used.into_iter().chain(pictures).cloned().collect(), review: None }
        }
        Verdict::Review(reason) => Decision { used: Vec::new(), review: Some(reason) },
    }
}

pub(super) fn asks_details(fields: Option<&[String]>) -> bool {
    fields.is_none_or(|fields| fields.iter().any(|f| f == ROM_TITLE || METADATA_FIELDS.contains(&f.as_str())))
}

pub(super) fn mark_not_found(md: &mut CollectionGameMetadata, title: &str) {
    md.fetch_error = Some(NO_DATA.into());
    md.fetched_at = Some(now_iso());
    if record::no_match(md).is_some() && !record::marked_no_match(md, title) {
        record::clear_no_match(md);
    }
}

pub(super) fn is_picture_source(sources: &SourceRegistry, source: &str) -> bool {
    sources.get(source).is_some_and(|d| d.kind != SourceKind::Details)
}

pub(super) fn found(sources: &SourceRegistry, fields: Option<&[String]>, candidates: &[MetadataCandidate]) -> bool {
    if asks_details(fields) {
        candidates.iter().any(|c| !is_picture_source(sources, &c.source))
    } else {
        !candidates.is_empty()
    }
}

/// How `c` was found by its title, if it was. Refetching an earlier title guess by its saved ID
/// is not independent evidence.
fn title_match(c: &MetadataCandidate, current: Option<&CollectionGameMetadata>) -> Option<MatchedBy> {
    let title = |by: Option<MatchedBy>| by.filter(|by| matches!(by, MatchedBy::ExactTitle | MatchedBy::FuzzyTitle));
    title(c.matched_by).or_else(|| {
        let saved = current.filter(|_| c.matched_by == Some(MatchedBy::SourceId)).and_then(|md| record::source_match(md, &c.source))?;
        title(saved.matched_by).filter(|_| !saved.pinned)
    })
}

impl MetadataService {
    pub(super) fn fetch_fields(&self, args: &MetadataApplyArgs) -> Vec<String> {
        match &args.only_fields {
            Some(fields) => fields.clone(),
            None => {
                METADATA_FIELDS.iter().chain(CoverFamilies::load(&self.paths).kept_extra_fields().iter()).map(|f| f.to_string()).collect()
            }
        }
    }

    pub(super) fn usable(settings: &MetadataSettings, candidates: &[MetadataCandidate]) -> Vec<(String, CollectionGameMetadata)> {
        candidates
            .iter()
            .filter(|c| is_on(settings, &c.source))
            .map(|c| {
                let mut md = c.metadata.clone();
                for field in ALL_FIELDS.iter().filter(|f| !is_field_on(settings, &c.source, f)) {
                    clear_field(&mut md, field);
                }
                (c.source.clone(), md)
            })
            .collect()
    }

    /// Whether an emulated game may take pictures from sources that do not know its platform, by
    /// its exact title: only while LaunchBox, which does, is off or not downloaded.
    pub(super) fn rom_art_by_exact_title(&self, sources: &SourceRegistry, settings: &MetadataSettings) -> bool {
        !is_on(settings, launchbox::SOURCE) || !sources.downloaded(&self.paths, launchbox::SOURCE)
    }

    fn game_orders(
        &self,
        sources: &SourceRegistry,
        args: &MetadataApplyArgs,
        current: Option<&CollectionGameMetadata>,
        candidates: &[MetadataCandidate],
        settings: &MetadataSettings,
    ) -> IndexMap<String, Vec<String>> {
        let leads = |c: &&MetadataCandidate| {
            c.matched_by.is_some_and(MatchedBy::is_sure) && sources.get(&c.source).is_some_and(|d| d.leads_for.is_some())
        };
        if !candidates.iter().any(|c| leads(&c)) {
            return sources.field_orders(settings);
        }
        let game = self.source_game(sources, args, current);
        let leaders: Vec<String> = candidates
            .iter()
            .filter(leads)
            .filter(|c| sources.get(&c.source).and_then(|d| d.leads_for.as_ref()).is_some_and(|a| a.matches(&game)))
            .map(|c| c.source.clone())
            .collect();
        let title_found: Vec<String> = candidates
            .iter()
            .filter(|c| title_match(c, current).is_some())
            .filter(|c| !leaders.contains(&c.source))
            .map(|c| c.source.clone())
            .collect();
        sources.field_orders_led(settings, &leaders, &title_found)
    }

    pub(super) fn propose(
        &self,
        sources: &SourceRegistry,
        args: &MetadataApplyArgs,
        current: Option<&CollectionGameMetadata>,
        candidates: &[MetadataCandidate],
    ) -> CollectionGameMetadata {
        self.propose_with(sources, args, current, candidates, None).0
    }

    /// [`Self::propose`], emptying the fields no candidate fills whose value `stale` says is
    /// stale ([`MergeArgs::stale`]).
    pub(super) fn propose_with(
        &self,
        sources: &SourceRegistry,
        args: &MetadataApplyArgs,
        current: Option<&CollectionGameMetadata>,
        candidates: &[MetadataCandidate],
        stale: Option<&dyn Fn(&str, &str) -> bool>,
    ) -> (CollectionGameMetadata, IndexMap<String, String>) {
        let has_picks = args.field_picks.as_ref().is_some_and(|p| !p.is_empty());
        let overwrite = args.overwrite_existing != Some(false);
        let preserve_manual = if has_picks { false } else { args.preserve_manual.unwrap_or(args.overwrite_existing == Some(false)) };
        let settings = self.metadata_settings();
        let titles = self.rom_titles(sources, &settings, args, current, candidates);
        if rom_titles::only(args.only_fields.as_deref()) {
            // A title-only update must not change links, pictures, or the
            // last full lookup, even if the provider returned a whole record.
            let mut proposed = current.cloned().unwrap_or_else(|| crate::util::blank_metadata(&args.app_name, &args.runner));
            let titles = titles.unwrap_or_default();
            rom_titles::apply(&mut proposed, args, &settings, &titles);
            // Confirming a match in review also pins that specific game.
            if let Some(pins) = &args.pins {
                let chosen: Vec<_> = candidates.iter().filter(|c| pins.get(&c.source).is_some_and(Option::is_some)).cloned().collect();
                record_matches(args, current, &chosen, &mut proposed);
            }
            return (proposed, titles);
        }
        let priority = with_preferred_source(&self.game_orders(sources, args, current, candidates, &settings), args.source.as_deref());
        let mut usable = Self::usable(&settings, candidates);
        // These catalogues search across platforms. Keep the pictures in the
        // preview, but only merge them for a known link, a pin or a field pick,
        // or for the exact title while LaunchBox cannot be asked.
        let emulated = std::cell::LazyCell::new(|| self.source_game(sources, args, current).emulated);
        let exact_titles = std::cell::LazyCell::new(|| self.rom_art_by_exact_title(sources, &settings));
        for c in candidates.iter().filter(|c| matches!(c.source.as_str(), ids::IGDB | "lutris" | ids::STEAMGRIDDB)) {
            let Some(by) = title_match(c, current) else { continue };
            let pin = args.pins.as_ref().and_then(|pins| pins.get(&c.source)).and_then(Option::as_ref);
            let pinned = pin.is_some_and(|id| Some(id) == c.match_id.as_ref());
            if pinned || !*emulated || (by == MatchedBy::ExactTitle && *exact_titles) {
                continue;
            }
            if let Some((_, md)) = usable.iter_mut().find(|(source, _)| *source == c.source) {
                for field in ArtKind::ALL.map(ArtKind::as_str) {
                    if args.field_picks.as_ref().and_then(|p| p.get(field)) != Some(&c.source) {
                        clear_field(md, field);
                    }
                }
            }
        }
        let series_pick = args.field_picks.as_ref().and_then(|p| p.get("series"));
        for (source, md) in &mut usable {
            if candidates.iter().any(|c| c.source == *source && c.series_needs_review) && series_pick != Some(source) {
                clear_field(md, "series");
            }
        }
        let merge_candidates: Vec<MergeCandidate<'_>> = usable.iter().map(|(source, md)| MergeCandidate { source, metadata: md }).collect();
        let mut fields = self.fetch_fields(args);
        for picked in args.field_picks.iter().flat_map(|p| p.keys()) {
            if ALL_FIELDS.contains(&picked.as_str()) && !fields.contains(picked) {
                fields.push(picked.clone());
            }
        }
        let mut proposed = merge_metadata(MergeArgs {
            app_name: &args.app_name,
            runner: &args.runner,
            current,
            candidates: &merge_candidates,
            priority: &priority,
            overwrite_existing: overwrite,
            preserve_manual,
            field_picks: args.field_picks.as_ref(),
            fields: Some(&fields),
            stale,
        });
        if let Some(titles) = &titles {
            // The ordinary merge seeds a missing title from the first
            // candidate, which for a ROM is often the scan name itself.
            copy_field(current, &mut proposed, ROM_TITLE);
            rom_titles::apply(&mut proposed, args, &settings, titles);
        }
        NameRules::load(&self.paths).apply_metadata(&mut proposed);
        if args.only_fields.is_some() {
            for field in METADATA_FIELDS.iter().filter(|f| !fields.iter().any(|c| c == *f)) {
                copy_field(current, &mut proposed, field);
            }
        }
        let named = |f: &str| args.locks.as_ref().is_some_and(|l| l.contains_key(f));
        for field in current.map(record::locked_fields).unwrap_or_default() {
            if (field == ROM_TITLE || ALL_FIELDS.contains(&field.as_str())) && !named(&field) {
                copy_field(current, &mut proposed, &field);
            }
        }
        for (field, locked) in args.locks.iter().flatten() {
            record::set_locked(&mut proposed, field, *locked);
        }
        if current.is_some_and(|c| record::no_match(c).is_some() && !record::marked_no_match(c, &args.title)) {
            record::clear_no_match(&mut proposed);
        }
        record_matches(args, current, candidates, &mut proposed);
        let own = std::cell::OnceCell::new();
        let own_steam = || *own.get_or_init(|| self.has_own_steam_id(sources, args));
        let linked = |source: &str| sources.get(source).is_some_and(|d| d.link_for.is_some());
        let unlinkable = |source: &str| sources.get(source).is_some_and(|d| d.searchable) && (source != record::STEAM || !own_steam());
        for (source, pin) in args.pins.iter().flatten() {
            if pin.is_none() && linked(source) && !candidates.iter().any(|c| &c.source == source) && unlinkable(source) {
                record::unlink(&mut proposed, source);
            }
        }
        for source in args.unlinks.iter().flatten().filter(|s| args.unlinking(s)) {
            if unlinkable(source) {
                record::unlink(&mut proposed, source);
            }
        }
        for source in record::not_on(&proposed) {
            if unlinkable(&source) {
                record::unlink(&mut proposed, &source);
            }
        }
        let year = release_year(proposed.release_date.as_deref());
        for source in sources.lookups().map(|s| s.descriptor()).filter(|d| d.link_for.is_some()).map(|d| d.id.as_str()) {
            let by_name = record::source_match(&proposed, source).filter(|m| !m.pinned && m.matched_by == Some(MatchedBy::ExactTitle));
            if by_name.is_some_and(|m| !crate::steam_name::match_is_current(&m, &args.title, year))
                && !candidates.iter().any(|c| c.source == source)
                && !own_steam()
            {
                record::drop_link(&mut proposed, source);
            }
        }
        let asked = args.only_fields.as_deref();
        if !(asks_details(asked) && found(sources, asked, candidates)) {
            proposed.fetched_at = current.and_then(|c| c.fetched_at.clone());
            proposed.fetch_error = current.and_then(|c| c.fetch_error.clone());
        }
        (proposed, titles.unwrap_or_default())
    }

    /// `previewGameMetadata`: what each provider returned and what the merge
    /// would store (what an automatic update saves: only the sure part, see
    /// [`crate::confidence`]). Nothing is written.
    pub fn preview_game_metadata(&self, args: &MetadataApplyArgs) -> Result<MetadataPreview> {
        self.preview(args).map(|(preview, _)| preview)
    }

    pub(super) fn preview(&self, args: &MetadataApplyArgs) -> Result<(MetadataPreview, Asked)> {
        let runner = as_runner(&args.runner).to_owned();
        let current = get_game_metadata(&self.paths, &runner, &args.app_name)?;
        let mut args = args.clone();
        args.runner = runner;
        let Gathered { candidates, offline, asked, mut states, sources, unreachable, .. } = self.gather(&args);
        let anchors = without_unlinked(&args, current.as_ref());
        let decision = self.decide_game(&sources, &args, &candidates, anchors.as_ref().or(current.as_ref()));
        for state in &mut states {
            if let SourceAnswer::Found { used, .. } = &mut state.answer {
                *used = decision.used.iter().any(|c| c.source == state.source);
            }
        }
        let (proposed, rom_titles) = self.propose_with(&sources, &args, current.as_ref(), &decision.used, None);
        let preview = MetadataPreview {
            rom_titles,
            app_name: args.app_name.clone(),
            locks: current.as_ref().map(record::locked_fields).unwrap_or_default(),
            current,
            proposed,
            candidates,
            igdb_configured: self.igdb_configured(),
            offline,
            sources: states,
            review: decision.review,
        };
        let used = !decision.used.is_empty();
        Ok((preview, Asked { any: asked, sources, unreachable, used }))
    }

    pub(super) fn persist_images(&self, md: CollectionGameMetadata, download: bool) -> CollectionGameMetadata {
        self.persist_chosen_images(md, download, &ArtKind::ALL)
    }

    pub(super) fn persist_chosen_images(
        &self,
        mut md: CollectionGameMetadata,
        download: bool,
        kinds: &[ArtKind],
    ) -> CollectionGameMetadata {
        for kind in kinds {
            let url = kind.of_record(&md).map(str::to_owned);
            *kind.of_record_mut(&mut md) =
                materialize_metadata_image(&self.paths, &self.http, &md.runner, &md.app_name, *kind, url.as_deref(), download);
        }
        md
    }

    /// `applyGameMetadata`: fetch, merge and store, by the rule of the module docs.
    pub fn apply_game_metadata(&self, args: &MetadataApplyArgs) -> Result<CollectionGameMetadata> {
        let (preview, asked) = self.preview(args)?;
        let runner = as_runner(&args.runner);
        if preview.offline {
            return Err(Offline.into());
        }
        if !asked.any {
            return Err(NoSourceAsked.into());
        }
        let fields = args.only_fields.as_deref();
        let download = || args.download_images.unwrap_or(self.metadata_settings().download_images);
        if !found(&asked.sources, fields, &preview.candidates) {
            if asked.missed(fields) {
                return Err(SourceUnreachable.into());
            }
            if !asks_details(fields) || rom_titles::only(fields) {
                bail!(NO_DATA);
            }
            let mut failed = if asked.used {
                self.persist_images(preview.proposed, download())
            } else {
                current_or_blank(&self.paths, runner, &args.app_name)?
            };
            mark_not_found(&mut failed, &args.title);
            return self.save_fetched(preview.current, failed).map(|(_, saved)| saved);
        }
        if let Some(reason) = preview.review {
            let mut entry = self.review_for(args, reason, &asked.sources, &preview.candidates);
            self.queue_review(&mut entry)?;
            return Err(SentToReview(reason).into());
        }
        let proposed = if rom_titles::only(fields) {
            if preview.rom_titles.is_empty() {
                bail!(NO_DATA);
            }
            preview.proposed
        } else {
            self.persist_images(preview.proposed, download())
        };
        let (_, saved) = self.save_fetched(preview.current, proposed)?;
        self.unqueue_after_fetch(&metadata_key(runner, &args.app_name), args)?;
        Ok(saved)
    }

    /// Stores what the user saw in `preview` without asking the providers again.
    pub fn apply_preview(&self, preview: &MetadataPreview, args: &MetadataApplyArgs) -> Result<CollectionGameMetadata> {
        if preview.offline {
            return Err(Offline.into());
        }
        if preview.candidates.is_empty() {
            bail!(tr!("No metadata sources returned data"));
        }
        let runner = as_runner(&args.runner).to_owned();
        let current = get_game_metadata(&self.paths, &runner, &args.app_name)?;
        let mut args = args.clone();
        args.runner = runner;
        let sources = self.sources();
        let anchors = without_unlinked(&args, current.as_ref());
        let decision = self.decide_game(&sources, &args, &preview.candidates, anchors.as_ref().or(current.as_ref()));
        let pinned: HashSet<&str> =
            args.pins.iter().flat_map(|p| p.iter().filter(|(_, id)| id.is_some()).map(|(s, _)| s.as_str())).collect();
        let picked: HashSet<&str> = args.field_picks.iter().flat_map(|p| p.values()).map(String::as_str).collect();
        let matched = |c: &MetadataCandidate| pinned.contains(c.source.as_str()) || decision.used.iter().any(|u| u.source == c.source);
        let used: Vec<MetadataCandidate> = preview
            .candidates
            .iter()
            .filter(|c| matched(c) || picked.contains(c.source.as_str()))
            .map(|c| if matched(c) { c.clone() } else { picked_only(c) })
            .collect();
        let mut proposed = self.propose(&sources, &args, current.as_ref(), &used);
        record::clear_no_match(&mut proposed);
        let download = args.download_images.unwrap_or(self.metadata_settings().download_images);
        let (_, saved) = self.save_fetched(current, self.persist_images(proposed, download))?;
        let cleared = args.field_picks.iter().flatten().filter(|(_, pick)| *pick == CLEAR).map(|(field, _)| field.as_str());
        self.remove_cleared_art(&saved, cleared);
        self.unqueue(&metadata_key(&args.runner, &args.app_name))?;
        Ok(saved)
    }
}

fn without_unlinked(args: &MetadataApplyArgs, current: Option<&CollectionGameMetadata>) -> Option<CollectionGameMetadata> {
    let mut unlinks = args.unlinks.iter().flatten().filter(|s| args.unlinking(s)).peekable();
    unlinks.peek()?;
    let mut md = current?.clone();
    for source in unlinks {
        record::drop_link(&mut md, source);
    }
    Some(md)
}

fn picked_only(c: &MetadataCandidate) -> MetadataCandidate {
    let mut c = c.clone();
    c.match_id = None;
    c.metadata.igdb_id = None;
    c.metadata.igdb_slug = None;
    c.metadata.lutris_slug = None;
    c.metadata.steam_app_id = None;
    c
}

fn record_matches(
    args: &MetadataApplyArgs,
    current: Option<&CollectionGameMetadata>,
    candidates: &[MetadataCandidate],
    proposed: &mut CollectionGameMetadata,
) {
    for c in candidates {
        let Some(id) = c.match_id.clone() else { continue };
        let before = current.and_then(|md| record::source_match(md, &c.source)).filter(|m| m.id == id);
        let pinned = match args.pins.as_ref().and_then(|p| p.get(&c.source)) {
            Some(pin) => pin.as_deref() == Some(id.as_str()),
            None => before.as_ref().is_some_and(|m| m.pinned),
        };
        let matched_by = match &before {
            Some(m) if c.matched_by == Some(MatchedBy::SourceId) && m.matched_by.is_some() => m.matched_by,
            _ => c.matched_by,
        };
        let m = SourceMatch { id, title: c.match_name.clone(), year: c.match_year, matched_by, pinned };
        record::set_source_match(proposed, &c.source, m, Some(&c.metadata));
    }
    // Filling what is missing keeps the languages there are, unless they are of another game.
    if args.overwrite_existing == Some(false) {
        if let Some(md) = current.filter(|md| md.supported_languages.is_some() && md.steam_app_id == proposed.steam_app_id) {
            proposed.supported_languages.clone_from(&md.supported_languages);
        }
    }
    for (source, pin) in args.pins.iter().flatten() {
        if pin.is_none() {
            record::unpin(proposed, source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::blank_metadata;

    fn guess(source: &str, title: &str, year: &str) -> MetadataCandidate {
        let mut md = blank_metadata("a", "sideload");
        md.title = Some(title.into());
        md.release_date = Some(year.into());
        MetadataCandidate::new(source, md, Some(MatchedBy::FuzzyTitle))
    }

    #[test]
    fn records_languages_only_for_the_linked_steam_candidate() {
        let args = MetadataApplyArgs { app_name: "a".into(), runner: "sideload".into(), ..Default::default() };
        use heronite_data::models::{SupportedLanguage, SupportedLanguages};
        let candidate = |id: &str, languages: Option<SupportedLanguages>| {
            let mut md = blank_metadata("a", "sideload");
            md.steam_app_id = Some(id.into());
            md.supported_languages = languages;
            MetadataCandidate::new(record::STEAM, md, Some(MatchedBy::SteamId)).with_id(Some(id.into()))
        };
        let languages =
            SupportedLanguages { known: vec![SupportedLanguage { id: "japanese".into(), full_audio: false }], incomplete: true };
        let mut proposed = blank_metadata("a", "sideload");
        record_matches(&args, None, &[candidate("42", Some(languages.clone()))], &mut proposed);
        assert_eq!(proposed.steam_app_id.as_deref(), Some("42"));
        assert_eq!(proposed.supported_languages, Some(languages.clone()));
        let roundtrip: CollectionGameMetadata = serde_json::from_value(serde_json::to_value(&proposed).unwrap()).unwrap();
        assert_eq!(roundtrip.supported_languages, Some(languages.clone()));
        let current = proposed.clone();
        record_matches(&args, Some(&current), &[candidate("42", None)], &mut proposed);
        assert_eq!(proposed.supported_languages, Some(languages.clone()), "a missing result does not disprove known support");
        let complete = SupportedLanguages { known: languages.known.clone(), incomplete: false };
        record_matches(&args, Some(&current), &[candidate("42", Some(complete.clone()))], &mut proposed);
        assert_eq!(proposed.supported_languages, Some(complete), "a complete refresh resolves incomplete data");
        record_matches(&args, Some(&current), &[candidate("43", None)], &mut proposed);
        assert!(proposed.supported_languages.is_none(), "another game cannot inherit language support");
        record_matches(&args, Some(&current), &[candidate("43", Some(languages))], &mut proposed);
        record::drop_link(&mut proposed, record::STEAM);
        assert!(proposed.supported_languages.is_none());
    }

    fn decide_details(candidates: &[MetadataCandidate], current: Option<&CollectionGameMetadata>) -> Decision {
        decide(candidates, current, &|s| s == "steamgriddb")
    }

    #[test]
    fn a_pictures_source_never_sends_a_game_to_review() {
        let picture = |title: &str, by: MatchedBy| {
            let mut c = guess("steamgriddb", title, "2011");
            c.matched_by = Some(by);
            c
        };
        let alone = decide_details(&[picture("Portal 2", MatchedBy::FuzzyTitle)], None);
        assert_eq!((alone.used.len(), alone.review), (0, None));
        assert_eq!(decide_details(&[picture("Portal 2", MatchedBy::SteamId)], None).used.len(), 1);
        let mut steam = guess("steam", "Portal 2", "2011");
        steam.matched_by = Some(MatchedBy::SteamId);
        let d = decide_details(&[steam.clone(), picture("Portal 2", MatchedBy::FuzzyTitle)], None);
        assert_eq!(d.used.iter().map(|c| c.source.as_str()).collect::<Vec<_>>(), ["steam", "steamgriddb"]);
        let d = decide_details(&[steam, picture("Portal Knights", MatchedBy::FuzzyTitle)], None);
        assert_eq!(d.used.len(), 1);
        let d = decide_details(&[guess("lutris", "Doom 64", "1997"), picture("Doom 64", MatchedBy::ExactTitle)], None);
        assert_eq!((d.used.len(), d.review), (0, Some(ReviewReason::LoneGuess)));
    }

    #[test]
    fn igdb_and_gamedb_guesses_need_independent_evidence() {
        let igdb = guess("igdb", "Doom", "1993");
        let gamedb = guess(crate::gamedb::ID, "Doom", "1993");
        let lutris = guess("lutris", "Doom", "1993");
        let steam = guess("steam", "Doom", "2016");
        let launchbox = guess("launchbox", "Doom", "2016");
        let used = |d: Decision| d.used.into_iter().map(|c| c.source).collect::<Vec<_>>();

        let only_catalogue = decide_details(&[igdb.clone(), gamedb.clone()], None);
        assert_eq!((only_catalogue.used.len(), only_catalogue.review), (0, Some(ReviewReason::LoneGuess)));
        let corroborated = decide_details(&[igdb.clone(), gamedb.clone(), lutris.clone()], None);
        assert_eq!(corroborated.review, None);
        assert_eq!(used(corroborated), ["igdb", "gamedb", "lutris"]);

        let tied = decide_details(&[igdb.clone(), gamedb.clone(), lutris, steam.clone(), launchbox.clone()], None);
        assert_eq!((tied.used.len(), tied.review), (0, Some(ReviewReason::SourcesDisagree)));
        let independent_majority = decide_details(&[igdb.clone(), gamedb.clone(), steam, launchbox], None);
        assert_eq!(independent_majority.review, None);
        assert_eq!(used(independent_majority), ["steam", "launchbox"]);

        let mut verified = gamedb;
        verified.matched_by = Some(MatchedBy::SteamId);
        let native = decide_details(&[igdb, verified], None);
        assert_eq!(native.review, None);
        assert_eq!(used(native), ["igdb", "gamedb"]);
    }
}
