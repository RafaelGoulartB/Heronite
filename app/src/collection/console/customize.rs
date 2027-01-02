use std::path::PathBuf;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::store;
use heronite_data::paths::AppPaths;
use heronite_i18n::tr;

use super::super::CollectionView;
use crate::console::browser::{Browser, BrowserEvent, PickKind};
use crate::console::kit::{self, u};
use crate::console::list::{ListNav, Outcome, Row};
use crate::console::motion;
use crate::console::osk::{Osk, OskEvent};
use crate::console::pointer::{self, Clickable};
use crate::console::sheet::{Sheet, SheetEvent};
use crate::console::theme_rows::{self, Extra, Facts, Host, ThemeState, PANEL};
use crate::console::{hint, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// The panel's focus.
pub(super) struct CustomizeNav {
    group: usize,
    list: ListNav,
    state: ThemeState,
    pub(super) peek: bool,
}

impl Host for CollectionView {
    fn app(&self) -> AppPaths {
        self.app_paths.clone()
    }

    fn data(&self) -> heronite_data::paths::DataPaths {
        self.data_paths.clone()
    }

    fn theme_state(&mut self) -> Option<&mut ThemeState> {
        self.console.customize.as_mut().map(|c| &mut c.state)
    }

    fn preview_shelves(&mut self) {
        let Some(nav) = &self.console.customize else { return };
        let Some(tab) = theme_rows::shelf_preview_tab(&nav.state.ctx(), Some(self.console.tab)) else { return };
        if self.console.tab != tab {
            self.console.close_results();
            self.console.tab = tab;
        }
    }

    fn open_osk(
        &mut self,
        title: &str,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let osk = cx.new(|_| Osk::new(title.to_string(), initial));
        let sub = cx.subscribe_in(&osk, window, move |this, _, ev: &OskEvent, window, cx| {
            this.close_console_overlay(cx);
            if let OskEvent::Done(text) = ev {
                done(this, text.clone(), window, cx);
            }
        });
        self.open_console_overlay(&osk, sub, cx);
    }

    fn open_browser(
        &mut self,
        title: &str,
        kind: PickKind,
        start: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        picked: impl Fn(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let browser = cx.new(|cx| Browser::new(title.to_string(), kind, start.as_deref(), cx));
        let sub = cx.subscribe_in(&browser, window, move |this, _, ev: &BrowserEvent, window, cx| {
            this.close_console_overlay(cx);
            if let BrowserEvent::Picked(p) = ev {
                picked(this, p.clone(), window, cx);
            }
        });
        self.open_console_overlay(&browser, sub, cx);
    }

    fn open_playlist(
        &mut self,
        title: String,
        playlist: heronite_data::console_theme::MusicPlaylist,
        window: &mut Window,
        cx: &mut Context<Self>,
        changed: impl Fn(&mut Self, heronite_data::console_theme::MusicPlaylist, &mut Context<Self>) + 'static,
    ) {
        use crate::console::music_playlist::{PlaylistChanged, PlaylistEditor};
        let editor = cx.new(|_| PlaylistEditor::new(title, playlist));
        let sub = cx.subscribe_in(&editor, window, move |this, _, ev: &PlaylistChanged, _, cx| {
            changed(this, ev.0.clone(), cx);
            cx.notify();
        });
        self.open_console_overlay(&editor, sub, cx);
    }

    fn open_sheet(
        &mut self,
        title: &str,
        message: Option<String>,
        rows: Vec<Row>,
        window: &mut Window,
        cx: &mut Context<Self>,
        chosen: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let sheet = cx.new(|_| Sheet::new(title.to_string(), message, rows));
        let sub = cx.subscribe_in(&sheet, window, move |this, _, ev: &SheetEvent, window, cx| {
            let SheetEvent::Activate(id) = ev;
            this.close_console_overlay(cx);
            chosen(this, id, window, cx);
        });
        self.open_console_overlay(&sheet, sub, cx);
    }

    fn start_options_changed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.console_start_options_changed();
    }
}

const PANEL_W: f32 = 470.;
/// Width of the ‹ / › beside the groups when some are out of view.
const MORE_W: f32 = 18.;
/// Between the items of the groups' strip (LB, ‹, the groups, ›, RB).
const STRIP_GAP: f32 = 10.;
/// The least room between two groups' names.
const LABEL_GAP: f32 = 18.;
const STRIP_ROOM: f32 = PANEL_W - 2. * (18. + 8.) - 2. * (30. + STRIP_GAP) - 2. * (MORE_W + STRIP_GAP);

impl CollectionView {
    pub(super) fn open_console_customize(&mut self) {
        let mut state = ThemeState::new(&self.app_paths);
        state.data.saved = store::list(&self.app_paths);
        let tab = self.console.tab;
        state.data.shelf_tab = state.prefs.theme.tabs.get(tab).filter(|t| t.shelves.is_some()).map(|_| tab);
        state.data.installed = heronite_themes::console::installed_looks(&self.data_paths);
        if let Some(lib) = self.lib.as_ref() {
            let org = self.organize();
            state.data.facts = Facts::build(lib, &self.categories, &self.smart_groups, |g| org.platform(g));
        }
        self.console.customize = Some(CustomizeNav { group: 0, list: ListNav::default(), state, peek: false });
    }

    pub(super) fn render_console_customize(&mut self) -> Option<AnyElement> {
        let nav = self.console.customize.as_mut().filter(|n| !n.peek)?;
        let rows = theme_rows::group_rows(nav.group, &nav.state.ctx());
        let groups: Vec<SharedString> = PANEL.iter().map(|(g, _)| SharedString::from(tr(g))).collect();
        let n = groups.len();
        let widths: Vec<f32> = groups.iter().map(|g| kit::text_w(g.chars().count(), 14.)).collect();
        let (first, last) = kit::fit_row(&widths, LABEL_GAP, nav.group, STRIP_ROOM);
        let more = |icon_name: Icon, to: Option<usize>| {
            let slot = div().flex_none().w(u(MORE_W)).flex().justify_center();
            match to {
                Some(to) => {
                    slot.on_pads(pointer::along(nav.group, to, Pad::LB, Pad::RB)).child(icon(icon_name, u(MORE_W), theme::text_muted()))
                }
                None => slot,
            }
        };
        let labels = div().flex_1().min_w_0().flex().items_center().justify_between().children(
            groups.iter().enumerate().skip(first).take(last - first).map(|(i, g)| {
                let on = i == nav.group;
                div()
                    .on_pads(pointer::along(nav.group, i, Pad::LB, Pad::RB))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(u(3.))
                    .child(
                        div()
                            .text_size(u(14.))
                            .whitespace_nowrap()
                            .text_color(if on { theme::text_primary() } else { theme::text_muted() })
                            .font_weight(if on { theme::W_BOLD } else { theme::W_REGULAR })
                            .child(g.clone()),
                    )
                    .child(div().h(u(2.)).w(u(if on { 22. } else { 0. })).rounded_full().bg(theme::console_focus()))
            }),
        );
        let strip = div()
            .w_full()
            .flex()
            .items_center()
            .gap(u(STRIP_GAP))
            .child(kit::glyph(Btn::LB).flex_none().on_pads([Pad::LB]))
            .child(more(Icon::ChevronLeft, first.checked_sub(1)))
            .child(labels)
            .child(more(Icon::ChevronRight, (last < n).then_some(last)))
            .child(kit::glyph(Btn::RB).flex_none().on_pads([Pad::RB]));
        // A dot per group, the current one a longer pill: how many there are
        // and where this one is among them.
        let dots = div().flex().justify_center().items_center().gap(u(6.)).children((0..n).map(|i| {
            let on = i == nav.group;
            div().on_pads(pointer::along(nav.group, i, Pad::LB, Pad::RB)).py(u(3.)).child(
                div().h(u(6.)).w(u(if on { 20. } else { 6. })).rounded_full().bg(if on {
                    Hsla::from(theme::console_focus())
                } else {
                    kit::ink(0.25)
                }),
            )
        }));
        let notice = nav
            .state
            .notice
            .clone()
            .map(|(text, error)| kit::body_text(text).text_color(if error { theme::danger_text() } else { theme::text_muted() }));
        let list = nav.list.render("console-customize-rows", &rows, true).flex_1().min_h_0();
        let panel = div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(u(PANEL_W))
            .flex()
            .flex_col()
            .gap(u(10.))
            .px(u(18.))
            .pt(u(26.))
            .pb(u(70.))
            .bg(theme::console_sidebar())
            .border_l_1()
            .border_color(kit::ink(0.08))
            .shadow(kit::shadow(0.5, 0., 40.))
            .eats_clicks()
            .child(div().px(u(8.)).child(kit::title(tr!("Customize"), 30.)))
            .child(div().px(u(8.)).flex().flex_col().gap(u(8.)).child(strip).child(dots))
            .child(list)
            .children(notice);
        // The screen beside it shows the changes; it takes no clicks.
        Some(div().absolute().inset_0().occlude().child(motion::enter("console-customize", panel, 280, 40., 0.)).into_any_element())
    }

    /// `false` lets the shell close it on B.
    pub(super) fn customize_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(nav) = self.console.customize.as_mut() else { return false };
        if nav.peek {
            nav.peek = false;
            return true;
        }
        match pad {
            Pad::Y => {
                nav.peek = true;
                return true;
            }
            Pad::LB | Pad::RB => {
                let n = PANEL.len();
                nav.group = if pad == Pad::RB { (nav.group + 1) % n } else { (nav.group + n - 1) % n };
                nav.state.moving = false;
                nav.list.reset();
                return true;
            }
            _ => {}
        }
        let rows = theme_rows::group_rows(nav.group, &nav.state.ctx());
        let focused = nav.list.focused(&rows).map(|r| r.id.to_string());
        match theme_rows::extra_pad(&mut nav.state, pad, focused.as_deref()) {
            Extra::Rename(id) => {
                theme_rows::on_outcome(self, Outcome::Activate(id.into()), window, cx);
                return true;
            }
            Extra::Handled => return true,
            Extra::Run(cmd, delta) => {
                if theme_rows::change(self, &cmd, cx) && delta != 0 {
                    if let Some(nav) = self.console.customize.as_mut() {
                        nav.list.focus = nav.list.focus.saturating_add_signed(delta as isize);
                    }
                }
                return true;
            }
            Extra::Pass => {}
        }
        if pad == Pad::Start {
            return false;
        }
        let outcome = nav.list.on_pad(pad, &rows);
        if pad == Pad::B {
            return matches!(outcome, Outcome::Moved);
        }
        if matches!(outcome, Outcome::Changed(..) | Outcome::Activate(_)) {
            let moved = theme_rows::tab_move(&outcome);
            let before = nav.state.prefs.theme.tabs.len();
            theme_rows::on_outcome(self, outcome, window, cx);
            if let (Some(nav), Some(m)) = (self.console.customize.as_mut(), moved) {
                let rows = theme_rows::group_rows(nav.group, &nav.state.ctx());
                theme_rows::follow_tab(&mut nav.list, &rows, m, before, nav.state.prefs.theme.tabs.len());
            }
        }
        true
    }

    pub(super) fn customize_hints(&self) -> Vec<Hint> {
        let Some(nav) = self.console.customize.as_ref() else { return Vec::new() };
        if nav.peek {
            return vec![hint(Btn::Y, tr!("Show the panel")), hint(Btn::B, tr!("Close"))];
        }
        let rows = theme_rows::group_rows(nav.group, &nav.state.ctx());
        let focused = nav.list.focused(&rows).map(|r| r.id.to_string());
        let extra = theme_rows::extra_hints(&nav.state, focused.as_deref());
        if nav.state.moving {
            return extra;
        }
        let place = nav.list.place(&rows, nav.list.focus);
        let mut h = nav.list.hints(&rows);
        h.push(hint(Btn::Bumpers, tr!("Group")));
        h.extend(extra);
        h.push(hint(Btn::Y, tr!("See the screen")));
        h.push(hint(Btn::B, if place.child || place.group == Some(true) { tr!("Back") } else { tr!("Close") }));
        h
    }
}
