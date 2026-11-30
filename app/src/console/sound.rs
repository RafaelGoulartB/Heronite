//! Console mode's UI sounds (`controls.sounds`): four short sounds written as
//! WAV files in the cache folder and played by whatever player the system has
//! (`pw-play`, `paplay`, `aplay`) on Linux, and by winmm's `PlaySound` on
//! Windows. A worker thread does all of it (finding the player, writing the
//! files, starting the sound), so a press never waits; the app has one such
//! thread, started with the first sound.
//!
//! The sounds come from "UI Utility Pack Vol 1" by JC Sounds (CC BY 4.0, see
//! THIRD-PARTY-NOTICES.md), cut, faded, low-passed and levelled by
//! `scripts/console-sounds.py` into `assets/sounds/console`, a set per style
//! (`controls.soundStyle`): Classic (quick ticks and blips, the default) and
//! Retro (low notes like an old game console's; `soft` in theme files). The
//! script sets how loud they are next to each other; the volume
//! (`controls.soundVolume`) scales them all. The files are named after the
//! style, the volume and [`VERSION`], so a change never plays a stale file
//! and one nobody asked for is never written.

#[cfg(not(windows))]
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use heronite_data::console_theme::{ControlOptions, SoundStyle, SOUND_VOLUME};

use super::Pad;

/// Part of every file name: bumped when the sounds change, so the old files
/// are not played (and are deleted).
const VERSION: u32 = 5;

/// The level the sounds play at, at full volume (the files peak at 0.6
/// typically, never past 0.98).
const LEVEL: f32 = 0.3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sound {
    Move,
    Confirm,
    Back,
    Tab,
}

impl Sound {
    const ALL: [Sound; 4] = [Sound::Move, Sound::Confirm, Sound::Back, Sound::Tab];

    fn name(self) -> &'static str {
        match self {
            Sound::Move => "move",
            Sound::Confirm => "confirm",
            Sound::Back => "back",
            Sound::Tab => "tab",
        }
    }

    /// The sound as `style` has it: a 44.1 kHz mono 16-bit WAV.
    fn sample(self, style: SoundStyle) -> &'static [u8] {
        macro_rules! wav {
            ($style:literal) => {
                match self {
                    Sound::Move => include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/sounds/console/", $style, "-move.wav")),
                    Sound::Confirm => {
                        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/sounds/console/", $style, "-confirm.wav"))
                    }
                    Sound::Back => include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/sounds/console/", $style, "-back.wav")),
                    Sound::Tab => include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/sounds/console/", $style, "-tab.wav")),
                }
            };
        }
        match style {
            SoundStyle::Classic => wav!("classic"),
            SoundStyle::Retro => wav!("retro"),
        }
    }

    /// The least time between two plays: a held direction repeats every
    /// ~85 ms, which would be a buzz.
    fn gap(self) -> Duration {
        match self {
            Sound::Move => Duration::from_millis(110),
            _ => Duration::from_millis(40),
        }
    }
}

/// What a press sounds like (`None`: silent, like the right stick).
pub fn for_pad(pad: Pad) -> Option<Sound> {
    match pad {
        Pad::Up | Pad::Down | Pad::Left | Pad::Right => Some(Sound::Move),
        Pad::A | Pad::X | Pad::Y | Pad::Start | Pad::Select | Pad::LT | Pad::RT => Some(Sound::Confirm),
        Pad::B => Some(Sound::Back),
        Pad::LB | Pad::RB => Some(Sound::Tab),
        Pad::ScrollUp | Pad::ScrollDown | Pad::ScrollLeft | Pad::ScrollRight => None,
    }
}

/// What the sounds are played with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    pub style: SoundStyle,
    /// Percent, [`SOUND_VOLUME`].
    pub volume: u8,
}

impl Settings {
    pub fn of(c: &ControlOptions) -> Self {
        Self { style: c.sound_style, volume: c.sound_volume.clamp(SOUND_VOLUME.0, SOUND_VOLUME.1) }
    }

    /// The factor on a sound's level: steeper than linear, as loudness is.
    fn gain(self) -> f32 {
        (f32::from(self.volume) / 100.).powf(1.5)
    }

    fn file(self, sound: Sound) -> String {
        format!("v{VERSION}-{}-{}-{}.wav", self.style.as_str(), self.volume, sound.name())
    }
}

/// The recordings' rate.
const RATE: u32 = 44_100;

/// Where a WAV's samples start: the recordings have a plain 44-byte header.
const HEADER: usize = 44;

/// `recording` (a WAV of [`RATE`]) as a WAV scaled by `gain` (0..=1).
fn wav(recording: &[u8], gain: f32) -> Vec<u8> {
    let samples = recording.get(HEADER..).unwrap_or_default();
    let data = (samples.len() / 2 * 2) as u32;
    let mut out = Vec::with_capacity(HEADER + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for c in samples.as_chunks::<2>().0 {
        let s = f32::from(i16::from_le_bytes([c[0], c[1]])) * gain;
        out.extend_from_slice(&(s.round() as i16).to_le_bytes());
    }
    out
}

/// The first player found on `path`, with the arguments that make it quiet
/// and play one file.
#[cfg(not(windows))]
fn pick_player(path: &OsStr, exists: impl Fn(&Path) -> bool) -> Option<(PathBuf, &'static [&'static str])> {
    const PLAYERS: [(&str, &[&str]); 3] = [("pw-play", &[]), ("paplay", &[]), ("aplay", &["-q"])];
    PLAYERS.iter().find_map(|(name, args)| std::env::split_paths(path).map(|d| d.join(name)).find(|p| exists(p)).map(|p| (p, *args)))
}

/// A request to the worker.
struct Request {
    sound: Sound,
    settings: Settings,
    /// A preview of a change: it takes the place of the sound the press that
    /// made the change just started (with the settings from before it).
    replaces_press: bool,
}

/// A sound this young is the press's, for a preview to cut.
#[cfg(not(windows))]
const PRESS_WINDOW: Duration = Duration::from_millis(100);

/// Plays the sounds from a worker thread, one for the whole app.
struct Player {
    tx: Sender<Request>,
    last: [Option<Instant>; 4],
    last_preview: Option<Instant>,
}

static PLAYER: Mutex<Option<Player>> = Mutex::new(None);

impl Player {
    fn new(dir: PathBuf) -> Self {
        let (tx, rx) = channel();
        if let Err(e) = std::thread::Builder::new().name("console-sounds".into()).spawn(move || work(&dir, rx)) {
            log::warn!("console sounds: {e}");
        }
        Self { tx, last: [None; 4], last_preview: None }
    }

    fn send(&mut self, sound: Sound, settings: Settings, preview: bool) {
        let now = Instant::now();
        let last = if preview { &mut self.last_preview } else { &mut self.last[sound as usize] };
        if last.is_some_and(|t| now.duration_since(t) < sound.gap()) {
            return;
        }
        *last = Some(now);
        self.tx.send(Request { sound, settings, replaces_press: preview }).ok();
    }
}

fn send(cache: &Path, sound: Sound, settings: Settings, preview: bool) {
    let mut p = PLAYER.lock().unwrap_or_else(|e| e.into_inner());
    p.get_or_insert_with(|| Player::new(cache.join("console-sounds"))).send(sound, settings, preview);
}

/// Plays `sound` for a press. `cache` is the app's cache folder, where the
/// WAV files are kept (written when first needed).
pub fn play(cache: &Path, sound: Sound, settings: Settings) {
    send(cache, sound, settings, false);
}

/// Plays `sound` as `settings` make it, for the user to hear a change. In
/// console mode the press that made the change has just started its own
/// sound with the old settings: this replaces it.
pub fn preview(cache: &Path, sound: Sound, settings: Settings) {
    send(cache, sound, settings, true);
}

/// What plays the files on Linux: a player process per sound.
#[cfg(not(windows))]
struct Output {
    player: PathBuf,
    args: &'static [&'static str],
    running: Vec<(Child, Instant)>,
}

#[cfg(not(windows))]
impl Output {
    fn open() -> Option<Self> {
        let Some((player, args)) = std::env::var_os("PATH").and_then(|p| pick_player(&p, |f| f.is_file())) else {
            log::info!("console sounds: no pw-play, paplay or aplay found");
            return None;
        };
        Some(Self { player, args, running: Vec::new() })
    }

    /// While a sound plays, the worker wakes up this often to reap it (no
    /// zombies left behind).
    fn poll(&self) -> Option<Duration> {
        (!self.running.is_empty()).then_some(Duration::from_millis(250))
    }

    fn reap(&mut self) {
        self.running.retain_mut(|(c, _)| matches!(c.try_wait(), Ok(None)));
    }

    /// Stops the sound the press that made a change just started.
    fn cut_press(&mut self) {
        for (c, started) in &mut self.running {
            if started.elapsed() < PRESS_WINDOW {
                c.kill().ok();
            }
        }
    }

    /// A burst never piles up processes.
    fn full(&self) -> bool {
        self.running.len() >= 4
    }

    fn play(&mut self, file: &Path) {
        match Command::new(&self.player).args(self.args).arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        {
            Ok(child) => self.running.push((child, Instant::now())),
            Err(e) => log::debug!("console sounds: {e}"),
        }
    }

    fn close(self) {
        for (mut c, _) in self.running {
            c.wait().ok();
        }
    }
}

/// What plays the files on Windows: winmm's `PlaySound`, which needs no
/// process. It plays one sound at a time: a new one stops the one playing,
/// so a burst never piles up and a preview cuts the press's sound by itself.
#[cfg(windows)]
struct Output;

#[cfg(windows)]
impl Output {
    fn open() -> Option<Self> {
        Some(Self)
    }

    fn poll(&self) -> Option<Duration> {
        None
    }

    fn reap(&mut self) {}

    fn cut_press(&mut self) {}

    fn full(&self) -> bool {
        false
    }

    fn play(&mut self, file: &Path) {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT};

        let name: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `name` is a NUL-terminated wide string that lives through
        // the call; with SND_FILENAME the module handle is not read.
        // SND_NODEFAULT: a missing file stays silent instead of the system's
        // default beep.
        let ok = unsafe { PlaySoundW(name.as_ptr(), std::ptr::null_mut(), SND_FILENAME | SND_ASYNC | SND_NODEFAULT) };
        if ok == 0 {
            log::debug!("console sounds: PlaySound failed for {}", file.display());
        }
    }

    fn close(self) {}
}

fn work(dir: &Path, rx: Receiver<Request>) {
    let Some(mut out) = Output::open() else { return };
    if let Err(e) = remove_stale(dir) {
        log::warn!("console sounds: {e}");
    }
    let mut ready: Option<Settings> = None;
    loop {
        let next = match out.poll() {
            None => match rx.recv() {
                Ok(r) => Some(r),
                Err(_) => break,
            },
            Some(every) => match rx.recv_timeout(every) {
                Ok(r) => Some(r),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
        };
        out.reap();
        let Some(Request { sound, settings, replaces_press }) = next else { continue };
        if replaces_press {
            out.cut_press();
        }
        if out.full() {
            continue;
        }
        if ready != Some(settings) {
            if let Err(e) = write_files(dir, settings) {
                log::warn!("console sounds: {e}");
                continue;
            }
            ready = Some(settings);
        }
        out.play(&dir.join(settings.file(sound)));
    }
    out.close();
}

/// Writes the four files of `settings` that are not there yet, or are not
/// whole (a crash can cut one short). Each goes to a temporary name first and
/// is renamed into place, so a player never reads half a file.
fn write_files(dir: &Path, settings: Settings) -> std::io::Result<()> {
    static TEMPS: AtomicU32 = AtomicU32::new(0);
    std::fs::create_dir_all(dir)?;
    for s in Sound::ALL {
        let file = dir.join(settings.file(s));
        let bytes = wav(s.sample(settings.style), LEVEL * settings.gain());
        if std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64) {
            continue;
        }
        let tmp = dir.join(format!("{}.{}-{}.tmp", settings.file(s), std::process::id(), TEMPS.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &file).inspect_err(|_| {
            std::fs::remove_file(&tmp).ok();
        })?;
    }
    Ok(())
}

/// A temporary file this old is a crash's: a younger one may be about to be renamed.
const STALE_TEMP: Duration = Duration::from_secs(60);

/// Deletes the files of another [`VERSION`] (and of the first version, which
/// had no number in its names), and the temporary files a crash left.
fn remove_stale(dir: &Path) -> std::io::Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    let keep = format!("v{VERSION}-");
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let abandoned =
            name.ends_with(".tmp") && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d > STALE_TEMP));
        if abandoned || (name.ends_with(".wav") && !name.starts_with(&keep)) {
            std::fs::remove_file(e.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(bytes: &[u8]) -> u16 {
        bytes[HEADER..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs()).max().unwrap()
    }

    fn make(style: SoundStyle, volume: u8, sound: Sound) -> Vec<u8> {
        let settings = Settings { style, volume };
        wav(sound.sample(style), LEVEL * settings.gain())
    }

    #[test]
    fn the_recordings_are_mono_16_bit_at_the_rate_with_a_plain_header() {
        for style in SoundStyle::ALL {
            for sound in Sound::ALL {
                let r = sound.sample(*style);
                assert_eq!(&r[..4], b"RIFF", "{style:?} {sound:?}");
                assert_eq!(&r[8..16], b"WAVEfmt ");
                assert_eq!(u16::from_le_bytes([r[20], r[21]]), 1, "PCM");
                assert_eq!(u16::from_le_bytes([r[22], r[23]]), 1, "mono");
                assert_eq!(u32::from_le_bytes(r[24..28].try_into().unwrap()), RATE);
                assert_eq!(u16::from_le_bytes([r[34], r[35]]), 16);
                assert_eq!(&r[36..40], b"data");
                assert_eq!(u32::from_le_bytes(r[40..44].try_into().unwrap()) as usize, r.len() - HEADER);
                // Short enough to never pile up while moving (a room's tail at most).
                let limit = if sound == Sound::Move { 0.5 } else { 1.0 };
                assert!(((r.len() - HEADER) as f32) < RATE as f32 * 2. * limit, "{style:?} {sound:?} is too long");
            }
        }
    }

    #[test]
    fn wav_keeps_the_header_valid_and_the_length() {
        let r = Sound::Confirm.sample(SoundStyle::Retro);
        let bytes = wav(r, 0.5);
        assert_eq!(bytes.len(), r.len());
        assert_eq!(&bytes[..HEADER - 8], &r[..HEADER - 8]);
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize, bytes.len() - 8);
    }

    #[test]
    fn every_sound_is_quiet_and_has_no_click_at_its_ends() {
        for style in SoundStyle::ALL {
            for sound in Sound::ALL {
                let bytes = make(*style, 100, sound);
                let n = (bytes.len() - HEADER) / 2;
                let at = |i: usize| i16::from_le_bytes([bytes[HEADER + i * 2], bytes[HEADER + 1 + i * 2]]);
                let peak = f32::from(peak(&bytes));
                assert!(peak > 0.2 * LEVEL * f32::from(i16::MAX), "{style:?} {sound:?} is too quiet: {peak}");
                assert!(peak <= LEVEL * f32::from(i16::MAX) + 1., "{style:?} {sound:?} is above the level: {peak}");
                assert!(at(n - 1).unsigned_abs() < 50, "{style:?} {sound:?} ends with a click");
                assert!(at(0).unsigned_abs() < 50, "{style:?} {sound:?} starts with a click");
            }
        }
    }

    #[test]
    fn every_style_and_sound_has_its_own_file() {
        let all: Vec<&[u8]> = SoundStyle::ALL.iter().flat_map(|st| Sound::ALL.map(|s| s.sample(*st))).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| a != b), "sound {i} is used twice");
        }
    }

    #[test]
    fn moving_is_the_quietest() {
        for style in SoundStyle::ALL {
            let move_peak = peak(&make(*style, 100, Sound::Move));
            assert!(peak(&make(*style, 100, Sound::Confirm)) > move_peak, "{style:?}");
        }
    }

    #[test]
    fn the_volume_scales_the_sound() {
        let at = |v| peak(&make(SoundStyle::Retro, v, Sound::Confirm));
        let (low, mid, full) = (at(SOUND_VOLUME.0), at(50), at(SOUND_VOLUME.1));
        assert!(0 < low && low < mid && mid < full, "{low} {mid} {full}");
        assert!(f32::from(low) < 0.1 * f32::from(full));
    }

    #[test]
    fn files_are_named_after_the_style_the_volume_and_the_version() {
        let retro = Settings { style: SoundStyle::Retro, volume: 100 };
        let names = [
            retro.file(Sound::Move),
            Settings { volume: 60, ..retro }.file(Sound::Move),
            Settings { style: SoundStyle::Classic, ..retro }.file(Sound::Move),
            retro.file(Sound::Tab),
        ];
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
        assert!(names.iter().all(|n| n.starts_with(&format!("v{VERSION}-")) && n.ends_with(".wav")));
    }

    #[test]
    fn the_settings_come_from_the_options_and_stay_in_range() {
        let mut c = ControlOptions::default();
        assert_eq!(Settings::of(&c), Settings { style: SoundStyle::Classic, volume: 100 });
        c.sound_volume = 0;
        assert_eq!(Settings::of(&c).volume, SOUND_VOLUME.0);
        c.sound_volume = 250;
        assert_eq!(Settings::of(&c).volume, SOUND_VOLUME.1);
    }

    #[test]
    fn each_setting_gets_its_own_files_and_old_ones_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let retro = Settings { style: SoundStyle::Retro, volume: 70 };
        let classic = Settings { style: SoundStyle::Classic, volume: 70 };
        write_files(dir.path(), retro).unwrap();
        write_files(dir.path(), classic).unwrap();
        for s in Sound::ALL {
            let a = std::fs::read(dir.path().join(retro.file(s))).unwrap();
            let b = std::fs::read(dir.path().join(classic.file(s))).unwrap();
            assert_ne!(a, b);
        }
        // A file cut short is written again, whole.
        let cut = dir.path().join(retro.file(Sound::Move));
        let whole = std::fs::read(&cut).unwrap();
        std::fs::write(&cut, &whole[..whole.len() / 2]).unwrap();
        write_files(dir.path(), retro).unwrap();
        assert_eq!(std::fs::read(&cut).unwrap(), whole);
        // What the first version wrote, a file of another version, a temporary file.
        let temp = dir.path().join("v1-soft-70-move.wav.1-0.tmp");
        std::fs::write(&temp, b"x").unwrap();
        remove_stale(dir.path()).unwrap();
        assert!(temp.is_file(), "a young temporary file may be about to be renamed");
        let old = std::fs::File::options().write(true).open(&temp).unwrap();
        old.set_modified(std::time::SystemTime::now() - 2 * STALE_TEMP).unwrap();
        drop(old);
        std::fs::write(dir.path().join("move.wav"), b"x").unwrap();
        std::fs::write(dir.path().join("v0-soft-70-move.wav"), b"x").unwrap();
        std::fs::write(dir.path().join("v1-soft-70-move.wav"), b"x").unwrap();
        std::fs::write(dir.path().join("v2-classic-70-move.wav"), b"x").unwrap();
        remove_stale(dir.path()).unwrap();
        let mut left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left.len(), 8);
        assert!(left.iter().all(|n| n.starts_with(&format!("v{VERSION}-"))));
    }

    #[test]
    fn presses_map_to_sounds() {
        assert_eq!(for_pad(Pad::Down), Some(Sound::Move));
        assert_eq!(for_pad(Pad::A), Some(Sound::Confirm));
        assert_eq!(for_pad(Pad::B), Some(Sound::Back));
        assert_eq!(for_pad(Pad::RB), Some(Sound::Tab));
        assert_eq!(for_pad(Pad::ScrollDown), None);
    }

    #[test]
    #[cfg(not(windows))]
    fn the_first_player_on_the_path_wins() {
        let path = std::env::join_paths(["/a", "/b"]).unwrap();
        let has = |p: &Path| p == Path::new("/b/aplay") || p == Path::new("/a/paplay");
        assert_eq!(pick_player(&path, has), Some((PathBuf::from("/a/paplay"), &[][..])));
        assert_eq!(pick_player(&path, |p| p == Path::new("/b/aplay")), Some((PathBuf::from("/b/aplay"), &["-q"][..])));
        assert_eq!(pick_player(&path, |_| false), None);
    }
}
