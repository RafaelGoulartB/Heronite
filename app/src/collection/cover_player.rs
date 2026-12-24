//! One animated cover playing (`live_covers.rs`), on a clock of its own: it
//! gathers speed from the picture shown and slows down to a stop on a whole
//! frame, where the next player picks it up. Between two frames the cover shows
//! a blend of both, so the slow part does not stutter.
//!
//! Small loops keep their already scaled frames and release ffmpeg after
//! one pass. Larger ones stream at the rate their frames are taken.

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gpui_kit::RenderImage;
use heronite_media::live_cover::FPS;
use heronite_media::stream::{Stream, StreamEvent, StreamSpec};
use smallvec::smallvec;

pub(super) const TICK: Duration = Duration::from_millis(1000 / FPS as u64);
/// Ticks from standing still to full speed, and back: 0.8 s.
const EASE: u32 = FPS * 4 / 5;
/// The least speed while slowing down, frames per tick: it gets to a whole
/// frame instead of creeping towards it.
const CREEP: f32 = 0.12;

/// At most 12 MiB of pixels per playing cover, 144 MiB across the grid.
/// A three-second 144×216 loop fits, a large console tile usually streams.
const LOOP_BYTES: u64 = 12 * 1024 * 1024;

fn fits_loop((w, h): (u32, u32), frames: u32) -> bool {
    let pixels = u64::from(w) * u64::from(h);
    frames > 0 && pixels > 0 && pixels <= LOOP_BYTES / 4 / u64::from(frames)
}

/// Where a cover takes its frames from; the newest waits here for a draw.
pub(super) type Slot = Arc<Mutex<Option<Arc<RenderImage>>>>;

/// What to play and from where.
pub(super) struct Start<'a> {
    pub video: &'a Path,
    /// How many frames `video` has.
    pub frames: u32,
    pub size: (u32, u32),
    /// The picture on screen, which is frame `at` of the video.
    pub shown: Arc<RenderImage>,
    pub at: u32,
}

pub(super) struct CoverPlayer {
    control: Arc<Control>,
    _stream: Stream,
}

#[derive(Default)]
struct Control {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    moving: bool,
    /// It has come to a stop, on frame `at`.
    resting: bool,
    closed: bool,
    at: u32,
}

impl Control {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl CoverPlayer {
    /// Starts moving. `ended` is called, from another thread, once when it
    /// could not be played.
    pub fn start(start: Start, slot: Slot, ended: impl FnOnce() + Send + 'static) -> Self {
        let (width, height) = start.size;
        let control = Arc::new(Control::default());
        *control.lock() = State { moving: true, at: start.at, ..State::default() };
        let mut reader = Reader::new(&start, control.clone(), slot, TICK);
        let cache = fits_loop(start.size, start.frames);
        let seek = if cache { 0 } else { reader.at };
        reader.skip -= seek;
        let mut pictures = Vec::new();
        let spec = StreamSpec {
            video: start.video.to_string_lossy().into_owned(),
            audio: None,
            start: f64::from(seek) / f64::from(FPS),
            width,
            height,
            fps: FPS,
            sound: false,
            volume: 0.,
            fill: true,
            looped: !cache,
            filter: None,
            gpu: true,
        };
        let mut ended = Some(ended);
        let stream = Stream::start(spec, move |ev| match ev {
            StreamEvent::Frame(f) => {
                let frame = picture(f.into_image_buffer());
                if cache && pictures.len() < reader.frames as usize {
                    pictures.push(frame.clone());
                }
                reader.take(frame);
            }
            StreamEvent::Ended if cache && pictures.len() == reader.frames as usize => {
                // ffmpeg has exited. Reuse this worker, clock and slot. A
                // drop wakes the reader even when it is at rest.
                for frame in pictures.iter().cycle() {
                    if !reader.take(frame.clone()) {
                        break;
                    }
                }
            }
            // A streaming cover never ends, a cached one needs a full pass.
            StreamEvent::Ended | StreamEvent::Failed(_) => {
                if let Some(ended) = ended.take() {
                    ended();
                }
            }
        });
        Self { control, _stream: stream }
    }

    /// Gathers speed, or slows down to a stop ([`resting`](Self::resting)).
    pub fn set_moving(&self, moving: bool) {
        let mut state = self.control.lock();
        if state.moving != moving {
            state.moving = moving;
            self.control.changed.notify_all();
        }
    }

    pub fn resting(&self) -> bool {
        let state = self.control.lock();
        state.resting && !state.moving
    }

    /// The frame it is at, for the next [`Start`].
    pub fn at(&self) -> u32 {
        self.control.lock().at
    }
}

impl Drop for CoverPlayer {
    /// Before the stream ends: its thread may be waiting here.
    fn drop(&mut self) {
        self.control.lock().closed = true;
        self.control.changed.notify_all();
    }
}

/// How far between two frames a cover is, and how fast it moves.
#[derive(Default)]
struct Pace {
    /// `0..=EASE`: standing still to full speed.
    phase: u32,
    /// From one whole frame (0) to the next (1).
    pos: f32,
}

impl Pace {
    fn step(&mut self, moving: bool) {
        self.phase = if moving { (self.phase + 1).min(EASE) } else { self.phase.saturating_sub(1) };
        if self.phase == EASE {
            // At full speed each tick is a whole frame: nothing to blend.
            self.pos = 1.;
        } else if self.phase == 0 {
            if self.pos > 0. {
                self.pos = (self.pos + CREEP).min(1.);
            }
        } else {
            let x = self.phase as f32 / EASE as f32;
            let speed = x * x * (3. - 2. * x);
            self.pos += if moving { speed } else { speed.max(CREEP) };
        }
    }

    fn resting(&self) -> bool {
        self.phase == 0 && self.pos == 0.
    }
}

/// The stream's side: takes the frames when they are due.
struct Reader {
    control: Arc<Control>,
    slot: Slot,
    frames: u32,
    /// Frames to pass over, up to the one shown.
    skip: u32,
    /// The last whole frame, and which it is.
    shown: Arc<RenderImage>,
    at: u32,
    pace: Pace,
    /// The tick went past a whole frame: it shows a part of the next one too.
    owed: bool,
    due: Instant,
    tick: Duration,
}

impl Reader {
    fn new(start: &Start, control: Arc<Control>, slot: Slot, tick: Duration) -> Self {
        let frames = start.frames.max(1);
        let at = start.at % frames;
        let shown = start.shown.clone();
        Self { control, slot, frames, skip: at + 1, shown, at, pace: Pace::default(), owed: false, due: Instant::now(), tick }
    }

    /// Shows the way from the last frame to `next`; returns once it is there.
    fn take(&mut self, next: Arc<RenderImage>) -> bool {
        if self.skip > 0 {
            self.skip -= 1;
            return true;
        }
        loop {
            if !std::mem::take(&mut self.owed) {
                let Some(moving) = self.wait() else { return false };
                self.pace.step(moving);
            }
            if self.pace.pos >= 1. {
                self.pace.pos -= 1.;
                self.at = (self.at + 1) % self.frames;
                self.control.lock().at = self.at;
                self.shown = next;
                if self.pace.pos > 0. {
                    self.owed = true;
                } else {
                    self.show(self.shown.clone());
                }
                return true;
            }
            if self.pace.pos > 0. {
                self.show(blend(&self.shown, &next, self.pace.pos));
            }
        }
    }

    fn show(&self, picture: Arc<RenderImage>) {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner).replace(picture);
    }

    /// Waits for the next tick (at rest: until it is to move again) and says
    /// whether to move; `None` once the player is dropped.
    fn wait(&mut self) -> Option<bool> {
        let mut state = self.control.lock();
        while !state.closed && !state.moving && self.pace.resting() {
            state.resting = true;
            state = self.control.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        state.resting = false;
        self.due += self.tick;
        let now = Instant::now();
        if self.due + self.tick * 3 < now {
            // Late by more than a hiccup (it rested, ffmpeg started): no catching up.
            self.due = now;
        }
        loop {
            if state.closed {
                return None;
            }
            let left = self.due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Some(state.moving);
            }
            state = self.control.changed.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

fn picture(pixels: image::RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(smallvec![image::Frame::new(pixels)]))
}

/// `a` turning into `b`, by `t` (`0.0..=1.0`).
fn blend(a: &Arc<RenderImage>, b: &Arc<RenderImage>, t: f32) -> Arc<RenderImage> {
    let size = b.size(0);
    let (Some(from), Some(to)) = (a.as_bytes(0), b.as_bytes(0)) else { return b.clone() };
    if from.len() != to.len() {
        return b.clone();
    }
    let t = (t.clamp(0., 1.) * 256.) as u16;
    let mixed = from.iter().zip(to).map(|(&a, &b)| ((u16::from(a) * (256 - t) + u16::from(b) * t) >> 8) as u8).collect();
    image::RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, mixed).map_or_else(|| b.clone(), picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(v: u8) -> Arc<RenderImage> {
        picture(image::RgbaImage::from_raw(2, 2, vec![v; 16]).unwrap())
    }

    #[test]
    fn replay_is_bounded_even_for_invalid_sizes() {
        assert!(fits_loop((144, 216), 90));
        assert!(!fits_loop((324, 486), 90));
        assert!(!fits_loop((144, 216), 1800));
        assert!(!fits_loop((144, 216), 0));
        assert!(!fits_loop((u32::MAX, u32::MAX), u32::MAX));
    }

    fn value(p: &RenderImage) -> u8 {
        p.as_bytes(0).unwrap()[0]
    }

    #[test]
    fn it_gathers_speed_and_slows_down_to_a_whole_frame() {
        let mut pace = Pace::default();
        let mut last = 0.;
        let run = |pace: &mut Pace, moving, ticks| {
            let mut gone = Vec::new();
            for _ in 0..ticks {
                let before = pace.pos;
                pace.step(moving);
                gone.push(pace.pos - before);
                if pace.pos >= 1. {
                    pace.pos -= 1.;
                }
            }
            gone
        };
        for step in run(&mut pace, true, EASE - 1) {
            assert!(step >= last && step - last < 0.1, "no jolt: {last} then {step}");
            last = step;
        }
        run(&mut pace, true, 2);
        assert_eq!(pace.pos, 0., "whole frames at full speed");
        let steps = run(&mut pace, false, EASE + 9);
        assert!(steps[0] > 0.9 && steps[EASE as usize / 2] < 0.6);
        assert!(pace.resting(), "on a whole frame");
        // Told to move while it slows down, it speeds up from there.
        run(&mut pace, true, EASE + 1);
        run(&mut pace, false, EASE / 2);
        let slow = pace.phase;
        run(&mut pace, true, 1);
        assert_eq!(pace.phase, slow + 1);
    }

    #[test]
    fn replay_wraps_from_the_last_picture_and_exits_on_close() {
        let pictures = [grey(0), grey(10), grey(20)];
        let start = Start { video: Path::new(""), frames: 3, size: (2, 2), shown: pictures[2].clone(), at: 2 };
        let (control, slot) = (Arc::new(Control::default()), Slot::default());
        control.lock().moving = true;
        let mut reader = Reader::new(&start, control.clone(), slot.clone(), Duration::ZERO);
        reader.pace.phase = EASE;
        for frame in &pictures {
            assert!(reader.take(frame.clone()));
        }
        assert!(slot.lock().unwrap().is_none(), "skip through the frame already on screen");
        for frame in pictures.iter().cycle().take(7) {
            assert!(reader.take(frame.clone()));
            let displayed = slot.lock().unwrap().take().unwrap();
            assert!(Arc::ptr_eq(frame, &displayed), "reuse the original pixels");
        }
        control.lock().closed = true;
        assert!(!reader.take(pictures[1].clone()));
        assert!(slot.lock().unwrap().is_none());
    }

    #[test]
    fn a_blend_lies_between_its_pictures() {
        let [a, b] = [0, 200].map(grey);
        assert_eq!([0., 0.5, 1.].map(|t| value(&blend(&a, &b, t))), [0, 100, 200]);
        let other = picture(image::RgbaImage::new(1, 1));
        assert_eq!(value(&blend(&other, &b, 0.5)), 200, "another size: the new one");
    }

    /// The video's frames are 0, 10, 20… and it starts on the second.
    #[test]
    fn it_goes_on_from_the_picture_shown_and_stops_where_the_next_goes_on() {
        const FRAMES: u32 = 25;
        let shown = grey(10);
        let start = Start { video: Path::new(""), frames: FRAMES, size: (2, 2), shown, at: 1 };
        let (control, slot) = (Arc::new(Control::default()), Slot::default());
        control.lock().moving = true;
        let mut reader = Reader::new(&start, control.clone(), slot.clone(), Duration::ZERO);
        let mut last = 10;
        for i in 0..20u8 {
            reader.take(grey(i * 10));
            if let Some(p) = slot.lock().unwrap().take() {
                assert!(value(&p) >= last, "{last} then {}", value(&p));
                last = value(&p);
            }
        }
        assert_eq!((last, control.lock().at), (190, 19), "nothing passed over but what was shown");

        control.lock().moving = false;
        let stream = std::thread::spawn(move || {
            for i in 20..200u32 {
                reader.take(grey((i % FRAMES * 10) as u8));
            }
        });
        let player_rests = || control.lock().resting;
        let since = Instant::now();
        while !player_rests() {
            assert!(since.elapsed() < Duration::from_secs(20), "it never stopped");
            std::thread::sleep(Duration::from_millis(1));
        }
        let at = control.lock().at;
        assert_eq!(u32::from(value(slot.lock().unwrap().as_ref().unwrap())), at * 10, "the picture is frame `at`");
        control.lock().closed = true;
        control.changed.notify_all();
        stream.join().unwrap();
    }
}
