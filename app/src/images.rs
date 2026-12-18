mod physical;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use gpui_kit::{RenderImage, SharedString, Window};
use heronite_data::AppPaths;
use heronite_images::{Decoded, ImageError, Loader, LoaderConfig, Opts, Request, RequestKey, Variant};

/// Results from the shared loader and the optional physical logo worker.
pub enum Loaded {
    Texture(SharedString, u64, heronite_images::LoadResult),
    PhysicalSourcesChanged { id: SharedString, generation: u64, foreground: bool },
}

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

    pub fn family_own(&self, family: heronite_data::cover_family::CoverFamily, key: &str) -> Vec<heronite_images::ImageRef> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let Some(g) = lib.get(key) else { return Vec::new() };
        to_chain(&heronite_data::art::family_art(&self.ctx(lib), g, family))
    }

    pub fn has_family_own(&self, family: heronite_data::cover_family::CoverFamily, key: &str) -> bool {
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

    /// Texture id prefixes to invalidate in `ImageStore` when switching from
    /// `self` to `next`, checking only the keys actually tracked in the store.
    pub fn stale_prefixes<'a>(&self, next: &ArtChains, tracked_ids: impl Iterator<Item = &'a SharedString>) -> Vec<String> {
        use heronite_data::cover_family::CoverFamily;
        if self.lib.is_none() || self.same_as(next) {
            return Vec::new();
        }
        let has_key =
            |k: &str| self.lib.as_deref().is_some_and(|l| l.get(k).is_some()) || next.lib.as_deref().is_some_and(|l| l.get(k).is_some());
        let extract_key = |rest: &'a str| -> Option<&'a str> {
            if has_key(rest) {
                return Some(rest);
            }
            for (idx, _) in rest.match_indices(':') {
                let candidate = &rest[..idx];
                if has_key(candidate) {
                    return Some(candidate);
                }
            }
            None
        };
        let mut cover_keys = HashSet::new();
        let mut stage_keys = HashSet::new();
        let mut square_keys = HashSet::new();
        let mut wide_keys = HashSet::new();
        for id in tracked_ids {
            let Some((prefix, rest)) = id.split_once(':') else { continue };
            let Some(key) = extract_key(rest) else { continue };
            match prefix {
                "c" | "a" => {
                    cover_keys.insert(key);
                }
                "s" | "cr" => {
                    stage_keys.insert(key);
                    cover_keys.insert(key);
                }
                "g" | "b" | "cw" | "d" => {
                    stage_keys.insert(key);
                }
                "q" => {
                    square_keys.insert(key);
                }
                "w" => {
                    wide_keys.insert(key);
                }
                _ => {}
            }
        }
        let mut stale = Vec::new();
        for key in cover_keys {
            if self.cover(key) != next.cover(key) {
                stale.extend([format!("c:{key}:"), format!("a:{key}"), format!("s:{key}:cover:"), format!("cr:{key}:")]);
            }
        }
        for key in stage_keys {
            if self.stage(key) != next.stage(key) {
                stale.extend([
                    format!("s:{key}:"),
                    format!("g:{key}:"),
                    format!("b:{key}:"),
                    format!("cw:{key}:"),
                    format!("d:{key}:"),
                    format!("cr:{key}:"),
                ]);
            }
        }
        for key in square_keys {
            if self.family_own(CoverFamily::Square, key) != next.family_own(CoverFamily::Square, key) || self.cover(key) != next.cover(key)
            {
                stale.push(format!("q:{key}:"));
            }
        }
        for key in wide_keys {
            if self.family_own(CoverFamily::Wide, key) != next.family_own(CoverFamily::Wide, key)
                || self.stage(key) != next.stage(key)
                || self.cover(key) != next.cover(key)
            {
                stale.push(format!("w:{key}:"));
            }
        }
        stale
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

/// A texture of a [`KEEP_LATEST`] kind.
fn kept_by_count(id: &str) -> bool {
    KEEP_LATEST.iter().any(|(prefix, _)| id.starts_with(prefix))
}

pub struct ImageStore {
    loader: Loader,
    physical: physical::PhysicalLogos,
    tx: UnboundedSender<Loaded>,
    ready: HashMap<SharedString, (Arc<RenderImage>, usize)>,
    order: VecDeque<SharedString>,
    bytes: usize,
    /// Ignore results whose generation was invalidated. Physical jobs use
    /// a cancellation flag instead of the shared loader's request key.
    pending: HashMap<SharedString, (u64, Option<RequestKey>)>,
    next_gen: u64,
    failed: HashSet<SharedString>,
    evicted: Vec<Arc<RenderImage>>,
    /// When each ready texture was last asked for.
    used: HashMap<SharedString, Instant>,
}

impl ImageStore {
    pub fn new(images_cache: std::path::PathBuf, app: &AppPaths) -> (Self, UnboundedReceiver<Loaded>) {
        let opts = Opts { video_still: Some(heronite_media::stills::video_still), ..Opts::new(images_cache, Some(app.thumbs_dir())) };
        Self::with_opts(opts)
    }

    fn with_opts(opts: Opts) -> (Self, UnboundedReceiver<Loaded>) {
        let loader = Loader::new(LoaderConfig { threads: 3, opts });
        let (tx, rx) = unbounded();
        let store = Self {
            loader,
            physical: Default::default(),
            tx,
            ready: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            pending: HashMap::new(),
            next_gen: 0,
            failed: HashSet::new(),
            evicted: Vec::new(),
            used: HashMap::new(),
        };
        (store, rx)
    }

    fn ready_image(&mut self, id: &SharedString) -> Option<Arc<RenderImage>> {
        if let Some((img, _)) = self.ready.get(id) {
            self.used.insert(id.clone(), Instant::now());
            if self.order.back() != Some(id) {
                if let Some(pos) = self.order.iter().position(|k| k == id) {
                    self.order.remove(pos);
                }
                self.order.push_back(id.clone());
            }
            return Some(img.clone());
        }
        None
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
        if let Some(img) = self.ready_image(id) {
            return Some(img);
        }
        if self.pending.contains_key(id) || self.failed.contains(id) {
            return None;
        }
        let chain = chain();
        if chain.is_empty() {
            self.failed.insert(id.clone());
            return None;
        }
        self.next_gen += 1;
        let generation = self.next_gen;
        log::debug!("image request {id}");
        let tx = self.tx.clone();
        let key = id.clone();
        let req_key = self.loader.submit(Request { chain, width, height, variant, priority }, move |res| {
            let _ = tx.unbounded_send(Loaded::Texture(key, generation, res));
        });
        self.pending.insert(id.clone(), (generation, Some(req_key)));
        None
    }

    pub fn on_loaded(&mut self, loaded: Loaded) {
        let (id, generation, res) = match loaded {
            Loaded::Texture(id, generation, res) => (id, generation, res),
            Loaded::PhysicalSourcesChanged { id, generation, foreground } => {
                self.physical_sources_changed(&id, generation, foreground);
                return;
            }
        };
        log::debug!("image loaded {id}: {}", if res.is_ok() { "ok" } else { "err" });
        if self.pending.get(&id).map(|(g, _)| *g) != Some(generation) {
            return;
        }
        self.pending.remove(&id);
        match res {
            Ok(decoded) => {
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
                self.order.push_back(id.clone());
                if self.physical.entries_contain(&id) {
                    self.bound_physical_textures();
                }
                self.evict();
            }
            Err(err) => {
                log::debug!("image {id}: {err}");
                if self.physical.entries_contain(&id) {
                    self.remove(&id);
                    self.order.retain(|item| item != &id);
                }
                self.failed.insert(id);
            }
        }
    }

    fn remove(&mut self, id: &SharedString) {
        self.used.remove(id);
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

    fn invalidate_matching(&mut self, hit: impl Fn(&SharedString) -> bool) {
        let ids: Vec<SharedString> = self.ready.keys().filter(|k| hit(k)).cloned().collect();
        for id in &ids {
            self.remove(id);
        }
        self.used.retain(|k, _| !hit(k));
        self.order.retain(|k| !hit(k));
        self.failed.retain(|k| !hit(k));
        self.physical.forget(&hit);
        let stale: Vec<RequestKey> = self.pending.iter().filter(|(k, _)| hit(k)).filter_map(|(_, (_, key))| *key).collect();
        self.pending.retain(|k, _| !hit(k));
        for key in stale {
            // The same load another id still waits for goes on.
            if !self.pending.values().any(|(_, k)| *k == Some(key)) {
                self.loader.cancel(key);
            }
        }
    }

    /// Every texture id currently tracked (ready, pending, or failed).
    pub fn tracked_ids(&self) -> impl Iterator<Item = &SharedString> {
        self.ready.keys().chain(self.pending.keys()).chain(self.failed.iter())
    }

    /// Every source of `id` failed: there is no image to wait for.
    pub fn is_failed(&self, id: &SharedString) -> bool {
        self.failed.contains(id)
    }

    /// Forgets the failed loads so they are tried again (e.g. after the library changed on disk).
    pub fn clear_failed(&mut self) {
        // Derived images have their own retry interval and source-stamp watcher.
        self.failed.retain(|id| self.physical.entries_contain(id));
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
        s.pending.insert(id.into(), (generation, Some(RequestKey(0))));
        s.on_loaded(Loaded::Texture(id.into(), generation, Ok(Arc::new(decoded))));
        s.used.insert(id.into(), Instant::now() - IN_USE * 2);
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
