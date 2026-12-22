//! The Systems layout: a tile per emulated system over the art of one of its
//! games. A opens the system's games in the results grid; B there comes back.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Layout, TabSpec};
use heronite_i18n::{tr, trn};

use super::super::super::CollectionView;
use super::super::sources::by_last_played;
use super::super::tile::focus_frame;
use super::grid::{Filters, GAP, PAD, SIDE};
use super::{body_width, in_sight, step};
use crate::console::kit::{self, u};
use crate::console::motion::{Axis, Glide, Goal};
use crate::console::{hint, look, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::theme;

/// The narrowest tile; the columns share what is left of the row.
const TILE_MIN_W: f32 = 270.;

pub(crate) struct Nav {
    index: usize,
    cols: usize,
    scroll: Glide,
    reveal: bool,
}

impl Default for Nav {
    fn default() -> Self {
        Self { index: 0, cols: 4, scroll: Glide::new(Axis::Y), reveal: false }
    }
}

struct System {
    name: SharedString,
    games: usize,
    /// The game whose art it shows: the one played last that has any.
    art: SharedString,
}

/// How many tiles fit in a row `vw` design px wide, and their width.
fn columns(vw: f32) -> (usize, f32) {
    let room = vw - 2. * SIDE;
    let cols = (((room + GAP) / (TILE_MIN_W + GAP)).floor() as usize).max(2);
    (cols, (room - GAP * (cols - 1) as f32) / cols as f32)
}

/// The source of a system's games: of the whole library, only the emulated ones.
pub(in crate::collection::console) fn games_source(source: &str) -> &str {
    if source == "all" {
        "emulated"
    } else {
        source
    }
}

impl CollectionView {
    fn console_systems(&self, source: &str) -> Vec<System> {
        let Some(lib) = self.lib.as_ref() else { return Vec::new() };
        let games = self.console_copies(games_source(source));
        let systems = self.game_extras.by_system(games.iter().map(|g| g.as_ref()));
        systems
            .into_iter()
            .filter_map(|(name, games)| {
                let games = by_last_played(self.collapse_copies(lib, games));
                let art = games.iter().find(|g| self.art.has_stage(&g.key)).or(games.first())?;
                Some(System { name: name.to_owned().into(), games: games.len(), art: art.key.clone().into() })
            })
            .collect()
    }

    /// Opens the Systems screen: the theme's own tab, else over the current one.
    pub(in crate::collection::console) fn open_console_systems(&mut self) {
        self.console.results = false;
        match look::theme().tabs.iter().position(|t| t.layout == Layout::Systems) {
            Some(tab) => self.console.tab = tab,
            None => self.console.systems = true,
        }
    }

    /// The results grid over the Systems screen, from its first game.
    fn open_system(&mut self, system: Option<&SharedString>) {
        self.console.search.clear();
        let (target, _) = self.filters_target();
        self.tab_nav(target).grid.filters = Filters { sort: 0, system: system.map(|s| s.to_string()), ..Filters::default() };
        self.console_show_filtered();
    }

    pub(super) fn render_systems(&mut self, tab: usize, spec: &TabSpec, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let systems = self.console_systems(&spec.source);
        if systems.is_empty() {
            self.console_focus_game(None, cx);
            return kit::empty(Icon::SportsEsports, tr!("No emulated games yet"), tr!("Add a folder of ROMs in Emulators."))
                .into_any_element();
        }
        let (cols, w) = columns(body_width(window));
        let h = (w * 0.5).round();
        let line_h = h + GAP;
        let nav = &mut self.tab_nav(tab).systems;
        nav.cols = cols;
        nav.index = nav.index.min(systems.len() - 1);
        if std::mem::take(&mut nav.reveal) {
            nav.scroll.go(Goal::Reveal { ix: nav.index / cols, margin: h * 0.35 });
        }
        let (index, glide) = (nav.index, nav.scroll.clone());
        self.console_focus_game(Some(systems[index].art.clone()), cx);

        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(u(54.))
            .px(u(SIDE))
            .pb(u(10.))
            .child(kit::title(tr!("Systems"), 28.))
            .child(div().text_size(u(15.)).text_color(theme::text_muted()).child(tr!(
                "{index} of {total}",
                index = index + 1,
                total = systems.len()
            )));
        let scroll = glide.handle().clone();
        let seen = in_sight(scroll.offset().y, line_h, crate::ui::content_size(window).height);
        let mut list = div()
            .id(("console-systems", tab))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .px(u(SIDE - PAD))
            .pb(u(24.));
        for (r, row) in systems.chunks(cols).enumerate() {
            let near = seen.contains(&r) || r.abs_diff(index / cols) <= 1;
            let mut line = div().flex_none().flex().gap(u(GAP)).h(u(line_h)).px(u(PAD)).pt(u(PAD));
            for (c, system) in row.iter().enumerate().filter(|_| near) {
                let j = r * cols + c;
                let on = j == index;
                let focus = move |this: &mut Self, reveal: bool| {
                    let nav = &mut this.tab_nav(tab).systems;
                    let moved = nav.index != j;
                    (nav.index, nav.reveal) = (j, reveal);
                    moved
                };
                let face = self.system_tile(system, w, h, on, window);
                let tile = div()
                    .flex_none()
                    .relative()
                    .w(u(w))
                    .h(u(h))
                    .child(focus_frame(SharedString::from(format!("system-{}", system.name)), on, w, h, face))
                    .on_mouse_down(MouseButton::Left, self.cover_click(move |this| focus(this, true)))
                    // No reveal: the list does not scroll under the pointer.
                    .when(!on, |d| d.on_mouse_move(self.cover_hover(move |this| focus(this, false))));
                line = line.child(tile);
            }
            list = list.child(line);
        }
        div().flex().flex_col().size_full().child(head).child(list.child(glide.driver())).into_any_element()
    }

    fn system_tile(&mut self, system: &System, w: f32, h: f32, on: bool, window: &Window) -> Div {
        let art = self.console_wide_art(&system.art, w, h, if on { 200 } else { 50 }, window);
        let r = u(look::tile_radius());
        div()
            .absolute()
            .inset_0()
            .rounded(r)
            .overflow_hidden()
            .bg(kit::ink(0.07))
            .children(art.map(|s| img(s).absolute().inset_0().size_full().rounded(r).object_fit(ObjectFit::Cover)))
            .child(div().absolute().inset_0().rounded(r).bg(linear_gradient(
                0.,
                linear_color_stop(kit::veil(0.95), 0.),
                linear_color_stop(kit::veil(0.3), 0.9),
            )))
            .child(
                div()
                    .absolute()
                    .left(u(16.))
                    .right(u(16.))
                    .bottom(u(13.))
                    .flex()
                    .flex_col()
                    .gap(u(1.))
                    .child(
                        div().truncate().text_size(u(20.)).font_weight(theme::W_BOLD).text_color(kit::strong()).child(system.name.clone()),
                    )
                    .child(div().text_size(u(14.)).text_color(theme::text_muted()).child(trn!(system.games, "{n} game", "{n} games"))),
            )
    }

    pub(super) fn systems_pad(&mut self, tab: usize, spec: &TabSpec, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let systems = self.console_systems(&spec.source);
        let wrap = look::theme().nav.wrap;
        let nav = &mut self.tab_nav(tab).systems;
        let (n, cols) = (systems.len(), nav.cols.max(1));
        let i = nav.index.min(n.saturating_sub(1));
        match pad {
            _ if n == 0 => return false,
            Pad::Left | Pad::Right => nav.index = step(i, n, pad.dir(), wrap),
            Pad::Up if i >= cols => nav.index = i - cols,
            // The last row may be short: Down reaches its last tile.
            Pad::Down if i / cols < (n - 1) / cols => nav.index = (i + cols).min(n - 1),
            Pad::Up | Pad::Down => return true,
            Pad::ScrollDown | Pad::RT => nav.index = (i + cols * 3).min(n - 1),
            Pad::ScrollUp | Pad::LT => nav.index = i.saturating_sub(cols * 3),
            Pad::A => {
                self.open_system(Some(&systems[i].name));
                return true;
            }
            Pad::Y => {
                self.open_system(None);
                self.console_search(window, cx);
                return true;
            }
            _ => return false,
        }
        nav.reveal = true;
        true
    }

    pub(super) fn systems_hints(&self) -> Vec<Hint> {
        let mut h = vec![hint(Btn::A, tr!("Open")), hint(Btn::Y, tr!("Search"))];
        h.extend(self.console_tab_hints());
        if self.console.systems {
            h.push(hint(Btn::B, tr!("Back")));
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` above brings gpui's own `test` macro.
    use core::prelude::v1::test;

    #[test]
    fn tiles_fill_the_row() {
        for vw in [640., 1280., 1422., 2400.] {
            let (cols, w) = columns(vw);
            assert!(cols >= 2);
            assert!((w * cols as f32 + GAP * (cols - 1) as f32 + 2. * SIDE - vw).abs() < 0.1, "{vw}");
        }
        assert_eq!(columns(1280.).0, 4);
    }
}
