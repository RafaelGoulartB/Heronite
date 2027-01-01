mod retro;

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_achievements::prefs::{MomentMode, NiriScreenshotBackend, NoticeFields, Prefs};
use heronite_achievements::AchievementSet;
use heronite_data::appearance::Section;
use heronite_i18n::{tr, trc};
use heronite_platform::{supported, Feature};

use super::SettingsPage;
use crate::pages::status_pill;
use crate::services::achievements as service;
use crate::theme;
use crate::ui::controls::{button_sm, caption, card, row, tabs, toggle_row, with_sub_rows, ButtonKind};
use crate::ui::fields::{input_box, labeled, meta_text, on_commit};

pub struct State {
    retro: retro::State,
    steam_key: Entity<InputState>,
    galaxy_service: Option<bool>,
    galaxy_busy: bool,
    can_identify_game: Option<bool>,
    has_ffmpeg: Option<bool>,
}

fn masked(window: &mut Window, cx: &mut Context<SettingsPage>, value: &str) -> Entity<InputState> {
    let value = value.to_string();
    cx.new(|cx| {
        let mut st = InputState::new(window, cx).masked(true);
        st.set_value(value, window, cx);
        st
    })
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let svc = service::get(cx);
        cx.observe_in(&svc, window, |this, svc, window, cx| {
            // A key moved to protected storage must not reappear in this input after Forget key.
            let field = &this.achievements.steam_key;
            if svc.read(cx).accounts().steam_web.is_some() && !field.read(cx).value().is_empty() {
                field.update(cx, |s, cx| s.set_value("", window, cx));
            }
            cx.notify();
        })
        .detach();
        let steam = svc.read(cx).accounts().steam_web_api_key.clone().unwrap_or_default();
        let steam_key = masked(window, cx, &steam);
        on_commit(&steam_key, window, cx, |_: &mut SettingsPage, value, _, cx| {
            service::get(cx).update(cx, |s, cx| s.set_steam_key(Some(value), cx));
        });
        Self {
            retro: retro::State::new(window, cx),
            steam_key,
            galaxy_service: None,
            galaxy_busy: false,
            can_identify_game: None,
            has_ffmpeg: None,
        }
    }
}

/// The search jumped to `label`: open what hides it.
pub fn reveal(d: &mut SettingsPage, label: &str) {
    retro::reveal(d, label);
}

/// Reads the account's points and the emulators' state when the section shows.
pub fn shown(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    retro::shown(d, cx);
    cx.spawn(async move |this, cx| {
        let (supported, ffmpeg) = cx
            .background_spawn(async {
                use heronite_data::ffmpeg::{find, Tool};
                (heronite_overlay::game_window::capture::supported(), find(Tool::Ffmpeg).is_some())
            })
            .await;
        this.update(cx, |this, cx| {
            this.achievements.can_identify_game = Some(supported);
            this.achievements.has_ffmpeg = Some(ffmpeg);
            cx.notify();
        })
        .ok();
    })
    .detach();
    if cfg!(windows) {
        // A registry read: GOG Galaxy may have been installed meanwhile.
        d.achievements.galaxy_service = Some(heronite_launch::galaxy::windows_service_registered());
    }
    service::get(cx).update(cx, |s, cx| s.check_emulators(cx));
}

fn overlay_test(cx: &mut App) {
    let fields = service::get(cx).read(cx).prefs().notice;
    let shown = crate::overlay::get(cx)
        .map(|o| {
            o.update(cx, |s, cx| {
                crate::overlay::made_up_unlocks("").into_iter().take(2).fold(true, |shown, u| shown & s.show_achievement(u, fields, cx))
            })
        })
        .unwrap_or(false);
    if !shown {
        crate::system::notify::send(tr!("The overlay can't show it"), crate::overlay::desktop_status().0);
    }
}

/// Registers Comet's stand-in for GOG Galaxy's service (Windows asks for the
/// administrator), then says how it went.
fn register_galaxy_service(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    if d.achievements.galaxy_busy {
        return;
    }
    d.achievements.galaxy_busy = true;
    cx.notify();
    let paths = d.ctx.data_paths.clone();
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn(async move { heronite_launch::galaxy::install_windows_service(&paths, &heronite_launch::net::SystemNet) })
            .await;
        this.update(cx, |d, cx| {
            d.achievements.galaxy_busy = false;
            d.achievements.galaxy_service = Some(heronite_launch::galaxy::windows_service_registered());
            if let Err(e) = res {
                log::warn!("registering GOG Galaxy's service: {e}");
                crate::system::notify::send(tr!("GOG Galaxy's service was not registered"), e);
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// GOG: Comet beside GOG games, and on Windows the service some games look
/// for first.
fn gog_rows(d: &SettingsPage, prefs: &Prefs, cx: &mut Context<SettingsPage>) -> Vec<AnyElement> {
    let mut rows = vec![toggle_row(
        "ach-gog-comet",
        tr!("Unlock GOG achievements while you play"),
        Some(tr!(
            "Heronite runs Comet, an open-source stand-in for GOG Galaxy's service, beside each GOG game, signed in with your GOG account: what the game unlocks counts on GOG and shows here while you play. Off, games that need GOG Galaxy for their achievements unlock nothing."
        )),
        prefs.gog_comet,
    )
    .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.gog_comet = !p.gog_comet)))
    .into_any_element()];
    let Some(registered) = d.achievements.galaxy_service.filter(|_| cfg!(windows) && prefs.gog_comet) else { return rows };
    let action = if registered {
        status_pill(tr!("Registered"), theme::status_color("playing")).into_any_element()
    } else {
        let label = if d.achievements.galaxy_busy { tr!("Registering…") } else { tr!("Register") };
        button_sm("ach-gog-service", ButtonKind::Glass, label)
            .on_click(cx.listener(|d, _, _, cx| register_galaxy_service(d, cx)))
            .into_any_element()
    };
    rows.push(
        row(
            tr!("GOG Galaxy's service"),
            Some(tr!(
                "Some games look for it before they unlock anything. Without GOG Galaxy installed, Heronite can register Comet's stand-in for it; Windows asks for the administrator once."
            )),
            action,
        )
        .into_any_element(),
    );
    rows
}

pub(super) fn set_prefs(cx: &mut Context<SettingsPage>, change: impl FnOnce(&mut Prefs)) {
    let svc = service::get(cx);
    let mut prefs = svc.read(cx).prefs();
    change(&mut prefs);
    svc.update(cx, |s, cx| s.set_prefs(prefs, cx));
}

/// What a notice over the game shows besides the name: one switch per line,
/// each shown only when the achievement's source gives it.
fn notice_rows(prefs: &Prefs, cx: &mut Context<SettingsPage>) -> Vec<AnyElement> {
    let n = prefs.notice;
    let rows: [(&'static str, &str, &str, bool, fn(&mut NoticeFields)); 6] = [
        ("ach-notice-description", tr!("Show the description"), tr!("On one line, cut when it is long."), n.description, |f| {
            f.description ^= true
        }),
        (
            "ach-notice-rarity",
            tr!("Show how rare it is"),
            tr!("The share of players who have it, in its colour when it is rare."),
            n.rarity,
            |f| f.rarity ^= true,
        ),
        ("ach-notice-points", tr!("Show points or XP"), tr!("RetroAchievements points, Epic Games XP."), n.points, |f| f.points ^= true),
        (
            "ach-notice-group",
            tr!("Show the achievement set"),
            tr!("Base game or DLC, for Steam games whose achievements come in more than one set."),
            n.group,
            |f| f.group ^= true,
        ),
        ("ach-notice-kind", tr!("Show the RetroAchievements type"), tr!("Progression, Win condition or Missable."), n.kind, |f| {
            f.kind ^= true
        }),
        (
            "ach-notice-hardcore",
            tr!("Show hardcore unlocks"),
            tr!("A badge when RetroAchievements counts it in hardcore mode."),
            n.hardcore,
            |f| f.hardcore ^= true,
        ),
    ];
    rows.into_iter()
        .map(|(id, label, sub, on, flip)| {
            toggle_row(id, label, Some(sub), on)
                .on_click(cx.listener(move |_, _, _, cx| set_prefs(cx, |p| flip(&mut p.notice))))
                .into_any_element()
        })
        .collect()
}

pub fn render(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> AnyElement {
    let (prefs, bulk) = {
        let svc = service::get(cx);
        let svc = svc.read(cx);
        (svc.prefs(), svc.bulk)
    };
    let on = service::enabled();
    let main = card([toggle_row(
        "ach-enabled",
        tr!("Turn on achievements"),
        Some(tr!(
            "Shows the Achievements section on each game's page and keeps them up to date. Off, the section, the Timeline days, the updates and the notifications stop. It is the same switch as Achievements in Settings → Appearance → Game sections."
        )),
        on,
    )
    .on_click(cx.listener(|d, _, _, cx| {
        super::appearance::set_look(d, cx, |a| a.sections = a.sections.toggled(Section::Achievements));
        // Turned on: read the focused game and the rest as they show.
        cx.notify();
    }))
    .into_any_element()]);
    use super::Topic;
    let details = match d.topic {
        Some(Topic::Emulators) => {
            div().flex().flex_col().child(caption("RetroAchievements")).child(retro::card_view(d, super::room(window), cx))
        }
        Some(Topic::Files) => files(&prefs, cx),
        Some(Topic::Moments) => moments(d, &prefs, cx),
        Some(Topic::Alerts) => notifications(&prefs, cx),
        _ => stores(d, &prefs, cx),
    };
    let rest = div().flex().flex_col().when(!on, |d| d.opacity(0.5)).child(details);
    let rest = rest.child(caption(tr!("Update"))).child(card([row(
        tr!("Update every game now"),
        Some(&match (bulk.running, bulk.total) {
            (true, Some(total)) => tr!("Reading {done} of {total} games…", done = bulk.done, total = total),
            (true, None) => tr!("Updating…").to_string(),
            (false, _) => tr!("Games update by themselves when you open them and after you play.").to_string(),
        }),
        button_sm("ach-update-all", ButtonKind::Glass, if bulk.running { tr!("Updating…") } else { tr!("Update now") }).on_click(
            cx.listener(|_, _, _, cx| {
                service::get(cx).update(cx, |s, cx| s.refresh_all(cx));
            }),
        ),
    )
    .into_any_element()]));
    div().flex().flex_col().child(main).child(rest).into_any_element()
}

fn stores(d: &SettingsPage, prefs: &Prefs, cx: &mut Context<SettingsPage>) -> Div {
    div().flex().flex_col()
        .child(caption("Steam"))
        .child(card([
            row(
                tr!("Read from this PC's Steam"),
                Some(tr!("Achievements of the games played on this PC come from Steam's own files: no key needed.")),
                status_pill(tr!("Always on"), theme::status_color("playing")),
            )
            .into_any_element(),
            if service::get(cx).read(cx).accounts().steam_web.is_some() {
                row(
                    tr!("Steam Web API key (optional)"),
                    Some(&if let Some(error) = service::get(cx).read(cx).bulk.steam_error {
                        error.to_string()
                    } else if heronite_platform::secret::unattended::needs_portal_unlock() {
                        tr!("Choose “{action}” to unlock your Steam key for this session.", action = tr!("Update now"))
                    } else {
                        tr!("Manage the key shared with your library in Stores and apps → Steam.").to_string()
                    }),
                    button_sm("ach-manage-steam", ButtonKind::Glass, tr!("Manage"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(crate::pages::PageEvent::Navigate(crate::pages::Page::Steam)))),
                )
                .into_any_element()
            } else {
                div()
                    .py(px(11.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(labeled(tr!("Steam Web API key (optional)"), input_box(&d.achievements.steam_key, false)))
                    .child(meta_text(tr!(
                        "Read achievements missing on this PC. To sync your games too, set up the Steam Web API in Stores and apps → Steam."
                    )))
                    .into_any_element()
            },
            toggle_row(
                "ach-live-steam",
                tr!("Check Steam games while they run"),
                Some(tr!(
                    "Their new achievements show while you play, from Steam's stats files, when Steam writes them. Off by default: Steam's own overlay already shows them."
                )),
                prefs.live_steam,
            )
            .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.live_steam = !p.live_steam)))
            .into_any_element(),
        ]))
        .child(caption("GOG"))
        .child(card(gog_rows(d, prefs, cx)))
        .child(caption("Epic Games"))
        .child(card([toggle_row(
            "ach-live-epic",
            tr!("Check Epic games while they run"),
            Some(tr!(
                "Heronite asks Epic for your new achievements every 30 seconds while an Epic game runs, so they show over the game. Turn it off if Epic's own overlay already shows them."
            )),
            prefs.live_epic,
        )
        .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.live_epic = !p.live_epic)))
        .into_any_element()]))
}

fn files(prefs: &Prefs, cx: &mut Context<SettingsPage>) -> Div {
    div().flex().flex_col()
        .child(caption(tr!("Game files")))
        .child(card([toggle_row(
            "ach-game-files",
            tr!("Read achievements from game files"),
            Some(tr!(
                "Read achievements.json (GSE/Goldberg) or achievements.ini (CODEX/RUNE) without changing the files. Heronite may send the App ID to Steam for names, icons and rarity."
            )),
            prefs.game_files,
        )
        .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.game_files = !p.game_files)))
        .into_any_element(),
        row(
            tr!("Local achievements"),
            Some(tr!("On the game page, click the Achievements heading and choose Find files, or go to Game settings → Saves. On Linux, Heronite also checks the game’s Wine or Proton prefix.")),
            div(),
        ).into_any_element()]))
        .child(caption(tr!("Emulator trophies")))
        .child(card([toggle_row(
            "ach-emulator-trophies",
            tr!("Read trophies from emulators"),
            Some(tr!(
                "The trophies RPCS3 and shadPS4 keep of PlayStation 3 and 4 games, and the achievements Xenia keeps of Xbox 360 games, from their own files on this PC. Heronite only reads them. shadPS4 has trophies only with its trophy key."
            )),
            prefs.emulator_trophies,
        )
        .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.emulator_trophies = !p.emulator_trophies)))
        .into_any_element()]))
}

fn niri_screenshots(prefs: &Prefs, cx: &mut Context<SettingsPage>) -> AnyElement {
    let methods = [(NiriScreenshotBackend::Grim, "grim -T"), (NiriScreenshotBackend::Native, tr!("Native IPC"))];
    let page = cx.entity().downgrade();
    let choice = tabs("ach-niri-screenshots", &methods, prefs.niri_screenshot_backend, move |backend, _, cx| {
        page.update(cx, |_, cx| set_prefs(cx, |p| p.niri_screenshot_backend = backend)).ok();
    });
    row(
        tr!("Screenshot method on niri"),
        Some(tr!("Native IPC requires niri 26.12 and overwrites your clipboard with the screenshot, even if Heronite later discards it.")),
        choice,
    )
    .into_any_element()
}

fn moments(d: &SettingsPage, prefs: &Prefs, cx: &mut Context<SettingsPage>) -> Div {
    let niri = heronite_platform::features::niri_session();
    let available = prefs.moments.available();
    let active = prefs.moments != MomentMode::Off && available;
    let mut modes =
        vec![(MomentMode::Off, trc!("automatic capture", "Disabled")), (MomentMode::Screenshot, trc!("automatic capture", "Screenshot"))];
    if niri || MomentMode::Replay.available() {
        modes.push((MomentMode::Replay, tr!("Replay")));
    }
    let page = cx.entity().downgrade();
    let choice = crate::ui::controls::segmented_locked(
        "ach-moments",
        &modes,
        prefs.moments,
        niri.then_some(MomentMode::Replay),
        move |mode, _, cx| {
            if !mode.available() {
                return;
            }
            page.update(cx, |_, cx| set_prefs(cx, |p| p.moments = mode)).ok();
        },
    );
    let detail = if !available && niri {
        Some(tr!("Your saved replay preference is inactive on niri."))
    } else if !available {
        Some(tr!("Replay is only available on Linux. Your saved choice is inactive here."))
    } else if niri && d.achievements.can_identify_game == Some(false) {
        Some(tr!("Automatic screenshots are unavailable. Both methods need access to the niri 26.12 event stream."))
    } else if d.achievements.can_identify_game == Some(false) {
        Some(tr!("Heronite cannot identify the focused game on this desktop. Automatic capture is unavailable."))
    } else {
        match prefs.moments {
            MomentMode::Off => None,
            MomentMode::Screenshot => Some(tr!("Captures the focused game before the achievement notification.")),
            MomentMode::Replay => Some(tr!("Saves the last 30 seconds when Replay is already recording with the selected audio and the game has stayed in fullscreen on the recorded monitor. This option never starts recording.")),
        }
    };
    let requirements = if !niri && cfg!(target_os = "linux") && prefs.moments == MomentMode::Screenshot {
        Some(tr!(
            "Requires grim. If Hyprland reports a window ID, grim needs -T even in fullscreen. Without an ID, the game must be fullscreen."
        ))
    } else {
        None
    };
    let capture = row(
        tr!("Automatic capture"),
        Some(tr!("Save recent unlocks locally in the Journal and your year in review, even with notifications off.")),
        choice,
    );
    let rare = toggle_row(
        "ach-rare-moments",
        tr!("Rare achievements only"),
        Some(&tr!(
            "Only capture achievements unlocked by less than {percent}% of players. Skip those with no percentage.",
            percent = AchievementSet::RARE_BELOW
        )),
        prefs.rare_moments_only,
    )
    .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.rare_moments_only = !p.rare_moments_only)));
    let first = div()
        .child(capture)
        .children(detail.map(|text| meta_text(text).pb(px(12.))))
        .when(niri, |d| d.child(meta_text(tr!("Replay is unavailable on niri because fullscreen play can’t be verified.")).pb(px(12.))))
        .when(d.achievements.can_identify_game == Some(true), |d| d.children(requirements.map(|text| meta_text(text).pb(px(12.)))))
        .when(prefs.live_epic && active && d.achievements.can_identify_game == Some(true), |d| {
            d.child(
                meta_text(tr!(
                    "Unlocks reported after {seconds} seconds are skipped. Epic updates can take longer.",
                    seconds = service::MOMENT_MAX_AGE.num_seconds()
                ))
                .pb(px(12.)),
            )
        })
        .when(active && d.settings.screenshots.folder.trim().is_empty(), |d| {
            d.child(meta_text(tr!("Choose a screenshots folder in {place}", place = super::Section::Screenshots.place())).pb(px(12.)))
        });
    let mut rows = vec![first.into_any_element()];
    if niri {
        rows.push(niri_screenshots(prefs, cx));
    }
    rows.push(rare.into_any_element());
    if prefs.moments == MomentMode::Replay && available && super::Section::Replay.available() {
        let (status, _) = super::replay::status_text(&d.replay, cx);
        let warning = crate::services::replay::get(cx).and_then(|s| s.read(cx).moment_warning());
        let open = button_sm("ach-open-replay", ButtonKind::Glass, tr!("Open"))
            .on_click(cx.listener(|d, _, window, cx| d.select(super::Section::Replay, window, cx)));
        let row = div().child(row(tr!("Replay"), Some(&status), open)).when(d.achievements.has_ffmpeg == Some(false), |d| {
            d.child(meta_text(tr!("Replays with extra frames need FFmpeg to be saved as 30-second moments.")).pb(px(12.)))
        });
        rows.push(row.children(warning.map(|text| meta_text(text).pb(px(12.)))).into_any_element());
    }
    div().flex().flex_col().child(caption(tr!("Achievement moments"))).child(card(rows))
}

fn notifications(prefs: &Prefs, cx: &mut Context<SettingsPage>) -> Div {
    div().flex().flex_col()
        .child(caption(tr!("How they show")))
        .child(card([
            with_sub_rows(
                toggle_row(
                    "ach-overlay-notices",
                    tr!("Show new achievements over the game"),
                    Some(tr!(
                        "What a game unlocks while it runs shows in a card over it, with the overlay on or off. Where nothing can be drawn over the game (a desktop without layer-shell, or a game in exclusive fullscreen), a desktop notification shows instead."
                    )),
                    prefs.overlay_notices,
                )
                .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.overlay_notices = !p.overlay_notices)))
                .into_any_element(),
                notice_rows(prefs, cx),
            ),
            with_sub_rows(
                toggle_row(
                    "ach-notify",
                    tr!("Notify new achievements"),
                    Some(tr!(
                        "A desktop notification for new achievements that don't show over the game: the ones found after a game ends, and every one when the option above is off."
                    )),
                    prefs.notify,
                )
                .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.notify = !p.notify)))
                .into_any_element(),
                vec![row(
                    tr!("Try the notification"),
                    Some(tr!("Shows what a game's new achievements look like, with made-up ones.")),
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            button_sm("ach-notify-test-1", ButtonKind::Glass, tr!("One achievement"))
                                .on_click(|_, _, _| service::notify_test(1)),
                        )
                        .child(
                            button_sm("ach-notify-test-3", ButtonKind::Glass, tr!("Several achievements"))
                                .on_click(|_, _, _| service::notify_test(4)),
                        )
                        .when(supported(Feature::Overlay), |d| {
                            d.child(
                                button_sm("ach-notify-test-overlay", ButtonKind::Glass, tr!("Over the game"))
                                    .on_click(|_, _, cx| overlay_test(cx)),
                            )
                        }),
                )
                .into_any_element()],
            ),
            toggle_row(
                "ach-timeline",
                tr!("Show achievements in the Timeline"),
                Some(tr!("Each day of a game's Timeline lists what it unlocked.")),
                prefs.timeline,
            )
            .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.timeline = !p.timeline)))
            .into_any_element(),
            toggle_row(
                "ach-secrets",
                tr!("Hide secret achievements"),
                Some(tr!("Their name and description stay hidden until you unlock them.")),
                prefs.hide_secrets,
            )
            .on_click(cx.listener(|_, _, _, cx| set_prefs(cx, |p| p.hide_secrets = !p.hide_secrets)))
            .into_any_element(),
        ]))
}
