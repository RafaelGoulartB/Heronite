//! The launcher's keyboard shortcut, registered while the app runs (in the
//! tray too) the way the overlay's and the replay's are: `RegisterHotKey` on
//! Windows, a temporary bind on Hyprland, the GlobalShortcuts portal
//! elsewhere. None unless set in Settings → Quick launcher. With "Disable the
//! shortcut while a game is running" on, it is let go while a game Heronite
//! started runs (the game gets those keys) and taken again when the last ends.

use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use futures::channel::oneshot;
use futures::future::Shared;
use futures::{FutureExt, StreamExt};
use gpui_kit::*;
use heronite_data::quick_launch_prefs::QuickLaunchPrefs;
use heronite_data::{AppPaths, DataPaths};
use heronite_media::capture::{GlobalHotkey, HotkeySpec};

use crate::overlay::HotkeyState;

pub struct QuickLaunchService {
    app_paths: AppPaths,
    prefs: QuickLaunchPrefs,
    /// The shortcut wanted, and its registration once started (`None` while
    /// it waits for `removed`).
    hotkey: Option<(String, Option<Registration>)>,
    hotkey_state: HotkeyState,
    /// Bumped per registration, so a late answer of an old one is ignored.
    hotkey_epoch: u64,
    /// Ends once every shortcut let go so far is removed. A registration
    /// waits for it: the same keys taken again too early would fail on
    /// Windows, or lose their bind to a late unbind on Hyprland.
    removed: Option<Shared<oneshot::Receiver<()>>>,
    /// The app is quitting: nothing is registered any more.
    stopped: bool,
}

struct Registration {
    hotkey: GlobalHotkey,
    /// Ends once `on_ready` ran or was dropped. On Hyprland a bind dropped
    /// while it was being made is removed only then.
    settled: oneshot::Receiver<()>,
}

struct ServiceGlobal(Entity<QuickLaunchService>);
impl Global for ServiceGlobal {}

/// Creates the service (once) and registers the shortcut set in Settings.
pub fn init(cx: &mut App, data_paths: &DataPaths) {
    if cx.has_global::<ServiceGlobal>() {
        return;
    }
    let app_paths = AppPaths::for_data(data_paths);
    let prefs = QuickLaunchPrefs::load(&app_paths);
    let entity = cx.new(|_| QuickLaunchService {
        app_paths,
        prefs,
        hotkey: None,
        hotkey_state: HotkeyState::Idle,
        hotkey_epoch: 0,
        removed: None,
        stopped: false,
    });
    cx.set_global(ServiceGlobal(entity.clone()));
    entity.update(cx, |s, cx| s.sync_hotkey(cx));
}

pub fn get(cx: &App) -> Option<Entity<QuickLaunchService>> {
    cx.try_global::<ServiceGlobal>().map(|g| g.0.clone())
}

/// The app is quitting: the shortcut, for the caller to drop off the UI
/// thread (a Hyprland bind would otherwise outlive the app).
pub fn take_hotkey(cx: &mut App) -> Option<GlobalHotkey> {
    let service = get(cx)?;
    service.update(cx, |s, _| {
        s.stopped = true;
        s.hotkey_epoch += 1;
        s.hotkey_state = HotkeyState::Idle;
        s.hotkey.take().and_then(|(_, r)| r).map(|r| r.hotkey)
    })
}

impl QuickLaunchService {
    /// The shortcut (Electron-style), empty for none.
    pub fn accelerator(&self) -> &str {
        &self.prefs.keyboard_accelerator
    }

    pub fn hotkey_state(&self) -> &HotkeyState {
        &self.hotkey_state
    }

    pub fn pause_while_playing(&self) -> bool {
        self.prefs.pause_while_playing
    }

    /// The shortcut is set but let go for a running game.
    pub fn paused(&self, cx: &App) -> bool {
        !self.prefs.keyboard_accelerator.trim().is_empty() && wanted_accelerator(&self.prefs, game_running(cx)).is_none()
    }

    /// Settings turned "Disable the shortcut while a game is running" on or
    /// off: saved, and applied now.
    pub fn set_pause_while_playing(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.pause_while_playing = on;
        if let Err(e) = self.prefs.save(&self.app_paths) {
            log::warn!("quick launcher: saving its options: {e:#}");
        }
        self.sync_hotkey(cx);
        cx.notify();
    }

    /// A game started or ended: the shortcut is let go or taken again. Only
    /// when that changes, so a shortcut that failed is not tried again on
    /// every game.
    pub fn running_changed(&mut self, cx: &mut Context<Self>) {
        let wanted = wanted_accelerator(&self.prefs, game_running(cx));
        if wanted.as_deref() != self.hotkey.as_ref().map(|(a, _)| a.as_str()) {
            self.sync_hotkey(cx);
        }
    }

    /// Settings changed the shortcut (empty removes it): saved and registered.
    pub fn set_accelerator(&mut self, accelerator: String, cx: &mut Context<Self>) {
        self.prefs.keyboard_accelerator = accelerator.trim().to_string();
        if let Err(e) = self.prefs.save(&self.app_paths) {
            log::warn!("quick launcher: saving its options: {e:#}");
        }
        self.sync_hotkey(cx);
        cx.notify();
    }

    fn sync_hotkey(&mut self, cx: &mut Context<Self>) {
        if self.stopped {
            return;
        }
        let wanted = wanted_accelerator(&self.prefs, game_running(cx));
        // The same keys again after a failure: tried once more.
        let failed = matches!(self.hotkey_state, HotkeyState::Failed(_));
        if wanted.as_deref() == self.hotkey.as_ref().map(|(a, _)| a.as_str()) && !failed {
            return;
        }
        self.hotkey_epoch += 1;
        if let Some((_, Some(old))) = self.hotkey.take() {
            self.remove(old, cx);
        }
        let Some(accelerator) = wanted else {
            self.hotkey_state = HotkeyState::Idle;
            cx.notify();
            return;
        };
        self.hotkey = Some((accelerator.clone(), None));
        self.hotkey_state = HotkeyState::Registering;
        cx.notify();
        let epoch = self.hotkey_epoch;
        let removed = self.removed.clone();
        cx.spawn(async move |this, cx| {
            if let Some(removed) = removed {
                let _ = removed.await;
            }
            let (press_tx, mut presses) = unbounded();
            let (ready_tx, mut ready) = unbounded();
            let started = this
                .update(cx, |s, _| {
                    // Changed or quit meanwhile: another registration (or none) replaces this one.
                    if s.hotkey_epoch != epoch {
                        return false;
                    }
                    log::info!("quick launcher: registering the keyboard shortcut {accelerator}");
                    let spec = HotkeySpec {
                        id: "quick-launch",
                        description: "Heronite: quick launcher",
                        // SIGUSR1 is the overlay's, SIGUSR2 the screenshot's, SIGRTMIN+1 the replay's.
                        #[cfg(target_os = "linux")]
                        signal: libc::SIGRTMIN() + 2,
                        accelerator: accelerator.clone(),
                        consume: true,
                        portal_app_id: Some("app.heronite.Heronite".into()),
                    };
                    let (settled_tx, settled) = oneshot::channel::<()>();
                    let hotkey = GlobalHotkey::start(
                        spec,
                        Arc::new(move || {
                            let _ = press_tx.unbounded_send(());
                        }),
                        Box::new(move |result| {
                            let _ = ready_tx.unbounded_send(result);
                            drop(settled_tx);
                        }),
                    );
                    s.hotkey = Some((accelerator, Some(Registration { hotkey, settled })));
                    true
                })
                .unwrap_or(false);
            if !started {
                return;
            }
            if let Some(result) = ready.next().await {
                let current = this
                    .update(cx, |s, cx| {
                        if s.hotkey_epoch != epoch {
                            return false;
                        }
                        s.hotkey_state = match result {
                            Ok(backend) => HotkeyState::Ready(backend),
                            Err(e) => {
                                log::warn!("quick launcher: keyboard shortcut: {e}");
                                HotkeyState::Failed(e)
                            }
                        };
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
            while presses.next().await.is_some() {
                if !this.read_with(cx, |s, _| s.hotkey_epoch == epoch).unwrap_or(false) {
                    break;
                }
                cx.update(super::toggle);
            }
        })
        .detach();
    }

    /// Removes `old` off the UI thread (it waits for hyprctl / the portal),
    /// after the removals before it.
    fn remove(&mut self, old: Registration, cx: &mut Context<Self>) {
        let before = self.removed.take();
        let (done_tx, done) = oneshot::channel::<()>();
        cx.background_spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            drop(old.hotkey);
            let _ = old.settled.await;
            drop(done_tx);
        })
        .detach();
        self.removed = Some(done.shared());
    }
}

fn game_running(cx: &App) -> bool {
    !crate::system::running_games(cx).is_empty()
}

/// The shortcut to register: none when unset, or while a game runs with
/// `pause_while_playing` on.
fn wanted_accelerator(prefs: &QuickLaunchPrefs, game_running: bool) -> Option<String> {
    let accelerator = prefs.keyboard_accelerator.trim();
    (!accelerator.is_empty() && !(prefs.pause_while_playing && game_running)).then(|| accelerator.to_string())
}

#[cfg(test)]
mod tests {
    use super::{wanted_accelerator, QuickLaunchPrefs};

    #[test]
    fn a_running_game_lets_the_shortcut_go_only_when_asked() {
        let mut prefs = QuickLaunchPrefs { keyboard_accelerator: " Super+Space ".into(), pause_while_playing: false };
        assert_eq!(wanted_accelerator(&prefs, false).as_deref(), Some("Super+Space"));
        assert_eq!(wanted_accelerator(&prefs, true).as_deref(), Some("Super+Space"));
        prefs.pause_while_playing = true;
        assert_eq!(wanted_accelerator(&prefs, false).as_deref(), Some("Super+Space"));
        assert_eq!(wanted_accelerator(&prefs, true), None);
        prefs.keyboard_accelerator.clear();
        assert_eq!(wanted_accelerator(&prefs, false), None);
    }
}
