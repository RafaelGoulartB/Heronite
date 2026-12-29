use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::SettingsPage;
use crate::ui::fields::{hotkey_press, needs_modifier_text, HotkeyPress};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shortcut {
    Overlay,
    Screenshot,
    Replay,
    QuickLaunch,
}

fn in_use(d: &SettingsPage, cx: &App) -> Vec<(Shortcut, String)> {
    let o = &d.overlay.prefs;
    let mut on = Vec::new();
    if o.enabled && o.keyboard_shortcut {
        on.push((Shortcut::Overlay, o.keyboard_accelerator.clone()));
    }
    if d.settings.screenshots.capture_enabled {
        on.push((Shortcut::Screenshot, super::screenshots::accelerator(d)));
    }
    if let Some(a) = super::replay::accelerator(d, cx) {
        on.push((Shortcut::Replay, a));
    }
    if let Some(a) = super::quick_launch::shown(cx) {
        on.push((Shortcut::QuickLaunch, a));
    }
    on
}

fn normalized(accelerator: &str) -> String {
    let mut parts: Vec<String> = accelerator.split('+').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
    let Some(key) = parts.pop() else { return String::new() };
    let mut mods: Vec<&str> = parts
        .iter()
        .map(|m| match m.as_str() {
            "commandorcontrol" | "control" | "ctrl" => "ctrl",
            "command" | "super" | "meta" | "win" | "windows" => "super",
            "option" => "alt",
            m => m,
        })
        .collect();
    mods.sort_unstable();
    mods.dedup();
    let key = if key == "escape" { "esc".to_string() } else { key };
    mods.into_iter().chain([key.as_str()]).collect::<Vec<_>>().join("+")
}

/// The other shortcut among `on` that `pressed` already is, if any.
fn clash(own: Shortcut, pressed: &str, on: &[(Shortcut, String)]) -> Option<Shortcut> {
    let pressed = normalized(pressed);
    on.iter().find(|(s, a)| *s != own && normalized(a) == pressed).map(|(s, _)| *s)
}

fn opens_the_palette(pressed: &str) -> bool {
    normalized(pressed) == "ctrl+k"
}

/// Why `pressed` cannot be `own`'s shortcut: another one has it, or it is
/// Heronite's own Ctrl K.
pub(super) fn taken_by(d: &SettingsPage, own: Shortcut, pressed: &str, cx: &App) -> Option<String> {
    let key = pressed.replace("CommandOrControl", "Ctrl");
    if opens_the_palette(pressed) {
        return Some(tr!("{key} already opens the command palette in Heronite.", key));
    }
    clash(own, pressed, &in_use(d, cx)).map(|other| match other {
        Shortcut::Overlay => tr!("{key} already opens the overlay.", key),
        Shortcut::Screenshot => tr!("{key} already takes a screenshot.", key),
        Shortcut::Replay => tr!("{key} already saves the replay.", key),
        Shortcut::QuickLaunch => tr!("{key} already opens the quick launcher.", key),
    })
}

/// What a key press gives the field of `own`: its new accelerator, empty to
/// remove it. A press it cannot take leaves why in `refused`.
pub(super) fn typed(
    d: &mut SettingsPage,
    own: Shortcut,
    refused: fn(&mut SettingsPage) -> &mut Option<String>,
    ev: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<SettingsPage>,
) -> Option<String> {
    cx.stop_propagation();
    let why = match hotkey_press(&ev.keystroke, matches!(own, Shortcut::Replay | Shortcut::QuickLaunch)) {
        HotkeyPress::Set(a) => match taken_by(d, own, &a, cx) {
            Some(why) => why,
            None => {
                *refused(d) = None;
                return Some(a);
            }
        },
        HotkeyPress::Clear => {
            *refused(d) = None;
            return Some(String::new());
        }
        HotkeyPress::Leave => {
            *refused(d) = None;
            d.leave_hotkey_field(window, cx);
            return None;
        }
        HotkeyPress::NeedsModifier(a) => needs_modifier_text(&a.replace("CommandOrControl", "Ctrl")),
        HotkeyPress::Ignore => return None,
    };
    *refused(d) = Some(why);
    cx.notify();
    None
}

impl SettingsPage {
    pub(super) fn leave_hotkey_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = window.focused(cx);
        window.focus_next(cx);
        if window.focused(cx) == before {
            window.focus(&self.nav_focus, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{clash, opens_the_palette, Shortcut};

    fn on() -> Vec<(Shortcut, String)> {
        vec![
            (Shortcut::Overlay, "CommandOrControl+Shift+G".into()),
            (Shortcut::Screenshot, "F10".into()),
            (Shortcut::Replay, "Ctrl+Alt+R".into()),
            (Shortcut::QuickLaunch, "Ctrl+Alt+Space".into()),
        ]
    }

    #[test]
    fn a_shortcut_that_is_on_cannot_be_taken_twice() {
        use Shortcut::*;
        for (own, pressed, taken, want) in [
            (QuickLaunch, "CommandOrControl+Shift+G", on(), Some(Overlay)),
            (QuickLaunch, "F10", on(), Some(Screenshot)),
            (QuickLaunch, "CommandOrControl+Alt+R", on(), Some(Replay)),
            (Overlay, "CommandOrControl+Alt+Space", on(), Some(QuickLaunch)),
            (QuickLaunch, "CommandOrControl+Alt+Space", on(), None),
            (Overlay, "CommandOrControl+Shift+G", on(), None),
            (Overlay, "F10", vec![(Overlay, "CommandOrControl+Shift+G".to_string())], None),
        ] {
            assert_eq!(clash(own, pressed, &taken), want, "{own:?} {pressed}");
        }
        for pressed in ["CommandOrControl+K", "Ctrl+K", "control+k"] {
            assert!(opens_the_palette(pressed), "{pressed}");
        }
        for pressed in ["CommandOrControl+Shift+K", "Alt+K", "Ctrl+Alt+K", "CommandOrControl+Alt+Space", "K"] {
            assert!(!opens_the_palette(pressed), "{pressed}");
        }
    }
}
