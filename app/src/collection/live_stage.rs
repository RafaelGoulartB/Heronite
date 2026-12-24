use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_images::{Decoded, ImageRef};
use heronite_media::stream::{Stream, StreamEvent, StreamSpec};
use smallvec::smallvec;

use super::CollectionView;

/// Frames a second: a background moves slowly, and each one redraws the window.
const FPS: u32 = 24;
const MAX_W: u32 = 640;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StageLook {
    pub(super) blur: f32,
    pub(super) saturation: f32,
    pub(super) rolloff: f32,
}
/// A draw asked for this long ago that never came: the window is not shown.
const UNSEEN: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(super) struct LiveStage {
    known: HashMap<(String, Option<PathBuf>), Option<PathBuf>>,
    asking: HashSet<(String, Option<PathBuf>)>,
    /// Files ffmpeg could not play this session: they stay still.
    failed: HashSet<PathBuf>,
    /// Whether ffmpeg is there (asked off the UI thread once).
    pub(super) ffmpeg: Option<bool>,
    pub(super) wants_ffmpeg: bool,
    /// ffmpeg is being downloaded from the pill.
    pub(super) getting_ffmpeg: bool,
    pub(super) ffmpeg_error: Option<String>,
    playing: Option<Playing>,
    /// The stage was drawn since the last frame.
    seen: bool,
    /// When a frame first asked for a draw that has not happened yet.
    draw_asked: Option<Instant>,
    old_frames: Vec<Arc<RenderImage>>,
    generation: u64,
    activation: Option<Subscription>,
    wants_activation: bool,
}

struct Playing {
    /// The file, the frame's size and its look: another one restarts it.
    key: String,
    stream: Stream,
    slot: Arc<Mutex<Option<Decoded>>>,
    frame: Option<Arc<RenderImage>>,
    generation: u64,
}

/// What a background is, as far as [`CollectionView::live_path`] knows.
enum Known {
    Asking,
    Still,
    Moves(PathBuf),
}

/// The look a frame gets: the still stage's (blur already scaled to the frame).
struct Look {
    blur: f32,
    saturation: f32,
    rolloff: f32,
}

impl CollectionView {
    pub(super) fn sync_live_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.live.draw_asked = None;
        if std::mem::take(&mut self.live.wants_activation) && self.live.activation.is_none() {
            self.live.activation = Some(cx.observe_window_activation(window, |_, _, cx| cx.notify()));
        }
        if let Some(p) = self.live.playing.as_mut() {
            let newest = p.slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(f) = newest {
                let image = Arc::new(RenderImage::new(smallvec![image::Frame::new(f.into_image_buffer())]));
                self.live.old_frames.extend(p.frame.replace(image));
            }
        }
        for old in self.live.old_frames.drain(..) {
            let _ = window.drop_image(old);
        }
        if !std::mem::take(&mut self.live.seen) {
            self.live.wants_ffmpeg = false;
            self.stop_live_stage();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn live_stage(
        &mut self,
        still_id: &SharedString,
        picture: &str,
        chain: &[ImageRef],
        target: (u32, u32),
        StageLook { blur, saturation, rolloff }: StageLook,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(SharedString, ImageSource)> {
        self.live.seen = true;
        if !crate::theme::appearance().animated_backgrounds || !crate::theme::animations() {
            self.live.wants_ffmpeg = false;
            self.stop_live_stage();
            return None;
        }
        // A still picture (or one not known yet) stops what played before.
        let path = match self.live_path(picture, chain, cx) {
            Known::Moves(path) => path,
            Known::Still => {
                self.live.wants_ffmpeg = false;
                self.stop_live_stage();
                return None;
            }
            Known::Asking => {
                self.stop_live_stage();
                return None;
            }
        };
        let ffmpeg = self.live.ffmpeg.map(|f| f && !super::ffmpeg_pill::debug_no_ffmpeg());
        // It would move: the header says what is missing.
        self.live.wants_ffmpeg = ffmpeg == Some(false);
        let active = window.is_window_active() || crate::env::flag("HERONITE_DEBUG_LIVE_STAGE");
        if !active && self.live.activation.is_none() {
            self.live.wants_activation = true;
            cx.notify();
        }
        if !active || !self.playing.is_empty() || self.media_playing() || ffmpeg != Some(true) || self.live.failed.contains(&path) {
            self.stop_live_stage();
            return None;
        }
        let opts = heronite_images::Opts::new(PathBuf::new(), None);
        let (w, h, scale) = heronite_images::stage_frame_size(target.0, target.1, blur, MAX_W, &opts);
        let key = format!("{picture}|{}|{w}x{h}|{blur}|{saturation}|{rolloff}", path.display());
        if self.live.playing.as_ref().map(|p| &p.key) != Some(&key) {
            self.stop_live_stage();
            self.start_live_stage(key, path, (w, h), Look { blur: blur * scale, saturation, rolloff }, cx);
        }
        let frame = self.live.playing.as_ref()?.frame.clone()?;
        Some((still_id.clone(), ImageSource::Render(frame)))
    }

    fn live_path(&mut self, picture: &str, chain: &[ImageRef], cx: &mut Context<Self>) -> Known {
        let first = chain.iter().find_map(|c| match c {
            ImageRef::File(p) => Some(p.clone()),
            _ => None,
        });
        let id = (picture.to_owned(), first);
        if let Some(known) = self.live.known.get(&id) {
            return known.clone().map_or(Known::Still, Known::Moves);
        }
        if self.live.asking.insert(id.clone()) {
            let chain = chain.to_vec();
            // Again while not found: it may have been installed since.
            let ask_ffmpeg = self.live.ffmpeg != Some(true);
            cx.spawn(async move |this, cx| {
                let (moving, ffmpeg) = cx
                    .background_spawn(async move {
                        let ffmpeg = ask_ffmpeg.then(heronite_media::stream::available);
                        (heronite_images::animation::moving_file(&chain), ffmpeg)
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.live.asking.remove(&id);
                    if let Some(f) = ffmpeg {
                        this.live.ffmpeg = Some(f);
                    }
                    this.live.known.insert(id, moving);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        Known::Asking
    }

    fn start_live_stage(&mut self, key: String, path: PathBuf, (width, height): (u32, u32), look: Look, cx: &mut Context<Self>) {
        self.live.generation += 1;
        let generation = self.live.generation;
        let slot: Arc<Mutex<Option<Decoded>>> = Arc::default();
        let (tx, mut rx) = unbounded::<Option<StreamEvent>>();
        let spec = StreamSpec {
            video: path.to_string_lossy().into_owned(),
            audio: None,
            start: 0.,
            width,
            height,
            fps: FPS,
            sound: false,
            volume: 0.,
            fill: true,
            looped: true,
            filter: Some(look_filter(&look)),
            gpu: false,
        };
        let frames = slot.clone();
        let mut count = 0u64;
        let stream = Stream::start(spec, move |ev| match ev {
            StreamEvent::Frame(mut f) => {
                if look.rolloff > 0. {
                    heronite_images::backdrop_frame_rolloff(&mut f, look.rolloff);
                }
                count += 1;
                let was_empty = frames.lock().unwrap_or_else(|e| e.into_inner()).replace(f).is_none();
                // Also once a second while nothing draws, so an unseen background stops.
                if was_empty || count.is_multiple_of(u64::from(FPS)) {
                    let _ = tx.unbounded_send(None);
                }
            }
            end => {
                let _ = tx.unbounded_send(Some(end));
            }
        });
        self.live.playing = Some(Playing { key, stream, slot, frame: None, generation });
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                let alive = this
                    .update(cx, |this, cx| {
                        if this.live.playing.as_ref().is_none_or(|p| p.generation != generation) {
                            return false;
                        }
                        // A draw asked for this long ago never came.
                        let unseen = this.live.draw_asked.is_some_and(|t| t.elapsed() > UNSEEN);
                        this.live.draw_asked.get_or_insert_with(Instant::now);
                        match ev {
                            // A looped background never ends: it could not be played.
                            Some(StreamEvent::Ended | StreamEvent::Failed(_)) => {
                                if let Some(StreamEvent::Failed(why)) = &ev {
                                    log::warn!("animated background {}: {why}", path.display());
                                }
                                this.live.failed.insert(path.clone());
                                this.stop_live_stage();
                            }
                            _ if unseen => {
                                this.stop_live_stage();
                                return false;
                            }
                            _ => {}
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// Ends ffmpeg; the still picture shows again.
    fn stop_live_stage(&mut self) {
        if let Some(p) = self.live.playing.take() {
            p.stream.stop();
            self.live.old_frames.extend(p.frame);
        }
    }
}

fn look_filter(look: &Look) -> String {
    let saturation = ((look.saturation - 1.).abs() > 0.005).then(|| format!("eq=saturation={:.3}", look.saturation.clamp(0., 3.)));
    let blur = (look.blur >= 0.3).then(|| format!("gblur=sigma={:.2}:steps=2", look.blur));
    // Nothing to do: ffmpeg's `null` filter passes the frame on.
    let parts: Vec<String> = blur.into_iter().chain(saturation).collect();
    if parts.is_empty() {
        "null".into()
    } else {
        parts.join(",")
    }
}
