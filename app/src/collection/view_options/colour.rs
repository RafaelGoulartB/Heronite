//! The "Colour" tab: the theme, the accent and the panels.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{Accent, Appearance, InterfaceMode, SolidTint, Theme};
use heronite_i18n::tr;

use super::sliders::LookField;
use super::widgets::{dot, dot_divider, kicker, note, option_row, tile};
use crate::collection::CollectionView;
use crate::icons::Icon;
use crate::pages::settings::appearance::accent_label;
use crate::pages::settings::appearance::scheme::{theme_items, theme_picture};
use crate::theme;

impl CollectionView {
    pub(super) fn colour_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let a = theme::appearance();
        let mut out = vec![self.theme_tiles(cx)];
        match theme::pack::active() {
            Some(t) => {
                let text = tr!("The theme {name} brings its own colours.", name = t.name.clone());
                out.push(self.look_row("theme-note", None, note(text)));
            }
            // A custom theme's colours are its own, the accent too.
            None if a.theme != Theme::Custom => out.push(self.accent_row(cx)),
            None => {}
        }
        out.push(self.look_row("panels-kicker", None, kicker(tr!("Panels"), None)));
        out.push(self.panel_tiles(window.scale_factor(), cx));
        match a.interface_mode {
            InterfaceMode::Transparent => {
                out.push(self.slider_row(LookField::PanelOpacity, tr!("Opacity"), window, cx));
                out.push(self.slider_row(LookField::PanelBlur, tr!("Blur"), window, cx));
            }
            InterfaceMode::Solid => out.extend(self.tint_row("panel-tint", cx)),
        }
        out
    }

    fn theme_tiles(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let current = theme::appearance().theme;
        let mut row = div().flex().gap(px(8.));
        for (i, (t, label)) in theme_items().into_iter().enumerate() {
            // The custom theme is made in Appearance.
            if t == Theme::Custom && current != t {
                continue;
            }
            row = row.child(
                tile(("view-theme", i), t == current)
                    .child(div().w_full().h(px(46.)).rounded(px(6.)).overflow_hidden().child(theme_picture(t)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_look(|a| a.theme = t, cx))),
            );
        }
        self.look_row("themes", None, row)
    }

    fn accent_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let a = theme::appearance();
        let picked = |accent: Accent| a.accent_own.is_none() && a.accent == accent;
        let mut dots = div().flex().flex_none().items_center();
        for accent in Accent::ALL.iter().copied().filter(|x| x.is_preset()) {
            dots = dots.child(
                dot(SharedString::from(format!("view-accent-{}", accent.as_str())), theme::accent_shade(accent), None, picked(accent))
                    .tooltip(crate::ui::tooltip(accent_label(accent)))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_accent(accent, cx))),
            );
        }
        dots = dots.child(dot_divider()).child(
            dot("view-accent-game", None, Some(Icon::SportsEsports), picked(Accent::Game))
                .tooltip(crate::ui::tooltip(accent_label(Accent::Game)))
                .on_click(cx.listener(|this, _, _, cx| this.set_accent(Accent::Game, cx))),
        );
        let desktop = theme::accent_shade(Accent::Desktop);
        if desktop.is_some() || picked(Accent::Desktop) {
            dots = dots.child(
                dot("view-accent-desktop", desktop, Some(Icon::Tv), picked(Accent::Desktop))
                    .tooltip(crate::ui::tooltip(accent_label(Accent::Desktop)))
                    .on_click(cx.listener(|this, _, _, cx| this.set_accent(Accent::Desktop, cx))),
            );
        }
        let own = a.accent_own.map(theme::own_accent_shade);
        dots = dots.child(
            dot("view-accent-own", own, own.is_none().then_some(Icon::Palette), own.is_some())
                .tooltip(crate::ui::tooltip(tr!("Your own colour")))
                .on_click(cx.listener(|this, _, window, cx| this.open_appearance(window, cx))),
        );
        self.look_row("accent", None, option_row(tr!("Accent colour"), dots))
    }

    fn set_accent(&mut self, accent: Accent, cx: &mut Context<Self>) {
        self.set_look(
            |a| {
                a.accent = accent;
                a.accent_own = None;
            },
            cx,
        );
    }

    fn panel_tiles(&mut self, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let mode = theme::appearance().interface_mode;
        let art = self.art_thumb(scale);
        let mut row = div().flex().gap(px(8.));
        for (m, label) in [(InterfaceMode::Transparent, tr!("Transparent")), (InterfaceMode::Solid, tr!("Solid"))] {
            let (r, g, b) = theme::panel_rgb();
            let sheet = div()
                .absolute()
                .top(px(9.))
                .bottom(px(9.))
                .left(relative(0.24))
                .right(relative(0.1))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::ink_a(0.16))
                .bg(theme::rgb_a(r, g, b, if m == InterfaceMode::Transparent { 0.72 } else { 1. }));
            let picture = div()
                .relative()
                .w_full()
                .h(px(56.))
                .rounded(px(6.))
                .overflow_hidden()
                .bg(theme::ink_a(0.12))
                .children(art.clone().map(|src| img(src).absolute().inset_0().size_full().rounded(px(6.)).object_fit(ObjectFit::Cover)))
                .child(sheet);
            row = row.child(
                tile(("view-panels", m as usize), m == mode)
                    .child(picture)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_look(|a| a.interface_mode = m, cx))),
            );
        }
        self.look_row("panels", None, row)
    }

    /// The colour of the solid panels and of the "Solid colour" background,
    /// for the theme in use. `None` while a theme brings its own.
    pub(super) fn tint_row(&mut self, id: &'static str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let a = theme::appearance();
        if a.theme == Theme::Custom || theme::pack::active().is_some() {
            return None;
        }
        let light = theme::theme_is_light();
        let (tints, tint, own) =
            if light { (SolidTint::LIGHT, a.solid_tint_light, a.solid_own_light) } else { (SolidTint::DARK, a.solid_tint, a.solid_own) };
        let mut dots = div().flex().flex_none().items_center();
        for t in tints {
            dots = dots.child(
                dot(
                    SharedString::from(format!("{id}-{}", t.as_str())),
                    Some(t.rgb()),
                    None,
                    !a.solid_desktop && own.is_none() && tint == t,
                )
                .tooltip(crate::ui::tooltip(t.label()))
                .on_click(cx.listener(move |this, _, _, cx| this.set_look(|a| set_tint(a, t), cx))),
            );
        }
        // Picked in Appearance: the desktop's colour, or one of your own.
        let other = if a.solid_desktop { theme::desktop_panel() } else { own };
        let glyph = if a.solid_desktop { Some(Icon::Tv) } else { other.is_none().then_some(Icon::Palette) };
        let label = if a.solid_desktop { accent_label(Accent::Desktop) } else { tr!("Your own colour") };
        dots = dots.child(dot_divider()).child(
            dot(SharedString::from(format!("{id}-own")), other, glyph, a.solid_desktop || own.is_some())
                .tooltip(crate::ui::tooltip(label))
                .on_click(cx.listener(|this, _, window, cx| this.open_appearance(window, cx))),
        );
        Some(self.look_row(id, None, option_row(tr!("Panel colour"), dots)))
    }

    pub(super) fn open_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.open_settings_section(crate::pages::settings::Section::Appearance, window, cx);
    }
}

/// `t` in place of a colour picked by hand, kept for the theme it belongs to.
fn set_tint(a: &mut Appearance, t: SolidTint) {
    a.solid_desktop = false;
    if t.is_light() {
        (a.solid_tint_light, a.solid_own_light) = (t, None);
    } else {
        (a.solid_tint, a.solid_own) = (t, None);
    }
}
