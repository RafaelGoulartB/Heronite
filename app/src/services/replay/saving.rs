//! The recorder accepts one save at a time. A manual request during an
//! achievement save gets the next turn, ahead of any further achievements.

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui_kit::{Context, Task};
use heronite_i18n::tr;

use super::{ReplayService, Saved};

/// Changing options revokes permission for automatic captures immediately.
/// A manual request already in line can still use this exact buffer.
#[derive(Default)]
pub(super) struct Recording {
    buffer: Arc<()>,
    pub(super) moments: Arc<()>,
}

impl Recording {
    pub(super) fn invalidate_moments(&mut self) {
        self.moments = Arc::new(());
    }
}

#[derive(Default)]
pub(super) enum Saving {
    #[default]
    Idle,
    Manual,
    Moment(Option<Manual>),
}

pub(super) struct Manual {
    app: String,
    pid: u32,
    recording: Weak<()>,
    extra: Duration,
    queued_at: Instant,
    reply: oneshot::Sender<Result<Saved, String>>,
}

impl Manual {
    fn trim_at(&self, now: Instant) -> Duration {
        self.extra.saturating_add(now.saturating_duration_since(self.queued_at))
    }
}

impl Saving {
    pub(super) fn busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    fn enqueue(&mut self, request: Manual) -> bool {
        if matches!(self, Self::Moment(None)) {
            *self = Self::Moment(Some(request));
            true
        } else {
            false
        }
    }
}

fn buffer_gone() -> String {
    tr!("The replay buffer is no longer available.").to_string()
}

fn no_game() -> String {
    tr!("No game to save a replay of").to_string()
}

impl ReplayService {
    pub(super) fn queue_manual(&mut self, app: &str, extra: Duration, cx: &mut Context<Self>) -> Task<Result<Saved, String>> {
        let token = self.running.as_ref().and_then(|r| r.recording.as_ref()).map(|r| &r.buffer);
        let Some(pid) = self.runtime.pid_of(app) else { return Task::ready(Err(no_game())) };
        let Some(recording) = token else { return Task::ready(Err(buffer_gone())) };
        let (reply, result) = oneshot::channel();
        let request = Manual { app: app.to_owned(), pid, recording: Arc::downgrade(recording), extra, queued_at: Instant::now(), reply };
        if !self.saving.enqueue(request) {
            return Task::ready(Err(tr!("Already saving a replay").to_string()));
        }
        cx.spawn(async move |_, _| result.await.unwrap_or_else(|_| Err(no_game())))
    }

    pub(super) fn finish_save(&mut self, cx: &mut Context<Self>) {
        if let Saving::Moment(Some(request)) = std::mem::take(&mut self.saving) {
            self.serve_manual(request, cx);
        }
        if !self.saving.busy() && std::mem::take(&mut self.resync) {
            self.sync(Duration::ZERO, cx);
        }
    }

    fn serve_manual(&mut self, request: Manual, cx: &mut Context<Self>) {
        if self.runtime.pid_of(&request.app) != Some(request.pid) {
            let _ = request.reply.send(Err(no_game()));
            return;
        }
        let trim = request.trim_at(Instant::now());
        if request.recording.strong_count() == 0
            || self.target.as_ref().is_none_or(|opts| trim.as_secs() >= u64::from(super::buffer_seconds(opts)))
        {
            let _ = request.reply.send(Err(buffer_gone()));
            return;
        }
        let task = self.save(&request.app, trim, cx);
        cx.spawn(async move |_, _| {
            let _ = request.reply.send(task.await);
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_manual_request_waits_for_the_moment_and_keeps_its_own_panel_time() {
        let mut recording = Recording::default();
        let automatic = Arc::downgrade(&recording.moments);
        let queued_at = Instant::now();
        let manual = |extra| Manual {
            app: "sky".into(),
            pid: 100,
            recording: Arc::downgrade(&recording.buffer),
            extra: Duration::from_secs(extra),
            queued_at,
            reply: oneshot::channel().0,
        };
        let mut saving = Saving::Moment(None);
        assert!(saving.enqueue(manual(4)));
        assert!(saving.busy());
        assert!(!saving.enqueue(manual(1)));
        let Saving::Moment(Some(next)) = std::mem::take(&mut saving) else { panic!() };
        let saved_at = queued_at + Duration::from_millis(2700);
        assert_eq!(next.trim_at(saved_at), Duration::from_millis(6700));
        assert_eq!(manual(0).trim_at(saved_at), Duration::from_millis(2700));
        assert!(!saving.busy());
        assert!(!Saving::Manual.enqueue(manual(1)));
        recording.invalidate_moments();
        assert_eq!(automatic.strong_count(), 0);
        assert_eq!(next.recording.strong_count(), 1);
        drop(recording);
        assert_eq!(next.recording.strong_count(), 0);
    }
}
