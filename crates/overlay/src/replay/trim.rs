//! Label audio tracks, trim time in the panel or waiting for a manual save,
//! and align achievement clips. FFmpeg copies all streams without re-encoding.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use heronite_data::ffmpeg::{command, Tool};
use heronite_data::proc::Run;

/// Keep every track, even when removing time spent in the overlay. Failures
/// leave the recorder's original file intact.
pub fn finish_later(path: PathBuf, seconds: f64, titles: Vec<String>) {
    if seconds <= 0. && titles.iter().all(|s| s.is_empty()) {
        return;
    }
    let spawned = std::thread::Builder::new().name("replay-trim".into()).spawn(move || {
        heronite_data::proc::idle_priority();
        if heronite_data::ffmpeg::available() {
            if let Err(e) = finish(&path, seconds, &titles) {
                log::warn!("replay: could not finish {}: {e}", path.display());
            }
        }
    });
    if let Err(e) = spawned {
        log::warn!("replay: could not start finishing a replay: {e}");
    }
}

fn finish(path: &Path, seconds: f64, titles: &[String]) -> Result<(), String> {
    let mut keep = None;
    if seconds > 0. {
        let length = duration(path)?;
        if length - seconds >= 1. {
            keep = Some(length - seconds);
        } else if titles.iter().all(String::is_empty) {
            return Err(format!("only {length:.1} s long"));
        }
    }
    copy_segment(path, 0., keep, titles)
}

fn duration(path: &Path) -> Result<f64, String> {
    mp4_duration(path).map_or_else(|| duration_ffprobe(path), Ok)
}

/// Allow for rounding to whole frames and audio packets.
const TOLERANCE: f64 = 0.1;

/// The recorder can start at the preceding keyframe. Even a stream copy
/// that hides this lead-in still needs those frames for decoding. Reject
/// the original in full if any of it precedes the verified game interval.
fn lead_in(length: f64, wanted: f64, covered: Duration) -> Result<f64, String> {
    if !length.is_finite() || length > covered.as_secs_f64() {
        return Err("replay extends beyond verified gameplay".into());
    }
    if length < wanted - TOLERANCE {
        return Err(format!("only {length:.2} s of replay available"));
    }
    Ok((length - wanted).max(0.))
}

/// Validate and trim a staged achievement clip before it reaches the gallery.
pub fn keep_last(path: &Path, seconds: u32, covered: Duration, titles: &[String]) -> Result<(), String> {
    let wanted = f64::from(seconds);
    let extra = lead_in(duration(path)?, wanted, covered)?;
    if extra > TOLERANCE || titles.iter().any(|t| !t.is_empty()) {
        copy_segment(path, extra, Some(wanted), titles)?;
        let trimmed = duration(path)?;
        if !trimmed.is_finite() || (trimmed - wanted).abs() > TOLERANCE {
            return Err(format!("unexpected replay length after trimming: {trimmed:.2} s"));
        }
    }
    Ok(())
}

fn copy_segment(path: &Path, start: f64, keep: Option<f64>, titles: &[String]) -> Result<(), String> {
    let tmp = heronite_data::temps::unique_tmp_path(path);
    let mut cmd = command(Tool::Ffmpeg);
    cmd.args(["-v", "error", "-nostdin", "-threads", "1", "-y"]);
    if start > 0. {
        cmd.args(["-ss", &format!("{start:.6}")]);
    }
    cmd.arg("-i").arg(path);
    if let Some(keep) = keep {
        cmd.args(["-t", &format!("{keep:.3}")]);
    }
    cmd.args(["-map", "0", "-c", "copy", "-movflags", "+faststart"]);
    for (index, title) in titles.iter().enumerate().filter(|(_, t)| !t.is_empty()) {
        // MP4 readers expose the handler name as the track label.
        cmd.arg(format!("-metadata:s:a:{index}")).arg(format!("handler_name={title}"));
    }
    cmd.args(["-f", "mp4"]).arg(&tmp);
    let out = Run::new().timeout(Duration::from_secs(120)).run(&mut cmd).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    if !out.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(out.stderr_text().trim().to_string());
    }
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    if let Some(t) = modified {
        let _ = std::fs::File::options().write(true).open(path).and_then(|f| f.set_modified(t));
    }
    Ok(())
}

/// Reads an MP4's duration straight from its `moov/mvhd` atom (zero subprocesses,
/// seeks past `mdat`). Returns `None` for non-MP4 or fragmented files without
/// a positive movie duration, letting `duration_ffprobe` handle them.
fn mp4_duration(path: &Path) -> Option<f64> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let mut pos = 0u64;
    while pos + 8 <= file_len {
        let (kind, payload_start, box_end) = read_box_header(&mut file, pos, file_len)?;
        if &kind == b"moov" {
            let mut inner = payload_start;
            while inner + 8 <= box_end {
                let (sub_kind, sub_payload, sub_end) = read_box_header(&mut file, inner, box_end)?;
                if &sub_kind == b"mvhd" {
                    return parse_mvhd(&mut file, sub_payload, sub_end);
                }
                inner = sub_end;
            }
            return None;
        }
        pos = box_end;
    }
    None
}

fn read_box_header(file: &mut File, pos: u64, limit: u64) -> Option<([u8; 4], u64, u64)> {
    file.seek(SeekFrom::Start(pos)).ok()?;
    let mut hdr = [0u8; 8];
    file.read_exact(&mut hdr).ok()?;
    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
    let (size, header_len) = match size32 {
        0 => (limit.checked_sub(pos)?, 8u64),
        1 => {
            let mut ext = [0u8; 8];
            file.read_exact(&mut ext).ok()?;
            (u64::from_be_bytes(ext), 16u64)
        }
        n => (u64::from(n), 8u64),
    };
    if size < header_len {
        return None;
    }
    let end = pos.checked_add(size)?.min(limit);
    let payload = pos.checked_add(header_len)?;
    (payload <= end).then_some((kind, payload, end))
}

fn parse_mvhd(file: &mut File, payload_start: u64, end: u64) -> Option<f64> {
    let len = end.checked_sub(payload_start)?;
    if len < 20 {
        return None;
    }
    file.seek(SeekFrom::Start(payload_start)).ok()?;
    let mut buf = [0u8; 32];
    let to_read = (len as usize).min(buf.len());
    file.read_exact(&mut buf[..to_read]).ok()?;
    let (timescale, duration) = match buf[0] {
        0 if to_read >= 20 => {
            let ts = u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]);
            let dur = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
            if dur == u32::MAX {
                return None;
            }
            (u64::from(ts), u64::from(dur))
        }
        1 if to_read >= 32 => {
            let ts = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
            let dur = u64::from_be_bytes([buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31]]);
            if dur == u64::MAX {
                return None;
            }
            (u64::from(ts), dur)
        }
        _ => return None,
    };
    if timescale == 0 || duration == 0 {
        return None;
    }
    Some(duration as f64 / timescale as f64)
}

fn duration_ffprobe(path: &Path) -> Result<f64, String> {
    let mut cmd = command(Tool::Ffprobe);
    cmd.args(["-v", "error", "-show_entries", "format=duration", "-of", "default=noprint_wrappers=1:nokey=1"]).arg(path);
    let out = Run::new().timeout(Duration::from_secs(20)).run(&mut cmd).map_err(|e| e.to_string())?;
    out.stdout_text().trim().parse::<f64>().map_err(|_| format!("ffprobe: {}", out.stderr_text().trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keyframe_before_verified_play_cannot_be_hidden_by_trimming() {
        let covered = Duration::from_secs(31);
        assert!(lead_in(31.4, 30., covered).is_err());
        assert!(lead_in(29., 30., covered).is_err());
        assert!(lead_in(f64::NAN, 30., covered).is_err());
        assert_eq!(lead_in(30., 30., covered), Ok(0.));
        assert_eq!(lead_in(30.75, 30., covered), Ok(0.75));
    }

    #[test]
    fn a_moment_keeps_the_last_thirty_seconds_and_both_audio_tracks() {
        if !heronite_data::ffmpeg::available() {
            eprintln!("Skipping the media fixture because FFmpeg or ffprobe is unavailable");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("replay.mp4");
        let mut sample = command(Tool::Ffmpeg);
        // The first second is white. Trimming from the wrong end leaves it visible.
        let picture = "color=white:s=80x48:r=10:d=31.4,drawbox=color=black:t=fill:enable='gte(t,1)'";
        sample.args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", picture]);
        sample.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono", "-map", "0:v", "-map", "1:a", "-map", "1:a"]);
        sample.args(["-t", "31.4", "-c:v", "mpeg4", "-g", "20", "-c:a", "aac", "-threads", "1"]).arg(&path);
        let out = Run::new().timeout(Duration::from_secs(60)).run(&mut sample).unwrap();
        if !out.success() {
            eprintln!("Skipping the media fixture. This build cannot generate it. {}", out.stderr_text());
            return;
        }
        let first_pixel = || {
            let mut frame = command(Tool::Ffmpeg);
            frame.args(["-v", "error", "-nostdin", "-threads", "1", "-i"]).arg(&path);
            frame.args(["-frames:v", "1", "-threads", "1", "-pix_fmt", "gray", "-f", "rawvideo", "-"]);
            let out = Run::new().timeout(Duration::from_secs(20)).run(&mut frame).unwrap();
            assert!(out.success());
            out.stdout[0]
        };
        assert!(mp4_duration(&path).unwrap() > 31.);
        assert!(first_pixel() > 230);
        assert!(keep_last(&path, 30, Duration::from_secs(31), &[]).is_err());
        keep_last(&path, 30, Duration::from_secs(45), &[]).unwrap();
        assert!(first_pixel() < 20);
        assert!((mp4_duration(&path).unwrap() - 30.).abs() <= TOLERANCE);

        let mut probe = command(Tool::Ffprobe);
        probe.args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"]).arg(&path);
        let out = Run::new().timeout(Duration::from_secs(20)).run(&mut probe).unwrap();
        assert!(out.success());
        assert_eq!(out.stdout_text().lines().collect::<Vec<_>>(), ["video", "audio", "audio"]);
    }

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn reads_mp4_mvhd_duration_v0_and_v1() {
        let dir = tempfile::tempdir().unwrap();

        // Version 0 mvhd placed after mdat (faststart not yet applied).
        let mut mvhd0 = vec![0u8; 20];
        mvhd0[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd0[16..20].copy_from_slice(&34500u32.to_be_bytes());
        let mut mp4 = atom(b"ftyp", b"isom");
        mp4.extend(atom(b"mdat", &[0u8; 64]));
        mp4.extend(atom(b"moov", &atom(b"mvhd", &mvhd0)));
        let p0 = dir.path().join("v0.mp4");
        std::fs::write(&p0, mp4).unwrap();
        assert!((mp4_duration(&p0).unwrap() - 34.5).abs() < 1e-6);

        // Version 1 mvhd.
        let mut mvhd1 = vec![0u8; 32];
        mvhd1[0] = 1;
        mvhd1[20..24].copy_from_slice(&90_000u32.to_be_bytes());
        mvhd1[24..32].copy_from_slice(&2_700_000u64.to_be_bytes());
        let p1 = dir.path().join("v1.mp4");
        std::fs::write(&p1, atom(b"moov", &atom(b"mvhd", &mvhd1))).unwrap();
        assert!((mp4_duration(&p1).unwrap() - 30.0).abs() < 1e-6);

        // Undetermined duration (all-ones per ISO BMFF) must fall back to ffprobe.
        mvhd0[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        let p_unk = dir.path().join("unk.mp4");
        std::fs::write(&p_unk, atom(b"moov", &atom(b"mvhd", &mvhd0))).unwrap();
        assert_eq!(mp4_duration(&p_unk), None);
    }
}
