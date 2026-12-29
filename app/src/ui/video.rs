use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_images::Decoded;
use heronite_media::stream::{Stream, StreamEvent, StreamSpec};
use smallvec::smallvec;

const FPS: u32 = 30;
/// The largest frame decoded (a full-window video on a 4K screen is drawn from a 1080p frame: plenty, and a quarter of the work).
const MAX_W: u32 = 1920;
const MAX_H: u32 = 1080;

#[derive(Clone, Debug, PartialEq)]
pub struct VideoOptions {
    pub path: PathBuf,
    /// The frame's size in pixels (capped at 1920×1080, kept even).
    pub width: u32,
    pub height: u32,
    /// Its sound, where the system can play it.
    pub sound: bool,
    /// `0.0..=1.0`.
    pub volume: f32,
    /// Again and again; it never ends.
    pub looped: bool,
    /// Fill the box, cropping (else all of it, with bars).
    pub fill: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoEvent {
    Ended,
    /// It could not play (no ffmpeg, a broken file...).
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Starting,
    Playing,
    Done,
}

pub struct VideoPlayer {
    stream: Option<Stream>,
    start: f64,
    frames: Arc<AtomicU64>,
    /// The newest frame decoded, waiting for the next draw.
    slot: Arc<Mutex<Option<Decoded>>>,
    frame: Option<Arc<RenderImage>>,
    /// Frames drawn before, to leave the GPU on the next draw.
    old: Vec<Arc<RenderImage>>,
    state: State,
    fill: bool,
}

impl EventEmitter<VideoEvent> for VideoPlayer {}

impl VideoPlayer {
    /// Starts playing `opts` (whether sound can play is asked off the UI thread first: on Linux it runs ffmpeg once per app run).
    pub fn new(opts: VideoOptions, cx: &mut Context<Self>) -> Self {
        Self::at(opts, 0., cx)
    }

    /// Resume a local video at a position in seconds.
    pub fn at(opts: VideoOptions, start: f64, cx: &mut Context<Self>) -> Self {
        let this = Self {
            stream: None,
            start,
            frames: Arc::default(),
            slot: Arc::default(),
            frame: None,
            old: Vec::new(),
            state: State::Starting,
            fill: opts.fill,
        };
        cx.spawn(async move |this, cx| {
            let want_sound = opts.sound;
            let (available, sound) = cx
                .background_spawn(async move {
                    let available = heronite_media::stream::available();
                    (available, available && want_sound && heronite_media::stream::sound_supported())
                })
                .await;
            if !available {
                this.update(cx, |p, cx| p.finish(VideoEvent::Failed("ffmpeg is not available".into()), cx)).ok();
                return;
            }
            this.update(cx, |p, cx| p.start(opts, sound, cx)).ok();
        })
        .detach();
        this
    }

    fn start(&mut self, opts: VideoOptions, sound: bool, cx: &mut Context<Self>) {
        if self.state == State::Done {
            return;
        }
        let (width, height) = fit_frame(opts.width, opts.height);
        let spec = StreamSpec {
            video: opts.path.to_string_lossy().into_owned(),
            audio: None,
            start: self.start,
            width,
            height,
            fps: FPS,
            sound,
            volume: opts.volume.clamp(0., 1.),
            fill: opts.fill,
            looped: opts.looped,
            filter: None,
            gpu: false,
        };
        let (tx, mut rx) = unbounded::<Option<StreamEvent>>();
        let slot = self.slot.clone();
        let frames = self.frames.clone();
        self.stream = Some(Stream::start(spec, move |ev| match ev {
            StreamEvent::Frame(f) => {
                frames.fetch_add(1, Ordering::Relaxed);
                // Only a frame that found the slot empty asks for a draw.
                if slot.lock().unwrap_or_else(|e| e.into_inner()).replace(f).is_none() {
                    let _ = tx.unbounded_send(None);
                }
            }
            end => {
                let _ = tx.unbounded_send(Some(end));
            }
        }));
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                let alive = this
                    .update(cx, |p, cx| {
                        match ev {
                            Some(StreamEvent::Ended) => p.finish(VideoEvent::Ended, cx),
                            Some(StreamEvent::Failed(why)) => p.finish(VideoEvent::Failed(why), cx),
                            _ => cx.notify(),
                        }
                        p.state != State::Done
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    fn finish(&mut self, ev: VideoEvent, cx: &mut Context<Self>) {
        if self.state == State::Done {
            return;
        }
        self.state = State::Done;
        self.stream = None;
        if let VideoEvent::Failed(why) = &ev {
            log::info!("video: {why}");
        }
        cx.emit(ev);
        cx.notify();
    }

    /// The stream produces frames at a fixed rate, even for variable-rate input.
    pub fn position(&self) -> f64 {
        self.start + self.frames.load(Ordering::Relaxed) as f64 / f64::from(FPS)
    }

    /// Stops it now (nothing more is told).
    pub fn stop(&mut self) {
        self.state = State::Done;
        self.stream = None;
    }
}

/// `(w, h)` within 1920×1080 keeping its shape, even, at least 2×2.
fn fit_frame(w: u32, h: u32) -> (u32, u32) {
    let (w, h) = (w.max(2), h.max(2));
    let scale = (f64::from(MAX_W) / f64::from(w)).min(f64::from(MAX_H) / f64::from(h)).min(1.0);
    let even = |v: f64| ((v.round() as u32) / 2 * 2).max(2);
    (even(f64::from(w) * scale), even(f64::from(h) * scale))
}

impl Render for VideoPlayer {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let newest = self.slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(f) = newest {
            let image = Arc::new(RenderImage::new(smallvec![image::Frame::new(f.into_image_buffer())]));
            self.old.extend(self.frame.replace(image));
            if self.state == State::Starting {
                self.state = State::Playing;
            }
        }
        for old in self.old.drain(..) {
            let _ = window.drop_image(old);
        }
        let base = div().size_full().bg(gpui_kit::black());
        match self.frame.clone() {
            Some(f) => base.child(img(ImageSource::Render(f)).size_full().object_fit(if self.fill {
                ObjectFit::Cover
            } else {
                ObjectFit::Contain
            })),
            None => base,
        }
    }
}
