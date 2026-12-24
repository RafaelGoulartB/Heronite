//! Videos played with sound through the real ffmpeg (and, on Windows, the
//! real default output): `cargo test -p heronite-media --features
//! manual-tests --test stream_sound`. The tone is short and quiet, but it
//! plays on the speakers.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use heronite_data::ffmpeg::{command, Tool};
use heronite_media::stream::{self, Stream, StreamEvent, StreamSpec};

const SECONDS: f64 = 1.5;

/// A clip of `testsrc`, with a 440 Hz tone or without any sound track.
fn clip(dir: &Path, name: &str, sound: bool) -> PathBuf {
    let out = dir.join(name);
    let mut cmd = command(Tool::Ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
        .arg(format!("testsrc=size=320x240:rate=30:duration={SECONDS}"));
    if sound {
        cmd.args(["-f", "lavfi", "-i"]).arg(format!("sine=frequency=440:sample_rate=48000:duration={SECONDS}"));
        cmd.args(["-c:a", "pcm_s16le"]);
    }
    cmd.args(["-c:v", "mpeg4"]).arg(&out);
    let done = cmd.output().unwrap();
    assert!(done.status.success(), "making {name}: {}", String::from_utf8_lossy(&done.stderr));
    out
}

fn spec(video: &Path) -> StreamSpec {
    StreamSpec {
        video: video.to_string_lossy().into_owned(),
        audio: None,
        start: 0.,
        width: 160,
        height: 120,
        fps: 30,
        sound: true,
        volume: 0.03,
        fill: false,
        looped: false,
        filter: None,
        gpu: false,
    }
}

/// Kinds of event: `f` a frame, `e` the end, `x` a failure.
fn start(video: &Path) -> (Stream, Receiver<(char, String)>) {
    let (tx, rx) = channel();
    let s = Stream::start(spec(video), move |ev| {
        let _ = tx.send(match ev {
            StreamEvent::Frame(_) => ('f', String::new()),
            StreamEvent::Ended => ('e', String::new()),
            StreamEvent::Failed(why) => ('x', why),
        });
    });
    (s, rx)
}

/// The frames, then the last event, waiting at most `limit`.
fn until_done(rx: &Receiver<(char, String)>, limit: Duration) -> (usize, (char, String)) {
    let deadline = Instant::now() + limit;
    let mut frames = 0;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(('f', _)) => frames += 1,
            Ok(end) => return (frames, end),
            Err(e) => panic!("no end after {limit:?} ({frames} frames): {e}"),
        }
    }
}

/// Plays the clip with a tone to its end, as the app does.
fn play_tone(toned: &Path, expected_frames: usize) {
    let (s, rx) = start(toned);
    let (frames, end) = until_done(&rx, Duration::from_secs(20));
    assert_eq!(end.0, 'e', "ended: {end:?}");
    assert!(frames + 5 >= expected_frames, "{frames} frames of {expected_frames}");
    // Dropped once ended, as the app does: the end of the sound still plays.
    drop(s);
    #[cfg(windows)]
    windows_output::sinks_ended(Duration::from_secs(3));
    println!("tone: {frames} frames");
}

#[cfg(windows)]
mod windows_output {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use heronite_platform::audio::pcm;
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };

    pub fn has_output() -> bool {
        heronite_platform::audio::read(&[]).is_ok_and(|s| s.default_output.is_some())
    }

    /// Waits until no sink thread is left; how long it took.
    pub fn sinks_ended(limit: Duration) -> Duration {
        let t = Instant::now();
        while pcm::running() > 0 {
            assert!(t.elapsed() < limit, "a sound thread is still running after {limit:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        t.elapsed()
    }

    /// The highest peak of the default output while `run` runs.
    pub fn peak_during(run: impl FnOnce()) -> f32 {
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let meter = std::thread::spawn(move || {
            // SAFETY: balanced below; the interfaces are released before it.
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
            let mut peak = 0f32;
            {
                // SAFETY: COM is initialized on this thread for these calls.
                let meter: IAudioMeterInformation = unsafe {
                    let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER).unwrap();
                    e.GetDefaultAudioEndpoint(eRender, eMultimedia).unwrap().Activate(CLSCTX_ALL, None).unwrap()
                };
                while !done.load(Ordering::SeqCst) {
                    // SAFETY: as above.
                    peak = peak.max(unsafe { meter.GetPeakValue() }.unwrap_or(0.));
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            // SAFETY: this thread's successful CoInitializeEx.
            unsafe { CoUninitialize() };
            peak
        });
        run();
        stop.store(true, Ordering::SeqCst);
        meter.join().unwrap()
    }
}

/// One test: the cases share the output and the sinks' counters.
#[test]
fn videos_play_with_their_sound_and_stop_at_once() {
    if !stream::available() {
        return eprintln!("ffmpeg not found; skipped");
    }
    if cfg!(windows) {
        assert!(stream::sound_supported(), "sound wherever ffmpeg is");
        assert_eq!(stream::sound_known(), Some(true));
    } else if !stream::sound_supported() {
        eprintln!("this ffmpeg has no pulse output: the videos play without sound");
    }
    let dir = tempfile::tempdir().unwrap();
    let toned = clip(dir.path(), "tone.mkv", true);
    let silent = clip(dir.path(), "silent.mkv", false);
    let expected_frames = (SECONDS * 30.) as usize;

    // A clip with sound: its picture, and its sound on the output.
    #[cfg(windows)]
    let (played, output) = (heronite_platform::audio::pcm::frames_played(), windows_output::has_output());
    #[cfg(windows)]
    {
        let peak = windows_output::peak_during(|| play_tone(&toned, expected_frames));
        let sent = heronite_platform::audio::pcm::frames_played() - played;
        println!("tone: {sent} sound frames to WASAPI, output peak {peak:.4}");
        if output {
            let want = (SECONDS * 48_000.) as u64;
            assert!(sent * 10 >= want * 9, "{sent} of {want} sound frames reached the output");
            assert!(sent <= want + 4_800, "{sent} sound frames for {want}");
            assert!(peak > 0., "the output stayed silent (is it muted?)");
        } else {
            eprintln!("no sound output on this PC: only the picture was checked");
        }
    }
    #[cfg(not(windows))]
    play_tone(&toned, expected_frames);

    // A clip with no sound track still plays: again, without sound.
    let (s, rx) = start(&silent);
    let (frames, end) = until_done(&rx, Duration::from_secs(20));
    assert_eq!(end.0, 'e', "ended: {end:?}");
    assert!(frames + 5 >= expected_frames, "{frames} frames of {expected_frames}");
    drop(s);
    println!("silent: {frames} frames");

    // Skipped while playing: stop returns at once, nothing comes after it.
    #[cfg(windows)]
    windows_output::sinks_ended(Duration::from_secs(3));
    #[cfg(windows)]
    let played = heronite_platform::audio::pcm::frames_played();
    let (s, rx) = start(&toned);
    let (first, _) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(first, 'f');
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    s.stop();
    let stopping = t.elapsed();
    #[cfg(windows)]
    let cut = windows_output::sinks_ended(Duration::from_millis(500));
    // Events sent before `stop` returned may still be in the channel.
    std::thread::sleep(Duration::from_millis(50));
    let late: Vec<_> = rx.try_iter().collect();
    assert!(late.iter().all(|e| e.0 == 'f'), "only frames sent before the stop: {late:?}");
    std::thread::sleep(Duration::from_millis(1_000));
    assert!(rx.try_recv().is_err(), "an event after stop");
    assert!(stopping < Duration::from_millis(500), "stop took {stopping:?}");
    #[cfg(windows)]
    {
        let sent = heronite_platform::audio::pcm::frames_played() - played;
        println!("stop: {stopping:?}, sound thread ended {cut:?} later, {sent} sound frames before");
        assert!(sent < (SECONDS * 48_000.) as u64 * 7 / 10, "the sound was cut: {sent} frames");
    }
    #[cfg(not(windows))]
    println!("stop: {stopping:?}");
    drop(s);

    // A missing file fails, once, and leaves nothing behind.
    let t = Instant::now();
    let (s, rx) = start(&dir.path().join("missing.mkv"));
    let (frames, end) = until_done(&rx, Duration::from_secs(20));
    assert_eq!((frames, end.0), (0, 'x'), "{end:?}");
    println!("missing: failed in {:?}: {}", t.elapsed(), end.1);
    #[cfg(windows)]
    windows_output::sinks_ended(Duration::from_secs(1));
    std::thread::sleep(Duration::from_millis(200));
    assert!(rx.try_recv().is_err(), "one event only");
    drop(s);
}
