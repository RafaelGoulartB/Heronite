//! MangoHud in every Steam game at once. Steam starts its games with the launch options it keeps,
//! which Game defaults do not reach: this card writes MangoHud into them, or takes it out.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_i18n::{tr, trn};
use heronite_steam::mangohud::{Game, Summary, Want};

use super::SettingsPage;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, card, row, ButtonKind};
use crate::ui::icon;

/// The card's state.
#[derive(Default)]
pub(super) struct SteamGames {
    /// Asking before changing them: on (or off).
    confirm: Option<bool>,
    /// Changing them: on (or off).
    running: Option<bool>,
    /// How the last change ended: on (or off) and what it did.
    result: Option<Result<(bool, Summary), String>>,
    /// The last change found Steam running without the access a restart turns on.
    read_only: bool,
    restarting: bool,
    /// Steam was restarted from here.
    restarted: bool,
    /// Game defaults start the HUD hidden, as of the last ask.
    hidden: bool,
}

/// What Steam has here, looked up with the rest of the section (blocking).
pub(super) struct SteamSide {
    pub games: Vec<Game>,
    /// MangoHud is there for the games Steam starts (`None`: Heronite cannot tell).
    pub mangohud: Option<bool>,
    /// Steam is the Flatpak.
    pub flatpak: bool,
}

pub(super) fn find(paths: &DataPaths) -> SteamSide {
    let steam = crate::services::steam_library::steam(paths);
    let games = heronite_steam::mangohud::library_games(paths, &steam.locator);
    // `HERONITE_DEBUG_NO_MANGOHUD=1`: as if MangoHud were not installed.
    let mangohud = if crate::env::flag("HERONITE_DEBUG_NO_MANGOHUD") {
        Some(false)
    } else if games.is_empty() {
        None
    } else {
        steam.has_mangohud(&heronite_launch::SystemProbe)
    };
    SteamSide { games, mangohud, flatpak: steam.is_flatpak() }
}

/// Asks before changing every Steam game.
fn ask(d: &mut SettingsPage, on: bool, cx: &mut Context<SettingsPage>) {
    let st = &mut d.mangohud.steam;
    if st.running.is_some() || st.restarting {
        return;
    }
    st.confirm = Some(on);
    st.result = None;
    // Game defaults may have changed since the section showed.
    let global = heronite_launch::settings::GlobalSettings::load(&d.ctx.data_paths);
    st.hidden = global.flag(heronite_launch::fps_limit::KEY_MANGOHUD_HIDDEN);
    cx.notify();
}

/// Changes the launch options of every Steam game (off the UI thread).
fn start(d: &mut SettingsPage, on: bool, cx: &mut Context<SettingsPage>) {
    let Some(found) = d.mangohud.found.as_ref() else { return };
    let st = &d.mangohud.steam;
    // Steam could not start the games while MangoHud is missing.
    if st.running.is_some() || st.restarting || (on && found.steam.mangohud == Some(false)) {
        return;
    }
    let games = found.steam.games.clone();
    let want = Want { on, hidden: st.hidden };
    let paths = d.ctx.data_paths.clone();
    d.mangohud.steam = SteamGames { running: Some(on), hidden: want.hidden, ..Default::default() };
    cx.notify();
    cx.spawn(async move |this, cx| {
        let res =
            cx.background_spawn(async move { crate::services::steam_library::steam(&paths).set_mangohud(&paths, &games, want) }).await;
        this.update(cx, |d, cx| {
            let st = &mut d.mangohud.steam;
            st.running = None;
            st.read_only = matches!(&res, Err(e) if e == heronite_steam::read_only_message());
            match res {
                Ok((access, summary)) => {
                    log::info!("MangoHud {} in Steam games ({access:?}): {summary:?}", if on { "on" } else { "off" });
                    st.result = Some(Ok((on, summary)));
                }
                Err(e) => {
                    log::warn!("MangoHud in Steam games: {e}");
                    st.result = Some(Err(e));
                }
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Closes and starts Steam, so it opens the access Heronite needs.
fn restart(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    let paths = d.ctx.data_paths.clone();
    d.mangohud.steam.restarting = true;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let bin = crate::services::steam_library::steam_bin();
        let res = cx.background_spawn(async move { crate::services::steam_library::steam(&paths).restart(&bin) }).await;
        this.update(cx, |d, cx| {
            let st = &mut d.mangohud.steam;
            st.restarting = false;
            match res {
                Ok(()) => {
                    st.restarted = true;
                    st.read_only = false;
                    st.result = None;
                }
                Err(e) => st.result = Some(Err(e)),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// `HERONITE_DEBUG_MANGOHUD`'s `steam:on|off` (asks) and `steam-run:on|off` (changes them).
pub(super) fn debug(d: &mut SettingsPage, what: &str, arg: &str, cx: &mut Context<SettingsPage>) {
    let on = arg != "off";
    match what {
        "steam" => ask(d, on, cx),
        "steam-run" => start(d, on, cx),
        _ => {}
    }
}

fn line(text: impl Into<SharedString>, colour: impl Into<Hsla>) -> Div {
    div().text_size(px(12.5)).line_height(px(17.)).text_color(colour).child(text.into())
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
fn outcome(on: bool, s: &Summary) -> Vec<Div> {
    let mut out = Vec::new();
    let changed = if on {
        trn!(s.changed, "MangoHud was turned on in {n} Steam game.", "MangoHud was turned on in {n} Steam games.")
    } else {
        trn!(s.changed, "MangoHud was turned off in {n} Steam game.", "MangoHud was turned off in {n} Steam games.")
    };
    if s.changed > 0 || s.failed.is_empty() {
        out.push(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .text_color(theme::success())
                .child(icon(Icon::Check, px(15.), theme::success()))
                .child(changed),
        );
    }
    if !s.failed.is_empty() {
        out.push(line(
            trn!(
                s.failed.len(),
                "Steam did not take the change in {n} game, which stays as it was: {names}.",
                "Steam did not take the change in {n} games, which stay as they were: {names}.",
                names = names(&s.failed)
            ),
            theme::danger_text(),
        ));
    }
    if let Some(e) = &s.error {
        out.push(line(e.clone(), theme::danger_text()));
    }
    if s.already > 0 {
        out.push(line(trn!(s.already, "{n} game needed no change.", "{n} games needed no change."), theme::text_muted()));
    }
    if !s.skipped.is_empty() {
        out.push(line(
            trn!(
                s.skipped.len(),
                "{n} game was left alone, as Heronite cannot change its launch options safely: {names}. Change them in its settings.",
                "{n} games were left alone, as Heronite cannot change their launch options safely: {names}. Change them in their settings.",
                names = names(&s.skipped)
            ),
            theme::warning(),
        ));
    }
    if !s.unknown.is_empty() {
        out.push(line(
            trn!(
                s.unknown.len(),
                "Steam did not answer for {n} game, which stays as it was: {names}.",
                "Steam did not answer for {n} games, which stay as they were: {names}.",
                names = names(&s.unknown)
            ),
            theme::text_muted(),
        ));
    }
    out
}

/// The card, when Steam has games here.
pub(super) fn card_for(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Option<AnyElement> {
    let found = d.mangohud.found.as_ref()?;
    let n = found.steam.games.len();
    if n == 0 {
        return None;
    }
    let can_on = found.steam.mangohud != Some(false);
    let st = &d.mangohud.steam;
    let control: AnyElement = if let Some(on) = st.running {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(theme::text_muted())
            .child(icon(Icon::FaSpinner, px(13.), theme::accent()))
            .child(if on { tr!("Turning it on\u{2026}") } else { tr!("Turning it off\u{2026}") })
            .into_any_element()
    } else if let Some(on) = st.confirm {
        let ask = if on {
            trn!(n, "Turn MangoHud on in {n} Steam game?", "Turn MangoHud on in {n} Steam games?")
        } else {
            trn!(n, "Turn MangoHud off in {n} Steam game?", "Turn MangoHud off in {n} Steam games?")
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(ask))
            .child(button_sm("mh-steam-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|d, _, _, cx| {
                d.mangohud.steam.confirm = None;
                cx.notify();
            })))
            .child(
                button_sm("mh-steam-yes", ButtonKind::Primary, if on { tr!("Turn on") } else { tr!("Turn off") })
                    .on_click(cx.listener(move |d, _, _, cx| start(d, on, cx))),
            )
            .into_any_element()
    } else {
        let click = |on: bool| {
            cx.listener(move |d: &mut SettingsPage, _: &ClickEvent, _: &mut Window, cx: &mut Context<SettingsPage>| ask(d, on, cx))
        };
        let mut on = button_sm("mh-steam-on", ButtonKind::Glass, tr!("Turn on in all"));
        on = if can_on && !st.restarting { on.on_click(click(true)) } else { on.opacity(0.45) };
        let mut off = button_sm("mh-steam-off", ButtonKind::Ghost, tr!("Turn off in all"));
        off = if st.restarting { off.opacity(0.45) } else { off.on_click(click(false)) };
        div().flex().flex_wrap().items_center().gap(px(8.)).child(on).child(off).into_any_element()
    };
    let detail = tr!("Steam starts its games with the launch options it keeps, which Game defaults do not reach. These buttons write MangoHud into them, or take it out.");
    let main = row(tr!("MangoHud in every Steam game"), Some(detail), control).into_any_element();
    let mut notes: Vec<Div> = Vec::new();
    match (found.steam.mangohud, found.steam.flatpak) {
        (Some(false), false) => notes.push(line(
            tr!("Install MangoHud first: Steam cannot start a game whose launch options run it while it is missing."),
            theme::warning(),
        )),
        (Some(false), true) => notes.push(line(
            tr!("Steam's Flatpak runs its games in its own sandbox, which needs MangoHud's Flatpak extension first: flatpak install flathub org.freedesktop.Platform.VulkanLayer.MangoHud"),
            theme::warning(),
        )),
        (None, _) => notes.push(line(
            tr!("Heronite cannot tell whether MangoHud is installed where Steam runs. If it is not, Steam cannot start these games until Turn off in all takes it out again."),
            theme::warning(),
        )),
        (Some(true), _) => {}
    }
    if st.confirm == Some(true) {
        let hidden = if st.hidden {
            tr!("It starts hidden, as in Game defaults: its key shows it (Right Shift + F12, unless Keys and logs sets another).")
        } else {
            tr!("It shows from the start, as in Game defaults.")
        };
        notes.push(line(hidden, theme::text_muted()));
    }
    if st.confirm.is_some() {
        notes.push(line(
            tr!("Games already set so are left as they are, and so are launch options Heronite cannot change safely."),
            theme::text_muted(),
        ));
    }
    if st.restarted {
        notes.push(line(tr!("Steam is starting again: once it is open, press the button again."), theme::text_muted()));
    }
    match &st.result {
        Some(Ok((on, summary))) => notes.extend(outcome(*on, summary)),
        Some(Err(e)) => {
            notes.push(line(e.clone(), theme::danger_text()));
            if st.read_only && heronite_steam::can_restart() {
                let label = if st.restarting { tr!("Restarting Steam\u{2026}") } else { tr!("Restart Steam") };
                let mut b = button_sm("mh-steam-restart", ButtonKind::Glass, label);
                if !st.restarting {
                    b = b.on_click(cx.listener(|d, _, _, cx| restart(d, cx)));
                }
                notes.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(b)
                        .child(line(tr!("Games running from Steam will close."), theme::text_muted())),
                );
            }
        }
        None => {}
    }
    let mut c = card([main]);
    if !notes.is_empty() {
        c = c.child(div().flex().flex_col().gap(px(6.)).pb(px(12.)).children(notes));
    }
    Some(c.into_any_element())
}
