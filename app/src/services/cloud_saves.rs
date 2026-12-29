//! Manual operations and launch preparation share the same worker-side checks and UI bridge.
//! A missing/closed window drops the reply. Only the worker waits, never the GPUI thread.

use std::sync::{mpsc, Arc};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui_kit::{App, Global};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::cloud::{self, Choice, Mode, Outcome, Question, Request};
use heronite_launch::plan::CloudSaves;
use heronite_launch::prepare::CloudSync;
use heronite_launch::settings::{load_game_settings, GlobalSettings};
use heronite_launch::SystemProbe;

pub struct Prompt {
    pub app: String,
    pub title: Option<String>,
    pub question: Question,
    pub reply: mpsc::Sender<Choice>,
    pub id: Arc<()>,
}

enum Message {
    Ask(Prompt),
    Dismiss(Arc<()>),
}

#[derive(Clone)]
pub struct Service {
    paths: DataPaths,
    tx: UnboundedSender<Message>,
}

impl Global for Service {}

pub fn get(paths: &DataPaths, cx: &mut App) -> Service {
    if let Some(service) = cx.try_global::<Service>() {
        return service.clone();
    }
    let (tx, mut rx) = unbounded();
    cx.spawn(async move |cx| {
        while let Some(message) = rx.next().await {
            if let Message::Ask(prompt) = &message {
                if prompt.question.mode == Mode::AfterPlay && cx.update(|cx| crate::system::restore_for_save_choice(cx, &prompt.app)) {
                    // Let the newly created window map. An actual headless launch never
                    // reaches this path and will immediately drop the unanswered prompt.
                    for _ in 0..20 {
                        if cx.update(|cx| crate::system::update_main(cx, |_, w, _| w.is_visible())) != Some(false) {
                            break;
                        }
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                    }
                }
            }
            cx.update(|cx| {
                crate::system::update_main(cx, |view, window, cx| match message {
                    Message::Ask(prompt) => view.open_cloud_prompt(prompt, window, cx),
                    Message::Dismiss(id) => view.dismiss_cloud_prompt(&id, cx),
                });
            });
        }
    })
    .detach();
    let service = Service { paths: paths.clone(), tx };
    cx.set_global(service.clone());
    service
}

impl Service {
    fn ask(&self, app: &str, title: Option<&str>, question: Question, cancel: &dyn Fn() -> bool) -> Choice {
        let (reply, rx) = mpsc::channel();
        let id = Arc::new(());
        let prompt = Prompt { app: app.to_owned(), title: title.map(str::to_owned), question, reply, id: id.clone() };
        if self.tx.unbounded_send(Message::Ask(prompt)).is_err() {
            return Choice::Later;
        }
        while !cancel() {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(choice) => return choice,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Choice::Later,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        let _ = self.tx.unbounded_send(Message::Dismiss(id));
        Choice::Later
    }

    pub fn run(&self, app: &str, title: Option<&str>, saves: &CloudSaves, mode: Mode, cancel: &dyn Fn() -> bool) -> Result<Outcome> {
        let paths = &self.paths;
        let auto = matches!(mode, Mode::BeforePlay | Mode::AfterPlay);
        // A game started offline or explicitly played without sync never uploads on exit.
        if mode == Mode::AfterPlay && !saves.session.verified() {
            return Ok(Outcome::Skipped);
        }
        let _lock = if auto { None } else { Some(cloud::game_lock(paths, &saves.runner, app)?) };
        let settings = || {
            let s = load_game_settings(paths, app, &GlobalSettings::load(paths), &SystemProbe);
            (s.auto_sync_saves, s.offline_mode, s.saves_path, s.wine_prefix, s.wine_version.kind)
        };
        let initial = settings();
        let (enabled, offline, configured, ..) = &initial;
        if auto && (!enabled || *offline || (saves.runner == "legendary" && *configured != saves.path)) {
            return Ok(Outcome::Skipped);
        }
        if saves.runner == "legendary" && !saves.path.is_empty() && saves.path != *configured {
            bail!(tr!("Save settings changed. Please sync again."));
        }
        let check = || {
            ensure!(!cancel(), tr!("Cancelled"));
            ensure!(settings() == initial, tr!("Save settings changed. Please sync again."));
            Ok(())
        };
        check()?;
        let request = Request {
            mode,
            session: auto.then_some(&saves.session),
            ask: &|question| self.ask(app, title, question, cancel),
            check: &check,
        };
        match saves.runner.as_str() {
            "gog" => heronite_gog::saves::sync(paths, app, &request),
            "legendary" => {
                let path = if !saves.path.is_empty() { &saves.path } else { configured };
                let detected;
                let path = if path.is_empty() {
                    detected = heronite_epic::saves::detect_path(paths, app)?
                        .context(tr!("The save folder could not be detected; set it in the game settings"))?;
                    &detected
                } else {
                    path
                };
                heronite_epic::saves::sync(paths, app, path, &request)
            }
            _ => bail!(tr!("This game has no cloud saves.")),
        }
    }
}

impl CloudSync for Service {
    fn local_scope(&self, runner: &str, app: &str) -> Option<cloud::LocalScope> {
        let paths = &self.paths;
        let (account, folders): (_, cloud::Folders) = match runner {
            "gog" => {
                let list = heronite_gog::saves::stored_locations(paths, app)?;
                let account = heronite_gog::user::account(paths).map(|user| user.user_id);
                (account, list.into_iter().map(|l| (l.name, l.location.into())).collect())
            }
            "legendary" => {
                let account = heronite_epic::user::read_user_info(paths).map(|user| user.account_id);
                let path = heronite_epic::saves::launch_path(paths, app, account.as_deref())?;
                (account, [("saves".to_owned(), path.into())].into())
            }
            _ => return None,
        };
        cloud::LocalScope::resolve(paths, account.as_deref(), &folders).ok()
    }

    fn sync(&self, app: &str, saves: &CloudSaves, mode: Mode, cancel: &dyn Fn() -> bool) -> Result<Outcome> {
        self.run(app, None, saves, mode, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn no_window_or_dismissal_never_defaults_to_a_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, mut rx) = unbounded();
        let service = Service { paths: DataPaths::at(dir.path().join("data")), tx };
        let ask = || {
            service.ask("game", None, Question { mode: Mode::BeforePlay, reason: cloud::Reason::NoBaseline, versions: vec![] }, &|| false)
        };
        std::thread::scope(|scope| {
            let worker = scope.spawn(ask);
            let Some(Message::Ask(prompt)) = futures::executor::block_on(rx.next()) else { panic!("no prompt") };
            drop(prompt);
            assert_eq!(worker.join().unwrap(), Choice::Later);
        });
        drop(rx);
        assert_eq!(ask(), Choice::Later);
    }

    #[test]
    fn cancellation_releases_the_worker_and_only_dismisses_its_own_question() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, mut rx) = unbounded();
        let service = Service { paths: DataPaths::at(dir.path().join("data")), tx };
        let cancelled = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                service.ask(
                    "game",
                    None,
                    Question { mode: Mode::ForceUpload, reason: cloud::Reason::NoBaseline, versions: vec![] },
                    &|| cancelled.load(Ordering::SeqCst),
                )
            });
            let Some(Message::Ask(prompt)) = futures::executor::block_on(rx.next()) else { panic!("no prompt") };
            cancelled.store(true, Ordering::SeqCst);
            assert_eq!(worker.join().unwrap(), Choice::Later);
            let Message::Dismiss(id) = rx.try_recv().unwrap() else { panic!("expected dismissal") };
            assert!(Arc::ptr_eq(&id, &prompt.id));
            assert!(prompt.reply.send(Choice::UsePc).is_err());
        });
    }
}
