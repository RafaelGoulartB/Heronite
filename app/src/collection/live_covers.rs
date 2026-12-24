//! Animated covers (Settings → Appearance → "Animated covers"): the covers on
//! screen that are an animated picture or a video play, wherever the Collection
//! and console mode draw a cover large enough. What to play is found and
//! converted off the UI thread (`heronite_media::live_cover`), one cover at a
//! time. Each player decodes on the graphics card where possible, and
//! releases ffmpeg after one pass for small loops (`cover_player.rs`).
//!
//! One clock serves them all: whatever number of covers move, the window is
//! drawn once per [`TICK`]. A cover that leaves the screen ends; while a game
//! runs, GameMode is on, a trailer plays or the window is not to be seen (on
//! another workspace, minimized), all of them slow down to a stop, end their
//! ffmpeg, and later go on from there. A window in view without the focus
//! plays on.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui_kit::*;
use heronite_images::animation::Motion;
use heronite_images::ImageRef;
use heronite_media::live_cover::{self, Converted};

use super::cover_player::{CoverPlayer, Slot, Start, TICK};
use super::CollectionView;
use crate::images::ArtChains;

/// Bound both streaming processes and the memory used for short loops.
const MAX_PLAYING: usize = 12;
/// Covers started per tick, so a full screen of them does not start at once.
const STARTS: usize = 2;
/// The smallest cover that plays, px² (about 104×156): not the thumbnails.
const MIN_AREA: u32 = 16_000;
/// How long a cover is on screen before it plays: not while scrolling past.
const SETTLE: Duration = Duration::from_millis(200);
/// A draw asked for this long ago that never came: the window is not shown.
const UNSEEN: Duration = Duration::from_millis(1500);

/// Share the larger texture between the grid and sidebar when the crops
/// match. Different shapes still need independent players.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: u64,
    w: u32,
    h: u32,
}

impl Key {
    fn new(source: u64, w: u32, h: u32) -> Self {
        let (mut a, mut b) = (w, h);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Self { source, w: w / a, h: h / a }
    }
}

/// What a cover's sources are, as far as is known.
enum Known {
    Asking,
    Still,
    /// It moves, and is to be converted.
    Raw(PathBuf, Motion),
    /// The video that plays.
    Ready(Converted),
}

struct Cover {
    size: (u32, u32),
    playing_size: (u32, u32),
    since: Instant,
    /// The last draw it was in.
    draw: u64,
    player: Option<CoverPlayer>,
    /// The newest frame, waiting for the next draw.
    slot: Slot,
    ended: Arc<AtomicBool>,
    frame: Option<Arc<RenderImage>>,
    still: Arc<RenderImage>,
    /// The frame of the video it stopped on.
    at: u32,
}

impl Cover {
    fn play(&mut self, converted: &Converted) {
        let waiting = self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let shown = waiting.or_else(|| self.frame.clone()).unwrap_or_else(|| self.still.clone());
        let start = Start { video: &converted.video, frames: converted.frames, size: self.size, shown, at: self.at };
        self.playing_size = self.size;
        self.ended = Arc::default();
        let ended = self.ended.clone();
        self.player = Some(CoverPlayer::start(start, self.slot.clone(), move || ended.store(true, Ordering::SeqCst)));
    }

    fn take_player(&mut self) -> Option<CoverPlayer> {
        let player = self.player.take()?;
        self.at = player.at();
        Some(player)
    }
}

#[derive(Default)]
pub(super) struct LiveCovers {
    known: HashMap<u64, Known>,
    covers: HashMap<Key, Cover>,
    // Only scan current requests on a tick, never the entire library.
    asked: Vec<(u64, Vec<ImageRef>)>,
    failed: HashSet<u64>,
    /// The worker holds only a weak reference. Removing this request also
    /// cancels a conversion in progress and leaves the source ready to retry.
    converting: Option<(u64, Arc<()>)>,
    preloading: bool,
    #[cfg(target_os = "linux")]
    watch: Option<Task<()>>,
    clock: Option<Task<()>>,
    /// Counts the draws, to tell which covers are on screen.
    draw: u64,
    /// The window is in view, focused or not.
    visible: bool,
    /// GameMode is on: a game runs, whoever started it.
    gamemode: bool,
    pub(super) wants_ffmpeg: bool,
    old_frames: Vec<Arc<RenderImage>>,
    /// When a frame first asked for a draw that has not happened yet.
    draw_asked: Option<Instant>,
    /// Wakes the clock; `ticking` while it runs.
    wake: Option<UnboundedSender<()>>,
    ticking: bool,
    visibility: Option<Subscription>,
}

/// With Motion "Reduced" too: they have a switch of their own, off by default.
fn on() -> bool {
    crate::theme::appearance().animated_covers && crate::theme::fades()
}

fn in_view(window: &Window) -> bool {
    window.is_visible() || crate::env::flag("HERONITE_DEBUG_LIVE_STAGE")
}

#[cfg(target_os = "linux")]
fn watch_gamemode(cx: &mut Context<CollectionView>) -> Task<()> {
    use heronite_platform::gamemode;
    cx.spawn(async move |this, cx| {
        let (mut active, mut messages) = match gamemode::subscribe().await {
            Ok(state) => state,
            Err(e) => {
                log::debug!("GameMode is not watched: {e}");
                return;
            }
        };
        loop {
            if this
                .update(cx, |this, cx| {
                    if std::mem::replace(&mut this.live_covers.gamemode, active) != active {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
            let Some(Ok(message)) = messages.next().await else { break };
            if let Some(on) = gamemode::update(&messages, message).await {
                active = on;
            }
        }
    })
}

/// Ends players off the UI thread: each waits for its ffmpeg to exit.
fn end(players: Vec<CoverPlayer>, cx: &mut Context<CollectionView>) {
    if !players.is_empty() {
        cx.background_spawn(async move {
            drop(players);
            // Small frames can leave freed pages in glibc's arenas for
            // the lifetime of a minimized window. Coalesce bursts of frees.
            crate::trim_heap_later();
        })
        .detach();
    }
}

impl LiveCovers {
    fn wake(&mut self) {
        if !self.ticking {
            if let Some(wake) = &self.wake {
                self.ticking = wake.unbounded_send(()).is_ok();
            }
        }
    }

    fn may_play(&self) -> bool {
        self.visible && !self.gamemode
    }
}

impl CollectionView {
    /// Before each draw: the newest frames become textures, those they replace
    /// leave the graphics card.
    pub(super) fn sync_live_covers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = &mut self.live_covers;
        if !on() {
            if live.wake.is_some() {
                let mut players = Vec::new();
                for (_, c) in live.covers.drain() {
                    live.old_frames.extend(c.frame);
                    players.extend(c.player);
                }
                for old in live.old_frames.drain(..) {
                    let _ = window.drop_image(old);
                }
                // Cancel the timer, visibility subscription and GameMode
                // listener. No polling while the setting is disabled.
                *live = LiveCovers::default();
                end(players, cx);
            }
            return;
        }
        live.draw += 1;
        live.draw_asked = None;
        live.failed.clear();
        live.visible = in_view(window);
        if live.wake.is_none() {
            live.visibility = Some(cx.observe_window_visibility(window, |this, _, window, cx| {
                this.live_covers.visible = in_view(window);
                cx.notify();
            }));
            #[cfg(target_os = "linux")]
            {
                live.watch = Some(watch_gamemode(cx));
            }
            self.start_live_covers_clock(cx);
        }
        let live = &mut self.live_covers;
        if live.wants_ffmpeg {
            // The next draw may have scrolled the last video away.
            live.wake();
        }
        for c in live.covers.values_mut() {
            let newest = c.slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(image) = newest {
                live.old_frames.extend(c.frame.replace(image));
            }
        }
        for old in live.old_frames.drain(..) {
            let _ = window.drop_image(old);
        }
    }

    /// Offscreen neighbours are preloaded as stills for smooth navigation.
    pub(super) fn preload_cover<T>(&mut self, load: impl FnOnce(&mut Self) -> T) -> T {
        self.live_covers.preloading = true;
        let result = load(self);
        self.live_covers.preloading = false;
        result
    }

    /// The picture to draw for the cover texture `id`, loaded as `still`: its
    /// newest frame if it plays. `chain` gives its sources.
    pub(super) fn live_cover(
        &mut self,
        id: &SharedString,
        still: Option<Arc<RenderImage>>,
        chain: impl FnOnce(&ArtChains) -> Vec<ImageRef>,
    ) -> Option<Arc<RenderImage>> {
        let live = &mut self.live_covers;
        if live.wake.is_none() || live.preloading {
            return still;
        }
        if let Some(image) = &still {
            let size = image.size(0);
            if (size.width.0.max(0) as u32).saturating_mul(size.height.0.max(0) as u32) < MIN_AREA {
                return still;
            }
        } else if self.live.ffmpeg == Some(true) || !self.images.is_failed(id) {
            return None;
        }
        let Some(source) = self.images.source(id) else { return still };
        let known = live.known.entry(source).or_insert_with(|| {
            live.asked.push((source, chain(&self.art)));
            Known::Asking
        });
        if matches!(known, Known::Still) {
            return still;
        }
        // A video may need ffmpeg even to extract its first still.
        let Some(still) = still else {
            live.failed.insert(source);
            live.wake();
            return None;
        };
        let size = still.size(0);
        let (w, h) = (size.width.0 as u32, size.height.0 as u32);
        let may_play = live.may_play();
        let draw = live.draw;
        let cover = live.covers.entry(Key::new(source, w, h)).or_insert_with(|| Cover {
            size: (w, h),
            playing_size: (0, 0),
            since: Instant::now(),
            draw,
            player: None,
            slot: Slot::default(),
            ended: Arc::default(),
            frame: None,
            still: still.clone(),
            at: 0,
        });
        if cover.draw != draw || w > cover.size.0 {
            cover.size = (w, h);
        }
        cover.draw = draw;
        let picture = cover.frame.clone().unwrap_or(still);
        if (may_play && cover.player.is_none()) || !live.asked.is_empty() {
            live.wake();
        }
        Some(picture)
    }

    fn start_live_covers_clock(&mut self, cx: &mut Context<Self>) {
        let (tx, mut rx) = unbounded::<()>();
        self.live_covers.wake = Some(tx);
        self.live_covers.clock = Some(cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                loop {
                    // First: a wake comes from within a draw, which has yet to say what is on screen.
                    cx.background_executor().timer(TICK).await;
                    match this.update(cx, |this, cx| this.tick_live_covers(cx)) {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(_) => return,
                    }
                }
            }
        }));
    }

    /// One tick of the clock; `false` when there is nothing to come back for.
    fn tick_live_covers(&mut self, cx: &mut Context<Self>) -> bool {
        let ffmpeg = self.live.ffmpeg.map(|f| f && !super::ffmpeg_pill::debug_no_ffmpeg());
        let quiet = self.playing.is_empty() && !self.media_playing();
        let live = &mut self.live_covers;
        let mut players = Vec::new();

        // What left the screen, and what could not be played.
        let (draw, old_frames, known) = (live.draw, &mut live.old_frames, &mut live.known);
        live.covers.retain(|key, c| {
            if c.ended.swap(false, Ordering::SeqCst) {
                players.extend(c.player.take());
                let gone = matches!(known.get(&key.source), Some(Known::Ready(c)) if !c.video.exists());
                if gone {
                    // The cache was cleared: from the start again.
                    known.remove(&key.source);
                } else {
                    known.insert(key.source, Known::Still);
                }
                old_frames.extend(c.frame.take());
                return false;
            }
            if matches!(known.get(&key.source), Some(Known::Still)) {
                players.extend(c.player.take());
                old_frames.extend(c.frame.take());
                return false;
            }
            if c.draw == draw && c.size != c.playing_size {
                players.extend(c.take_player());
            }
            if c.draw != draw {
                old_frames.extend(c.frame.take());
                players.extend(c.player.take());
            }
            c.draw == draw
        });

        let asked = std::mem::take(&mut live.asked);
        let sources = || live.covers.keys().map(|k| &k.source).chain(&live.failed);
        let wants =
            ffmpeg == Some(false) && sources().any(|source| matches!(live.known.get(source), Some(Known::Raw(..) | Known::Ready(_))));
        let asking = sources().any(|source| matches!(live.known.get(source), Some(Known::Asking)));
        if std::mem::replace(&mut live.wants_ffmpeg, wants) != wants {
            cx.notify();
        }

        let unseen = live.draw_asked.is_some_and(|t| t.elapsed() > UNSEEN);
        let play = on() && live.may_play() && !unseen && quiet && ffmpeg == Some(true);
        if let Some((source, _)) = &live.converting {
            if !play || !live.covers.keys().any(|key| key.source == *source) {
                live.converting = None;
            }
        }
        let mut convert = None;
        if play {
            for player in live.covers.values().filter_map(|c| c.player.as_ref()) {
                player.set_moving(true);
            }
            // Those on screen longest first.
            let mut waiting: Vec<(Instant, Key)> = live
                .covers
                .iter()
                .filter(|(k, c)| {
                    c.player.is_none()
                        && c.since.elapsed() >= SETTLE
                        && matches!(live.known.get(&k.source), Some(Known::Ready(_) | Known::Raw(..)))
                })
                .map(|(k, c)| (c.since, *k))
                .collect();
            waiting.sort_by_key(|(since, _)| *since);
            let room = MAX_PLAYING.saturating_sub(live.covers.values().filter(|c| c.player.is_some()).count());
            let mut starts = room.min(STARTS);
            for (_, key) in waiting.into_iter().take(room) {
                match live.known.get_mut(&key.source) {
                    Some(Known::Ready(converted)) if starts > 0 => {
                        starts -= 1;
                        if let Some(c) = live.covers.get_mut(&key) {
                            c.play(converted);
                        }
                    }
                    Some(Known::Raw(path, motion)) if live.converting.is_none() && convert.is_none() => {
                        convert = Some((key.source, path.clone(), *motion));
                    }
                    _ => {}
                }
            }
        } else {
            // Each keeps its last frame. Out of view, nobody sees it slow down.
            let seen = live.visible && !unseen;
            for c in live.covers.values_mut() {
                let stopped = c.player.as_ref().is_some_and(|p| {
                    p.set_moving(false);
                    p.resting()
                });
                if stopped || !seen {
                    players.extend(c.take_player());
                }
            }
        }

        if live.covers.values().any(|c| c.slot.lock().unwrap_or_else(|e| e.into_inner()).is_some()) {
            live.draw_asked.get_or_insert_with(Instant::now);
            cx.notify();
        }
        let playing = live.covers.values().filter(|c| c.player.is_some()).count();
        let on_the_way = asking || live.converting.is_some() || convert.is_some();
        let to_start = play
            && playing < MAX_PLAYING
            && live.covers.keys().any(|k| matches!(live.known.get(&k.source), Some(Known::Raw(..) | Known::Ready(_))));
        live.ticking = playing > 0 || on_the_way || to_start;
        let ticking = live.ticking;

        end(players, cx);
        if !asked.is_empty() {
            self.look_at_covers(asked, cx);
        }
        if let Some((source, path, motion)) = convert {
            self.convert_cover(source, path, motion, cx);
        }
        ticking
    }

    /// Which of these covers move (their files' first bytes).
    fn look_at_covers(&mut self, asked: Vec<(u64, Vec<ImageRef>)>, cx: &mut Context<Self>) {
        let cache = self.data_paths.images_cache_dir();
        // Again while not found: it may have been installed since.
        let ask_ffmpeg = self.live.ffmpeg != Some(true);
        cx.spawn(async move |this, cx| {
            let (found, ffmpeg) = cx
                .background_spawn(async move {
                    let look = |(source, chain): (u64, Vec<ImageRef>)| (source, heronite_images::animation::moving_cover(&chain, &cache));
                    let found: Vec<_> = asked.into_iter().map(look).collect();
                    let ask = ask_ffmpeg && found.iter().any(|(_, m)| m.is_some());
                    (found, ask.then(heronite_media::stream::available))
                })
                .await;
            this.update(cx, |this, _| {
                if this.live_covers.wake.is_none() {
                    return;
                }
                if ffmpeg.is_some() && this.live.ffmpeg != Some(true) {
                    this.live.ffmpeg = ffmpeg;
                }
                for (source, moving) in found {
                    this.live_covers.known.insert(source, moving.map_or(Known::Still, |(path, motion)| Known::Raw(path, motion)));
                }
            })
            .ok();
        })
        .detach();
    }

    fn convert_cover(&mut self, source: u64, path: PathBuf, motion: Motion, cx: &mut Context<Self>) {
        let dir = self.app_paths.live_covers_dir();
        let job = Arc::new(());
        let request = Arc::downgrade(&job);
        self.live_covers.converting = Some((source, job));
        cx.spawn(async move |this, cx| {
            let worker = request.clone();
            let made = cx
                .background_spawn(async move {
                    let cancelled = || worker.strong_count() == 0;
                    live_cover::prepare(&path, motion, &dir, &cancelled).map_err(|e| {
                        if !cancelled() {
                            log::warn!("animated cover {}: {e}", path.display());
                        }
                    })
                })
                .await;
            this.update(cx, |this, _| {
                if request.strong_count() == 0 {
                    return;
                }
                this.live_covers.converting = None;
                this.live_covers.known.insert(source, made.map_or(Known::Still, Known::Ready));
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::Key;

    #[test]
    fn only_matching_sources_and_crops_share_a_player() {
        let grid = Key::new(1, 144, 216);
        assert_eq!(grid, Key::new(1, 112, 168));
        assert_ne!(grid, Key::new(2, 144, 216));
        assert_ne!(grid, Key::new(1, 144, 144));
    }
}
