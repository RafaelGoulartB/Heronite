mod age_fill;
mod attention;
mod bulk;
mod capsule_fill;
mod counts;
mod families;
mod fetch;
mod gather;
mod job_run;
mod launchbox_art;
mod picture_sizes;
mod playnite_seed;
mod protondb_fill;
mod record_edits;
mod review;
mod source_settings;
mod store_media;
mod tag_fill;
mod undo;

pub use attention::Attention;
pub use bulk::AUTO_FILL_BATCH;
pub use families::FamilyLack;
pub use fetch::{is_sent_to_review, SentToReview};
pub use playnite_seed::{needs_playnite_fill, PLAYNITE_CORE_FIELDS, PLAYNITE_FILLED};
pub use review::{MatchUnavailable, Resolution, Resolved, SourceSearch};

const NO_DATA: &str = "No metadata sources returned data";

/// No online provider could be reached, so nothing was saved: the game stays
/// unfetched and the next fill or manual fetch tries again.
#[derive(Debug)]
pub struct Offline;

impl std::fmt::Display for Offline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", tr!("Could not reach the metadata services. Check your connection and try again."))
    }
}

impl std::error::Error for Offline {}

pub fn is_offline(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Offline>().is_some()
}

use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;

use anyhow::Result;
use heronite_data::models::{CollectionGameArt, CollectionGameMetadata, MetadataSettings};
use heronite_data::paths::DataPaths;
use heronite_i18n::tr;
use parking_lot::{Mutex, RwLock};

use crate::art;
use crate::edit;
use crate::hltb::{self, HltbClient, HltbLookup, HltbQuery, HowLongToBeat, SearchHit};
use crate::http::{Endpoints, Http};
use crate::igdb::{Igdb, IgdbCredentials};
use crate::providers::StoreLibraries;
use crate::sources::rows::TestResults;
use crate::sources::{self, ids, Shared, SourceRegistry};
use crate::steam::{self, SteamAppDetails, SteamState};
use crate::store::{as_runner, get_game_metadata};
use crate::types::*;
use crate::{covers, web_images};

pub struct MetadataService {
    pub paths: DataPaths,
    pub http: Http,
    igdb: Arc<Igdb>,
    steam: Arc<SteamState>,
    stores: Arc<StoreLibraries>,
    gamedb: Arc<crate::gamedb::GameDbState>,
    hltb: HltbClient,
    sources: RwLock<Arc<SourceRegistry>>,
    tests: TestResults,
    jobs: Mutex<bulk::Jobs>,
    stop_job: AtomicU64,
    /// Held by an Undo while it writes and by a job while it starts, so
    /// the two never overlap.
    undo_gate: Mutex<()>,
    filling: AtomicBool,
    rating_fill: AtomicBool,
    protondb_progress: Mutex<crate::protondb::ProtonDbProgress>,
    protondb_cancel: AtomicBool,
    review_revision: AtomicU64,
    steam_tags: gather::SteamTagsCache,
    local_meta: gather::LocalMetaCache,
    downloads: source_settings::Downloads,
    launchbox: Arc<crate::launchbox::LaunchBox>,
    sizes: picture_sizes::Sizes,
}

impl MetadataService {
    pub fn new(paths: DataPaths) -> Self {
        Self::with_endpoints(paths, Endpoints::default())
    }

    /// Custom base URLs (tests point them at a local server).
    pub fn with_endpoints(paths: DataPaths, endpoints: Endpoints) -> Self {
        let igdb = Arc::new(Igdb::new());
        let steam = Arc::new(SteamState::default());
        let stores = Arc::new(StoreLibraries::default());
        let gamedb = Arc::new(crate::gamedb::GameDbState::default());
        let launchbox = Arc::new(crate::launchbox::LaunchBox::new());
        let sources = SourceRegistry::builtin(Shared {
            igdb: igdb.clone(),
            steam: steam.clone(),
            stores: stores.clone(),
            launchbox: launchbox.clone(),
            gamedb: gamedb.clone(),
        });
        Self {
            paths,
            http: Http::new(endpoints),
            igdb,
            steam,
            stores,
            gamedb,
            hltb: HltbClient::new(),
            sources: RwLock::new(Arc::new(sources)),
            tests: TestResults::default(),
            jobs: Mutex::new(bulk::Jobs::default()),
            stop_job: AtomicU64::new(0),
            undo_gate: Mutex::new(()),
            filling: AtomicBool::new(false),
            rating_fill: AtomicBool::new(false),
            protondb_progress: Mutex::default(),
            protondb_cancel: AtomicBool::new(false),
            review_revision: AtomicU64::new(0),
            steam_tags: Default::default(),
            local_meta: Default::default(),
            downloads: Default::default(),
            launchbox,
            sizes: Default::default(),
        }
    }

    /// Releases large file/catalogue caches retained during bulk or idle passes
    /// so an idle app does not pin tens of megabytes of parsed JSON.
    pub fn clear_idle_caches(&self) {
        self.stores.clear();
        *self.steam_tags.lock() = None;
        *self.local_meta.lock() = None;
        self.gamedb.clear_cache();
    }

    /// True while a bulk job or idle fill pass is actively writing metadata.
    pub fn is_busy(&self) -> bool {
        use std::sync::atomic::Ordering;
        self.filling.load(Ordering::SeqCst) || self.rating_fill.load(Ordering::SeqCst) || tag_fill::running() || self.job_pending()
    }

    pub fn sources(&self) -> Arc<SourceRegistry> {
        self.sources.read().clone()
    }

    pub fn metadata_settings(&self) -> MetadataSettings {
        sources::load_metadata_settings(&self.paths)
    }

    fn credentials(&self) -> IgdbCredentials {
        let m = self.metadata_settings();
        IgdbCredentials::new(&m.igdb_client_id, &m.igdb_client_secret)
    }

    pub fn igdb_configured(&self) -> bool {
        self.credentials().configured()
    }

    pub fn test_igdb_credentials(&self) -> IgdbCredentialTest {
        self.igdb.test_credentials(&self.http, &self.credentials())
    }

    pub fn search_game_metadata(&self, title: &str) -> Vec<MetadataSearchHit> {
        self.igdb.search(&self.http, &self.credentials(), title)
    }

    pub fn get_game_metadata(&self, runner: &str, app_name: &str) -> Result<Option<CollectionGameMetadata>> {
        get_game_metadata(&self.paths, as_runner(runner), app_name)
    }

    pub fn update_game_details(&self, patch: &DetailsPatch) -> Result<DetailsResult> {
        edit::update_collection_game_details(&self.paths, patch)
    }

    pub fn set_art_from_file(&self, runner: &str, app_name: &str, kind: ArtKind, source_path: &str) -> Result<CollectionGameArt> {
        art::set_collection_game_art(&self.paths, runner, app_name, kind, source_path)
    }

    pub fn set_art_from_url(
        &self,
        runner: &str,
        app_name: &str,
        kind: ArtKind,
        image_url: &str,
        thumb_url: Option<&str>,
    ) -> Result<CollectionGameArt> {
        art::set_collection_game_art_from_url(&self.paths, &self.http, runner, app_name, kind, image_url, thumb_url)
    }

    pub fn reset_art(&self, runner: &str, app_name: &str, kind: ArtKind) -> Result<CollectionGameArt> {
        art::clear_collection_game_art(&self.paths, runner, app_name, kind)
    }

    /// `language` is a Heroic language code (e.g. `pt-BR`).
    pub fn steam_details(&self, steam_app_id: &str, language: Option<&str>) -> Option<SteamAppDetails> {
        steam::get_steam_app_details(&self.paths, &self.http, &self.steam, steam_app_id, language)
    }

    pub fn refresh_missing_local_covers(&self) -> Result<usize> {
        covers::refresh_missing_local_covers(&self.paths, &self.http)
    }

    pub fn search_web_images(&self, query: &str, transparent: bool) -> Result<Vec<WebImage>> {
        self.search_web_images_shaped(query, transparent, None)
    }

    pub fn search_web_images_shaped(&self, query: &str, transparent: bool, family: Option<CoverFamily>) -> Result<Vec<WebImage>> {
        if !self.source_on(ids::WEB_IMAGES) {
            return Ok(Vec::new());
        }
        web_images::search_web_images_shaped(&self.http, query, transparent, family)
    }

    /// Searches SteamGridDB (using matched/Steam ID hints when the query matches `game.title`)
    /// and web images in parallel, returning deduplicated results.
    pub fn search_game_images(&self, game: &MetadataApplyArgs, query: &str, kind: ArtKind, transparent: bool) -> Result<ArtImages> {
        self.search_art_images_of(Some(game), query, kind, transparent)
    }

    fn steamgrid_hint(&self, game: &MetadataApplyArgs) -> covers::SteamGridHint {
        let current = get_game_metadata(&self.paths, &game.runner, &game.app_name).ok().flatten();
        let sources = self.sources();
        let view = self.source_game(&sources, game, current.as_ref());
        let not_on_steam = current.as_ref().is_some_and(|md| crate::record::is_not_on(md, crate::record::STEAM));
        let steam_app_id = view.steam_app_id.filter(|_| !not_on_steam || self.has_own_steam_id(&sources, game));
        let steamgrid_id = current
            .as_ref()
            .and_then(|md| crate::record::source_match(md, ids::STEAMGRIDDB))
            .filter(|m| m.is_sure())
            .and_then(|m| m.id.parse().ok());
        covers::SteamGridHint { title: game.title.clone(), steam_app_id, steamgrid_id }
    }

    fn search_art_images_of(&self, game: Option<&MetadataApplyArgs>, query: &str, kind: ArtKind, transparent: bool) -> Result<ArtImages> {
        let key = if transparent && kind != ArtKind::Logo { None } else { covers::steamgrid_key_if_on(&self.paths) };
        let title = web_images::title_of_query(query);
        let hint = key.as_ref().and(game).map(|g| self.steamgrid_hint(g));
        let adult = key.is_some() && self.metadata_settings().allow_adult_covers;
        let (sgdb, web) = std::thread::scope(|s| {
            let sgdb = s.spawn(|| match key.as_deref() {
                Some(key) if !title.is_empty() => covers::steamgrid_images(&self.http, key, &title, hint.as_ref(), kind, adult)
                    .unwrap_or_else(|e| {
                        log::warn!("SteamGridDB image search failed for \"{title}\": {e:#}");
                        covers::SteamGridArt { partial: covers::is_passing(&e), ..Default::default() }
                    }),
                _ => covers::SteamGridArt::default(),
            });
            let web = self.search_web_images_shaped(query, transparent, kind.family());
            (sgdb.join().unwrap_or_default(), web)
        });
        let web = match web {
            Ok(list) => list,
            Err(e) if sgdb.images.is_empty() && !sgdb.partial => return Err(e),
            Err(_) => Vec::new(),
        };
        let mut seen: std::collections::HashSet<String> = sgdb.images.iter().map(|img| img.image_url.clone()).collect();
        let web = web.into_iter().filter(|img| seen.insert(img.image_url.clone())).collect();
        Ok(ArtImages { steamgrid: sgdb.images, steamgrid_partial: sgdb.partial, web, ..Default::default() })
    }

    pub fn how_long_to_beat(&self, title: &str, store_title: Option<&str>) -> Result<HltbLookup> {
        hltb::get_or_fetch_hltb(&self.paths, &self.http, &self.hltb, title, store_title)
    }

    pub fn how_long_to_beat_for(&self, query: &HltbQuery) -> Result<HltbLookup> {
        hltb::get_or_fetch_hltb_for(&self.paths, &self.http, &self.hltb, query)
    }

    pub fn refresh_how_long_to_beat(&self, query: &HltbQuery) -> Result<HltbLookup> {
        hltb::refresh_hltb(&self.paths, &self.http, &self.hltb, query)
    }

    pub fn search_how_long_to_beat(&self, title: &str) -> Result<Vec<SearchHit>> {
        self.hltb.search(&self.http, title)
    }

    pub fn set_how_long_to_beat_match(&self, title: &str, hit: Option<&SearchHit>) -> Result<Option<HowLongToBeat>> {
        hltb::set_hltb_match(&self.paths, &self.http, title, hit)
    }

    pub fn how_long_to_beat_choice(&self, title: &str) -> Option<hltb::HltbOverride> {
        hltb::override_for(&self.paths, title)
    }

    pub fn clear_how_long_to_beat_match(&self, title: &str) -> Result<()> {
        hltb::clear_hltb_match(&self.paths, title)
    }
}
