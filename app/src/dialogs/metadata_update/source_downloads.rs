//! The databases metadata sources download (`Needs::Download`: the
//! LaunchBox Games Database): the hub starts, cancels and removes them off
//! the UI thread and follows a running one, so Settings → Metadata draws
//! its progress whatever source it is and whether the page was open when
//! it started. The idle maintenance's weekly refresh shows the same way.
//!
//! Debug: `HERONITE_DEBUG_SOURCE_DOWNLOAD=<source id>:<state>` shows a
//! state without the network: `none` (not downloaded), `downloading[:<percent>]`,
//! `preparing[:<percent>]`, `ready`, `failed`.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use gpui_kit::*;
use heronite_metadata::sources::{DownloadState, Phase, ProgressSnapshot};

use super::hub::{HubEvent, MetadataHub};

/// How often a running download's progress is read.
const POLL: Duration = Duration::from_millis(250);

/// What Settings shows of one source's download.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceDownloadUi {
    /// Running: its progress.
    pub progress: Option<ProgressSnapshot>,
    /// The last attempt failed (not cancelled): why.
    pub error: Option<String>,
    /// This hub owns a running task and its completion callback.
    manual: bool,
}

impl SourceDownloadUi {
    fn starting() -> Self {
        Self { progress: Some(ProgressSnapshot::default()), error: None, manual: true }
    }

    /// An install notification can arrive after a successor starts. Only
    /// resample an existing mirror. A new row would have no poller.
    pub(super) fn reconcile_mirror(&mut self, progress: Option<ProgressSnapshot>) {
        if !self.manual && self.progress.is_some() {
            self.progress = progress;
        }
    }
}

/// The state `HERONITE_DEBUG_SOURCE_DOWNLOAD` asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeDownload {
    pub source: String,
    /// `Some`: the database is (or is not) there, whatever is on disk.
    pub state: Option<DownloadState>,
    pub ui: SourceDownloadUi,
}

impl FakeDownload {
    pub fn from_env() -> Option<Self> {
        let raw = crate::env::value("HERONITE_DEBUG_SOURCE_DOWNLOAD")?;
        let mut parts = raw.split(':');
        let source = parts.next()?.trim().to_string();
        let kind = parts.next().unwrap_or("none");
        let percent: u64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(42);
        let missing = Some(DownloadState::default());
        let snapshot = |phase, total: u64| ProgressSnapshot { phase, done: total * percent / 100, total: Some(total) };
        let (state, ui) = match kind {
            "downloading" => {
                (missing, SourceDownloadUi { progress: Some(snapshot(Phase::Downloading, 109_521_005)), ..Default::default() })
            }
            "preparing" => (missing, SourceDownloadUi { progress: Some(snapshot(Phase::Preparing, 580_584_091)), ..Default::default() }),
            "ready" => {
                let refreshed = SystemTime::now() - Duration::from_secs(2 * 86_400);
                (
                    Some(DownloadState { ready: true, refreshed_at: Some(refreshed), size_on_disk: 79_822_848, retry_at: None }),
                    SourceDownloadUi::default(),
                )
            }
            "failed" => {
                (missing, SourceDownloadUi { error: Some("Could not reach gamesdb.launchbox-app.com".into()), ..Default::default() })
            }
            _ => (missing, SourceDownloadUi::default()),
        };
        Some(Self { source, state, ui })
    }
}

impl MetadataHub {
    /// The download of `id` as Settings shows it.
    pub fn source_download(&self, id: &str) -> SourceDownloadUi {
        match &self.fake_download {
            Some(f) if f.source == id => f.ui.clone(),
            _ => self.source_downloads.get(id).cloned().unwrap_or_default(),
        }
    }

    /// The databases downloading now, by source id, with their progress
    /// (console mode's activity pill).
    pub fn running_source_downloads(&self) -> Vec<(String, ProgressSnapshot)> {
        if let Some(f) = &self.fake_download {
            return f.ui.progress.map(|p| (f.source.clone(), p)).into_iter().collect();
        }
        let mut running: Vec<_> = self.source_downloads.iter().filter_map(|(id, ui)| Some((id.clone(), ui.progress?))).collect();
        running.sort_by(|a, b| a.0.cmp(&b.0));
        running
    }

    /// Whether the database of `id` is downloading.
    pub fn source_downloading(&self, id: &str) -> bool {
        self.source_download(id).progress.is_some()
    }

    /// The made-up download state of `id`, if `HERONITE_DEBUG_SOURCE_DOWNLOAD` names it.
    pub fn fake_download_state(&self, id: &str) -> Option<DownloadState> {
        self.fake_download.as_ref().filter(|f| f.source == id).and_then(|f| f.state.clone())
    }

    /// Downloads (or refreshes) the database of source `id` off the UI
    /// thread; the user asked for it.
    pub fn download_source(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.fake_download.is_some() || self.source_downloading(id) {
            return;
        }
        let service = self.service.clone();
        let source = id.to_string();
        self.source_downloads.insert(source.clone(), SourceDownloadUi::starting());
        cx.spawn(async move |this, cx| {
            let id = source.clone();
            let done = cx.background_spawn(async move { service.download_source(&id) }).await;
            this.update(cx, |this, cx| {
                let success = done.is_ok();
                let error = match done {
                    Ok(()) => None,
                    Err(e) if heronite_metadata::sources::download::is_cancelled(&e) => None,
                    Err(e) => {
                        log::warn!("downloading the database of {source}: {e:#}");
                        Some(format!("{e:#}"))
                    }
                };
                // Another transfer may already own the slot.
                let progress = this.service.source_download_progress(&source);
                this.source_downloads.insert(source.clone(), SourceDownloadUi { progress, error, manual: false });
                cx.emit(HubEvent::SourceDownloaded(success.then_some(source)));
                cx.notify();
            })
            .ok();
        })
        .detach();
        self.follow_downloads(cx);
        cx.notify();
    }

    /// Asks the download of `id` to stop; what was in use stays.
    pub fn cancel_source_download(&mut self, id: &str) {
        self.service.cancel_source_download(id);
    }

    /// Removes the database of `id` off the UI thread.
    pub fn remove_source_download(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.fake_download.is_some() || self.source_downloading(id) {
            return;
        }
        let service = self.service.clone();
        let source = id.to_string();
        cx.spawn(async move |this, cx| {
            let id = source.clone();
            let done = cx.background_spawn(async move { service.remove_source_download(&id) }).await;
            this.update(cx, |this, cx| {
                let success = done.is_ok();
                let error = done.err().map(|e| format!("{e:#}"));
                let row = this.source_downloads.entry(source.clone()).or_default();
                if !row.manual {
                    row.error = error;
                }
                cx.emit(HubEvent::SourceDownloaded(success.then_some(source)));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the progress of the running downloads (the user's and the idle
    /// refresh's) until none runs. One loop at a time.
    pub(super) fn follow_downloads(&mut self, cx: &mut Context<Self>) {
        if self.following_downloads {
            return;
        }
        self.following_downloads = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(POLL).await;
            let alive = this.update(cx, |this, cx| {
                let running = this.service.downloading_sources();
                let (changed, busy) = poll_progress(&mut this.source_downloads, &running, |id| this.service.source_download_progress(id));
                if changed {
                    cx.notify();
                }
                if !busy {
                    this.following_downloads = false;
                }
                busy
            });
            if !matches!(alive, Ok(true)) {
                break;
            }
        })
        .detach();
    }
}

/// The downloads the hub follows, by source id.
pub type SourceDownloads = HashMap<String, SourceDownloadUi>;

fn poll_progress(rows: &mut SourceDownloads, running: &[String], snapshot: impl Fn(&str) -> Option<ProgressSnapshot>) -> (bool, bool) {
    // The id list discovers new jobs. Re-read the slot even for an id
    // missing from that list: it may have stopped or acquired a successor.
    for id in running {
        rows.entry(id.clone()).or_default();
    }
    let mut changed = false;
    let mut busy = false;
    for (id, row) in rows {
        let progress = snapshot(id);
        // Only the manual task's callback can finish it, including the gap
        // before the task has acquired its service slot.
        if row.progress != progress && (progress.is_some() || !row.manual) {
            row.progress = progress;
            changed = true;
        }
        busy |= row.progress.is_some();
    }
    (changed, busy)
}

#[cfg(test)]
mod tests {
    use super::{poll_progress, Phase, ProgressSnapshot, SourceDownloadUi, SourceDownloads};

    #[test]
    fn external_progress_ends_without_finishing_a_manual_request() {
        let mut rows = SourceDownloads::new();
        let id = "launchbox".to_string();
        let other = "manual".to_string();
        rows.insert(other.clone(), SourceDownloadUi::starting());
        let full = ProgressSnapshot { phase: Phase::Preparing, done: 10, total: Some(10) };
        assert_eq!(poll_progress(&mut rows, std::slice::from_ref(&id), |k| (k == id).then_some(full)), (true, true));
        assert_eq!(rows[&id].progress, Some(full));
        // The service has released its slot, regardless of success, failure or cancellation.
        // A manual task can still be waiting to register with the service.
        assert_eq!(poll_progress(&mut rows, &[], |_| None), (true, true));
        assert_eq!(rows[&id].progress, None);
        assert_eq!(rows[&other].progress, Some(ProgressSnapshot::default()));
        rows.insert(other.clone(), SourceDownloadUi { error: Some("offline".into()), ..Default::default() });
        assert_eq!(poll_progress(&mut rows, &[], |_| None), (false, false));
        assert_eq!(rows[&other].error.as_deref(), Some("offline"));
    }

    #[test]
    fn progress_follows_the_live_transfer_even_when_a_predecessor_ended() {
        let mut rows = SourceDownloads::new();
        let id = "launchbox".to_string();
        let old = ProgressSnapshot { phase: Phase::Preparing, done: 99, total: Some(99) };
        let next = ProgressSnapshot { phase: Phase::Downloading, done: 1, total: None };
        let ids = std::slice::from_ref(&id);
        assert_eq!(poll_progress(&mut rows, ids, |_| Some(old)), (true, true));
        // A successor started after the running-id list was sampled.
        assert_eq!(poll_progress(&mut rows, &[], |_| Some(next)), (true, true));
        assert_eq!(rows[&id].progress, Some(next));
        assert_eq!(poll_progress(&mut rows, ids, |_| Some(next)), (false, true));
        assert_eq!(poll_progress(&mut rows, ids, |_| None), (true, false));
        assert_eq!(rows[&id].progress, None);
    }

    #[test]
    fn late_install_only_reconciles_an_existing_mirror() {
        let next = ProgressSnapshot { phase: Phase::Downloading, done: 2, total: None };
        let mut row = SourceDownloadUi { progress: Some(ProgressSnapshot::default()), ..Default::default() };
        row.reconcile_mirror(Some(next));
        assert_eq!(row.progress, Some(next));
        row.reconcile_mirror(None);
        assert_eq!(row.progress, None);
        row.reconcile_mirror(Some(next));
        assert_eq!(row.progress, None, "an idle row has no poller");
        let mut manual = SourceDownloadUi::starting();
        manual.reconcile_mirror(Some(next));
        manual.reconcile_mirror(None);
        assert_eq!(manual, SourceDownloadUi::starting());
    }
}
