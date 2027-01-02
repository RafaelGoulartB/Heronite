//! Asking the sources about one game ([`MetadataService::gather`]): which are asked (on, chosen,
//! for this game, and for a fallback source, needed).

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::SystemTime;

use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, LocalMetaFile, MetadataSettings};
use heronite_data::steam_tags::SteamTagsFile;
use indexmap::IndexMap;

use super::fetch::{asks_details, is_picture_source};
use super::{rom_titles, MetadataService};
use crate::confidence::YEAR_SLACK;
use crate::record;
use crate::sources::{
    is_on, GameKind, MetadataSource, Needs, SourceContext, SourceDescriptor, SourceGame, SourceKind, SourceRegistry, STORE,
};
use crate::steam;
use crate::store::{as_runner, get_game_metadata};
use crate::types::*;

pub(super) struct Gathered {
    pub(super) candidates: Vec<MetadataCandidate>,
    pub(super) offline: bool,
    pub(super) asked: bool,
    pub(super) states: Vec<SourceState>,
    pub(super) sources: Arc<SourceRegistry>,
    /// The online sources asked that did not answer (offline, or throttled).
    pub(super) unreachable: Vec<String>,
    /// The sources that are not this game's: the user unlinked it from them, they are not for its
    /// kind of game (or the option that made them so is off), or the game they found is of
    /// another year. Not one that only has no link now: nobody said it has the wrong game.
    pub(super) unrelated: Vec<String>,
}

impl Gathered {
    pub(super) fn missed(&self, fields: Option<&[String]>) -> bool {
        missed(&self.sources, &self.unreachable, fields)
    }

    /// Whether the game is not `was`, the one `source` was taken to have: `source` is off or not
    /// this game's, or it found another game, one of `used` or not. A source that did not find it
    /// or could not say denies nothing.
    pub(super) fn denies(&self, settings: &MetadataSettings, source: &str, was: Option<&str>, used: &[MetadataCandidate]) -> bool {
        if let Some(now) = used.iter().find(|c| c.source == source).filter(|_| is_on(settings, source)) {
            return was.zip(now.match_id.as_deref()).is_some_and(|(was, now)| was != now);
        }
        !is_on(settings, source) || self.unrelated.iter().any(|s| s == source) || self.candidates.iter().any(|c| c.source == source)
    }
}

pub(super) struct Asked {
    pub(super) any: bool,
    pub(super) sources: Arc<SourceRegistry>,
    pub(super) unreachable: Vec<String>,
    pub(super) used: bool,
}

impl Asked {
    pub(super) fn missed(&self, fields: Option<&[String]>) -> bool {
        missed(&self.sources, &self.unreachable, fields)
    }
}

fn missed(sources: &SourceRegistry, unreachable: &[String], fields: Option<&[String]>) -> bool {
    let details = asks_details(fields);
    unreachable.iter().any(|id| !details || !is_picture_source(sources, id))
}

pub(super) type SteamTagsCache = parking_lot::Mutex<Option<(Option<SystemTime>, Arc<SteamTagsFile>)>>;
pub(super) type LibraryCache<T> = parking_lot::Mutex<Option<(Option<(SystemTime, u64)>, Arc<T>)>>;

/// The overlay and Heroic title overrides may each contain thousands of
/// games. Read each file once per batch unless it changes on disk.
pub(super) fn library_file<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, cache: &LibraryCache<T>) -> Option<Arc<T>> {
    let stamp = std::fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    let mut cache = cache.lock();
    if let Some((saved, file)) = cache.as_ref() {
        if *saved == stamp {
            return Some(file.clone());
        }
    }
    let file = Arc::new(json_store::read::<T>(path).ok()?);
    *cache = Some((stamp, file.clone()));
    Some(file)
}

/// The games of each source the lookups must use: the record's pinned
/// ones, changed by the arguments' `pins` and `unlinks`.
fn pins(args: &MetadataApplyArgs, current: Option<&CollectionGameMetadata>) -> IndexMap<String, String> {
    let mut pins = current.map(record::pinned_ids).unwrap_or_default();
    for (source, pin) in args.pins.iter().flatten() {
        match pin.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => pins.insert(source.clone(), id.to_owned()),
            None => pins.shift_remove(source),
        };
    }
    pins.retain(|source, _| !args.unlinking(source));
    pins
}

/// How one source is asked, or why it is not.
enum Plan<'a> {
    Ask(Option<&'a str>),
    Later,
    Not(NotAsked),
}

fn kind_in(kind: &GameKind, md: &CollectionGameMetadata) -> bool {
    kind.said_by(md.genres.iter().chain(&md.themes))
}

impl MetadataService {
    fn picture_fields(sources: &SourceRegistry, d: &SourceDescriptor, fields: &[String], settings: &MetadataSettings) -> Vec<String> {
        fields.iter().filter(|f| d.provides(f) && sources.field_order(settings, f).contains(&d.id)).cloned().collect()
    }

    pub(super) fn local_meta_file(&self) -> Option<Arc<LocalMetaFile>> {
        library_file(&self.paths.local_meta(), &self.local_meta)
    }

    pub(super) fn source_game(
        &self,
        sources: &SourceRegistry,
        args: &MetadataApplyArgs,
        current: Option<&CollectionGameMetadata>,
    ) -> SourceGame {
        let has_steam_id = args.steam_app_id.as_deref().is_some_and(|s| !s.is_empty());
        let file = (!has_steam_id || sources.needs_overlay()).then(|| self.local_meta_file()).flatten();
        let overlay = file.as_deref().and_then(|f| f.games.get(&args.app_name));
        let mut game = SourceGame::new(args, overlay, current.map_or(&[], |md| md.platforms.as_slice()));
        game.year = current.and_then(|md| release_year(md.release_date.as_deref()));
        game
    }

    /// Whether the game has a Steam id of its own: its library entry's, or the arguments' that
    /// are not the one of a Steam copy it joined (a link made by hand to a game the user also
    /// owns on Steam must stay unlinkable).
    pub(super) fn has_own_steam_id(&self, sources: &SourceRegistry, args: &MetadataApplyArgs) -> bool {
        let mut bare = args.clone();
        bare.steam_app_id = None;
        self.source_game(sources, &bare, None).steam_app_id.is_some()
    }

    fn steam_tag_names(&self, steam_app_id: &str) -> Vec<String> {
        let path = self.paths.steam_tags();
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let file = {
            let mut cache = self.steam_tags.lock();
            match cache.as_ref() {
                Some((at, file)) if *at == modified => file.clone(),
                _ => {
                    let file = Arc::new(SteamTagsFile::load(&self.paths));
                    *cache = Some((modified, file.clone()));
                    file
                }
            }
        };
        let Some(app) = file.apps.get(steam_app_id) else { return Vec::new() };
        app.tags.iter().flat_map(|t| file.names.values().filter_map(move |n| n.names.get(&t.tagid).cloned())).collect()
    }

    /// Asks the sources. A source with a pinned game is asked for that game
    /// (whatever its audience); IGDB and Lutris otherwise start from the id
    /// the record has, unless the arguments unpin them, and a fallback
    /// source from the match the record has.
    pub(super) fn gather(&self, game: &MetadataApplyArgs) -> Gathered {
        let registry = self.sources();
        let sources = registry.as_ref();
        let current = get_game_metadata(&self.paths, as_runner(&game.runner), &game.app_name).ok().flatten();
        let pins = pins(game, current.as_ref());
        let unpinned = |source: &str| game.pins.as_ref().is_some_and(|p| p.get(source).is_some_and(Option::is_none));
        let keeps = |source: &str| !unpinned(source) && !game.unlinking(source);
        let mut with_ids = game.clone();
        with_ids.igdb_id =
            game.igdb_id.or_else(|| current.as_ref().and_then(|c| c.igdb_id).map(|n| n.get() as i64).filter(|_| keeps("igdb")));
        with_ids.lutris_slug =
            game.lutris_slug.clone().or_else(|| current.as_ref().and_then(|c| c.lutris_slug.clone()).filter(|_| keeps("lutris")));
        let mut game_view = self.source_game(sources, &with_ids, current.as_ref());
        // Whether the game is not on `source` (unlinked from it, here or before): it is not asked
        // until one of its games is pinned.
        let own_steam = std::cell::OnceCell::new();
        let own = || *own_steam.get_or_init(|| self.has_own_steam_id(sources, game));
        let said_not_on = |source: &str| {
            (game.unlinking(source) || current.as_ref().is_some_and(|md| record::is_not_on(md, source)))
                && (source != record::STEAM || !own())
        };
        if said_not_on(record::STEAM) {
            game_view.steam_app_id = None;
        }
        if said_not_on("igdb") {
            game_view.igdb_id = None;
        }
        if let Some(pin) = pins.get("igdb") {
            game_view.igdb_id = pin.parse().ok();
        }
        let game_view = game_view;
        let mut ctx = SourceContext::new(&self.paths, &self.http);
        let fields = self.fetch_fields(game);
        // Idle maintenance goes through the same gather as explicit updates.
        ctx.resolve_gamedb_series = !self.filling.load(Ordering::SeqCst)
            && fields.iter().any(|f| f == "series")
            && !current.as_ref().is_some_and(|md| record::is_by_hand(md, "series"))
            && crate::sources::is_field_on(ctx.settings(), crate::gamedb::ID, "series");
        let settings = ctx.settings();
        let views: Vec<Option<SourceGame>> = sources
            .lookups()
            .map(|source| {
                let d = source.descriptor();
                (d.kind == SourceKind::Pictures)
                    .then(|| SourceGame { fields: Some(Self::picture_fields(sources, d, &fields, settings)), ..game_view.clone() })
            })
            .collect();
        let stored: IndexMap<String, String> = current
            .as_ref()
            .map(record::source_matches)
            .unwrap_or_default()
            .into_iter()
            .filter(|(source, _)| sources.get(source).is_some_and(SourceDescriptor::is_fallback) && !unpinned(source))
            .map(|(source, m)| (source, m.id))
            .collect();
        let record_year = current.as_ref().and_then(|md| release_year(md.release_date.as_deref()));
        let remembered: IndexMap<String, String> = current
            .as_ref()
            .map(record::source_matches)
            .unwrap_or_default()
            .into_iter()
            .filter(|(source, m)| {
                !m.pinned
                    && m.matched_by == Some(MatchedBy::ExactTitle)
                    && sources.get(source).is_some_and(|d| d.link_for.is_some())
                    && !unpinned(source)
                    && crate::steam_name::match_is_current(m, &game.title, record_year)
            })
            .map(|(source, m)| (source, m.id))
            .collect();
        let mut steam_tags: Option<Vec<String>> = None;
        let plans: Vec<Plan<'_>> = sources
            .lookups()
            .zip(&views)
            .map(|(source, view)| {
                let d = source.descriptor();
                let game_view = view.as_ref().unwrap_or(&game_view);
                let pin = pins.get(&d.id).filter(|_| d.searchable).map(String::as_str);
                if !is_on(settings, &d.id) {
                    return Plan::Not(NotAsked::Off);
                }
                if !source.health().is_ok() {
                    return Plan::Not(NotAsked::Failing);
                }
                if !Self::wanted(d, game, game_view)
                    || (d.id == crate::gamedb::ID
                        && !fields.iter().any(|f| d.provides(f) && crate::sources::is_field_on(settings, &d.id, f)))
                {
                    return Plan::Not(NotAsked::NotChosen);
                }
                let linkable = d.searchable && d.link_for.as_ref().is_some_and(|a| a.matches(game_view));
                let not_on = d.searchable && (said_not_on(&d.id) || (linkable && unpinned(&d.id) && (d.id != record::STEAM || !own())));
                if pin.is_none() && (not_on || !sources.applies(&self.paths, settings, d, game_view)) {
                    return Plan::Not(if linkable || not_on { NotAsked::NotLinked } else { NotAsked::NotForThisGame });
                }
                // Never asked, not even for a pinned game, before the user downloads its database.
                if !sources.downloaded(&self.paths, &d.id) {
                    return Plan::Not(NotAsked::NeedsDownload);
                }
                if let Some(id) = remembered.get(&d.id).filter(|_| pin.is_none() && linkable && game_view.steam_app_id.is_none()) {
                    return Plan::Ask(Some(id));
                }
                if !d.is_fallback() || pin.is_some() {
                    return Plan::Ask(pin);
                }
                if let Some(id) = stored.get(&d.id) {
                    return Plan::Ask(Some(id));
                }
                let of_kind = d.game_kind.as_ref().is_some_and(|kind| {
                    current.as_ref().is_some_and(|md| kind_in(kind, md))
                        || game_view
                            .steam_app_id
                            .as_deref()
                            .is_some_and(|id| kind.said_by(steam_tags.get_or_insert_with(|| self.steam_tag_names(id)).iter()))
                });
                if of_kind || source.claims(game_view) || sources.names_fallback(&d.id, game.only_sources.as_deref()) {
                    Plan::Ask(None)
                } else {
                    Plan::Later
                }
            })
            .collect();
        let lookups: Vec<&dyn MetadataSource> = sources.lookups().collect();
        let view_of = |i: usize| views[i].as_ref().unwrap_or(&game_view);
        let first: Vec<(usize, Option<&str>)> =
            plans.iter().enumerate().filter_map(|(i, p)| if let Plan::Ask(pin) = p { Some((i, *pin)) } else { None }).collect();
        let mut answers: Vec<Option<Lookup<MetadataCandidate>>> = vec![None; lookups.len()];
        self.ask(&ctx, &lookups, &first, &view_of, &game.title, &mut answers);

        let later: Vec<usize> = plans.iter().enumerate().filter(|(_, p)| matches!(p, Plan::Later)).map(|(i, _)| i).collect();
        let mut called: HashSet<usize> = HashSet::new();
        if !later.is_empty() && !Self::all_unreachable(&lookups, &answers) {
            let found = |i: usize| match &answers[i] {
                Some(Lookup::Found(c)) => Some(c),
                _ => None,
            };
            let identified = (0..lookups.len()).any(|i| {
                let d = lookups[i].descriptor();
                d.kind == SourceKind::Details
                    && d.network
                    && !d.is_fallback()
                    && found(i).is_some_and(|c| c.matched_by.is_none_or(MatchedBy::is_sure))
            });
            for &i in &later {
                let kind = lookups[i].descriptor().game_kind.as_ref();
                let of_kind = kind.is_some_and(|k| (0..lookups.len()).filter_map(found).any(|c| kind_in(k, &c.metadata)));
                if !identified || of_kind {
                    called.insert(i);
                }
            }
            let second: Vec<(usize, Option<&str>)> = later.iter().filter(|i| called.contains(i)).map(|&i| (i, None)).collect();
            self.ask(&ctx, &lookups, &second, &view_of, &game.title, &mut answers);
        }

        let mut lookups_done: Vec<(&SourceDescriptor, Option<NotAsked>, Lookup<MetadataCandidate>)> = lookups
            .iter()
            .zip(plans)
            .zip(answers)
            .enumerate()
            .map(|(i, ((source, plan), answer))| {
                let why = match plan {
                    Plan::Not(why) => Some(why),
                    Plan::Later if !called.contains(&i) => Some(NotAsked::Fallback),
                    _ => None,
                };
                (source.descriptor(), why, answer.unwrap_or(Lookup::Skipped))
            })
            .collect();
        let mut unrelated: Vec<String> = lookups_done
            .iter()
            .filter(|(d, why, _)| match why {
                Some(NotAsked::NotForThisGame) => true,
                Some(NotAsked::NotLinked) => said_not_on(&d.id),
                _ => false,
            })
            .map(|(d, _, _)| d.id.clone())
            .collect();
        let year_of = |c: &MetadataCandidate| c.match_year.or_else(|| release_year(c.metadata.release_date.as_deref()));
        let others: Vec<i32> = lookups_done
            .iter()
            .filter(|(d, _, _)| d.kind == SourceKind::Details && d.link_for.is_none())
            .filter_map(|(_, _, l)| match l {
                Lookup::Found(c) if c.matched_by.is_none_or(MatchedBy::is_sure) => year_of(c),
                _ => None,
            })
            .collect();
        for (d, _, lookup) in &mut lookups_done {
            if d.link_for.is_none() || pins.contains_key(&d.id) {
                continue;
            }
            let Lookup::Found(c) = lookup else { continue };
            if c.matched_by != Some(MatchedBy::SteamId) && year_of(c).is_some_and(|y| others.iter().any(|o| (o - y).abs() > YEAR_SLACK)) {
                *lookup = Lookup::NotFound;
                unrelated.push(d.id.clone());
            }
        }
        if !settings.allow_adult_covers {
            for (_, _, lookup) in &mut lookups_done {
                if let Lookup::Found(c) = lookup {
                    c.drop_adult();
                }
            }
        }
        let mut asked = lookups_done.iter().filter(|(s, _, l)| s.network && !matches!(l, Lookup::Skipped)).peekable();
        let offline = asked.peek().is_some() && asked.all(|(_, _, l)| matches!(l, Lookup::Unreachable));
        let any_asked = lookups_done.iter().any(|(_, _, l)| !matches!(l, Lookup::Skipped));
        let unreachable =
            lookups_done.iter().filter(|(d, _, l)| d.network && matches!(l, Lookup::Unreachable)).map(|(d, _, _)| d.id.clone()).collect();
        let mut candidates = Vec::new();
        let mut states = Vec::new();
        for (d, why, lookup) in lookups_done {
            let answer = match lookup {
                Lookup::Found(mut c) => {
                    // The library entry of a Steam game has its pictures by guess.
                    if let Some(id) = game_view.steam_app_id.as_deref().filter(|_| d.id == STORE) {
                        steam::settle_pictures(&self.http, &self.steam, &mut c.metadata, id);
                    }
                    let answer = SourceAnswer::Found { hit: c.hit(), pinned: pins.contains_key(&d.id) && d.searchable, used: false };
                    candidates.push(c);
                    answer
                }
                Lookup::NotFound => SourceAnswer::NotFound,
                Lookup::Unreachable => SourceAnswer::Unreachable,
                Lookup::Skipped => SourceAnswer::NotAsked {
                    why: why.unwrap_or(match d.needs {
                        Needs::ApiKey | Needs::Account => NotAsked::NeedsKey,
                        Needs::Download => NotAsked::NeedsDownload,
                        Needs::Nothing => NotAsked::NotForThisGame,
                    }),
                },
            };
            // A source of pictures the user can pick a game in (SteamGridDB) has its row too, to
            // change or unlink its game, while the fields asked are some it fills (#527).
            let row =
                d.kind == SourceKind::Details || (d.searchable && !matches!(answer, SourceAnswer::NotAsked { why: NotAsked::NotChosen }));
            if row && (!d.hidden || matches!(answer, SourceAnswer::Found { .. })) {
                states.push(SourceState { source: d.id.clone(), answer });
            }
        }
        Gathered { candidates, offline, asked: any_asked, states, sources: registry.clone(), unreachable, unrelated }
    }

    fn ask<'a>(
        &self,
        ctx: &SourceContext<'_>,
        lookups: &[&dyn MetadataSource],
        which: &[(usize, Option<&str>)],
        view_of: &(dyn Fn(usize) -> &'a SourceGame + Sync),
        title: &str,
        answers: &mut [Option<Lookup<MetadataCandidate>>],
    ) {
        let done: Vec<(usize, Lookup<MetadataCandidate>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = which
                .iter()
                .map(|&(i, pin)| {
                    let source = lookups[i];
                    let view = view_of(i);
                    (
                        i,
                        scope.spawn(move || match pin {
                            Some(id) => source.lookup_id(ctx, view, id),
                            None => source.lookup(ctx, view),
                        }),
                    )
                })
                .collect();
            handles
                .into_iter()
                .map(|(i, h)| match h.join() {
                    Ok(l) => (i, l),
                    Err(_) => {
                        log::warn!("Metadata source {} failed for {title}: panicked", lookups[i].descriptor().id);
                        (i, Lookup::NotFound)
                    }
                })
                .collect()
        });
        for (i, answer) in done {
            answers[i] = Some(answer);
        }
    }

    fn all_unreachable(lookups: &[&dyn MetadataSource], answers: &[Option<Lookup<MetadataCandidate>>]) -> bool {
        let mut asked = lookups
            .iter()
            .zip(answers)
            .filter(|(s, a)| s.descriptor().network && a.as_ref().is_some_and(|a| !matches!(a, Lookup::Skipped)))
            .peekable();
        asked.peek().is_some() && asked.all(|(_, a)| matches!(a, Some(Lookup::Unreachable)))
    }

    fn wanted(d: &SourceDescriptor, args: &MetadataApplyArgs, view: &SourceGame) -> bool {
        let fields = match &view.fields {
            Some(fields) => !fields.is_empty(),
            None => args.only_fields.as_ref().is_none_or(|f| {
                f.iter().any(|field| {
                    if field == crate::sources::extra_fields::ROM_TITLE {
                        view.store.as_deref() == Some("emulator") && rom_titles::offers_title(d)
                    } else {
                        d.provides(field)
                    }
                })
            }),
        };
        args.only_sources.as_ref().is_none_or(|s| s.contains(&d.id)) && fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_that_did_not_answer_holds_the_mark_only_when_it_could_have_found_the_game() {
        let sources = SourceRegistry::for_tests_with_fallback();
        let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let pictures = ["coverSquare".to_string()];
        assert!(missed(&sources, &ids(&[crate::sources::TEST_FALLBACK]), None));
        assert!(!missed(&sources, &ids(&["steamgriddb", "libretro"]), None));
        assert!(!missed(&sources, &[], None));
        assert!(missed(&sources, &ids(&["steamgriddb"]), Some(&pictures)));
    }
}
