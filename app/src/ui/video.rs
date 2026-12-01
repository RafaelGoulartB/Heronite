//! A video played into the interface ([`VideoPlayer`]): ffmpeg decodes it
//! (`heronite_media::stream`) at its own pace into frames of a fixed box,
//! with its sound where the system can play it; the newest frame becomes a
//! texture when the view draws, and the one before leaves the GPU then, as
//! the trailers' do. Used by the HUI `video` node (an extension's intro,
//! a clip in a dialog). Nothing is written to disk.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_images::Decoded;
use heronite_media::stream::{Stream, StreamEvent, StreamSpec};
use smallvec::smallvec;

/// Frames a second asked of ffmpeg.
const FPS: u32 = 30;
/// The largest frame decoded (a full-window video on a 4K screen is drawn
/// from a 1080p frame: plenty, and a quarter of the work).
const MAX_W: u32 = 1920;
const MAX_H: u32 = 1080;

/// What to play and how.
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

/// What a player tells its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoEvent {
    /// It played to its end.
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

/// See the module.
pub struct VideoPlayer {
    stream: Option<Stream>,
    /// The newest frame decoded, waiting for the next draw.
    slot: Arc<Mutex<Option<Decoded>>>,
    frame: Option<Arc<RenderImage>>,
    /// Frames drawn before, to leave the GPU on the next draw.
    old: Vec<Arc<RenderImage>>,
    state: State,
    /// Fill the box, cropping (else contain).
    fill: bool,
}

impl EventEmitter<VideoEvent> for VideoPlayer {}

impl VideoPlayer {
    /// Starts playing `opts` (whether sound can play is asked off the UI
    /// thread first: it runs ffmpeg once per app run).
    pub fn new(opts: VideoOptions, cx: &mut Context<Self>) -> Self {
        let this = Self { stream: None, slot: Arc::default(), frame: None, old: Vec::new(), state: State::Starting, fill: opts.fill };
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
        let (width, height) = fit_frame(opts.width, opts.height);
        let spec = StreamSpec {
            video: opts.path.to_string_lossy().into_owned(),
            audio: None,
            start: 0.,
            width,
            height,
            fps: FPS,
            sound,
            volume: opts.volume.clamp(0., 1.),
            fill: opts.fill,
            looped: opts.looped,
            filter: None,
        };
        let (tx, mut rx) = unbounded::<Option<StreamEvent>>();
        let slot = self.slot.clone();
        self.stream = Some(Stream::start(spec, move |ev| match ev {
            StreamEvent::Frame(f) => {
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

#[cfg(test)]
mod tests {
    use super::fit_frame;

    #[test]
    fn frames_fit_1080p_and_stay_even() {
        assert_eq!(fit_frame(1280, 720), (1280, 720));
        assert_eq!(fit_frame(3840, 2160), (1920, 1080));
        assert_eq!(fit_frame(2560, 1600), (1728, 1080));
        assert_eq!(fit_frame(641, 361), (640, 360));
        assert_eq!(fit_frame(0, 0), (2, 2));
    }
}
