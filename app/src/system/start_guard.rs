//! The start guard: a start that did not stay up turns the general
//! extensions off for the next one, so a broken extension can never keep
//! Heronite from opening.
//!
//! Only the instance (the process that holds the single-instance lock)
//! reads or writes the guard's file, `start-guard.json` in the app's state
//! folder ([`AppPaths::start_guard`](heronite_data::AppPaths::start_guard)):
//! never a second start that hands its request to the running one, and
//! never a run without the lock (`HERONITE_NO_SINGLE_INSTANCE`, which the
//! screenshot scripts and fixtures set: they kill the app, and may run next
//! to the user's own instance on the same data folder, whose file is not
//! theirs to read or remove).
//!
//! - **Armed** as the instance starts ([`arm`]): the file says whether the
//!   extensions are on in this run and whether one could run (an installed
//!   one turned on, or a `--ext-dev` folder).
//! - **Cleared** once the run stayed up ([`Progress::stayed_up`]):
//!   [`STABLE_AFTER`] from the first frame of the window opened at start
//!   (or from the start when none opens: the tray, a launch without
//!   window, the quick launcher; [`watch`]), and, when extensions run, also
//!   [`STARTUP_MARGIN`] after they were handed `startup`
//!   ([`startup_delivered`]), which comes a while after the library. Never
//!   while an extension's boot intro still covers the window. Also cleared
//!   at a quit ([`quit`]), even a quick one: the graceful quit ("Restart
//!   now" after an update and the portable updater's restart go through
//!   it, so a deliberate restart never counts as a failure), the app's quit
//!   callbacks (Windows ends the process right after them at log-off) and
//!   the end of the event loop; except a quit while a boot intro the user
//!   cannot dismiss has covered the window ever since the start, which
//!   counts as a failed start.
//! - **Fires** when the next start finds the file: that run crashed, froze
//!   and was killed, or was ended by force before it stayed up. If the
//!   extensions were on in it and one can run now, they are off for this
//!   start ([`blames_extensions`]); otherwise the file is only replaced. A
//!   guarded run arms the file too, saying the extensions were off: if it
//!   fails as well, the extensions are not blamed for it and the next start
//!   is a normal one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use gpui_kit::App;
use serde_json::{json, Value};

/// How long a run must stay up (after its first frame, or its start when it
/// opens no window) to count as a start that worked.
pub const STABLE_AFTER: Duration = Duration::from_secs(20);
/// How long a run with extensions must stay up after they were handed
/// `startup` (the service sends it 20 s after the first library load).
pub const STARTUP_MARGIN: Duration = Duration::from_secs(20);
/// No library handed to the extensions by then (none is read in a launch
/// without window): the run no longer waits for their `startup`. Long, so
/// a slow library load still counts.
const LIBRARY_WAIT_CAP: Duration = Duration::from_secs(600);
/// `startup` scheduled (the library went to the extensions) but not
/// delivered by then: the run no longer waits for it.
const STARTUP_DELIVERY_CAP: Duration = Duration::from_secs(120);
/// A window opened at start that has drawn nothing by then (hidden on
/// another workspace) while the app runs on, with no boot intro covering
/// it: the run counts as up.
const FIRST_FRAME_FALLBACK: Duration = Duration::from_secs(60);

/// What a run writes as it starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Marker {
    pub pid: u32,
    pub version: String,
    /// ISO 8601, UTC.
    pub started_at: String,
    /// The extensions ran in it (not off for the run).
    pub extensions_on: bool,
    /// One could run: an installed extension turned on, or a `--ext-dev` folder.
    pub extensions: bool,
}

impl Marker {
    /// This run's.
    pub fn now(extensions_on: bool, extensions: bool) -> Self {
        Self {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            started_at: heronite_metadata::util::now_iso(),
            extensions_on,
            extensions,
        }
    }

    fn to_json(&self) -> String {
        json!({
            "pid": self.pid,
            "version": self.version,
            "startedAt": self.started_at,
            "extensionsOn": self.extensions_on,
            "extensions": self.extensions,
        })
        .to_string()
    }

    /// `None` when `text` is not a JSON object.
    fn from_json(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let v = v.as_object()?;
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        Some(Self {
            pid: v.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok()).unwrap_or(0),
            version: text("version"),
            started_at: text("startedAt"),
            extensions_on: flag("extensionsOn"),
            extensions: flag("extensions"),
        })
    }
}

/// What the run before this one left in `file`, if anything. A file that
/// does not read still says that run did not end well, with nothing known
/// of its extensions (so they are not blamed).
pub fn read(file: &Path) -> Option<Marker> {
    let text = std::fs::read_to_string(file).ok()?;
    Some(Marker::from_json(&text).unwrap_or_default())
}

/// Writes `marker` to `file` whole (a temp file renamed over it). Not
/// synced to the disk: it only has to outlive this process, not the system.
pub fn write(file: &Path, marker: &Marker) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = heronite_data::temps::unique_tmp_path(file);
    let result = std::fs::write(&tmp, marker.to_json()).and_then(|_| heronite_platform::fs::rename_replacing(&tmp, file));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Removes `file` (nothing there is fine).
pub fn clear(file: &Path) {
    if let Err(e) = std::fs::remove_file(file) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!("start guard: removing {}: {e}", file.display());
        }
    }
}

/// Whether the extensions are off for this start because of `previous`
/// (what the run before left, if it did not stay up): only when they were
/// on in it and one can run now (`can_run_now`). One turned off or stopped
/// during that run is not blamed; one turned on during it is.
pub fn blames_extensions(previous: Option<&Marker>, can_run_now: bool) -> bool {
    previous.is_some_and(|m| m.extensions_on) && can_run_now
}

/// Where this run is on its way to counting as a start that worked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// The extensions run and one could: it waits for their `startup`.
    pub wait_for_startup: bool,
    /// It stayed up [`STABLE_AFTER`] after its first frame (or its start).
    pub up: bool,
    /// `startup` was handed [`STARTUP_MARGIN`] ago (or the wait for it ran out).
    pub startup_settled: bool,
    /// An extension's boot intro covers the window and has not ended.
    pub boot_cover: bool,
    /// The user can end the intro on screen (a dismissible overlay), or none
    /// shows yet (the black wait for its first frame ends by itself).
    pub intro_dismissible: bool,
}

impl Progress {
    /// The run counts as a start that worked: its file goes.
    pub fn stayed_up(&self) -> bool {
        self.up && !self.boot_cover && (!self.wait_for_startup || self.startup_settled)
    }

    /// A quit now still counts as a failed start: a boot intro the user
    /// cannot dismiss has covered the window ever since the start (a quit
    /// was the only way out), so the next start runs without it.
    pub fn quit_is_a_failure(&self) -> bool {
        self.boot_cover && !self.intro_dismissible
    }
}

/// The file this process armed, until it is cleared (or kept by a quit).
static ARMED: Mutex<Option<PathBuf>> = Mutex::new(None);
static PROGRESS: Mutex<Progress> =
    Mutex::new(Progress { wait_for_startup: false, up: false, startup_settled: false, boot_cover: false, intro_dismissible: true });
/// The count towards [`STABLE_AFTER`] started.
static COUNTING: AtomicBool = AtomicBool::new(false);
/// The library went to the extensions: `startup` is on its way.
static STARTUP_SCHEDULED: AtomicBool = AtomicBool::new(false);
/// The extensions were handed `startup` (its margin runs).
static STARTUP_HANDED: AtomicBool = AtomicBool::new(false);

fn progress() -> Progress {
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner())
}

fn update(f: impl FnOnce(&mut Progress)) {
    f(&mut PROGRESS.lock().unwrap_or_else(|e| e.into_inner()));
}

/// At start, by the instance only (before [`arm`]): whether the previous
/// start failed in a way that turns the extensions off for this one (see
/// [`blames_extensions`]). Logs what it found.
pub fn previous_start_failed(file: &Path, can_run_now: bool) -> bool {
    let Some(previous) = read(file) else { return false };
    let blamed = blames_extensions(Some(&previous), can_run_now);
    let Marker { pid, version, started_at, .. } = &previous;
    if blamed {
        log::warn!(
            "the previous start (pid {pid}, version {version}, at {started_at}) did not stay up while extensions were on: \
             they are off for this run"
        );
    } else {
        log::warn!(
            "the previous start (pid {pid}, version {version}, at {started_at}) did not stay up; extensions were off in it \
             or none can run now, so they are not blamed"
        );
    }
    blamed
}

/// Writes this run's file (by the instance only). With extensions on and
/// one that could run, it also waits for their `startup` to go.
pub fn arm(file: PathBuf, extensions_on: bool, extensions: bool) {
    match write(&file, &Marker::now(extensions_on, extensions)) {
        Ok(()) => {
            *ARMED.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
            update(|p| p.wait_for_startup = extensions_on && extensions);
        }
        Err(e) => log::warn!("start guard: writing {}: {e}", file.display()),
    }
}

/// Removes this run's file. Does nothing in a process that did not arm it,
/// and after the first call.
fn disarm(why: &str) {
    let Some(file) = ARMED.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    clear(&file);
    log::info!("start guard cleared: {why}");
}

/// The app quits: this run's file goes, unless a boot intro covers the
/// window ever since the start ([`Progress::quit_is_a_failure`]); then it
/// stays, and the next start runs without extensions.
pub fn quit(why: &str) {
    if !progress().quit_is_a_failure() {
        disarm(why);
        return;
    }
    if ARMED.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
        log::warn!("{why} while an extension's boot intro that cannot be dismissed covers the window: counted as a failed start");
    }
}

fn armed() -> bool {
    ARMED.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Clears the file once the run counts as up.
fn try_clear() {
    if progress().stayed_up() {
        disarm("the start stayed up");
    }
}

/// At startup: `window` when a window was opened (the count starts at its
/// first frame, [`first_frame`], or when its boot intro ends), else the
/// count starts now. `reads_library`: the run will read the library, so the
/// extensions will be handed `startup` (a launch that ends with its game
/// never does: nothing to wait for).
pub fn watch(cx: &mut App, window: bool, reads_library: bool) {
    if !armed() {
        return;
    }
    if !reads_library {
        update(|p| p.startup_settled = true);
    }
    if progress().wait_for_startup && !progress().startup_settled {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(LIBRARY_WAIT_CAP).await;
            if !STARTUP_SCHEDULED.load(Ordering::SeqCst) && !progress().startup_settled {
                log::info!("start guard: no library went to the extensions in {LIBRARY_WAIT_CAP:?}; not waiting for their startup");
                update(|p| p.startup_settled = true);
                try_clear();
            }
        })
        .detach();
    }
    if !window {
        count_from_now(cx, STABLE_AFTER);
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST_FRAME_FALLBACK).await;
        // A boot intro holds the first frame back: its end starts the count.
        if !progress().boot_cover {
            cx.update(|cx| count_from_now(cx, Duration::ZERO));
        }
    })
    .detach();
}

/// A window drew its first frame (the first one counts).
pub fn first_frame(cx: &mut App) {
    count_from_now(cx, STABLE_AFTER);
}

/// An extension's boot intro covers the window (it draws nothing else).
pub fn boot_cover_started() {
    update(|p| {
        p.boot_cover = true;
        p.intro_dismissible = true;
    });
}

/// Whether the boot intro on screen can be dismissed by the user (its
/// latest frame says; it may change from one frame to the next).
pub fn boot_intro_dismissible(dismissible: bool) {
    update(|p| p.intro_dismissible = dismissible);
}

/// The boot intro ended (or the user got past it to the tray): the app
/// shows, and the count starts if nothing started it.
pub fn boot_cover_ended(cx: &mut App) {
    if !progress().boot_cover {
        return;
    }
    update(|p| p.boot_cover = false);
    count_from_now(cx, STABLE_AFTER);
    try_clear();
}

/// The library went to the extensions: their `startup` follows. The wait
/// for it is counted from now ([`STARTUP_DELIVERY_CAP`]).
pub fn startup_scheduled(cx: &mut App) {
    if !armed() || !progress().wait_for_startup || STARTUP_SCHEDULED.swap(true, Ordering::SeqCst) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(STARTUP_DELIVERY_CAP).await;
        if !STARTUP_HANDED.load(Ordering::SeqCst) && !progress().startup_settled {
            log::info!("start guard: the extensions' startup was not delivered in {STARTUP_DELIVERY_CAP:?}; not waiting for it");
            update(|p| p.startup_settled = true);
            try_clear();
        }
    })
    .detach();
}

/// The extensions were handed `startup` (with extensions on): the run
/// counts as up [`STARTUP_MARGIN`] later at the earliest.
pub fn startup_delivered(cx: &mut App) {
    if !armed() || !progress().wait_for_startup || STARTUP_HANDED.swap(true, Ordering::SeqCst) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(STARTUP_MARGIN).await;
        update(|p| p.startup_settled = true);
        try_clear();
    })
    .detach();
}

/// Marks the run up `after` from now, unless something started the count
/// already. Runs on the UI thread: a frozen app never clears its file.
fn count_from_now(cx: &mut App, after: Duration) {
    if !armed() || COUNTING.swap(true, Ordering::SeqCst) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(after).await;
        update(|p| p.up = true);
        try_clear();
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One start as `main` runs it: the verdict on what the previous one
    /// left, then this run's file (the extensions on unless blamed).
    fn start(file: &Path, can_run: bool) -> bool {
        let blamed = previous_start_failed(file, can_run);
        write(file, &Marker::now(!blamed, can_run)).unwrap();
        blamed
    }

    #[test]
    fn a_start_that_does_not_stay_up_guards_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config/start-guard.json");
        assert!(!start(&file, true), "nothing left by a previous start");
        // It crashed (nothing cleared the file).
        assert!(start(&file, true), "the next start is guarded");
        let guarded = read(&file).unwrap();
        assert!(!guarded.extensions_on && guarded.extensions);
        // The guarded start crashed too: the extensions were off in it.
        assert!(!start(&file, true), "not blamed: the following start is normal");
    }

    #[test]
    fn a_start_that_stayed_up_or_quit_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("start-guard.json");
        start(&file, true);
        clear(&file); // Stayed up.
        assert!(read(&file).is_none());
        assert!(!start(&file, true));
        clear(&file); // Quit (a normal quit, or a restart), even before it stayed up.
        assert!(!start(&file, true));
        // A guarded run that stays up is cleared like any other: the next start is normal.
        clear(&file);
        start(&file, true);
        assert!(start(&file, true));
        clear(&file);
        assert!(!start(&file, true));
        clear(&file); // Nothing there is fine.
        clear(&file);
    }

    #[test]
    fn extensions_are_blamed_only_when_they_were_on_and_one_can_run_now() {
        let failed = |extensions_on, extensions| Marker::now(extensions_on, extensions);
        assert!(!blames_extensions(None, true), "no failure");
        assert!(blames_extensions(Some(&failed(true, true)), true));
        assert!(!blames_extensions(Some(&failed(true, true)), false), "the culprit was turned off (or stopped) during that run");
        assert!(!blames_extensions(Some(&failed(false, true)), true), "off in that run (safe mode, guarded, the environment)");
        assert!(!blames_extensions(Some(&failed(true, false)), false), "none could run then, none can now");
        assert!(blames_extensions(Some(&failed(true, false)), true), "one was turned on during that run");
    }

    #[test]
    fn a_run_with_extensions_stays_unproven_until_their_startup_settled() {
        let waiting = Progress { wait_for_startup: true, ..Default::default() };
        assert!(!waiting.stayed_up());
        assert!(!Progress { up: true, ..waiting }.stayed_up(), "up 20 s after the first frame, but startup is still to come");
        assert!(!Progress { startup_settled: true, ..waiting }.stayed_up(), "startup went, but the window is not up yet");
        assert!(Progress { up: true, startup_settled: true, ..waiting }.stayed_up());
        // With the extensions off, or none to run, being up is enough.
        assert!(Progress { up: true, ..Default::default() }.stayed_up());
        assert!(!Progress::default().stayed_up());
        // Any quit then is no failure.
        assert!(!waiting.quit_is_a_failure() && !Progress::default().quit_is_a_failure());
    }

    #[test]
    fn a_boot_intro_that_never_ends_never_counts_as_up() {
        let stuck = Progress { wait_for_startup: true, up: true, startup_settled: true, boot_cover: true, intro_dismissible: false };
        assert!(!stuck.stayed_up());
        assert!(stuck.quit_is_a_failure(), "it cannot be dismissed: a quit was the only way out");
        let skippable = Progress { intro_dismissible: true, ..stuck };
        assert!(!skippable.stayed_up(), "still not up while it covers the window");
        assert!(!skippable.quit_is_a_failure(), "a quit (or log-off) during an intro the user could skip is no failure");
        let ended = Progress { boot_cover: false, ..stuck };
        assert!(ended.stayed_up() && !ended.quit_is_a_failure());
    }

    #[test]
    fn a_file_that_does_not_read_is_a_failure_without_blame() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("start-guard.json");
        std::fs::write(&file, "{not json").unwrap();
        assert_eq!(read(&file), Some(Marker::default()));
        assert!(!previous_start_failed(&file, true));
        let m = Marker::now(true, false);
        write(&file, &m).unwrap();
        assert_eq!(read(&file), Some(m));
        assert!(std::fs::read_dir(dir.path()).unwrap().count() == 1, "no temp file left");
    }

    /// The process-wide part, in one test (it shares the statics): only
    /// what this process armed is cleared, once; a second process that hands
    /// its request over never arms, so its quit leaves the instance's file
    /// alone; a quit while a boot intro covers the window keeps the file.
    #[test]
    fn only_the_process_that_armed_the_file_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("start-guard.json");
        write(&file, &Marker::now(true, true)).unwrap();
        quit("a quit in a process that did not arm");
        assert!(read(&file).is_some(), "the instance's file stays");
        arm(file.clone(), true, true);
        assert!(armed() && progress().wait_for_startup);
        // A deliberate restart quits gracefully: the file goes before the new process starts.
        quit("restart");
        assert!(read(&file).is_none() && !armed());
        assert!(!previous_start_failed(&file, true), "the restarted process starts as usual");

        arm(file.clone(), true, true);
        boot_cover_started();
        boot_intro_dismissible(true);
        quit("quitting");
        assert!(read(&file).is_none(), "a skippable intro: the quit clears the file");

        arm(file.clone(), true, true);
        boot_cover_started();
        boot_intro_dismissible(false);
        quit("quitting");
        assert!(read(&file).is_some(), "the intro never ended and cannot be dismissed: the file stays for the next start");
        assert!(!armed(), "and nothing else in this process removes it");
        assert!(previous_start_failed(&file, true));
        update(|p| *p = Progress::default());
    }
}
