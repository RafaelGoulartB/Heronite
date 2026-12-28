use std::time::Duration;

use chrono::Utc;
use gpui_kit::*;
use heronite_data::journal::{self, Entry, SOURCE_OVERLAY};
use heronite_i18n::tr;

use super::moment::may_write;
use super::toast::Notice;
use super::{OverlayService, HIDE_BEFORE_CAPTURE};
use crate::icons::Icon;
use crate::services::replay::PanelState;

impl OverlayService {
    /// The replay of the game running, for the panel's rows (`None` when it is off for it).
    pub fn replay_panel(cx: &App) -> Option<PanelState> {
        if !heronite_platform::supported(heronite_platform::Feature::Replay) {
            return None;
        }
        crate::services::replay::get(cx)?.read(cx).panel_state()
    }

    /// Turns the replay off until the game ends, or back on.
    pub fn set_replay_on(on: bool, cx: &mut App) {
        if let Some(service) = crate::services::replay::get(cx) {
            service.update(cx, |s, cx| s.set_session_on(on, cx));
        }
    }

    /// Saves the replay of the running game and marks it in its journal.
    pub fn save_replay(&mut self, cx: &mut Context<Self>) {
        if !Self::replay_panel(cx).is_some_and(|r| r.on) {
            return;
        }
        let Some(game) = self.current() else { return };
        let Some(replay) = crate::services::replay::get(cx) else { return };
        // The panel's time is cut off the end, and the moment is when it opened.
        let open_for = self.panel_opened.map(|t| t.elapsed() + HIDE_BEFORE_CAPTURE);
        let at = Utc::now() - chrono::Duration::from_std(open_for.unwrap_or_default()).unwrap_or_default();
        self.close_panel(cx);
        let extra = open_for.unwrap_or(Duration::ZERO);
        let saving = replay.update(cx, |r, cx| r.save(&game.game.app_name, extra, cx));
        let key = game.info.as_ref().map(|i| journal::collection_key(&i.runner, &game.game.app_name));
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            let (path, seconds, trim_end) = match saved {
                Ok(s) => (s.path, s.seconds, s.trim_end),
                Err(why) => {
                    let notice = Notice::text(Icon::Videocam, tr!("Replay not saved"), true).sub(why);
                    this.update(cx, |this, cx| this.notify(notice, cx)).ok();
                    return;
                }
            };
            if !trim_end.is_zero() && heronite_overlay::replay::trim::available() {
                heronite_overlay::replay::trim::cut_end_later(path.clone(), trim_end.as_secs_f64());
            }
            let marked = match key.clone() {
                Some(key) if may_write(&paths) => {
                    let entry = Entry::new(Some(at), "", None, SOURCE_OVERLAY).with_clip(path.to_string_lossy().into_owned());
                    cx.background_spawn(async move { journal::add(&paths, &key, &entry) }).await.is_ok()
                }
                _ => false,
            };
            this.update(cx, |this, cx| {
                if marked {
                    if let Some(key) = key {
                        this.journal_changed(key, cx);
                    }
                }
                let sub = if marked {
                    tr!("The last {n} s. Write about it in Notes.", n = seconds)
                } else {
                    tr!("The last {n} s, in its replays folder.", n = seconds)
                };
                this.notify(Notice::text(Icon::Videocam, tr!("Replay saved"), false).sub(sub), cx);
            })
            .ok();
        })
        .detach();
    }
}
