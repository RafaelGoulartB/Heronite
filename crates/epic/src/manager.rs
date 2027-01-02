use std::sync::Arc;

use heronite_data::DataPaths;
use parking_lot::Mutex;

use crate::cmd::Cancel;
use crate::ops::remove_partial_download;
use crate::progress::Progress;
use crate::queue::{self, now_ms, DmElement, DmFile, DmStatus, ElementKind};

/// What a job returns.
#[derive(Debug, Clone)]
pub struct JobResult {
    pub status: DmStatus,
    pub error: Option<String>,
    /// A fresh transfer can give a more precise total than the store's estimate.
    pub initial_download_bytes: Option<u64>,
}

/// Runs one queue element.
pub trait Job: Send + Sync {
    fn run(&self, element: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult;
}

/// `DownloadManagerState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmState {
    Idle,
    Running,
    Paused,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Event {
    /// State, queue or history changed.
    Changed,
    /// New progress report of the running element.
    Progress { app_name: String, progress: Progress },
    /// An element ended (done, error or abort); `Changed` follows.
    Finished { element: DmElement, error: Option<String> },
    /// An element failed while the connection was down: it stays first in the queue, which is paused until the connection is back.
    HeldOffline { element: DmElement },
    /// "Stop, delete files" could not delete this folder.
    RemoveFailed { title: String, folder: String },
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub state: DmState,
    pub queue: Vec<DmElement>,
    pub finished: Vec<DmElement>,
    /// The element that runs now (first of the queue) and its last report.
    pub current: Option<(String, Option<Progress>)>,
}

struct Current {
    app_name: String,
    cancel: Arc<Cancel>,
    progress: Option<Progress>,
    pause_requested: bool,
    /// Cancelled: it leaves the queue whatever a pause or resume asked.
    cancelled: bool,
    /// `(path, folder)` to delete once the process stopped (cancel + delete).
    remove_on_abort: Option<(String, String)>,
}

struct Inner {
    state: DmState,
    queue: Vec<DmElement>,
    finished: Vec<DmElement>,
    current: Option<Current>,
    worker: bool,
    /// The user (not the shutdown or the connection) paused the queue; saved so a restart keeps it paused.
    user_paused: bool,
    /// The element last held for the connection.
    held: Option<String>,
}

/// A held element that fails again sooner than this after it restarted is not held again.
const HELD_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

/// Blocking check (it may probe the network): `true` when offline.
pub type OfflineCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// Blocking check: `true` for a folder whose files are no longer a download's.
pub type FolderCheck = Arc<dyn Fn(&std::path::Path) -> bool + Send + Sync>;

struct Shared {
    data_paths: DataPaths,
    /// In-memory only (debug fakes): never reads or writes download-manager.json.
    ephemeral: bool,
    job: Arc<dyn Job>,
    notify: Arc<dyn Fn(Event) + Send + Sync>,
    inner: Mutex<Inner>,
    /// Asked on the worker thread after a failed element; see [`DownloadManager::set_offline_check`].
    offline: Mutex<Option<OfflineCheck>>,
    /// Asked before a cancelled download is deleted; see [`DownloadManager::set_folder_check`].
    keep: Mutex<Option<FolderCheck>>,
}

#[derive(Clone)]
pub struct DownloadManager {
    shared: Arc<Shared>,
}

impl DownloadManager {
    /// Loads the persisted queue.
    pub fn new(data_paths: DataPaths, job: Arc<dyn Job>, notify: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let file = queue::load(&data_paths);
        Self::with_state(data_paths, job, notify, file.queue, file.finished, file.user_paused, false)
    }

    /// A queue that lives only in memory (screenshots / debug fakes), starting with what `file` has: it never saves `store/download-manager.json` and deletes no files.
    pub fn new_ephemeral(data_paths: DataPaths, job: Arc<dyn Job>, notify: impl Fn(Event) + Send + Sync + 'static, file: DmFile) -> Self {
        Self::with_state(data_paths, job, notify, file.queue, file.finished, false, true)
    }

    fn with_state(
        data_paths: DataPaths,
        job: Arc<dyn Job>,
        notify: impl Fn(Event) + Send + Sync + 'static,
        queue: Vec<DmElement>,
        finished: Vec<DmElement>,
        user_paused: bool,
        ephemeral: bool,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                data_paths,
                ephemeral,
                job,
                notify: Arc::new(notify),
                inner: Mutex::new(Inner { state: DmState::Idle, queue, finished, current: None, worker: false, user_paused, held: None }),
                offline: Mutex::new(None),
                keep: Mutex::new(None),
            }),
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let g = self.shared.inner.lock();
        Snapshot {
            state: g.state,
            queue: g.queue.clone(),
            finished: g.finished.clone(),
            current: g.queue.first().map(|e| {
                let progress = g.current.as_ref().filter(|c| c.app_name == e.params.app_name).and_then(|c| c.progress.clone());
                (e.params.app_name.clone(), progress)
            }),
        }
    }

    fn persist(&self, g: &Inner) {
        if self.shared.ephemeral {
            return;
        }
        if let Err(err) = queue::save(&self.shared.data_paths, &g.queue, &g.finished, g.user_paused) {
            log::error!("saving the download queue: {err:#}");
        }
    }

    fn emit(&self, ev: Event) {
        (self.shared.notify)(ev);
    }

    pub fn set_offline_check(&self, check: OfflineCheck) {
        *self.shared.offline.lock() = Some(check);
    }

    /// A store's launcher may have installed the game in the folder of a paused download: "Stop,
    /// delete files" leaves what `check` names.
    pub fn set_folder_check(&self, check: FolderCheck) {
        *self.shared.keep.lock() = Some(check);
    }

    /// Deletes a cancelled download's folder; tells when it is still there.
    fn remove_partial(&self, title: String, path: &str, folder: &str) {
        // A pretend download has nothing of its own there: the folder may be a real game's.
        if self.shared.ephemeral {
            return;
        }
        let left = std::path::Path::new(path.trim_matches('\'')).join(folder);
        let keep = self.shared.keep.lock().clone();
        if !keep.is_some_and(|keep| keep(&left)) {
            remove_partial_download(path, folder);
        }
        if left.exists() {
            log::error!("could not delete the cancelled download in {}", left.display());
            self.emit(Event::RemoveFailed { title, folder: left.display().to_string() });
        }
    }

    /// `addToQueue`: replaces an element of the same game, otherwise appends; starts the queue when it was idle.
    pub fn add(&self, element: DmElement) {
        self.enqueue(element, None);
    }

    /// Requeue exactly this failed job. A watcher of the queue and history
    /// must never see the transfer disappear between removal and retry.
    pub fn retry_failed(&self, failed: &DmElement) {
        if failed.status == Some(DmStatus::Error) {
            self.enqueue(DmElement::new(failed.kind, failed.params.clone()), Some(failed));
        }
    }

    fn enqueue(&self, element: DmElement, retry: Option<&DmElement>) {
        {
            let mut g = self.shared.inner.lock();
            let running_same = g.current.as_ref().is_some_and(|c| c.app_name == element.params.app_name);
            if running_same {
                return;
            }
            if let Some(failed) = retry {
                let Some(index) = g.finished.iter().position(|e| e == failed) else { return };
                if g.queue.iter().any(|e| e.same_game(&element.params.app_name, &element.params.runner)) {
                    return;
                }
                g.finished.remove(index);
            }
            match g.queue.iter().position(|e| e.same_game(&element.params.app_name, &element.params.runner)) {
                Some(i) => g.queue[i] = element,
                None => g.queue.push(element),
            }
            self.persist(&g);
        }
        self.emit(Event::Changed);
        let idle = self.shared.inner.lock().state == DmState::Idle;
        if idle {
            self.start();
        }
    }

    /// `initQueue`: runs the queue unless it is paused or already running.
    pub fn start(&self) {
        {
            let mut g = self.shared.inner.lock();
            if g.worker || g.queue.is_empty() {
                if g.queue.is_empty() && g.user_paused {
                    g.user_paused = false;
                    self.persist(&g);
                }
                if g.state == DmState::Paused && !g.worker {
                    g.state = DmState::Idle;
                }
                return;
            }
            if g.user_paused {
                g.state = DmState::Paused;
                drop(g);
                self.emit(Event::Changed);
                return;
            }
            g.state = DmState::Running;
            g.worker = true;
        }
        self.emit(Event::Changed);
        let me = self.clone();
        std::thread::Builder::new().name("epic-downloads".into()).spawn(move || me.worker_loop()).expect("spawning the download worker");
    }

    fn worker_loop(&self) {
        loop {
            let (element, cancel) = {
                let mut g = self.shared.inner.lock();
                if g.state == DmState::Paused {
                    break;
                }
                let Some(first) = g.queue.first_mut() else { break };
                first.start_time = now_ms();
                let element = first.clone();
                let cancel = Cancel::new();
                g.state = DmState::Running;
                g.current = Some(Current {
                    app_name: element.params.app_name.clone(),
                    cancel: cancel.clone(),
                    progress: None,
                    pause_requested: false,
                    cancelled: false,
                    remove_on_abort: None,
                });
                self.persist(&g);
                (element, cancel)
            };
            self.emit(Event::Changed);

            let app = element.params.app_name.clone();
            let mut report = |p: Progress| {
                if let Some(c) = self.shared.inner.lock().current.as_mut() {
                    c.progress = Some(p.clone());
                }
                self.emit(Event::Progress { app_name: app.clone(), progress: p });
            };
            let started = std::time::Instant::now();
            let result = self.shared.job.run(&element, &cancel, &mut report);
            // Blocking (a probe), so before taking the lock (and without the
            // check's own). A stop that was asked for explains the failure by itself.
            let check = self.shared.offline.lock().clone();
            let offline = result.status == DmStatus::Error && !cancel.is_requested() && check.is_some_and(|check| check());

            let mut ended = element.clone();
            ended.end_time = now_ms();
            if let Some(bytes) = result.initial_download_bytes {
                ended.params.initial_download_bytes = Some(bytes);
                ended.params.size = Some(crate::util::file_size(bytes as f64));
            }
            let (events, remove) = {
                let mut g = self.shared.inner.lock();
                let cur = g.current.take();
                // A pause or a cancel that came as the job finished its work
                // leaves the finished install alone.
                let done = result.status == DmStatus::Done;
                let cancelled = cur.as_ref().is_some_and(|c| c.cancelled);
                let pause = !done && !cancelled && cur.as_ref().is_some_and(|c| c.pause_requested);
                // Cancelled or paused during the probe: that wins.
                let held_just_now = g.held.as_deref() == Some(app.as_str()) && started.elapsed() < HELD_AGAIN_AFTER;
                let offline = offline && !cancel.is_requested() && !held_just_now;
                let remove = cur.and_then(|c| c.remove_on_abort).filter(|_| !done && cancelled);
                if pause || offline {
                    if let Some(first) = g.queue.iter_mut().find(|e| e.params.app_name == app) {
                        first.start_time = ended.start_time;
                        first.params = ended.params.clone();
                    }
                    let mut events = Vec::new();
                    if offline && !pause {
                        log::info!("{app} failed while offline: the queue waits for the connection");
                        g.held = Some(app.clone());
                        g.state = DmState::Paused;
                        events.push(Event::HeldOffline { element: ended });
                    }
                    self.persist(&g);
                    (events, remove)
                } else {
                    if g.held.as_deref() == Some(app.as_str()) {
                        g.held = None;
                    }
                    ended.status = Some(result.status);
                    ended.error = result.error.clone().filter(|_| result.status == DmStatus::Error);
                    match g.finished.iter().position(|e| e.params.app_name == app) {
                        Some(i) => g.finished[i] = ended.clone(),
                        None => g.finished.push(ended.clone()),
                    }
                    g.queue.retain(|e| e.params.app_name != app);
                    // DLCs queued after a base game that did not install would
                    // only fail one by one.
                    if !done && ended.kind == ElementKind::Install && !ended.params.install_dlcs.is_empty() {
                        let dlcs = &ended.params.install_dlcs;
                        g.queue.retain(|e| !dlcs.contains(&e.params.app_name));
                    }
                    self.persist(&g);
                    (vec![Event::Finished { element: ended, error: result.error.clone() }], remove)
                }
            };
            if let Some((path, folder)) = remove {
                self.remove_partial(element.params.title(), &path, &folder);
            }
            for ev in events {
                self.emit(ev);
            }
            self.emit(Event::Changed);
        }
        let mut g = self.shared.inner.lock();
        g.worker = false;
        if g.state != DmState::Paused {
            g.state = DmState::Idle;
        }
        if g.queue.is_empty() && g.user_paused {
            g.user_paused = false;
            self.persist(&g);
        }
        drop(g);
        self.emit(Event::Changed);
    }

    /// `pauseCurrentDownload`: stops the process (legendary keeps its resume data); the element stays first in the queue.
    /// It holds for this run only: nothing of it is saved, so the next start runs the queue (see [`Self::pause_by_user`]).
    pub fn pause(&self) {
        {
            let mut g = self.shared.inner.lock();
            g.state = DmState::Paused;
            if let Some(c) = g.current.as_mut() {
                c.pause_requested = true;
                c.cancel.request();
            }
        }
        self.emit(Event::Changed);
    }

    /// The user's pause: like [`pause`](Self::pause), and it survives a restart.
    pub fn pause_by_user(&self) {
        {
            let mut g = self.shared.inner.lock();
            if !g.queue.is_empty() && !g.user_paused {
                g.user_paused = true;
                self.persist(&g);
            }
        }
        self.pause();
    }

    /// The queue is paused because the user asked for it.
    pub fn is_user_paused(&self) -> bool {
        self.shared.inner.lock().user_paused
    }

    /// `resumeCurrentDownload`.
    pub fn resume(&self) {
        {
            let mut g = self.shared.inner.lock();
            if g.user_paused {
                g.user_paused = false;
                self.persist(&g);
            }
            if g.state == DmState::Paused {
                g.state = DmState::Idle;
                if let Some(c) = g.current.as_mut() {
                    // Still stopping: it restarts as soon as the process is gone.
                    c.pause_requested = true;
                    g.state = DmState::Running;
                }
            }
        }
        self.start();
        self.emit(Event::Changed);
    }

    /// `cancelCurrentDownload`: stops the first element and removes it (and
    /// the DLCs queued with it); optionally deletes what was downloaded.
    pub fn cancel_current(&self, app_name: &str, remove_downloaded: bool) {
        let mut stale = None;
        {
            let mut g = self.shared.inner.lock();
            // It may have ended since it was asked about: the next one goes on.
            let Some(first) = g.queue.first().filter(|e| e.params.app_name == app_name).cloned() else { return };
            let dlcs = first.params.install_dlcs.clone();
            g.queue.retain(|e| !dlcs.contains(&e.params.app_name));
            let remove = remove_downloaded.then(|| first.partial_folder()).flatten();
            match g.current.as_mut().filter(|c| c.app_name == first.params.app_name) {
                Some(c) => {
                    // A pause or resume asked for around it does not keep it queued.
                    c.cancelled = true;
                    c.remove_on_abort = remove;
                    c.cancel.request();
                }
                None => {
                    // Not running (paused or idle): drop it right away.
                    g.queue.retain(|e| e.params.app_name != first.params.app_name);
                    stale = remove.map(|r| (first.params.title(), r));
                    if g.queue.is_empty() {
                        g.user_paused = false;
                        if g.state == DmState::Paused {
                            g.state = DmState::Idle;
                        }
                    }
                }
            }
            self.persist(&g);
        }
        self.emit(Event::Changed);
        // A multi-GB folder: neither under the lock nor on the caller's (UI) thread.
        if let Some((title, (path, folder))) = stale {
            let me = self.clone();
            let spawned = std::thread::Builder::new().name("epic-remove-partial".into()).spawn(move || {
                me.remove_partial(title, &path, &folder);
            });
            if let Err(err) = spawned {
                log::error!("removing the partial download: {err}");
            }
        }
    }

    /// `removeFromQueue` for an element that is not running.
    pub fn remove(&self, app_name: &str) {
        {
            let mut g = self.shared.inner.lock();
            if g.current.as_ref().is_some_and(|c| c.app_name == app_name) {
                return;
            }
            let before = g.queue.len();
            g.queue.retain(|e| e.params.app_name != app_name);
            if g.queue.len() == before {
                return;
            }
            if g.queue.is_empty() {
                g.user_paused = false;
            }
            self.persist(&g);
        }
        self.emit(Event::Changed);
    }

    /// Moves a queued element (not the first) up or down.
    pub fn move_element(&self, app_name: &str, up: bool) {
        {
            let mut g = self.shared.inner.lock();
            let Some(i) = g.queue.iter().position(|e| e.params.app_name == app_name) else { return };
            let j = if up { i.checked_sub(1) } else { Some(i + 1) };
            let Some(j) = j.filter(|j| *j < g.queue.len() && *j >= 1 && i >= 1) else { return };
            g.queue.swap(i, j);
            self.persist(&g);
        }
        self.emit(Event::Changed);
    }

    /// Moves a queued element (not the first) to `index`, clamped to the waiting part of the queue (`1..len`): the first one keeps running.
    pub fn move_to(&self, app_name: &str, index: usize) {
        {
            let mut g = self.shared.inner.lock();
            let Some(i) = g.queue.iter().position(|e| e.params.app_name == app_name).filter(|i| *i >= 1) else { return };
            let to = index.clamp(1, g.queue.len() - 1);
            if to == i {
                return;
            }
            let element = g.queue.remove(i);
            g.queue.insert(to, element);
            self.persist(&g);
        }
        self.emit(Event::Changed);
    }

    pub fn clear_finished(&self) {
        {
            let mut g = self.shared.inner.lock();
            g.finished.clear();
            self.persist(&g);
        }
        self.emit(Event::Changed);
    }

    pub fn clear_finished_item(&self, app_name: &str) {
        {
            let mut g = self.shared.inner.lock();
            g.finished.retain(|e| e.params.app_name != app_name);
            self.persist(&g);
        }
        self.emit(Event::Changed);
    }

    pub fn pause_for_shutdown(&self) {
        self.pause();
    }

    /// No worker thread and no element running: nothing is writing to the install folders because of the queue.
    pub fn is_idle(&self) -> bool {
        let g = self.shared.inner.lock();
        !g.worker && g.current.is_none()
    }

    pub fn shutdown(&self) {
        let g = self.shared.inner.lock();
        if let Some(c) = g.current.as_ref() {
            c.cancel.request();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::{ElementKind, InstallParams};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    struct FakeJob {
        blocking: Vec<String>,
        runs: Mutex<Vec<String>>,
        fail: Vec<String>,
        finishing: Vec<String>,
        started: AtomicUsize,
    }

    impl FakeJob {
        fn new(blocking: &[&str], fail: &[&str]) -> Arc<Self> {
            Self::with_finishing(blocking, fail, &[])
        }

        fn with_finishing(blocking: &[&str], fail: &[&str], finishing: &[&str]) -> Arc<Self> {
            let owned = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
            Arc::new(Self {
                blocking: owned(blocking),
                fail: owned(fail),
                finishing: owned(finishing),
                runs: Mutex::new(Vec::new()),
                started: AtomicUsize::new(0),
            })
        }
    }

    impl Job for FakeJob {
        fn run(&self, el: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult {
            let app = el.params.app_name.clone();
            self.runs.lock().push(app.clone());
            self.started.fetch_add(1, Ordering::SeqCst);
            on_progress(Progress { percent: 10., ..Default::default() });
            if self.blocking.contains(&app) || self.finishing.contains(&app) {
                while !cancel.is_requested() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let status = if self.finishing.contains(&app) { DmStatus::Done } else { DmStatus::Abort };
                return JobResult { status, error: None, initial_download_bytes: Some(400 * 1048576) };
            }
            if self.fail.contains(&app) {
                return JobResult::error("boom");
            }
            JobResult::done()
        }
    }

    fn el(app: &str) -> DmElement {
        DmElement::new(
            ElementKind::Install,
            InstallParams {
                app_name: app.into(),
                path: "/tmp/never-used".into(),
                runner: "legendary".into(),
                platform_to_install: "Windows".into(),
                game_info: json!({"title": app, "folder_name": app}),
                ..Default::default()
            },
        )
    }

    fn manager(job: Arc<FakeJob>) -> (DownloadManager, mpsc::Receiver<Event>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let m = DownloadManager::new(DataPaths::at(dir.path()), job, move |e| {
            let _ = tx.lock().send(e);
        });
        (m, rx, dir)
    }

    fn wait_until(m: &DownloadManager, what: &str, cond: impl Fn(&Snapshot) -> bool) {
        for _ in 0..400 {
            if cond(&m.snapshot()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timeout waiting for {what}: {:?}", m.snapshot().state);
    }

    #[test]
    fn pc_retry_moves_the_same_failed_transfer_atomically_from_history() {
        let (m, rx, dir) = manager(FakeJob::new(&[], &["game"]));
        let mut game = el("game");
        game.params.game_info["pcJob"] = json!("original");
        m.add(game);
        wait_until(&m, "failed", |s| s.finished.len() == 1 && s.state == DmState::Idle);
        let failed = m.snapshot().finished.remove(0);
        assert_eq!(failed.status, Some(DmStatus::Error));
        m.pause_by_user();
        let _ = rx.try_iter().count();
        m.retry_failed(&failed);
        assert_eq!(rx.try_iter().filter(|e| matches!(e, Event::Changed)).count(), 1);
        let saved = queue::load(&DataPaths::at(dir.path()));
        assert!(saved.finished.is_empty());
        assert_eq!(saved.queue[0].params.game_info["pcJob"], "original");
        assert_eq!(saved.queue[0].status, None);
    }

    #[test]
    fn elements_run_in_order_and_move_to_finished() {
        let job = FakeJob::new(&[], &["b"]);
        let (m, rx, dir) = manager(job.clone());
        m.add(el("a"));
        m.add(el("b"));
        m.add(el("c"));
        wait_until(&m, "all done", |s| s.finished.len() == 3 && s.state == DmState::Idle);
        let s = m.snapshot();
        assert!(s.queue.is_empty());
        assert_eq!(*job.runs.lock(), ["a", "b", "c"]);
        let st: Vec<_> = s.finished.iter().map(|e| (e.params.app_name.as_str(), e.status)).collect();
        assert_eq!(st, [("a", Some(DmStatus::Done)), ("b", Some(DmStatus::Error)), ("c", Some(DmStatus::Done))]);
        assert!(s.finished.iter().all(|e| e.end_time >= e.start_time && e.start_time > 0));
        let events: Vec<Event> = rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(e, Event::Progress { app_name, .. } if app_name == "a")));
        assert!(events.iter().any(|e| matches!(e, Event::Finished { error: Some(m), .. } if m == "boom")));
        let file = queue::load(&DataPaths::at(dir.path()));
        assert_eq!(file.finished.len(), 3);
        assert!(file.queue.is_empty());
    }

    #[test]
    fn cancel_removes_the_element_and_its_dlcs() {
        let job = FakeJob::new(&["a"], &[]);
        let (m, _rx, _dir) = manager(job.clone());
        let mut base = el("a");
        base.params.install_dlcs = vec!["dlc1".into()];
        m.add(base);
        m.add(el("dlc1"));
        m.add(el("z"));
        wait_until(&m, "a running", |_| job.started.load(Ordering::SeqCst) == 1);
        // Asked about a game that is not the running one (any more).
        m.cancel_current("z", true);
        assert_eq!(m.snapshot().queue.len(), 3);
        m.cancel_current("a", false);
        wait_until(&m, "z done", |s| s.finished.iter().any(|e| e.params.app_name == "z"));
        let s = m.snapshot();
        assert!(!s.finished.iter().any(|e| e.params.app_name == "dlc1"));
        assert!(!job.runs.lock().contains(&"dlc1".to_string()));
    }

    #[test]
    fn deleting_a_paused_download_leaves_a_folder_that_is_a_launchers_by_now() {
        let (m, rx, dir) = manager(FakeJob::new(&[], &[]));
        m.pause_by_user();
        let launchers = dir.path().join("Theirs");
        let check = launchers.clone();
        m.set_folder_check(Arc::new(move |folder| folder == check));
        for name in ["Theirs", "Partial"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
            let mut element = el(name);
            element.params.path = dir.path().to_string_lossy().into_owned();
            element.params.game_info = serde_json::json!({"app_name": name, "title": name, "folder_name": name});
            m.add(element);
            m.cancel_current(name, true);
        }
        let told = rx.iter().find_map(|e| if let Event::RemoveFailed { folder, .. } = e { Some(folder) } else { None });
        assert_eq!(told.as_deref(), launchers.to_str());
        let partial = dir.path().join("Partial");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while partial.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(launchers.is_dir() && !partial.exists());
    }

    #[test]
    fn queued_elements_can_be_removed_reordered_and_replaced() {
        let job = FakeJob::new(&["a"], &[]);
        let (m, _rx, _dir) = manager(job.clone());
        m.add(el("a"));
        wait_until(&m, "a running", |_| job.started.load(Ordering::SeqCst) == 1);
        m.add(el("b"));
        m.add(el("c"));
        m.add(el("d"));
        m.move_element("d", true);
        let order = |m: &DownloadManager| -> Vec<String> { m.snapshot().queue.iter().map(|e| e.params.app_name.clone()).collect() };
        assert_eq!(order(&m), ["a", "b", "d", "c"]);
        m.move_element("b", true); // would swap with the running one: refused
        assert_eq!(order(&m), ["a", "b", "d", "c"]);
        m.move_to("c", 1);
        assert_eq!(order(&m), ["a", "c", "b", "d"]);
        m.move_to("c", 99);
        assert_eq!(order(&m), ["a", "b", "d", "c"]);
        m.move_to("d", 0); // never in front of the running one
        assert_eq!(order(&m), ["a", "d", "b", "c"]);
        m.move_to("a", 2); // the running one stays first
        assert_eq!(order(&m), ["a", "d", "b", "c"]);
        m.move_to("d", 2);
        m.move_to("b", 1);
        assert_eq!(order(&m), ["a", "b", "d", "c"]);
        m.remove("a"); // running: ignored
        m.remove("b");
        assert_eq!(order(&m), ["a", "d", "c"]);
        let mut newer = el("c");
        newer.params.path = "/other".into();
        m.add(newer);
        assert_eq!(m.snapshot().queue[2].params.path, "/other");
        m.pause();
        m.cancel_current("a", false);
        wait_until(&m, "a cancelled", |s| s.state != DmState::Running && s.finished.iter().any(|e| e.params.app_name == "a"));
        m.clear_finished_item("a");
        m.clear_finished();
        assert!(m.snapshot().finished.is_empty());
    }

    #[test]
    fn a_pause_by_the_user_survives_a_restart_until_resumed() {
        let job = FakeJob::new(&["a"], &[]);
        let (m, _rx, dir) = manager(job.clone());
        m.add(el("a"));
        wait_until(&m, "a running", |s| s.state == DmState::Running && job.started.load(Ordering::SeqCst) == 1);
        m.pause_by_user();
        wait_until(&m, "stopped", |s| s.state == DmState::Paused);
        for _ in 0..400 {
            if m.is_idle() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(queue::load(&DataPaths::at(dir.path())).user_paused);
        let job2 = FakeJob::new(&[], &[]);
        let m2 = DownloadManager::new(DataPaths::at(dir.path()), job2.clone(), |_| {});
        assert!(m2.is_user_paused());
        let paused = &m2.snapshot().queue[0].params;
        assert_eq!(paused.initial_download_bytes, Some(400 * 1048576));
        assert_eq!(paused.size.as_deref(), Some("400 MiB"));
        m2.start();
        assert_eq!(m2.snapshot().state, DmState::Paused);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(job2.started.load(Ordering::SeqCst), 0);
        assert_eq!(m2.snapshot().queue.len(), 1);
        m2.add(el("b"));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(job2.started.load(Ordering::SeqCst), 0);
        m2.resume();
        wait_until(&m2, "both done", |s| s.finished.len() == 2);
        assert!(!queue::load(&DataPaths::at(dir.path())).user_paused);
    }

    #[test]
    fn a_pause_that_is_not_the_user_s_holds_for_this_run_only() {
        let job = FakeJob::new(&["a"], &[]);
        let (m, _rx, dir) = manager(job.clone());
        m.add(el("a"));
        wait_until(&m, "a running", |s| s.state == DmState::Running && job.started.load(Ordering::SeqCst) == 1);
        m.pause();
        wait_until(&m, "stopped", |s| s.state == DmState::Paused);
        wait_idle(&m);
        m.add(el("b"));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!((m.snapshot().state, job.started.load(Ordering::SeqCst)), (DmState::Paused, 1), "it holds while the app runs");
        assert!(!m.is_user_paused());
        assert!(!queue::load(&DataPaths::at(dir.path())).user_paused, "nothing of it is saved");
        let job2 = FakeJob::new(&[], &[]);
        let m2 = DownloadManager::new(DataPaths::at(dir.path()), job2.clone(), |_| {});
        assert!(!m2.is_user_paused());
        m2.start();
        wait_until(&m2, "both done after a restart", |s| s.finished.len() == 2);
        assert_eq!(*job2.runs.lock(), ["a", "b"]);
    }

    fn wait_idle(m: &DownloadManager) {
        for _ in 0..400 {
            if m.is_idle() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the worker did not stop");
    }

    #[test]
    fn a_failed_base_game_takes_its_dlcs_out_and_keeps_the_reason() {
        let job = FakeJob::new(&[], &["a"]);
        let (m, rx, dir) = manager(job.clone());
        m.pause();
        let mut base = el("a");
        base.params.install_dlcs = vec!["dlc1".into()];
        m.add(base);
        m.add(el("dlc1"));
        m.add(el("z"));
        m.resume();
        wait_until(&m, "z done", |s| s.finished.iter().any(|e| e.params.app_name == "z") && s.state == DmState::Idle);
        assert_eq!(*job.runs.lock(), ["a", "z"]);
        let s = m.snapshot();
        let a = s.finished.iter().find(|e| e.params.app_name == "a").unwrap();
        assert_eq!((a.status, a.error.as_deref()), (Some(DmStatus::Error), Some("boom")));
        assert!(s.finished.iter().find(|e| e.params.app_name == "z").unwrap().error.is_none());
        assert_eq!(
            queue::load(&DataPaths::at(dir.path())).finished.iter().find(|e| e.params.app_name == "a").unwrap().error.as_deref(),
            Some("boom")
        );
        drop(rx);
    }

    #[test]
    fn a_failure_while_offline_holds_the_queue_instead_of_emptying_it() {
        let job = FakeJob::new(&[], &["a"]);
        let (m, rx, _dir) = manager(job.clone());
        let offline = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let flag = offline.clone();
        m.set_offline_check(Arc::new(move || flag.load(Ordering::SeqCst)));
        m.add(el("a"));
        m.add(el("b"));
        wait_until(&m, "held", |s| s.state == DmState::Paused);
        wait_idle(&m);
        let s = m.snapshot();
        assert!(s.finished.is_empty());
        assert_eq!(s.queue.iter().map(|e| e.params.app_name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(*job.runs.lock(), ["a"]);
        assert!(rx.try_iter().any(|e| matches!(e, Event::HeldOffline { element } if element.params.app_name == "a")));
        offline.store(false, Ordering::SeqCst);
        m.resume();
        wait_until(&m, "both ended", |s| s.finished.len() == 2 && s.state == DmState::Idle);
        assert_eq!(m.snapshot().finished.iter().find(|e| e.params.app_name == "a").unwrap().status, Some(DmStatus::Error));
    }
}
