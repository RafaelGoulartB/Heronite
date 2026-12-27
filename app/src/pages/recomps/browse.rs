//! The catalogue: the search, the filters and a grid of covers.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::fuzzy::fold;
use heronite_i18n::{tr, trn};
use heronite_recomp::catalog::consoles;
use heronite_recomp::{console_name, console_short, Installed, Os, Recomp};

use super::{render, Open, RecompsPage, Shown, Sort, View};
use crate::icons::Icon;
use crate::pages::shelf::fit;
use crate::pages::{caption_with, side_nav, PageEvent};
use crate::theme;
use crate::ui::controls::{button, error_box, icon_button, icon_button_sm, inline_switch, ButtonKind};
use crate::ui::fields::{search_box, search_box_with, select_field};
use crate::ui::heading::empty_state;
use crate::ui::{icon, scroll_of, tooltip};

/// The narrowest cover; they grow to fill the row.
const TILE_MIN: f32 = 132.;
/// The width a cover is asked for: the widest it gets, so resizing the window loads nothing again.
const TILE_ART: f32 = 176.;
const GAP: f32 = 16.;
/// The two lines under a cover.
const TEXT_H: f32 = 48.;
/// What is above the grid is at most this tall: rows this far up are drawn too.
const ABOVE: f32 = 420.;

/// Height of a cover `w` wide.
fn cover_h(w: f32) -> f32 {
    (w * 1.5).round()
}

/// A recomp whose cover did not load is told by its name.
pub(super) fn poster(src: Option<ImageSource>, name: &str, w: f32) -> Div {
    let radius = px(theme::r_item());
    let tile = div().relative().flex_none().w(px(w)).h(px(cover_h(w))).rounded(radius).overflow_hidden().bg(theme::ink_a(0.07));
    match src {
        Some(src) => tile.child(img(src).size_full().object_fit(ObjectFit::Cover).rounded(radius)),
        None => tile.flex().items_center().justify_center().p(px(10.)).child(
            div()
                .w_full()
                .text_center()
                .text_size(px(13.))
                .line_height(px(18.))
                .font_weight(theme::W_BOLD)
                .text_color(theme::text_muted())
                .child(name.to_string()),
        ),
    }
}

/// A word over a cover.
fn badge(text: impl Into<SharedString>, strong: bool) -> Div {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .text_size(px(11.))
        .font_weight(theme::W_BOLD)
        .map(|d| match strong {
            true => d.bg(theme::accent_fill()).text_color(theme::on_accent()),
            false => d.bg(theme::black_a(0.72)).text_color(white()),
        })
        .child(text.into())
}

fn tile_id(key: &str) -> SharedString {
    format!("recomp-{key}").into()
}

/// The round button in a cover's corner, as the Collection's cards have it. The cover under it
/// opens the recomp: stop the click there.
fn corner_button(id: String, ic: Icon, tip: &'static str) -> Stateful<Div> {
    let (fill, hover, color) = match ic {
        Icon::PlayArrow => (theme::play_fill(), theme::play_fill_hover(), theme::play_text()),
        _ => (theme::accent_fill(), theme::accent(), theme::on_accent()),
    };
    let shadow =
        BoxShadow { color: theme::black_a(0.35), offset: point(px(0.), px(1.)), blur_radius: px(4.), spread_radius: px(0.), inset: false };
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .justify_center()
        .size(px(30.))
        .rounded_full()
        .bg(fill)
        .shadow(vec![shadow])
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .tooltip(tooltip(tip))
        .child(icon(ic, px(17.), color))
}

impl RecompsPage {
    pub(super) fn render_browse_header(&self, cx: &mut Context<Self>) -> Div {
        let loading = self.svc.read(cx).loading();
        let refresh = icon_button_sm(
            "recomps-refresh",
            ButtonKind::Glass,
            Icon::Refresh,
            if loading { tr!("Reading\u{2026}") } else { tr!("Refresh") },
            !loading,
            cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.refresh(cx))),
        );
        let lead = tr!("Console games rebuilt by fans to run natively on a PC. You bring your own copy of each game.");
        side_nav::header(Icon::TravelExplore, tr!("Browse recomps"), [], lead, Some(refresh.into_any_element()))
    }

    pub(super) fn render_browse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let updates = self.render_updates(cx);
        let offer = self.render_offer(cx);
        let page = div().flex().flex_col().children(updates).children(offer);
        let Some(shown) = self.shown_recomps(cx) else { return page.child(self.render_reading()) };
        let (catalog, recomps) = (shown.catalog.clone(), shown.recomps.clone());
        if catalog.recomps.is_empty() {
            return page.child(self.render_no_list(cx));
        }
        let filters = self.render_filters(window, cx);
        let count = trn!(recomps.len(), "{n} recomp", "{n} recomps");
        let page = page.child(filters);
        if recomps.is_empty() {
            let clear = button("recomps-clear", ButtonKind::Glass, tr!("Clear the search")).on_click(cx.listener(|this, _, window, cx| {
                this.search.update(cx, |s, cx| s.set_value("", window, cx));
                this.set_filter(|f| *f = super::Filter { sort: f.sort, ..Default::default() }, cx);
            }));
            let text = tr!("No recomp fits the search and the filters.");
            return page.child(empty_state(Icon::FaSearch, tr!("Nothing found"), text).mt(px(16.)).child(clear.mt(px(8.))));
        }
        let from = tr!("From RecompLauncher and Quiver");
        let from = div().text_size(px(12.)).text_color(theme::text_dim()).px(px(6.)).child(from);
        page.child(caption_with(count, from)).child(self.render_grid(&catalog.recomps, &recomps, window, cx))
    }

    /// No catalogue could be read, now or before.
    fn render_no_list(&self, cx: &mut Context<Self>) -> Div {
        let svc = self.svc.read(cx);
        let loading = svc.loading();
        let why: Vec<Div> = svc.problems().iter().map(|(_, why)| error_box(why.clone()).mt(px(12.))).collect();
        let retry = icon_button_sm(
            "recomps-retry",
            ButtonKind::Glass,
            Icon::Refresh,
            if loading { tr!("Reading\u{2026}") } else { tr!("Try again") },
            !loading,
            cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.refresh(cx))),
        );
        div().flex().flex_col().children(why).child(div().flex().mt(px(14.)).child(retry))
    }

    /// The search, with a button that empties it once something is typed.
    fn render_search(&self, cx: &mut Context<Self>) -> Div {
        if self.search.read(cx).value().is_empty() {
            return search_box(&self.search);
        }
        let clear = icon_button("recomps-search-clear", Icon::Close, 14., true).tooltip(tooltip(tr!("Clear the search")));
        let clear = clear.on_click(cx.listener(|this, _, window, cx| {
            this.search.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
            this.set_filter(|f| f.query.clear(), cx);
        }));
        search_box_with(&self.search, clear.into_any_element())
    }

    fn render_filters(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let catalog = self.svc.read(cx).catalog().cloned();
        let mut ids: Vec<String> = catalog.iter().flat_map(|c| &c.recomps).map(|r| r.console.clone()).collect();
        ids.sort_by_key(|id| consoles::order(id));
        ids.dedup();
        let picked = self.filter.console.clone();
        let mut options: Vec<(SharedString, bool)> = vec![(tr!("Every console").into(), picked.is_none())];
        options.extend(ids.iter().map(|id| (console_name(id).into(), picked.as_ref() == Some(id))));
        let console = select_field(
            "recomps-console",
            None,
            picked.as_deref().map_or(tr!("Every console"), console_name),
            false,
            self.open == Some(Open::Consoles),
            options,
            cx,
            |this, _, cx| this.toggle(Open::Consoles, cx),
            move |this, i, _, cx| {
                this.open = None;
                let id = i.checked_sub(1).and_then(|i| ids.get(i)).cloned();
                this.set_filter(|f| f.console = id, cx);
            },
        );
        let sort = select_field(
            "recomps-sort",
            None,
            self.filter.sort.label(),
            false,
            self.open == Some(Open::Sort),
            Sort::ALL.map(|s| (s.label().into(), s == self.filter.sort)).into(),
            cx,
            |this, _, cx| this.toggle(Open::Sort, cx),
            |this, i, _, cx| {
                this.open = None;
                this.set_filter(|f| f.sort = Sort::ALL[i.min(2)], cx);
            },
        );
        let narrow = side_nav::content_width(window) < 640.;
        let selects = div()
            .flex()
            .gap(px(10.))
            .when(narrow, |d| d.w_full())
            .child(div().when_else(narrow, |d| d.flex_1().min_w_0(), |d| d.w(px(190.))).child(console))
            .child(div().when_else(narrow, |d| d.flex_1().min_w_0(), |d| d.w(px(180.))).child(sort));
        // Only where the Windows ones are listed too.
        let native = crate::services::recomps::wine().then(|| {
            let on = self.filter.native;
            div().flex().child(
                inline_switch("recomps-native", on, tr!("Only with a Linux version"))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_filter(|f| f.native = !on, cx))),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .mt(px(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(div().flex_grow(1.).flex_basis(px(240.)).min_w_0().child(self.render_search(cx)))
                    .child(selects),
            )
            .children(native)
    }

    pub(super) fn toggle(&mut self, what: Open, cx: &mut Context<Self>) {
        self.open = if self.open == Some(what) { None } else { Some(what) };
        cx.notify();
    }

    /// The covers of `shown` (positions in `list`). Only the rows in sight are built: the list has
    /// thousands.
    fn render_grid(&mut self, list: &[Recomp], shown: &[usize], window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (per_row, w) = fit(side_nav::content_width(window), TILE_MIN, GAP);
        let row_h = cover_h(w) + TEXT_H + GAP;
        let rows = shown.len().div_ceil(per_row);
        let scroll = scroll_of(render::LIST_SCROLL, cx);
        let top = -f32::from(scroll.offset().y);
        let height = f32::from(crate::ui::content_size(window).height);
        let first = (((top - ABOVE) / row_h).floor().max(0.) as usize).min(rows);
        let last = (((top + height) / row_h).ceil() as usize + 1).clamp(first, rows);
        let scale = window.scale_factor();
        let mut grid = div().flex().flex_col().child(div().h(px(first as f32 * row_h)));
        for row in first..last {
            let mut line = div().flex().h(px(row_h)).gap(px(GAP));
            for &i in shown.iter().skip(row * per_row).take(per_row) {
                line = line.child(self.render_tile(&list[i], w, scale, cx));
            }
            grid = grid.child(line);
        }
        grid.child(div().h(px((rows - last) as f32 * row_h)))
    }

    fn render_tile(&mut self, r: &Recomp, w: f32, scale: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let src = self.covers.get(Some(&r.cover), TILE_ART, cover_h(TILE_ART), scale);
        let svc = self.svc.read(cx);
        let installed = svc.installed_of(r).cloned();
        let has_update = installed.as_ref().is_some_and(|i| svc.update_of(&i.app_name).is_some());
        let running = svc.job_of(r).filter(|j| j.running()).map(|j| j.fraction());
        let here = installed.as_ref().map(|_| {
            let mark = div().flex().items_center().justify_center().size(px(20.)).rounded_full().bg(theme::black_a(0.72));
            mark.child(icon(Icon::Check, px(14.), theme::rgb_a(148, 241, 171, 1.)))
        });
        let platform = console_short(&r.console).map(|name| badge(name, false));
        let corner = match running {
            Some(done) => {
                let text = done.map_or_else(|| "\u{2026}".to_string(), |f| format!("{}%", (f * 100.).round() as u32));
                Some(badge(text, true).into_any_element())
            }
            None => self.tile_button(r, installed.as_ref(), has_update, cx),
        };
        let foreign = Os::THIS == Os::Linux && !r.builds.iter().any(|b| b.os == Os::Linux);
        let system = foreign.then(|| match r.builds.is_empty() {
            true => badge(tr!("No download"), false),
            false => badge("Windows", false),
        });
        let key = r.key();
        // The console is on the cover: the line under the name has the game, when it is another.
        let told = r.game.is_empty() || fold(&r.name) == fold(&r.game);
        let line = if told { console_name(&r.console).to_string() } else { r.game.clone() };
        div()
            .id(tile_id(&key))
            .group(tile_id(&key))
            .flex()
            .flex_col()
            .flex_none()
            .w(px(w))
            .cursor_pointer()
            .hover(|s| s.opacity(0.88))
            .tooltip(tooltip(format!("{} \u{b7} {}", r.name, r.game)))
            .on_click(cx.listener(move |this, _, _, cx| this.go(View::Recomp(key.clone()), cx)))
            .child(
                poster(src, &r.name, w)
                    .children(platform.map(|b| b.absolute().top(px(8.)).left(px(8.))))
                    .children(here.map(|b| b.absolute().top(px(8.)).right(px(8.))))
                    .children(system.map(|b| b.absolute().bottom(px(8.)).left(px(8.))))
                    .children(corner.map(|b| div().absolute().bottom(px(8.)).right(px(8.)).child(b))),
            )
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(13.5))
                    .line_height(px(18.))
                    .truncate()
                    .text_color(theme::text_primary())
                    .font_weight(theme::W_500)
                    .child(r.name.clone()),
            )
            .child(div().text_size(px(12.)).line_height(px(17.)).truncate().text_color(theme::text_muted()).child(line))
    }

    /// What can be done with a recomp right from its cover: install it, update it or play it.
    fn tile_button(&self, r: &Recomp, installed: Option<&Installed>, has_update: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = format!("recomp-do-{}", r.key());
        Some(
            match installed {
                Some(i) if has_update => {
                    let app = i.app_name.clone();
                    let update = cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.update(&app, cx);
                    });
                    corner_button(id, Icon::Update, tr!("Update")).on_click(update)
                }
                Some(i) if i.broken => return None,
                Some(i) => {
                    let game = i.game_key();
                    let play = cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(PageEvent::Play(game.clone()));
                    });
                    corner_button(id, Icon::PlayArrow, tr!("Play")).on_click(play)
                }
                None => {
                    let (recomp, build) = (r.clone(), Self::best_build(r)?.clone());
                    let install = cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.install(&recomp, &build, cx);
                    });
                    // Only under the pointer: most of the list can be installed.
                    corner_button(id, Icon::Download, tr!("Install"))
                        .on_click(install)
                        .invisible()
                        .group_hover(tile_id(&r.key()), |s| s.visible())
                }
            }
            .into_any_element(),
        )
    }

    /// The way back from a recomp to the list, where it was left.
    pub(super) fn render_back(&self, cx: &mut Context<Self>) -> Div {
        div().flex().child(
            div()
                .id("recomps-back")
                .flex()
                .items_center()
                .gap(px(4.))
                .py(px(6.))
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(theme::accent())
                .hover(|s| s.text_color(theme::text_bright()))
                .child(icon(Icon::ChevronLeft, px(16.), theme::accent()))
                .child(tr!("All recomps"))
                .on_click(cx.listener(|this, _, _, cx| this.go(View::Browse, cx))),
        )
    }
}

impl Shown {
    /// The first `n` recomps, for console mode's list.
    pub(super) fn first(&self, n: usize) -> impl Iterator<Item = &Recomp> {
        self.recomps.iter().take(n).map(|&i| &self.catalog.recomps[i])
    }
}
