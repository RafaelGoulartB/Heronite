//! What the editor writes for each button, key and emulated controller.
use super::super::styled_name;
use super::*;
use heronite_data::console_theme::Glyphs;

/// The family whose names a game shows for `output`.
pub(super) fn family(output: &str) -> Glyphs {
    match output {
        "ds5" | "ds5-edge" => Glyphs::PlayStation,
        "deck" => Glyphs::Deck,
        _ => Glyphs::Xbox,
    }
}

/// A key, as short as a key cap writes it.
pub(super) fn key(code: &str) -> &str {
    match code {
        "Space" => tr!("Space"),
        "LeftShift" => "Shift",
        "LeftCtrl" => "Ctrl",
        "LeftAlt" => "Alt",
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        k => k,
    }
}

pub(super) fn mouse(code: &str) -> &'static str {
    match code {
        "Left" => tr!("Left click"),
        "Right" => tr!("Right click"),
        "Middle" => tr!("Middle click"),
        "WheelUp" => tr!("Scroll up"),
        _ => tr!("Scroll down"),
    }
}

/// What a game gets from `dst`, on the controller `output` emulates.
pub(super) fn sent(dst: &str, output: &str) -> String {
    if let Some(k) = dst.strip_prefix("Key") {
        key(k).to_owned()
    } else if let Some(b) = dst.strip_prefix("Mouse") {
        mouse(b).to_owned()
    } else {
        styled_name(input::label(dst), family(output))
    }
}

/// [`sent`] with what sends it ("Keyboard · Space"), for a list without tabs.
pub(super) fn sent_full(dst: &str, output: &str) -> String {
    let name = sent(dst, output);
    if dst.starts_with("Key") {
        format!("{} · {name}", tr!("Keyboard"))
    } else if dst.starts_with("Mouse") {
        format!("{} · {name}", tr!("Mouse"))
    } else {
        name
    }
}

impl State {
    /// "Emulate as": what the system does by itself, then every controller.
    pub(super) fn output_options(&self) -> Vec<(String, String)> {
        let native = self.device().map(|d| input::label(self.snapshot.settings.native_output(d))).unwrap_or_default();
        let system =
            if native.is_empty() { tr!("System default").to_owned() } else { tr!("System default ({controller})", controller = native) };
        std::iter::once((String::new(), system))
            .chain(self.outputs().into_iter().map(|k| (k.to_owned(), input::label(k).to_owned())))
            .collect()
    }

    pub(super) fn scope_hint(&self) -> &'static str {
        if self.scope.is_empty() {
            tr!("Applies to every app and game. Another emulated controller makes this one reconnect.")
        } else {
            tr!("Applies while this game runs. The previous profile returns on exit.")
        }
    }

    /// Who keeps it managed, in a sentence.
    pub(super) fn keeper_text(&self, keeper: &Keeper) -> String {
        match keeper {
            Keeper::Rule(output) => tr!(
                "InputPlumber takes it over as {controller} whenever it connects, even with Heronite closed. Button changes need Heronite open.",
                controller = input::label(output)
            ),
            Keeper::Everything => tr!("Turn this on and it also works with Heronite closed, without managing every other controller.").into(),
            Keeper::System => tr!("A rule of this system already does it, even with Heronite closed. Button changes need Heronite open.").into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{input, sent, sent_full, tr};

    #[test]
    fn names_follow_the_emulated_controller() {
        assert_eq!(sent("North", "xb360"), "X");
        // InputPlumber's North is Square on a DualSense.
        assert_eq!(sent("North", "ds5"), "□");
        assert_eq!(sent("LeftBumper", "ds5"), "L1");
        assert_eq!(sent("KeyLeftShift", "ds5"), "Shift");
        assert_eq!(sent_full("KeyF5", "xb360"), format!("{} · F5", tr!("Keyboard")));
        assert!(input::MOUSE.iter().all(|m| !sent(&format!("Mouse{m}"), "").is_empty()));
    }
}
