//! Lazy LaunchBox index lookups for the prominent logo. Only the visible
//! games enter the bounded queue. Source files and textures use ImageStore.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{channel, Sender};
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::models::MetadataSettings;
use heronite_data::organize::{GameExtras, Organize};
use heronite_data::CollectionGame;
use heronite_images::ImageRef;
use heronite_metadata::sources::DownloadProgress;
use heronite_metadata::PhysicalMediaLookup;
use indexmap::IndexMap;

use super::CollectionView;
use crate::dialogs::metadata_update::hub::{hub, HubGlobal};
use crate::images::ImageStore;

const MAX_GAMES: usize = 96;
const QUEUE_SIZE: usize = 3;
const RECHECK_AFTER: Duration = Duration::from_secs(30);

struct Request {
    lookup: PhysicalMediaLookup,
    progress: Arc<DownloadProgress>,
}

struct Candidates {
    files: Arc<[ImageRef]>,
    online: bool,
    found_at: Instant,
}

struct Entry {
    lookup: PhysicalMediaLookup,
    pending: Option<Arc<DownloadProgress>>,
    result: Option<Candidates>,
}

// Dropping the cache on disable or console exit must also stop an
// already-running blocking lookup. Never cancel by shared source name.
impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(progress) = &self.pending {
            progress.cancel();
        }
    }
}

#[derive(Default)]
pub(super) struct MediaCache {
    entries: IndexMap<String, Entry>,
    tx: Option<Sender<Request>>,
    worker: Option<Task<()>>,
}

impl MediaCache {
    pub(super) fn enabled(&self) -> bool {
        self.tx.is_some()
    }

    fn invalidate_source(&mut self, source: Option<&str>) -> bool {
        if !self.enabled() || source != Some(heronite_metadata::launchbox::SOURCE) {
            return false;
        }
        self.entries.clear();
        true
    }

    fn queue(&mut self, lookup: &PhysicalMediaLookup) -> Option<Arc<DownloadProgress>> {
        let progress = Arc::new(DownloadProgress::new());
        self.tx.as_mut()?.try_send(Request { lookup: lookup.clone(), progress: progress.clone() }).ok()?;
        Some(progress)
    }

    fn get(&mut self, lookup: &PhysicalMediaLookup) -> Option<(Arc<[ImageRef]>, bool)> {
        let key = &lookup.game_key;
        if let Some(mut entry) = self.entries.shift_remove(key).filter(|entry| entry.lookup == *lookup) {
            if entry.pending.is_none() && entry.result.as_ref().is_none_or(|ready| ready.found_at.elapsed() >= RECHECK_AFTER) {
                entry.pending = self.queue(lookup);
            }
            let ready = entry.result.as_ref().map(|ready| (ready.files.clone(), ready.online));
            self.entries.insert(key.clone(), entry);
            return ready;
        }
        // A full queue gets another chance after the next result redraws.
        let progress = self.queue(lookup)?;
        if self.entries.len() == MAX_GAMES {
            self.entries.shift_remove_index(0);
        }
        self.entries.insert(key.clone(), Entry { lookup: lookup.clone(), pending: Some(progress), result: None });
        None
    }

    fn finish(&mut self, request: &Request, result: Candidates) {
        if let Some(entry) = self.entries.get_mut(&request.lookup.game_key) {
            if entry.pending.as_ref().is_some_and(|job| Arc::ptr_eq(job, &request.progress)) {
                entry.result = Some(result);
                entry.pending = None;
            }
        }
    }
}

/// Only the Collection knows the current profile. Raw import metadata may
/// still name a different system, or a native game may retain a ROM path.
fn lookup_for(
    game: &CollectionGame,
    extras: &GameExtras,
    settings: &MetadataSettings,
    lang: heronite_i18n::Lang,
) -> Option<PhysicalMediaLookup> {
    let organize = Organize { extras: Some(extras), ..Default::default() };
    let system = organize.system_id(game)?;
    PhysicalMediaLookup::new(game, system, settings, lang)
}

impl CollectionView {
    pub(super) fn sync_physical_media(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let enabled = enabled
            && self
                .lib
                .as_ref()
                .is_some_and(|l| heronite_data::source_prefs::is_on(&l.settings.metadata, heronite_metadata::launchbox::SOURCE));
        if !enabled {
            if self.console.media.enabled() {
                self.forget_physical_media();
            }
            return;
        }
        self.images.begin_physical_frame();
        if self.console.media.worker.is_some() {
            return;
        }
        if !cx.has_global::<HubGlobal>() {
            return;
        }
        let hub = hub(cx);
        let service = hub.read(cx).service.clone();
        let installed = hub.update(cx, |hub, cx| hub.watch_physical_upgrades(cx));
        let (tx, mut rx) = channel::<Request>(QUEUE_SIZE);
        self.console.media.tx = Some(tx);
        self.console.media.worker = Some(cx.spawn(async move |this, cx| {
            while let Some(request) = rx.next().await {
                if request.progress.cancelled() {
                    continue;
                }
                let service = service.clone();
                let installed = installed.clone();
                let (request, result) = cx
                    .background_spawn(async move {
                        let online = crate::services::downloads::has_network();
                        let urls = service.launchbox_physical_media_for(&request.lookup, online, request.progress.clone(), || {
                            let _ = installed.unbounded_send(());
                        });
                        let files = urls.into_iter().map(ImageRef::Url).collect();
                        (request, Candidates { files, online, found_at: Instant::now() })
                    })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        this.console.media.finish(&request, result);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// Reuse the worker when a database change invalidates cached candidates.
    pub(in crate::collection) fn refresh_physical_media(&mut self, source: Option<&str>) {
        if self.console.media.invalidate_source(source) {
            self.images.revalidate_physical_logos();
        }
    }

    fn forget_physical_media(&mut self) {
        self.console.media = MediaCache::default();
        self.images.clear_physical_logos();
    }
}

impl MediaCache {
    pub(super) fn physical_media(
        &mut self,
        game: &CollectionGame,
        extras: &GameExtras,
        settings: &MetadataSettings,
        images: &mut ImageStore,
    ) -> Option<(PhysicalMediaLookup, Option<(Arc<[ImageRef]>, bool)>)> {
        let lookup = lookup_for(game, extras, settings, heronite_i18n::current());
        if lookup.is_none() || self.entries.get(&game.key).is_some_and(|entry| Some(&entry.lookup) != lookup.as_ref()) {
            self.entries.shift_remove(&game.key);
            images.clear_physical_game(&game.key);
        }
        let lookup = lookup?;
        let result = self.get(&lookup);
        if result.as_ref().is_some_and(|(files, _)| files.is_empty()) {
            images.clear_physical_game(&game.key);
        }
        Some((lookup, result))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use futures::channel::mpsc::channel;
    use futures::StreamExt;
    use gpui_kit::SharedString;
    use heronite_data::models::MetadataSettings;
    use heronite_data::{json_store, source_prefs, AppPaths, CollectionGame, DataPaths, Library};
    use heronite_i18n::Lang;
    use heronite_images::{ImageRef, Variant};
    use heronite_metadata::PhysicalMediaLookup;
    use serde_json::json;

    use super::{Candidates, MediaCache, MAX_GAMES, QUEUE_SIZE, RECHECK_AFTER};
    use crate::images::ImageStore;

    const SYSTEM: &str = "nintendo_super_nes";

    fn fixture(paths: &DataPaths) -> Library {
        std::fs::create_dir_all(paths.sideload_library().parent().unwrap()).unwrap();
        let mut games = vec![json!({"runner":"sideload","app_name":"rom","title":"ROM","install":{}})];
        games.extend(
            ('B'..='Z').map(|title| json!({"runner":"sideload","app_name":title.to_string(),"title":title.to_string(),"install":{}})),
        );
        json_store::write(&paths.sideload_library(), &json!({"games":games})).unwrap();
        json_store::write(
            &paths.local_meta(),
            &json!({"games":{"rom":{"appName":"rom","runner":"sideload","title":"ROM","source":"emulator",
            "launchKind":"emulator","platformId":SYSTEM,"selectedRomPath":"/roms/ROM (Europe).sfc"}}}),
        )
        .unwrap();
        json_store::write(
            &paths.metadata(),
            &json!({"games":{"sideload:rom":{"appName":"rom","runner":"sideload",
            "sourceMatches":{"launchbox":{"id":"299","pinned":true}}}}}),
        )
        .unwrap();
        Library::load(paths).unwrap()
    }

    fn lookup(game: &CollectionGame) -> PhysicalMediaLookup {
        PhysicalMediaLookup::new(game, SYSTEM, &MetadataSettings::default(), Lang::En).unwrap()
    }

    fn candidates(files: Arc<[ImageRef]>, online: bool) -> Candidates {
        Candidates { files, online, found_at: Instant::now() }
    }

    #[test]
    fn resolved_color_profile_wins_over_the_raw_import_and_unresolved_games_stay_plain() {
        use heronite_data::organize::GameExtras;
        let dir = tempfile::tempdir().unwrap();
        let lib = fixture(&DataPaths::at(dir.path()));
        let mut game = lib.get("sideload_rom").unwrap().as_ref().clone();
        let mut extras = GameExtras::default();
        let mut settings = MetadataSettings::default();
        let resolve = |g: &CollectionGame, e: &GameExtras, s: &MetadataSettings| super::lookup_for(g, e, s, Lang::En);
        assert!(resolve(&game, &extras, &settings).is_none(), "the raw SNES id alone is insufficient");
        for id in ["", "other", "gbc", "custom-gbc"] {
            extras.system_ids.insert(game.key.clone(), id.into());
            assert!(resolve(&game, &extras, &settings).is_none(), "{id}");
        }
        let color = "nintendo_gameboycolor";
        extras.system_ids.insert(game.key.clone(), color.into());
        let actual = resolve(&game, &extras, &settings).unwrap();
        assert_eq!(Some(actual.clone()), PhysicalMediaLookup::new(&game, color, &settings, Lang::En));
        assert_ne!(actual, lookup(&game));
        source_prefs::set_on(&mut settings, "launchbox", false);
        assert!(resolve(&game, &extras, &settings).is_none());
        game.launch_kind = Some("executable".into());
        assert!(resolve(&game, &extras, &MetadataSettings::default()).is_none());
    }

    #[test]
    fn unrelated_scraper_writes_and_reloads_keep_the_visible_composite() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let mut lib = fixture(&paths);
        let key: SharedString = "sideload_rom".into();
        let logo_path = dir.path().join("logo.png");
        let cart_path = dir.path().join("cart.png");
        image::RgbaImage::from_pixel(80, 20, image::Rgba([250, 20, 80, 255])).save(&logo_path).unwrap();
        image::RgbaImage::from_fn(40, 40, |x, y| image::Rgba([0, 255, 0, if x > 0 && y > 0 { 255 } else { 0 }])).save(&cart_path).unwrap();
        let chain = [ImageRef::File(logo_path)];
        let media: Arc<[ImageRef]> = Arc::from([ImageRef::File(cart_path)]);
        let (tx, mut rx) = channel(QUEUE_SIZE);
        let mut cache = MediaCache { tx: Some(tx), ..Default::default() };
        let (mut images, mut loaded) = ImageStore::new(paths.images_cache_dir(), &AppPaths::for_data(&paths));
        let identity = lookup(lib.get(&key).unwrap());
        assert!(cache.get(&identity).is_none());
        let req = rx.try_recv().unwrap();
        cache.finish(&req, candidates(media.clone(), false));
        let ordinary: SharedString = "l:sideload_rom:180x64".into();
        let variant = Variant::Fit { ink: None };
        let size = (180, 64);
        images.get_or_request(&ordinary, || chain.to_vec(), size.0, size.1, variant, 1);
        images.on_loaded(futures::executor::block_on(loaded.next()).unwrap());
        let logo = images.get_or_request(&ordinary, || panic!("foreground reloaded"), size.0, size.1, variant, 1).unwrap();
        assert!(images.physical_logo(&key, &identity, Some(&logo), &chain, Some(&media), (size, size), variant, false).is_none());
        images.on_loaded(futures::executor::block_on(loaded.next()).unwrap());
        let ready = images.physical_logo(&key, &identity, Some(&logo), &chain, Some(&media), (size, size), variant, false).unwrap();

        // The scraper writes another title's record; the watcher then reloads
        // the entire collection and retries failed images, just as in reload().
        for title in 'B'..='Z' {
            heronite_metadata::store::upsert_game_metadata(
                &paths,
                serde_json::from_value(json!({
                    "appName":title.to_string(),"runner":"sideload","description":"scraped"
                }))
                .unwrap(),
            )
            .unwrap();
            images.clear_failed();
            let previous = lib.get(&key).unwrap().clone();
            lib = Library::load(&paths).unwrap();
            assert!(!Arc::ptr_eq(&previous, lib.get(&key).unwrap()));
            assert!(lib.get(&format!("sideload_{title}")).unwrap().metadata.is_some());
            let next = lookup(lib.get(&key).unwrap());
            assert_eq!(next, identity);
            let (files, online) = cache.get(&next).expect("candidate reuse");
            assert!(Arc::ptr_eq(&files, &media));
            let front = images.get_or_request(&ordinary, || panic!("foreground evicted by reload"), size.0, size.1, variant, 1).unwrap();
            assert!(Arc::ptr_eq(&front, &logo));
            let composite = images
                .physical_logo(&key, &next, Some(&front), &chain, Some(&files), (size, size), variant, online)
                .expect("composite must stay visible");
            assert!(Arc::ptr_eq(&composite, &ready));
            assert!(rx.try_recv().is_err() && loaded.try_recv().is_err(), "no redundant lookup or composition");
        }
    }

    #[test]
    fn scrolling_a_large_library_bounds_media_lookups_and_rejects_stale_results() {
        let dir = tempfile::tempdir().unwrap();
        let lib = fixture(&DataPaths::at(dir.path()));
        let mut game = lib.get("sideload_rom").unwrap().clone();
        let mut disabled = MediaCache::default();
        assert!(disabled.get(&lookup(&game)).is_none() && disabled.entries.is_empty());
        let (tx, mut rx) = channel(QUEUE_SIZE);
        let mut cache = MediaCache { tx: Some(tx), ..Default::default() };
        let mut completed = 0;
        for n in 0..20_000 {
            Arc::make_mut(&mut game).key = format!("sideload_{n}");
            assert!(cache.get(&lookup(&game)).is_none());
            if n % 10 == 0 {
                if let Ok(request) = rx.try_recv() {
                    cache.finish(&request, candidates(Arc::from([]), true));
                    completed += 1;
                }
            }
        }
        let mut queued = 0;
        while rx.try_recv().is_ok() {
            queued += 1;
        }
        assert_eq!(completed, 2_000);
        assert!(queued <= QUEUE_SIZE + 1);
        assert_eq!(cache.entries.len(), MAX_GAMES);

        Arc::make_mut(&mut game).key = "sideload_replaced".into();
        let original = lookup(&game);
        cache.get(&original);
        let stale = rx.try_recv().unwrap();
        let replacement = Arc::new((*game).clone());
        assert_eq!(lookup(&replacement), original);
        assert!(cache.get(&lookup(&replacement)).is_none() && rx.try_recv().is_err(), "equivalent Arc reuses pending lookup");

        let changed = PhysicalMediaLookup::new(&replacement, "nintendo_64", &MetadataSettings::default(), Lang::En).unwrap();
        cache.get(&changed);
        let other = rx.try_recv().unwrap();
        cache.get(&original);
        let current = rx.try_recv().unwrap();
        let result = || candidates(Arc::from([ImageRef::Url("https://example.test/cart.png".into())]), true);
        cache.finish(&stale, result());
        cache.finish(&other, result());
        assert!(cache.get(&original).is_none(), "even A-B-A rejects late results");
        cache.finish(&current, result());
        assert_eq!(cache.get(&original).unwrap().0.len(), 1);
        assert!(rx.try_recv().is_err(), "repeat draws reuse the resolved files");

        cache.entries.get_mut(&original.game_key).unwrap().result.as_mut().unwrap().found_at -= RECHECK_AFTER;
        assert!(cache.get(&original).is_some(), "retain candidates while rechecking");
        let refresh = rx.try_recv().unwrap();
        cache.finish(&refresh, Candidates { files: Arc::from([]), online: false, found_at: Instant::now() - RECHECK_AFTER });
        assert!(cache.get(&original).unwrap().0.is_empty());
        let retry = rx.try_recv().expect("retry an offline miss");
        assert!(cache.get(&original).unwrap().0.is_empty() && rx.try_recv().is_err());
        cache.finish(&retry, result());
        assert!(cache.get(&original).unwrap().1, "the resumed connection permits image downloads");
    }

    #[test]
    fn only_a_successful_launchbox_change_invalidates_physical_lookups() {
        let dir = tempfile::tempdir().unwrap();
        let lib = fixture(&DataPaths::at(dir.path()));
        let game = lookup(lib.get("sideload_rom").unwrap());
        let (tx, mut rx) = channel(QUEUE_SIZE);
        let mut cache = MediaCache { tx: Some(tx), ..Default::default() };
        cache.get(&game);
        let running = rx.try_recv().unwrap();
        assert!(!cache.invalidate_source(Some("other")));
        assert!(!cache.invalidate_source(None));
        cache.get(&game);
        assert!(!running.progress.cancelled());
        assert!(rx.try_recv().is_err(), "no duplicate lookup");

        assert!(cache.invalidate_source(Some(heronite_metadata::launchbox::SOURCE)));
        assert!(running.progress.cancelled());
        cache.get(&game);
        assert!(!rx.try_recv().unwrap().progress.cancelled());
    }

    #[test]
    fn dropping_media_cancels_only_its_queued_and_running_lookups() {
        let dir = tempfile::tempdir().unwrap();
        let lib = fixture(&DataPaths::at(dir.path()));
        let first = lookup(lib.get("sideload_rom").unwrap());
        let mut second = first.clone();
        second.game_key.push_str("_other");
        let start = || {
            let (tx, rx) = channel(QUEUE_SIZE);
            (MediaCache { tx: Some(tx), ..Default::default() }, rx)
        };
        let (mut cache, mut rx) = start();
        cache.get(&first);
        let running = rx.try_recv().unwrap();
        cache.get(&second);
        drop(cache); // disabling or leaving console mode drops the cache
        assert!(running.progress.cancelled());
        assert!(rx.try_recv().unwrap().progress.cancelled());

        let (mut cache, mut rx) = start();
        cache.get(&first);
        let fresh = rx.try_recv().unwrap();
        assert!(!fresh.progress.cancelled());
        cache.finish(&running, candidates(Arc::from([]), false));
        assert!(cache.get(&first).is_none(), "a late reply cannot satisfy a new session");
        cache.finish(&fresh, candidates(Arc::from([]), true));
        assert!(cache.get(&first).unwrap().1);
        drop(cache);
        assert!(!fresh.progress.cancelled(), "completed requests are no longer owned");
    }

    #[test]
    fn lookup_identity_tracks_match_eligibility_rom_language_and_region() {
        let dir = tempfile::tempdir().unwrap();
        let lib = fixture(&DataPaths::at(dir.path()));
        let mut game = lib.get("sideload_rom").unwrap().as_ref().clone();
        let original = lookup(&game);
        let mut settings = MetadataSettings::default();
        let identify = |game: &CollectionGame, settings: &MetadataSettings, lang| PhysicalMediaLookup::new(game, SYSTEM, settings, lang);
        assert_ne!(identify(&game, &settings, Lang::Fr).unwrap(), original);
        source_prefs::set_option(&mut settings, "launchbox", "boxRegion", Some(json!("Japan")));
        assert_ne!(identify(&game, &settings, Lang::En).unwrap(), original);
        source_prefs::set_on(&mut settings, "launchbox", false);
        assert!(identify(&game, &settings, Lang::En).is_none());
        Arc::make_mut(game.meta.as_mut().unwrap()).selected_rom_path = Some("/roms/ROM (Japan).sfc".into());
        assert_ne!(lookup(&game), original);
        let rom_changed = lookup(&game);
        let md = Arc::make_mut(game.metadata.as_mut().unwrap());
        heronite_metadata::record::set_source_match(
            md,
            "launchbox",
            heronite_metadata::SourceMatch { id: "300".into(), pinned: true, ..Default::default() },
            None,
        );
        assert_ne!(lookup(&game), rom_changed);
        let mut unlinked = game.clone();
        Arc::make_mut(unlinked.metadata.as_mut().unwrap()).extra.insert("notOn".into(), json!(["launchbox"]));
        assert!(identify(&unlinked, &MetadataSettings::default(), Lang::En).is_none());
        let md = Arc::make_mut(game.metadata.as_mut().unwrap());
        heronite_metadata::record::set_source_match(
            md,
            "launchbox",
            heronite_metadata::SourceMatch { id: "300".into(), ..Default::default() },
            None,
        );
        assert!(identify(&game, &MetadataSettings::default(), Lang::En).is_none());
    }
}
