//! gamescope's part of the Performance tab ("Image"): one row with its
//! switch and, while it is on, a chevron that shows or hides its settings
//! under it. They open when gamescope is turned on; closed, the row's line
//! sums them up. Linux only: Windows never shows this tab's Linux tools.

use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;

use super::parts::{column, heading, help, Rows};
use super::SettingsPanel;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{row, toggle, with_sub_rows};
use crate::ui::fields::{field_label, input_box};
use crate::ui::icon;
use heronite_i18n::{n_, tr};

pub(super) const UPSCALE_METHODS: [(&str, &str); 4] =
    [("fsr", "AMD FSR 1"), ("nis", "NVIDIA NIS"), ("integer", n_!("Integer scaling")), ("stretch", n_!("Stretch"))];
pub(super) const WINDOW_TYPES: [(&str, &str); 3] =
    [("fullscreen", n_!("Fullscreen")), ("borderless", n_!("Borderless")), ("windowed", n_!("Windowed"))];
/// gamescope's sharpness for FSR and NIS: 0 (sharpest) to 20.
pub(super) const SHARPNESS_MAX: u8 = 20;

/// The sharpness choices: "Default" (gamescope's own), then 0 to 20.
pub(super) fn sharpness_options() -> Vec<String> {
    std::iter::once(tr!("Default").to_string()).chain((0..=SHARPNESS_MAX).map(|n| n.to_string())).collect()
}

/// The index of `value` in [`sharpness_options`] (0: the default).
pub(super) fn sharpness_index(value: &str) -> usize {
    value.trim().parse::<u8>().ok().filter(|n| *n <= SHARPNESS_MAX).map_or(0, |n| n as usize + 1)
}

/// What [`sharpness_options`]' entry `i` saves.
pub(super) fn sharpness_value(i: usize) -> String {
    i.checked_sub(1).map(|n| n.to_string()).unwrap_or_default()
}

/// Whether the upscale method has a sharpness (FSR and NIS).
pub(super) fn has_sharpness(method: &str) -> bool {
    matches!(method, "fsr" | "nis")
}

impl SettingsPanel {
    pub(super) fn gs_flag(&self, field: &str) -> bool {
        matches!(self.gamescope().get(field), Some(Value::Bool(true)))
    }

    fn gs_text(&self, field: &str) -> String {
        super::value_text(self.gamescope().get(field))
    }

    fn gs_toggle(
        &self,
        id: &'static str,
        field: &'static str,
        label: &str,
        help_text: Option<&str>,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.gs_flag(field);
        let mut row = self.switch_row(id, "", label, help_text, on, cx);
        if disabled {
            row = row.opacity(0.4).cursor_not_allowed();
        } else {
            row = row.on_click(cx.listener(move |this, _, _, cx| {
                let now = this.gs_flag(field);
                this.set_gamescope(field, Value::Bool(!now), cx)
            }));
        }
        row.into_any_element()
    }

    fn gs_input(&self, id: &'static str, label: &str, help_text: &str) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(field_label(label.to_string()))
            .child(input_box(&self.input(id), false))
            .when(!help_text.is_empty(), |d| d.child(help(help_text).pt(px(5.))))
    }

    fn gs_select(
        &self,
        id: &'static str,
        field: &'static str,
        label: &str,
        table: &'static [(&'static str, &'static str)],
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.gs_text(field);
        let shown = match table.iter().find(|(k, _)| *k == current) {
            Some((_, l)) => tr(l).to_string(),
            // A Steam line's gamescope without an upscaling filter.
            None if current.is_empty() => tr!("None").to_string(),
            None => current.clone(),
        };
        let items = table.iter().map(|(k, l)| (SharedString::from(tr(l)), *k == current)).collect();
        self.select_row(id, Some(label), shown, items, disabled, cx, move |this, i, _, cx| {
            this.set_gamescope(field, Value::String(table[i].0.into()), cx)
        })
    }

    /// FSR's or NIS's sharpness, with what its numbers mean under it.
    fn gs_sharpness(&self, disabled: bool, cx: &mut Context<Self>) -> Div {
        let index = sharpness_index(&self.gs_text("sharpness"));
        let options = sharpness_options();
        let shown = options[index].clone();
        let items = options.into_iter().enumerate().map(|(i, l)| (SharedString::from(l), i == index)).collect();
        let select = self.select_row("gs-sharpness", Some(tr!("Sharpness")), shown, items, disabled, cx, |this, i, _, cx| {
            this.set_gamescope("sharpness", Value::String(sharpness_value(i)), cx)
        });
        div().flex().flex_col().child(select).child(help(tr!("0 is the sharpest, 20 the softest")).pt(px(5.)))
    }

    /// The closed row's line: sizes, method, window and HDR.
    fn gs_summary(&self) -> String {
        let size = |w: &str, h: &str| {
            let (w, h) = (self.gs_text(w), self.gs_text(h));
            (!w.is_empty() && !h.is_empty()).then(|| format!("{w}\u{d7}{h}"))
        };
        let mut parts: Vec<String> = Vec::new();
        match (size("gameWidth", "gameHeight"), size("upscaleWidth", "upscaleHeight")) {
            (Some(game), Some(screen)) => parts.push(format!("{game} \u{2192} {screen}")),
            (Some(one), None) | (None, Some(one)) => parts.push(one),
            (None, None) => {}
        }
        let label = |field: &str, table: &[(&str, &'static str)]| {
            let current = self.gs_text(field);
            table.iter().find(|(k, _)| *k == current).map(|(_, l)| tr(l).to_string())
        };
        parts.extend(label("upscaleMethod", &UPSCALE_METHODS));
        parts.extend(label("windowType", &WINDOW_TYPES));
        if self.gs_flag("enableHdr") {
            parts.push("HDR".into());
        }
        parts.join(" \u{b7} ")
    }

    /// gamescope's switch, with the chevron that shows or hides its settings
    /// while it is on. Turning it on opens them, turning it off closes them.
    fn gs_main_row(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let on = self.gs_flag("enableUpscaling");
        let open = on && self.gamescope_open;
        let line = match on && !open {
            true => self.gs_summary(),
            false => tr!("Upscaling, a fixed resolution and window modes for any game").to_string(),
        };
        let chevron = on.then(|| {
            div()
                .id("gs-more")
                .flex_none()
                .size(px(30.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(theme::button_fill())
                .border_1()
                .border_color(theme::button_border())
                .hover(|s| s.bg(theme::button_fill_hover()))
                .child(icon(if open { Icon::FaChevronUp } else { Icon::FaChevronDown }, px(12.), theme::button_text()))
                .on_click(cx.listener(|this, _, _, cx| {
                    // Not the row's click: gamescope stays as it is.
                    cx.stop_propagation();
                    this.gamescope_open = !this.gamescope_open;
                    cx.notify();
                }))
        });
        let control =
            div().flex().items_center().gap(px(10.)).children(self.reset_button("gamescope", cx)).children(chevron).child(toggle(
                "gs-upscaling-sw",
                on,
                false,
            ));
        let row = row(tr!("gamescope"), Some(&line), control).id("gs-upscaling").cursor_pointer();
        if disabled {
            return row.opacity(0.4).cursor_not_allowed().into_any_element();
        }
        row.on_click(cx.listener(|this, _, _, cx| {
            let now = this.gs_flag("enableUpscaling");
            this.gamescope_open = !now;
            this.set_gamescope("enableUpscaling", Value::Bool(!now), cx)
        }))
        .into_any_element()
    }

    /// The "Image" caption and card: `rows` (Wine's FSR) then gamescope.
    /// `disabled`: a Steam game whose launch options cannot change now.
    pub(super) fn gamescope_section(&mut self, mut up: Rows, disabled: bool, cx: &mut Context<Self>) -> Div {
        if !self.gamescope_installed {
            up = up.child(row(
                tr!("gamescope"),
                Some(tr!("Upscaling, a fixed resolution and window modes for any game")),
                div().text_size(px(13.)).text_color(theme::text_dim()).child(tr!("Not installed")),
            ));
            return column().child(heading(tr!("Image"))).child(up.card());
        }
        let main = self.gs_main_row(disabled, cx);
        if !(self.gs_flag("enableUpscaling") && self.gamescope_open) {
            return column().child(heading(tr!("Image"))).child(up.child(main).card());
        }
        let pair = |a: Div, b: Div| div().flex().gap(px(12.)).child(a).child(b);
        let field = |el: Div| div().py(px(12.)).child(el).into_any_element();
        let method = self.gs_select("gs-method", "upscaleMethod", tr!("Upscale method"), &UPSCALE_METHODS, disabled, cx);
        let method = match has_sharpness(&self.gs_text("upscaleMethod")) {
            true => pair(div().flex_1().min_w_0().child(method), div().flex_1().min_w_0().child(self.gs_sharpness(disabled, cx))),
            false => method,
        };
        let settings = vec![
            field(method),
            field(pair(
                self.gs_input("gs.gameWidth", tr!("Game width"), tr!("What the game renders")),
                self.gs_input("gs.gameHeight", tr!("Game height"), ""),
            )),
            field(pair(
                self.gs_input("gs.upscaleWidth", tr!("Screen width"), tr!("What you see")),
                self.gs_input("gs.upscaleHeight", tr!("Screen height"), ""),
            )),
            field(self.gs_select("gs-window", "windowType", tr!("Window"), &WINDOW_TYPES, disabled, cx)),
            self.gs_toggle("gs-hdr", "enableHdr", "HDR", Some(tr!("The screen, the desktop and the game must support it")), disabled, cx),
            self.gs_toggle(
                "gs-grab",
                "enableForceGrabCursor",
                tr!("Keep the mouse in the game"),
                Some(tr!("For games that lose the cursor or keep losing focus")),
                disabled,
                cx,
            ),
            field(self.gs_input("gs.additionalOptions", tr!("Extra gamescope options"), tr!("Like --backend sdl"))),
        ];
        column().child(heading(tr!("Image"))).child(up.child(with_sub_rows(main, settings)).card())
    }
}

#[cfg(test)]
mod tests {
    use super::{has_sharpness, sharpness_index, sharpness_options, sharpness_value};

    #[test]
    fn sharpness_choices_round_trip() {
        let options = sharpness_options();
        assert_eq!(options.len(), 22);
        for i in 0..options.len() {
            assert_eq!(sharpness_index(&sharpness_value(i)), i);
        }
        // Empty, odd or out of range: gamescope's default.
        assert_eq!((sharpness_index(""), sharpness_index("x"), sharpness_index("21")), (0, 0, 0));
        assert_eq!((sharpness_value(0), sharpness_value(1), sharpness_value(21)), (String::new(), "0".into(), "20".into()));
        assert!(has_sharpness("fsr") && has_sharpness("nis") && !has_sharpness("integer"));
    }
}
