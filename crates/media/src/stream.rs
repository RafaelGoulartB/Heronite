use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use heronite_data::ffmpeg::{command, Tool};
use heronite_data::proc::{guard, spawn};
use heronite_images::Decoded;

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
}

#[derive(Debug)]
pub enum StreamEvent {
    Frame(Decoded),
    Ended,
    Failed(String),
}

/// A video being played; ffmpeg is ended when it is dropped.
pub struct Stream {
    child: Arc<Mutex<Option<Child>>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    stopped: Arc<AtomicBool>,
}

impl Stream {
    /// Starts playing `spec`, calling `on` from a thread of its own for each
    /// frame, then once with [`StreamEvent::Ended`] or
    /// [`StreamEvent::Failed`] (never after [`stop`](Self::stop)).
    pub fn start(spec: StreamSpec, mut on: impl FnMut(StreamEvent) + Send + 'static) -> Stream {
        let child: Arc<Mutex<Option<Child>>> = Arc::default();
        let stdin: Arc<Mutex<Option<ChildStdin>>> = Arc::default();
        let stopped = Arc::new(AtomicBool::new(false));
        let (slot, keys, stop) = (child.clone(), stdin.clone(), stopped.clone());
        let spawned = std::thread::Builder::new().name("video-stream".into()).spawn(move || {
            let end = run(&spec, &slot, &keys, &stop, &mut on);
            if !stop.load(Ordering::SeqCst) {
                on(end);
            }
        });
        if let Err(e) = spawned {
            log::warn!("video stream thread: {e}");
        }
        Stream { child, stdin, stopped }
    }

    /// Sets the loudness (`0.0..=1.0`) of a stream started with sound;
    /// nothing for one without. Never blocks for long (a line on a pipe).
    pub fn set_volume(&self, volume: f32) {
        if let Some(keys) = self.stdin.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = write!(keys, "c{}", volume_command(volume)).and_then(|_| keys.flush());
        }
    }

    /// Ends ffmpeg; no event comes after this.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(mut c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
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
    heronite_data::ffmpeg::find(Tool::Ffmpeg).is_some()
}

/// [`sound_supported`] once it was asked (it runs ffmpeg: ask it off the UI
/// thread first); `None` before.
pub fn sound_known() -> Option<bool> {
    SOUND.get().copied()
}

static SOUND: OnceLock<bool> = OnceLock::new();

/// Whether ffmpeg can play sound here: Linux with an ffmpeg built with the
/// `pulse` output (asked once). Elsewhere trailers play without sound.
pub fn sound_supported() -> bool {
    *SOUND.get_or_init(|| {
        if !cfg!(target_os = "linux") || !available() {
            return false;
        }
        let out = heronite_data::proc::Run::new()
            .timeout(std::time::Duration::from_secs(5))
            .run(command(Tool::Ffmpeg).args(["-hide_banner", "-devices"]));
        out.is_ok_and(|o| o.stdout_text().lines().any(|l| l.split_whitespace().nth(1) == Some("pulse") && l.trim_start().contains('E')))
    })
}

fn volume_command(volume: f32) -> String {
    format!("volume -1 volume {:.3}\n", volume.clamp(0., 1.))
}

fn args(spec: &StreamSpec) -> Vec<String> {
    let sound = spec.sound && sound_supported();
    // Two decoder threads and one for the filters are plenty for 480p; by
    // default ffmpeg starts dozens and holds about 40 MB more.
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-filter_threads", "1"].map(String::from).to_vec();
    if !sound {
        a.insert(0, "-nostdin".into());
    }
    // A local playlist names files and web addresses side by side.
    let input = |a: &mut Vec<String>, src: &str| {
        a.extend(["-threads", "2", "-protocol_whitelist", "file,http,https,tcp,tls,crypto", "-re"].map(String::from));
        if spec.looped {
            a.extend(["-stream_loop".into(), "-1".into()]);
        }
        if spec.start > 0. {
            a.extend(["-ss".into(), format!("{:.3}", spec.start)]);
        }
        a.extend(["-i".into(), src.to_owned()]);
    };
    input(&mut a, &spec.video);
    let audio_input = match (&spec.audio, sound) {
        (Some(audio), true) => {
            input(&mut a, audio);
            Some("1:a:0")
        }
        (None, true) => Some("0:a:0?"),
        _ => None,
    };
    let (w, h) = (spec.width, spec.height);
    a.extend(["-map".into(), "0:v:0".into(), "-an".into(), "-sn".into()]);
    a.extend([
        "-vf".into(),
        {
            let size = if spec.fill {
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
    if let Some(map) = audio_input {
        a.extend([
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
        ]);
    }
    a
}

fn run(
    spec: &StreamSpec,
    slot: &Mutex<Option<Child>>,
    keys: &Mutex<Option<ChildStdin>>,
    stop: &AtomicBool,
    on: &mut dyn FnMut(StreamEvent),
) -> StreamEvent {
    if !available() {
        return StreamEvent::Failed("ffmpeg is not installed".into());
    }
    let mut cmd = command(Tool::Ffmpeg);
    let sound = spec.sound && sound_supported();
    cmd.args(args(spec)).stdin(if sound { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    guard(&mut cmd);
    let mut child = match spawn(&mut cmd) {
        Ok(c) => c,
        Err(e) => return StreamEvent::Failed(format!("ffmpeg: {e}")),
    };
    let (Some(mut out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        return StreamEvent::Failed("ffmpeg: no output".into());
    };
    *keys.lock().unwrap_or_else(|e| e.into_inner()) = child.stdin.take();
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    if stop.load(Ordering::SeqCst) {
        // Stopped while it started: `stop` found the slot empty.
        if let Some(mut c) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        return StreamEvent::Ended;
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
        if out.read_exact(&mut bgra).is_err() {
            break;
        }
        frames += 1;
        on(StreamEvent::Frame(Decoded { width: spec.width, height: spec.height, bgra }));
    }
    keys.lock().unwrap_or_else(|e| e.into_inner()).take();
    let status = slot.lock().unwrap_or_else(|e| e.into_inner()).take().and_then(|mut c| c.wait().ok());
    let errors = errors.join().unwrap_or_default();
    match status {
        _ if stop.load(Ordering::SeqCst) => StreamEvent::Ended,
        _ if frames > 0 => StreamEvent::Ended,
        Some(s) if s.success() => StreamEvent::Failed("no picture".into()),
        _ => {
            let why = errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg stopped").trim().to_owned();
            log::warn!("video stream of {}: {errors}", spec.video);
            StreamEvent::Failed(why)
        }
    }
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
        }
    }

    #[test]
    fn a_background_fills_its_frame_and_loops() {
        let a = args(&StreamSpec { fill: true, looped: true, filter: Some("gblur=sigma=2".into()), ..spec() });
        assert!(a.iter().any(|x| x == "fps=30,scale=854:480:force_original_aspect_ratio=increase,crop=854:480,gblur=sigma=2"));
        let looped = a.iter().position(|x| x == "-stream_loop").unwrap();
        assert_eq!(a[looped + 1], "-1");
        assert!(looped < a.iter().position(|x| x == "-i").unwrap(), "an input option");
        assert!(!args(&spec()).contains(&"-stream_loop".to_string()));
    }
}
