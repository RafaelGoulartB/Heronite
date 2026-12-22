//! Settings → Game defaults: its categories open under it in the section list
//! (tabs above the settings where a narrow window has only the icons), with
//! what is changed from how Heronite ships it.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::search::Pick;
use super::{Section, SettingsPage};
use crate::dialogs::settings_panel::logic::{Section as Category, DEFAULT_SECTIONS};
use crate::dialogs::settings_panel::{PanelEvent, SettingsPanel, Target, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button_sm, count_badge, page_heading, tabs, ButtonKind};
use crate::ui::icon;

impl SettingsPage {
    /// The panel of the defaults, made on first use.
    pub(super) fn defaults_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<SettingsPanel> {
        if let Some(p) = &self.defaults {
            return p.clone();
        }
        let (paths, section) = (self.ctx.data_paths.clone(), self.defaults_section);
        let panel = cx.new(|cx| SettingsPanel::new(paths, Target::Defaults, section, window, cx));
        cx.observe(&panel, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&panel, window, |this, _, PanelEvent::Open(section), window, cx| this.show_defaults(*section, window, cx)).detach();
        self.defaults = Some(panel.clone());
        panel
    }

    /// Shows category `section` of the defaults.
    pub(super) fn show_defaults(&mut self, section: Category, window: &mut Window, cx: &mut Context<Self>) {
        self.defaults_section = section;
        let panel = self.defaults_panel(window, cx);
        panel.update(cx, |p, cx| p.set_section(section, window, cx));
        self.content_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// Whether the section list shows the categories under Game defaults.
    pub(super) fn defaults_listed(&self) -> bool {
        self.section == Section::GameDefaults && self.defaults_open && (!self.compact || self.nav_open)
    }

    /// The item of the section list that is on screen now.
    pub(super) fn shown_pick(&self) -> Pick {
        if self.defaults_listed() {
            Pick::Defaults(self.defaults_section)
        } else {
            Pick::Section(self.section)
        }
    }

    /// A click on Game defaults while it is shown folds its categories.
    pub(super) fn toggle_defaults_list(&mut self, cx: &mut Context<Self>) {
        // A narrow window's icons have no lines to fold.
        if self.compact && !self.nav_open {
            return;
        }
        self.defaults_open = !self.defaults_open;
        cx.notify();
    }

    /// The categories under "Game defaults" in the section list. `item` gives
    /// each its number in the list and the layer of the keyboard's cursor.
    pub(super) fn defaults_lines(&self, mut item: impl FnMut() -> (usize, AnyElement), cx: &mut Context<Self>) -> Div {
        let panel = self.defaults.as_ref().map(|p| p.read(cx));
        let on = panel.is_none_or(|p| *p.view() == View::Section);
        let counts = DEFAULT_SECTIONS.map(|s| panel.map_or(0, |p| p.changed_count(s)));
        let mut lines = div().flex().flex_col().ml(px(19.)).mb(px(6.)).pl(px(6.)).border_l_1().border_color(theme::ink_a(0.1));
        for (s, changed) in DEFAULT_SECTIONS.into_iter().zip(counts) {
            let active = on && self.defaults_section == s;
            let (ix, layer) = item();
            lines = lines.child(
                div()
                    .id(SharedString::from(format!("settings-defaults-{s:?}")))
                    .relative()
                    .child(layer)
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded_full()
                    .text_size(px(13.5))
                    .line_height(px(18.))
                    .cursor_pointer()
                    .text_color(if active { theme::text_bright() } else { theme::nav_text().into() })
                    .when(active, |d| d.bg(theme::accent_tint()))
                    .when(!active, |d| d.hover(|s| s.bg(theme::ink_a(0.05))))
                    .child(icon(s.icon(), px(15.), if active { theme::accent() } else { theme::nav_text() }))
                    .child(div().flex_1().min_w_0().truncate().child(s.label()))
                    .when(changed > 0, |d| d.child(count_badge(changed)))
                    .on_click(cx.listener(move |this, _, window, cx| this.nav_clicked(ix, Pick::Defaults(s), window, cx))),
            );
        }
        lines
    }

    /// The page's title: the category shown after the section, and "Changed".
    pub(super) fn defaults_title(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let panel = self.defaults_panel(window, cx);
        let changed = *panel.read(cx).view() == View::Changed;
        let total = panel.read(cx).changed_total();
        let place = if changed { tr!("Changed") } else { self.defaults_section.label() };
        let button = button_sm("defaults-changed", ButtonKind::Glass, format!("{} \u{b7} {total}", tr!("Changed")))
            .when(changed, |b| b.bg(theme::accent_tint()).text_color(theme::accent()))
            .on_click(cx.listener(move |this, _, _, cx| {
                panel.update(cx, |p, cx| p.set_view(if changed { View::Section } else { View::Changed }, cx));
                this.content_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x(px(12.))
            .gap_y(px(6.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .min_w_0()
                    .gap_x(px(6.))
                    .child(page_heading(Section::GameDefaults.label()))
                    // The tabs of a narrow window say it already.
                    .when(!self.compact, |d| {
                        d.child(icon(Icon::ChevronRight, px(20.), theme::text_dim()))
                            .child(page_heading(place).text_color(theme::text_muted()))
                    }),
            )
            .children((total > 0 || changed).then_some(button))
    }

    pub(super) fn defaults_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let panel = self.defaults_panel(window, cx);
        let shown = (*panel.read(cx).view() == View::Section).then_some(self.defaults_section);
        let bar = self.compact.then(|| {
            let entity = cx.entity().downgrade();
            let items: Vec<(Option<Category>, &'static str)> = DEFAULT_SECTIONS.iter().map(|s| (Some(*s), s.label())).collect();
            tabs("gdef", &items, shown, move |s, window, cx| {
                entity.update(cx, |this, cx| s.into_iter().for_each(|s| this.show_defaults(s, window, cx))).ok();
            })
        });
        let reset = (shown.is_some() && panel.read(cx).tab_changed()).then(|| {
            let row = div().flex().w_full().justify_end().px(px(6.));
            if panel.read(cx).asking_reset() {
                return row.child(SettingsPanel::reset_question(&panel, "gdef-reset"));
            }
            let ask = panel.clone();
            row.child(action_button("gdef-reset-ask", ButtonKind::Ghost, tr!("Reset this category"), true, move |_, _, cx| {
                ask.update(cx, |p, cx| p.ask_reset(cx))
            }))
        });
        div().flex().flex_col().gap(px(12.)).children(bar).child(panel).children(reset).into_any_element()
    }
}
