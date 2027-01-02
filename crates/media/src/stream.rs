use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use heronite_data::ffmpeg::{command, Tool};
use heronite_data::proc::{guard, spawn};
use heronite_images::Decoded;
#[cfg(windows)]
use heronite_platform::audio::pcm;

/// What to play.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamSpec {
    /// The picture: an address or a path.
    pub video: String,
    /// The sound when it is apart from the picture (HLS audio playlist).
    pub audio: Option<String>,
    /// Where to start, in seconds.
    pub start: f64,
    /// Size of every frame; the picture is fitted inside, black bars around.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Play the sound (only where [`sound_supported`]).
    pub sound: bool,
    /// Loudness of the sound, `0.0..=1.0`.
    pub volume: f32,
    /// Fill the frame, cropping what is past it (a background), instead of
    /// fitting the picture inside with black bars (a trailer).
    pub fill: bool,
    /// Play it again and again, with no gap (a background); it never ends.
    pub looped: bool,
    /// ffmpeg video filters run on each frame once it has its size (a
    /// background's blur and colour: faster there than on the frames).
    pub filter: Option<String>,
    /// Decode (and, where it can, resize) on the graphics card; in software
    /// when none can. For small files known to be of a codec every card has.
    /// Its frames come as fast as they are taken, not in the video's time.
    pub gpu: bool,
}

/// Where a stream is decoded.
#[derive(Clone, Debug, PartialEq)]
enum Decode {
    Software,
    /// VA-API on this render node (Linux: AMD, Intel): decoded, resized and
    /// made BGRA on the card, so only the small frame is copied back.
    Vaapi(String),
    /// Another of ffmpeg's `-hwaccel`s: decoded on the card, resized here.
    /// ffmpeg goes on in software by itself when the card cannot.
    Hwaccel(&'static str),
}

/// The ways to decode on this computer's graphics cards, best first, ending
/// with software. Looked for once.
fn gpu_decoders() -> &'static [Decode] {
    static FOUND: OnceLock<Vec<Decode>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let mut out = Vec::new();
        if cfg!(windows) {
            out.push(Decode::Hwaccel("d3d11va"));
        } else if cfg!(target_os = "linux") {
            let mut nodes: Vec<String> = std::fs::read_dir("/dev/dri")
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
                .map(|e| e.path().to_string_lossy().into_owned())
                .collect();
            nodes.sort();
            out.extend(nodes.into_iter().map(Decode::Vaapi));
            // NVIDIA's own driver has no VA-API of its own.
            if std::path::Path::new("/proc/driver/nvidia").exists() {
                out.push(Decode::Hwaccel("cuda"));
            }
        }
        out.push(Decode::Software);
        out
    })
}

/// The first of [`gpu_decoders`] known to work: those before it gave no frame
/// of a file it played.
static GPU_FROM: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug)]
pub enum StreamEvent {
    Frame(Decoded),
    Ended,
    Failed(String),
}

/// A video being played; ffmpeg is ended when it is dropped.
pub struct Stream {
    shared: Arc<Shared>,
}

/// What the stream's thread shares with its [`Stream`].
#[derive(Default)]
struct Shared {
    child: Mutex<Option<Child>>,
    /// ffmpeg's commands (the pulse output's volume).
    stdin: Mutex<Option<ChildStdin>>,
    /// The sound ffmpeg writes into, played here.
    #[cfg(windows)]
    pcm: Mutex<Option<pcm::Sink>>,
    stopped: AtomicBool,
}

impl Stream {
    /// Starts playing `spec`, calling `on` from a thread of its own for each
    /// frame, then once with [`StreamEvent::Ended`] or
    /// [`StreamEvent::Failed`] (never after [`stop`](Self::stop)).
    pub fn start(spec: StreamSpec, mut on: impl FnMut(StreamEvent) + Send + 'static) -> Stream {
        let shared = Arc::new(Shared::default());
        let state = shared.clone();
        let spawned = std::thread::Builder::new().name("video-stream".into()).spawn(move || {
            let end = run(&spec, &state, &mut on);
            if !state.stopped.load(Ordering::SeqCst) {
                on(end);
            }
        });
        if let Err(e) = spawned {
            log::warn!("video stream thread: {e}");
        }
        Stream { shared }
    }

    /// Sets the loudness (`0.0..=1.0`) of a stream started with sound;
    /// nothing for one without. Never blocks for long (a line on a pipe).
    pub fn set_volume(&self, volume: f32) {
        #[cfg(windows)]
        {
            if let Some(sink) = self.shared.pcm.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                sink.set_volume(volume);
            }
        }
        if let Some(keys) = self.shared.stdin.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = write!(keys, "c{}", volume_command(volume)).and_then(|_| keys.flush());
        }
    }

    /// Ends ffmpeg and cuts its sound; no event comes after this.
    pub fn stop(&self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        // Before ffmpeg ends: the sink must not play what is left as an end.
        #[cfg(windows)]
        drop(self.shared.pcm.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some(mut c) = self.shared.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Whether ffmpeg is there to play with (ffprobe is not needed here).
pub fn available() -> bool {
    let found = heronite_data::ffmpeg::find(Tool::Ffmpeg).is_some();
    if cfg!(windows) {
        FOUND.store(if found { 2 } else { 1 }, Ordering::Relaxed);
    }
    found
}

/// [`sound_supported`] once it was asked (it may run ffmpeg: ask it off the
/// UI thread first); `None` before. Never does any I/O.
pub fn sound_known() -> Option<bool> {
    if cfg!(windows) {
        return match FOUND.load(Ordering::Relaxed) {
            0 => None,
            found => Some(found == 2),
        };
    }
    match SOUND.load(Ordering::Relaxed) {
        0 => None,
        found => Some(found == 2),
    }
}

static SOUND: AtomicU8 = AtomicU8::new(0);
/// On Windows, the last answer of [`available`]: 0 not asked yet, 1 no, 2 yes.
static FOUND: AtomicU8 = AtomicU8::new(0);

/// Whether ffmpeg can play sound here. On Linux, with an ffmpeg built with
/// the `pulse` output (asked once). On Windows, wherever ffmpeg is: it writes
/// the sound into a pipe played through WASAPI. The Windows answer is not
/// kept (the app may download ffmpeg while it runs): [`sound_known`] follows
/// the last [`available`]. Elsewhere trailers play without sound.
pub fn sound_supported() -> bool {
    if cfg!(windows) {
        return available();
    }
    if let Some(known) = sound_known() {
        return known;
    }
    let found = cfg!(target_os = "linux") && available() && {
        let out =
            heronite_data::proc::Run::new().timeout(Duration::from_secs(5)).run(command(Tool::Ffmpeg).args(["-hide_banner", "-devices"]));
        out.is_ok_and(|o| o.stdout_text().lines().any(|l| l.split_whitespace().nth(1) == Some("pulse") && l.trim_start().contains('E')))
    };
    SOUND.store(if found { 2 } else { 1 }, Ordering::Relaxed);
    found
}

/// Recheck after the user installs FFmpeg, including the Linux sound device.
pub fn refresh_sound_support() -> bool {
    heronite_data::ffmpeg::forget();
    SOUND.store(0, Ordering::Relaxed);
    sound_supported()
}

pub(crate) fn volume_command(volume: f32) -> String {
    format!("volume -1 volume {:.3}\n", volume.clamp(0., 1.))
}

/// Where ffmpeg sends the sound.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sound<'a> {
    Off,
    /// The PulseAudio output (Linux); its volume changes through ffmpeg's stdin.
    // Built only on Linux; the arguments are tested everywhere.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Pulse,
    /// Raw 48 kHz stereo `f32` samples into the file `path`, a pipe (the
    /// platform crate's `audio::pcm::Sink` on Windows); the volume is applied
    /// by the reader.
    // Built only on Windows; the arguments are tested everywhere.
    #[cfg_attr(not(windows), allow(dead_code))]
    Pcm {
        path: &'a str,
        /// This ffmpeg has `-readrate_initial_burst` (6.1 and later; an
        /// older one would not start with it).
        short_burst: bool,
    },
}

/// The seconds of its input ffmpeg may read at once when it starts. Left to
/// itself it reads half a second (since 6.1), and the picture, drawn as it
/// comes, stays that far ahead of a sound played at its own pace. This much
/// still fills the pipe and the output's buffer at once.
const INITIAL_BURST: &str = "0.15";

fn args(spec: &StreamSpec, sound: Sound, decode: &Decode) -> Vec<String> {
    // Two decoder threads and one for the filters are plenty for 480p; by
    // default ffmpeg starts dozens and holds about 40 MB more.
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-filter_threads", "1"].map(String::from).to_vec();
    if sound != Sound::Pulse {
        a.insert(0, "-nostdin".into());
    }
    let short_burst = matches!(sound, Sound::Pcm { short_burst: true, .. });
    if let Sound::Pcm { .. } = sound {
        // The pipe exists: without it ffmpeg asks before "overwriting" it.
        a.insert(1, "-y".into());
    }
    // A local playlist names files and web addresses side by side.
    let input = |a: &mut Vec<String>, src: &str| {
        let threads = if spec.gpu { "1" } else { "2" };
        a.extend(["-threads", threads, "-protocol_whitelist", "file,http,https,tcp,tls,crypto"].map(String::from));
        if !spec.gpu {
            a.push("-re".into());
        }
        if short_burst {
            a.extend(["-readrate_initial_burst".into(), INITIAL_BURST.into()]);
        }
        if spec.looped {
            a.extend(["-stream_loop".into(), "-1".into()]);
        }
        if spec.start > 0. {
            a.extend(["-ss".into(), format!("{:.3}", spec.start)]);
        }
        a.extend(["-i".into(), src.to_owned()]);
    };
    match decode {
        Decode::Software => {}
        Decode::Vaapi(node) => {
            a.extend(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi", "-hwaccel_device", node].map(String::from));
        }
        Decode::Hwaccel(name) => a.extend(["-hwaccel", name].map(String::from)),
    }
    input(&mut a, &spec.video);
    let audio_input = match (&spec.audio, sound != Sound::Off) {
        (Some(audio), true) => {
            input(&mut a, audio);
            Some("1:a:0")
        }
        (None, true) => Some("0:a:0?"),
        _ => None,
    };
    let (w, h) = (spec.width, spec.height);
    if spec.gpu {
        // One small raw frame per tick. Otherwise ffmpeg can allocate an
        // output thread (and a frame buffer) per CPU for every cover.
        a.extend(["-threads:v".into(), "1".into()]);
    }
    a.extend(["-map".into(), "0:v:0".into(), "-an".into(), "-sn".into()]);
    a.extend([
        "-vf".into(),
        {
            let fit = if spec.fill { "increase" } else { "decrease" };
            let size = if let Decode::Vaapi(_) = decode {
                let place = if spec.fill { format!("crop={w}:{h}") } else { format!("pad={w}:{h}:-1:-1:black") };
                format!(
                    "fps={},scale_vaapi=w={w}:h={h}:force_original_aspect_ratio={fit}:format=bgra:out_range=pc,hwdownload,format=bgra,{place}",
                    spec.fps.max(1)
                )
            } else if spec.fill {
                format!("fps={},scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}", spec.fps.max(1))
            } else {
                format!("fps={},scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:-1:-1:black", spec.fps.max(1))
            };
            match spec.filter.as_deref().filter(|f| !f.is_empty()) {
                Some(f) => format!("{size},{f}"),
                None => size,
            }
        },
        "-pix_fmt".into(),
        "bgra".into(),
        "-f".into(),
        "rawvideo".into(),
        "pipe:1".into(),
    ]);
    match (audio_input, sound) {
        (Some(map), Sound::Pulse) => a.extend([
            "-map".into(),
            map.into(),
            "-vn".into(),
            "-filter:a".into(),
            format!("volume={:.3}", spec.volume.clamp(0., 1.)),
            "-f".into(),
            "pulse".into(),
            "-name".into(),
            "Heronite".into(),
            "Trailer".into(),
        ]),
        (Some(map), Sound::Pcm { path, .. }) => a.extend([
            "-map".into(),
            map.into(),
            "-vn".into(),
            "-ac".into(),
            "2".into(),
            "-ar".into(),
            "48000".into(),
            "-f".into(),
            "f32le".into(),
            path.into(),
        ]),
        _ => {}
    }
    a
}

/// Whether a run that ended so is run again without sound: a video with no
/// sound track fails with it ("Output file does not contain any stream"), as
/// may a sound that cannot be read, before any frame.
fn retry_without_sound(sound: bool, end: &StreamEvent, frames: u64, stopped: bool) -> bool {
    sound && frames == 0 && !stopped && matches!(end, StreamEvent::Failed(_))
}

fn run(spec: &StreamSpec, shared: &Shared, on: &mut dyn FnMut(StreamEvent)) -> StreamEvent {
    if !available() {
        return StreamEvent::Failed("ffmpeg is not installed".into());
    }
    let sound = spec.sound && sound_supported();
    if spec.gpu && !sound {
        if spec.looped && spec.start > 0. {
            // With -ss and -stream_loop together, ffmpeg can repeat just
            // the tail. Seek once, then loop the complete file from zero.
            let tail = StreamSpec { looped: false, ..spec.clone() };
            let end = run_on_gpu(&tail, shared, on);
            if shared.stopped.load(Ordering::SeqCst) || matches!(end, StreamEvent::Failed(_)) {
                return end;
            }
            return run_on_gpu(&StreamSpec { start: 0., ..spec.clone() }, shared, on);
        }
        return run_on_gpu(spec, shared, on);
    }
    let (end, frames) = play(spec, sound, shared, on);
    if !retry_without_sound(sound, &end, frames, shared.stopped.load(Ordering::SeqCst)) {
        return end;
    }
    log::info!("video stream of {}: {end:?} with sound; playing it without", spec.video);
    play(spec, false, shared, on).0
}

/// Plays `spec` with the first of [`gpu_decoders`] that gives a frame, which
/// the next streams then start with.
fn run_on_gpu(spec: &StreamSpec, shared: &Shared, on: &mut dyn FnMut(StreamEvent)) -> StreamEvent {
    let from = GPU_FROM.load(Ordering::Relaxed);
    let mut end = StreamEvent::Failed("nothing to decode with".into());
    for (i, decode) in gpu_decoders().iter().enumerate().skip(from) {
        let mut first = true;
        let (ended, frames) = play_with(spec, Sound::Off, decode, shared, &mut |ev| {
            if std::mem::take(&mut first) {
                log::debug!("{} plays with {decode:?}", spec.video);
                if i > from {
                    GPU_FROM.fetch_max(i, Ordering::Relaxed);
                }
            }
            on(ev);
        });
        end = ended;
        if frames > 0 || shared.stopped.load(Ordering::SeqCst) {
            break;
        }
    }
    end
}

/// Whether this ffmpeg has `-readrate_initial_burst`, asked once (it runs
/// ffmpeg, which [`run`] has found).
#[cfg(windows)]
fn burst_option() -> bool {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    *KNOWN.get_or_init(|| {
        let out =
            heronite_data::proc::Run::new().timeout(Duration::from_secs(5)).run(command(Tool::Ffmpeg).args(["-hide_banner", "-h", "long"]));
        out.is_ok_and(|o| o.stdout_text().contains("readrate_initial_burst"))
    })
}

/// Plays `spec` once; the end and the number of frames.
#[cfg(windows)]
fn play(spec: &StreamSpec, sound: bool, shared: &Shared, on: &mut dyn FnMut(StreamEvent)) -> (StreamEvent, u64) {
    let sink = sound
        .then(|| pcm::Sink::open(spec.volume))
        .and_then(|s| s.map_err(|e| log::warn!("video stream of {}: no sound: {e}", spec.video)).ok());
    let path = sink.as_ref().map(|s| s.path().to_owned());
    // Where `stop` finds it, before ffmpeg starts.
    *shared.pcm.lock().unwrap_or_else(|e| e.into_inner()) = sink;
    let sound = path.as_deref().map_or(Sound::Off, |path| Sound::Pcm { path, short_burst: burst_option() });
    let ended = play_with(spec, sound, &Decode::Software, shared, on);
    if let Some(sink) = shared.pcm.lock().unwrap_or_else(|e| e.into_inner()).take() {
        // ffmpeg has exited: its sound plays to the end, unless stopped
        // (dropped, it is cut). The `Stream`, often dropped as soon as it
        // ended, no longer holds it.
        if !shared.stopped.load(Ordering::SeqCst) {
            sink.finish();
        }
    }
    ended
}

/// Plays `spec` once; the end and the number of frames.
#[cfg(not(windows))]
fn play(spec: &StreamSpec, sound: bool, shared: &Shared, on: &mut dyn FnMut(StreamEvent)) -> (StreamEvent, u64) {
    play_with(spec, if sound { Sound::Pulse } else { Sound::Off }, &Decode::Software, shared, on)
}

fn play_with(spec: &StreamSpec, sound: Sound, decode: &Decode, shared: &Shared, on: &mut dyn FnMut(StreamEvent)) -> (StreamEvent, u64) {
    let (slot, keys, stop) = (&shared.child, &shared.stdin, &shared.stopped);
    let mut cmd = command(Tool::Ffmpeg);
    cmd.args(args(spec, sound, decode))
        .stdin(if sound == Sound::Pulse { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    guard(&mut cmd);
    let mut child = match spawn(&mut cmd) {
        Ok(c) => c,
        Err(e) => return (StreamEvent::Failed(format!("ffmpeg: {e}")), 0),
    };
    let (Some(mut out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        return (StreamEvent::Failed("ffmpeg: no output".into()), 0);
    };
    *keys.lock().unwrap_or_else(|e| e.into_inner()) = child.stdin.take();
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    if stop.load(Ordering::SeqCst) {
        // Stopped while it started: `stop` found the slot empty.
        if let Some(mut c) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        return (StreamEvent::Ended, 0);
    }
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = err.read_to_string(&mut text);
        text
    });
    let frame_len = spec.width as usize * spec.height as usize * 4;
    let mut frames = 0u64;
    loop {
        let mut bgra = vec![0u8; frame_len];
        // Stopped: a frame read meanwhile is not passed on.
        if out.read_exact(&mut bgra).is_err() || stop.load(Ordering::SeqCst) {
            break;
        }
        frames += 1;
        on(StreamEvent::Frame(Decoded { width: spec.width, height: spec.height, bgra }));
    }
    // Nothing reads the frames from here on: an ffmpeg still writing them
    // (a stop seen here before `stop` took the child) ends on the closed pipe
    // and by the kill, instead of being waited for while it waits to write.
    drop(out);
    keys.lock().unwrap_or_else(|e| e.into_inner()).take();
    let status = slot.lock().unwrap_or_else(|e| e.into_inner()).take().and_then(|mut c| {
        if stop.load(Ordering::SeqCst) {
            let _ = c.kill();
        }
        c.wait().ok()
    });
    let errors = errors.join().unwrap_or_default();
    let end = match status {
        _ if stop.load(Ordering::SeqCst) => StreamEvent::Ended,
        _ if frames > 0 => StreamEvent::Ended,
        Some(s) if s.success() => StreamEvent::Failed("no picture".into()),
        _ => {
            let why = errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg stopped").trim().to_owned();
            log::warn!("video stream of {}: {errors}", spec.video);
            StreamEvent::Failed(why)
        }
    };
    (end, frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> StreamSpec {
        StreamSpec {
            video: "/v/video.m3u8".into(),
            audio: Some("/v/audio.m3u8".into()),
            start: 0.,
            width: 854,
            height: 480,
            fps: 30,
            sound: false,
            volume: 0.5,
            fill: false,
            looped: false,
            filter: None,
            gpu: false,
        }
    }

    #[test]
    fn a_background_fills_its_frame_and_loops() {
        let a =
            args(&StreamSpec { fill: true, looped: true, filter: Some("gblur=sigma=2".into()), ..spec() }, Sound::Off, &Decode::Software);
        assert!(a.iter().any(|x| x == "fps=30,scale=854:480:force_original_aspect_ratio=increase,crop=854:480,gblur=sigma=2"));
        let looped = a.iter().position(|x| x == "-stream_loop").unwrap();
        assert_eq!(a[looped + 1], "-1");
        assert!(looped < a.iter().position(|x| x == "-i").unwrap(), "an input option");
        assert!(!args(&spec(), Sound::Off, &Decode::Software).contains(&"-stream_loop".to_string()));
    }

    #[test]
    fn the_graphics_card_decodes_resizes_and_hands_back_only_the_small_frame() {
        let spec = || StreamSpec { gpu: true, ..spec() };
        let a = args(&StreamSpec { fill: true, looped: true, ..spec() }, Sound::Off, &Decode::Vaapi("/dev/dri/renderD128".into()));
        assert!(!a.contains(&"-re".to_string()), "as fast as its frames are taken");
        let at = |x: &str| a.iter().position(|y| y == x).unwrap();
        assert_eq!(a[at("-threads") + 1], "1");
        assert_eq!(a[at("-threads:v") + 1], "1");
        assert!(at("-threads:v") > at("-i"));
        assert_eq!(a[at("-hwaccel_device") + 1], "/dev/dri/renderD128");
        assert!(at("-hwaccel") < at("-i"), "an input option");
        assert_eq!(
            a[at("-vf") + 1],
            "fps=30,scale_vaapi=w=854:h=480:force_original_aspect_ratio=increase:format=bgra:out_range=pc,hwdownload,format=bgra,crop=854:480"
        );
        // Any other card hands its frames to the software filters.
        let a = args(&StreamSpec { fill: true, ..spec() }, Sound::Off, &Decode::Hwaccel("cuda"));
        assert!(a.iter().any(|x| x == "fps=30,scale=854:480:force_original_aspect_ratio=increase,crop=854:480"));
        assert_eq!(gpu_decoders().last(), Some(&Decode::Software), "there is always a way");
    }

    const INPUT: [&str; 5] = ["-threads", "2", "-protocol_whitelist", "file,http,https,tcp,tls,crypto", "-re"];
    const PICTURE: [&str; 11] = [
        "-map",
        "0:v:0",
        "-an",
        "-sn",
        "-vf",
        "fps=30,scale=854:480:force_original_aspect_ratio=decrease,pad=854:480:-1:-1:black",
        "-pix_fmt",
        "bgra",
        "-f",
        "rawvideo",
        "pipe:1",
    ];

    #[test]
    fn the_pulse_output_reads_its_volume_from_stdin() {
        let a = args(&StreamSpec { sound: true, ..spec() }, Sound::Pulse, &Decode::Software);
        let mut want = vec!["-hide_banner", "-loglevel", "error", "-filter_threads", "1"];
        want.extend(INPUT);
        want.extend(["-i", "/v/video.m3u8"]);
        want.extend(INPUT);
        want.extend(["-i", "/v/audio.m3u8"]);
        want.extend(PICTURE);
        want.extend(["-map", "1:a:0", "-vn", "-filter:a", "volume=0.500", "-f", "pulse", "-name", "Heronite", "Trailer"]);
        assert_eq!(a, want);
    }

    #[test]
    fn the_pcm_output_writes_raw_stereo_into_the_pipe() {
        let path = r"\\.\pipe\heronite-pcm-1-0";
        let pipe = Sound::Pcm { path, short_burst: false };
        let a = args(&StreamSpec { sound: true, ..spec() }, pipe, &Decode::Software);
        let mut want = vec!["-nostdin", "-y", "-hide_banner", "-loglevel", "error", "-filter_threads", "1"];
        want.extend(INPUT);
        want.extend(["-i", "/v/video.m3u8"]);
        want.extend(INPUT);
        want.extend(["-i", "/v/audio.m3u8"]);
        want.extend(PICTURE);
        want.extend(["-map", "1:a:0", "-vn", "-ac", "2", "-ar", "48000", "-f", "f32le", path]);
        assert_eq!(a, want, "no volume filter: the sink applies it");

        // The picture's own sound, if it has any, and a loop of both.
        let a = args(&StreamSpec { audio: None, looped: true, ..spec() }, pipe, &Decode::Software);
        let map = a.iter().rposition(|x| x == "-map").unwrap();
        assert_eq!(a[map + 1], "0:a:0?");
        assert_eq!(a.iter().filter(|x| *x == "-stream_loop").count(), 1);
        assert_eq!(a.last().unwrap(), path);
        assert!(!a.contains(&"-readrate_initial_burst".to_string()), "an older ffmpeg does not know it");
    }

    #[test]
    fn an_ffmpeg_that_can_reads_less_at_once_for_the_pcm_output() {
        let a = args(&StreamSpec { sound: true, ..spec() }, Sound::Pcm { path: "pipe", short_burst: true }, &Decode::Software);
        // After each input's `-re`, before its `-i`.
        let at: Vec<usize> = a.iter().enumerate().filter(|(_, x)| *x == "-readrate_initial_burst").map(|(i, _)| i).collect();
        assert_eq!(at.len(), 2, "the picture's input and the sound's");
        for i in at {
            assert_eq!((a[i - 1].as_str(), a[i + 1].as_str()), ("-re", INITIAL_BURST));
        }
        assert!(a.iter().rposition(|x| x == "-readrate_initial_burst") < a.iter().rposition(|x| x == "-i"));
    }

    #[test]
    fn without_sound_there_is_no_second_output() {
        let a = args(&spec(), Sound::Off, &Decode::Software);
        assert_eq!(a[0], "-nostdin");
        assert!(!a.contains(&"-y".to_string()));
        assert_eq!(a.iter().filter(|x| *x == "-map").count(), 1);
        assert_eq!(a.iter().filter(|x| *x == "-i").count(), 1, "the sound's playlist is not read");
        assert_eq!(a.last().unwrap(), "pipe:1");
    }

    #[test]
    fn only_a_run_with_sound_that_failed_before_any_frame_is_retried() {
        let failed = StreamEvent::Failed("Output file does not contain any stream".into());
        assert!(retry_without_sound(true, &failed, 0, false));
        assert!(!retry_without_sound(false, &failed, 0, false), "already without sound");
        assert!(!retry_without_sound(true, &failed, 0, true), "stopped");
        assert!(!retry_without_sound(true, &failed, 3, false), "it played");
        assert!(!retry_without_sound(true, &StreamEvent::Ended, 0, false));
    }
}
