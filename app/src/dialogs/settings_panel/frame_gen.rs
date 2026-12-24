use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::frame_gen::Method;
use heronite_launch::mako;

use super::folds::FRAME_GEN;
use super::mako::quality_label;
use super::parts::{rows, Rows};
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
            Method::Off => {
                self.set_open(FRAME_GEN, true);
                self.pick_fg_method(method_to_turn_on(self.fg_last, mako::supported().is_ok()), cx)
            }
            on => {
                self.fg_last = Some(on);
                self.pick_fg_method(Method::Off, cx);
            }
        }
    }

    /// Why the switch cannot turn on: Smooth Motion is on.
    pub(super) fn fg_blocked(&self) -> Option<String> {
        (self.fg_method() == Method::Off && self.smooth_motion_on()).then(|| {
            tr!("NVIDIA Smooth Motion is on. Two frame generators cannot run together: turn it off to use frame generation.").into()
        })
    }

    /// Why Smooth Motion cannot be turned on: a method is on.
    pub(super) fn smooth_motion_blocked(&self) -> Option<String> {
        (self.fg_method() != Method::Off && !self.gpu_settings().smooth_motion)
            .then(|| tr!("Frame generation is on. Two frame generators cannot run together: turn it off to use Smooth Motion.").into())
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

    /// Why the method does not work as set: a Steam that cannot run it, or
    /// Smooth Motion on too (both stay usable): which to turn off.
    pub(super) fn fg_conflict(&self) -> Option<String> {
        if self.fg_method() == Method::Mako && self.steam_cannot_see(&self.text(mako::KEY_DIR)) {
            return Some(tr!("Steam is a Flatpak and cannot see MAKO: the game does not start while it is on.").into());
        }
        (self.fg_method() != Method::Off && self.smooth_motion_on()).then(|| tr!("NVIDIA Smooth Motion is on too: use one of them.").into())
    }

    /// The switch and, opened, the method and its rows; under the card, what
    /// the method is missing. `disabled`: a Steam game whose launch options
    /// cannot change now.
    pub(super) fn frame_gen_piece(&mut self, disabled: bool, cx: &mut Context<Self>) -> (Rows, Option<AnyElement>) {
        let method = self.fg_method();
        let missing = (method == Method::Lsfg).then(|| self.lsfg_missing()).flatten();
        let problem = missing.map(Missing::status).map(str::to_string).or_else(|| self.fg_conflict());
        let open = method != Method::Off && self.is_open(FRAME_GEN);
        // One method offered, or closed: no choice to show, its problem goes on the switch.
        let choice = open && self.fg_methods().len() > 1;
        let main = self.fg_switch_row(open, disabled, problem.clone().filter(|_| !choice), cx);
        let mut under = rows();
        if choice {
            under = under.child(self.fg_method_row(disabled, problem, cx));
        }
        match method {
            _ if !open => {}
            Method::Lsfg if missing.is_none() && self.lsfg.is_some() => under = self.lsfg_rows(under, &self.lsfg_settings(), disabled, cx),
            Method::Mako if mako::supported().is_ok() => under = self.mako_rows(under, disabled, cx),
            _ => {}
        }
        let below = missing.map(|m| missing_card("lsfg", m, cx.listener(|this, _, _, cx| this.load_lsfg(cx))).into_any_element());
        (rows().child(under.under(main)), below)
    }

    /// The method and its main values in a line, while they are closed.
    fn fg_summary(&self) -> String {
        let method = self.fg_method();
        let mut parts = vec![method_short(method).to_string()];
        match method {
            Method::Lsfg => {
                let s = self.lsfg_settings();
                if self.lsfg.as_ref().is_some_and(|i| i.uses_profile(&s.profile)) {
                    parts.push(s.profile);
                } else {
                    parts.extend([format!("{}\u{d7}", s.multiplier), format!("{}%", s.flow_scale)]);
                }
            }
            // Not there yet: what is happening with it.
            Method::Mako if !self.mako_installed() => return self.mako_status(false).title,
            Method::Mako => {
                let s = self.mako_settings();
                parts.push(if s.adaptive { format!("{} FPS", s.target_fps) } else { format!("{}\u{d7}", s.multiplier) });
                parts.push(quality_label(s.quality).into());
            }
            Method::Off => {}
        }
        parts.join(" \u{b7} ")
    }

    fn fg_switch_row(&self, open: bool, disabled: bool, problem: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let on = self.fg_method() != Method::Off;
        let blocked = self.fg_blocked();
        let control = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .children(self.reset_button("frame-gen", cx))
            .children(on.then(|| self.fold_button(FRAME_GEN, cx)))
            .child(toggle("frame-gen-sw", on, false));
        let about = match on && !open {
            true => self.fg_summary(),
            false => tr!("Generated frames between the game's own: smoother motion, a little more input lag.").into(),
        };
        let text = text_column(tr!("Frame generation"), about, problem, false);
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
