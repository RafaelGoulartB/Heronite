//! Heronite's download queue as extensions see it (`downloads.list` and the
//! `downloads.changed` event, `[permissions.downloads] observe`): what the
//! host hands over, and what each extension is told of it.

use heronite_package::net::scrub;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The most finished downloads `downloads.list` gives (the newest).
pub const MAX_FINISHED: usize = 20;
/// The most characters of a failed download's `error`.
pub const MAX_ERROR: usize = 200;

/// Whether the queue works, waits or has nothing to do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueState {
    #[default]
    Idle,
    Running,
    Paused,
}

/// What a queued download does to its game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadKind {
    Install,
    Update,
}

/// How a download of the history ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadOutcome {
    Done,
    Error,
    /// Cancelled ("Stop" on the Downloads page).
    Aborted,
    /// Left paused in the history by an older queue file.
    Paused,
    /// The history does not say.
    Unknown,
}

/// The download that runs now (or waits first in a paused queue).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadCurrent {
    /// The game's library key (`<runner>_<app name>`).
    pub key: String,
    pub kind: DownloadKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 0 to 100.
    pub percent: f64,
    pub downloaded_bytes: u64,
    /// 0 while the queue does not run.
    pub speed_bytes: u64,
    /// `None` when unknown, or while the queue does not run.
    pub eta_secs: Option<u64>,
}

/// A download of the queue, the running one first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedDownload {
    pub key: String,
    pub kind: DownloadKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// RFC 3339.
    pub added_at: String,
}

/// A download of the history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishedDownload {
    pub key: String,
    pub kind: DownloadKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub status: DownloadOutcome,
    /// RFC 3339.
    pub ended_at: String,
    /// Why it failed (only for [`DownloadOutcome::Error`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The queue as the host hands it over (`downloads.list`): every game, with
/// its title; [`Self::seen_by`] makes what one extension is told.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadQueue {
    pub state: QueueState,
    pub current: Option<DownloadCurrent>,
    pub queue: Vec<QueuedDownload>,
    /// Newest first.
    pub finished: Vec<FinishedDownload>,
    /// The extension whose `downloads.pause` holds the queue paused now (not
    /// the user's pause, nor the one for a lost connection). Never told to
    /// an extension: each learns only whether the pause is its own.
    #[serde(skip)]
    pub paused_by: Option<String>,
}

impl DownloadQueue {
    /// What an extension is told: titles only when it may read the games
    /// (`titles`), nothing of a game `hidden` to it (the running one is then
    /// `null`, the state still says it runs), the newest [`MAX_FINISHED`]
    /// of the history, and a failure's reason on one short line.
    pub fn seen_by(&self, titles: bool, hidden: &dyn Fn(&str) -> bool) -> DownloadQueue {
        let title = |t: &Option<String>| t.clone().filter(|_| titles);
        DownloadQueue {
            state: self.state,
            current: seen_current(self.current.as_ref(), titles, hidden),
            queue: self.queue.iter().filter(|q| !hidden(&q.key)).map(|q| QueuedDownload { title: title(&q.title), ..q.clone() }).collect(),
            finished: self
                .finished
                .iter()
                .filter(|f| !hidden(&f.key))
                .take(MAX_FINISHED)
                .map(|f| FinishedDownload {
                    title: title(&f.title),
                    error: f.error.as_deref().filter(|_| f.status == DownloadOutcome::Error).map(error_line),
                    ..f.clone()
                })
                .collect(),
            paused_by: self.paused_by.clone(),
        }
    }

    /// The queue is paused by `ext_id`'s own `downloads.pause`.
    pub fn paused_by(&self, ext_id: &str) -> bool {
        self.state == QueueState::Paused && self.paused_by.as_deref() == Some(ext_id)
    }

    /// What `downloads.changed` carries of it.
    pub fn change(&self) -> DownloadsChange {
        DownloadsChange { state: self.state, current: self.current.clone(), queue: self.queue.iter().map(|q| q.key.clone()).collect() }
    }
}

fn seen_current(current: Option<&DownloadCurrent>, titles: bool, hidden: &dyn Fn(&str) -> bool) -> Option<DownloadCurrent> {
    current.filter(|c| !hidden(&c.key)).map(|c| DownloadCurrent { title: c.title.clone().filter(|_| titles), ..c.clone() })
}

/// A failure's reason as an extension is told it: its first line, without
/// what looks like a secret, at most [`MAX_ERROR`] characters.
pub fn error_line(error: &str) -> String {
    let first = error.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    heronite_package::id::one_line(&scrub(first)).chars().take(MAX_ERROR).collect()
}

/// `downloads.changed`, as the host emits it: the keys of the whole queue,
/// so each extension is told the ones it may see ([`Self::seen_by`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DownloadsChange {
    pub state: QueueState,
    pub current: Option<DownloadCurrent>,
    /// The queue's game keys, the running one first.
    pub queue: Vec<String>,
}

impl DownloadsChange {
    /// As [`DownloadQueue::seen_by`].
    pub fn seen_by(&self, titles: bool, hidden: &dyn Fn(&str) -> bool) -> DownloadsChange {
        DownloadsChange {
            state: self.state,
            current: seen_current(self.current.as_ref(), titles, hidden),
            queue: self.queue.iter().filter(|k| !hidden(k)).cloned().collect(),
        }
    }

    /// `{ state, current, queued }`.
    pub fn payload(&self) -> Value {
        json!({ "state": self.state, "current": self.current, "queued": self.queue.len() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_is_an_extensions_own_only_while_it_holds_and_is_never_told() {
        let mut q = DownloadQueue { state: QueueState::Paused, paused_by: Some("night".into()), ..Default::default() };
        assert!(q.paused_by("night") && !q.paused_by("other"));
        assert!(q.seen_by(false, &|_| false).paused_by("night"));
        assert_eq!(serde_json::to_value(&q).unwrap().as_object().unwrap().len(), 4, "state, current, queue and finished only");
        q.state = QueueState::Running;
        assert!(!q.paused_by("night"), "resumed since");
    }

    fn queue() -> DownloadQueue {
        let current = DownloadCurrent {
            key: "legendary_Secret".into(),
            kind: DownloadKind::Install,
            title: Some("Secret".into()),
            percent: 42.5,
            downloaded_bytes: 10,
            speed_bytes: 5,
            eta_secs: Some(78),
        };
        let queued = |key: &str, title: &str| QueuedDownload {
            key: key.into(),
            kind: DownloadKind::Update,
            title: Some(title.into()),
            added_at: "2026-12-18T10:00:00Z".into(),
        };
        let finished = |key: &str, status, error: Option<&str>| FinishedDownload {
            key: key.into(),
            kind: DownloadKind::Install,
            title: Some("T".into()),
            status,
            ended_at: "2026-12-18T09:00:00Z".into(),
            error: error.map(str::to_owned),
        };
        DownloadQueue {
            state: QueueState::Running,
            current: Some(current),
            queue: vec![queued("legendary_Secret", "Secret"), queued("gog_1", "Shown")],
            finished: vec![
                finished("gog_2", DownloadOutcome::Error, Some("\n  disk full\nat line 2")),
                finished("gog_3", DownloadOutcome::Done, Some("left over")),
            ],
            paused_by: None,
        }
    }

    #[test]
    fn an_extension_sees_titles_only_when_it_may_read_games_and_no_hidden_game() {
        let q = queue();
        let all = q.seen_by(true, &|_| false);
        assert_eq!(all.current.as_ref().unwrap().title.as_deref(), Some("Secret"));
        assert_eq!(all.queue.len(), 2);
        assert_eq!(all.finished[0].error.as_deref(), Some("disk full"), "the first line, trimmed");
        assert_eq!(all.finished[1].error, None, "only a failure has a reason");

        let plain = serde_json::to_value(q.seen_by(false, &|_| false)).unwrap();
        assert!(plain["current"].get("title").is_none() && plain["queue"][0].get("title").is_none());
        assert!(plain["finished"][0].get("title").is_none());
        assert_eq!(plain["current"]["percent"], 42.5);
        assert_eq!(plain["current"]["downloadedBytes"], 10);
        assert_eq!(plain["queue"][1]["addedAt"], "2026-12-18T10:00:00Z");
        assert_eq!(plain["finished"][0]["status"], "error");

        let hidden = q.seen_by(true, &|k| k == "legendary_Secret");
        assert_eq!(hidden.state, QueueState::Running, "the state still says it runs");
        assert!(hidden.current.is_none());
        assert_eq!(hidden.queue.iter().map(|q| q.key.as_str()).collect::<Vec<_>>(), ["gog_1"]);
    }

    #[test]
    fn the_history_is_cut_to_the_newest_and_a_reason_to_one_short_line() {
        let mut q = queue();
        q.finished = (0..30)
            .map(|i| FinishedDownload {
                key: format!("gog_{i}"),
                kind: DownloadKind::Update,
                title: None,
                status: DownloadOutcome::Aborted,
                ended_at: String::new(),
                error: None,
            })
            .collect();
        let seen = q.seen_by(true, &|_| false);
        assert_eq!(seen.finished.len(), MAX_FINISHED);
        assert_eq!(seen.finished[0].key, "gog_0");
        assert_eq!(error_line(&"x".repeat(500)).chars().count(), MAX_ERROR);
        assert_eq!(error_line("bad\u{7}bell"), "bad\\u{7}bell");
    }

    #[test]
    fn the_event_counts_the_queue_the_extension_may_see() {
        let change = queue().change();
        assert_eq!(change.payload()["queued"], 2);
        let seen = change.seen_by(false, &|k| k == "legendary_Secret");
        assert_eq!(seen.payload(), json!({ "state": "running", "current": null, "queued": 1 }));
        let titled = change.seen_by(true, &|_| false).payload();
        assert_eq!(titled["current"]["title"], "Secret");
        assert_eq!(titled["current"]["etaSecs"], 78);
    }
}
