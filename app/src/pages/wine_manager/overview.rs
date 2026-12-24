use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_wine::{CheckMode, WineInstallation};

use super::render::Place;
use super::WineManagerPage;
use crate::dialogs::settings_panel::logic::{display_wine_name, wine_group, wine_options};
use crate::icons::Icon;
use crate::pages::side_nav::{self, Opens};
use crate::pages::{caption_with, empty_row};
use crate::theme;
use crate::ui::controls::{caption, card, card_box, icon_badge, icon_button_sm, row_lead, toggle_row, ButtonKind};
use crate::ui::dropdown::{menu_item, menu_panel};
use crate::ui::{icon, scroll_of, with_scrollbar};

/// The default build's menu scrolls past this height.
const MENU_H: f32 = 320.;

impl WineManagerPage {
    pub(super) fn render_overview_header(&self, cx: &mut Context<Self>) -> Div {
        let checking = self.round.is_some();
        let check = icon_button_sm(
            "wine-check",
            ButtonKind::Glass,
            Icon::Refresh,
            if checking { tr!("Checking\u{2026}") } else { tr!("Check for updates") },
            self.loaded && !checking && !self.offline,
            cx.listener(|this, _, _, cx| {
                this.check_installed(CheckMode::Manual, cx);
                cx.notify();
            }),
        );
        let lead = tr!("The Wine and Proton builds that run your Windows games.");
        side_nav::header(Icon::Home, tr!("Overview"), [], lead, Some(check.into_any_element()))
    }

    /// The default build, every installed one with what uses it, and what
    /// goes for all of them.
    pub(super) fn render_overview(&self, cx: &mut Context<Self>) -> Div {
        // Both read once, so that nothing moves down when the default build shows.
        if !self.loaded || !self.usage.read_once {
            return div().child(empty_row(tr!("Loading\u{2026}")));
        }
        let installed = self.installed();
        let coming = self.releases.iter().filter(|r| !r.installed() && self.job(&r.version).is_some());
        let mut rows: Vec<AnyElement> = coming.map(|r| self.render_build(r, Place::Overview, cx)).collect();
        let none = installed.is_empty() && rows.is_empty();
        rows.extend(installed.iter().map(|r| self.render_build(r, Place::Overview, cx)));
        let total = div().text_size(px(12.5)).text_color(theme::text_muted()).child(self.installed_line());
        let builds = if none {
            div().child(caption(tr!("Get started"))).child(self.render_first(cx))
        } else {
            div().child(caption_with(tr!("Installed builds"), total)).child(card(rows))
        };
        div()
            .flex()
            .flex_col()
            .children(self.render_default(cx))
            .child(builds)
            .child(caption(tr!("Options")))
            .child(self.render_options(cx))
    }

    /// Nothing is installed: the build to begin with.
    fn render_first(&self, cx: &mut Context<Self>) -> Div {
        let source = self.first_source();
        match self.recommended(source.kind()) {
            Some(r) => card([self.render_build(r, Place::Overview, cx)]),
            None if self.manager.checking(&source) => card([empty_row(tr!("Fetching releases...")).into_any_element()]),
            None => card([empty_row(tr!("Pick a source on the left to see its builds.")).into_any_element()]),
        }
    }

    /// The build of the games without one of their own, and the menu to
    /// change it; `None` while it is not known, or there is none to pick.
    fn render_default(&self, cx: &mut Context<Self>) -> Option<Div> {
        let usage = &self.usage;
        if usage.usable.is_empty() {
            return None;
        }
        let (name, about) = match &usage.default {
            Some(w) => {
                let name = display_wine_name(&w.name);
                let name = self.origin(w).map_or(name.clone(), |from| format!("{name} \u{b7} {from}"));
                (name, tr!("The default: games without a build of their own run on it."))
            }
            None => (tr!("No default build").to_string(), tr!("Choose the one that games without a build of their own run on.")),
        };
        let change = icon_button_sm(
            "wine-default",
            ButtonKind::Glass,
            Icon::ExpandMore,
            tr!("Change"),
            true,
            cx.listener(|this, _, _, cx| {
                this.default_open = !this.default_open;
                cx.notify();
            }),
        );
        let menu = self.default_open.then(|| {
            let page = cx.entity().downgrade();
            side_nav::popover("wine-default-menu", self.default_menu(cx), Opens::Under, move |_, _, cx| {
                page.update(cx, |this, cx| {
                    this.default_open = false;
                    cx.notify();
                })
                .ok();
            })
        });
        let control = div().relative().child(change).children(menu);
        Some(card_box().mt(px(14.)).child(row_lead(icon_badge(Icon::WineBar), name, Some(about), control)))
    }

    /// The program that keeps `w`, when it is not one of the installed builds
    /// listed here: names repeat between them.
    fn origin(&self, w: &WineInstallation) -> Option<&'static str> {
        // "Install Proton into Steam" keeps them in Steam's folder.
        let mut ours = self.releases.iter().filter(|r| r.installed()).filter_map(|r| r.install_dir.as_deref());
        if ours.any(|dir| Path::new(&w.bin).starts_with(dir)) {
            None
        } else if w.bin.contains("/compatibilitytools.d/") || w.bin.contains("/steamapps/") {
            Some("Steam")
        } else if w.bin.contains("/lutris/") {
            Some("Lutris")
        } else {
            None
        }
    }

    /// Every build that can run games, Steam's and the system's too.
    fn default_menu(&self, cx: &mut Context<Self>) -> Div {
        let current = self.usage.default.clone().unwrap_or_default();
        let mut options = wine_options(&self.usage.usable, &current);
        options.retain(|w| !w.bin.is_empty());
        let scroll = scroll_of("wine-default-list", cx);
        let mut list =
            div().id("wine-default-list").flex().flex_col().gap(px(2.)).max_h(px(MENU_H)).overflow_y_scroll().track_scroll(&scroll);
        let mut group = "";
        for (i, w) in options.into_iter().enumerate() {
            if wine_group(&w) != group {
                group = wine_group(&w);
                list = list.child(
                    div()
                        .flex_none()
                        .px(px(10.))
                        .pt(px(if i == 0 { 4. } else { 10. }))
                        .pb(px(2.))
                        .text_size(px(11.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::text_muted())
                        .child(group),
                );
            }
            let on = w.bin == current.bin;
            let from = self.origin(&w);
            list = list.child(
                menu_item(SharedString::from(format!("wine-default-{i}")), on)
                    .flex_none()
                    .child(div().flex_1().min_w_0().truncate().child(display_wine_name(&w.name)))
                    .children(from.map(|t| div().flex_none().text_size(px(12.)).text_color(theme::text_muted()).child(t)))
                    .when(on, |d| d.child(icon(Icon::Check, px(16.), theme::accent())))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_default(w.clone(), cx))),
            );
        }
        menu_panel(280.).max_w(px(360.)).child(with_scrollbar(div().pr(px(6.)).child(list), "wine-default-scrollbar", &scroll, -3., 0.))
    }

    fn render_options(&self, cx: &mut Context<Self>) -> Div {
        let steam = match self.steam_flatpak {
            true => tr!("Games in Steam can pick the builds you install from now on, once Steam restarts. Steam is a Flatpak and does not see the ones already here."),
            false => tr!("Games in Steam can pick your builds too, once Steam restarts."),
        };
        card([
            toggle_row(
                "wine-auto-latest",
                tr!("Keep the -latest builds up to date"),
                Some(tr!("Their new releases download in the background, never while a game runs.")),
                self.auto_update_latest,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let v = !this.auto_update_latest;
                this.set_auto_update_latest(v, cx);
            }))
            .into_any_element(),
            toggle_row("wine-to-steam", tr!("Install Proton into Steam"), Some(steam), self.download_to_steam)
                .on_click(cx.listener(|this, _, _, cx| {
                    let v = !this.download_to_steam;
                    this.set_download_to_steam(v, cx);
                }))
                .into_any_element(),
        ])
    }
}
