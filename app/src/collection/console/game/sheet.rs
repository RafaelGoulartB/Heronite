use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::super::super::CollectionView;
use super::super::hero::HeroSize;
use crate::console::kit::{self, u};
use crate::console::list::{ListNav, Outcome, Row};
use crate::console::motion;
use crate::console::pointer::Clickable;
use crate::console::{hint, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::theme;

#[derive(Default)]
pub(super) struct Nav {
    list: ListNav,
    /// "Full page" was picked: the Classic page takes over.
    full: bool,
}

impl Nav {
    /// "Full page" took over (the Classic page shows instead).
    pub(super) fn full(&self) -> bool {
        self.full
    }
}

const WIDTH: f32 = 440.;
/// The floating sheet's space from the window's edges and its corners, design px.
const MARGIN: f32 = 18.;
const RADIUS: f32 = 26.;

fn sheet_rows(all: Vec<Row>, shots: usize) -> Vec<Row> {
    let mut rows: Vec<Row> = ["primary", "copy-default", "status", "rating", "favourite", "settings", "x:pictures", "achievements"]
        .into_iter()
        .filter_map(|id| all.iter().find(|r| r.id.as_ref() == id).cloned())
        .collect();
    if shots > 0 {
        rows.push(Row::action("shots", tr!("Screenshots")).icon(Icon::PhotoCamera).desc(trn!(shots, "{n} screenshot", "{n} screenshots")));
    }
    rows.push(Row::action("full", tr!("Full page")).icon(Icon::OpenInNew));
    rows
}

/// A panel on the right over a light dim, sliding in.
pub(in crate::collection::console) fn side_sheet(id: &'static str, body: impl IntoElement) -> AnyElement {
    let panel = div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(u(WIDTH))
        .flex()
        .flex_col()
        .bg(theme::console_sidebar())
        .border_l_1()
        .border_color(kit::ink(0.08))
        .shadow(kit::shadow(0.5, 0., 40.))
        .eats_clicks()
        .child(body);
    // A click on the dim goes back.
    div()
        .absolute()
        .inset_0()
        .occlude()
        .on_pads([Pad::B])
        .child(motion::fade_in("console-sheet-dim", div().absolute().inset_0().bg(kit::dim(0.4)), 180))
        .child(motion::enter(id, panel, 280, 40., 0.))
        .into_any_element()
}

fn floating_sheet(id: &'static str, body: impl IntoElement) -> AnyElement {
    let panel = div()
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .rounded(u(RADIUS))
        .overflow_hidden()
        .bg(theme::console_sidebar())
        .border_1()
        .border_color(kit::ink(0.1))
        .shadow(kit::shadow(0.55, 18., 56.))
        .eats_clicks()
        .child(body);
    let place = div().absolute().top(u(MARGIN)).bottom(u(MARGIN)).left(u(MARGIN)).w(u(WIDTH));
    // A click on the dim goes back.
    div()
        .absolute()
        .inset_0()
        .occlude()
        .on_pads([Pad::B])
        .child(motion::fade_in("console-sheet-dim", div().absolute().inset_0().bg(kit::dim(0.45)), 220))
        .child(place.child(motion::enter(id, panel, 340, -(WIDTH * 0.4), 0.)))
        .into_any_element()
}

impl CollectionView {
    pub(in crate::collection::console) fn game_press_row(
        &mut self,
        key: &SharedString,
        id: &str,
        pad: Pad,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(g) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let rows = self.game_rows(&g, cx);
        let Some(ix) = rows.iter().position(|r| r.id.as_ref() == id) else { return };
        self.console.game.list.focus = ix;
        self.game_pad_classic(key, pad, window, cx);
    }

    pub(super) fn render_game_sheet(&mut self, key: &SharedString, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.console.game.sheet.full {
            return self.render_game_classic(key, window, cx);
        }
        let (tab, spec) = self.console_tab_spec();
        self.render_layout(tab, &spec, window, cx)
    }

    /// The floating sheet, over the whole window; `None` once "Full page" took over.
    pub(super) fn render_game_sheet_layer(
        &mut self,
        key: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let g = self.lib.as_ref().and_then(|l| l.get(key)).cloned().filter(|_| !self.console.game.sheet.full)?;
        let rows = sheet_rows(self.game_rows(&g, cx), self.game_shot_count(key));
        let list = self.console.game.sheet.list.render("console-game-sheet", &rows, true);

        let s = kit::scale();
        let (cw, ch) = (96., 96. * self.cover_aspect);
        let cover = self.cover(key, cw * s, ch * s, window.scale_factor(), 300);
        let size = HeroSize { title: 24., logo: (240., 70.), max_w: 280., overview: 0 };
        let name = self.console_name(&g, size, window);
        let head = div()
            .flex()
            .items_end()
            .gap(u(16.))
            .px(u(22.))
            .pt(u(24.))
            .pb(u(14.))
            .child(
                div()
                    .flex_none()
                    .w(u(cw))
                    .h(u(ch))
                    .rounded(u(12.))
                    .overflow_hidden()
                    .bg(kit::ink(0.08))
                    .shadow(kit::shadow(0.5, 10., 26.))
                    .children(cover.map(|c| img(c).size_full().rounded(u(12.)).object_fit(ObjectFit::Cover))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(6.))
                    .min_w_0()
                    .child(name)
                    .child(div().text_size(u(13.5)).text_color(theme::text_muted()).child(Self::console_facts(&g)))
                    .children(self.console_status_badge(&g).map(|b| div().flex().child(b))),
            );
        let body = div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(12.)).py(u(6.)).child(list.flex_1().min_h_0()));
        let sheet = floating_sheet("console-game-sheet-panel", body);
        // A screenshot opened from the sheet, over it.
        let viewer = self.shot_viewer().map(|v| div().absolute().inset_0().occlude().child(v));
        Some(div().absolute().inset_0().child(sheet).children(viewer).into_any_element())
    }

    pub(super) fn game_pad_sheet(&mut self, key: &SharedString, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.console.game.sheet.full {
            return self.game_pad_classic(key, pad, window, cx);
        }
        if self.shot_viewer_pad(pad) {
            return true;
        }
        let Some(g) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return false };
        if pad == Pad::X {
            self.primary_action(key, cx);
            return true;
        }
        let rows = sheet_rows(self.game_rows(&g, cx), self.game_shot_count(key));
        match self.console.game.sheet.list.on_pad(pad, &rows) {
            Outcome::Activate(id) if id.as_ref() == "full" => self.console.game.sheet.full = true,
            Outcome::Activate(id) if id.as_ref() == "shots" => self.shot_open(0, window, cx),
            Outcome::Activate(id) | Outcome::Changed(id, _) => self.game_press_row(key, &id, pad, window, cx),
            Outcome::Moved | Outcome::Edge(_) => {}
            Outcome::Ignored => return false,
        }
        true
    }

    pub(super) fn game_hints_sheet(&self, key: &SharedString) -> Vec<Hint> {
        if self.console.game.sheet.full {
            return self.game_hints_classic(key);
        }
        if let Some(h) = self.shot_viewer_hints() {
            return h;
        }
        let primary = self.primary_hint(key).map(|p| hint(Btn::X, p));
        [Some(hint(Btn::A, tr!("Select"))), Some(hint(Btn::LeftRight, tr!("Change"))), primary, Some(hint(Btn::B, tr!("Close")))]
            .into_iter()
            .flatten()
            .collect()
    }
}
