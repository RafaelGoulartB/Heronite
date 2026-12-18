//! Raw sound written by another process, played on the default output.
//!
//! ffmpeg has no sound output on Windows: it writes 48 kHz stereo `f32`
//! samples into a named pipe ([`Sink::path`]) and a thread of the sink plays
//! them through WASAPI. That thread reads the pipe to its end whatever
//! happens to the sound (no output device, one removed, any WASAPI error):
//! a writer that cannot write stops, and ffmpeg's picture would freeze with
//! it.

use std::io;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{Error, Result, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::Storage::FileSystem::{ReadFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::com::Com;

/// Samples per second and per channel the pipe carries.
pub const RATE: u32 = 48_000;
/// Interleaved channels the pipe carries (left, right).
pub const CHANNELS: u16 = 2;
const FRAME_BYTES: usize = CHANNELS as usize * 4;
/// `WAVE_FORMAT_IEEE_FLOAT` (mmreg.h), without the multimedia bindings for one constant.
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
/// WASAPI's buffer in 100 ns units: 100 ms. Sound waits there and in the pipe
/// while ffmpeg goes on with the picture, so a small one keeps them together.
const BUFFER: i64 = 1_000_000;
/// The pipe's buffer: about 40 ms of sound.
const PIPE_BUFFER: u32 = 16 * 1024;
/// Read at most 10 ms of sound at a time.
const CHUNK: usize = 480 * FRAME_BYTES;
/// How long to wait (ms) before looking again at a full buffer.
const POLL: u32 = 5;
/// A started output that takes nothing for this long is given up.
const STALL: Duration = Duration::from_secs(1);
/// Frames written before the output starts playing (50 ms): sound that
/// comes exactly as fast as it plays (an ffmpeg that reads nothing ahead)
/// would leave the buffer empty between two writes, and crackle.
const HEAD: u32 = RATE / 20;
/// How many times a failed output is opened again (its device was unplugged:
/// the sound goes on with the one that is the default now), and how long
/// apart: Windows takes a moment to name the next default.
const REOPENS: u32 = 5;
const REOPEN_EVERY: Duration = Duration::from_millis(500);

static PLAYED: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Frames (one sample per channel) given to WASAPI by every sink since the
/// start, for diagnostics and tests.
pub fn frames_played() -> u64 {
    PLAYED.load(Ordering::Relaxed)
}

/// Sink threads still running (a finished sink plays its last buffer first).
pub fn running() -> usize {
    RUNNING.load(Ordering::SeqCst)
}

/// A named pipe whose sound is played as it comes. Dropping it cuts the
/// sound at once; [`finish`](Self::finish) lets the end play.
pub struct Sink {
    path: String,
    shared: Arc<Shared>,
    finished: bool,
}

struct Shared {
    /// Set: cut the sound and end now.
    cancel: Owned,
    /// Set: the writer has exited. What it wrote plays; if it never opened
    /// the pipe, nothing will come.
    closing: Owned,
    /// `f32` bits of the loudness, `0.0..=1.0`.
    volume: AtomicU32,
}

impl Sink {
    /// Creates the pipe and the thread that waits for its writer. `volume`
    /// is `0.0..=1.0`.
    pub fn open(volume: f32) -> io::Result<Sink> {
        let path = format!(r"\\.\pipe\heronite-pcm-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let pipe = Pipe::create(&path)?;
        let shared =
            Arc::new(Shared { cancel: Owned::event()?, closing: Owned::event()?, volume: AtomicU32::new(loudness(volume).to_bits()) });
        let state = shared.clone();
        RUNNING.fetch_add(1, Ordering::SeqCst);
        let spawned = std::thread::Builder::new().name("pcm-sink".into()).spawn(move || {
            serve(pipe, &state);
            RUNNING.fetch_sub(1, Ordering::SeqCst);
        });
        if let Err(e) = spawned {
            // The closure, and the pipe with it, is dropped: its connect is cancelled.
            RUNNING.fetch_sub(1, Ordering::SeqCst);
            return Err(e);
        }
        Ok(Sink { path, shared, finished: false })
    }

    /// The pipe's path (`\\.\pipe\...`), for the writer to open.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Sets the loudness (`0.0..=1.0`) of what is written from now on.
    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(loudness(volume).to_bits(), Ordering::Relaxed);
    }

    /// Tells the sink its writer has exited by itself: the sound left plays
    /// to its end, then the thread ends.
    pub fn finish(mut self) {
        self.finished = true;
        self.shared.closing.set();
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        if !self.finished {
            self.shared.cancel.set();
        }
    }
}

fn loudness(volume: f32) -> f32 {
    if volume.is_nan() {
        0.
    } else {
        volume.clamp(0., 1.)
    }
}

fn serve(mut pipe: Pipe, shared: &Shared) {
    // Declared first, so it is released after the output's interfaces.
    let _com = Com::init(COINIT_MULTITHREADED);
    // Opened while the writer starts, so the first sound is not late.
    let mut output = Output::open().unwrap_or_else(|e| {
        log::warn!("sound output: {e}");
        None
    });
    if output.is_none() {
        log::info!("sound output: none; the sound is read and dropped");
    }
    if !pipe.connected(shared) {
        return;
    }
    let mut buf = vec![0u8; CHUNK];
    let mut queued = Vec::with_capacity(CHUNK * 2);
    let mut reopens = 0;
    // When a failed output is opened again; `None` while there is one, and
    // once it is given up.
    let mut reopen_at: Option<Instant> = None;
    loop {
        match pipe.read(&mut buf, &shared.cancel) {
            Read::Data(n) => {
                if reopen_at.is_some_and(|at| Instant::now() >= at) {
                    reopens += 1;
                    output = Output::open().unwrap_or_else(|e| {
                        log::warn!("sound output: {e}");
                        None
                    });
                    reopen_at = (output.is_none() && reopens < REOPENS).then(|| Instant::now() + REOPEN_EVERY);
                    if output.is_none() && reopen_at.is_none() {
                        log::info!("sound output: none; the rest of the sound is read and dropped");
                    }
                }
                let Some(out) = output.as_mut() else { continue };
                queued.extend_from_slice(&buf[..n]);
                let volume = f32::from_bits(shared.volume.load(Ordering::Relaxed));
                match out.play(&mut queued, volume, &shared.cancel) {
                    Ok(Played::All) => {}
                    // Dropping the output stops it.
                    Ok(Played::Cancelled) => return,
                    // Not opened again: the same output would take a little
                    // sound and hold the reading, and the picture, once more.
                    Ok(Played::Stalled) => {
                        log::warn!("sound output takes no more sound; the rest is read and dropped");
                        queued.clear();
                        output = None;
                    }
                    Err(e) => {
                        log::warn!("sound output failed: {e}");
                        queued.clear();
                        // Stopped now; another is opened on a later read.
                        output = None;
                        reopen_at = (reopens < REOPENS).then(Instant::now);
                    }
                }
            }
            Read::End => {
                if let Some(out) = output.as_mut() {
                    out.drain(&shared.cancel);
                }
                return;
            }
            Read::Cancelled => return,
            Read::Failed(e) => {
                log::warn!("sound pipe: {e}");
                return;
            }
        }
    }
}

/// A handle closed when dropped: the pipe or an event.
struct Owned(HANDLE);

// SAFETY: kernel handles are not tied to a thread: a pipe and an event may be
// used, set, waited on and closed from any of them.
unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

impl Owned {
    /// A manual-reset event, not set.
    fn event() -> io::Result<Owned> {
        // SAFETY: no attributes or name; the handle is owned and closed by `Owned`.
        Ok(Owned(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?))
    }

    fn set(&self) {
        // SAFETY: an event handle owned by `self`.
        if let Err(e) = unsafe { SetEvent(self.0) } {
            log::warn!("SetEvent: {e}");
        }
    }

    /// Whether the event is set, waiting up to `ms` for it.
    fn wait(&self, ms: u32) -> bool {
        // SAFETY: an event handle owned by `self`.
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: owned, valid, and closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The server end of the pipe (inbound, one instance, local clients only).
struct Pipe {
    handle: Owned,
    /// The `ConnectNamedPipe` started in [`Pipe::create`]. Boxed: Windows
    /// writes into it until it completes, wherever the `Pipe` moves.
    connect: Box<OVERLAPPED>,
    connect_event: Owned,
    /// Whether `connect` may still be under way (then `drop` cancels it).
    connecting: bool,
    read_event: Owned,
}

// SAFETY: the handles are `Send`; the OVERLAPPED is touched only by the thread
// owning the `Pipe` (and by Windows, until `drop` has waited for it).
unsafe impl Send for Pipe {}

impl Pipe {
    /// Creates the pipe and starts waiting for its writer before the writer
    /// is started, so it cannot connect, write and leave unseen.
    fn create(path: &str) -> io::Result<Pipe> {
        // SAFETY: the name outlives the call; default security (only this user
        // can write) and a handle that is not inherited.
        let handle = unsafe {
            CreateNamedPipeW(
                &HSTRING::from(path),
                PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                PIPE_BUFFER,
                0,
                None,
            )
        };
        if handle.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        let handle = Owned(handle);
        let connect_event = Owned::event()?;
        let connect = Box::new(OVERLAPPED { hEvent: connect_event.0, ..Default::default() });
        let mut pipe = Pipe { handle, connect, connect_event, connecting: false, read_event: Owned::event()? };
        // SAFETY: the OVERLAPPED is boxed and lives until the connect completes
        // or `drop` cancels it and waits.
        match unsafe { ConnectNamedPipe(pipe.handle.0, Some(&mut *pipe.connect as *mut _)) } {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_win32(ERROR_IO_PENDING.0) => pipe.connecting = true,
            Err(e) if e.code() == HRESULT::from_win32(ERROR_PIPE_CONNECTED.0) => {}
            Err(e) => return Err(e.into()),
        }
        Ok(pipe)
    }

    /// Waits for the writer. `false` when cancelled, or when the writer exited
    /// without ever opening the pipe (a file ffmpeg could not read).
    fn connected(&mut self, shared: &Shared) -> bool {
        if !self.connecting {
            return true;
        }
        // The connect first: a writer that connected and then exited has set
        // both, and what it wrote is still in the pipe.
        let events = [self.connect_event.0, shared.cancel.0, shared.closing.0];
        // SAFETY: three valid event handles owned by `self` and `shared`.
        if unsafe { WaitForMultipleObjects(&events, false, INFINITE) } != WAIT_OBJECT_0 {
            return false;
        }
        self.connecting = false;
        let mut n = 0;
        // SAFETY: the connect has completed (its event is set).
        match unsafe { GetOverlappedResult(self.handle.0, &*self.connect, &mut n, false) } {
            Ok(()) => true,
            Err(e) => {
                log::warn!("sound pipe: connecting: {e}");
                false
            }
        }
    }

    /// Reads what came, waiting for it unless `cancel` is set first.
    fn read(&self, buf: &mut [u8], cancel: &Owned) -> Read {
        let h = self.handle.0;
        let mut ov = OVERLAPPED { hEvent: self.read_event.0, ..Default::default() };
        let mut n = 0u32;
        // SAFETY: `buf` and `ov` outlive the read: it completes, or is
        // cancelled and waited for, before this returns.
        unsafe {
            match ReadFile(h, Some(&mut *buf), None, Some(&mut ov as *mut _)) {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_win32(ERROR_IO_PENDING.0) => {
                    if WaitForMultipleObjects(&[self.read_event.0, cancel.0], false, INFINITE) != WAIT_OBJECT_0 {
                        let _ = CancelIoEx(h, Some(&ov as *const _));
                        let _ = GetOverlappedResult(h, &ov, &mut n, true);
                        return Read::Cancelled;
                    }
                }
                Err(e) => return Read::ended(e),
            }
            match GetOverlappedResult(h, &ov, &mut n, false) {
                Ok(()) => Read::Data(n as usize),
                Err(e) => Read::ended(e),
            }
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        if self.connecting {
            let mut n = 0;
            // SAFETY: the connect started in `create` on this handle; waiting
            // for it to end keeps the OVERLAPPED alive until Windows is done.
            unsafe {
                let _ = CancelIoEx(self.handle.0, Some(&*self.connect as *const _));
                let _ = GetOverlappedResult(self.handle.0, &*self.connect, &mut n, true);
            }
        }
    }
}

enum Read {
    Data(usize),
    /// The writer closed the pipe.
    End,
    Cancelled,
    Failed(Error),
}

impl Read {
    fn ended(e: Error) -> Read {
        if e.code() == HRESULT::from_win32(ERROR_BROKEN_PIPE.0) {
            Read::End
        } else {
            Read::Failed(e)
        }
    }
}

/// How [`Output::play`] ended.
enum Played {
    All,
    /// `cancel` was set meanwhile.
    Cancelled,
    /// The output took nothing for [`STALL`].
    Stalled,
}

/// A shared-mode stream on the default multimedia output. Dropping it stops
/// it and empties its buffer.
struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    /// Frames the buffer holds.
    size: u32,
    started: bool,
    /// Frames written while not started yet.
    head: u32,
}

impl Output {
    /// `None` when the system has no output device.
    fn open() -> Result<Option<Output>> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: CHANNELS,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * FRAME_BYTES as u32,
            nBlockAlign: FRAME_BYTES as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: COM is initialized on this thread (`serve`) for as long as
        // these interfaces live; `format` outlives `Initialize`.
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
            let Some(device) = super::default_device(&enumerator, eRender)? else { return Ok(None) };
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            // Windows converts to the output's own format and rate.
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
            let size = client.GetBufferSize()?;
            let render = client.GetService()?;
            Ok(Some(Output { client, render, size, started: false, head: 0 }))
        }
    }

    /// Writes the whole frames of `queued` (scaled by `volume`) as the buffer
    /// makes room, and keeps a partial frame for the next call.
    fn play(&mut self, queued: &mut Vec<u8>, volume: f32, cancel: &Owned) -> Result<Played> {
        let mut done = 0;
        let mut wrote = Instant::now();
        while queued.len() - done >= FRAME_BYTES {
            // SAFETY: interfaces of this thread (see `open`).
            let padding = unsafe { self.client.GetCurrentPadding()? };
            let room = self.size.saturating_sub(padding);
            if room == 0 {
                if !self.started {
                    // A buffer smaller than the head.
                    self.start()?;
                    continue;
                }
                if wrote.elapsed() > STALL {
                    return Ok(Played::Stalled);
                }
                if cancel.wait(POLL) {
                    return Ok(Played::Cancelled);
                }
                continue;
            }
            let frames = room.min(((queued.len() - done) / FRAME_BYTES) as u32);
            let bytes = &queued[done..done + frames as usize * FRAME_BYTES];
            // SAFETY: `GetBuffer` gives room for `frames` frames of the format
            // asked in `open` (`f32`, `CHANNELS` per frame), written before
            // `ReleaseBuffer`; unaligned writes need no alignment.
            unsafe {
                let samples = self.render.GetBuffer(frames)?.cast::<f32>();
                for (i, s) in bytes.as_chunks::<4>().0.iter().enumerate() {
                    samples.add(i).write_unaligned(f32::from_le_bytes(*s) * volume);
                }
                self.render.ReleaseBuffer(frames, 0)?;
            }
            done += bytes.len();
            wrote = Instant::now();
            PLAYED.fetch_add(u64::from(frames), Ordering::Relaxed);
            if !self.started {
                self.head += frames;
                if self.head >= HEAD {
                    self.start()?;
                }
            }
        }
        queued.drain(..done);
        Ok(Played::All)
    }

    fn start(&mut self) -> Result<()> {
        // SAFETY: an interface of this thread (see `open`).
        unsafe { self.client.Start()? };
        self.started = true;
        Ok(())
    }

    /// Lets the buffer play out (the end of the sound), unless `cancel` is set.
    fn drain(&mut self, cancel: &Owned) {
        // A sound shorter than the head has not started yet.
        if !self.started && (self.head == 0 || self.start().is_err()) {
            return;
        }
        // Twice what the buffer holds: an output that stopped taking sound
        // does not keep the thread.
        let deadline = Instant::now() + Duration::from_secs_f64(f64::from(self.size) / f64::from(RATE)) * 2;
        // SAFETY: as in `play`.
        while unsafe { self.client.GetCurrentPadding() }.is_ok_and(|p| p > 0) && Instant::now() < deadline {
            if cancel.wait(POLL) {
                return;
            }
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: as in `play`; stopping a stopped stream is harmless.
        unsafe {
            let _ = self.client.Stop();
            let _ = self.client.Reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_is_clamped() {
        assert_eq!(loudness(0.25), 0.25);
        assert_eq!(loudness(-1.), 0.);
        assert_eq!(loudness(3.), 1.);
        assert_eq!(loudness(f32::NAN), 0.);
    }

    /// One test: `running` counts the sinks of every test of the process.
    #[test]
    fn a_sink_reads_to_the_end_and_its_thread_always_ends() {
        use std::io::Write;
        let before = running();
        // Written to: half a second of silence, more than the pipe and WASAPI
        // hold, so the writer gets to the end only if the sink keeps reading.
        let sink = Sink::open(0.).unwrap();
        let mut writer = std::fs::OpenOptions::new().write(true).open(sink.path()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let written = writer.write_all(&vec![0u8; RATE as usize / 2 * FRAME_BYTES]);
            drop(writer);
            let _ = tx.send(written);
        });
        rx.recv_timeout(Duration::from_secs(10)).expect("the sink stopped reading").unwrap();
        sink.finish();
        // Never written to: dropped, or finished (the writer exited first).
        let a = Sink::open(0.).unwrap();
        let b = Sink::open(0.).unwrap();
        assert_ne!(a.path(), b.path());
        assert!(a.path().starts_with(r"\\.\pipe\heronite-pcm-"));
        drop(a);
        b.finish();
        let t = Instant::now();
        while running() > before && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(running(), before, "every sink thread ends");
    }
}
