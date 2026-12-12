//! UI side of the image pipeline: asks `heronite-images` for display-sized
//! rasters on worker threads, turns them into GPUI textures on the UI
//! thread, and keeps a bounded LRU so GPU memory tracks what is on screen.

mod logos;
mod physical;

pub(crate) use logos::{logo_chain, LogoSources};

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

/// Converts the data layer's chain (which ends with the bundled placeholder
/// marker) to the loader's.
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

/// Pixel bytes the ready textures may hold, besides the window-sized kinds
/// of [`KEEP_LATEST`]. Each one also has a copy in the GPU atlas, so the real
/// cost is about twice this.
const BUDGET_BYTES: usize = 48 << 20;
/// Missing ordinary logos are cheap to remember across source-chain evictions.
/// A long browse through unsupported games must not grow this list indefinitely.
const MAX_FAILED_LOGOS: usize = 4096;

/// Window-sized kinds (stage, glass backdrop) keep only the current texture
/// and the previous one (shown while the next loads), whatever the budget.
/// They are capped by that count alone and stay out of [`BUDGET_BYTES`]: on a
/// large screen two of them fill it (a 3440x1440 backdrop is 20 MB), and the
/// covers on screen would be evicted and asked again every frame.
const KEEP_LATEST: [(&str, usize); 2] = [("s:", 2), ("g:", 2)];

/// A texture asked for this recently is on screen: neither limit drops it
/// (it would be asked for again at once, loaded, and drop another one that is
/// on screen too: pictures flickering between their fallback and themselves).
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
    /// Least recently used first.
    order: VecDeque<SharedString>,
    bytes: usize,
    /// Ignore results whose generation was invalidated. Physical jobs use
    /// a cancellation flag instead of the shared loader's request key.
    pending: HashMap<SharedString, (u64, Option<RequestKey>)>,
    next_gen: u64,
    failed: HashSet<SharedString>,
    failed_logos: VecDeque<SharedString>,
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
            failed_logos: VecDeque::new(),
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

    /// Returns the texture if ready (and marks it recently used), otherwise
    /// queues the load once.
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
            self.remember_failure(id.clone());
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
                self.remember_failure(id);
            }
        }
    }

    fn remember_failure(&mut self, id: SharedString) {
        if !self.failed.insert(id.clone()) {
            return;
        }
        // Derived logos have an independent, smaller bound.
        if id.starts_with("l:") && !self.physical.entries_contain(&id) {
            self.failed_logos.push_back(id);
            if self.failed_logos.len() > MAX_FAILED_LOGOS {
                let oldest = self.failed_logos.pop_front().expect("over capacity");
                self.failed.remove(&oldest);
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

    /// Drops the oldest textures over [`KEEP_LATEST`], then the oldest of the
    /// others over [`BUDGET_BYTES`]; never one still on screen ([`IN_USE`]),
    /// and the newest one always stays.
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

    /// Takes every texture out of the store, ready and evicted, for the caller
    /// to free from the GPU atlas (when the store's owner goes away).
    pub fn drain_all(&mut self) -> Vec<Arc<RenderImage>> {
        self.order.clear();
        self.used.clear();
        self.bytes = 0;
        let mut out: Vec<Arc<RenderImage>> = self.ready.drain().map(|(_, (img, _))| img).collect();
        out.append(&mut self.evicted);
        out
    }

    /// Drops the ready textures whose id starts with `prefix` (they are freed
    /// by the next [`drop_evicted`](Self::drop_evicted)): used when a whole
    /// kind of texture is switched off (stage art, glass backdrop).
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

    /// Forgets every texture whose id starts with one of `prefixes`: ready,
    /// failed and in flight (its result is dropped, and a load not started yet
    /// is cancelled so it does not hold up the next ones), so the next request
    /// loads the image again. Used when the image behind an id changed.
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
        self.failed_logos.retain(|k| !hit(k));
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

    /// Every source of `id` failed: there is no image to wait for.
    pub fn is_failed(&self, id: &SharedString) -> bool {
        self.failed.contains(id)
    }

    /// Forgets the failed loads so they are tried again (e.g. after the library changed on disk).
    pub fn clear_failed(&mut self) {
        // Derived images have their own retry interval and source-stamp watcher.
        self.failed.retain(|id| self.physical.entries_contain(id));
        self.failed_logos.clear();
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

    /// A missing file: the load fails, which is enough to see where results go.
    fn request(s: &mut ImageStore, dir: &std::path::Path, id: &str) {
        let chain = vec![heronite_images::ImageRef::File(dir.join("missing.png"))];
        assert!(s.get_or_request(&id.into(), || chain, 10, 10, Variant::Cover, 1).is_none());
    }

    /// A ready texture of `bytes` pixel bytes under `id`.
    fn ready(s: &mut ImageStore, id: &str, bytes: usize) {
        let side = ((bytes / 4) as f64).sqrt() as u32;
        let decoded = Decoded { width: side, height: side, bgra: vec![0; (side * side * 4) as usize] };
        s.next_gen += 1;
        let generation = s.next_gen;
        s.pending.insert(id.into(), (generation, Some(RequestKey(0))));
        s.on_loaded(Loaded::Texture(id.into(), generation, Ok(Arc::new(decoded))));
        // Not on screen (unless a test says so).
        s.used.insert(id.into(), Instant::now() - IN_USE * 2);
    }

    #[test]
    fn what_is_on_screen_is_never_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _rx) = store(dir.path());
        // Three stage pictures on screen at once (the background, the launch
        // screen, a card): over the kind's two, yet all stay while asked for.
        for id in ["s:a:art", "s:b:card", "s:c:cover"] {
            ready(&mut s, id, 1 << 20);
            s.used.insert(id.into(), Instant::now());
        }
        ready(&mut s, "s:d:art", 1 << 20);
        assert!(["s:a:art", "s:b:card", "s:c:cover"].iter().all(|id| s.ready.contains_key(*id)));
        // Once no longer asked for, the oldest go.
        for id in ["s:a:art", "s:b:card", "s:c:cover"] {
            s.used.insert(id.into(), Instant::now() - IN_USE * 2);
        }
        ready(&mut s, "s:e:art", 1 << 20);
        assert!(!s.ready.contains_key("s:a:art") && s.ready.contains_key("s:e:art"));
    }

    #[test]
    fn full_window_art_never_pushes_the_covers_out() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _rx) = store(dir.path());
        // Forty icons of a row, then two backdrops and two stages of a large screen.
        for i in 0..40 {
            ready(&mut s, &format!("q:{i}:266x266"), 266 * 266 * 4);
        }
        for id in ["g:a:3456x1440:30", "g:b:3456x1440:30", "s:a:1920x803", "s:b:1920x803"] {
            ready(&mut s, id, 20 << 20);
        }
        assert!((0..40).all(|i| s.ready.contains_key(format!("q:{i}:266x266").as_str())));
        // The backdrops still keep only the current one and the one before.
        ready(&mut s, "g:c:3456x1440:30", 20 << 20);
        assert!(!s.ready.contains_key("g:a:3456x1440:30") && s.ready.contains_key("g:c:3456x1440:30"));
        // Covers over the budget go, the oldest first.
        for i in 0..200 {
            ready(&mut s, &format!("c:{i}:400x600"), 400 * 600 * 4);
        }
        assert!(!s.ready.contains_key("q:0:266x266") && s.ready.contains_key("c:199:400x600"));
        assert!(s.ready.contains_key("g:c:3456x1440:30"));
    }

    /// Holds the loader's workers until opened: a video whose frame takes as
    /// long as the test needs.
    static GATE: (std::sync::Mutex<bool>, std::sync::Condvar) = (std::sync::Mutex::new(false), std::sync::Condvar::new());

    /// How many workers have reached [`held_frame`], i.e. are running a load.
    static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn held_frame(_: &std::path::Path) -> Option<Vec<u8>> {
        STARTED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (open, cv) = &GATE;
        let mut open = open.lock().unwrap_or_else(|e| e.into_inner());
        while !*open {
            open = cv.wait(open).unwrap_or_else(|e| e.into_inner());
        }
        None
    }

    /// Opens [`GATE`] when dropped, even when an assertion fails, so the held
    /// workers end.
    struct OpenGate;

    impl Drop for OpenGate {
        fn drop(&mut self) {
            *GATE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
            GATE.1.notify_all();
        }
    }

    #[test]
    fn invalidating_cancels_loads_not_started() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.webm");
        // EBML header: a video, whose frame `held_frame` holds back.
        std::fs::write(&clip, [0x1a, 0x45, 0xdf, 0xa3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        let opts = Opts { video_still: Some(held_frame), ..Opts::new(dir.path().join("images-cache"), None) };
        STARTED.store(0, std::sync::atomic::Ordering::SeqCst);
        let (mut s, _rx) = ImageStore::with_opts(opts);
        let _open = OpenGate;
        // The three workers busy, each with a video.
        for i in 1..=3 {
            let chain = vec![heronite_images::ImageRef::File(clip.clone())];
            assert!(s.get_or_request(&format!("s:{i}").into(), || chain, i, i, Variant::Cover, 100).is_none());
        }
        request(&mut s, dir.path(), "c:a:10x10");
        assert_eq!(s.loader.pending(), 4);
        // Every worker running its video, so the last load is surely queued.
        let deadline = Instant::now() + Duration::from_secs(5);
        while STARTED.load(std::sync::atomic::Ordering::SeqCst) < 3 {
            assert!(Instant::now() < deadline, "the workers never started their loads");
            std::thread::sleep(Duration::from_millis(5));
        }

        // The art changed before its load started: the load goes, and does not
        // hold up the next ones.
        s.invalidate(&["c:a:".to_string()]);
        assert_eq!(s.loader.pending(), 3);
        assert!(!s.pending.contains_key("c:a:10x10"));
        // A load already running is left to finish.
        s.invalidate(&["s:1".to_string()]);
        assert_eq!(s.loader.pending(), 3);
    }

    #[test]
    fn draining_hands_over_every_texture() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _rx) = store(dir.path());
        ready(&mut s, "c:a:10x10", 400);
        ready(&mut s, "c:b:10x10", 400);
        // Loaded again: the old texture waits in `evicted` to be freed.
        ready(&mut s, "c:a:10x10", 400);
        assert_eq!(s.evicted.len(), 1);

        assert_eq!(s.drain_all().len(), 3);
        assert!(s.ready.is_empty() && s.evicted.is_empty() && s.order.is_empty() && s.used.is_empty());
        assert_eq!(s.bytes, 0);
    }

    #[test]
    fn missing_ordinary_logos_outlive_the_chain_cache_and_remain_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _rx) = store(dir.path());
        let variant = Variant::Fit { ink: None };
        let first = SharedString::from("l:0:1:8x8");
        for n in 0..MAX_FAILED_LOGOS {
            let id = format!("l:{n}:1:8x8").into();
            s.get_or_request(&id, Vec::new, 8, 8, variant, 1);
        }
        assert!(s.is_failed(&first));
        assert!(s.get_or_request(&first, || panic!("retried a known miss"), 8, 8, variant, 1).is_none());
        s.get_or_request(&"l:another:1:8x8".into(), Vec::new, 8, 8, variant, 1);
        assert_eq!(s.failed.len(), MAX_FAILED_LOGOS);
        assert_eq!(s.failed_logos.len(), MAX_FAILED_LOGOS);
        assert!(!s.is_failed(&first));
    }

    #[test]
    fn results_of_invalidated_requests_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mut rx) = store(dir.path());
        request(&mut s, dir.path(), "c:a:10x10");
        let first = futures::executor::block_on(rx.next()).unwrap();

        // The art changed while the old image was loading: its result must not count.
        s.invalidate(&["c:a:".to_string()]);
        request(&mut s, dir.path(), "c:a:10x10");
        s.on_loaded(first);
        assert!(!s.failed.contains("c:a:10x10"));
        assert!(s.pending.contains_key("c:a:10x10"));

        let second = futures::executor::block_on(rx.next()).unwrap();
        s.on_loaded(second);
        assert!(s.failed.contains("c:a:10x10"));
        assert!(s.pending.is_empty());

        // Invalidating also forgets the failure, so the next request loads again.
        s.invalidate(&["c:a:".to_string()]);
        assert!(!s.failed.contains("c:a:10x10"));
        request(&mut s, dir.path(), "c:a:10x10");
        assert!(s.pending.contains_key("c:a:10x10"));
        // Other games are left alone.
        request(&mut s, dir.path(), "c:ab:10x10");
        s.invalidate(&["c:a:".to_string()]);
        assert!(s.pending.contains_key("c:ab:10x10"));
    }
}
