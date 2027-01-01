//! The card on top of the page: what downloads now, what just finished, or
//! that nothing does.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::manager::DmState;
use heronite_epic::queue::{DmElement, DmStatus, ElementKind};
use heronite_i18n::{tr, trc};

use super::timing::{clock_in, relative_date, size_bytes, size_text};
use super::{can_delete, folder_of, meta_line, open_settings, play_key, starts_over, DownloadsPage, Games, Overview};
use crate::icons::Icon;
use crate::pages::settings::Section;
use crate::pages::shelf::cover_tile;
use crate::pages::{icon_action, status_pill, Page, PageEvent};
use crate::services::widgets::{busy_bar, duration_text, fmt_mib, fmt_percent, progress_bar, sparkline};
use crate::theme;
use crate::ui::controls::{button_sm, icon_button_sm, ButtonKind};
use crate::ui::{icon, tooltip};

const COVER_W: f32 = 108.;
/// A finished install keeps the stage this long while nothing else runs.
const READY_FOR_MS: u64 = 30 * 60 * 1000;

impl DownloadsPage {
    /// `updates`: some wait under it, so an empty queue needs no word.
    pub(super) fn render_stage(
        &mut self,
        o: &Overview,
        games: &Games,
        updates: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if let Some(cur) = o.snap.queue.first() {
            return Some(self.render_running(cur, o, games, window, cx));
        }
        match just_installed(o, games) {
            Some(el) => Some(self.render_ready(el, games, window, cx)),
            // Not before the library is there: until then the updates are not known.
            None => (!updates && games.lib.is_some()).then(|| idle_card(self.svc.read(cx).can_refresh_any(cx), cx)),
        }
    }

    /// The card, tinted by the cover of `el` (blurred, under the panel's colour).
    fn stage_frame(&self, el: &DmElement, games: &Games, cx: &mut Context<Self>) -> Div {
        let art = games.chain(el).and_then(|chain| self.art.update(cx, |a, cx| a.veiled(&play_key(el), &chain, COVER_W, cx)));
        let (r, g, b) = theme::panel_rgb();
        // A dark cover is a smear on a light card.
        let veil = if theme::is_light() { 0.88 } else { 0.8 };
        let radius = px(theme::r_card());
        div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .mt(px(12.))
            .rounded(radius)
            .overflow_hidden()
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .children(art.map(|src| img(src).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).rounded(radius)))
            .child(div().absolute().inset_0().rounded(radius).bg(linear_gradient(
                90.,
                linear_color_stop(theme::rgba_hsla(r, g, b, 0.92), 0.2),
                linear_color_stop(theme::rgba_hsla(r, g, b, veil), 1.),
            )))
    }

    /// The first row of the card: the cover, then what `el` is with its
    /// `buttons` beside it, and `under` them.
    fn stage_head(
        &self,
        el: &DmElement,
        games: &Games,
        pill: Div,
        buttons: Div,
        under: impl IntoIterator<Item = Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let cover = self.cover(el, games, COVER_W, window, cx);
        let name = div()
            .flex()
            .flex_col()
            .flex_grow(1.)
            .flex_basis(px(330.))
            .min_w_0()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(pill)
                    .child(div().min_w_0().truncate().text_size(px(13.)).text_color(theme::text_muted()).child(meta_line(el))),
            )
            .child(
                div()
                    .line_clamp(2)
                    .text_ellipsis()
                    .font_family(theme::font_heading())
                    .text_size(px(22.))
                    .line_height(px(28.))
                    .font_weight(theme::W_BOLD)
                    .child(games.title(el)),
            );
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(12.))
            .child(div().flex().flex_wrap().items_start().gap_x(px(16.)).gap_y(px(10.)).child(name).child(buttons))
            .children(under);
        div().relative().flex().items_center().gap(px(20.)).p(px(18.)).child(cover_tile(cover, None, COVER_W)).child(main)
    }

    fn render_running(&mut self, cur: &DmElement, o: &Overview, games: &Games, window: &Window, cx: &mut Context<Self>) -> Div {
        let running = o.snap.state == DmState::Running;
        let (status, color) = match o.snap.state {
            DmState::Running if o.progress.is_none() => (tr!("Starting..."), theme::accent()),
            DmState::Running => (tr!("Downloading"), theme::accent()),
            DmState::Paused if o.offline => (tr!("Waiting for the connection"), theme::warning()),
            DmState::Paused => (tr!("Paused"), theme::text_muted()),
            DmState::Idle => (tr!("Waiting"), theme::text_muted()),
        };
        let size = size_bytes(cur);
        let percent = o.progress.as_ref().map(|p| p.percent);
        let done = o.progress.as_ref().map(|p| match size {
            Some(s) => tr!("{done} of {total}", done = size_text(s * p.percent / 100.), total = size_text(s)),
            // The tool gave no size (GOG's and Amazon's updates).
            None => tr!("{size} downloaded", size = fmt_mib(p.downloaded_mib)),
        });

        let figures = percent.map(|p| {
            let time = o.current_eta.map(|secs| {
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(div().text_size(px(15.)).font_weight(theme::W_BOLD).child(tr!("{time} left", time = duration_text(secs))))
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("ends at {time}", time = clock_in(secs))))
            });
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .justify_between()
                .gap_x(px(16.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.))
                        .child(
                            div()
                                .font_family(theme::font_heading())
                                .text_size(px(28.))
                                .line_height(px(34.))
                                .font_weight(theme::W_BOLD)
                                .child(fmt_percent(p)),
                        )
                        .children(done.map(|d| div().text_size(px(13.)).text_color(theme::text_muted()).child(d))),
                )
                .children(time)
        });
        let bar = match percent {
            Some(p) => Some(progress_bar(Some(p as f32), 8., if running { theme::accent() } else { theme::text_dim() })),
            None => running.then(|| div().child(busy_bar("dm-starting", 8.))),
        };
        let under = bar.map(|bar| div().flex().flex_col().gap(px(8.)).children(figures).child(bar));

        let app = cur.params.app_name.clone();
        let asking = self.confirm_stop.as_deref() == Some(app.as_str());
        let toggle = {
            let (ic, label) = match () {
                _ if running => (Icon::Pause, tr!("Pause")),
                _ if o.offline => (Icon::Refresh, tr!("Try now")),
                _ => (Icon::PlayArrow, tr!("Resume")),
            };
            icon_button_sm("dm-pause", ButtonKind::Primary, ic, label, true, {
                let svc = self.svc.downgrade();
                move |_, _, cx| {
                    svc.update(cx, |s, _| if s.is_running() { s.pause() } else { s.resume() }).ok();
                }
            })
        };
        let stop = button_sm("dm-stop", ButtonKind::Glass, tr!("Stop\u{2026}")).on_click(cx.listener(move |this, _, _, cx| {
            this.confirm_stop = if asking { None } else { Some(app.clone()) };
            cx.notify();
        }));
        let folder = folder_of(cur).map(|path| {
            icon_action("dm-folder", Icon::FolderOpen, true)
                .size(px(theme::BUTTON_H_SM))
                .tooltip(tooltip(tr!("Open the folder")))
                .on_click(move |_, _, _| crate::ui::open_external(&path))
        });
        let buttons = div().flex().flex_none().items_center().gap(px(8.)).child(toggle).child(stop).children(folder);

        let mut strips: Vec<Div> = self.stage_note(o).or_else(|| self.speed_strip(cur, o, cx)).into_iter().collect();
        strips.extend(self.disk_strip(o, cx));
        if asking {
            let done = size.zip(percent).map(|(s, p)| size_text(s * p / 100.));
            strips.push(self.stop_question(cur, games.title(cur), done, cx));
        }
        // The card does not clip its children to its corners.
        if let Some(last) = strips.pop() {
            strips.push(last.rounded_b(px(theme::r_card() - 1.)));
        }
        self.stage_frame(cur, games, cx)
            .child(self.stage_head(cur, games, status_pill(status, color), buttons, under, window, cx))
            .children(strips)
    }

    /// Why nothing moves.
    fn stage_note(&self, o: &Overview) -> Option<Div> {
        let (ic, color, text): (Icon, Rgba, SharedString) = match o.snap.state {
            DmState::Running => return None,
            DmState::Paused if o.offline => {
                (Icon::WifiOff, theme::warning(), tr!("The connection dropped. The download goes on by itself when it is back.").into())
            }
            DmState::Paused => match &o.paused_by {
                Some(extension) => (Icon::Extension, theme::text_muted(), tr!("{extension} paused downloads", extension).into()),
                None => {
                    let text = match o.snap.queue.first().and_then(starts_over) {
                        Some(_) if o.snap.queue.first().is_some_and(|e| e.params.game_info.get("pcJob").is_some()) => tr!("Paused").into(),
                        Some(store) => tr!("Paused. A download from {store} starts over when it goes on.", store),
                        None => tr!("Paused. What is downloaded stays: it goes on where it stopped, even after closing the app.").into(),
                    };
                    (Icon::Pause, theme::text_muted(), text.into())
                }
            },
            DmState::Idle => (Icon::PlayArrow, theme::text_muted(), tr!("Press play to start the queue").into()),
        };
        Some(
            strip()
                .child(icon(ic, px(18.), theme::readable(color)))
                .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(theme::text_primary()).child(text)),
        )
    }

    /// The speeds of the running element, and how the download's went.
    fn speed_strip(&self, cur: &DmElement, o: &Overview, cx: &App) -> Option<Div> {
        let p = o.progress.as_ref()?;
        let samples: Vec<f32> = self.svc.read(cx).speed_samples(&cur.params.app_name).iter().copied().collect();
        let peak = samples.iter().copied().fold(0., f32::max);
        Some(
            strip()
                .flex_wrap()
                .gap_x(px(28.))
                .child(stat(trc!("speed", "Download"), speed_text(p.down_speed)))
                .child(stat(tr!("Disk"), speed_text(p.disk_speed)))
                .child(stat(trc!("speed", "Peak"), speed_text(f64::from(peak))))
                .child(div().h(px(44.)).flex_1().min_w(px(200.)).child(sparkline(samples, theme::accent().into()).size_full())),
        )
    }

    /// The drive the queue downloads to: what is free, and what is needed.
    fn disk_strip(&self, o: &Overview, cx: &mut Context<Self>) -> Option<Div> {
        let drive = self.disk.as_ref()?;
        let (path, (space, needs)) = (&drive.of.0, drive.space.as_ref()?);
        let (free, total, needs) = (space.free as f64, space.total.max(1) as f64, *needs as f64);
        let rest_unknown = o.rest_unknown();
        // Some stores do not say how big an update or a DLC is.
        let more = o.snap.queue.iter().any(|e| size_bytes(e).is_none());
        let short = needs > free && !rest_unknown;
        let size = size_text(needs);
        let text = if short {
            let free = size_text(free);
            if more {
                tr!("The queue does not fit: it needs at least {size}, and {path} has {free} free.", size, path, free)
            } else {
                tr!("The queue does not fit: it needs {size}, and {path} has {free} free.", size, path, free)
            }
        } else {
            let mut parts = vec![tr!("{path}: {free} free", path, free = size_text(free))];
            // Neither a least nor a most is known with both.
            if needs > 0. && !(rest_unknown && more) {
                parts.push(match (rest_unknown, more) {
                    (true, _) => tr!("the queue needs up to {size}", size),
                    (_, true) => tr!("the queue needs at least {size}", size),
                    _ => tr!("the queue needs {size}", size),
                });
            }
            parts.join(" \u{b7} ")
        };
        let row = strip().child(icon(Icon::FaHardDrive, px(15.), if short { theme::danger_text() } else { theme::text_muted() }));
        let label = div().text_size(px(13.)).min_w_0();
        if short {
            return Some(
                row.bg(theme::danger_fill()).child(label.flex_1().text_color(theme::text_primary()).child(text)).child(
                    button_sm("dm-free-space", ButtonKind::Glass, tr!("Free up space"))
                        .on_click(cx.listener(|_, _, _, cx| open_settings(Section::Storage, cx))),
                ),
            );
        }
        // In use, then what the queue is going to take.
        let part = |share: f64, color: Hsla| div().h_full().w(relative(share.clamp(0., 1.) as f32)).bg(color);
        let bar = div()
            .flex()
            .flex_grow(1.)
            .flex_basis(px(120.))
            .max_w(px(220.))
            .h(px(6.))
            .rounded_full()
            .overflow_hidden()
            .bg(theme::ink_a(0.1))
            .child(part(1. - free / total, theme::ink_a(0.35)))
            .when(!rest_unknown, |d| d.child(part(needs / total, theme::accent().into())));
        // Too narrow for both: the bar goes under the text.
        let about = div().flex().flex_wrap().flex_1().min_w_0().items_center().justify_between().gap_x(px(16.)).gap_y(px(8.));
        Some(row.child(about.child(label.text_color(theme::text_muted()).child(text)).child(bar)))
    }

    /// "Stop the installation?" under the running element: keep it going, stop
    /// and keep the files (it resumes later) or stop and delete them.
    fn stop_question(&self, cur: &DmElement, title: String, done: Option<String>, cx: &mut Context<Self>) -> Div {
        let over = starts_over(cur);
        let keep = if over.is_some() { tr!("Stop") } else { tr!("Stop, keep files") };
        let detail = match (over, done) {
            (Some(store), _) => tr!("A download from {store} keeps no files: it starts over next time.", store),
            (None, Some(done)) => tr!("{done} downloaded so far. Keeping the files, it can go on later where it stopped.", done),
            (None, None) => tr!("Keeping the files, it can go on later where it stopped.").to_string(),
        };
        let stop = |id: &'static str, kind: ButtonKind, label: &'static str, delete: bool, cx: &mut Context<Self>| {
            let app = cur.params.app_name.clone();
            button_sm(id, kind, label).on_click(cx.listener(move |this, _, _, cx| {
                this.confirm_stop = None;
                this.svc.update(cx, |s, _| s.cancel_current(&app, delete));
                cx.notify();
            }))
        };
        let delete = can_delete(cur).then(|| stop("dm-stop-delete", ButtonKind::Danger, tr!("Stop, delete files"), true, cx));
        strip()
            .flex_wrap()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_grow(1.)
                    .flex_basis(px(260.))
                    .min_w_0()
                    .gap(px(2.))
                    .child(div().text_size(px(14.)).font_weight(theme::W_BOLD).child(tr!("Stop {title}?", title)))
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(detail)),
            )
            .child(button_sm("dm-keep-running", ButtonKind::Ghost, tr!("Keep installing")).on_click(cx.listener(|this, _, _, cx| {
                this.confirm_stop = None;
                cx.notify();
            })))
            .child(stop("dm-stop-keep", ButtonKind::Glass, keep, false, cx))
            .children(delete)
    }

    /// The game that just finished installing, with Play.
    fn render_ready(&mut self, el: &DmElement, games: &Games, window: &Window, cx: &mut Context<Self>) -> Div {
        let key = play_key(el);
        let folder = folder_of(el);
        let mut facts = vec![tr!("Installed {when}", when = relative_date(el.end_time))];
        facts.extend(folder.clone());
        let line = div().truncate().text_size(px(13.)).text_color(theme::text_muted()).child(facts.join(" \u{b7} "));
        let play = icon_button_sm("dm-ready-play", ButtonKind::Primary, Icon::PlayArrow, tr!("Play"), true, {
            let page = cx.entity().downgrade();
            move |_, _, cx| {
                page.update(cx, |_, cx| cx.emit(PageEvent::Play(key.clone()))).ok();
            }
        });
        let open = folder.map(|path| {
            icon_action("dm-ready-folder", Icon::FolderOpen, true)
                .size(px(theme::BUTTON_H_SM))
                .tooltip(tooltip(tr!("Open the folder")))
                .on_click(move |_, _, _| crate::ui::open_external(&path))
        });
        let buttons = div().flex().flex_none().items_center().gap(px(8.)).child(play).children(open);
        let pill = status_pill(tr!("Ready to play"), theme::success());
        self.stage_frame(el, games, cx).child(self.stage_head(el, games, pill, buttons, [line], window, cx))
    }
}

/// The game that finished installing last, while nothing else took the stage.
pub(super) fn just_installed<'a>(o: &'a Overview, games: &Games) -> Option<&'a DmElement> {
    // The DLCs that came with it, after it, do not take its place.
    let last = o.history(games).into_iter().find(|e| !e.params.is_dlc()).filter(|_| o.snap.queue.is_empty())?;
    let ready = last.status == Some(DmStatus::Done)
        && last.kind == ElementKind::Install
        && games.get(&play_key(last)).is_some_and(|g| g.installed)
        && heronite_epic::queue::now_ms().saturating_sub(last.end_time) < READY_FOR_MS;
    ready.then_some(last)
}

/// A row across the card's foot.
fn strip() -> Div {
    div()
        .relative()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(18.))
        .py(px(11.))
        .border_t_1()
        .border_color(theme::card_border())
        .bg(theme::recess_a(0.18))
}

/// Nothing runs and nothing waits: where installs start.
fn idle_card(checks_updates: bool, cx: &mut Context<DownloadsPage>) -> Div {
    let line = if checks_updates {
        tr!("No game has an update waiting. A game you install shows up here.")
    } else {
        tr!("Install a game from the Collection or a store page and it shows up here.")
    };
    let to_collection = button_sm("dm-to-collection", ButtonKind::Glass, tr!("Go to the Collection"))
        .on_click(cx.listener(|_, _, _, cx| cx.emit(PageEvent::Navigate(Page::Collection))));
    crate::ui::controls::card([crate::ui::controls::row_lead(
        crate::ui::controls::icon_badge(Icon::Check),
        tr!("Nothing is downloading"),
        Some(line),
        to_collection,
    )
    .into_any_element()])
    .mt(px(12.))
}

/// Empty queue and history: what the page is for and where to start.
pub(super) fn empty_page(cx: &mut Context<DownloadsPage>) -> Div {
    let tip = |ic: Icon, title: &'static str, text: &'static str| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(200.))
            .gap(px(4.))
            .px(px(16.))
            .py(px(14.))
            .rounded(px(theme::r_card()))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .child(icon(ic, px(20.), theme::accent()))
            .child(div().mt(px(4.)).text_size(px(14.)).font_weight(theme::W_BOLD).child(title))
            .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(text))
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .pt(px(48.))
        .child(div().flex().items_center().justify_center().size(px(88.)).rounded_full().bg(theme::accent_tint()).child(icon(
            Icon::Download,
            px(38.),
            theme::accent(),
        )))
        .child(
            div()
                .mt(px(20.))
                .font_family(theme::font_heading())
                .text_size(px(22.))
                .font_weight(theme::W_BOLD)
                .child(tr!("Nothing to download")),
        )
        .child(div().mt(px(6.)).max_w(px(470.)).text_center().text_size(px(14.)).text_color(theme::text_muted()).child(tr!(
            "Install or update a game from your Collection and it shows up here, with its progress, its speed and when it is ready."
        )))
        .child(div().mt(px(18.)).child(icon_button_sm(
            "dm-empty-collection",
            ButtonKind::Primary,
            Icon::GridView,
            tr!("Go to the Collection"),
            true,
            {
                let page = cx.entity().downgrade();
                move |_, _, cx| {
                    page.update(cx, |_, cx| cx.emit(PageEvent::Navigate(Page::Collection))).ok();
                }
            },
        )))
        .child(
            div()
                .flex()
                .flex_wrap()
                .w_full()
                .gap(px(12.))
                .mt(px(40.))
                .child(tip(
                    Icon::Downloading,
                    tr!("One queue for everything"),
                    tr!("The games of every store, one at a time, in the order you choose."),
                ))
                .child(tip(
                    Icon::DragIndicator,
                    tr!("Drag to reorder"),
                    tr!("Want to play something first? Drag it to the top of the queue."),
                ))
                .child(tip(
                    Icon::Pause,
                    tr!("Pause when you like"),
                    tr!("Epic Games, GOG and Amazon Games go on where they stopped, even after closing the app."),
                )),
        )
}

/// A labelled figure of the running element.
fn stat(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(1.))
        .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(label))
        .child(div().text_size(px(14.)).font_weight(theme::W_BOLD).child(value))
}

/// `42.3 MiB/s`.
fn speed_text(mib_s: f64) -> String {
    tr!("{speed} MiB/s", speed = heronite_i18n::decimal(mib_s, 1))
}
