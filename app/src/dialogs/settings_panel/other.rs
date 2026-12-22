use crate::icons::Icon;
use crate::ui::controls::{icon_button_sm, row, toggle, with_sub_rows, ButtonKind};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_launch::fps_limit::KEY_MANGOHUD_HIDDEN;
use serde_json::{json, Value};

use super::logic;
use super::parts::field_help;
use super::SettingsPanel;
use heronite_i18n::tr;

impl SettingsPanel {
    /// MangoHud and, in Game defaults, whether Steam's games get it too.
    pub(super) fn mangohud_rows(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let mangohud = self.mangohud_row(disabled, cx);
        if self.steam_mangohud_offered() && self.flag("showMangohud", false) {
            with_sub_rows(mangohud, vec![self.steam_mangohud_row(disabled, cx)])
        } else {
            mangohud
        }
    }

    fn mangohud_row(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let on = self.flag("showMangohud", false);
        let hidden = on && self.flag(KEY_MANGOHUD_HIDDEN, false);
        let help = self.mangohud_help(hidden);
        let eye = on.then(|| {
            let (ic, label, tip) = if hidden {
                (Icon::VisibilityOff, tr!("Hidden"), tr!("Starts hidden. Click to show it when the game starts."))
            } else {
                (Icon::Visibility, tr!("Shown"), tr!("Shows when the game starts. Click to start it hidden."))
            };
            let click = cx.listener(|this, _, _, cx| {
                // Not the row's click: MangoHud stays on.
                cx.stop_propagation();
                this.toggle(KEY_MANGOHUD_HIDDEN, false, cx);
            });
            icon_button_sm("mangohud-eye", ButtonKind::Glass, ic, label, !disabled, click).tooltip(crate::ui::tooltip(tip))
        });
        let control = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .children(self.reset_button("showMangohud", cx))
            .children(on.then(|| self.reset_button(KEY_MANGOHUD_HIDDEN, cx)).flatten())
            .children(eye)
            .child(toggle("mangohud-sw", on, false));
        let row = row("MangoHud", Some(&help), control).id("mangohud").cursor_pointer();
        if disabled {
            row.opacity(0.4).cursor_not_allowed().into_any_element()
        } else {
            row.on_click(cx.listener(|this, _, _, cx| this.toggle("showMangohud", false, cx))).into_any_element()
        }
    }

    /// The MangoHud row's description: it is missing (games start without it), or what shows it when
    /// it starts hidden, or where what it shows is chosen.
    pub(super) fn mangohud_help(&self, hidden: bool) -> String {
        if !self.mangohud_installed && self.steam_sandbox().is_some() {
            heronite_steam::mangohud::flatpak_needs_mangohud().into()
        } else if !self.mangohud_installed && self.steam.is_some() {
            // Steam runs `mangohud %command%`: without it the game does not start.
            tr!("Not installed: Steam cannot start the game while it is on. Settings → MangoHud installs it.").into()
        } else if !self.mangohud_installed {
            tr!("Not installed: games start without it. Settings → MangoHud installs it.").into()
        } else if hidden {
            self.mangohud_hidden_help()
        } else {
            tr!("FPS, frame times, temperatures and load; Settings → MangoHud chooses which").into()
        }
    }

    /// What shows MangoHud when it starts hidden: the in-game overlay can
    /// for the games Heronite starts, not for Steam's.
    pub(super) fn mangohud_hidden_help(&self) -> String {
        if self.steam.is_some() {
            tr!("Starts hidden: its toggle key shows it (Right Shift + F12 unless changed).").into()
        } else {
            tr!("Starts hidden: its toggle key (Right Shift + F12 unless changed) or the in-game overlay shows it.").into()
        }
    }

    /// Wine's FSR and, on, its sharpness.
    pub(super) fn fsr_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let fsr = self.toggle_row(
            "fsr",
            "enableFSR",
            false,
            tr!("Wine FSR"),
            Some(tr!("Upscales fullscreen games running below the screen's resolution (needs a Wine build with the FSR hack)")),
            false,
            cx,
        );
        if !self.flag("enableFSR", false) {
            return fsr;
        }
        let sharp = self.number("maxSharpness").unwrap_or(5).clamp(1, 5);
        let field = self.select_row(
            "fsr-sharpness",
            Some(tr!("FSR sharpness")),
            sharp.to_string(),
            (1..=5).map(|n| (SharedString::from(n.to_string()), n == sharp)).collect(),
            false,
            cx,
            |this, i, _, cx| this.set("maxSharpness", json!(i as i64 + 1), cx),
        );
        with_sub_rows(fsr, vec![field_help(field, Vec::new())])
    }

    pub(super) fn sdl_row(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        self.toggle_row(
            "prefer-sdl",
            heronite_launch::env::KEY_PREFER_SDL,
            false,
            tr!("Read controllers through SDL"),
            Some(tr!("Fixes a controller the game misses or buttons that repeat; PlayStation extras (gyro, touchpad) stop working")),
            disabled,
            cx,
        )
    }

    pub(super) fn steam_runtime_field(&self, cx: &mut Context<Self>) -> Div {
        let current = match self.settings.get("steamRuntime") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => "none".to_string(),
        };
        let mut items: Vec<(SharedString, bool)> = vec![(tr!("None").into(), current == "none")];
        items.extend(logic::STEAM_RUNTIMES.iter().map(|(id, name)| (SharedString::from(*name), *id == current)));
        let shown = logic::STEAM_RUNTIMES
            .iter()
            .find(|(id, _)| *id == current)
            .map(|(_, n)| (*n).to_string())
            .unwrap_or_else(|| tr!("None").into());
        self.select_row("steam-runtime", Some(tr!("Steam Runtime")), shown, items, false, cx, |this, i, _, cx| {
            let v = if i == 0 { Value::Bool(false) } else { Value::String(logic::STEAM_RUNTIMES[i - 1].0.into()) };
            this.set("steamRuntime", v, cx);
        })
    }
}
