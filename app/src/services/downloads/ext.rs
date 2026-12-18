//! The download queue as the extensions see it (`downloads.list`,
//! `downloads.changed`), and their pauses (`downloads.pause`,
//! `downloads.resume`): for this run only, and undone when the extension that
//! paused the queue stops.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_epic::manager::{DmState, Snapshot};
use heronite_epic::progress::Progress;
use heronite_epic::queue::{DmElement, DmStatus, ElementKind};
use heronite_ext::downloads::{
    DownloadCurrent, DownloadKind, DownloadOutcome, DownloadQueue, FinishedDownload, QueueState, QueuedDownload,
};
use heronite_i18n::tr;

use super::Downloads;
use crate::services::extensions;

/// The running download's progress is told at most this often (a change of
/// the state, the queue or the running download is told at once).
const PROGRESS_EVERY: Duration = Duration::from_secs(1);
const MIB: f64 = 1024. * 1024.;

/// What was told to the extensions last, and when its progress was.
#[derive(Default)]
pub(super) struct Told {
    shape: Option<Shape>,
    progress_at: Option<Instant>,
}

/// What a `downloads.changed` is told for at once.
#[derive(PartialEq)]
struct Shape {
    state: QueueState,
    queue: Vec<String>,
    current: Option<String>,
}

impl Told {
    /// Whether `queue` is told now: a new state, queue or running download
    /// always; a new report of the running one's progress (`progress`) once
    /// [`PROGRESS_EVERY`] has passed since the last one told.
    pub(super) fn should_tell(&mut self, queue: &DownloadQueue, progress: bool, now: Instant) -> bool {
        let shape = Shape {
            state: queue.state,
            queue: queue.queue.iter().map(|q| q.key.clone()).collect(),
            current: queue.current.as_ref().map(|c| c.key.clone()),
        };
        if self.shape.as_ref() != Some(&shape) {
            self.shape = Some(shape);
            self.progress_at = Some(now);
            return true;
        }
        if progress && self.progress_at.is_none_or(|at| now.saturating_duration_since(at) >= PROGRESS_EVERY) {
            self.progress_at = Some(now);
            return true;
        }
        false
    }
}

/// Which extension paused the queue, while that pause holds.
#[derive(Debug, Default)]
pub(super) struct ExtPause {
    by: Option<String>,
}

impl ExtPause {
    pub(super) fn paused_by(&mut self, ext_id: &str) {
        self.by = Some(ext_id.to_owned());
    }

    /// The user paused or resumed the queue: the pause is theirs now.
    pub(super) fn forget(&mut self) {
        self.by = None;
    }

    /// The queue is in `state` now: anything but paused ends the pause.
    pub(super) fn on_state(&mut self, state: DmState) {
        if state != DmState::Paused {
            self.by = None;
        }
    }

    /// `ext_id` no longer runs: whether the queue waits for it (and no longer does).
    pub(super) fn release(&mut self, ext_id: &str) -> bool {
        if self.by.as_deref() == Some(ext_id) {
            self.by = None;
            return true;
        }
        false
    }

    pub(super) fn by(&self) -> Option<&str> {
        self.by.as_deref()
    }
}

/// The Collection's key of an element's game (`runner_appName`, legendary
/// when the element names no runner), as the Downloads pill and the
/// Collection name it.
fn key_of(el: &DmElement) -> String {
    let runner = if el.params.runner.is_empty() { "legendary" } else { el.params.runner.as_str() };
    heronite_data::journal::collection_key(runner, &el.params.app_name)
}

fn kind_of(el: &DmElement) -> DownloadKind {
    match el.kind {
        ElementKind::Install => DownloadKind::Install,
        ElementKind::Update => DownloadKind::Update,
    }
}

fn state_of(state: DmState) -> QueueState {
    match state {
        DmState::Idle => QueueState::Idle,
        DmState::Running => QueueState::Running,
        DmState::Paused => QueueState::Paused,
    }
}

fn outcome_of(status: Option<DmStatus>) -> DownloadOutcome {
    match status {
        Some(DmStatus::Done) => DownloadOutcome::Done,
        Some(DmStatus::Error) => DownloadOutcome::Error,
        Some(DmStatus::Abort) => DownloadOutcome::Aborted,
        Some(DmStatus::Paused) => DownloadOutcome::Paused,
        None => DownloadOutcome::Unknown,
    }
}

/// Milliseconds since 1970 as RFC 3339.
fn rfc3339(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(i64::try_from(ms).unwrap_or(0))
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The seconds of a report's `HH:MM:SS` ETA; `None` when unknown (empty,
/// unreadable or zero, as the Downloads pill reads it).
pub(super) fn eta_of(eta: &str) -> Option<u64> {
    crate::services::widgets::eta_secs(eta).filter(|s| *s > 0)
}

/// The first element of the queue, with its last report (`progress`, by app name).
pub(super) fn current_of(snapshot: &Snapshot, progress: &HashMap<String, Progress>) -> Option<DownloadCurrent> {
    let el = snapshot.queue.first()?;
    let running = snapshot.state == DmState::Running;
    let report = progress.get(&el.params.app_name);
    let bytes = |mib: f64| (mib.max(0.) * MIB) as u64;
    Some(DownloadCurrent {
        key: key_of(el),
        kind: kind_of(el),
        title: Some(el.params.title()),
        // Two decimals: a report's percentage is a sum of tenths.
        percent: report.map_or(0., |p| (p.percent.clamp(0., 100.) * 100.).round() / 100.),
        downloaded_bytes: report.map_or(0, |p| bytes(p.downloaded_mib)),
        speed_bytes: report.filter(|_| running).map_or(0, |p| bytes(p.down_speed)),
        eta_secs: report.filter(|_| running).and_then(|p| eta_of(&p.eta)),
    })
}

/// The whole queue, every game with its title (the broker makes what each
/// extension is told), the history newest first.
pub(super) fn queue_of(snapshot: &Snapshot, progress: &HashMap<String, Progress>) -> DownloadQueue {
    let mut finished: Vec<&DmElement> = snapshot.finished.iter().collect();
    finished.sort_by_key(|e| std::cmp::Reverse(e.end_time));
    DownloadQueue {
        state: state_of(snapshot.state),
        current: current_of(snapshot, progress),
        queue: snapshot
            .queue
            .iter()
            .map(|e| QueuedDownload {
                key: key_of(e),
                kind: kind_of(e),
                title: Some(e.params.title()),
                added_at: rfc3339(e.add_to_queue_time),
            })
            .collect(),
        finished: finished
            .into_iter()
            .map(|e| FinishedDownload {
                key: key_of(e),
                kind: kind_of(e),
                title: Some(e.params.title()),
                status: outcome_of(e.status),
                ended_at: rfc3339(e.end_time),
                error: e.error.clone().filter(|_| e.status == Some(DmStatus::Error)),
            })
            .collect(),
        paused_by: None,
    }
}

impl Downloads {
    /// The queue as the extensions see it now.
    pub fn ext_queue(&self) -> DownloadQueue {
        DownloadQueue { paused_by: self.ext_pause.by().map(str::to_owned), ..queue_of(&self.snapshot, &self.progress) }
    }

    /// Hands the queue to the extensions (`downloads.list` reads it) and
    /// tells them it changed when it is worth it ([`Told::should_tell`]):
    /// `progress`, only a new report of the running download came. Nothing
    /// is built while no extension observes the queue.
    pub(super) fn tell_extensions(&mut self, progress: bool, cx: &mut Context<Self>) {
        if !extensions::downloads_watched() {
            self.ext_told = Told::default();
            self.ext_view = None;
            return;
        }
        let view = match (&mut self.ext_view, progress) {
            (Some(view), true) => {
                view.current = current_of(&self.snapshot, &self.progress);
                view
            }
            (slot, _) => slot.insert(queue_of(&self.snapshot, &self.progress)),
        };
        view.paused_by = self.ext_pause.by().map(str::to_owned);
        let tell = self.ext_told.should_tell(view, progress, Instant::now());
        extensions::downloads_changed(cx, view.clone(), tell);
    }

    /// The extension that paused the queue, while its pause holds.
    pub fn paused_by_extension(&self) -> Option<&str> {
        self.ext_pause.by()
    }

    /// `downloads.pause` of extension `ext_id` (`name`): the queue pauses for
    /// this run only, unless nothing runs or waits, or it is paused already.
    pub fn pause_for_extension(&mut self, ext_id: &str, name: &str, cx: &mut Context<Self>) {
        let now = self.manager.snapshot();
        if now.queue.is_empty() || now.state == DmState::Paused {
            return;
        }
        log::info!("downloads: extension {ext_id} pauses the queue");
        self.manager.pause();
        self.ext_pause.paused_by(ext_id);
        self.tell_extensions(false, cx);
        self.toast(cx, tr!("{extension} paused downloads", extension = name.to_owned()), false);
    }

    /// `downloads.resume` of extension `ext_id` (`name`): only while its own
    /// pause holds the queue (the user's pause is the user's to end).
    pub fn resume_for_extension(&mut self, ext_id: &str, name: &str, cx: &mut Context<Self>) {
        if self.manager.snapshot().state != DmState::Paused || self.ext_pause.by() != Some(ext_id) {
            return;
        }
        log::info!("downloads: extension {ext_id} resumes the queue");
        self.ext_pause.forget();
        self.offline.release();
        self.manager.resume();
        self.toast(cx, tr!("{extension} resumed downloads", extension = name.to_owned()), false);
    }

    /// Extension `ext_id` (`name`) no longer runs: a pause of its own that
    /// still holds ends with it.
    pub fn extension_gone(&mut self, ext_id: &str, name: &str, cx: &mut Context<Self>) {
        if !self.ext_pause.release(ext_id) || self.manager.snapshot().state != DmState::Paused {
            return;
        }
        log::info!("downloads: extension {ext_id} paused the queue and no longer runs, resuming it");
        self.offline.release();
        self.manager.resume();
        self.toast(cx, tr!("{extension} no longer runs: downloads resumed", extension = name.to_owned()), false);
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring `gpui_kit`'s own `test` macro over `#[test]`.
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use heronite_epic::manager::{DmState, Snapshot};
    use heronite_epic::progress::Progress;
    use heronite_epic::queue::{DmElement, DmStatus, ElementKind, InstallParams};
    use heronite_ext::downloads::{DownloadKind, DownloadOutcome, QueueState};
    use serde_json::json;

    use super::{current_of, eta_of, outcome_of, queue_of, ExtPause, Told};

    fn el(runner: &str, app: &str, kind: ElementKind, added: u64) -> DmElement {
        let mut e = DmElement::new(
            kind,
            InstallParams {
                app_name: app.into(),
                runner: runner.into(),
                game_info: json!({ "title": format!("{app} title") }),
                ..Default::default()
            },
        );
        e.add_to_queue_time = added;
        e
    }

    fn snapshot(state: DmState) -> Snapshot {
        let mut failed = el("gog", "1207", ElementKind::Install, 0);
        (failed.status, failed.error, failed.end_time) = (Some(DmStatus::Error), Some("disk full".into()), 1_000);
        let mut done = el("nile", "amzn", ElementKind::Update, 0);
        (done.status, done.error, done.end_time) = (Some(DmStatus::Done), Some("not a failure".into()), 2_000);
        Snapshot {
            state,
            queue: vec![el("", "Calluna", ElementKind::Install, 1_797_000_000_000), el("gog", "42", ElementKind::Update, 0)],
            finished: vec![failed, done],
            current: None,
        }
    }

    fn report() -> HashMap<String, Progress> {
        let p = Progress { percent: 42.5, downloaded_mib: 2., eta: "00:01:18".into(), down_speed: 1.5, disk_speed: 3. };
        HashMap::from([("Calluna".to_owned(), p)])
    }

    #[test]
    fn the_queue_is_mapped_with_the_collection_s_keys_and_the_history_newest_first() {
        let q = queue_of(&snapshot(DmState::Running), &report());
        assert_eq!(q.state, QueueState::Running);
        let cur = q.current.as_ref().unwrap();
        assert_eq!((cur.key.as_str(), cur.kind, cur.title.as_deref()), ("legendary_Calluna", DownloadKind::Install, Some("Calluna title")));
        assert_eq!((cur.percent, cur.downloaded_bytes, cur.speed_bytes, cur.eta_secs), (42.5, 2 * 1024 * 1024, 1_572_864, Some(78)));
        let queued: Vec<(&str, DownloadKind)> = q.queue.iter().map(|e| (e.key.as_str(), e.kind)).collect();
        assert_eq!(queued, [("legendary_Calluna", DownloadKind::Install), ("gog_42", DownloadKind::Update)], "the running one first");
        assert_eq!(q.queue[0].added_at, "2026-12-11T14:40:00Z");
        let finished: Vec<(&str, DownloadOutcome, Option<&str>)> =
            q.finished.iter().map(|e| (e.key.as_str(), e.status, e.error.as_deref())).collect();
        assert_eq!(finished, [("nile_amzn", DownloadOutcome::Done, None), ("gog_1207", DownloadOutcome::Error, Some("disk full"))]);
        assert_eq!(q.finished[1].ended_at, "1970-01-01T00:00:01Z");
    }

    #[test]
    fn a_paused_or_empty_queue_has_no_speed_and_no_eta() {
        let paused = queue_of(&snapshot(DmState::Paused), &report());
        let cur = paused.current.unwrap();
        assert_eq!((paused.state, cur.percent, cur.speed_bytes, cur.eta_secs), (QueueState::Paused, 42.5, 0, None));
        let fresh = current_of(&snapshot(DmState::Running), &HashMap::new()).unwrap();
        assert_eq!((fresh.percent, fresh.downloaded_bytes, fresh.eta_secs), (0., 0, None), "no report yet");
        let empty = Snapshot { state: DmState::Idle, queue: Vec::new(), finished: Vec::new(), current: None };
        assert!(queue_of(&empty, &HashMap::new()).current.is_none());
        let statuses = [Some(DmStatus::Abort), Some(DmStatus::Paused), None].map(outcome_of);
        assert_eq!(statuses, [DownloadOutcome::Aborted, DownloadOutcome::Paused, DownloadOutcome::Unknown]);
    }

    #[test]
    fn an_eta_is_read_from_its_hours_minutes_and_seconds() {
        assert_eq!(eta_of("01:02:03"), Some(3723));
        assert_eq!(eta_of("02:03"), Some(123));
        assert_eq!(eta_of("00:00:00"), None, "zero is not known");
        assert_eq!(eta_of(""), None);
        assert_eq!(eta_of("soon"), None);
    }

    #[test]
    fn progress_is_told_once_a_second_and_a_change_at_once() {
        let mut told = Told::default();
        let t0 = Instant::now();
        let mut q = queue_of(&snapshot(DmState::Running), &report());
        assert!(told.should_tell(&q, false, t0), "the first one");
        assert!(!told.should_tell(&q, true, t0 + Duration::from_millis(400)), "progress within the second");
        assert!(!told.should_tell(&q, false, t0 + Duration::from_secs(5)), "nothing new");
        assert!(told.should_tell(&q, true, t0 + Duration::from_millis(1_000)));
        q.state = QueueState::Paused;
        assert!(told.should_tell(&q, false, t0 + Duration::from_millis(1_100)), "a new state at once");
        q.queue.pop();
        assert!(told.should_tell(&q, true, t0 + Duration::from_millis(1_200)), "a shorter queue at once");
        assert!(!told.should_tell(&q, true, t0 + Duration::from_millis(1_300)));
    }

    #[test]
    fn a_pause_of_an_extension_holds_until_anyone_resumes_or_the_user_takes_over() {
        let mut p = ExtPause::default();
        p.paused_by("scheduler");
        p.on_state(DmState::Paused);
        assert_eq!(p.by(), Some("scheduler"));
        assert!(!p.release("other"), "another extension's stop does not resume it");
        assert!(p.release("scheduler"));
        assert_eq!(p.by(), None);
        assert!(!p.release("scheduler"), "once");

        p.paused_by("scheduler");
        p.forget();
        assert!(!p.release("scheduler"), "the user paused or resumed meanwhile");

        p.paused_by("scheduler");
        p.on_state(DmState::Running);
        assert!(!p.release("scheduler"), "resumed by anything");
        p.paused_by("scheduler");
        p.on_state(DmState::Idle);
        assert_eq!(p.by(), None, "the queue emptied");
    }
}
