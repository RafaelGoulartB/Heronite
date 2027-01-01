//! One running game's file sources. Inotify wakes the stability check.
//! Periodic metadata snapshots cover missed events and unavailable watches.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc;
use futures::future::{pending, Either};
use futures::{FutureExt, StreamExt};
use notify::event::{AccessKind, AccessMode, ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::{live, Source};

const DEBOUNCE: Duration = Duration::from_millis(40);
const STABLE: Duration = Duration::from_millis(80);
// A missed event still leaves time in the ten-second capture window.
const SAFETY_POLL: Duration = Duration::from_secs(6);
const RELOCATE: Duration = live::POLL.saturating_mul(live::RELOCATE_EVERY);

#[derive(Default)]
struct Activity {
    writing: AtomicBool,
    modified: AtomicBool,
    pending: AtomicBool,
}

type Files = HashMap<PathBuf, Arc<Activity>>;

fn note(event: &Event, files: &Files) -> bool {
    let writing = match event.kind {
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Any) => true,
        EventKind::Access(AccessKind::Close(AccessMode::Write)) | EventKind::Modify(ModifyKind::Name(_)) | EventKind::Remove(_) => false,
        _ => return false,
    };
    let mut wake = false;
    for file in event.paths.iter().filter_map(|path| files.get(path)) {
        let was_writing = file.writing.swap(writing, Ordering::Relaxed);
        if matches!(event.kind, EventKind::Modify(ModifyKind::Data(_))) {
            file.modified.store(true, Ordering::Relaxed);
        }
        if !writing || !was_writing {
            file.pending.store(true, Ordering::Release);
            wake = true;
        }
    }
    wake
}

// Wine may choose a different case on first save. Let the regular local
// locator decide which spelling wins, once per candidate on this watch.
fn new_spelling(event: &Event, local: &mut Vec<PathBuf>) -> bool {
    if !matches!(
        event.kind,
        EventKind::Access(AccessKind::Close(AccessMode::Write)) | EventKind::Modify(ModifyKind::Name(RenameMode::To | RenameMode::Both))
    ) {
        return false;
    }
    let Some(path) = event.paths.last() else { return false };
    let Some(name) = path.file_name() else { return false };
    let changed = local
        .iter()
        .position(|file| file.file_name().is_some_and(|f| f != name && f.eq_ignore_ascii_case(name)) && file.parent() == path.parent());
    let Some(i) = changed else { return false };
    local.swap_remove(i);
    true
}

struct Events {
    watcher: RecommendedWatcher,
    missing: Vec<PathBuf>,
    rx: mpsc::Receiver<()>,
    files: Arc<Files>,
}

impl Events {
    fn start(groups: &[Group], previous: Option<&Self>, mut relocate: mpsc::Sender<()>) -> Option<Self> {
        // The old watch can still see writes while the new one is armed.
        let files: Files = groups
            .iter()
            .flat_map(|group| &group.files)
            .map(|path| (path.clone(), previous.and_then(|e| e.files.get(path)).cloned().unwrap_or_default()))
            .collect();
        // Watch only immediate parents, including those of saves yet to be
        // created. A missing directory is retried without climbing the tree.
        let dirs: HashSet<_> = files
            .keys()
            .filter_map(|file| file.parent())
            .filter(|dir| dir.is_absolute() && dir.parent().is_some())
            .map(|dir| dir.to_owned())
            .collect();
        if !dirs.iter().any(|dir| dir.is_dir()) {
            return None;
        }
        let missing = dirs.iter().cloned().collect();
        // futures mpsc reserves one slot per sender. One wake covers every
        // write up to the next sample, even when the game rewrites in a loop.
        let (mut tx, rx) = mpsc::channel(0);
        let files = Arc::new(files);
        let watched = files.clone();
        let mut local: Vec<_> = groups.iter().filter(|g| g.source == Source::Local).flat_map(|g| &g.files).cloned().collect();
        let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let Ok(event) = event else { return tx.close_channel() };
            let moved = matches!(event.kind, EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)));
            if event.need_rescan() || moved && event.paths.iter().any(|path| dirs.contains(path)) {
                tx.close_channel();
            } else if !local.is_empty() && new_spelling(&event, &mut local) {
                let _ = relocate.try_send(());
            } else if note(&event, &watched) {
                let _ = tx.try_send(());
            }
        })
        .ok()?;
        let mut events = Self { watcher, missing, rx, files };
        events.retry();
        Some(events)
    }

    fn retry(&mut self) {
        self.missing.retain(|dir| !dir.is_dir() || self.watcher.watch(dir, RecursiveMode::NonRecursive).is_err());
    }

    // Drain all hints for this source. A different source may have lost
    // its watch and still needs to be checked by the safety poll.
    fn take(&self, files: &[PathBuf]) -> bool {
        let mut pending = false;
        for path in files {
            pending |= self.files[path].pending.swap(false, Ordering::Acquire);
        }
        pending
    }
}

struct Group {
    source: Source,
    files: Vec<PathBuf>,
    poll: live::Poll,
    settling: Option<Settling>,
    close_by: Option<Instant>,
}

struct Settling {
    check_at: Instant,
    read_by: Instant,
}

impl Group {
    fn next_check(&self) -> Option<Instant> {
        self.close_by.or_else(|| self.settling.as_ref().map(|s| s.check_at))
    }

    fn sample(&mut self, events: Option<&Events>, now: Instant, quiet: Duration) -> bool {
        // A write may pause for longer than the debounce. Wait for close,
        // bounded for long-lived handles such as Comet's SQLite WAL.
        let mut modified = false;
        if let Some(events) = events {
            let files = self.files.iter().map(|file| &events.files[file]);
            if files.clone().any(|file| file.writing.load(Ordering::Relaxed)) {
                if now < *self.close_by.get_or_insert(now + live::POLL) {
                    return false;
                }
                for file in files.clone() {
                    file.writing.store(false, Ordering::Relaxed);
                }
            }
            // Count actual data writes even on coarse timestamps. Opening
            // a file for writing and closing it again is common too.
            for file in files {
                modified |= file.modified.swap(false, Ordering::Relaxed);
            }
        }
        self.close_by = None;
        if self.files.is_empty() {
            self.settling = None;
            self.poll.see(live::Stamp::default());
            return false;
        }
        if self.poll.see(live::stamp(&self.files)) != live::Seen::Changed && !modified {
            return false;
        }
        // Start the quiet interval after the metadata lookup. Keep the
        // poller's upper bound for a continuously replaced file.
        let sampled_at = now.max(Instant::now());
        let read_by = self.settling.as_ref().map_or(sampled_at + live::SETTLE * live::SETTLE_TRIES, |s| s.read_by);
        self.settling = Some(Settling { check_at: (sampled_at + quiet).min(read_by), read_by });
        true
    }
}

pub(super) struct Monitor {
    groups: Vec<Group>,
    events: Option<Events>,
    relocate: mpsc::Sender<()>,
    rescan: mpsc::Receiver<()>,
    poll_at: Instant,
    locate_at: Instant,
}

impl Monitor {
    pub(super) fn new() -> (Self, mpsc::Sender<()>) {
        let (tx, rescan) = mpsc::channel(0);
        let now = Instant::now();
        (Self { groups: Vec::new(), events: None, relocate: tx.clone(), rescan, poll_at: now, locate_at: now }, tx)
    }

    fn rearm(&mut self) {
        self.events = Events::start(&self.groups, self.events.as_ref(), self.relocate.clone());
    }

    pub(super) fn needs_paths(&mut self) -> bool {
        self.rescan.try_recv().is_ok() || Instant::now() >= self.locate_at
    }

    pub(super) fn locate(&mut self, mut paths: Vec<(Source, Vec<PathBuf>)>) {
        for (_, files) in &mut paths {
            files.sort_unstable();
            files.dedup();
        }
        self.locate_at = Instant::now() + RELOCATE;
        // A periodic lookup can fall in the middle of a write. Keep the
        // watch, the close-write state and the independent safety deadline.
        if self.groups.iter().map(|g| (g.source, &g.files)).eq(paths.iter().map(|(source, files)| (*source, files))) {
            return;
        }
        let mut before = std::mem::take(&mut self.groups);
        for (source, files) in paths {
            let group = if let Some(i) = before.iter().position(|g| g.source == source) {
                let mut group = before.swap_remove(i);
                if group.files != files {
                    group.files = files;
                    group.settling = None;
                    group.close_by = None;
                }
                group
            } else {
                let mut poll = live::Poll::default();
                poll.see(live::stamp(&files));
                Group { source, files, poll, settling: None, close_by: None }
            };
            self.groups.push(group);
        }
        self.rearm();
        // Close the gap between the baseline and inotify registration.
        // Re-discovery keeps the previous stamps, even for an empty list.
        let now = Instant::now();
        for group in &mut self.groups {
            group.sample(self.events.as_ref(), now, live::SETTLE);
        }
        self.poll_at = now + self.interval();
    }

    fn interval(&self) -> Duration {
        if self.groups.iter().all(|g| g.files.is_empty()) {
            RELOCATE
        } else if self.events.as_ref().is_some_and(|e| e.missing.is_empty()) {
            SAFETY_POLL
        } else {
            live::POLL
        }
    }

    async fn wait(&mut self, timeout: impl Future) -> bool {
        let event = match &mut self.events {
            Some(events) => Either::Left(events.rx.next()),
            None => Either::Right(pending()),
        };
        let change = futures::select_biased! {
            _ = self.rescan.select_next_some() => {
                self.locate_at = Instant::now();
                return false;
            },
            _ = timeout.fuse() => return false,
            change = event.fuse() => change,
        };
        if change.is_none() {
            // A rescan, lost directory or backend error. Check now and
            // rearm on the next poll so a failing backend cannot spin.
            self.events = None;
            self.poll_at = Instant::now() + live::POLL;
        }
        true
    }

    fn sample(&mut self, now: Instant, notified: bool, due: bool) -> Vec<Source> {
        let watching = self.events.is_some();
        if due {
            match &mut self.events {
                Some(events) => events.retry(),
                None => self.rearm(),
            }
        }
        let mut ready = Vec::new();
        let mut missed = false;
        for group in &mut self.groups {
            let check = group.next_check();
            // Keep events arriving during the quiet interval for the next
            // sample. Only a writer waiting for close needs an earlier wake.
            if group.close_by.is_none() && check.is_some_and(|at| at > now) {
                continue;
            }
            let signalled = self.events.as_ref().map_or(notified, |events| events.take(&group.files));
            let timed = check.map_or(due, |at| now >= at);
            if !signalled && !timed {
                continue;
            }
            let quiet = if signalled && self.events.is_some() { STABLE } else { live::SETTLE };
            if group.sample(self.events.as_ref(), now, quiet) {
                missed |= due && !signalled && check.is_none();
            }
            if group.next_check().is_some_and(|at| at <= now) {
                group.settling = None;
                ready.push(group.source);
            }
        }
        if missed && watching {
            // A watch can silently stay on the old directory after a move.
            self.rearm();
        }
        if due {
            self.poll_at = now + self.interval();
        }
        ready
    }

    /// Runs on the background executor. The session owns the future and
    /// its watcher, including while waiting for a write to finish.
    pub(super) async fn next<T: Future>(&mut self, server: Option<Instant>, timer: impl Fn(Duration) -> T) -> Vec<Source> {
        loop {
            let until = server.map_or(self.locate_at, |at| at.min(self.locate_at));
            let check = self.groups.iter().filter_map(Group::next_check).min().unwrap_or(self.poll_at);
            let deadline = check.min(self.poll_at).min(until);
            let notified = self.wait(timer(deadline.saturating_duration_since(Instant::now()))).await;
            if notified {
                timer(DEBOUNCE.min(until.saturating_duration_since(Instant::now()))).await;
                if let Some(events) = &mut self.events {
                    let _ = events.rx.try_recv();
                }
            }
            let now = Instant::now();
            let due = now >= self.poll_at;
            let ready = self.sample(now, notified, due);
            if !ready.is_empty() || due || now >= until || now >= self.locate_at {
                return ready;
            }
        }
    }
}

#[cfg(test)]
mod tests;
