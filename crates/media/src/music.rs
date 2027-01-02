//! One audio-only FFmpeg process for the console. The worker owns the process
//! and output device, including waiting for them to close on a track change.
use std::collections::{hash_map::RandomState, VecDeque};
use std::hash::BuildHasher;
use std::io;
#[cfg(not(windows))]
use std::io::Write;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use heronite_data::console_theme::{MusicOrder, MusicPlaylist};
use heronite_data::ffmpeg::{command, Tool};
use heronite_data::proc::{guard, spawn};
#[cfg(windows)]
use heronite_platform::audio::pcm;

pub const EXTENSIONS: &[&str] = &["mp3", "ogg", "flac", "wav"];

pub fn supported(path: &Path) -> bool {
    path.is_absolute() && path.extension().and_then(|s| s.to_str()).is_some_and(|s| EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(s)))
}

const SETTLE: Duration = Duration::from_millis(700);
const FADE: Duration = Duration::from_millis(500);
const STEP: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Dependency,
    Output,
    File,
}

#[derive(Default)]
struct Request {
    playlist: Option<MusicPlaylist>,
    volume: u8,
}

/// Dropping the sender interrupts both the settle timer and looping playback.
pub struct Player {
    tx: Sender<Request>,
}

impl Player {
    pub fn new(on_error: impl Fn(Failure) + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("console-music".into()).spawn(move || worker(rx, on_error))?;
        Ok(Self { tx })
    }

    /// None fades out when the newly focused game has no music.
    pub fn select(&self, playlist: Option<&MusicPlaylist>, volume: u8) {
        let _ = self.tx.send(Request { playlist: playlist.filter(|p| !p.tracks.is_empty()).cloned(), volume: volume.min(100) });
    }
}

struct Track {
    child: Child,
    #[cfg(windows)]
    sink: pcm::Sink,
}

impl Track {
    fn open(path: &Path, looped: bool) -> Result<Self, Failure> {
        if !supported(path) || !path.is_file() {
            return Err(Failure::File);
        }
        if !crate::stream::sound_supported() {
            return Err(Failure::Dependency);
        }
        let mut cmd = command(Tool::Ffmpeg);
        // Reject playlists and network protocols even for renamed files.
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-filter_threads",
            "1",
            "-threads",
            "1",
            "-re",
            "-stream_loop",
            if looped { "-1" } else { "0" },
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mp3,ogg,flac,wav",
            "-i",
        ])
        .arg(path)
        .args(["-map", "0:a:0", "-vn"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(windows)]
        let sink = {
            let sink = pcm::Sink::open(0.).map_err(|_| Failure::Output)?;
            cmd.stdin(Stdio::null()).args(["-ac", "2", "-ar", "48000", "-f", "f32le", sink.path()]);
            sink
        };
        #[cfg(not(windows))]
        cmd.stdin(Stdio::piped()).args(["-filter:a", "volume=0", "-f", "pulse", "-name", "Heronite", "Music"]);
        guard(&mut cmd);
        let child = spawn(&mut cmd).map_err(|_| Failure::Output)?;
        Ok(Self {
            child,
            #[cfg(windows)]
            sink,
        })
    }

    fn volume(&mut self, value: f32) {
        #[cfg(windows)]
        self.sink.set_volume(value);
        #[cfg(not(windows))]
        if let Some(keys) = self.child.stdin.as_mut() {
            let _ = write!(keys, "c{}", crate::stream::volume_command(value)).and_then(|_| keys.flush());
        }
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct Selection {
    wanted: Request,
    due: Option<Instant>,
}

impl Selection {
    fn update(&mut self, next: Request, now: Instant) {
        if self.wanted.playlist != next.playlist {
            self.due = next.playlist.as_ref().map(|_| now + SETTLE);
        }
        self.wanted = next;
    }
}

/// Sequential cycles or shuffled cycles, excluding unreadable tracks until
/// the next selection. A shuffled cycle never repeats its last track first.
struct Cycle {
    playlist: MusicPlaylist,
    remaining: VecDeque<usize>,
    failed: Vec<bool>,
    previous: Option<usize>,
}

impl Cycle {
    fn new(playlist: MusicPlaylist) -> Self {
        Self { failed: vec![false; playlist.tracks.len()], playlist, remaining: VecDeque::new(), previous: None }
    }

    fn next(&mut self) -> Option<usize> {
        if self.remaining.is_empty() {
            let mut order: Vec<_> = (0..self.failed.len()).filter(|&i| !self.failed[i]).collect();
            if self.playlist.order == MusicOrder::Random {
                let rng = RandomState::new();
                for i in (1..order.len()).rev() {
                    order.swap(i, (rng.hash_one(i) % (i as u64 + 1)) as usize);
                }
                if order.len() > 1 && order.first().copied() == self.previous {
                    order.swap(0, 1);
                }
            }
            self.remaining = order.into();
        }
        let index = self.remaining.pop_front()?;
        self.previous = Some(index);
        Some(index)
    }

    fn failed(&mut self, index: usize) {
        self.failed[index] = true;
        self.remaining.retain(|&i| i != index);
    }
}

fn worker(rx: Receiver<Request>, on_error: impl Fn(Failure)) {
    let mut selection = Selection::default();
    let mut cycle: Option<Cycle> = None;
    let mut playing: Option<(usize, Track)> = None;
    let mut level = 0.0_f32;
    let mut last = Instant::now();
    let mut wait = None;
    let mut fade_level = 0.0_f32;
    loop {
        let message = match wait {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(timeout) => rx.recv_timeout(timeout),
        };
        let now = Instant::now();
        match message {
            Ok(next) => {
                // Time spent waiting at a steady volume is not part of a new fade.
                if wait != Some(STEP) {
                    last = now;
                }
                selection.update(next, now);
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let wanted = &selection.wanted;
        let delta = now.duration_since(last).as_secs_f32() / FADE.as_secs_f32();
        last = now;
        wait = None;
        if let Some((index, track)) = &mut playing {
            let staying = cycle.as_ref().map(|c| &c.playlist) == wanted.playlist.as_ref();
            if staying {
                selection.due = None;
            }
            let volume = f32::from(wanted.volume) / 100.;
            let target = if staying { volume } else { 0. };
            if staying {
                fade_level = volume.max(level);
            }
            let amount = delta * fade_level;
            let next = level + (target - level).clamp(-amount, amount);
            match track.child.try_wait() {
                Ok(None) if staying || next > 0.001 => {
                    if next != level {
                        track.volume(next);
                        level = next;
                    }
                    wait = Some(if level == target { Duration::from_millis(100) } else { STEP });
                    continue;
                }
                Ok(None) => {}
                status if staying => {
                    // A normal end advances the playlist; a bad file is skipped.
                    if !matches!(status, Ok(Some(exit)) if exit.success()) {
                        if let Some(c) = &mut cycle {
                            c.failed(*index);
                        }
                        on_error(Failure::File);
                    }
                    selection.due = Some(now);
                }
                _ => {}
            }
            playing = None;
        }
        if wanted.playlist.is_none() {
            cycle = None;
        }
        if let (Some(due), Some(playlist)) = (selection.due, &wanted.playlist) {
            if due > now {
                wait = Some(due - now);
                continue;
            }
            selection.due = None;
            if cycle.as_ref().map(|c| &c.playlist) != Some(playlist) {
                cycle = Some(Cycle::new(playlist.clone()));
            }
            let c = cycle.as_mut().expect("playlist selected");
            if let Some(index) = c.next() {
                match Track::open(Path::new(&playlist.tracks[index]), playlist.tracks.len() == 1) {
                    Ok(track) => {
                        playing = Some((index, track));
                        last = Instant::now();
                        level = 0.;
                        fade_level = f32::from(wanted.volume) / 100.;
                        wait = Some(STEP);
                    }
                    Err(Failure::File) => {
                        c.failed(index);
                        on_error(Failure::File);
                        // Yield to new selections between failures.
                        selection.due = Some(Instant::now());
                        wait = Some(STEP);
                    }
                    Err(error @ (Failure::Dependency | Failure::Output)) => {
                        on_error(error);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(path: &str, volume: u8) -> Request {
        Request { playlist: Some(MusicPlaylist { tracks: vec![path.into()], ..Default::default() }), volume }
    }

    #[test]
    fn only_the_last_selection_settles_and_volume_does_not_restart_it() {
        let now = Instant::now();
        let mut s = Selection::default();
        s.update(request("one", 30), now);
        s.update(request("two", 30), now + STEP);
        s.update(request("two", 45), now + STEP * 2);
        assert_eq!(s.due, Some(now + STEP + SETTLE));
        assert_eq!(s.wanted.volume, 45);
        s.update(Request::default(), now + STEP * 3);
        assert_eq!(s.due, None);
    }

    #[test]
    fn cancelling_a_pending_selection_exits_without_opening_a_track() {
        let (tx, rx) = mpsc::channel();
        tx.send(request("missing.mp3", 30)).unwrap();
        drop(tx);
        worker(rx, |_| panic!("unwanted playback"));
    }

    #[test]
    #[ignore = "requires FFmpeg and a working audio output"]
    fn local_music_loops_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silent music.wav");
        let made = command(Tool::Ffmpeg)
            .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "0.25"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        #[cfg(windows)]
        let before = pcm::frames_played();
        let (tx, rx) = mpsc::channel();
        let player = Player::new(move |error| {
            let _ = tx.send(error);
        })
        .unwrap();
        let list = MusicPlaylist { tracks: vec![path.to_string_lossy().into_owned()], ..Default::default() };
        player.select(Some(&list), 30);
        std::thread::sleep(SETTLE + Duration::from_secs(2));
        assert!(rx.try_recv().is_err());
        #[cfg(windows)]
        assert!(pcm::frames_played() - before > 12_000, "expected more than one pass through the clip");
        // Finite playback must advance to the missing track, skip it, and
        // continue playing the remaining files instead of stopping.
        let second = dir.path().join("second.wav");
        std::fs::copy(&path, &second).unwrap();
        let missing = dir.path().join("missing.wav");
        let list = MusicPlaylist {
            order: MusicOrder::Sequential,
            tracks: vec![path, missing, second].into_iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        };
        player.select(Some(&list), 30);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(Failure::File));
        #[cfg(windows)]
        let advanced = pcm::frames_played();
        std::thread::sleep(Duration::from_secs(3));
        assert!(rx.try_recv().is_err(), "failed entries must not be retried within the selected playlist");
        #[cfg(windows)]
        assert!(pcm::frames_played() - advanced > 12_000, "the remaining tracks must continue playing");
        drop(player);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Err(RecvTimeoutError::Disconnected));
        #[cfg(windows)]
        {
            let until = Instant::now() + Duration::from_secs(2);
            while pcm::running() > 0 && Instant::now() < until {
                std::thread::sleep(STEP);
            }
            assert_eq!(pcm::running(), 0);
        }
    }

    #[test]
    fn sequential_cycles_skip_failed_tracks() {
        let mut cycle = Cycle::new(MusicPlaylist { tracks: vec!["one".into(), "two".into(), "three".into()], ..Default::default() });
        assert_eq!(cycle.next(), Some(0));
        assert_eq!(cycle.next(), Some(1));
        cycle.failed(1);
        assert_eq!(cycle.next(), Some(2));
        assert_eq!(cycle.next(), Some(0));
        assert_eq!(cycle.next(), Some(2));
        cycle.failed(0);
        cycle.failed(2);
        assert_eq!(cycle.next(), None);
    }

    #[test]
    fn random_cycles_play_every_track_and_do_not_repeat_at_the_boundary() {
        let mut cycle = Cycle::new(MusicPlaylist { tracks: vec!["one".into(), "two".into(), "three".into()], order: MusicOrder::Random });
        let mut previous = None;
        for _ in 0..50 {
            let mut batch: Vec<_> = (0..3).map(|_| cycle.next().unwrap()).collect();
            assert_ne!(previous, batch.first().copied());
            previous = batch.last().copied();
            batch.sort_unstable();
            assert_eq!(batch, [0, 1, 2]);
        }
    }

    #[test]
    fn only_local_audio_files_are_accepted() {
        for ext in ["Mp3", "FLAC", "wav", "ogg"] {
            assert!(supported(&std::env::temp_dir().join(format!("local music.{ext}"))));
        }
        assert!(!supported(Path::new("https://example.org/a.mp3")));
        assert!(!supported(&std::env::temp_dir().join("playlist.m3u")));
    }
}
