//! The drawer's menu: the search, the game's details, a category per line with
//! how many of its settings are changed, and "Changed".

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{n_, tr};

use super::details::TAG_FIELDS;
use super::{GameSettingsDialog, Tab, DRAWER_ID};
use crate::dialogs::settings_panel::{Section, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::achievements::can_find_files;
use crate::ui::controls::{button_sm, caption, card_box, count_badge, help_text, icon_button, nav_pill, row, ButtonKind};
use crate::ui::dialog::drawer_to_top;
use crate::ui::fields::search_box_with;
use crate::ui::{icon, scroll_of, with_scrollbar};

pub(super) const W: f32 = 196.;

/// What the details have, as shown and then in English, for the search.
fn details_words() -> Vec<&'static str> {
    const WORDS: [&str; 12] = [
        n_!("Name"),
        n_!("Description"),
        n_!("Cover"),
        n_!("Background"),
        n_!("Logo"),
        n_!("Release date"),
        n_!("Score"),
        n_!("Time played"),
        n_!("Sessions"),
        n_!("Websites"),
        n_!("Notes"),
        n_!("Custom fields"),
    ];
    let words: Vec<&str> = WORDS.into_iter().chain(TAG_FIELDS.map(|(_, label, _)| label)).collect();
    words.iter().map(|w| tr(w)).chain(words.iter().copied()).collect()
}

impl GameSettingsDialog {
    /// The categories this game has: Start always (Play and its actions), the
    /// panel's, and Saves for its local achievements, backups or cloud saves.
    pub(super) fn categories(&self, cx: &App) -> Vec<Section> {
        use Section::*;
        let panel = self.panel.as_ref().map(|p| p.read(cx));
        let has = |s: Section| match s {
            Start => true,
            Saves if self.backups.is_some() || can_find_files(&self.game) => true,
            s => panel.is_some_and(|p| p.offers(s)),
        };
        [Start, Compatibility, Graphics, Performance, Controller, Saves, Sandbox].into_iter().filter(|s| has(*s)).collect()
    }

    /// Shows `tab`, leaving the search and "Changed".
    pub(super) fn show(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if !self.search.read(cx).value().is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
        }
        if let Some(panel) = &self.panel {
            panel.update(cx, |p, cx| {
                p.cancel_reset(cx);
                match tab {
                    Tab::Category(s) => p.set_section(s, window, cx),
                    Tab::Details => p.set_view(View::Section, cx),
                }
            });
        }
        self.shown(cx);
        drawer_to_top(DRAWER_ID);
        cx.notify();
    }

    /// The category shown needs its data (the backups are read then).
    pub(super) fn shown(&self, cx: &mut Context<Self>) {
        if let (Tab::Category(Section::Saves), Some(view)) = (self.tab, &self.backups) {
            view.update(cx, |v, cx| v.shown(cx));
        }
    }

    pub(super) fn shows_details(&self, cx: &App) -> bool {
        self.tab == Tab::Details && self.view(cx) == View::Section
    }

    /// What the panel shows (a game may have no panel).
    fn view(&self, cx: &App) -> View {
        self.panel.as_ref().map_or(View::Section, |p| p.read(cx).view().clone())
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if let Some(panel) = &self.panel {
            panel.update(cx, |p, cx| p.set_view(view, cx));
        }
        drawer_to_top(DRAWER_ID);
        cx.notify();
    }

    pub(super) fn search_changed(&mut self, text: String, cx: &mut Context<Self>) {
        match (text.is_empty(), self.view(cx)) {
            (true, View::Search(_)) => self.set_view(View::Section, cx),
            (true, _) => {}
            (false, _) => self.set_view(View::Search(text), cx),
        }
    }

    /// Ctrl F: the keyboard in the search. False where there is none.
    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.panel.is_none() || self.nested.is_some() || crate::console::active() {
            return false;
        }
        self.search.update(cx, |s, cx| {
            s.select_all(window, cx);
            s.focus(window, cx);
        });
        true
    }

    /// `HERONITE_DEBUG_SETTINGS_VIEW=changed` starts on "Changed"; any other
    /// text is searched.
    pub(super) fn debug_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match crate::env::value("HERONITE_DEBUG_SETTINGS_VIEW") {
            Some(v) if v == "changed" => {
                self.console_nav = Some(super::console::Stop::Changed);
                self.set_view(View::Changed, cx);
            }
            Some(text) => {
                self.search.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                self.search_changed(text, cx);
            }
            None => {}
        }
    }

    /// The drawer's own rows, beside the panel's settings.
    fn finds(query: &str, words: &[&str]) -> bool {
        let text = heronite_data::fuzzy::fold(&words.join(" "));
        heronite_data::fuzzy::fold(query).split_whitespace().all(|w| text.contains(w))
    }

    pub(super) fn category_content(&mut self, cx: &mut Context<Self>) -> Div {
        let mut col = div().flex().flex_col();
        let view = self.view(cx);
        let files = can_find_files(&self.game)
            && match &view {
                View::Section => self.tab == Tab::Category(Section::Saves),
                View::Changed => false,
                View::Search(q) => Self::finds(
                    q,
                    &[
                        "Saves Local achievements Find files Save folder Steam App ID GSE Goldberg CODEX RUNE",
                        tr!("Saves"),
                        tr!("Local achievements"),
                        tr!("Find files"),
                        tr!("Save folder"),
                        tr!("Steam App ID"),
                    ],
                ),
            };
        let (play, tracking, backups) = match &view {
            View::Section => {
                (self.tab == Tab::START, self.tab == Tab::START, self.backups.is_some() && self.tab == Tab::Category(Section::Saves))
            }
            View::Changed => (false, false, false),
            View::Search(q) => (
                Self::finds(
                    q,
                    &["Play", "Actions", "Executable", "Command", tr!("Play"), tr!("Actions"), tr!("Executable"), tr!("Command")],
                ),
                Self::finds(
                    q,
                    &[
                        "Tracking",
                        "Launcher",
                        "Time played",
                        tr!("Time played"),
                        tr!("How to tell the game is running"),
                        tr!("Ignore this game when started outside Heronite"),
                    ],
                ),
                self.backups.is_some() && Self::finds(q, &["Saves", "Backups", "Ludusavi", tr!("Saves"), tr!("Backups")]),
            ),
        };
        let tracking = tracking && self.has_tracking();
        if play || tracking {
            col = col.child(caption(tr!("Play")));
        }
        if play {
            col = col.child(self.actions_tab(cx));
        }
        if tracking {
            col = col.child(self.tracking_card(cx).when(play, |d| d.mt(px(12.))));
        }
        let details = details_words();
        let details = matches!(&view, View::Search(q) if Self::finds(q, &details)).then_some(details);
        let beside = play || tracking || files || backups || details.is_some();
        if let Some(words) = details {
            col = col.child(caption(tr!("Details"))).child(
                card_box()
                    .id("gs-found-details")
                    .py(px(12.))
                    .mb(px(6.))
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ink_a(0.08)))
                    .child(help_text(words[..words.len() / 2].join(", ")).flex_1().min_w_0())
                    .child(icon(Icon::ChevronRight, px(18.), theme::text_muted()))
                    .on_click(cx.listener(|this, _, window, cx| this.show(Tab::Details, window, cx))),
            );
        }
        if files {
            let find = button_sm("gs-achievement-files", ButtonKind::Glass, tr!("Find files"))
                .on_click(cx.listener(|this, _, window, cx| this.open_achievement_files(window, cx)));
            col = col.child(card_box().mb(px(6.)).child(row(
                tr!("Local achievements"),
                Some(tr!("Choose a save folder or check what Heronite found for this game.")),
                find,
            )));
        }
        // The panel has no settings for a category with just the drawer's own rows.
        let own = self.tab.category().is_some_and(|s| self.panel.as_ref().is_some_and(|p| p.read(cx).offers(s)));
        if backups {
            if let Some(b) = &self.backups {
                b.update(cx, |b, cx| b.shown(cx));
            }
            col = col
                .when(files || own || view != View::Section, |d| d.child(caption(tr!("Backups"))))
                .children(self.backups.clone().map(|b| div().mb(px(6.)).child(b)));
        }
        // Nor "No matches" under what was found here.
        let panel = self.panel.clone().filter(|p| match &view {
            View::Section => own,
            View::Search(_) => !(beside && p.read(cx).search_empty()),
            View::Changed => true,
        });
        col.children(panel.map(|p| div().when(play, |d| d.mt(px(8.))).child(p)))
    }

    /// The menu: a column at the drawer's left, or (`column` false) lines above
    /// the settings.
    pub(super) fn menu(&self, column: bool, cx: &mut Context<Self>) -> AnyElement {
        let view = self.view(cx);
        let on = (view == View::Section).then_some(self.tab);
        let panel = self.panel.as_ref().map(|p| p.read(cx));
        let mut items = vec![nav_pill("gs-nav-details", Icon::Edit, tr!("Details"), on == Some(Tab::Details))
            .on_click(cx.listener(|this, _, window, cx| this.show(Tab::Details, window, cx)))
            .into_any_element()];
        let mut total = 0;
        for s in self.categories(cx) {
            let changed = panel.map_or(0, |p| p.changed_count(s));
            total += changed;
            items.push(
                nav_pill(SharedString::from(format!("gs-nav-{s:?}")), s.icon(), s.label(), on == Some(Tab::Category(s)))
                    .when(column, |d| d.child(div().flex_1()))
                    .when(changed > 0, |d| d.child(count_badge(changed)))
                    .on_click(cx.listener(move |this, _, window, cx| this.show(Tab::Category(s), window, cx)))
                    .into_any_element(),
            );
        }
        if panel.is_some() {
            if column {
                items.push(div().h(px(1.)).mx(px(6.)).my(px(8.)).bg(theme::row_separator()).into_any_element());
            }
            items.push(
                nav_pill("gs-nav-changed", Icon::History, tr!("Changed"), view == View::Changed)
                    .when(column, |d| d.child(div().flex_1()))
                    .when(total > 0, |d| d.child(count_badge(total)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search.update(cx, |s, cx| s.set_value("", window, cx));
                        this.set_view(View::Changed, cx);
                    }))
                    .into_any_element(),
            );
        }
        let search = self.panel.is_some().then(|| {
            let clear = icon_button("gs-search-clear", Icon::Close, 14., true).on_click(cx.listener(|this, _, window, cx| {
                this.search.update(cx, |s, cx| {
                    s.set_value("", window, cx);
                    s.focus(window, cx);
                });
                this.search_changed(String::new(), cx);
            }));
            let filled = !self.search.read(cx).value().is_empty();
            search_box_with(&self.search, if filled { clear.into_any_element() } else { div().into_any_element() }).min_w_0()
        });
        if !column {
            return div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(search.map(|s| div().flex().child(s)))
                .child(div().flex().flex_wrap().gap(px(2.)).children(items))
                .into_any_element();
        }
        let scroll = scroll_of("gs-menu", cx);
        let list = div()
            .id("gs-menu")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .px(px(12.))
            .py(px(14.))
            .children(search.map(|s| div().flex().flex_none().mb(px(8.)).child(s)))
            .children(items);
        let list = div()
            .flex_none()
            .w(px(W))
            .h_full()
            .bg(if theme::is_light() { theme::white_a(0.38) } else { theme::black_a(0.16) })
            .border_r_1()
            .border_color(theme::row_separator())
            .child(list);
        with_scrollbar(list, "gs-menu-scrollbar", &scroll, 0., 0.).into_any_element()
    }
}
