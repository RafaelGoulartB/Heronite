use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::manager::{DmState, Snapshot};
use heronite_epic::queue::{DmElement, DmStatus};
use heronite_i18n::tr;

use super::{can_delete, date_text, failure_reason, meta_line, progress_text, starts_over, DownloadsPage, Games};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row};
use crate::console::sheet::{Sheet, SheetEvent};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::services::widgets::progress_bar;
use crate::theme;

fn status_text(el: &DmElement) -> String {
    let what = match el.status {
        Some(DmStatus::Done) => tr!("Done"),
        Some(DmStatus::Error) => tr!("Failed"),
        Some(DmStatus::Abort) => tr!("Stopped"),
        Some(DmStatus::Paused) => tr!("Paused"),
        None => tr!("Finished"),
    };
    let mut text = format!("{what} \u{b7} {}", date_text(el.end_time));
    if let Some(why) = el.error.as_deref().filter(|_| el.status == Some(DmStatus::Error)) {
        text.push_str(" \u{b7} ");
        text.push_str(&failure_reason(why));
    }
    text
}

impl DownloadsPage {
    /// The queue and its history, without the games hidden since.
    fn console_snapshot(&self, cx: &mut Context<Self>) -> (Snapshot, Games) {
        let (o, games) = self.read(cx);
        let mut finished: Vec<DmElement> = o.history(&games).into_iter().cloned().collect();
        finished.reverse();
        (Snapshot { finished, ..o.snap }, games)
    }

    fn console_rows(&self, snap: &Snapshot, games: &Games) -> Vec<Row> {
        let mut rows = Vec::new();
        if !snap.queue.is_empty() {
            let running = snap.state == DmState::Running;
            rows.push(Row::action("pause", if running { tr!("Pause") } else { tr!("Resume") }).icon(if running {
                Icon::Pause
            } else {
                Icon::PlayArrow
            }));
            rows.push(Row::action("stop", tr!("Stop installing\u{2026}")).icon(Icon::Stop).danger());
        }
        let waiting: Vec<&DmElement> = snap.queue.iter().skip(1).collect();
        if !waiting.is_empty() {
            rows.push(Row::header(tr!("Queued \u{b7} {count}", count = waiting.len())));
            for el in waiting {
                rows.push(
                    Row::action(SharedString::from(format!("q:{}", el.params.app_name)), games.title(el))
                        .desc(meta_line(el))
                        .icon(Icon::Download),
                );
            }
        }
        if !snap.finished.is_empty() {
            rows.push(Row::header(tr!("Completed \u{b7} {count}", count = snap.finished.len())));
            for el in snap.finished.iter().rev() {
                rows.push(Row::info(SharedString::from(format!("f:{}", el.params.app_name)), games.title(el), status_text(el)));
            }
            rows.push(Row::action("clear", tr!("Clear the list")).icon(Icon::DeleteOutline));
        }
        rows
    }

    fn open_sheet(
        &mut self,
        title: String,
        message: Option<String>,
        rows: Vec<Row>,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &str, &mut Context<Self>) + 'static,
    ) {
        let sheet = cx.new(|_| Sheet::new(title, message, rows));
        let sub = cx.subscribe(&sheet, move |this, _, ev: &SheetEvent, cx| {
            let SheetEvent::Activate(id) = ev;
            this.layer.close();
            on(this, id, cx);
            cx.notify();
        });
        self.stop_sheet = None;
        self.layer.open(&sheet, sub);
    }

    fn console_activate(&mut self, id: &str, snap: &Snapshot, games: &Games, cx: &mut Context<Self>) {
        match id {
            "pause" => self.svc.update(cx, |s, _| if s.is_running() { s.pause() } else { s.resume() }),
            "stop" => {
                let Some(cur) = snap.queue.first() else { return };
                let keep = if starts_over(cur).is_some() { tr!("Stop") } else { tr!("Stop, keep the downloaded files") };
                let mut rows = vec![Row::action("keep-going", tr!("Keep installing")), Row::action("stop-keep", keep)];
                if can_delete(cur) {
                    rows.push(Row::action("stop-delete", tr!("Stop and delete the files")).danger());
                }
                let app = cur.params.app_name.clone();
                let asked = Some(app.clone());
                let over = starts_over(cur).map(|store| tr!("A download from {store} keeps no files: it starts over next time.", store));
                self.open_sheet(tr!("Stop installing {title}?", title = games.title(cur)), over, rows, cx, move |this, id, cx| match id {
                    "stop-keep" => this.svc.update(cx, |s, _| s.cancel_current(&app, false)),
                    "stop-delete" => this.svc.update(cx, |s, _| s.cancel_current(&app, true)),
                    _ => {}
                });
                self.stop_sheet = asked;
            }
            "clear" => self.svc.update(cx, |s, _| s.clear_finished()),
            id if id.starts_with("q:") => {
                let app = id[2..].to_string();
                let title = snap.queue.iter().find(|e| e.params.app_name == app).map(|e| games.title(e)).unwrap_or_default();
                let rows = vec![
                    Row::action("up", tr!("Move up")).icon(crate::icons::Icon::FaChevronUp),
                    Row::action("down", tr!("Move down")).icon(crate::icons::Icon::FaChevronDown),
                    Row::action("remove", tr!("Remove from the queue")).icon(Icon::Close).danger(),
                ];
                self.open_sheet(title, None, rows, cx, move |this, id, cx| match id {
                    "up" => this.svc.update(cx, |s, _| s.move_in_queue(&app, true)),
                    "down" => this.svc.update(cx, |s, _| s.move_in_queue(&app, false)),
                    "remove" => this.svc.update(cx, |s, _| s.remove_from_queue(&app)),
                    _ => {}
                });
            }
            id if id.starts_with("f:") => {
                let app = id[2..].to_string();
                let Some(el) = snap.finished.iter().find(|e| e.params.app_name == app) else { return };
                let failed = el.status == Some(DmStatus::Error);
                let mut rows = Vec::new();
                if failed && !snap.queue.iter().any(|q| q.params.app_name == app) {
                    rows.push(Row::action("retry", tr!("Retry")).icon(Icon::Replay));
                }
                rows.push(Row::action("forget", tr!("Remove from the list")).icon(Icon::Close));
                let reason = el.error.as_deref().filter(|_| failed).map(failure_reason);
                self.open_sheet(games.title(el), reason, rows, cx, move |this, id, cx| match id {
                    "retry" => this.svc.update(cx, |s, cx| s.retry(&app, cx)),
                    "forget" => this.svc.update(cx, |s, _| s.clear_finished_item(&app)),
                    _ => {}
                });
            }
            _ => {}
        }
    }

    pub(super) fn render_console(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = kit::scale();
        self.art.update(cx, |a, _| a.trim(window));
        let (snap, games) = self.console_snapshot(cx);
        let svc = self.svc.read(cx);
        let progress = snap.current.as_ref().and_then(|(app, _)| svc.progress_of(app).cloned());
        let offline = svc.paused_offline();
        let rows = self.console_rows(&snap, &games);
        // The game it asks about ended meanwhile.
        if self.stop_sheet.as_ref().is_some_and(|app| snap.queue.first().is_none_or(|e| e.params.app_name != *app)) {
            self.stop_sheet = None;
            self.layer.close();
        }

        let now = snap.queue.first().map(|cur| {
            let cover = self.cover(cur, &games, 96. * s, window, cx);
            let running = snap.state == DmState::Running;
            let percent = progress.as_ref().map(|p| p.percent as f32);
            let status = match snap.state {
                DmState::Running => tr!("Downloading"),
                DmState::Paused if offline => tr!("Waiting for the connection"),
                DmState::Paused => tr!("Paused"),
                DmState::Idle => tr!("Waiting"),
            };
            div()
                .flex()
                .items_center()
                .gap(u(24.))
                .p(u(22.))
                .rounded(u(18.))
                .bg(theme::black_a(0.3))
                .border_1()
                .border_color(theme::white_a(0.08))
                .child(crate::services::widgets::cover_box(cover, f32::from(u(96.)), f32::from(u(128.))))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(u(10.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(u(14.))
                                .child(kit::title(games.title(cur), 30.))
                                .child(kit::badge(status, if running { theme::console_btn_a() } else { theme::accent() })),
                        )
                        .child(div().text_size(u(15.)).text_color(theme::text_muted()).child(meta_line(cur)))
                        .child(progress_bar(percent, f32::from(u(10.)), if running { theme::success() } else { theme::accent() }))
                        .child(div().text_size(u(15.)).text_color(theme::text_muted()).child(match &progress {
                            Some(p) => progress_text(p),
                            None if running => tr!("Starting\u{2026}").to_string(),
                            None => tr!("Resume (A on \u{201c}Resume\u{201d}) to continue").to_string(),
                        })),
                )
        });

        let body: AnyElement = if rows.is_empty() {
            kit::empty(Icon::Download, tr!("Nothing to download"), tr!("Install a game from its page and it shows up here."))
                .into_any_element()
        } else {
            self.console_list.render("console-downloads", &rows, !self.layer.is_open()).flex_1().min_h_0().into_any_element()
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(u(76.))
                    .px(u(46.))
                    .child(kit::wordmark(tr!("DOWNLOADS")))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(u(18.))
                    .px(u(46.))
                    .pb(u(16.))
                    .children(now)
                    .child(div().w(u(860.)).max_w_full().flex().flex_col().flex_1().min_h_0().child(body)),
            )
            .children(self.layer.view())
            .into_any_element()
    }
}

impl PadTarget for DownloadsPage {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let (snap, games) = self.console_snapshot(cx);
        let rows = self.console_rows(&snap, &games);
        let used = match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => {
                self.console_activate(&id, &snap, &games, cx);
                true
            }
            Outcome::Ignored => false,
            _ => true,
        };
        cx.notify();
        used
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        vec![hint(Btn::A, tr!("Select"))]
    }
}
