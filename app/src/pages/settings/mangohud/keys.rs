//! The fields that record MangoHud's own keys: a click, then the keys pressed together.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::mangohud::{params, Conf};

use super::{edit, SettingsPage};
use crate::ui::controls::row;
use crate::ui::fields::hotkey_box;

/// The parameters with a recording field, in the order they show.
pub(super) const KEYS: [&str; 4] = ["toggle_hud", "toggle_hud_position", "toggle_logging", "reload_cfg"];

/// What a key pressed in a field does.
#[derive(Debug, PartialEq, Eq)]
enum Press {
    Set(String),
    /// Backspace or Delete alone: back to MangoHud's own keys.
    Clear,
    /// Esc or Tab: the keyboard leaves the field, which keeps its keys.
    Leave,
    /// A key with no name MangoHud reads.
    Ignore,
}

fn press(ks: &Keystroke, chord: &[String]) -> Press {
    let m = &ks.modifiers;
    let plain = !(m.control || m.alt || m.shift || m.platform);
    match ks.key.as_str() {
        "escape" if plain => Press::Leave,
        "tab" if !(m.control || m.alt || m.platform) => Press::Leave,
        "backspace" | "delete" if plain => Press::Clear,
        _ => combination(ks, chord).map_or(Press::Ignore, Press::Set),
    }
}

/// The keys as MangoHud reads them (`Shift_R+F12`): `chord`, the XKB names of the keys held, in the
/// order they were pressed. A modifier that no key holds (a sticky key, an on-screen keyboard)
/// counts as the left one.
fn combination(ks: &Keystroke, chord: &[String]) -> Option<String> {
    let m = &ks.modifiers;
    let held = |names: &[&str]| chord.iter().any(|c| names.contains(&c.as_str()));
    let mut parts: Vec<&str> = [
        (m.control, &["Control_L", "Control_R"][..]),
        (m.platform, &["Super_L", "Super_R"]),
        (m.alt, &["Alt_L", "Alt_R", "Meta_L", "Meta_R"]),
        (m.shift, &["Shift_L", "Shift_R"]),
    ]
    .into_iter()
    .filter(|(on, names)| *on && !held(names))
    .map(|(_, names)| names[0])
    .collect();
    // An input method can type a letter with no key held.
    let typed = ks.key.to_ascii_uppercase();
    if chord.is_empty() {
        let f_key = typed.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
        if !f_key && typed.len() != 1 {
            return None;
        }
        parts.push(&typed);
    }
    parts.extend(chord.iter().map(String::as_str));
    Some(parts.join("+")).filter(|keys| params::valid_keys(keys))
}

#[cfg(target_os = "linux")]
fn pressed_chord() -> Vec<String> {
    gpui_linux::pressed_chord()
}

/// The section is only on Linux.
#[cfg(not(target_os = "linux"))]
fn pressed_chord() -> Vec<String> {
    Vec::new()
}

pub(super) fn key_row(
    d: &SettingsPage,
    conf: &Conf,
    key: &'static str,
    label: &'static str,
    window: &Window,
    cx: &mut Context<SettingsPage>,
) -> AnyElement {
    let Some((_, focus)) = d.mangohud.keys.iter().find(|(k, _)| *k == key) else { return div().into_any_element() };
    let focused = focus.is_focused(window);
    let set = conf.value(key).filter(|v| !v.is_empty());
    let text = match set {
        Some(keys) => keys.to_string(),
        None if focused => tr!("Press the keys…").into(),
        None => params::default_of(key).unwrap_or_default().to_string(),
    };
    let field = hotkey_box(
        div().id(key).track_focus(focus).cursor_pointer().on_key_down(cx.listener(move |d, ev: &KeyDownEvent, window, cx| {
            cx.stop_propagation();
            match press(&ev.keystroke, &pressed_chord()) {
                Press::Set(keys) => edit(d, cx, |c| c.set(key, &keys)),
                Press::Clear => edit(d, cx, |c| c.remove(key)),
                Press::Leave => d.leave_hotkey_field(window, cx),
                Press::Ignore => {}
            }
        })),
        text,
        focused,
    )
    .when(set.is_none(), |b| b.text_color(crate::theme::text_dim()));
    row(label, None, div().w(px(240.)).child(field)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{press, Press};
    use gpui_kit::Keystroke;

    fn pressed(keystroke: &str, chord: &[&str]) -> Press {
        let chord: Vec<String> = chord.iter().map(|c| c.to_string()).collect();
        press(&Keystroke::parse(keystroke).unwrap(), &chord)
    }

    fn set(keys: &str) -> Press {
        Press::Set(keys.into())
    }

    #[test]
    fn the_side_of_a_modifier_is_kept() {
        assert_eq!(pressed("shift-f12", &["Shift_R", "F12"]), set("Shift_R+F12"));
        assert_eq!(pressed("ctrl-alt-h", &["Alt_R", "Control_L", "h"]), set("Alt_R+Control_L+h"));
        assert_eq!(pressed("home", &["Home"]), set("Home"));
    }

    #[test]
    fn a_modifier_no_key_holds_is_the_left_one() {
        assert_eq!(pressed("ctrl-shift-f2", &["Shift_R", "F2"]), set("Control_L+Shift_R+F2"));
        assert_eq!(pressed("shift-f2", &[]), set("Shift_L+F2"));
    }

    #[test]
    fn keys_that_do_not_record() {
        assert_eq!(pressed("escape", &["Escape"]), Press::Leave);
        assert_eq!(pressed("shift-tab", &["Shift_L", "ISO_Left_Tab"]), Press::Leave);
        assert_eq!(pressed("backspace", &["BackSpace"]), Press::Clear);
        assert_eq!(pressed("shift-backspace", &["Shift_L", "BackSpace"]), set("Shift_L+BackSpace"));
        assert_eq!(pressed(",", &[]), Press::Ignore);
        assert_eq!(pressed("enter", &[]), Press::Ignore);
    }
}
