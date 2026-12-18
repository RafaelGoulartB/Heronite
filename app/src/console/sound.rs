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

/// Part of every file name: bumped when the sounds change, so the old files are not played (and are deleted).
const VERSION: u32 = 5;

/// The level the sounds play at, at full volume (the files peak at 0.6 typically, never past 0.98).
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

    /// The least time between two plays: a held direction repeats every ~85 ms, which would be a buzz.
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

/// The first player found on `path`, with the arguments that make it quiet and play one file.
#[cfg(not(windows))]
fn pick_player(path: &OsStr, exists: impl Fn(&Path) -> bool) -> Option<(PathBuf, &'static [&'static str])> {
    const PLAYERS: [(&str, &[&str]); 3] = [("pw-play", &[]), ("paplay", &[]), ("aplay", &["-q"])];
    PLAYERS.iter().find_map(|(name, args)| std::env::split_paths(path).map(|d| d.join(name)).find(|p| exists(p)).map(|p| (p, *args)))
}

struct Request {
    sound: Sound,
    settings: Settings,
    /// A preview of a change: it takes the place of the sound the press that made the change just started (with the settings from before it).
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

/// Plays `sound` for a press.
pub fn play(cache: &Path, sound: Sound, settings: Settings) {
    send(cache, sound, settings, false);
}

/// Plays `sound` as `settings` make it, for the user to hear a change.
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

    /// While a sound plays, the worker wakes up this often to reap it (no zombies left behind).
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

/// What plays the files on Windows: winmm's `PlaySound`, which needs no process.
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

/// Writes the four files of `settings` that are not there yet, or are not whole (a crash can cut one short).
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

/// Deletes the files of another [`VERSION`] (and of the first version, which had no number in its names), and the temporary files a crash left.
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
