//! Every DLC the account owns for a Steam game, in a drawer.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::steam_dlc::SteamDlc;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_images::ImageRef;

use super::art_images::{picture, DialogImages};
use super::{DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::services::steam_library::dlc::cached;
use crate::services::steam_library::SteamLibraryEvent;
use crate::theme;
use crate::ui::controls::{button, close_button, dialog_title, kicker, tabs, ButtonKind};
use crate::ui::dialog::{drawer, DrawerProps};
use crate::ui::dlc::{count_label, picture_chain, row, PICTURE};
use crate::ui::fields::{new_input, search_box};
use crate::ui::icon;

/// From this many on, the list has a search and a filter.
const SEARCH_FROM: usize = 6;
/// Rows drawn at first, and added by "Show more".
const STEP: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Installed,
    Missing,
}

pub struct SteamDlcDialog {
    paths: DataPaths,
    app_id: String,
    game: SharedString,
    game_installed: bool,
    items: Arc<Vec<SteamDlc>>,
    images: Entity<DialogImages>,
    cover: Vec<ImageRef>,
    search: Entity<InputState>,
    filter: Filter,
    limit: usize,
    open_steam: Rc<dyn Fn(&mut App)>,
}

impl EventEmitter<DialogEvent> for SteamDlcDialog {}

impl SteamDlcDialog {
    #[allow(clippy::too_many_arguments, reason = "what the game page knows of the game")]
    pub fn new(
        ctx: DialogCtx,
        app_id: String,
        game: SharedString,
        game_installed: bool,
        items: Arc<Vec<SteamDlc>>,
        cover: Vec<ImageRef>,
        open_steam: Rc<dyn Fn(&mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let images = cx.new(|cx| DialogImages::new(&ctx, cx));
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        let search = new_input(window, cx, "", tr!("Search DLC"));
        cx.subscribe(&search, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.limit = STEP;
                cx.notify();
            }
        })
        .detach();
        if let Some(steam) = crate::services::steam_library_started(cx) {
            cx.subscribe(&steam, |this: &mut Self, _, ev: &SteamLibraryEvent, cx| {
                if matches!(ev, SteamLibraryEvent::Dlc) {
                    this.reload(cx);
                }
            })
            .detach();
            steam.update(cx, |s, cx| s.refresh_dlc(&app_id, cx));
        }
        Self {
            paths: ctx.data_paths,
            app_id,
            game,
            game_installed,
            items,
            images,
            cover,
            search,
            filter: Filter::All,
            limit: STEP,
            open_steam,
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let (paths, app_id, game, installed) = (self.paths.clone(), self.app_id.clone(), self.game.clone(), self.game_installed);
        cx.spawn(async move |this, cx| {
            let items = cx.background_spawn(async move { cached(&paths, &app_id, &game, installed) }).await;
            this.update(cx, |this, cx| {
                this.items = Arc::new(items);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn header(&mut self, cx: &mut Context<Self>) -> Div {
        let chain = self.cover.clone();
        let src = if chain.is_empty() { None } else { self.images.update(cx, |im, _| im.get("dlc-cover", chain, 104., 140.)) };
        let cover = picture(src).w(px(52.)).h(px(70.)).flex_none().rounded(px(10.)).border_1().border_color(theme::ink_a(0.10));
        let line = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(cover)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(kicker(tr!("DLC")))
                    .child(dialog_title(self.game.clone()).truncate())
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(count_label(&self.items, self.game_installed))),
            )
            .child(
                div().self_start().child(close_button("steam-dlc-close").on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close)))),
            );
        let mut header = div().flex().flex_col().gap(px(14.)).px(px(20.)).pt(px(20.)).pb(px(4.)).child(line);
        if self.items.len() >= SEARCH_FROM {
            let mut tools = div().flex().flex_wrap().items_center().gap(px(10.)).child(search_box(&self.search));
            if self.game_installed {
                let total = self.items.len();
                let there = self.items.iter().filter(|d| d.in_game()).count();
                let picks = [
                    (Filter::All, tr!("All {n}", n = total)),
                    (Filter::Installed, tr!("Installed {n}", n = there)),
                    (Filter::Missing, tr!("Not installed {n}", n = total - there)),
                ];
                let this = cx.entity().downgrade();
                tools = tools.child(tabs("steam-dlc-filter", &picks, self.filter, move |filter, _, cx| {
                    this.update(cx, |this, cx| {
                        (this.filter, this.limit) = (filter, STEP);
                        cx.notify();
                    })
                    .ok();
                }));
            }
            header = header.child(tools);
        }
        header
    }

    fn list(&mut self, cx: &mut Context<Self>) -> Div {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let (items, filter) = (self.items.clone(), self.filter);
        let found: Vec<&SteamDlc> = items
            .iter()
            .filter(|d| match filter {
                Filter::All => true,
                Filter::Installed => d.in_game(),
                Filter::Missing => !d.in_game(),
            })
            .filter(|d| query.is_empty() || d.name.to_lowercase().contains(&query))
            .collect();
        if found.is_empty() {
            return div().py(px(16.)).text_size(px(13.)).text_color(theme::text_muted()).child(tr!("No DLC found."));
        }
        let mut list = div()
            .flex()
            .flex_col()
            .px(px(16.))
            .rounded(px(theme::R_ITEM))
            .border_1()
            .border_color(theme::ink_a(0.08))
            .bg(theme::ink_a(0.03));
        for (i, d) in found.iter().take(self.limit).enumerate() {
            let chain = picture_chain(d);
            let src = (!chain.is_empty())
                .then(|| self.images.update(cx, |im, _| im.get(&format!("dlc:{}", d.app_id), chain, PICTURE.0, PICTURE.1)))
                .flatten();
            list = list.child(
                row(d, &self.game, self.game_installed, src)
                    .py(px(9.))
                    .when(i > 0, |r| r.border_t_1().border_color(theme::row_separator())),
            );
        }
        let more = found.len().saturating_sub(self.limit);
        div().flex().flex_col().gap(px(12.)).child(list).when(more > 0, |d| {
            d.child(div().flex().justify_center().child(button("steam-dlc-more", ButtonKind::Glass, tr!("Show more")).on_click(
                cx.listener(|this, _, _, cx| {
                    this.limit += STEP;
                    cx.notify();
                }),
            )))
        })
    }
}

impl Render for SteamDlcDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.update(cx, |im, _| im.frame(window));
        let header = self.header(cx);
        let body = self.list(cx);
        let open_steam = self.open_steam.clone();
        let footer = div()
            .flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("steam-dlc-properties")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .text_color(theme::accent())
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme::accent_overlay()))
                    .child(tr!("Manage in Steam"))
                    .child(icon(Icon::OpenInNew, px(14.), theme::accent()))
                    .on_click(move |_, _, cx| open_steam(cx)),
            )
            .child(
                button("steam-dlc-done", ButtonKind::Primary, tr!("Done")).on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))),
            );
        let entity = cx.entity().downgrade();
        drawer(
            DrawerProps { id: "steam-dlc".into(), width: 580. },
            header.into_any_element(),
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}
