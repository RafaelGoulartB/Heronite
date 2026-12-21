//! Game defaults → MangoHud → Also in Steam games. Steam starts its games with its own launch
//! options: with this on, each one gets MangoHud once (`heronite_steam::mangohud`), and whether
//! it starts hidden, and its look, follow these defaults and Settings → MangoHud.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_launch::fps_limit::KEY_MANGOHUD_HIDDEN;
use heronite_launch::mangohud::steam::KEY;
use heronite_steam::mangohud::Summary;

use super::parts::help;
use super::SettingsPanel;
use crate::theme;

/// The last change of the Steam games from here.
#[derive(Default)]
pub struct SteamHud {
    /// Bumped by each change of the defaults: a moment later, only the last one runs.
    gen: u64,
    /// Putting MangoHud in the Steam games (or taking it out).
    running: Option<bool>,
    /// How the last change ended (`Ok(None)`: no game had to change).
    result: Option<Result<Option<Summary>, String>>,
}

/// What Game defaults ask of Steam games ([`heronite_launch::mangohud::steam::wanted`]).
fn wanted(panel: &SettingsPanel) -> Option<bool> {
    (panel.flag(KEY, false) && panel.flag("showMangohud", false)).then(|| panel.flag(KEY_MANGOHUD_HIDDEN, false))
}

impl SettingsPanel {
    /// Whether Game defaults offer it here (Linux, where MangoHud runs).
    pub(super) fn steam_mangohud_offered(&self) -> bool {
        cfg!(target_os = "linux") && !self.is_game()
    }

    /// `key` changed: the Steam games follow, a moment later.
    pub(super) fn steam_mangohud_changed(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.steam_mangohud_offered() || !matches!(key, KEY | "showMangohud" | KEY_MANGOHUD_HIDDEN) {
            return;
        }
        self.steam_hud.gen += 1;
        let gen = self.steam_hud.gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            let Ok(Some((paths, hidden))) = this.update(cx, |this, cx| {
                if this.steam_hud.gen != gen {
                    return None;
                }
                let hidden = wanted(this);
                this.steam_hud.running = Some(hidden.is_some());
                cx.notify();
                Some((this.paths.clone(), hidden))
            }) else {
                return;
            };
            let res = cx
                .background_spawn(async move {
                    let steam = crate::services::steam_library::steam(&paths);
                    crate::services::steam_library::sync_mangohud(&paths, &steam, hidden)
                })
                .await;
            this.update(cx, |this, cx| {
                let st = &mut this.steam_hud;
                st.running = None;
                // Nothing new: what the last change said still holds.
                if !matches!(res, Ok(None)) || st.result.as_ref().is_some_and(Result::is_err) {
                    st.result = Some(res);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The row under MangoHud's, in Game defaults.
    pub(super) fn steam_mangohud_row(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let detail = tr!("Steam starts its games with its own launch options: Heronite puts MangoHud in them once. Then whether it starts hidden follows these defaults, and its look Settings → MangoHud. Games with a MangoHud of their own keep it.");
        let row = self.toggle_row("mangohud-steam", KEY, false, tr!("Also in Steam games"), Some(detail), disabled, cx);
        let st = &self.steam_hud;
        let mut notes: Vec<Div> = Vec::new();
        if let Some(on) = st.running {
            notes.push(help(if on {
                tr!("Putting MangoHud in the Steam games\u{2026}")
            } else {
                tr!("Taking MangoHud out of the Steam games\u{2026}")
            }));
        } else {
            match &st.result {
                Some(Ok(Some(s))) => notes.extend(outcome(s)),
                Some(Err(e)) => notes.push(line(e, theme::danger_text())),
                _ => {}
            }
        }
        if notes.is_empty() {
            return row;
        }
        div().flex().flex_col().child(row).child(div().flex().flex_col().gap(px(4.)).pb(px(10.)).children(notes)).into_any_element()
    }
}

fn line(text: &str, colour: impl Into<Hsla>) -> Div {
    div().text_size(px(12.)).line_height(px(16.)).text_color(colour).child(text.to_string())
}

fn names(list: &[String]) -> String {
    const SHOWN: usize = 6;
    let mut out = list.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
    if list.len() > SHOWN {
        out.push_str(&tr!(" and {n} more", n = list.len() - SHOWN));
    }
    out
}

/// What the last change did.
fn outcome(s: &Summary) -> Vec<Div> {
    let mut out = Vec::new();
    if s.changed > 0 {
        let text = if s.on {
            trn!(s.changed, "MangoHud was put in {n} Steam game.", "MangoHud was put in {n} Steam games.")
        } else {
            trn!(s.changed, "MangoHud was taken out of {n} Steam game.", "MangoHud was taken out of {n} Steam games.")
        };
        out.push(line(&text, theme::success()));
    }
    if s.already > 0 {
        out.push(help(&trn!(s.already, "{n} game needed no change.", "{n} games needed no change.")));
    }
    if !s.own.is_empty() {
        out.push(help(&trn!(
            s.own.len(),
            "{n} game has a MangoHud of its own and keeps it: {names}.",
            "{n} games have a MangoHud of their own and keep it: {names}.",
            names = names(&s.own)
        )));
    }
    if !s.skipped.is_empty() {
        out.push(line(
            &trn!(
                s.skipped.len(),
                "{n} game was left alone, as Heronite cannot change its launch options safely: {names}. Change them in its settings.",
                "{n} games were left alone, as Heronite cannot change their launch options safely: {names}. Change them in their settings.",
                names = names(&s.skipped)
            ),
            theme::warning(),
        ));
    }
    if !s.unknown.is_empty() {
        out.push(help(&trn!(
            s.unknown.len(),
            "Steam did not answer for {n} game, which stays as it was: {names}.",
            "Steam did not answer for {n} games, which stay as they were: {names}.",
            names = names(&s.unknown)
        )));
    }
    if !s.failed.is_empty() {
        out.push(line(
            &trn!(
                s.failed.len(),
                "Steam did not take the change in {n} game, which stays as it was: {names}.",
                "Steam did not take the change in {n} games, which stay as they were: {names}.",
                names = names(&s.failed)
            ),
            theme::danger_text(),
        ));
    }
    if let Some(e) = &s.error {
        out.push(line(e, theme::danger_text()));
    }
    out
}
