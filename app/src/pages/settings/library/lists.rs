//! The favourites and the hidden games as covers, and the pictures and names
//! the library has for them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::base::input::InputEvent;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{config_games, fuzzy, Library};
use heronite_i18n::{tr, trn};
use heronite_images::ImageRef;

use super::{Entries, List, State};
use crate::icons::Icon;
use crate::images::ArtChains;
use crate::pages::settings::{column_w, SettingsPage};
use crate::pages::shelf::{cover_tile, fit, GameArt};
use crate::pages::{PageCtx, PageEvent};
use crate::theme;
use crate::ui::controls::{action_button, help_text, ButtonKind};
use crate::ui::fields::{new_input, search_box};
use crate::ui::{icon, tooltip};

/// Covers a long list starts with, and how many "Show more" adds.
pub(super) const FIRST: usize = 48;
const MORE: usize = 96;
/// A list shorter than this is found at a glance: no search above it.
const SEARCH_FROM: usize = 12;
/// The narrowest cover of the grid; they grow to fill the row.
const TILE_MIN: f32 = 106.;
/// The width covers are asked for: the grid's widest, so that resizing the
/// window loads nothing again.
const TILE_ART: f32 = 136.;
const GAP: f32 = 16.;

/// A listed game as the library has it.
pub(super) struct Known {
    pub key: String,
    title: String,
    store: &'static str,
    chain: Vec<ImageRef>,
}

/// A game of a list on screen.
#[derive(Debug, PartialEq)]
pub(super) struct Listed {
    pub app: String,
    pub title: String,
    folded: String,
    /// False once taken out: it stays in place until the tab is left.
    pub on: bool,
}

/// The games of a list by name, with the ones just taken out of it.
fn listed<'a>(
    entries: impl Iterator<Item = &'a (String, String)>,
    taken_out: impl Iterator<Item = (&'a String, &'a String)>,
    name: impl Fn(&str) -> Option<String>,
) -> Vec<Listed> {
    let mut seen = HashSet::new();
    let all = entries.map(|(app, title)| (app, title, true)).chain(taken_out.map(|(app, title)| (app, title, false)));
    let mut out: Vec<Listed> = all
        .filter(|(app, ..)| seen.insert(app.as_str()))
        .map(|(app, title, on)| {
            let title = name(app).unwrap_or_else(|| if title.is_empty() { app.clone() } else { title.clone() });
            Listed { app: app.clone(), folded: fuzzy::fold(&title), title, on }
        })
        .collect();
    out.sort_by(|a, b| a.folded.cmp(&b.folded).then_with(|| a.app.cmp(&b.app)));
    out
}

/// What the library has for the apps `wanted`, the hidden games included.
fn read_known(ctx: &PageCtx, wanted: HashSet<String>) -> HashMap<String, Known> {
    let lib = match Library::load_with(&ctx.data_paths, true) {
        Ok(lib) => Arc::new(lib),
        Err(err) => {
            log::warn!("covers of the listed games: {err:#}");
            return HashMap::new();
        }
    };
    let chains = ArtChains::new(lib.clone());
    let mut known = HashMap::new();
    for g in lib.games.iter().filter(|g| wanted.contains(&g.app_name)) {
        known.entry(g.app_name.clone()).or_insert_with(|| Known {
            key: g.key.clone(),
            title: g.title.clone(),
            store: g.source_label,
            chain: chains.cover(&g.key),
        });
    }
    known
}

impl State {
    fn entries(&self, which: List) -> &Entries {
        match which {
            List::Hidden => &self.snap.hidden,
            List::Favourites => &self.snap.favourites,
            List::Recent => &self.snap.recent,
        }
    }

    /// Orders the lists again after they, or the names of their games, changed.
    pub(super) fn relist(&mut self) {
        let of = |which: List| {
            let out = self.taken_out.iter().filter(move |t| t.0 == which).map(|(_, app, title)| (app, title));
            listed(self.entries(which).iter(), out, |app| self.known.get(app).map(|k| k.title.clone()))
        };
        let (favourites, hidden) = (of(List::Favourites), of(List::Hidden));
        self.favourites = favourites;
        self.hidden = hidden;
    }

    /// Finds the names and pictures of the listed games not looked up yet,
    /// off the UI thread.
    pub(super) fn look_up(&mut self, ctx: &PageCtx, cx: &mut Context<SettingsPage>) {
        let listed = [&self.snap.favourites, &self.snap.hidden, &self.snap.tray].into_iter().flatten();
        let wanted: HashSet<String> = listed.map(|(app, _)| app).filter(|app| !self.looked_up.contains(*app)).cloned().collect();
        if wanted.is_empty() {
            return;
        }
        self.looked_up.extend(wanted.iter().cloned());
        let ctx = ctx.clone();
        cx.spawn(async move |this, cx| {
            let known = cx.background_spawn(async move { read_known(&ctx, wanted) }).await;
            this.update(cx, |this, cx| {
                this.library.known.extend(known);
                this.library.relist();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl SettingsPage {
    /// Takes a game out of a list or puts it back: at once on screen, then
    /// in the file.
    fn library_switch(&mut self, which: List, app: String, on: bool, cx: &mut Context<Self>) {
        let l = &mut self.library;
        let entries = if which == List::Hidden { &mut l.snap.hidden } else { &mut l.snap.favourites };
        let title = if on {
            let Some(at) = l.taken_out.iter().position(|(w, a, _)| *w == which && *a == app) else { return };
            let (_, _, title) = l.taken_out.remove(at);
            entries.push((app.clone(), title.clone()));
            title
        } else {
            let Some(at) = entries.iter().position(|(a, _)| *a == app) else { return };
            let (_, title) = entries.remove(at);
            l.taken_out.push((which, app.clone(), title.clone()));
            title
        };
        l.relist();
        self.library_job(
            Box::new(move |data_paths, _| {
                match (which, on) {
                    (List::Hidden, true) => config_games::hide_game(data_paths, &app, &title)?,
                    (List::Hidden, false) => config_games::unhide_game(data_paths, &app)?,
                    (_, true) => config_games::add_favourite(data_paths, &app, &title)?,
                    (_, false) => config_games::remove_favourite(data_paths, &app)?,
                }
                Ok(String::new())
            }),
            cx,
        );
        cx.notify();
    }

    fn library_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (input, _) = self.library.search.get_or_insert_with(|| {
            let input = new_input(window, cx, "", tr!("Search games"));
            let typed = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.library.query = fuzzy::fold(input.read(cx).value().trim());
                    this.library.limit = FIRST;
                    cx.notify();
                }
            });
            (input, typed)
        });
        div().flex().flex_1().min_w(px(180.)).max_w(px(340.)).child(search_box(input))
    }

    /// A list as covers under its search and the button that empties it.
    pub(super) fn render_covers(&mut self, which: List, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let list = if which == List::Hidden { &self.library.hidden } else { &self.library.favourites };
        let n = self.library.entries(which).len();
        if list.is_empty() {
            let (ic, text) = match which {
                List::Hidden => (Icon::VisibilityOff, tr!("No hidden games. Use \"Hide\" in a game's context menu.")),
                _ => (Icon::FavoriteBorder, tr!("No favourites. Use \"Add to favourites\" in a game's context menu.")),
            };
            return nothing(ic, text);
        }
        let query = &self.library.query;
        let shown: Vec<usize> = (0..list.len()).filter(|&i| query.is_empty() || list[i].folded.contains(query.as_str())).collect();
        let search = (list.len() >= SEARCH_FROM || !query.is_empty()).then(|| self.library_search(window, cx));
        let (label, id) = match which {
            List::Hidden => (tr!("Unhide all"), "lib-unhide-all"),
            _ => (tr!("Clear favourites"), "lib-fav-clear"),
        };
        let clear = action_button(
            id,
            ButtonKind::Glass,
            label,
            n > 0,
            cx.listener(move |this, _, _, cx| {
                this.library.confirm = Some(which);
                cx.notify();
            }),
        );
        let bar = if self.library.confirm == Some(which) && n > 0 {
            let text = match which {
                List::Hidden => trn!(
                    n,
                    "Unhide {n} game? It shows normally in the Collection again.",
                    "Unhide all {n} games? They show normally in the Collection again."
                ),
                _ => trn!(
                    n,
                    "Remove {n} game from your favourites? It stays in the Collection.",
                    "Remove all {n} games from your favourites? They stay in the Collection."
                ),
            };
            self.confirm_card(id, text, label, which, cx)
        } else {
            let left = search.unwrap_or_else(|| {
                let hint = match which {
                    List::Hidden => tr!("The eye on a cover brings the game back to the Collection."),
                    _ => tr!("The star on a cover takes the game out. The cover opens it in the Collection."),
                };
                div().flex_1().min_w_0().child(help_text(hint))
            });
            div().flex().items_center().justify_between().gap(px(12.)).child(left).child(clear).into_any_element()
        };
        let room = column_w(window);
        let (_, w) = fit(room, TILE_MIN, GAP);
        let mut grid = div().flex().flex_wrap().gap_x(px(GAP)).gap_y(px(18.)).mt(px(16.));
        for &i in shown.iter().take(self.library.limit) {
            grid = grid.child(self.library_tile(which, i, w, window, cx));
        }
        let art = GameArt::get(&self.ctx.data_paths, &self.ctx.app, cx);
        art.update(cx, |a, _| a.trim(window));
        let left = shown.len().saturating_sub(self.library.limit);
        let more = (left > 0).then(|| {
            div().flex().justify_center().mt(px(20.)).child(action_button(
                "lib-more",
                ButtonKind::Glass,
                tr!("Show more"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.library.limit += MORE;
                    cx.notify();
                }),
            ))
        });
        let none = shown.is_empty().then(|| nothing(Icon::FaSearch, tr!("No matches")));
        div().flex().flex_col().child(bar).child(grid).children(none).children(more)
    }

    fn library_tile(&self, which: List, i: usize, w: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let game = if which == List::Hidden { &self.library.hidden[i] } else { &self.library.favourites[i] };
        let known = self.library.known.get(&game.app);
        let on = game.on;
        // A hidden game's cover shows while it is pointed at, unless the
        // Collection shows the hidden games too.
        let veiled = which == List::Hidden && on && !self.library.snap.show_hidden && self.library.peek.as_ref() != Some(&game.app);
        let src = known.and_then(|k| {
            let art = GameArt::get(&self.ctx.data_paths, &self.ctx.app, cx);
            art.update(cx, |a, cx| {
                if veiled {
                    a.veiled(&k.key, &k.chain, TILE_ART, cx)
                } else {
                    a.cover(&k.key, &k.chain, TILE_ART, window.scale_factor(), cx)
                }
            })
        });
        let (mark, tip, out) = match (which, on) {
            (List::Hidden, true) => (Icon::VisibilityOff, tr!("Unhide"), ""),
            (List::Hidden, false) => (Icon::Visibility, tr!("Hide"), tr!("Visible again")),
            (_, true) => (Icon::Favorite, tr!("Remove from favourites"), ""),
            (_, false) => (Icon::FavoriteBorder, tr!("Add to favourites"), tr!("Removed")),
        };
        let tint = if on && which == List::Favourites { theme::rgb_a(255, 209, 102, 1.).into() } else { theme::white_a(0.95) };
        let app = game.app.clone();
        let button = div()
            .id(SharedString::from(format!("lib-switch-{app}")))
            .absolute()
            .top(px(6.))
            .right(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .size(px(30.))
            .rounded_full()
            .bg(theme::black_a(0.66))
            .cursor_pointer()
            .hover(|s| s.bg(theme::black_a(0.88)))
            .tooltip(tooltip(tip))
            .child(icon(mark, px(16.), tint))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.library_switch(which, app.clone(), !on, cx);
            }));
        // A hidden game is in no view of the Collection: only a favourite opens.
        let open = known.filter(|_| which == List::Favourites).map(|k| k.key.clone());
        let cover = div()
            .id(SharedString::from(format!("lib-cover-{}", game.app)))
            .tooltip(tooltip(game.title.clone()))
            .when(!on, |d| d.opacity(0.4))
            .when(which == List::Hidden, |d| {
                let app = game.app.clone();
                d.on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    let peek = &mut this.library.peek;
                    if *over {
                        *peek = Some(app.clone());
                    } else if peek.as_ref() == Some(&app) {
                        *peek = None;
                    }
                    cx.notify();
                }))
            })
            .child(cover_tile(src, None, w))
            .when_some(open, |d, key| {
                d.cursor_pointer().on_click(cx.listener(move |_, _, _, cx| cx.emit(PageEvent::ShowGame(key.clone()))))
            });
        let under = if on { known.map_or("", |k| k.store) } else { out };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(w))
            .child(div().relative().child(cover).child(button))
            .child(
                div()
                    .mt(px(7.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .line_clamp(2)
                    .text_size(px(13.))
                    .line_height(px(17.))
                    .font_weight(theme::W_BOLD)
                    .text_color(if on { theme::text_primary() } else { theme::text_muted() })
                    .child(game.title.clone()),
            )
            .child(div().h(px(16.)).truncate().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(under))
            .into_any_element()
    }

    /// The games the tray menu lists, as small covers.
    pub(super) fn recent_strip(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        const W: f32 = 74.;
        let l = &self.library;
        let shown = usize::try_from(l.snap.max_recent).unwrap_or_default();
        // Until the library was asked, every one: then only its games, as the menu does.
        let waiting = l.known.is_empty();
        let games: Vec<&(String, String)> =
            l.snap.tray.iter().filter(|(app, _)| waiting || l.known.contains_key(app)).take(shown).collect();
        if games.is_empty() {
            return None;
        }
        let art = GameArt::get(&self.ctx.data_paths, &self.ctx.app, cx);
        let mut strip = div().flex().flex_wrap().gap(px(10.)).py(px(14.));
        for (app, title) in games {
            let known = l.known.get(app);
            let name = known.map_or_else(|| if title.is_empty() { app.clone() } else { title.clone() }, |k| k.title.clone());
            let src = known.and_then(|k| art.update(cx, |a, cx| a.cover(&k.key, &k.chain, W, window.scale_factor(), cx)));
            let open = known.map(|k| k.key.clone());
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("lib-recent-{app}")))
                    .tooltip(tooltip(name.clone()))
                    .child(cover_tile(src, Some(&name), W))
                    .when_some(open, |d, key| {
                        d.cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PageEvent::ShowGame(key.clone()))))
                    }),
            );
        }
        Some(strip)
    }
}

/// An empty list: an icon over what fills it.
fn nothing(ic: Icon, text: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .py(px(56.))
        .text_center()
        .child(icon(ic, px(30.), theme::text_dim()))
        .child(help_text(text).max_w(px(420.)))
}

#[cfg(test)]
mod tests {
    use super::listed;

    #[test]
    fn a_game_taken_out_keeps_its_place_until_the_tab_is_left() {
        let entry = |app: &str, title: &str| (app.to_string(), title.to_string());
        let now = [entry("b", "Zelda"), entry("a", ""), entry("c", "\u{c9}lan")];
        let out = [entry("d", "Mario"), entry("b", "Zelda")];
        let name = |app: &str| (app == "a").then(|| "Hades".to_string());
        let list = listed(now.iter(), out.iter().map(|(a, t)| (a, t)), name);
        let got: Vec<(&str, bool)> = list.iter().map(|g| (g.title.as_str(), g.on)).collect();
        // By name, the library's one first; put back by another window, it is on.
        assert_eq!(got, [("\u{c9}lan", true), ("Hades", true), ("Mario", false), ("Zelda", true)]);
    }
}
