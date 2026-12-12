//! "Frame generation" in the Performance tab: a switch, and while it is on
//! the method (`heronite_launch::frame_gen::Method`, stored as a switch each
//! and always written together): MAKO FG (`mako.rs`, free, downloaded by
//! Heronite) or Lossless Scaling through lsfg-vk (`lsfg.rs`), with its rows.
//!
//! NVIDIA Smooth Motion (GPU tab) generates frames too, and two generators
//! cannot run together: while one is on, the other is locked with the reason
//! in a tooltip. Settings that already have both keep both usable, so either
//! can be turned off.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::frame_gen::Method;
use heronite_launch::mako;

use super::logic::Section;
use super::parts::{heading, rows};
use super::SettingsPanel;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{icon_badge, segmented, toggle, ROW_LABEL_MIN_W};
use crate::ui::icon;
use crate::ui::lsfg::{missing_card, Missing};

impl SettingsPanel {
    /// The method the section shows: a Steam game waiting for MAKO's
    /// download already shows MAKO.
    pub(super) fn fg_method(&self) -> Method {
        if self.mako.steam_pending {
            return Method::Mako;
        }
        Method::of(&self.settings)
    }

    /// The methods offered while the switch is on, in order. MAKO only
    /// where it runs, or when it is the method already (settings from
    /// another computer).
    pub(super) fn fg_methods(&self) -> Vec<Method> {
        let mut v = Vec::new();
        if mako::supported().is_ok() || self.fg_method() == Method::Mako {
            v.push(Method::Mako);
        }
        v.push(Method::Lsfg);
        v
    }

    /// Chooses the method. MAKO is downloaded at once; a Steam game gets it
    /// only once it is there (Steam would start the game without it).
    pub(super) fn pick_fg_method(&mut self, m: Method, cx: &mut Context<Self>) {
        self.mako.steam_pending = false;
        if m != Method::Off {
            self.fg_last = Some(m);
        }
        if m == Method::Mako {
            self.mako.failed = None;
            if self.is_steam() && !self.mako_installed() && mako::supported().is_ok() {
                self.mako.steam_pending = true;
                self.install_mako(cx);
                return cx.notify();
            }
        }
        self.set_all(m.select().into(), cx);
        self.mako_follow_up(cx);
        cx.notify();
    }

    /// The switch: off keeps the method for turning it on again.
    pub(super) fn toggle_fg(&mut self, cx: &mut Context<Self>) {
        match self.fg_method() {
            Method::Off => self.pick_fg_method(method_to_turn_on(self.fg_last, mako::supported().is_ok()), cx),
            on => {
                self.fg_last = Some(on);
                self.pick_fg_method(Method::Off, cx);
            }
        }
    }

    /// Why the switch cannot turn on: Smooth Motion is on.
    pub(super) fn fg_blocked(&self) -> Option<String> {
        (self.fg_method() == Method::Off && self.smooth_motion_on()).then(|| {
            tr!(
                "NVIDIA Smooth Motion is on ({tab} tab). Two frame generators cannot run together: turn it off there to use frame generation here.",
                tab = Section::Gpu.label()
            )
        })
    }

    /// Why Smooth Motion cannot be turned on: a method is on.
    pub(super) fn smooth_motion_blocked(&self) -> Option<String> {
        (self.fg_method() != Method::Off && !self.gpu_settings().smooth_motion).then(|| {
            tr!(
                "Frame generation is on ({tab} tab). Two frame generators cannot run together: turn it off there to use Smooth Motion.",
                tab = Section::Performance.label()
            )
        })
    }

    /// What the chosen method needs (or why it cannot run here); with none,
    /// what frame generation is.
    pub(super) fn fg_about(&self) -> String {
        match (self.fg_method(), mako::supported()) {
            (Method::Off, _) => tr!("Generated frames between the game's own: smoother motion, a little more input lag.").into(),
            (Method::Mako, Err(why)) => why.reason().into(),
            (m, _) => method_about(m).into(),
        }
    }

    /// Settings that have both a method and Smooth Motion on (both stay
    /// usable): which to turn off.
    pub(super) fn fg_conflict(&self) -> Option<String> {
        (self.fg_method() != Method::Off && self.smooth_motion_on())
            .then(|| tr!("NVIDIA Smooth Motion is on too ({tab} tab): use one of them.", tab = Section::Gpu.label()))
    }

    /// Caption and card: the switch, then the method and its rows.
    /// `disabled`: a Steam game whose launch options cannot change now.
    pub(super) fn frame_gen_section(&mut self, disabled: bool, cx: &mut Context<Self>) -> Div {
        let method = self.fg_method();
        let missing = (method == Method::Lsfg).then(|| self.lsfg_missing()).flatten();
        let problem = missing.map(Missing::status).map(str::to_string).or_else(|| self.fg_conflict());
        // One method offered: no choice to show, its problem goes on the switch.
        let choice = method != Method::Off && self.fg_methods().len() > 1;
        let mut card = rows().child(self.fg_switch_row(disabled, problem.clone().filter(|_| !choice), cx));
        if choice {
            card = card.child(self.fg_method_row(disabled, problem, cx));
        }
        match method {
            Method::Lsfg if missing.is_none() && self.lsfg.is_some() => card = self.lsfg_rows(card, &self.lsfg_settings(), disabled, cx),
            Method::Mako if mako::supported().is_ok() => card = self.mako_rows(card, disabled, cx),
            _ => {}
        }
        let mut col = div().flex().flex_col().gap(px(6.)).child(heading(tr!("Frame generation"))).child(card.card());
        if let Some(m) = missing {
            col = col.child(missing_card("lsfg", m, cx.listener(|this, _, _, cx| this.load_lsfg(cx))));
        }
        col
    }

    /// The section's main switch: icon badge, label, what frame generation
    /// is. The whole row turns it on or off. `problem`: shown in it when no
    /// method row is there to show it.
    fn fg_switch_row(&self, disabled: bool, problem: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let on = self.fg_method() != Method::Off;
        let blocked = self.fg_blocked();
        let control =
            div().flex().items_center().gap(px(10.)).children(self.reset_button("frame-gen", cx)).child(toggle("frame-gen-sw", on, false));
        let about = tr!("Generated frames between the game's own: smoother motion, a little more input lag.");
        let text = text_column(tr!("Frame generation"), about.into(), problem, false);
        let row = div()
            .id("frame-gen")
            .flex()
            .items_center()
            .gap(px(12.))
            .child(icon_badge(Icon::Animation))
            .child(row_of(tr!("Frame generation"), text, control).flex_1().min_w_0());
        match (disabled, blocked) {
            (true, _) => row.opacity(0.4).cursor_not_allowed().into_any_element(),
            (false, Some(why)) => row.opacity(0.4).cursor_not_allowed().tooltip(crate::ui::tooltip(why)).into_any_element(),
            (false, None) => row.cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.toggle_fg(cx))).into_any_element(),
        }
    }

    /// The method while the switch is on, and what it needs. `problem`: why
    /// it cannot run (a warning icon before the label, the reason under it),
    /// or the clash with Smooth Motion.
    fn fg_method_row(&self, disabled: bool, problem: Option<String>, cx: &mut Context<Self>) -> Div {
        let current = self.fg_method();
        let warn = current == Method::Lsfg && self.lsfg_missing().is_some();
        let items: Vec<(Method, &'static str)> = self.fg_methods().into_iter().map(|m| (m, method_short(m))).collect();
        let panel = cx.entity().downgrade();
        let methods = segmented("fg-method", &items, current, !disabled, move |m, _, cx| {
            panel.update(cx, |this, cx| this.pick_fg_method(m, cx)).ok();
        });
        let label = tr!("Method");
        row_of(label, text_column(label, self.fg_about(), problem, warn), methods)
    }
}

/// The method the switch turns on: the one last on in this panel, else MAKO
/// FG where it runs, else Lossless Scaling.
pub(super) fn method_to_turn_on(last: Option<Method>, mako_runs: bool) -> Method {
    match last.filter(|m| *m != Method::Off) {
        Some(m) => m,
        None if mako_runs => Method::Mako,
        None => Method::Lsfg,
    }
}

/// A row's label column: the label (`warn`: a warning icon before it), its
/// line and, in the accent colour, a `status`.
fn text_column(label: &'static str, about: String, status: Option<String>, warn: bool) -> Div {
    let title = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(14.))
        .text_color(theme::text_primary())
        .children(warn.then(|| icon(Icon::Warning, px(15.), theme::accent())))
        .child(label);
    let line = |text: String, color: Rgba| div().text_size(px(12.)).line_height(px(16.)).text_color(color).child(text);
    div()
        .flex()
        .flex_col()
        .flex_grow(1.)
        .flex_basis(px(ROW_LABEL_MIN_W))
        .min_w_0()
        .gap(px(1.))
        .child(title)
        .child(line(about, theme::text_dim()))
        .children(status.map(|s| line(s, theme::accent())))
}

/// `ui::controls::row`'s layout around a [`text_column`]: the control on the
/// right, or under the text when both do not fit.
fn row_of(label: &'static str, text: Div, control: impl IntoElement) -> Div {
    div()
        .relative()
        .children(crate::ui::find::flash(label, 8.))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(px(16.))
        .gap_y(px(8.))
        .py(px(11.))
        .child(text)
        .child(div().flex_none().max_w_full().child(control))
}

/// A method's name on its segment.
fn method_short(m: Method) -> &'static str {
    match m {
        Method::Lsfg => "Lossless Scaling",
        m => method_label(m),
    }
}

pub(super) fn method_label(m: Method) -> &'static str {
    match m {
        Method::Off => tr!("Off"),
        Method::Mako => "MAKO FG",
        Method::Lsfg => "Lossless Scaling (lsfg-vk)",
    }
}

/// The few words after a method in its console menu.
pub(super) fn method_note(m: Method) -> Option<&'static str> {
    match m {
        Method::Off => None,
        Method::Mako => Some(tr!("free, built in")),
        Method::Lsfg => Some(tr!("needs the paid app")),
    }
}

/// One honest line on what a method is and needs.
pub(super) fn method_about(m: Method) -> &'static str {
    match m {
        Method::Off => "",
        Method::Mako => {
            tr!("Free and built in: Heronite downloads it by itself. Vulkan games, and DirectX games through DXVK or VKD3D; not OpenGL.")
        }
        Method::Lsfg => tr!("Needs lsfg-vk and the Lossless Scaling app from Steam. Vulkan and DirectX games; not OpenGL."),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's prelude has its own `test` attribute.
    use super::method_to_turn_on;
    use heronite_launch::frame_gen::Method;

    #[test]
    fn the_switch_turns_on_the_last_method_else_mako_where_it_runs() {
        assert_eq!(method_to_turn_on(None, true), Method::Mako);
        assert_eq!(method_to_turn_on(None, false), Method::Lsfg);
        assert_eq!(method_to_turn_on(Some(Method::Lsfg), true), Method::Lsfg);
        assert_eq!(method_to_turn_on(Some(Method::Mako), true), Method::Mako);
        assert_eq!(method_to_turn_on(Some(Method::Off), true), Method::Mako);
    }
}
