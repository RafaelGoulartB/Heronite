//! One capture per batch of recent, timestamped unlocks. The live check owns
//! the permission to capture, even when an in-flight read outlives the game.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use chrono::{DateTime, Utc};
use futures::channel::oneshot;
use futures::future::{FutureExt, Shared};
use gpui_kit::{App, AppContext, Context, Task};
use heronite_achievements::prefs::{MomentMode, Prefs};
use heronite_achievements::{Achievement, AchievementSet, Source};
use heronite_data::journal::{self, AchievementLink, Entry, SOURCE_ACHIEVEMENT};
use heronite_media::capture::{self, CaptureEvent};

use super::{tell_extensions, Achievements, Unlock, MOMENT_MAX_AGE as MAX_AGE};
use crate::services::replay::moments::Watch;
use crate::services::session::{self, MomentGame, SessionEvent};

type Ready = Shared<oneshot::Receiver<DateTime<Utc>>>;

#[derive(Clone)]
enum Saved {
    Screenshot { runner: String, app_name: String, path: PathBuf },
    Replay(PathBuf),
}

impl Saved {
    fn into_entry(self, links: Vec<AchievementLink>) -> (Entry, Option<CaptureEvent>) {
        let mut entry = Entry::new(Some(links[0].unlocked_at), "", None, SOURCE_ACHIEVEMENT);
        entry.achievements = links;
        let event = match self {
            Self::Screenshot { runner, app_name, path } => {
                entry.shot = Some(path.to_string_lossy().into_owned());
                Some(CaptureEvent::Saved { runner, app_name, path })
            }
            Self::Replay(path) => {
                entry.clip = Some(path.to_string_lossy().into_owned());
                None
            }
        };
        (entry, event)
    }
}

#[derive(Clone)]
struct Capture {
    /// Release notices as soon as the frame is taken or the attempt fails.
    ready: Ready,
    saved: Shared<Task<Option<Saved>>>,
}

struct Batch {
    capture: Capture,
    links: Vec<AchievementLink>,
    /// Only the read that started the capture announces a new file.
    new_file: bool,
}

/// A later read can contain both simultaneous unlocks from an earlier
/// frame and a newer unlock. Only the former may reuse that frame.
fn group(links: Vec<AchievementLink>, recent: &HashMap<i64, Capture>) -> (Vec<Batch>, Vec<AchievementLink>) {
    let mut batches: Vec<Batch> = Vec::new();
    let mut new = Vec::new();
    for link in links {
        let old = recent.get(&link.unlocked_at.timestamp()).filter(|c| !matches!(c.ready.peek(), Some(Ok(at)) if link.unlocked_at > *at));
        let Some(capture) = old else {
            new.push(link);
            continue;
        };
        if let Some(batch) = batches.iter_mut().find(|b| b.capture.saved.ptr_eq(&capture.saved)) {
            batch.links.push(link);
        } else {
            batches.push(Batch { capture: capture.clone(), links: vec![link], new_file: false });
        }
    }
    (batches, new)
}

fn latest_unlock(links: &[AchievementLink]) -> Option<DateTime<Utc>> {
    links.iter().map(|a| a.unlocked_at).max()
}

impl Batch {
    /// A slow window query can age out just part of a batch. Check at
    /// capture time, before disk I/O or video muxing.
    async fn ready(&mut self) {
        if let Ok(at) = self.capture.ready.clone().await {
            self.links.retain(|link| fresh(link.unlocked_at, at));
        } else {
            self.links.clear();
        }
    }
}

pub(super) struct Session {
    since: DateTime<Utc>,
    permission: Arc<()>,
    seen: HashSet<(Source, String)>,
    recent: HashMap<i64, Capture>,
    replay: Option<Watch>,
}

impl Session {
    pub(super) fn new(since: DateTime<Utc>, key: &str, app: &str, prefs: &Prefs, cx: &mut App) -> Self {
        let replay = if prefs.moments == MomentMode::Replay && prefs.moments.available() {
            Watch::start(key.to_owned(), app.to_owned(), cx)
        } else {
            None
        };
        Self { since, permission: Arc::new(()), seen: HashSet::new(), recent: HashMap::new(), replay }
    }

    pub(super) fn permission(&self) -> Weak<()> {
        Arc::downgrade(&self.permission)
    }

    fn capture(&mut self, key: &str, app: &str, prefs: &Prefs, unlocks: &[Unlock], cx: &mut Context<Achievements>) -> Vec<Batch> {
        let now = Utc::now();
        let links = select(unlocks, self.since, now, prefs, &mut self.seen);
        self.recent.retain(|second, _| *second >= (now - MAX_AGE).timestamp());
        let (mut batches, links) = group(links, &self.recent);
        if let Some(latest) = latest_unlock(&links) {
            if let Some(capture) = self.start(key, app, prefs.moments, latest, cx) {
                for link in &links {
                    self.recent.insert(link.unlocked_at.timestamp(), capture.clone());
                }
                batches.push(Batch { capture, links, new_file: true });
            }
        }
        batches
    }

    fn start(&self, key: &str, app: &str, mode: MomentMode, latest: DateTime<Utc>, cx: &mut Context<Achievements>) -> Option<Capture> {
        let Some(game) = MomentGame::current(cx, key, app) else {
            log::debug!("achievements: no active capture session for {key}");
            return None;
        };
        let permission = self.permission();
        let authorized = move |now| permission.strong_count() > 0 && fresh(latest, now);
        let (done, ready) = oneshot::channel();
        let saved = match mode {
            MomentMode::Off => return None,
            MomentMode::Screenshot => cx.background_spawn(async move {
                let png = screenshot(&game, || authorized(Utc::now()));
                let at = Utc::now();
                let _ = done.send(at);
                if !authorized(at) {
                    return None;
                }
                match capture::save_moment(&game.game, &game.root, &png?) {
                    Ok(path) => Some(Saved::Screenshot { runner: game.game.runner, app_name: game.game.app_name, path }),
                    Err(e) => {
                        log::warn!("achievements: saving a screenshot: {e}");
                        None
                    }
                }
            }),
            MomentMode::Replay => {
                let save = self.replay.as_ref()?.save(
                    key,
                    game,
                    move || {
                        let at = Utc::now();
                        let _ = done.send(at);
                        authorized(at)
                    },
                    cx,
                )?;
                cx.spawn(async move |_, _| save.await.ok().map(|s| Saved::Replay(s.path)))
            }
        };
        Some(Capture { ready: ready.shared(), saved: saved.shared() })
    }
}

fn fresh(at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    (now - MAX_AGE..=now).contains(&at)
}

fn select(
    unlocks: &[Unlock],
    since: DateTime<Utc>,
    now: DateTime<Utc>,
    prefs: &Prefs,
    seen: &mut HashSet<(Source, String)>,
) -> Vec<AchievementLink> {
    if prefs.moments == MomentMode::Off || !prefs.moments.available() {
        return Vec::new();
    }
    // An in-session refresh can also cover sources of a previous session.
    let allowed = heronite_achievements::live::sources(prefs);
    unlocks
        .iter()
        .filter_map(|u| {
            let a = &u.achievement;
            if !allowed.contains(&u.source) || !a.unlocked || a.id.is_empty() || !seen.insert((u.source, a.id.clone())) {
                return None;
            }
            let at = a.unlocked_at?;
            if at < since
                || !fresh(at, now)
                || (prefs.rare_moments_only && !a.rarity.is_some_and(|r| (0.0..AchievementSet::RARE_BELOW).contains(&r)))
            {
                return None;
            }
            let name = if a.name.trim().is_empty() { a.id.clone() } else { a.name.clone() };
            let source = serde_json::to_value(u.source).ok()?.as_str()?.to_owned();
            Some(AchievementLink { id: a.id.clone(), source, name, unlocked_at: at })
        })
        .collect()
}

fn screenshot(game: &MomentGame, authorized: impl Fn() -> bool) -> Option<Vec<u8>> {
    let Some(window) = game.foreground() else {
        log::debug!("achievements: no verified foreground game window");
        return None;
    };
    // A window-specific capture cannot switch targets. When the desktop
    // only offers an output, also guard the interval while reading pixels.
    #[cfg(target_os = "linux")]
    let guard = if window.toplevel.is_none() {
        let guard = heronite_overlay::game_window::capture::Continuity::start()?;
        if game.foreground()? != window {
            return None;
        }
        Some(guard)
    } else {
        None
    };
    if !authorized() {
        return None;
    }
    #[cfg(target_os = "linux")]
    let frame = capture::game_png(window.toplevel.as_deref(), window.fullscreen_output.as_deref());
    #[cfg(windows)]
    let frame = capture::game_png(window.window);
    #[cfg(not(any(windows, target_os = "linux")))]
    let frame: Result<Vec<u8>, String> = Err("unsupported desktop".into());
    let frame = frame.inspect_err(|e| log::warn!("achievements: capturing the game: {e}")).ok()?;
    if game.foreground().as_ref() != Some(&window) || !authorized() {
        log::debug!("achievements: the game or session changed while reading the frame");
        return None;
    }
    #[cfg(target_os = "linux")]
    if guard.is_some_and(|g| !g.unchanged(&window)) {
        log::debug!("achievements: the fullscreen game was interrupted during capture");
        return None;
    }
    Some(frame)
}

impl Achievements {
    pub(super) fn deliver(
        &mut self,
        key: &str,
        title: String,
        unlocks: Vec<(Source, Achievement)>,
        over_game: Vec<Unlock>,
        permission: Option<Weak<()>>,
        cx: &mut Context<Self>,
    ) {
        if unlocks.is_empty() {
            return;
        }
        let live = self.lives.iter_mut().find(|(_, l)| l.key == key);
        let running = live.is_some();
        let mut batches = live
            .filter(|(_, l)| permission.as_ref().is_some_and(|token| token.ptr_eq(&l.moments.permission())))
            .filter(|_| super::enabled())
            .map(|(app, l)| l.moments.capture(key, app, &self.prefs, &over_game, cx))
            .unwrap_or_default();
        if batches.is_empty() {
            self.announce(&title, &unlocks, &over_game, running, cx);
            tell_extensions(key, &unlocks, None, cx);
            return;
        }
        let key = key.to_string();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            // A closed channel means the target or recorder was unavailable.
            // Notices never wait for video muxing or a journal write.
            for batch in &mut batches {
                batch.ready().await;
            }
            this.update(cx, |this, cx| {
                let running = permission.is_some_and(|token| token.strong_count() > 0);
                this.announce(&title, &unlocks, &over_game, running, cx);
                tell_extensions(&key, &unlocks, None, cx);
            })
            .ok();
            for Batch { capture, links, new_file } in batches {
                let Some(saved) = capture.saved.await else { continue };
                if links.is_empty() {
                    continue;
                }
                let (entry, event) = saved.into_entry(links);
                let paths = paths.clone();
                let k = key.clone();
                let marked = cx.background_spawn(async move { journal::add_moment(&paths, &k, &entry) }).await;
                if let Err(e) = &marked {
                    log::warn!("achievements: saving the moment of {key}: {e:#}");
                }
                cx.update(|cx| {
                    if let Some(service) = session::get(cx) {
                        service.update(cx, |_, cx| {
                            if let Some(event) = event.filter(|_| new_file) {
                                cx.emit(SessionEvent::Capture(event));
                            }
                            if marked.is_ok() {
                                cx.emit(SessionEvent::JournalChanged(key.clone()));
                            }
                        });
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
