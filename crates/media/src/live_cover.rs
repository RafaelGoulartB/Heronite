//! Animated covers, made ready to play. SteamGridDB's are WebPs, PNGs and
//! GIFs of 10 to 40 MB, which no graphics card decodes and which cost a
//! processor core a good part of its time each. So one is converted once, into
//! a small H.264 (else VP9) video in the cache, which the card then decodes
//! ([`crate::stream`], `gpu`). Videos are converted too: whatever their codec
//! and size, what plays is something every card can decode, no larger than a
//! cover is drawn.
//!
//! Pictures are read by the `image` crate and not by ffmpeg, whose older
//! versions cannot read an animated WebP at all.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use heronite_data::ffmpeg::{command, Tool};
use heronite_data::proc::{guard, spawn, Run};
use heronite_images::animation::{frames, Motion};
use sha2::{Digest, Sha256};

/// Frames a second of a converted cover, and of how it plays.
pub const FPS: u32 = 30;
/// The longest a cover plays before it starts again.
const MAX_SECONDS: u32 = 60;
/// The largest side of a converted cover, px.
const MAX_SIDE: u32 = 960;
/// Part of each converted file's name: raised when the conversion changes.
const VERSION: u32 = 1;
const EXT: &str = "mkv";

/// ffmpeg's encoders tried in turn (some builds have no x264), with the
/// options that make a sharp file quickly.
const ENCODERS: [&[&str]; 2] = [
    &["-c:v", "libx264", "-preset", "veryfast", "-crf", "19", "-threads", "4"],
    &["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "6", "-row-mt", "1", "-crf", "26", "-b:v", "0", "-threads", "4"],
];

/// A cover ready to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Converted {
    pub video: PathBuf,
    /// How many frames it has, [`FPS`] a second.
    pub frames: u32,
}

/// The video that plays for the animated file `source`, converted into `dir`
/// unless it already is. Blocking: a few seconds the first time.
/// A cancelled conversion is discarded, never published as a partial loop.
pub fn prepare(source: &Path, motion: Motion, dir: &Path, cancelled: &dyn Fn() -> bool) -> Result<Converted, String> {
    if cancelled() {
        return Err("cancelled".into());
    }
    let dest = dir.join(file_name(source)?);
    if let Ok(f) = std::fs::File::options().append(true).open(&dest) {
        // Its age is when it was last used (`evict`).
        let _ = f.set_modified(std::time::SystemTime::now());
        // One that cannot be read is made again.
        if let Ok(frames) = count_frames(&dest) {
            return Ok(Converted { video: dest, frames });
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // `.tmp-`: left behind by a crash, `evict` deletes it.
    // A cancelled encoder may still be exiting when this file is requested again.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".tmp-{}-{id}-{}", std::process::id(), dest.file_name().unwrap_or_default().to_string_lossy()));
    let started = std::time::Instant::now();
    let mut result = Err(String::new());
    for encoder in ENCODERS {
        result = convert(source, motion, encoder, &tmp, cancelled);
        if cancelled() {
            result = Err("cancelled".into());
            break;
        }
        if result.is_ok() {
            break;
        }
    }
    let result = result.and_then(|()| count_frames(&tmp)).and_then(|n| std::fs::rename(&tmp, &dest).map(|()| n).map_err(|e| e.to_string()));
    let frames = match result {
        Ok(frames) => frames,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    log::info!("animated cover {} converted in {:?}", source.display(), started.elapsed());
    Ok(Converted { video: dest, frames })
}

/// Counted without decoding them.
fn count_frames(video: &Path) -> Result<u32, String> {
    let mut cmd = command(Tool::Ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-i"]).arg(video).args(["-map", "0:v:0", "-c", "copy", "-progress", "pipe:1"]);
    let out = Run::new().timeout(Duration::from_secs(20)).run(cmd.args(["-f", "null", "-"])).map_err(|e| format!("ffmpeg: {e}"))?;
    let frames = out.stdout_text().lines().rev().find_map(|l| l.strip_prefix("frame=")?.trim().parse().ok());
    frames.filter(|n| *n > 0).ok_or_else(|| "the converted cover has no frames".into())
}

/// Deletes the converted covers least recently used until they take at most
/// `max_bytes`.
pub fn evict(dir: &Path, max_bytes: u64) -> std::io::Result<heronite_images::EvictStats> {
    heronite_images::evict_oldest(dir, max_bytes, |name| name.ends_with(EXT))
}

/// Named by the file and its state, so a cover replaced in place converts again.
fn file_name(source: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let mut h = Sha256::new();
    h.update(source.as_os_str().as_encoded_bytes());
    h.update(format!("|{}|{mtime}|{VERSION}", meta.len()));
    let hex: String = h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect();
    Ok(format!("{hex}.{EXT}"))
}

fn convert(source: &Path, motion: Motion, encoder: &[&str], dest: &Path, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if motion == Motion::Video {
        let mut cmd = encode(&["-t", &MAX_SECONDS.to_string(), "-i", &source.to_string_lossy()], encoder, dest);
        let out = Run::new().poll(cancelled).run(&mut cmd).map_err(|e| format!("ffmpeg: {e}"))?;
        return finish(out.success(), &out.stderr);
    }
    let mut frames = frames(source, motion).map_err(|e| e.to_string())?.map_while(|f| match f {
        Ok(f) => Some(f),
        // A file cut short plays what there is of it.
        Err(e) => {
            log::warn!("animated cover {}: {e}", source.display());
            None
        }
    });
    let first = frames.next().ok_or("no frame could be read")?;
    let (w, h) = first.buffer().dimensions();
    let size = format!("{w}x{h}");
    let rate = FPS.to_string();
    let input = ["-f", "rawvideo", "-pixel_format", "rgba", "-video_size", &size, "-framerate", &rate, "-i", "pipe:0"];
    let mut cmd = encode(&input, encoder, dest);
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = spawn(guard(&mut cmd)).map_err(|e| format!("ffmpeg: {e}"))?;
    let sent = child.stdin.take().ok_or_else(|| "ffmpeg: no input".to_string()).map(|pipe| {
        // ffmpeg ending early closes the pipe; `finish` says why it did.
        let _ = send(pipe, std::iter::once(first).chain(frames), (w, h), cancelled);
    });
    if cancelled() {
        let _ = child.kill();
    }
    let out = child.wait_with_output().map_err(|e| format!("ffmpeg: {e}"))?;
    finish(out.status.success(), &out.stderr).and(sent)
}

/// Writes `frames` at [`FPS`], each as often as its delay asks for.
fn send(
    mut pipe: ChildStdin,
    frames: impl Iterator<Item = image::Frame>,
    size: (u32, u32),
    cancelled: &dyn Fn() -> bool,
) -> std::io::Result<()> {
    let mut until = Duration::ZERO;
    let mut written = 0u32;
    for frame in frames {
        until += delay(frame.delay());
        let mut px = frame.into_buffer();
        if px.dimensions() != size {
            continue;
        }
        over_black(&mut px);
        while written < MAX_SECONDS * FPS && Duration::from_secs(1) * written / FPS < until {
            if cancelled() {
                return Ok(());
            }
            pipe.write_all(&px)?;
            written += 1;
        }
        if written >= MAX_SECONDS * FPS {
            break;
        }
    }
    pipe.flush()
}

/// How long a frame shows: as browsers do, one that asks for next to nothing
/// (10 ms or less) gets a tenth of a second.
fn delay(d: image::Delay) -> Duration {
    let d = Duration::from(d);
    if d <= Duration::from_millis(10) {
        Duration::from_millis(100)
    } else {
        d
    }
}

/// The video has no transparency: what is see-through turns black, instead of
/// the colour that happens to be under it.
fn over_black(px: &mut image::RgbaImage) {
    for p in px.pixels_mut().filter(|p| p.0[3] != 255) {
        let a = u16::from(p.0[3]);
        for c in &mut p.0[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
        p.0[3] = 255;
    }
}

fn encode(input: &[&str], encoder: &[&str], dest: &Path) -> Command {
    let size = format!(
        "fps={FPS},scale=w='min({MAX_SIDE},iw)':h='min({MAX_SIDE},ih)':force_original_aspect_ratio=decrease:force_divisible_by=2\
         :out_color_matrix=bt709:out_range=tv,format=yuv420p"
    );
    let mut cmd = command(Tool::Ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(input)
        .args(["-map", "0:v:0", "-an", "-sn", "-vf", &size])
        .args(encoder)
        .args(["-g", "60", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"])
        .args(["-f", "matroska"])
        .arg(dest);
    cmd
}

fn finish(success: bool, stderr: &[u8]) -> Result<(), String> {
    if success {
        return Ok(());
    }
    let errors = String::from_utf8_lossy(stderr);
    Err(errors.lines().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg could not convert it").trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::{Stream, StreamEvent, StreamSpec};
    use image::codecs::gif::GifEncoder;

    #[test]
    fn a_frame_that_asks_for_no_time_gets_a_tenth_of_a_second() {
        let ms = |n| delay(image::Delay::from_numer_denom_ms(n, 1)).as_millis();
        assert_eq!((ms(0), ms(10), ms(20), ms(33)), (100, 100, 20, 33));
    }

    #[test]
    fn what_is_see_through_turns_black() {
        let mut px = image::RgbaImage::from_raw(3, 1, vec![200, 100, 50, 0, 200, 100, 50, 255, 200, 100, 50, 128]).unwrap();
        over_black(&mut px);
        assert_eq!(px.into_raw(), [0, 0, 0, 255, 200, 100, 50, 255, 100, 50, 25, 255]);
    }

    /// An animated picture becomes a video of its colours that loops, through
    /// whatever decodes here (the graphics card, else software).
    #[test]
    fn an_animated_picture_converts_once_and_plays_in_a_loop() {
        if heronite_data::ffmpeg::find(Tool::Ffmpeg).is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("cover.png");
        let mut gif = GifEncoder::new(std::fs::File::create(&source).unwrap());
        for c in [[220u8, 30, 30, 255], [30, 30, 220, 255]] {
            let px = image::RgbaImage::from_pixel(300, 450, image::Rgba(c));
            gif.encode_frame(image::Frame::from_parts(px, 0, 0, image::Delay::from_numer_denom_ms(200, 1))).unwrap();
        }
        drop(gif);
        let cache = dir.path().join("cache");
        let encoders = command(Tool::Ffmpeg).args(["-hide_banner", "-encoders"]).output().unwrap();
        let available = String::from_utf8_lossy(&encoders.stdout);
        if !ENCODERS.iter().any(|encoder| available.split_whitespace().any(|s| s == encoder[1])) {
            return;
        }
        let polls = std::cell::Cell::new(0);
        let stop = || {
            polls.set(polls.get() + 1);
            polls.get() >= 4
        };
        assert_eq!(prepare(&source, Motion::Gif, &cache, &stop).unwrap_err(), "cancelled");
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0, "no partial files after cancellation");
        let converted = prepare(&source, Motion::Gif, &cache, &|| false).expect("convert with an available encoder");
        assert_eq!(converted.frames, 2 * FPS / 5, "two frames of 0.2 s");
        let video = converted.video.clone();
        let made = std::fs::metadata(&video).unwrap().len();
        assert_eq!(prepare(&source, Motion::Gif, &cache, &|| false).unwrap(), converted);
        assert_eq!(std::fs::metadata(&video).unwrap().len(), made);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1, "nothing left behind");

        let (tx, rx) = std::sync::mpsc::channel();
        let spec = StreamSpec {
            video: video.to_string_lossy().into_owned(),
            audio: None,
            start: 0.,
            width: 200,
            height: 300,
            fps: FPS,
            sound: false,
            volume: 0.,
            fill: true,
            looped: true,
            filter: None,
            gpu: true,
        };
        let stream = Stream::start(spec.clone(), move |ev| {
            let _ = tx.send(ev);
        });
        // Red, blue, and red again: it went round.
        let mut seen = String::new();
        while seen != "rbr" {
            match rx.recv_timeout(Duration::from_secs(20)).expect("a frame") {
                StreamEvent::Frame(f) => {
                    assert_eq!((f.width, f.height), (200, 300));
                    let at = (150 * 200 + 100) * 4;
                    let near = |v: u8, want: u8| v.abs_diff(want) < 14;
                    let (b, g, r) = (f.bgra[at], f.bgra[at + 1], f.bgra[at + 2]);
                    let c = if near(r, 220) && near(g, 30) && near(b, 30) {
                        'r'
                    } else if near(r, 30) && near(g, 30) && near(b, 220) {
                        'b'
                    } else {
                        panic!("colours changed: {r} {g} {b}");
                    };
                    if !seen.ends_with(c) {
                        seen.push(c);
                    }
                }
                end => panic!("{end:?}"),
            }
        }
        stream.stop();

        // Start in the blue half. The first complete pass must start
        // from red and be followed by blue again.
        let (tx, rx) = std::sync::mpsc::channel();
        let resumed = Stream::start(StreamSpec { start: 0.3, ..spec }, move |ev| {
            let _ = tx.send(ev);
        });
        for i in 0..16 {
            let StreamEvent::Frame(frame) = rx.recv_timeout(Duration::from_secs(10)).unwrap() else { panic!("expected a frame") };
            assert_eq!(frame.bgra[0] > frame.bgra[2], !(3..9).contains(&i) && i < 15, "blue at frame {i}");
        }
        resumed.stop();
    }
}
