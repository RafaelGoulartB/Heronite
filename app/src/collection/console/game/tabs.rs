use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::super::super::CollectionView;
use super::super::hero::{card_surface, played_time};
use super::super::layouts::step;
use super::hero::{detail_facts, facts_table, hltb_line, note_card};
use crate::console::kit::{self, u};
use crate::console::list::{ListNav, Outcome, Row, Value};
use crate::console::{hint, Btn, Hint, Pad};
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Tab {
    #[default]
    Play,
    About,
    Captures,
    Journal,
    Manage,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Play => tr!("Play"),
            Tab::About => tr!("About"),
            Tab::Captures => tr!("Captures"),
            Tab::Journal => tr!("Journal"),
            Tab::Manage => tr!("Manage"),
        }
    }
}

#[derive(Default)]
pub(super) struct Nav {
    tab: Tab,
    play: ListNav,
    manage: ListNav,
}

const NOTES: usize = 6;

/// The actions before the "Manage" header, and those after it.
fn split_rows(mut rows: Vec<Row>) -> (Vec<Row>, Vec<Row>) {
    let manage = tr!("Manage");
    match rows.iter().position(|r| r.value == Value::Header && r.label.as_ref() == manage) {
        Some(i) => {
            let after = rows.split_off(i + 1);
            rows.pop();
            (rows, after)
        }
        None => (rows, Vec::new()),
    }
}

impl CollectionView {
    fn game_tabs(&self, key: &SharedString) -> Vec<Tab> {
        let mut tabs = vec![Tab::Play, Tab::About];
        if self.capture_count(key) > 0 {
            tabs.push(Tab::Captures);
        }
        if !self.game_notes(key, 1).is_empty() {
            tabs.push(Tab::Journal);
        }
        tabs.push(Tab::Manage);
        tabs
    }

    pub(super) fn render_game_tabs(&mut self, key: &SharedString, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(g) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return self.render_game_classic(key, window, cx) };
        self.console_focus_game(Some(key.clone()), cx);
        let tabs = self.game_tabs(key);
        if !tabs.contains(&self.console.game.tabs.tab) {
            self.console.game.tabs.tab = Tab::Play;
        }
        let tab = self.console.game.tabs.tab;
        let names: Vec<SharedString> = tabs.iter().map(|t| SharedString::from(t.label())).collect();
        let active = tabs.iter().position(|t| *t == tab).unwrap_or(0);

        let small = self.console_cover(key, 30., 30. * self.cover_aspect, 300, window);
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(u(36.))
            .h(u(76.))
            .px(u(46.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(12.))
                    .min_w_0()
                    .max_w(u(300.))
                    .child(kit::cover_frame(small, 30., 30. * self.cover_aspect, 6., |d| d.bg(kit::ink(0.08))))
                    .child(kit::title(g.title.clone(), 18.).truncate()),
            )
            .child(kit::tabs(&names, active))
            .child(div().flex_1())
            .child(kit::clock());

        let content = match tab {
            Tab::Play | Tab::Manage => {
                let (play, manage) = split_rows(self.game_rows(&g, cx));
                if tab == Tab::Play {
                    self.tabs_play(key, &g, &play, window)
                } else {
                    let list = self.console.game.tabs.manage.render("console-game-manage", &manage, true);
                    div().flex().flex_col().w(u(640.)).px(u(46.)).pt(u(18.)).flex_1().min_h_0().child(list.flex_1().min_h_0())
                }
            }
            Tab::About => self.tabs_about(key),
            Tab::Captures => self.capture_grid(),
            Tab::Journal => self.tabs_journal(key),
        };
        div()
            .relative()
            .size_full()
            .child(div().flex().flex_col().size_full().child(bar).child(content))
            .children(self.shot_viewer())
            .into_any_element()
    }

    /// The big cover with the status and playtime, the title and the main actions.
    fn tabs_play(&mut self, key: &SharedString, g: &heronite_data::CollectionGame, rows: &[Row], window: &mut Window) -> Div {
        let (cw, ch) = (220., 220. * self.cover_aspect);
        let cover = self.console_cover(key, cw, ch, 300, window);
        let list = self.console.game.tabs.play.render("console-game-play", rows, true);
        let left = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(u(12.))
            .w(u(cw))
            // Keep the status and playtime directly under a short box.
            .child(kit::cover_frame(cover, cw, ch, 14., |d| d.bg(kit::ink(0.08)).shadow(kit::shadow(0.55, 16., 40.))).h_auto())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(10.))
                    .text_size(u(14.))
                    .text_color(theme::text_muted())
                    .children(self.console_status_badge(g))
                    .child(played_time(g).unwrap_or_default()),
            );
        div().flex().flex_1().min_h_0().gap(u(40.)).px(u(46.)).pt(u(18.)).child(left).child(
            div()
                .flex()
                .flex_col()
                .w(u(600.))
                .min_h_0()
                .child(div().pb(u(14.)).child(kit::title(g.title.clone(), 40.)))
                .child(list.flex_1().min_h_0()),
        )
    }

    fn tabs_about(&mut self, key: &SharedString) -> Div {
        let focus = self.focus.clone().filter(|f| f.key == *key);
        let about = self.console.game.about.handle().clone();
        let facts = focus.as_ref().map(|f| {
            card_surface()
                .flex()
                .flex_none()
                .flex_col()
                .gap(u(14.))
                .w(u(480.))
                .p(u(22.))
                .rounded(u(18.))
                .child(facts_table(&detail_facts(f), 1))
                .children(hltb_line(f))
        });
        let text = focus.as_ref().and_then(|f| f.overview.clone()).map(|o| div().flex_1().min_w_0().child(kit::body_text(o)));
        let scroll = div()
            .id("console-game-about-tab")
            .flex()
            .items_start()
            .gap(u(30.))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&about)
            .children(facts)
            .children(text)
            .child(self.console.game.about.driver());
        div().flex_1().min_h_0().px(u(46.)).pt(u(18.)).pb(u(10.)).child(scroll)
    }

    fn tabs_journal(&self, key: &SharedString) -> Div {
        let notes = self.game_notes(key, NOTES);
        let rows = notes.chunks(2).map(|pair| {
            let mut row = div().flex().gap(u(16.));
            for (date, text) in pair {
                row = row.child(note_card(date, text));
            }
            // A lone note keeps the width of one.
            if pair.len() == 1 {
                row = row.child(div().flex_1());
            }
            row
        });
        div().flex().flex_col().gap(u(16.)).px(u(46.)).pt(u(18.)).flex_1().min_h_0().children(rows)
    }

    pub(super) fn game_pad_tabs(&mut self, key: &SharedString, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.shot_viewer_pad(pad) {
            return true;
        }
        let Some(g) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return false };
        if pad == Pad::X {
            self.primary_action(key, cx);
            return true;
        }
        if matches!(pad, Pad::ScrollUp | Pad::ScrollDown) {
            return self.game_pad_classic(key, pad, window, cx);
        }
        let tabs = self.game_tabs(key);
        let tab = self.console.game.tabs.tab;
        if matches!(pad, Pad::LB | Pad::RB) {
            let at = tabs.iter().position(|t| *t == tab).unwrap_or(0);
            let nav = &mut self.console.game.tabs;
            nav.tab = tabs[step(at, tabs.len(), pad.dir(), true)];
            self.console.captures.focus(0);
            self.console.game.about.reset();
            return true;
        }
        match tab {
            Tab::Play | Tab::Manage => {
                let (play, manage) = split_rows(self.game_rows(&g, cx));
                let nav = &mut self.console.game.tabs;
                let outcome = if tab == Tab::Play { nav.play.on_pad(pad, &play) } else { nav.manage.on_pad(pad, &manage) };
                match outcome {
                    Outcome::Activate(id) | Outcome::Changed(id, _) => self.game_press_row(key, &id, pad, window, cx),
                    Outcome::Moved | Outcome::Edge(_) => {}
                    Outcome::Ignored => return false,
                }
                true
            }
            Tab::Captures => self.capture_grid_pad(pad, window, cx),
            Tab::About | Tab::Journal => false,
        }
    }

    pub(super) fn game_hints_tabs(&self, key: &SharedString) -> Vec<Hint> {
        if let Some(h) = self.shot_viewer_hints() {
            return h;
        }
        let primary = self.primary_hint(key);
        let mut h = Vec::new();
        match self.console.game.tabs.tab {
            Tab::Play | Tab::Manage => h.extend([hint(Btn::A, tr!("Select")), hint(Btn::LeftRight, tr!("Change"))]),
            Tab::Captures => {
                h.push(hint(Btn::A, tr!("Open")));
                if self.console.captures.mixed() {
                    h.push(hint(Btn::Y, tr!("Filter")));
                }
            }
            Tab::About | Tab::Journal => {}
        }
        h.push(hint(Btn::Bumpers, tr!("Tabs")));
        h.extend(primary.map(|p| hint(Btn::X, p)));
        h.extend([hint(Btn::B, tr!("Back")), hint(Btn::Start, tr!("Menu"))]);
        h
    }
}
