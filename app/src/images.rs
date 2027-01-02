use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use gpui_kit::{RenderImage, SharedString, Window};
use heronite_data::cover_family::CoverFamily;
use heronite_data::AppPaths;
use heronite_images::{Decoded, ImageError, Loader, LoaderConfig, Opts, Request, RequestKey, Variant};

mod fronts;
use fronts::Fronts;

/// A finished load and, for a measured front, the game and its source dimensions.
pub type Loaded = (SharedString, u64, Result<Arc<Decoded>, ImageError>, Option<(SharedString, Option<(u32, u32)>)>);

/// Converts the data layer's chain (which ends with the bundled placeholder marker) to the loader's.
pub fn to_chain(chain: &[heronite_data::ImageRef]) -> Vec<heronite_images::ImageRef> {
    chain
        .iter()
        .filter_map(|r| match r {
            heronite_data::ImageRef::File(p) => Some(heronite_images::ImageRef::File(p.clone())),
            heronite_data::ImageRef::Url(u) => Some(heronite_images::ImageRef::Url(u.clone())),
            heronite_data::ImageRef::Fallback => None,
        })
        .collect()
}

/// Computes a game's cover, stage and cover-family image chains on demand from
/// the loaded [`heronite_data::Library`] instead of pre-allocating URL vectors
/// for every game in the library.
#[derive(Clone, Default)]
pub struct ArtChains {
    lib: Option<Arc<heronite_data::Library>>,
    shots: Option<Arc<std::path::PathBuf>>,
}

impl ArtChains {
    pub fn new(lib: Arc<heronite_data::Library>) -> Self {
        let shots =
            (!lib.settings.screenshots.folder.is_empty()).then(|| Arc::new(std::path::PathBuf::from(&lib.settings.screenshots.folder)));
        Self { lib: Some(lib), shots }
    }

    pub fn clear(&mut self) {
        self.lib = None;
        self.shots = None;
    }

    pub fn same_as(&self, other: &Self) -> bool {
        match (&self.lib, &other.lib) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    fn ctx<'a>(&'a self, lib: &'a heronite_data::Library) -> heronite_data::ArtContext<'a> {
        heronite_data::ArtContext::new(&lib.paths, self.shots.as_deref().map(std::path::PathBuf::as_path))
    }

    pub fn cover(&self, key: &str) -> Vec<heronite_images::ImageRef> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let Some(g) = lib.get(key) else { return Vec::new() };
        to_chain(&heronite_data::art::card_cover(&self.ctx(lib), g))
    }

    pub fn stage(&self, key: &str) -> Vec<heronite_images::ImageRef> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let Some(g) = lib.get(key) else { return Vec::new() };
        to_chain(&heronite_data::art::stage_art(&self.ctx(lib), g))
    }

    pub fn has_stage(&self, key: &str) -> bool {
        let Some(lib) = self.lib.as_deref() else { return false };
        let Some(g) = lib.get(key) else { return false };
        heronite_data::art::has_stage_art(&self.ctx(lib), g)
    }

    /// A cover and its fallbacks, shared by the picture and its reflection.
    pub fn family(&self, family: CoverFamily, key: &str, cover_key: &str) -> Vec<heronite_images::ImageRef> {
        let tall = self.cover(cover_key);
        if family == CoverFamily::Tall {
            return tall;
        }
        let own = self.family_own(family, cover_key);
        let stage = if family == CoverFamily::Wide { self.stage(key) } else { Vec::new() };
        heronite_data::art::pick_family(family, &own, &stage, &tall).0
    }

    pub fn family_own(&self, family: CoverFamily, key: &str) -> Vec<heronite_images::ImageRef> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let Some(g) = lib.get(key) else { return Vec::new() };
        to_chain(&heronite_data::art::family_art(&self.ctx(lib), g, family))
    }

    /// A chosen square image wins over Steam, then fall back to the metadata image.
    pub fn list_icon(&self, key: &str, caches: &[std::path::PathBuf]) -> Vec<heronite_images::ImageRef> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let Some(game) = lib.get(key) else { return Vec::new() };
        let [custom, fetched] = heronite_data::art::family_art_sources(&self.ctx(lib), game, CoverFamily::Square);
        let mut chain = to_chain(custom.as_slice());
        if let Some(app) = game.tag_steam_id() {
            chain.extend(caches.iter().map(|dir| heronite_images::ImageRef::SteamIcon(dir.join(app))));
        }
        if fetched != custom {
            chain.extend(to_chain(fetched.as_slice()));
        }
        chain
    }

    /// Dedicated front covers only. A wide cover's usual chain can include a background.
    pub fn append_fronts(&self, key: &str, chain: &mut Vec<heronite_images::ImageRef>) {
        for family in [CoverFamily::Square, CoverFamily::Wide] {
            for picture in self.family_own(family, key) {
                if !chain.contains(&picture) {
                    chain.push(picture);
                }
            }
        }
    }

    pub fn has_family_own(&self, family: CoverFamily, key: &str) -> bool {
        let Some(lib) = self.lib.as_deref() else { return false };
        let Some(g) = lib.get(key) else { return false };
        heronite_data::art::has_family_art(&self.ctx(lib), g, family)
    }

    /// Cover chain for a `runner:appName` metadata key (`zoom` stored as `sideload`).
    pub fn cover_by_metadata_key(&self, metadata_key: &str) -> Vec<heronite_images::ImageRef> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let Some((runner, app_name)) = metadata_key.split_once(':') else { return Vec::new() };
        let key = format!("{runner}_{app_name}");
        let g = lib.get(&key).or_else(|| (runner == "sideload").then(|| lib.get(&format!("zoom_{app_name}"))).flatten());
        let Some(g) = g else { return Vec::new() };
        to_chain(&heronite_data::art::card_cover(&self.ctx(lib), g))
    }

    pub fn game_count(&self) -> usize {
        self.lib.as_ref().map_or(0, |l| l.games.len())
    }

    pub fn stage_keys(&self) -> Vec<SharedString> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let ctx = self.ctx(lib);
        lib.games.iter().filter(|g| heronite_data::art::has_stage_art(&ctx, g)).map(|g| g.key.clone().into()).collect()
    }
}

/// File Steam keeps a game's logo in, inside its library cache folder.
const STEAM_LOGO_FILE: &str = "logo.png";

/// The loader's chain of a game's logo sources.
pub fn logo_chain(sources: &[heronite_data::console_art::LogoSource]) -> Vec<heronite_images::ImageRef> {
    use heronite_data::console_art::LogoSource;
    sources
        .iter()
        .map(|s| match s {
            LogoSource::Url(u) => heronite_images::ImageRef::Url(u.clone()),
            LogoSource::File(p) => heronite_images::ImageRef::File(p.clone()),
            LogoSource::SteamCache(dir) => heronite_images::ImageRef::Find { dir: dir.clone(), name: STEAM_LOGO_FILE.into() },
        })
        .collect()
}

/// Pixel bytes the ready textures may hold, besides the window-sized kinds of [`KEEP_LATEST`].
const BUDGET_BYTES: usize = 48 << 20;

/// Window-sized kinds (stage, glass backdrop) keep only the current texture and the previous one (shown while the next loads), whatever the budget.
const KEEP_LATEST: [(&str, usize); 2] = [("s:", 2), ("g:", 2)];

/// A texture asked for this recently is on screen: neither limit drops it (it would be asked for again at once, loaded, and drop another one that is on screen too: pictures flickering between their fallback and themselves).
const IN_USE: Duration = Duration::from_millis(1500);

fn chain_hash(chain: &[heronite_images::ImageRef]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    chain.hash(&mut h);
    h.finish()
}

/// A texture of a [`KEEP_LATEST`] kind.
fn kept_by_count(id: &str) -> bool {
    KEEP_LATEST.iter().any(|(prefix, _)| id.starts_with(prefix))
}

pub struct ImageStore {
    loader: Loader,
    pub(crate) fronts: Fronts,
    tx: UnboundedSender<Loaded>,
    ready: HashMap<SharedString, (Arc<RenderImage>, usize)>,
    order: VecDeque<SharedString>,
    bytes: usize,
    /// Loads in flight, their generation and the loader's key: a result whose generation is no longer here was [`invalidate`](Self::invalidate)d and is dropped.
    pending: HashMap<SharedString, (u64, RequestKey)>,
    next_gen: u64,
    failed: HashSet<SharedString>,
    evicted: Vec<Arc<RenderImage>>,
    /// When each ready texture was last asked for.
    used: HashMap<SharedString, Instant>,
    /// A hash of the chain each tracked texture was loaded from.
    sources: HashMap<SharedString, u64>,
    /// Textures whose chain is compared again at their next request (the
    /// library reloaded: a custom cover reset or a file that appeared).
    recheck: HashSet<SharedString>,
}

impl ImageStore {
    pub fn new(images_cache: std::path::PathBuf, app: &AppPaths) -> (Self, UnboundedReceiver<Loaded>) {
        let opts = Opts { video_still: Some(heronite_media::stills::video_still), ..Opts::new(images_cache, Some(app.thumbs_dir())) };
        Self::with_opts(opts)
    }

    fn with_opts(opts: Opts) -> (Self, UnboundedReceiver<Loaded>) {
        let fronts = Fronts::new(opts.images_cache_dir.clone());
        let loader = Loader::new(LoaderConfig { threads: 3, opts });
        let (tx, rx) = unbounded();
        let store = Self {
            loader,
            fronts,
            tx,
            ready: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            pending: HashMap::new(),
            next_gen: 0,
            failed: HashSet::new(),
            evicted: Vec::new(),
            used: HashMap::new(),
            sources: HashMap::new(),
            recheck: HashSet::new(),
        };
        (store, rx)
    }

    /// Returns the texture if ready (and marks it recently used), otherwise queues the load once.
    pub fn get_or_request(
        &mut self,
        id: &SharedString,
        chain: impl FnOnce() -> Vec<heronite_images::ImageRef>,
        width: u32,
        height: u32,
        variant: Variant,
        priority: i32,
    ) -> Option<Arc<RenderImage>> {
        self.request(id, chain, width, height, variant, priority, None)
    }

    /// A compact row also needs the original proportions of the picture that loaded.
    pub(crate) fn request(
        &mut self,
        id: &SharedString,
        chain: impl FnOnce() -> Vec<heronite_images::ImageRef>,
        width: u32,
        height: u32,
        variant: Variant,
        priority: i32,
        front: Option<&SharedString>,
    ) -> Option<Arc<RenderImage>> {
        let mut chain = Some(chain);
        let mut fresh = None;
        if self.recheck.remove(id) {
            let next = (chain.take().expect("not taken yet"))();
            if self.sources.get(id) != Some(&chain_hash(&next)) {
                self.invalidate_matching(|k| k == id.as_ref());
            }
            fresh = Some(next);
        }
        if let Some((img, _)) = self.ready.get(id) {
            // A matching Whole texture can predate the switch to compact rows.
            if let Some(game) = front {
                let source = self.sources.get(id).copied();
                if self.fronts.measured(game, source).is_none() {
                    let s = img.size(0);
                    self.fronts.record(game.clone(), id.clone(), source, (s.width.0 as u32, s.height.0 as u32));
                }
            }
            self.used.insert(id.clone(), Instant::now());
            if self.order.back() != Some(id) {
                if let Some(pos) = self.order.iter().position(|k| k == id) {
                    self.order.remove(pos);
                }
                self.order.push_back(id.clone());
            }
            return Some(img.clone());
        }
        if self.pending.contains_key(id) || self.failed.contains(id) {
            return None;
        }
        let chain = match fresh {
            Some(chain) => chain,
            None => (chain.take().expect("not taken yet"))(),
        };
        self.sources.insert(id.clone(), chain_hash(&chain));
        if chain.is_empty() {
            self.failed.insert(id.clone());
            return None;
        }
        self.next_gen += 1;
        let generation = self.next_gen;
        log::debug!("image request {id}");
        let tx = self.tx.clone();
        let key = id.clone();
        let measure = front.map(|game| (game.clone(), self.fronts.cache.clone()));
        let req_key = self.loader.submit_with_source(Request { chain, width, height, variant, priority }, move |res, source| {
            let size = measure.zip(source).map(|((game, cache), source)| (game, fronts::original(source, &cache)));
            let _ = tx.unbounded_send((key, generation, res, size));
        });
        self.pending.insert(id.clone(), (generation, req_key));
        None
    }

    /// The texture if it is loaded (and marks it recently used); asks for nothing.
    pub fn loaded(&mut self, id: &SharedString) -> Option<Arc<RenderImage>> {
        let (img, _) = self.ready.get(id)?;
        self.used.insert(id.clone(), Instant::now());
        Some(img.clone())
    }

    /// Frees a texture made outside the store with the next evicted ones.
    pub fn retire(&mut self, img: Arc<RenderImage>) {
        self.evicted.push(img);
    }

    pub fn on_loaded(&mut self, (id, generation, res, front): Loaded) {
        log::debug!("image loaded {id}: {}", if res.is_ok() { "ok" } else { "err" });
        if self.pending.get(&id).map(|(g, _)| *g) != Some(generation) {
            return;
        }
        self.pending.remove(&id);
        match res {
            Ok(decoded) => {
                if let Some((game, original)) = front {
                    // A thumbnail may outlive the original. Keep a known measurement
                    // for the same source before using the rounded, fitted dimensions.
                    let source = self.sources.get(&id).copied();
                    let known = original.or_else(|| self.fronts.measured(&game, source));
                    let size = fronts::displayed_size(known, (decoded.width, decoded.height));
                    self.fronts.record(game, id.clone(), source, size);
                }
                let decoded = Decoded::from_shared(decoded);
                let size = decoded.byte_len();
                let frame = image::Frame::new(decoded.into_image_buffer());
                let img = Arc::new(RenderImage::new(smallvec::smallvec![frame]));
                if let Some((old, old_size)) = self.ready.insert(id.clone(), (img, size)) {
                    self.bytes -= old_size;
                    self.evicted.push(old);
                    self.order.retain(|k| k != &id);
                }
                self.bytes += size;
                self.used.insert(id.clone(), Instant::now());
                self.order.push_back(id);
                self.evict();
            }
            Err(err) => {
                log::debug!("image {id}: {err}");
                self.failed.insert(id);
            }
        }
    }

    fn remove(&mut self, id: &SharedString) {
        self.used.remove(id);
        if !self.pending.contains_key(id) && !self.failed.contains(id) {
            self.sources.remove(id);
            self.recheck.remove(id);
        }
        if let Some((img, size)) = self.ready.remove(id) {
            self.bytes -= size;
            self.evicted.push(img);
        }
    }

    /// Drops the oldest textures over [`KEEP_LATEST`], then the oldest of the others over [`BUDGET_BYTES`]; never one still on screen ([`IN_USE`]), and the newest one always stays.
    fn evict(&mut self) {
        let now = Instant::now();
        let in_use = |s: &Self, id: &SharedString| s.used.get(id).is_some_and(|t| now.duration_since(*t) < IN_USE);
        for (prefix, keep) in KEEP_LATEST {
            let of_kind: Vec<SharedString> = self.order.iter().filter(|k| k.starts_with(prefix)).cloned().collect();
            for id in of_kind.iter().take(of_kind.len().saturating_sub(keep)) {
                if in_use(self, id) {
                    continue;
                }
                self.remove(id);
                self.order.retain(|k| k != id);
            }
        }
        let size = |s: &Self, id: &SharedString| s.ready.get(id).map_or(0, |(_, n)| *n);
        let mut budgeted: usize = self.order.iter().filter(|k| !kept_by_count(k)).map(|k| size(self, k)).sum();
        while budgeted > BUDGET_BYTES {
            let others = self.order.iter().filter(|k| !kept_by_count(k)).count();
            let Some(at) = self.order.iter().position(|k| !kept_by_count(k) && !in_use(self, k)).filter(|_| others > 1) else { break };
            if let Some(old) = self.order.remove(at) {
                budgeted -= size(self, &old);
                self.remove(&old);
            }
        }
        log::debug!("image store: {} textures, {:.1} MB", self.order.len(), self.bytes as f64 / 1048576.);
    }

    /// Frees GPU atlas space of evicted textures (needs the window).
    pub fn drop_evicted(&mut self, window: &mut Window) {
        for img in self.evicted.drain(..) {
            let _ = window.drop_image(img);
        }
    }

    /// Takes every texture out of the store, ready and evicted, for the caller to free from the GPU atlas (when the store's owner goes away).
    pub fn drain_all(&mut self) -> Vec<Arc<RenderImage>> {
        self.order.clear();
        self.used.clear();
        self.sources.clear();
        self.recheck.clear();
        self.bytes = 0;
        let mut out: Vec<Arc<RenderImage>> = self.ready.drain().map(|(_, (img, _))| img).collect();
        out.append(&mut self.evicted);
        out
    }

    /// Drops the ready textures whose id starts with `prefix` (they are freed by the next [`drop_evicted`](Self::drop_evicted)): used when a whole kind of texture is switched off (stage art, glass backdrop).
    pub fn forget_prefix(&mut self, prefix: &str) {
        self.forget_matching(|id| id.starts_with(prefix));
    }

    /// [`forget_prefix`](Self::forget_prefix) for the ids `hit` says yes to.
    pub fn forget_matching(&mut self, hit: impl Fn(&str) -> bool) {
        let ids: Vec<SharedString> = self.ready.keys().filter(|k| hit(k)).cloned().collect();
        for id in ids {
            self.remove(&id);
            self.order.retain(|k| k != &id);
        }
    }

    /// Forgets every texture whose id starts with one of `prefixes`: ready, failed and in flight (its result is dropped, and a load not started yet is cancelled so it does not hold up the next ones), so the next request loads the image again.
    pub fn invalidate(&mut self, prefixes: &[String]) {
        self.invalidate_matching(|k| prefixes.iter().any(|p| k.starts_with(p.as_str())));
    }

    /// [`invalidate`](Self::invalidate) for the ids `hit` says yes to.
    fn invalidate_matching(&mut self, hit: impl Fn(&str) -> bool) {
        let hit = |k: &SharedString| hit(k.as_ref());
        self.fronts.invalidate(hit);
        let ids: Vec<SharedString> = self.ready.keys().filter(|k| hit(k)).cloned().collect();
        for id in &ids {
            self.remove(id);
        }
        self.used.retain(|k, _| !hit(k));
        self.order.retain(|k| !hit(k));
        self.failed.retain(|k| !hit(k));
        self.sources.retain(|k, _| !hit(k));
        self.recheck.retain(|k| !hit(k));
        let stale: Vec<RequestKey> = self.pending.iter().filter(|(k, _)| hit(k)).map(|(_, (_, key))| *key).collect();
        self.pending.retain(|k, _| !hit(k));
        for key in stale {
            // The same load another id still waits for goes on.
            if !self.pending.values().any(|(_, k)| *k == key) {
                self.loader.cancel(key);
            }
        }
    }

    /// The library reloaded: every texture compares the chain it is asked
    /// with next against the one it was loaded from, and loads again when
    /// they differ. Textures are keyed by game, not by image, so a reset
    /// custom cover keeps its id while its picture changes.
    pub fn recheck_sources(&mut self) {
        self.recheck = self.sources.keys().cloned().collect();
    }

    /// The hash of the chain the texture `id` was loaded from: the same for the
    /// same pictures, another one once they change.
    pub fn source(&self, id: &SharedString) -> Option<u64> {
        self.sources.get(id).copied()
    }

    /// Whether a picture is ready or has a source left to try. A layout may
    /// consult this without displaying the picture, so never queue a load.
    pub fn has_source(&self, id: &SharedString, chain: impl FnOnce() -> Vec<heronite_images::ImageRef>) -> bool {
        if self.sources.contains_key(id) && !self.recheck.contains(id) {
            return !self.is_failed(id);
        }
        // As in get_or_request, a changed chain gets a fresh try on reload.
        let next = chain();
        !next.is_empty() && (!self.is_failed(id) || self.source(id) != Some(chain_hash(&next)))
    }

    /// Every source of `id` failed: there is no image to wait for.
    pub fn is_failed(&self, id: &SharedString) -> bool {
        self.failed.contains(id)
    }

    /// Forgets the failed loads so they are tried again (e.g. after the library changed on disk).
    pub fn clear_failed(&mut self) {
        for id in std::mem::take(&mut self.failed) {
            if !self.ready.contains_key(&id) && !self.pending.contains_key(&id) {
                self.sources.remove(&id);
                self.recheck.remove(&id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use heronite_data::DataPaths;

    fn store(dir: &std::path::Path) -> (ImageStore, UnboundedReceiver<Loaded>) {
        ImageStore::new(dir.join("images-cache"), &AppPaths::for_data(&DataPaths::at(dir)))
    }

    fn request(s: &mut ImageStore, dir: &std::path::Path, id: &str) {
        let chain = vec![heronite_images::ImageRef::File(dir.join("missing.png"))];
        assert!(s.get_or_request(&id.into(), || chain, 10, 10, Variant::Cover, 1).is_none());
    }

    fn ready(s: &mut ImageStore, id: &str, bytes: usize) {
        let side = ((bytes / 4) as f64).sqrt() as u32;
        let decoded = Decoded { width: side, height: side, bgra: vec![0; (side * side * 4) as usize] };
        s.next_gen += 1;
        let generation = s.next_gen;
        s.pending.insert(id.into(), (generation, RequestKey(0)));
        s.on_loaded((id.into(), generation, Ok(Arc::new(decoded)), None));
        s.used.insert(id.into(), Instant::now() - IN_USE * 2);
    }

    #[test]
    fn compact_front_measures_the_winner_and_outlives_texture_eviction() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mut rx) = store(dir.path());
        let id = SharedString::from("c:g:40x36:whole");
        let game = SharedString::from("g");
        let broken = dir.path().join("bad.png");
        let good = dir.path().join("box.png");
        std::fs::write(&broken, b"not a picture").unwrap();
        image::RgbaImage::new(701, 499).save(&good).unwrap();
        let request = |s: &mut ImageStore| {
            s.request(
                &id,
                || vec![heronite_images::ImageRef::File(broken.clone()), heronite_images::ImageRef::File(good.clone())],
                40,
                36,
                Variant::Fit { ink: None },
                1,
                Some(&game),
            )
        };
        assert_eq!(s.fronts.size(&game), None);
        assert!(request(&mut s).is_none());
        assert!(request(&mut s).is_none());
        assert_eq!(s.pending.len(), 1);
        s.on_loaded(futures::executor::block_on(rx.next()).unwrap());
        assert_eq!(s.fronts.size(&game), Some((701, 499)));
        let revision = s.fronts.revision;
        assert!(request(&mut s).is_some());
        s.forget_prefix("c:g:");
        assert!(!s.ready.contains_key(&id));
        assert_eq!(s.fronts.size(&game), Some((701, 499)));
        assert!(request(&mut s).is_none());
        s.on_loaded(futures::executor::block_on(rx.next()).unwrap());
        assert_eq!(s.fronts.revision, revision);
        assert_eq!(s.fronts.size(&game), Some((701, 499)));
        s.invalidate(&["c:g:".into()]);
        assert_eq!(s.fronts.size(&game), None);
        assert_ne!(s.fronts.revision, revision);
    }

    #[test]
    fn a_cached_thumbnail_does_not_replace_a_known_exact_size() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("images");
        std::fs::create_dir(&cache).unwrap();
        let mut opts = Opts::new(cache.clone(), Some(dir.path().join("thumbs")));
        opts.allow_network = false;
        let (mut s, mut rx) = ImageStore::with_opts(opts);
        let url = "https://example.invalid/front.png";
        let file = heronite_images::cache_path(&cache, url);
        image::RgbaImage::new(401, 281).save_with_format(&file, image::ImageFormat::Png).unwrap();
        let game: SharedString = "warm".into();
        let id: SharedString = "c:warm:55x55:whole".into();
        for _ in 0..2 {
            let chain = || vec![heronite_images::ImageRef::Url(url.into())];
            assert!(s.request(&id, chain, 55, 55, Variant::Fit { ink: None }, 1, Some(&game)).is_none());
            s.on_loaded(futures::executor::block_on(rx.next()).unwrap());
            assert!(s.ready.contains_key(&id));
            assert_eq!(s.fronts.size(&game), Some((401, 281)));
            s.forget_prefix("c:warm:");
            if file.exists() {
                std::fs::remove_file(&file).unwrap();
            }
        }
        assert_eq!(s.fronts.revision, 1);
    }

    #[test]
    fn a_dedicated_front_stays_measured_while_the_primary_retries_at_a_new_scale() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mut rx) = store(dir.path());
        let path = dir.path().join("wide.png");
        image::RgbaImage::new(280, 200).save(&path).unwrap();
        let game = SharedString::from("wide-only");
        let size = Some((280, 200));
        for side in [40, 55] {
            let primary = format!("c:wide-only:{side}x{side}:whole").into();
            let family = format!("c:wide-only:{side}x{side}:families:whole").into();
            let variant = Variant::Fit { ink: None };
            let revision = s.fronts.revision;
            s.request(&primary, Vec::new, side, side, variant, 1, Some(&game));
            assert!(s.is_failed(&primary));
            let chain = || vec![heronite_images::ImageRef::File(path.clone())];
            s.request(&family, chain, side, side, variant, 1, Some(&game));
            if side == 55 {
                assert_eq!(s.fronts.size(&game), size);
                assert_eq!(s.fronts.revision, revision);
            }
            s.on_loaded(futures::executor::block_on(rx.next()).unwrap());
            assert_eq!(s.fronts.size(&game), size);
            s.forget_prefix("c:wide-only:");
        }
        assert_eq!(s.fronts.revision, 1);
    }

    #[test]
    fn failed_and_stale_front_requests_cannot_set_geometry() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mut rx) = store(dir.path());
        let id: SharedString = "c:k:32x32:whole".into();
        let game: SharedString = "k".into();
        let path = dir.path().join("front.png");
        let chain = || vec![heronite_images::ImageRef::File(path.clone())];
        let request = |s: &mut ImageStore| s.request(&id, chain, 32, 32, Variant::Fit { ink: None }, 1, Some(&game));
        std::fs::write(&path, b"broken").unwrap();
        assert!(request(&mut s).is_none());
        s.on_loaded(futures::executor::block_on(rx.next()).unwrap());
        assert!(s.is_failed(&id));
        assert_eq!(s.fronts.size(&game), None);
        s.invalidate(&["c:k:".into()]);
        image::RgbaImage::new(30, 40).save(&path).unwrap();
        assert!(request(&mut s).is_none());
        let old = futures::executor::block_on(rx.next()).unwrap();
        assert!(old.2.is_ok());
        s.invalidate(&["c:k:".into()]);
        image::RgbaImage::new(140, 100).save(&path).unwrap();
        assert!(request(&mut s).is_none());
        s.on_loaded(old);
        assert_eq!(s.fronts.size(&game), None);
        s.on_loaded(futures::executor::block_on(rx.next()).unwrap());
        assert_eq!(s.fronts.size(&game), Some((140, 100)));
        s.forget_prefix("c:k:");
        s.recheck_sources();
        assert!(s.request(&id, Vec::new, 32, 32, Variant::Fit { ink: None }, 1, Some(&game)).is_none());
        assert_eq!(s.fronts.measured(&game, s.source(&id)), None);
        s.fronts.missing(&game);
        assert_eq!(s.fronts.size(&game), None);
    }

    #[test]
    fn what_is_on_screen_is_never_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _rx) = store(dir.path());
        for id in ["s:a:art", "s:b:card", "s:c:cover"] {
            ready(&mut s, id, 1 << 20);
            s.used.insert(id.into(), Instant::now());
        }
        ready(&mut s, "s:d:art", 1 << 20);
        assert!(["s:a:art", "s:b:card", "s:c:cover"].iter().all(|id| s.ready.contains_key(*id)));
        for id in ["s:a:art", "s:b:card", "s:c:cover"] {
            s.used.insert(id.into(), Instant::now() - IN_USE * 2);
        }
        ready(&mut s, "s:e:art", 1 << 20);
        assert!(!s.ready.contains_key("s:a:art") && s.ready.contains_key("s:e:art"));
    }

    #[test]
    fn checking_a_cover_queues_nothing_and_tracks_failures_and_replacements() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mut rx) = store(dir.path());
        let id: SharedString = "c:a:10x10".into();
        let missing = || vec![heronite_images::ImageRef::File(dir.path().join("missing.png"))];
        assert!(!s.has_source(&id, || to_chain(&[heronite_data::ImageRef::Fallback])));
        assert!(s.has_source(&id, missing));
        assert!(s.pending.is_empty() && s.sources.is_empty());

        request(&mut s, dir.path(), &id);
        assert!(s.has_source(&id, || panic!("already pending")));
        s.on_loaded(futures::executor::block_on(rx.next()).unwrap());
        assert!(!s.has_source(&id, || panic!("already failed")));
        s.recheck_sources();
        assert!(!s.has_source(&id, missing));
        let replacement = dir.path().join("replacement.png");
        image::RgbaImage::from_pixel(10, 10, image::Rgba([10, 20, 30, 255])).save(&replacement).unwrap();
        let with_fallback = || {
            let mut chain = missing();
            chain.push(heronite_images::ImageRef::File(replacement.clone()));
            chain
        };
        assert!(s.has_source(&id, with_fallback));
        assert!(s.pending.is_empty() && s.recheck.contains(&id));
        assert!(s.get_or_request(&id, with_fallback, 10, 10, Variant::Cover, 1).is_none());
        s.on_loaded(futures::executor::block_on(rx.next()).unwrap());
        assert!(s.loaded(&id).is_some());
        assert!(s.has_source(&id, || panic!("already loaded")));
        s.recheck_sources();
        assert!(!s.has_source(&id, Vec::new));
    }

    #[test]
    fn a_reload_loads_again_only_what_changed_source() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _rx) = store(dir.path());
        let custom = vec![heronite_images::ImageRef::File(dir.path().join("custom.png"))];
        let default = vec![heronite_images::ImageRef::Url("https://example.invalid/cover.jpg".into())];
        let id: SharedString = "c:a:10x10".into();
        ready(&mut s, &id, 1 << 10);
        s.sources.insert(id.clone(), chain_hash(&custom));

        s.recheck_sources();
        assert!(s.get_or_request(&id, || custom.clone(), 10, 10, Variant::Cover, 1).is_some());
        assert!(s.get_or_request(&id, || default.clone(), 10, 10, Variant::Cover, 1).is_some());

        s.recheck_sources();
        assert!(s.get_or_request(&id, || default.clone(), 10, 10, Variant::Cover, 1).is_none());
        assert!(!s.ready.contains_key(&id) && s.pending.contains_key(&id));
        assert_eq!(s.sources.get(&id), Some(&chain_hash(&default)));
    }

    #[test]
    fn results_of_invalidated_requests_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mut rx) = store(dir.path());
        request(&mut s, dir.path(), "c:a:10x10");
        let first = futures::executor::block_on(rx.next()).unwrap();

        s.invalidate(&["c:a:".to_string()]);
        request(&mut s, dir.path(), "c:a:10x10");
        s.on_loaded(first);
        assert!(!s.failed.contains("c:a:10x10"));
        assert!(s.pending.contains_key("c:a:10x10"));

        let second = futures::executor::block_on(rx.next()).unwrap();
        s.on_loaded(second);
        assert!(s.failed.contains("c:a:10x10"));
        assert!(s.pending.is_empty());

        s.invalidate(&["c:a:".to_string()]);
        assert!(!s.failed.contains("c:a:10x10"));
        request(&mut s, dir.path(), "c:a:10x10");
        assert!(s.pending.contains_key("c:a:10x10"));
        request(&mut s, dir.path(), "c:ab:10x10");
        s.invalidate(&["c:a:".to_string()]);
        assert!(s.pending.contains_key("c:ab:10x10"));
    }
}
