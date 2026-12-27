use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use futures::future::{select, Either};
use gpui_kit::*;
use heronite_metadata::sources::{DownloadState, Phase, ProgressSnapshot};

use super::hub::{HubEvent, MetadataHub};

const POLL: Duration = Duration::from_millis(250);

/// What Settings shows of one source's download.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum SourceDownloadUi {
    #[default]
    Idle,
    Running(ProgressSnapshot),
    Ready,
    Failed(String),
}

impl SourceDownloadUi {
    fn progress(&self) -> Option<ProgressSnapshot> {
        match self {
            Self::Running(p) => Some(*p),
            _ => None,
        }
    }

    fn finished(result: anyhow::Result<()>) -> Self {
        match result {
            Ok(()) => Self::Ready,
            Err(e) if heronite_metadata::sources::download::is_cancelled(&e) => Self::Idle,
            Err(e) => Self::Failed(format!("{e:#}")),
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
            "downloading" => (missing, SourceDownloadUi::Running(snapshot(Phase::Downloading, 109_521_005))),
            "preparing" => (missing, SourceDownloadUi::Running(snapshot(Phase::Preparing, 580_584_091))),
            "ready" => {
                let refreshed = SystemTime::now() - Duration::from_secs(2 * 86_400);
                (
                    Some(DownloadState { ready: true, refreshed_at: Some(refreshed), size_on_disk: 79_822_848, retry_at: None }),
                    SourceDownloadUi::default(),
                )
            }
            "failed" => (missing, SourceDownloadUi::Failed("Could not reach gamesdb.launchbox-app.com".into())),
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
            return f.ui.progress().map(|p| (f.source.clone(), p)).into_iter().collect();
        }
        let mut running: Vec<_> = self.source_downloads.iter().filter_map(|(id, ui)| Some((id.clone(), ui.progress()?))).collect();
        running.sort_by(|a, b| a.0.cmp(&b.0));
        running
    }

    /// Whether the database of `id` is downloading.
    pub fn source_downloading(&self, id: &str) -> bool {
        self.source_download(id).progress().is_some()
    }

    /// The made-up download state of `id`, if `HERONITE_DEBUG_SOURCE_DOWNLOAD` names it.
    pub fn fake_download_state(&self, id: &str) -> Option<DownloadState> {
        self.fake_download.as_ref().filter(|f| f.source == id).and_then(|f| f.state.clone())
    }

    /// Manual and idle downloads own their progress until the worker returns.
    /// The last byte can arrive before indexing finishes or fails.
    pub fn download_source(&mut self, id: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.fake_download.is_some() || self.source_downloading(id) {
            return Task::ready(());
        }
        let service = self.service.clone();
        let source = id.to_string();
        self.source_downloads.insert(source.clone(), SourceDownloadUi::Running(ProgressSnapshot::default()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let id = source.clone();
            let mut download = cx.background_spawn(async move { service.download_source(&id) });
            let result = loop {
                if let Either::Left((result, _)) = select(&mut download, cx.background_executor().timer(POLL)).await {
                    break result;
                }
                let alive = this.update(cx, |this, cx| {
                    let Some(progress) = this.service.source_download_progress(&source) else { return };
                    let Some(SourceDownloadUi::Running(previous)) = this.source_downloads.get_mut(&source) else { return };
                    if *previous != progress {
                        *previous = progress;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            };
            this.update(cx, |this, cx| {
                let ui = SourceDownloadUi::finished(result);
                if let SourceDownloadUi::Failed(error) = &ui {
                    log::warn!("downloading the database of {source}: {error}");
                }
                this.source_downloads.insert(source, ui);
                cx.emit(HubEvent::SourceDownloaded);
                cx.notify();
            })
            .ok();
        })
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
                let ui = done.map_or_else(|e| SourceDownloadUi::Failed(format!("{e:#}")), |()| SourceDownloadUi::Idle);
                this.source_downloads.insert(source, ui);
                cx.emit(HubEvent::SourceDownloaded);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// The downloads the hub follows, by source id.
pub type SourceDownloads = HashMap<String, SourceDownloadUi>;

#[cfg(test)]
mod tests {
    use super::SourceDownloadUi;
    use heronite_metadata::sources::download::Cancelled;

    #[test]
    fn only_successful_downloads_report_completion() {
        let success = SourceDownloadUi::finished(Ok(()));
        let cancelled = SourceDownloadUi::finished(Err(Cancelled.into()));
        let failed = SourceDownloadUi::finished(Err(anyhow::anyhow!("invalid archive")));
        assert_eq!(success, SourceDownloadUi::Ready);
        assert_eq!(cancelled, SourceDownloadUi::Idle);
        assert_eq!(failed, SourceDownloadUi::Failed("invalid archive".into()));
        for state in [success, cancelled, failed] {
            assert!(state.progress().is_none());
        }
    }
}
