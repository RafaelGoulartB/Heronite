//! MAKO FG in "Frame generation" (`heronite_launch::mako`): whether it is
//! downloaded, its updates and its settings. Picking it downloads it at once
//! (a launch would too, except for Steam games: Steam starts them, so their
//! launch options name `mako-launch` only once it is there). An update is a
//! click, never while a game runs.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::frame_gen::Method;
use heronite_launch::mako::{self, Mako, Quality, Release, Updated};
use heronite_launch::net::SystemNet;
use serde_json::{json, Value};

use super::parts::{help, Rows};
use super::{Notice, SettingsPanel};
use crate::theme;
use crate::ui::controls::{action_button, row, ButtonKind};
use crate::ui::open_external;

/// What the panel knows of MAKO on this computer.
#[derive(Default)]
pub(super) struct MakoUi {
    /// The installed version: `None` while read, `Some(None)`: not installed.
    pub installed: Option<Option<String>>,
    /// A release newer than the installed one.
    pub newer: Option<Release>,
    pub job: Job,
    /// The last download or check that failed, and why.
    pub failed: Option<(Job, String)>,
    /// The panel asked for a newer release once already.
    checked: bool,
    /// A Steam game whose method becomes MAKO once the download ends.
    pub steam_pending: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Job {
    #[default]
    Idle,
    Checking,
    Installing,
}

/// The button of the status row.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MakoAction {
    Install,
    Check,
}

/// The status row: what is going on and the one action that fits.
pub(super) struct MakoStatus {
    pub title: String,
    pub detail: String,
    pub action: Option<(&'static str, ButtonKind, bool, MakoAction)>,
    /// A download runs (an endless bar under the row).
    pub busy: bool,
    /// The newer release's notes.
    pub notes_url: Option<String>,
}

impl SettingsPanel {
    pub(super) fn mako_settings(&self) -> Mako {
        Mako::from_map(&self.settings)
    }

    pub(super) fn mako_installed(&self) -> bool {
        matches!(self.mako.installed, Some(Some(_)))
    }

    /// Reads which MAKO is installed off the UI thread, then downloads it
    /// or checks for an update when it is the game's method.
    pub(super) fn load_mako(&mut self, cx: &mut Context<Self>) {
        if mako::supported().is_err() {
            return;
        }
        // `HERONITE_DEBUG_MAKO=downloading|failed`: MAKO shows as not
        // installed and in that state, without the network.
        match crate::env::value("HERONITE_DEBUG_MAKO").as_deref() {
            Some("downloading") => {
                (self.mako.installed, self.mako.job) = (Some(None), Job::Installing);
                return;
            }
            Some("failed") => {
                self.mako.installed = Some(None);
                self.mako.failed = Some((Job::Installing, tr!("downloading MAKO failed: {error}", error = "timed out")));
                return;
            }
            _ => {}
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { mako::installed(&paths).map(|i| i.version) }).await;
            this.update(cx, |this, cx| {
                this.mako.installed = Some(found);
                this.mako_follow_up(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// With MAKO as the method: downloads it when missing, else asks once
    /// for a newer release (GitHub at most daily, see `mako::latest`).
    pub(super) fn mako_follow_up(&mut self, cx: &mut Context<Self>) {
        if Method::of(&self.settings) != Method::Mako || mako::supported().is_err() || self.mako.job != Job::Idle {
            return;
        }
        match &self.mako.installed {
            Some(None) if self.mako.failed.is_none() => self.install_mako(cx),
            Some(Some(_)) if !self.mako.checked => self.check_mako(false, cx),
            _ => {}
        }
    }

    /// Asks for a newer release (`force`: even within a day).
    pub(super) fn check_mako(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.mako.job != Job::Idle {
            return;
        }
        (self.mako.job, self.mako.checked, self.mako.failed) = (Job::Checking, true, None);
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { mako::update_available(&paths, &SystemNet, force) }).await;
            this.update(cx, |this, cx| {
                this.mako.job = Job::Idle;
                match res {
                    // `Some` also when nothing is installed: then it is the download.
                    Ok(newer) => this.mako.newer = newer.filter(|_| this.mako_installed()),
                    Err(e) if force => this.mako.failed = Some((Job::Checking, e)),
                    Err(e) => log::info!("MAKO update check: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Downloads the newest release (the first install or an update).
    pub(super) fn install_mako(&mut self, cx: &mut Context<Self>) {
        if self.mako.job != Job::Idle {
            return;
        }
        (self.mako.job, self.mako.failed) = (Job::Installing, None);
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { mako::install_or_update(&paths, &SystemNet, &|| false) }).await;
            this.update(cx, |this, cx| {
                this.mako.job = Job::Idle;
                match res {
                    Ok(Updated::Installed(v) | Updated::UpToDate(v)) => {
                        (this.mako.installed, this.mako.newer) = (Some(Some(v)), None);
                        if std::mem::take(&mut this.mako.steam_pending) {
                            if this.steam_fields_editable() {
                                this.set_all(Method::Mako.select().into(), cx);
                            } else if let Some(why) = this.steam_locked() {
                                this.notice = Some(Notice { text: why.into(), error: true });
                            }
                        }
                        this.refresh_preview(cx);
                    }
                    Err(e) => {
                        log::warn!("MAKO: {e}");
                        // A Steam game keeps its method: the MAKO rows, which
                        // show a failure, are not there to say it.
                        if std::mem::take(&mut this.mako.steam_pending) {
                            this.notice = Some(Notice { text: e.clone().into(), error: true });
                        }
                        this.mako.failed = Some((Job::Installing, e));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Steam games: the launch options name MAKO's folder while it is the
    /// method (`heronite_steam::options`).
    pub(super) fn steam_mako_dir(&mut self) {
        let named = self.settings.get(mako::KEY_DIR).and_then(Value::as_str).is_some_and(|d| !d.is_empty());
        if Method::of(&self.settings) == Method::Mako && !named && self.mako_installed() {
            let dir = mako::dir(&self.paths).to_string_lossy().into_owned();
            self.settings.insert(mako::KEY_DIR.into(), Value::String(dir));
        }
    }

    /// The status row's content. `running`: a game is running now.
    pub(super) fn mako_status(&self, running: bool) -> MakoStatus {
        let m = &self.mako;
        let failed = |job: Job| m.failed.as_ref().filter(|(j, _)| *j == job).map(|(_, e)| e.clone());
        let mut s = MakoStatus { title: String::new(), detail: String::new(), action: None, busy: false, notes_url: None };
        let Some(installed) = &m.installed else {
            s.title = "MAKO FG".into();
            s.detail = tr!("Looking for MAKO\u{2026}").into();
            return s;
        };
        match (installed, m.job) {
            (None, Job::Installing) => {
                s.title = tr!("Downloading MAKO FG\u{2026}").into();
                s.detail = if m.steam_pending {
                    tr!("About 10 MB, once. It is picked for this game when the download ends.").into()
                } else {
                    tr!("About 10 MB, once. The settings below can change meanwhile.").into()
                };
                s.busy = true;
            }
            (None, _) => match failed(Job::Installing) {
                Some(e) => {
                    s.title = tr!("MAKO FG could not be downloaded").into();
                    // The launch tries too, except for Steam's games.
                    s.detail = match self.is_steam() {
                        true => sentence(&e),
                        false => format!("{}. {}", sentence(&e), tr!("It is tried again when the game starts.")),
                    };
                    s.action = Some((tr!("Try again"), ButtonKind::Primary, true, MakoAction::Install));
                }
                None => {
                    s.title = tr!("MAKO FG is not installed").into();
                    s.detail = tr!("About 10 MB, downloaded once.").into();
                    s.action = Some((tr!("Download"), ButtonKind::Primary, true, MakoAction::Install));
                }
            },
            (Some(current), Job::Installing) => {
                let version = m.newer.as_ref().map_or(current.as_str(), |r| r.version.as_str());
                s.title = tr!("Updating MAKO to {version}\u{2026}", version);
                s.detail = tr!("About 10 MB. Games that start now wait for it.").into();
                s.busy = true;
            }
            (Some(current), job) => {
                s.title = format!("MAKO {current}");
                let check = |label: &'static str, enabled: bool| Some((label, ButtonKind::Ghost, enabled, MakoAction::Check));
                if let Some(r) = &m.newer {
                    s.title = tr!("MAKO {version} is available", version = r.version.as_str());
                    s.notes_url = Some(r.notes_url.clone()).filter(|u| !u.is_empty());
                    s.detail = match (failed(Job::Installing), running) {
                        (Some(e), _) => tr!("Could not update: {error}", error = e),
                        (None, true) => tr!("You have {current}. A game is running: update once it closes.", current = current.as_str()),
                        (None, false) => tr!("You have {current}.", current = current.as_str()),
                    };
                    s.action = Some((tr!("Update"), ButtonKind::Primary, !running && job == Job::Idle, MakoAction::Install));
                } else if job == Job::Checking {
                    s.detail = tr!("Checking for updates\u{2026}").into();
                    s.action = check(tr!("Checking\u{2026}"), false);
                } else if let Some(e) = failed(Job::Checking) {
                    s.detail = tr!("Could not check for updates: {error}", error = e);
                    s.action = check(tr!("Check for updates"), true);
                } else {
                    s.detail = if m.checked { tr!("Installed and up to date").into() } else { tr!("Installed").into() };
                    s.action = check(tr!("Check for updates"), true);
                }
            }
        }
        s
    }

    pub(super) fn run_mako_action(&mut self, action: MakoAction, cx: &mut Context<Self>) {
        match action {
            MakoAction::Install => self.install_mako(cx),
            MakoAction::Check => self.check_mako(true, cx),
        }
    }

    /// The status row, the settings (left out while a Steam game waits for
    /// the download) and the credit. `disabled`: a Steam game whose launch
    /// options cannot change now.
    pub(super) fn mako_rows(&self, mut card: Rows, disabled: bool, cx: &mut Context<Self>) -> Rows {
        card = card.child(self.mako_status_row(cx));
        if self.mako.steam_pending {
            return card;
        }
        let s = self.mako_settings();
        card = self.mako_mode_rows(card, &s, disabled, cx);
        let qualities = Quality::ALL.iter().map(|q| (SharedString::from(quality_label(*q)), *q == s.quality)).collect();
        let flows = mako::FLOW_SCALES.iter().map(|n| (SharedString::from(format!("{n}%")), *n == s.flow_scale)).collect();
        card.field_help(
            self.select_row(
                "mako-quality",
                Some(tr!("Quality")),
                quality_label(s.quality).into(),
                qualities,
                disabled,
                cx,
                |this, i, _, cx| this.set(mako::KEY_QUALITY, json!(Quality::ALL[i].id()), cx),
            ),
            vec![help(tr!("How closely it follows motion. The lower modes are lighter on the GPU."))],
        )
        .field_help(
            self.select_row("mako-flow", Some(tr!("Flow scale")), format!("{}%", s.flow_scale), flows, disabled, cx, |this, i, _, cx| {
                this.set(mako::KEY_FLOW_SCALE, json!(mako::FLOW_SCALES[i]), cx)
            }),
            vec![help(tr!("Lower is lighter and less precise. 80% suits most games; try lower at 4K."))],
        )
        .child(self.toggle_row("mako-hdr", mako::KEY_HDR, false, "HDR", Some(tr!("Turn on when the game outputs HDR.")), disabled, cx))
        .child(self.toggle_row(
            "mako-overlay",
            mako::KEY_OVERLAY,
            false,
            tr!("MAKO overlay"),
            Some(tr!("Shows the real and the generated FPS: a quick way to see it working.")),
            disabled,
            cx,
        ))
        .child(credit(cx))
    }

    /// Fixed (a multiplier) or Adaptive (a target FPS and a highest multiplier).
    fn mako_mode_rows(&self, card: Rows, s: &Mako, disabled: bool, cx: &mut Context<Self>) -> Rows {
        let modes = vec![(SharedString::from(tr!("Fixed")), !s.adaptive), (SharedString::from(tr!("Adaptive")), s.adaptive)];
        let shown = if s.adaptive { tr!("Adaptive") } else { tr!("Fixed") };
        let card = card.field_help(
            self.select_row("mako-mode", Some(tr!("Mode")), shown.into(), modes, disabled, cx, |this, i, _, cx| {
                this.set(mako::KEY_ADAPTIVE, Value::Bool(i == 1), cx)
            }),
            vec![help(tr!("Fixed always multiplies the frames. Adaptive only makes what is missing to reach a target FPS."))],
        );
        let times = |pick: u32| mako::MULTIPLIERS.iter().map(|n| (SharedString::from(format!("{n}×")), *n == pick)).collect();
        if !s.adaptive {
            return card.field_help(
                self.select_row(
                    "mako-multiplier",
                    Some(tr!("Multiplier")),
                    format!("{}×", s.multiplier),
                    times(s.multiplier),
                    disabled,
                    cx,
                    |this, i, _, cx| this.set(mako::KEY_MULTIPLIER, json!(mako::MULTIPLIERS[i]), cx),
                ),
                vec![help(tr!("2× turns 60 FPS into 120. Set an FPS limit for the most even frames."))],
            );
        }
        let fps = mako::TARGET_FPS.iter().map(|n| (SharedString::from(format!("{n} FPS")), *n == s.target_fps)).collect();
        card.field_help(
            self.select_row(
                "mako-target",
                Some(tr!("Target FPS")),
                format!("{} FPS", s.target_fps),
                fps,
                disabled,
                cx,
                |this, i, _, cx| this.set(mako::KEY_TARGET_FPS, json!(mako::TARGET_FPS[i]), cx),
            ),
            vec![help(tr!("Usually your screen's refresh rate."))],
        )
        .field_help(
            self.select_row(
                "mako-max",
                Some(tr!("Highest multiplier")),
                format!("{}×", s.max_multiplier),
                times(s.max_multiplier),
                disabled,
                cx,
                |this, i, _, cx| this.set(mako::KEY_MAX_MULTIPLIER, json!(mako::MULTIPLIERS[i]), cx),
            ),
            vec![help(tr!("The most frames it may show for each frame the game draws."))],
        )
    }

    fn mako_status_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.mako_status(!crate::system::running_games(cx).is_empty());
        let notes = s
            .notes_url
            .map(|url| action_button("mako-notes", ButtonKind::Ghost, tr!("What's new"), true, move |_, _, _| open_external(&url)));
        let action = s.action.map(|(label, kind, enabled, act)| {
            action_button("mako-action", kind, label, enabled, cx.listener(move |this, _, _, cx| this.run_mako_action(act, cx)))
        });
        let buttons = div().flex().flex_none().items_center().gap(px(8.)).children(notes).children(action);
        let r = row(s.title, Some(&s.detail), buttons);
        match s.busy {
            true => div()
                .flex()
                .flex_col()
                .child(r)
                .child(div().pb(px(12.)).child(crate::services::widgets::busy_bar("mako-busy", 4.)))
                .into_any_element(),
            false => r.into_any_element(),
        }
    }
}

/// An error of `heronite_launch::mako` (lower case, a sentence's tail) as a
/// sentence of its own.
fn sentence(e: &str) -> String {
    let mut c = e.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// The modes as MAKO names them, from the best looking to the lightest.
pub(super) fn quality_label(q: Quality) -> &'static str {
    match q {
        Quality::Quality => tr!("Quality"),
        Quality::Balanced => tr!("Balanced"),
        Quality::Performance => tr!("Performance"),
        Quality::ExtraPerformance => tr!("Extra performance"),
    }
}

/// The attribution MAKO FG's licence asks for, with a link to the project.
pub(super) fn credit_text() -> &'static str {
    tr!("MAKO FG by Eugenio Segala, free for non-commercial use (CC BY-NC 4.0).")
}

fn credit(cx: &mut Context<SettingsPanel>) -> Div {
    let link = div()
        .id("mako-site")
        .flex_none()
        .text_size(px(12.))
        .text_color(theme::accent())
        .cursor_pointer()
        .hover(|s| s.text_color(theme::accent_overlay()))
        .child(tr!("Project page"))
        .on_click(cx.listener(|_, _, _, _| open_external(mako::WEBSITE)));
    div().flex().items_start().gap(px(14.)).py(px(12.)).child(help(credit_text()).flex_1().min_w_0()).child(link)
}
