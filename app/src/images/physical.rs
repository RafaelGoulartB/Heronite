//! The worker accepts only prominent logos already visible in a console
//! view. A fast scroll cannot enqueue work for the entire library.

use super::*;
use heronite_images::{thumbs, ImageRef};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Weak;

const MAX_PENDING: usize = 4;
const MAX_ENTRIES: usize = 24;
const MAX_BYTES: usize = 24 << 20;
// A page and the launch overlay can both be visible.
const MAX_SLOT_BYTES: usize = MAX_BYTES / 2;
// A previously missing download or an externally edited original is retried
// while visible. Source stamps and explicit changes trigger revalidation.
const RECHECK: Duration = Duration::from_secs(120);

struct Entry {
    id: SharedString,
    game: SharedString,
    logo_id: gpui_kit::ImageId,
    visible: bool,
    checked: Instant,
    input: u64,
    allow_downloads: bool,
    dirty: bool,
    generation: u64,
    active: Arc<AtomicBool>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct PhysicalLogos {
    worker: Option<SyncSender<Job>>,
    entries: VecDeque<Entry>,
}

struct Job {
    id: SharedString,
    generation: u64,
    active: Arc<AtomicBool>,
    sources: Vec<ImageRef>,
    variant: Variant,
    source_size: (u32, u32),
    logo: Arc<RenderImage>,
    media: Vec<ImageRef>,
    size: (u32, u32),
    allow_downloads: bool,
}

// Only identities are retained between checks, never pixels. Watching misses
// too allows a new local manual logo to supersede a previously chosen fallback.
struct Watch {
    id: SharedString,
    generation: u64,
    active: Arc<AtomicBool>,
    logo: Weak<RenderImage>,
    sources: Vec<(ImageRef, Option<String>)>,
    logo_count: usize,
    size: (u32, u32),
    variant: Variant,
}

fn stamp(source: &ImageRef, opts: &Opts) -> Option<String> {
    let path = match source {
        ImageRef::Url(url) => heronite_images::cache_path(&opts.images_cache_dir, url),
        _ => source.local_path()?,
    };
    heronite_images::thumbs::source_identity(&ImageRef::File(path))
}

fn url_thumb<'a>(
    source: &ImageRef,
    variant: Variant,
    (w, h): (u32, u32),
    opts: &'a Opts,
) -> Option<(&'a std::path::Path, thumbs::ThumbKey)> {
    let ImageRef::Url(url) = source else { return None };
    Some((opts.thumbs_dir.as_deref()?, thumbs::thumb_key(&format!("url:{url}"), variant, w, h, opts)))
}

impl Watch {
    fn changed(&mut self, opts: &Opts, verified: &mut VecDeque<u64>) -> Option<bool> {
        let mut media = false;
        let mut foreground = false;
        for (i, (source, old)) in self.sources.iter_mut().enumerate() {
            let current = stamp(source, opts);
            if current == *old {
                continue;
            }
            // The cache trim removed a downloaded original: the picture did not
            // change, and the ordinary loader keeps serving it from its thumbnail.
            let evicted = current.is_none() && matches!(source, ImageRef::Url(_));
            *old = current;
            if evicted {
                continue;
            }
            if i < self.logo_count {
                foreground = true;
            } else {
                media = true;
            }
        }
        // A different broken original or a lower-priority edit can still
        // resolve to the same logo. Remember its stamp without a redraw.
        let reload = foreground && self.foreground_changed(opts, verified, true);
        (media || reload).then_some(reload)
    }

    /// Check the current originals before composing and after a live edit.
    /// Never fetch another logo or keep an evicted texture alive.
    fn foreground_changed(&self, opts: &Opts, verified: &mut VecDeque<u64>, watching: bool) -> bool {
        let Some(logo) = self.logo.upgrade() else { return false };
        let sources = &self.sources[..self.logo_count];
        // A media-only retry can reuse a successful check for these pixels.
        let mut hash = DefaultHasher::new();
        (logo.id, self.size, self.variant, sources).hash(&mut hash);
        let key = hash.finish();
        if verified.contains(&key) {
            return false;
        }
        let mut offline = opts.clone();
        offline.allow_network = false;
        let (w, h) = self.size;
        for (source, observed) in sources {
            let local = match source {
                ImageRef::Url(url) if observed.is_some() => ImageRef::File(heronite_images::cache_path(&opts.images_cache_dir, url)),
                _ => source.clone(),
            };
            let fresh = heronite_images::load(&[local], w, h, self.variant, &offline);
            if !self.active.load(Ordering::Acquire) || stamp(source, opts) != *observed {
                return false;
            }
            let thumb = observed.as_ref().and_then(|_| url_thumb(source, self.variant, self.size, opts));
            let Ok(fresh) = fresh else {
                // A stale positive for a broken original must not mask the
                // next candidate. A failed eviction cannot trigger a loop.
                if let Some((dir, thumb)) = thumb {
                    thumbs::discard(dir, &thumb);
                    if thumbs::read(dir, &thumb).is_some() {
                        return false;
                    }
                }
                continue;
            };
            let size = logo.size(0);
            if fresh.width == size.width.0 as u32 && fresh.height == size.height.0 as u32 && Some(&fresh.bgra[..]) == logo.as_bytes(0) {
                if verified.len() == MAX_ENTRIES {
                    verified.pop_front();
                }
                verified.push_back(key);
                return false;
            }
            // The ordinary loader checks this positive before its URL-wide
            // failure marker. Publish only this verified size and variant;
            // keep every backoff and never requeue a failed cache write.
            if let Some((dir, thumb)) = thumb {
                return thumbs::write(dir, &thumb, &fresh, opts.thumb_compression).is_ok();
            }
            return true;
        }
        // A live logo can disappear entirely. Let the ordinary loader
        // choose its fallback once, never on an inconclusive first check.
        watching
    }
}

fn run(rx: Receiver<Job>, mut opts: Opts, tx: UnboundedSender<Loaded>) {
    const POLL: Duration = Duration::from_secs(3);
    let network = opts.allow_network;
    let mut watches = Vec::<Watch>::new();
    let mut verified = VecDeque::new();
    let mut next = Instant::now() + POLL;
    loop {
        watches.retain(|watch| watch.active.load(Ordering::Acquire));
        if Instant::now() >= next {
            watches.retain_mut(|watch| {
                let Some(foreground) = watch.changed(&opts, &mut verified) else { return true };
                let _ =
                    tx.unbounded_send(Loaded::PhysicalSourcesChanged { id: watch.id.clone(), generation: watch.generation, foreground });
                false
            });
            next = Instant::now() + POLL;
        }
        let job = if watches.is_empty() {
            let Ok(job) = rx.recv() else { return };
            job
        } else {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        let active = || job.active.load(Ordering::Acquire);
        if !active() {
            continue;
        }
        opts.allow_network = network && job.allow_downloads;
        let logo_count = job.sources.len();
        let mut watch = Watch {
            id: job.id.clone(),
            generation: job.generation,
            active: job.active.clone(),
            logo: Arc::downgrade(&job.logo),
            sources: job.sources.iter().chain(&job.media).map(|source| (source.clone(), stamp(source, &opts))).collect(),
            logo_count,
            size: job.source_size,
            variant: job.variant,
        };
        if watch.foreground_changed(&opts, &mut verified, false) {
            let _ = tx.unbounded_send(Loaded::PhysicalSourcesChanged { id: job.id, generation: job.generation, foreground: true });
            continue;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let size = job.logo.size(0);
            let logo = Decoded {
                width: size.width.0 as u32,
                height: size.height.0 as u32,
                bgra: job.logo.as_bytes(0).ok_or(ImageError::NoCandidates)?.to_vec(),
            };
            heronite_images::compose_physical_logo_while(&logo, &job.media, job.size.0, job.size.1, &opts, &active)
        }))
        .unwrap_or_else(|_| Err(ImageError::Panic("physical logo decode".into())));
        if !active() {
            continue;
        }
        let result = result.map(|art| {
            if let Some((_, stamp)) = watch.sources[logo_count..].iter_mut().find(|(source, _)| source == &art.media) {
                *stamp = Some(art.identity);
            }
            Arc::new(art.pixels)
        });
        watches.push(watch);
        let _ = tx.unbounded_send(Loaded::Texture(job.id, job.generation, result));
    }
}

impl PhysicalLogos {
    fn worker(&mut self, opts: &Opts, tx: &UnboundedSender<Loaded>) -> Option<&SyncSender<Job>> {
        if self.worker.is_none() {
            let (jobs, rx) = sync_channel::<Job>(MAX_PENDING);
            let (opts, tx) = (opts.clone(), tx.clone());
            // Optional artwork must not take down the console if resources are tight.
            std::thread::Builder::new().name("heronite-physical-logo".into()).spawn(move || run(rx, opts, tx)).ok()?;
            self.worker = Some(jobs);
        }
        self.worker.as_ref()
    }

    pub(super) fn entries_contain(&self, id: &SharedString) -> bool {
        self.entries.iter().any(|entry| entry.id == *id)
    }

    pub(super) fn forget(&mut self, hit: impl Fn(&SharedString) -> bool) {
        self.entries.retain(|entry| !hit(&entry.id));
    }
}

fn composite_size((width, height): (u32, u32), available: usize) -> (u32, u32) {
    let pixels = f64::from(width) * f64::from(height);
    let limit = (available.min(MAX_SLOT_BYTES) / 4) as f64;
    if pixels <= limit {
        return (width, height);
    }
    let scale = (limit / pixels).sqrt();
    ((f64::from(width) * scale) as u32, (f64::from(height) * scale) as u32)
}

impl ImageStore {
    pub(crate) fn begin_physical_frame(&mut self) {
        for entry in &mut self.physical.entries {
            entry.visible = false;
        }
    }

    /// The exact chosen logo (including manual overrides and light-theme
    /// treatment) is handed to the worker by Arc. No pixels are copied here.
    pub(crate) fn physical_logo(
        &mut self,
        game: &SharedString,
        lookup: &impl Hash,
        logo: Option<&Arc<RenderImage>>,
        sources: &[ImageRef],
        media: Option<&[ImageRef]>,
        (source_size, size): ((u32, u32), (u32, u32)),
        variant: Variant,
        allow_downloads: bool,
    ) -> Option<Arc<RenderImage>> {
        // The slot is compatible across revalidation, but not across games,
        // match/region changes, foreground source chains, sizes or theme ink.
        let mut hash = DefaultHasher::new();
        (lookup, sources, source_size, size, variant).hash(&mut hash);
        let id: SharedString = format!("l:{game}:physical:{:016x}", hash.finish()).into();
        let now = Instant::now();
        if media.is_some_and(<[ImageRef]>::is_empty) {
            return None;
        }
        let ready = self.ready_image(&id);
        let position = self.physical.entries.iter().position(|entry| entry.id == id);
        if let Some(index) = position {
            self.physical.entries[index].visible = true;
        }
        let (Some(logo), Some(media)) = (logo, media) else { return ready };
        let mut hash = DefaultHasher::new();
        (logo.id, media).hash(&mut hash);
        let input = hash.finish();
        if let Some(position) = position {
            let mut entry = self.physical.entries.remove(position).unwrap();
            // Recovery can make a higher-ranked candidate downloadable.
            // Losing the connection does not invalidate ready pixels.
            let same = !entry.dirty && entry.input == input && (!allow_downloads || entry.allow_downloads);
            let current = same
                && (self.pending.contains_key(&id)
                    || ready.is_some()
                    || (now.duration_since(entry.checked) < RECHECK && self.failed.contains(&id)));
            if !same {
                entry.active.store(false, Ordering::Release);
                entry.dirty = true;
                self.pending.remove(&id);
            }
            self.physical.entries.push_back(entry);
            if current {
                return ready;
            }
        }
        if self.physical.entries.iter().filter(|entry| self.pending.contains_key(&entry.id)).count() >= MAX_PENDING {
            return ready;
        }
        // Pick a non-pending victim before sending work. A full busy cache
        // can keep showing the current logo until an existing job finishes.
        let evict = if position.is_none() && self.physical.entries.len() >= MAX_ENTRIES {
            let Some(index) = self.physical.entries.iter().position(|entry| !entry.visible && !self.pending.contains_key(&entry.id)) else {
                return ready;
            };
            Some(index)
        } else {
            None
        };
        // Reserve a full slot until its real size is known. Extra titles
        // can use the remaining space on the next completion redraw.
        let mut available = MAX_BYTES;
        for entry in self.physical.entries.iter().filter(|e| e.visible && e.id != id) {
            let bytes = if self.pending.contains_key(&entry.id) {
                MAX_SLOT_BYTES
            } else {
                self.ready.get(&entry.id).map_or(0, |(_, bytes)| *bytes)
            };
            available = available.saturating_sub(bytes);
        }
        let size = composite_size(size, available);
        if size.0 < 2 || size.1 == 0 {
            return ready;
        }
        let generation = self.next_gen + 1;
        let active = Arc::new(AtomicBool::new(true));
        let job = Job {
            id: id.clone(),
            generation,
            active: active.clone(),
            sources: sources.to_vec(),
            source_size,
            variant,
            logo: logo.clone(),
            media: media.to_vec(),
            size,
            allow_downloads,
        };
        let Some(worker) = self.physical.worker(self.loader.opts(), &self.tx) else { return ready };
        if worker.try_send(job).is_err() {
            return ready;
        }
        if position.is_some() {
            self.physical.entries.pop_back();
        }
        if let Some(evicted) = evict.and_then(|i| self.physical.entries.remove(i)) {
            self.remove_physical(&evicted.id);
        }
        self.physical.entries.push_back(Entry {
            id: id.clone(),
            game: game.clone(),
            logo_id: logo.id,
            visible: true,
            checked: now,
            input,
            allow_downloads,
            dirty: false,
            generation,
            active,
        });
        self.next_gen = generation;
        self.failed.remove(&id);
        self.pending.insert(id, (generation, None));
        ready
    }

    pub(super) fn physical_sources_changed(&mut self, id: &SharedString, generation: u64, foreground: bool) {
        if let Some(entry) =
            self.physical.entries.iter_mut().find(|entry| entry.id == *id && entry.generation == generation && !entry.dirty)
        {
            // Keep the last ready composite while fresh foreground pixels
            // load. Cancel the old generation, including any late result.
            entry.dirty = true;
            entry.active.store(false, Ordering::Release);
            self.pending.remove(id);
            self.failed.remove(id);
            if foreground {
                // Only the texture this generation verified. Other sizes,
                // ink variants and any newer foreground have their own ids.
                let target = self.ready.iter().find(|(_, (logo, _))| logo.id == entry.logo_id).map(|(id, _)| id.clone());
                if let Some(id) = target {
                    self.remove(&id);
                    self.order.retain(|item| item != &id);
                }
            }
        }
    }

    fn remove_physical(&mut self, id: &SharedString) {
        self.remove(id);
        self.order.retain(|item| item != id);
        self.failed.remove(id);
        self.pending.remove(id);
    }

    /// A source database refresh invalidates in-flight candidate compositions,
    /// but leaves ready art and its source watches until the new lookup settles.
    pub(crate) fn revalidate_physical_logos(&mut self) {
        for entry in &mut self.physical.entries {
            if self.pending.remove(&entry.id).is_some() || self.failed.remove(&entry.id) {
                entry.active.store(false, Ordering::Release);
                entry.dirty = true;
            }
        }
    }

    pub(crate) fn clear_physical_logos(&mut self) {
        while let Some(entry) = self.physical.entries.pop_front() {
            self.remove_physical(&entry.id);
        }
    }

    /// Remove only derived art of a game whose lookup is no longer valid.
    pub(crate) fn clear_physical_game(&mut self, game: &str) {
        let ids: Vec<_> = self.physical.entries.iter().filter(|entry| entry.game.as_ref() == game).map(|entry| entry.id.clone()).collect();
        self.physical.entries.retain(|entry| entry.game.as_ref() != game);
        for id in ids {
            self.remove_physical(&id);
        }
    }

    pub(super) fn bound_physical_textures(&mut self) {
        let mut bytes: usize = self.physical.entries.iter().filter_map(|entry| self.ready.get(&entry.id)).map(|(_, size)| size).sum();
        // A late completion for a hidden slot must not evict a visible one.
        let hidden = self.physical.entries.iter().filter(|e| !e.visible);
        let visible = self.physical.entries.iter().rev().filter(|e| e.visible);
        for entry in hidden.chain(visible) {
            if bytes <= MAX_BYTES {
                break;
            }
            if let Some((old, size)) = self.ready.remove(&entry.id) {
                bytes -= size;
                self.bytes -= size;
                self.used.remove(&entry.id);
                self.order.retain(|id| id != &entry.id);
                self.evicted.push(old);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use heronite_data::DataPaths;
    use image::{Frame, Rgba, RgbaImage};

    fn event(rx: &mut UnboundedReceiver<Loaded>) -> Loaded {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if let Ok(item) = rx.try_recv() {
                return item;
            }
            assert!(Instant::now() < deadline, "image worker timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn hot_composite_observes_replaced_originals_and_new_manual_logo() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let (mut store, mut rx) = ImageStore::new(downloads.clone(), &AppPaths::for_data(&DataPaths::at(dir.path())));
        let logo_url = "https://example.invalid/logo.png";
        let media_url = "https://example.invalid/physical.png";
        let logo_path = heronite_images::cache_path(&downloads, logo_url);
        let media_path = heronite_images::cache_path(&downloads, media_url);
        let manual = dir.path().join("manual.png");
        let save_logo = |path: &std::path::Path, w, rgb| {
            RgbaImage::from_pixel(w, 20, Rgba(rgb)).save_with_format(path, image::ImageFormat::Png).unwrap();
        };
        let save_disc = |w| {
            RgbaImage::from_fn(w, 48, |x, y| Rgba([4, 8, 16, if x > 0 && y > 0 { 255 } else { 0 }]))
                .save_with_format(&media_path, image::ImageFormat::Png)
                .unwrap();
        };
        save_logo(&logo_path, 84, [250, 32, 10, 255]);
        save_disc(38);
        let chain = vec![ImageRef::File(manual.clone()), ImageRef::Url(logo_url.into())];
        let media = [ImageRef::Url(media_url.into())];
        let key: SharedString = "sideload_test".into();
        let ordinary: SharedString = "l:sideload_test:180x64".into();
        let variant = Variant::Fit { ink: None };
        let mut before = Vec::new();
        let mut previous: Option<Arc<RenderImage>> = None;
        for step in 0..5 {
            if step != 1 {
                assert!(store.get_or_request(&ordinary, || chain.clone(), 180, 64, variant, 1).is_none());
                store.on_loaded(event(&mut rx));
            }
            let logo = store.get_or_request(&ordinary, || panic!("already ready"), 180, 64, variant, 1).unwrap();
            let retained = store.physical_logo(&key, &(), Some(&logo), &chain, Some(&media), ((180, 64), (180, 64)), variant, false);
            match &previous {
                Some(previous) => assert!(Arc::ptr_eq(&retained.unwrap(), previous)),
                None => assert!(retained.is_none()),
            }
            store.on_loaded(event(&mut rx));
            let composite =
                store.physical_logo(&key, &(), Some(&logo), &chain, Some(&media), ((180, 64), (180, 64)), variant, false).unwrap();
            let pixels = composite.as_bytes(0).unwrap();
            assert_ne!(before, pixels);
            before = pixels.to_vec();
            previous = Some(composite.clone());
            // Removing the file-identity thumb forces a decode if the
            // media-only change below reads the same foreground again.
            if step <= 1 {
                let opts = store.loader.opts();
                let thumbs = opts.thumbs_dir.as_ref().unwrap();
                let identity = stamp(&chain[1], opts).unwrap();
                let key = heronite_images::thumbs::thumb_key(&identity, variant, 180, 64, opts);
                assert_eq!(heronite_images::thumbs::read(thumbs, &key).is_some(), step == 0);
                heronite_images::thumbs::discard(thumbs, &key);
            }
            match step {
                0 => save_disc(48),                                 // same URL and cached filename
                1 => save_logo(&logo_path, 80, [20, 30, 180, 255]), // warm legacy URL thumb
                2 => save_logo(&manual, 38, [180, 90, 2, 255]),     // user's first choice appears
                3 => save_logo(&manual, 55, [3, 60, 9, 255]),       // same manual path is edited
                _ => {
                    assert_eq!(&logo.as_bytes(0).unwrap()[..4], &[9, 60, 3, 255]);
                    let size = composite.size(0);
                    let at = ((size.height.0 / 2) * size.width.0 * 4) as usize;
                    assert_eq!(&pixels[at..at + 4], &[9, 60, 3, 255]);
                    break;
                }
            }
            let changed = event(&mut rx);
            assert!(matches!(changed, Loaded::PhysicalSourcesChanged { .. }));
            store.on_loaded(changed);
            assert_eq!(store.ready_image(&ordinary).is_none(), step != 0);
            let retained = store.physical_logo(&key, &(), None, &chain, Some(&media), ((180, 64), (180, 64)), variant, false).unwrap();
            assert!(Arc::ptr_eq(&retained, &composite), "keep the ready composite while the foreground reloads");
        }
    }

    #[test]
    fn replacement_candidates_swap_atomically_and_incompatible_slots_never_reuse() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut rx) = ImageStore::new(dir.path().join("downloads"), &AppPaths::for_data(&DataPaths::at(dir.path())));
        let logo = Arc::new(RenderImage::new(smallvec::smallvec![Frame::new(RgbaImage::from_pixel(128, 48, Rgba([20, 40, 200, 255])))]));
        let media = |name, rgb: [u8; 3]| {
            let file = dir.path().join(name);
            RgbaImage::from_fn(64, 64, |x, y| Rgba([rgb[0], rgb[1], rgb[2], if x > 1 && y > 1 { 255 } else { 0 }])).save(&file).unwrap();
            [ImageRef::File(file)]
        };
        let old = media("old.png", [0, 255, 0]);
        let new = media("new.png", [255, 0, 0]);
        let key = "sideload_a".into();
        let size = ((300, 100), (300, 100));
        let variant = Variant::Fit { ink: None };
        assert!(store.physical_logo(&key, &1, Some(&logo), &[], Some(&old), size, variant, false).is_none());
        store.on_loaded(event(&mut rx));
        let ready = store.physical_logo(&key, &1, Some(&logo), &[], Some(&old), size, variant, false).unwrap();
        // Online recovery can reveal a preferred candidate. It retains
        // the existing picture while checking, and losing network is harmless.
        assert!(Arc::ptr_eq(&ready, &store.physical_logo(&key, &1, Some(&logo), &[], Some(&old), size, variant, true).unwrap()));
        store.on_loaded(event(&mut rx));
        let ready = store.physical_logo(&key, &1, Some(&logo), &[], Some(&old), size, variant, false).unwrap();
        assert!(store.pending.is_empty());
        assert!(Arc::ptr_eq(&ready, &store.physical_logo(&key, &1, Some(&logo), &[], None, size, variant, false).unwrap()));
        let pending = store.physical_logo(&key, &1, Some(&logo), &[], Some(&new), size, variant, false).unwrap();
        assert!(Arc::ptr_eq(&ready, &pending));
        assert!(store.physical_logo(&"sideload_b".into(), &1, None, &[], Some(&new), size, variant, false).is_none());
        assert!(store.physical_logo(&key, &2, None, &[], Some(&new), size, variant, false).is_none());
        let new_foreground = [ImageRef::File(dir.path().join("new-foreground.png"))];
        assert!(store.physical_logo(&key, &1, None, &new_foreground, None, size, variant, false).is_none());
        store.on_loaded(event(&mut rx));
        let replacement = store.physical_logo(&key, &1, Some(&logo), &[], Some(&new), size, variant, false).unwrap();
        assert_ne!(replacement.as_bytes(0), ready.as_bytes(0));

        // An explicit invalidation (changed match, source database, or switch
        // off) drops the texture and rejects results from cancelled jobs.
        store.physical_logo(&key, &1, Some(&logo), &[], Some(&old), size, variant, false);
        let stale = event(&mut rx);
        store.revalidate_physical_logos();
        store.on_loaded(stale);
        let retained = store.physical_logo(&key, &1, None, &[], None, size, variant, false).unwrap();
        assert!(Arc::ptr_eq(&retained, &replacement));
        store.physical_logo(&key, &1, Some(&logo), &[], Some(&old), size, variant, false);
        let stale = event(&mut rx);
        store.clear_physical_game(&key);
        store.on_loaded(stale);
        assert!(store.physical_logo(&key, &1, None, &[], Some(&old), size, variant, false).is_none());
        assert!(store.pending.is_empty() && store.ready.is_empty());
    }

    #[test]
    fn offline_missing_media_retries_on_recovery_without_scraper_driven_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut rx) = ImageStore::new(dir.path().join("downloads"), &AppPaths::for_data(&DataPaths::at(dir.path())));
        let logo = Arc::new(RenderImage::new(smallvec::smallvec![Frame::new(RgbaImage::from_pixel(128, 48, Rgba([20, 40, 200, 255])))]));
        let file = dir.path().join("missing.png");
        let media = [ImageRef::File(file.clone())];
        let key = "sideload_offline".into();
        let size = ((180, 64), (180, 64));
        let variant = Variant::Fit { ink: None };
        assert!(store.physical_logo(&key, &(), Some(&logo), &[], Some(&media), size, variant, false).is_none());
        store.on_loaded(event(&mut rx));
        assert_eq!(store.failed.len(), 1);
        for _ in 0..25 {
            store.clear_failed();
            assert!(store.physical_logo(&key, &(), Some(&logo), &[], Some(&media), size, variant, false).is_none());
            assert!(store.pending.is_empty());
        }

        // Network recovery makes the miss eligible for immediate retry.
        store.physical_logo(&key, &(), Some(&logo), &[], Some(&media), size, variant, true);
        assert_eq!(store.pending.len(), 1);
        store.on_loaded(event(&mut rx));
        assert_eq!(store.failed.len(), 1);

        // A local original can also become available while still offline.
        RgbaImage::from_fn(40, 40, |x, y| Rgba([0, 255, 0, if x > 0 && y > 0 { 255 } else { 0 }])).save(&file).unwrap();
        let changed = event(&mut rx);
        assert!(matches!(changed, Loaded::PhysicalSourcesChanged { foreground: false, .. }));
        store.on_loaded(changed);
        assert!(store.physical_logo(&key, &(), Some(&logo), &[], Some(&media), size, variant, false).is_none());
        store.on_loaded(event(&mut rx));
        assert!(store.physical_logo(&key, &(), Some(&logo), &[], Some(&media), size, variant, false).is_some());

        // Feature disablement cancels the active watch and removes the texture.
        store.clear_physical_logos();
        assert!(store.ready.is_empty() && store.pending.is_empty() && store.physical.entries.is_empty());
    }

    #[test]
    fn repaired_url_replaces_the_fallback_once_without_resetting_other_failures() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = Opts::new(dir.path().to_owned(), Some(dir.path().join("thumbs")));
        opts.allow_network = false;
        let (mut store, mut rx) = ImageStore::with_opts(opts);
        let url = "https://example.invalid/manual.png";
        let original = heronite_images::cache_path(dir.path(), url);
        let fallback = dir.path().join("fallback.png");
        RgbaImage::from_pixel(40, 20, Rgba([2, 8, 200, 255u8])).save(&fallback).unwrap();
        let broken = &std::fs::read(&fallback).unwrap()[..26];
        std::fs::write(&original, broken).unwrap();
        let chain = [ImageRef::Url(url.into()), ImageRef::File(fallback)];
        let id = "l:game:180x64".into();
        let variant = Variant::Fit { ink: None };
        let request = |store: &mut ImageStore| store.get_or_request(&id, || chain.to_vec(), 180, 64, variant, 1);
        assert!(request(&mut store).is_none());
        store.on_loaded(event(&mut rx));
        let old = request(&mut store).unwrap();
        assert_eq!(&old.as_bytes(0).unwrap()[..4], &[200, 8, 2, 255]);
        let media_path = dir.path().join("cart.png");
        RgbaImage::from_fn(28, 28, |x, y| Rgba([1, 2, 3, if x > 0 && y > 0 { 255u8 } else { 0 }])).save(&media_path).unwrap();
        let media = [ImageRef::File(media_path)];
        let draw = |store: &mut ImageStore, logo: &Arc<RenderImage>| {
            store.physical_logo(&"game".into(), &(), Some(logo), &chain, Some(&media), ((180, 64), (120, 64)), variant, false)
        };

        // The ordinary loader marked the URL as a definitive failure. The
        // replacement is already on disk when this title first becomes visible.
        RgbaImage::from_pixel(40, 20, Rgba([240, 18, 4, 255u8])).save_with_format(&original, image::ImageFormat::Png).unwrap();
        assert!(heronite_images::load(&chain[..1], 180, 64, variant, store.loader.opts()).is_err());
        assert!(draw(&mut store, &old).is_none());
        store.on_loaded(event(&mut rx));
        assert!(request(&mut store).is_none());
        store.on_loaded(event(&mut rx));
        let repaired = request(&mut store).unwrap();
        assert_eq!(&repaired.as_bytes(0).unwrap()[..4], &[4, 18, 240, 255]);
        assert!(heronite_images::load(&chain[..1], 180, 64, Variant::Fit { ink: Some([1, 2, 3]) }, store.loader.opts()).is_err());
        assert!(draw(&mut store, &repaired).is_none());
        store.on_loaded(event(&mut rx));
        let generation = store.next_gen;
        for _ in 0..16 {
            assert!(draw(&mut store, &repaired).is_some());
        }
        assert_eq!(store.next_gen, generation);
        assert!(store.pending.is_empty());
    }

    #[test]
    fn a_cache_trim_of_downloaded_originals_keeps_the_logo_and_composite() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = Opts::new(dir.path().to_owned(), Some(dir.path().join("thumbs")));
        opts.allow_network = false;
        let (mut store, mut rx) = ImageStore::with_opts(opts);
        let logo_url = "https://example.invalid/logo.png";
        let media_url = "https://example.invalid/cart.png";
        let logo_path = heronite_images::cache_path(dir.path(), logo_url);
        let media_path = heronite_images::cache_path(dir.path(), media_url);
        RgbaImage::from_pixel(40, 20, Rgba([250, 32, 10, 255u8])).save_with_format(&logo_path, image::ImageFormat::Png).unwrap();
        RgbaImage::from_fn(28, 28, |x, y| Rgba([1, 2, 3, if x > 0 && y > 0 { 255u8 } else { 0 }]))
            .save_with_format(&media_path, image::ImageFormat::Png)
            .unwrap();
        let chain = [ImageRef::Url(logo_url.into())];
        let media = [ImageRef::Url(media_url.into())];
        let id: SharedString = "l:game:180x64".into();
        let variant = Variant::Fit { ink: None };
        assert!(store.get_or_request(&id, || chain.to_vec(), 180, 64, variant, 1).is_none());
        store.on_loaded(event(&mut rx));
        let logo = store.ready_image(&id).unwrap();
        let draw = |store: &mut ImageStore| {
            store.physical_logo(&"game".into(), &(), Some(&logo), &chain, Some(&media), ((180, 64), (120, 64)), variant, false)
        };
        assert!(draw(&mut store).is_none());
        store.on_loaded(event(&mut rx));
        let composite = draw(&mut store).unwrap();

        // The downloads cache trim removes both originals; offline, nothing can fetch them again.
        std::fs::remove_file(&logo_path).unwrap();
        std::fs::remove_file(&media_path).unwrap();
        std::thread::sleep(Duration::from_secs(7));
        while let Ok(item) = rx.try_recv() {
            store.on_loaded(item);
        }
        assert!(Arc::ptr_eq(&store.ready_image(&id).expect("plain logo dropped"), &logo));
        assert!(Arc::ptr_eq(&draw(&mut store).expect("composite dropped"), &composite));
        store.clear_physical_logos();
        assert!(store.ready.remove(&id).is_some());
        assert!(store.get_or_request(&id, || chain.to_vec(), 180, 64, variant, 1).is_none());
        store.on_loaded(event(&mut rx));
        assert!(store.ready_image(&id).is_some(), "the logo still loads from its thumbnail");
    }

    #[test]
    fn changed_foreground_only_reloads_the_observed_texture() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut rx) = ImageStore::new(dir.path().to_owned(), &AppPaths::for_data(&DataPaths::at(dir.path())));
        let file = dir.path().join("logo.png");
        RgbaImage::from_pixel(40, 20, Rgba([2, 8, 200, 255u8])).save(&file).unwrap();
        let chain = [ImageRef::File(file)];
        let variant = Variant::Fit { ink: None };
        let ids: [SharedString; 3] = ["l:game:180x64".into(), "l:game:120x64".into(), "l:other:180x64".into()];
        let logos = ids.each_ref().map(|id| {
            let width = if id == &ids[1] { 120 } else { 180 };
            store.get_or_request(id, || chain.to_vec(), width, 64, variant, 1);
            store.on_loaded(event(&mut rx));
            store.ready_image(id).unwrap()
        });
        let media = [ImageRef::File(dir.path().join("missing.png"))];
        let queue = |store: &mut ImageStore| {
            store.physical_logo(&"game".into(), &(), Some(&logos[0]), &chain, Some(&media), ((180, 64), (120, 64)), variant, false);
            let entry = store.physical.entries.front().unwrap();
            Loaded::PhysicalSourcesChanged { id: entry.id.clone(), generation: entry.generation, foreground: true }
        };
        let late = queue(&mut store);
        store.clear_physical_logos();
        let current = queue(&mut store);
        store.on_loaded(late);
        assert!(Arc::ptr_eq(&store.ready_image(&ids[0]).unwrap(), &logos[0]));
        store.on_loaded(current);
        assert!(store.ready_image(&ids[0]).is_none());
        for i in [1, 2] {
            assert!(Arc::ptr_eq(&store.ready_image(&ids[i]).expect("unrelated logo evicted"), &logos[i]));
        }
    }

    #[test]
    fn enabling_rechecks_a_previously_cached_foreground_before_composing() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut rx) = ImageStore::new(dir.path().to_owned(), &AppPaths::for_data(&DataPaths::at(dir.path())));
        let url = "https://example.invalid/manual.png";
        let original = heronite_images::cache_path(dir.path(), url);
        let save = |rgba| RgbaImage::from_pixel(40, 20, Rgba(rgba)).save_with_format(&original, image::ImageFormat::Png).unwrap();
        save([2, 8, 200, 255]);
        let ordinary: SharedString = "l:sideload_test:180x64".into();
        let chain = vec![ImageRef::Url(url.into())];
        let variant = Variant::Fit { ink: None };
        store.get_or_request(&ordinary, || chain.clone(), 180, 64, variant, 1);
        store.on_loaded(event(&mut rx));
        let old = store.ready_image(&ordinary).unwrap();
        // Original replaced while the switch was off. Make its mtime older
        // than the existing URL thumb, as when restoring an imported file.
        save([240, 18, 4, 255]);
        let backdated = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        std::fs::OpenOptions::new().write(true).open(&original).unwrap().set_modified(backdated).unwrap();
        assert_eq!(original.metadata().unwrap().modified().unwrap(), backdated);
        let media_path = dir.path().join("media.png");
        RgbaImage::from_fn(30, 30, |x, y| Rgba([1, 2, 3, if x > 0 && y > 0 { 255 } else { 0 }])).save(&media_path).unwrap();
        let media = [ImageRef::File(media_path)];
        let key = "sideload_test".into();
        let sizes = ((180, 64), (120, 64));
        assert!(store.physical_logo(&key, &(), Some(&old), &chain, Some(&media), sizes, variant, false).is_none());
        let changed = event(&mut rx);
        assert!(matches!(changed, Loaded::PhysicalSourcesChanged { .. }));
        store.on_loaded(changed);
        assert!(store.ready_image(&ordinary).is_none());
        store.get_or_request(&ordinary, || chain, 180, 64, variant, 1);
        store.on_loaded(event(&mut rx));
        assert_eq!(&store.ready_image(&ordinary).unwrap().as_bytes(0).unwrap()[..4], &[4, 18, 240, 255]);
    }

    #[test]
    fn visible_high_dpi_titles_settle_under_the_physical_budget() {
        pressure([(2880, 840), (3600, 1360)]);
    }

    #[test]
    fn three_large_titles_settle_without_requeueing() {
        pressure([(2880, 840), (3600, 1360), (3200, 1200)]);
    }

    fn pressure<const N: usize>(sizes: [(u32, u32); N]) {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut rx) = ImageStore::new(dir.path().join("downloads"), &AppPaths::for_data(&DataPaths::at(dir.path())));
        // Include a high-DPI Cinema title and launch overlay as the first two slots.
        let file = dir.path().join("disc.png");
        RgbaImage::from_fn(1280, 1280, |x, y| Rgba([0, 255, 0, if x > 0 && y > 0 { 255 } else { 0 }])).save(&file).unwrap();
        let media = [ImageRef::File(file)];
        let key: SharedString = "sideload_large".into();
        let slots = sizes.map(|size| {
            let pixels = RgbaImage::from_pixel(size.0, size.1, Rgba([20, 40, 200, 255]));
            (size, Arc::new(RenderImage::new(smallvec::smallvec![Frame::new(pixels)])))
        });
        let draw = |store: &mut ImageStore| {
            store.begin_physical_frame();
            slots.each_ref().map(|(size, logo)| {
                store.physical_logo(&key, &(), Some(logo), &[], Some(&media), (*size, *size), Variant::Fit { ink: None }, false)
            })
        };
        draw(&mut store);
        assert_eq!(store.pending.len(), 2);
        for _ in 0..6 {
            if store.pending.is_empty() {
                break;
            }
            let result = event(&mut rx);
            draw(&mut store);
            store.on_loaded(result);
            store.evicted.clear();
            draw(&mut store);
            eprintln!("{} jobs, {} ready, {} bytes, {} pending", store.next_gen, store.ready.len(), store.bytes, store.pending.len());
            assert!(store.bytes <= MAX_BYTES);
        }
        let stable = draw(&mut store);
        assert!(stable.iter().all(Option::is_some), "visible titles stay resident");
        assert_eq!(store.next_gen, N as u64, "one composition per title");
        assert!(store.pending.is_empty(), "active titles must not evict and requeue each other");
        let jobs = store.next_gen;
        for _ in 0..50 {
            for (before, after) in stable.iter().zip(draw(&mut store)) {
                assert_eq!(before.as_ref().map(|i| i.id), after.as_ref().map(|i| i.id));
            }
        }
        assert_eq!(store.next_gen, jobs);
        // A new selection can finish after we have returned to these titles.
        store.begin_physical_frame();
        let (size, logo) = &slots[0];
        store.physical_logo(&key, &1, Some(logo), &[], Some(&media), (*size, *size), Variant::Fit { ink: None }, false);
        let late = event(&mut rx);
        draw(&mut store);
        store.on_loaded(late);
        assert!(store.bytes <= MAX_BYTES);
        for (before, after) in stable.iter().zip(draw(&mut store)) {
            assert_eq!(before.as_ref().map(|i| i.id), after.as_ref().map(|i| i.id));
        }
        assert!(store.pending.is_empty());
    }

    #[test]
    fn large_library_physical_logo_smoke() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut rx) = ImageStore::new(dir.path().join("downloads"), &AppPaths::for_data(&DataPaths::at(dir.path())));
        let logo = Arc::new(RenderImage::new(smallvec::smallvec![Frame::new(RgbaImage::from_pixel(128, 48, Rgba([20, 40, 200, 255])))]));
        let file = dir.path().join("cart.png");
        RgbaImage::from_fn(64, 64, |x, y| Rgba([0, 255, 0, if x > 1 && y > 1 { 255 } else { 0 }])).save(&file).unwrap();
        let artwork = [ImageRef::File(file)];
        let missing = [ImageRef::File(dir.path().join("missing.png"))];
        assert!(store.physical.worker.is_none());
        let mut peak_pending = 0;
        let mut peak_textures = 0;
        let mut submitted = 0;
        let start = Instant::now();
        // Simulate settling on each 50th group of slots, with rapid scroll
        // between them. All 10,000 distinct keys go through the real queue.
        for i in 0..10_000 {
            store.begin_physical_frame();
            let key = format!("sideload_{i}").into();
            let media = if i % 3 == 0 { &missing } else { &artwork };
            store.physical_logo(&key, &(), Some(&logo), &[], Some(media), ((300, 100), (300, 100)), Variant::Fit { ink: None }, false);
            peak_pending = peak_pending.max(store.pending.len());
            if i % 50 == 49 {
                submitted += store.pending.len();
                while !store.pending.is_empty() {
                    let result = futures::executor::block_on(rx.next()).unwrap();
                    store.on_loaded(result);
                }
                peak_textures = peak_textures.max(store.ready.len());
                // The window normally frees evicted GPU images each frame.
                store.evicted.clear();
                assert!(store.physical.entries.len() <= MAX_ENTRIES && store.failed.len() <= MAX_ENTRIES);
            }
        }
        eprintln!("10,000 slots in {:?}; {submitted} jobs, peak pending {peak_pending}, peak ready {peak_textures}", start.elapsed());
        assert!(peak_pending <= MAX_PENDING && peak_textures <= MAX_ENTRIES && peak_textures > 0);
        assert!(store.bytes <= MAX_BYTES && submitted < 1000);
        store.clear_physical_logos();
        assert!(store.ready.is_empty() && store.physical.entries.is_empty() && store.failed.is_empty());
    }
}
