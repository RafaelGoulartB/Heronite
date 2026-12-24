//! What waits in the queue, the updates to put in it, and the history.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::CollectionGame;
use heronite_epic::manager::DmState;
use heronite_epic::queue::{DmElement, DmStatus};
use heronite_i18n::tr;

use super::stage::just_installed;
use super::timing::{clock_in, relative_date, size_bytes, size_text};
use super::{app_of, disk_was_full, failure_reason, meta_line, open_settings, play_key, store_name, DownloadsPage, Games, Overview};
use crate::icons::Icon;
use crate::pages::settings::Section;
use crate::pages::shelf::cover_tile;
use crate::pages::{caption_button, icon_action, status_pill, PageEvent};
use crate::theme;
use crate::ui::controls::{button_sm, card, icon_button_sm, tabs, ButtonKind};
use crate::ui::flip::{flip, Places};
use crate::ui::{icon, tooltip};

const COVER_W: f32 = 40.;
/// Rows of the history shown until it is asked for whole.
const HISTORY_ROWS: usize = 8;

/// The order the queue was drawn in, for its rows to slide to a new one.
#[derive(Default)]
pub(super) struct Waiting {
    order: Vec<String>,
    epoch: u64,
    places: Places,
}

#[derive(Clone)]
struct QueueDrag {
    app: String,
    title: SharedString,
}

struct QueueGhost(SharedString);

impl Render for QueueGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::ui::glass::glass_menu_surface(theme::R_ITEM)
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .font_family(theme::font_body())
            .text_size(px(13.))
            .text_color(theme::text_primary())
            .child(icon(Icon::DragIndicator, px(16.), theme::text_dim()))
            .child(self.0.clone())
    }
}

/// An action every row has, quiet until it is pointed at.
fn quiet_action(id: String, ic: Icon, tip: &'static str) -> Stateful<Div> {
    icon_action(SharedString::from(id), ic, true).bg(theme::ink_a(0.)).tooltip(tooltip(tip))
}

impl DownloadsPage {
    /// A game's cover and name, over `line`; a click opens it in the
    /// Collection when it is there. `list` tells it from the same game's row
    /// in another list.
    fn game_label(
        &self,
        list: &'static str,
        key: String,
        title: SharedString,
        cover: Option<ImageSource>,
        pill: Option<Div>,
        line: String,
        games: &Games,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let there = games.get(&key).is_some();
        let name = div().min_w_0().truncate().text_size(px(14.)).font_weight(theme::W_BOLD).child(title);
        div()
            .id(SharedString::from(format!("dm-{list}-game-{key}")))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(12.))
            .child(cover_tile(cover, None, COVER_W))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(div().flex().items_center().gap(px(8.)).min_w_0().child(name).children(pill))
                    .child(div().truncate().text_size(px(13.)).text_color(theme::text_muted()).child(line)),
            )
            .when(there, |d| {
                d.cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(PageEvent::ShowGame(key.clone()))))
            })
    }

    pub(super) fn render_queue(&mut self, o: &Overview, games: &Games, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let waiting = o.snap.queue.get(1..).filter(|w| !w.is_empty())?;
        let sizes: Vec<f64> = waiting.iter().filter_map(size_bytes).collect();
        let mut meta = Vec::new();
        if !sizes.is_empty() {
            let total = size_text(sizes.iter().sum());
            // Some stores do not say how big an update or a DLC is.
            meta.push(if sizes.len() < waiting.len() { tr!("at least {size}", size = total) } else { total });
        }
        if let Some((start, size)) = o.starts.last().copied().flatten().zip(waiting.last().and_then(size_bytes)) {
            let all = start + (size / (o.speed.max(0.01) * 1024. * 1024.)) as u64;
            meta.push(tr!("all done around {time}", time = clock_in(all)));
        }
        let head = caption_button(
            tr!("Up next \u{b7} {count}", count = waiting.len()),
            // As tall as the buttons of the other captions.
            div()
                .flex()
                .items_center()
                .h(px(theme::BUTTON_H_SM))
                .mx(px(4.))
                .text_size(px(13.))
                .text_color(theme::text_muted())
                .child(meta.join(" \u{b7} ")),
        );
        let running = o.snap.state == DmState::Running;
        let several = waiting.len() > 1;
        if !waiting.iter().map(|e| &e.params.app_name).eq(&self.waiting.order) {
            self.waiting.order = waiting.iter().map(|e| e.params.app_name.clone()).collect();
            self.waiting.epoch += 1;
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, el) in waiting.iter().enumerate() {
            let index = i + 1;
            let app = el.params.app_name.clone();
            let key = play_key(el);
            let title: SharedString = games.title(el).into();
            let cover = self.cover(el, games, COVER_W, window, cx);
            let mut line = meta_line(el);
            if let Some(secs) = o.starts.get(i).copied().flatten().filter(|_| running) {
                line = format!("{line} \u{b7} {}", tr!("starts at {time}", time = clock_in(secs)));
            }
            let (a_top, a_rm, a_drop) = (app.clone(), app.clone(), app.clone());
            let top = (index > 1).then(|| {
                quiet_action(format!("dm-top-{app}"), Icon::ArrowUpward, tr!("Download next")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.svc.update(cx, |s, _| s.move_in_queue_to(&a_top, 1));
                    },
                ))
            });
            let remove = quiet_action(format!("dm-rm-{app}"), Icon::Close, tr!("Remove from the queue")).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.svc.update(cx, |s, _| s.remove_from_queue(&a_rm));
                },
            ));
            let drag = QueueDrag { app: app.clone(), title: title.clone() };
            let row = div()
                .id(SharedString::from(format!("dm-q-{app}")))
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(10.))
                .rounded(px(theme::r_item()))
                .when(several, |d| {
                    d.cursor(CursorStyle::OpenHand)
                        .on_drag(drag, |d, _, _, cx| cx.new(|_| QueueGhost(d.title.clone())))
                        .drag_over::<QueueDrag>(|s, _, _, _| s.bg(theme::accent_alpha(0.1)))
                        .on_drop(cx.listener(move |this, d: &QueueDrag, _, cx| {
                            if d.app != a_drop {
                                this.svc.update(cx, |s, _| s.move_in_queue_to(&d.app, index));
                            }
                        }))
                        .child(icon(Icon::DragIndicator, px(18.), theme::text_dim()))
                })
                .child(self.game_label("queue", key, title, cover, None, line, games, cx))
                .child(div().flex().flex_none().items_center().gap(px(2.)).children(top).child(remove));
            rows.push(flip(format!("dm-slide-{app}"), self.waiting.epoch, &self.waiting.places, row).into_any_element());
        }
        Some(div().child(head).child(card(rows)))
    }

    /// The games with an update, to put in the queue; `None` without one.
    pub(super) fn render_updates(&mut self, o: &Overview, games: &Games, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let mut found: Vec<(&String, &Arc<CollectionGame>)> = o.updates.iter().filter_map(|key| games.get(key).map(|g| (key, g))).collect();
        if found.is_empty() {
            return None;
        }
        found.sort_by_key(|(_, g)| heronite_data::fuzzy::fold(&g.title));
        let apps: Vec<String> = found.iter().map(|(key, _)| app_of(key)).collect();
        let all = icon_button_sm("dm-update-all", ButtonKind::Primary, Icon::Download, tr!("Update all"), true, {
            let svc = self.svc.downgrade();
            move |_, _, cx| {
                svc.update(cx, |s, cx| s.queue_updates_of(apps.clone(), cx)).ok();
            }
        });
        let head = caption_button(format!("{} \u{b7} {}", tr!("Updates"), found.len()), all);
        let rows: Vec<AnyElement> = found
            .into_iter()
            .map(|(key, g)| {
                let chain = games.chains.get(key).cloned().unwrap_or_default();
                let cover = self.art.update(cx, |a, cx| a.cover(key, &chain, COVER_W, window.scale_factor(), cx));
                let runner = key.split_once('_').map_or("", |(runner, _)| runner);
                let app = app_of(key);
                let update = button_sm(SharedString::from(format!("dm-update-{key}")), ButtonKind::Glass, tr!("Update")).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.svc.update(cx, |s, cx| s.queue_updates_of(vec![app.clone()], cx));
                    }),
                );
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .py(px(10.))
                    .child(self.game_label(
                        "updates",
                        key.clone(),
                        g.title.clone().into(),
                        cover,
                        None,
                        store_name(runner).to_owned(),
                        games,
                        cx,
                    ))
                    .child(div().flex_none().child(update))
                    .into_any_element()
            })
            .collect();
        Some(div().child(head).child(card(rows)))
    }

    pub(super) fn render_history(&mut self, o: &Overview, games: &Games, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        // The one on the stage is not said twice.
        let on_stage = just_installed(o, games).map(|e| &e.params.app_name);
        let all: Vec<&DmElement> = o.history(games).into_iter().filter(|e| Some(&e.params.app_name) != on_stage).collect();
        if all.is_empty() {
            return None;
        }
        let failed = all.iter().filter(|e| e.status != Some(DmStatus::Done)).count();
        // Something to choose between, or the choice made before goes.
        let choice = failed > 0 && failed < all.len();
        self.only_failed &= choice;
        let filter = choice.then(|| {
            let items =
                [(false, tr!("All \u{b7} {count}", count = all.len())), (true, tr!("Did not finish \u{b7} {count}", count = failed))];
            let page = cx.entity().downgrade();
            tabs("dm-history", &items, self.only_failed, move |only, _, cx| {
                page.update(cx, |this, cx| {
                    this.only_failed = only;
                    cx.notify();
                })
                .ok();
            })
        });
        // With the filter on, only what it shows.
        let shown: Option<Vec<String>> =
            self.only_failed.then(|| all.iter().filter(|e| e.status != Some(DmStatus::Done)).map(|e| e.params.app_name.clone()).collect());
        let clear = button_sm("dm-clear", ButtonKind::Ghost, tr!("Clear list")).on_click(cx.listener(move |this, _, _, cx| {
            this.svc.update(cx, |s, _| match &shown {
                Some(apps) => apps.iter().for_each(|app| s.clear_finished_item(app)),
                None => s.clear_finished(),
            });
        }));
        let head = caption_button(tr!("History"), div().flex().flex_wrap().items_center().gap(px(8.)).children(filter).child(clear));

        let shown: Vec<&DmElement> = all.into_iter().filter(|e| !self.only_failed || e.status != Some(DmStatus::Done)).collect();
        let count = shown.len();
        // One more row takes no more room than the button for it.
        let first = if self.whole_history || count <= HISTORY_ROWS + 1 { count } else { HISTORY_ROWS };
        let mut rows: Vec<AnyElement> =
            shown.into_iter().take(first).map(|el| self.history_row(el, o, games, window, cx).into_any_element()).collect();
        if first < count {
            let more =
                button_sm("dm-history-all", ButtonKind::Ghost, tr!("Show all {n}", n = count)).on_click(cx.listener(|this, _, _, cx| {
                    this.whole_history = true;
                    cx.notify();
                }));
            rows.push(div().flex().justify_center().py(px(8.)).child(more).into_any_element());
        }
        Some(div().child(head).child(card(rows)))
    }

    fn history_row(&self, el: &DmElement, o: &Overview, games: &Games, window: &Window, cx: &mut Context<Self>) -> Div {
        let app = el.params.app_name.clone();
        let key = play_key(el);
        let title: SharedString = games.title(el).into();
        let cover = self.cover(el, games, COVER_W, window, cx);
        // What went well needs no mark.
        let pill = match el.status {
            Some(DmStatus::Error) => Some(status_pill(tr!("Failed"), theme::danger_text())),
            Some(DmStatus::Abort) => Some(status_pill(tr!("Canceled"), theme::text_muted())),
            _ => None,
        };
        let mut line = format!("{} \u{b7} {}", meta_line(el), relative_date(el.end_time));
        let queued = o.snap.queue.iter().any(|q| q.params.app_name == app);
        let installed = games.get(&key).map(|g| g.installed);
        let action = match el.status {
            Some(DmStatus::Done) if installed == Some(true) => {
                let key = key.clone();
                let play =
                    icon_button_sm(SharedString::from(format!("dm-play-{app}")), ButtonKind::Glass, Icon::PlayArrow, tr!("Play"), true, {
                        let page = cx.entity().downgrade();
                        move |_, _, cx| {
                            page.update(cx, |_, cx| cx.emit(PageEvent::Play(key.clone()))).ok();
                        }
                    });
                Some(play)
            }
            Some(DmStatus::Done) => {
                // Taken off the disk since then.
                if installed == Some(false) {
                    line = format!("{line} \u{b7} {}", tr!("Not installed"));
                }
                None
            }
            Some(DmStatus::Error | DmStatus::Abort) if !queued => {
                let label = if el.status == Some(DmStatus::Error) { tr!("Retry") } else { tr!("Download again") };
                let (svc, retry) = (self.svc.downgrade(), app.clone());
                let again = icon_button_sm(SharedString::from(format!("dm-retry-{app}")), ButtonKind::Glass, Icon::Refresh, label, true, {
                    move |_, _, cx| {
                        svc.update(cx, |s, cx| s.retry(&retry, cx)).ok();
                    }
                });
                Some(again)
            }
            _ => None,
        };
        let forget = quiet_action(format!("dm-clear-{app}"), Icon::Close, tr!("Remove from the list")).on_click(cx.listener(
            move |this, _, _, cx| {
                this.svc.update(cx, |s, _| s.clear_finished_item(&app));
            },
        ));
        let row = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(self.game_label("history", key.clone(), title, cover, pill, line, games, cx))
            .child(div().flex().flex_none().items_center().gap(px(4.)).children(action).child(forget));
        div().flex().flex_col().gap(px(8.)).py(px(10.)).child(row).children(self.failure(el, &key, cx))
    }

    /// Why `el` failed, and what helps when it was the space.
    fn failure(&self, el: &DmElement, key: &str, cx: &mut Context<Self>) -> Option<Div> {
        let error = el.error.as_deref().filter(|_| el.status == Some(DmStatus::Error))?;
        let no_space = disk_was_full(error);
        // legendary's own words are English.
        let reason = if error.contains("available disk space") { tr!("Not enough disk space").to_owned() } else { failure_reason(error) };
        let why = div().line_clamp(2).text_ellipsis().text_size(px(13.)).text_color(theme::danger_text()).child(reason);
        let help = no_space.then(|| {
            div()
                .text_size(px(13.))
                .text_color(theme::text_muted())
                .child(tr!("Free some space on that drive, or install it in another folder."))
        });
        let free = no_space.then(|| {
            button_sm(SharedString::from(format!("dm-space-{key}")), ButtonKind::Glass, tr!("Free up space"))
                .on_click(cx.listener(|_, _, _, cx| open_settings(Section::Storage, cx)))
        });
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                // In line with the names.
                .ml(px(COVER_W + 12.))
                .px(px(12.))
                .py(px(9.))
                .rounded(px(theme::r_item()))
                .bg(theme::danger_fill())
                .child(div().flex().flex_col().flex_grow(1.).flex_basis(px(260.)).min_w_0().gap(px(2.)).child(why).children(help))
                .children(free),
        )
    }
}
