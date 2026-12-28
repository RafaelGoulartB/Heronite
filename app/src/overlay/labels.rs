use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use heronite_data::overlay_prefs::{PadKey, PadOpen};
use heronite_i18n::{n_, tr};

/// `text` for callers that keep `&'static str`: each distinct text is kept
/// once (a few: one per language and button).
fn kept(text: String) -> &'static str {
    static KEPT: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let set = kept.get_or_insert_with(HashSet::new);
    match set.get(text.as_str()) {
        Some(s) => s,
        None => {
            let s: &'static str = Box::leak(text.into_boxed_str());
            set.insert(s);
            s
        }
    }
}

/// The buttons held for the shortcuts (the overlay's controller button), as
/// key caps (names: not translated).
pub fn held_keys() -> Vec<&'static str> {
    match crate::overlay::pad_open() {
        PadOpen::Sticks => vec!["L3", "R3"],
        PadOpen::BackStart => vec!["Back", "Start"],
        PadOpen::Guide | PadOpen::GuideTwice => vec!["Guide"],
        PadOpen::Custom => crate::overlay::pad_combo().keys().map(PadKey::as_str).collect(),
    }
}

/// [`held_keys`] in a sentence: "Back + Start".
pub fn held_text() -> String {
    held_keys().join(" + ")
}

/// What opens the overlay, in a sentence: [`held_text`], or "Guide ×2".
pub fn open_text() -> String {
    match crate::overlay::pad_open() {
        PadOpen::GuideTwice => "Guide ×2".into(),
        _ => held_text(),
    }
}

/// `text` with `{open}` and `{held}` filled in (the Windows keys below have
/// them: the button is a setting there).
pub fn fill(text: &str) -> String {
    text.replace("{open}", &open_text()).replace("{held}", &held_text())
}

/// The held buttons and then `button`, as key caps.
pub fn chord_keys(button: &'static str) -> Vec<&'static str> {
    held_keys().into_iter().chain([button]).collect()
}

/// "Guide + `button`" ("L3 + R3 + `button`"...): names, not translated.
pub fn chord_text(button: &'static str) -> String {
    chord_keys(button).join(" + ")
}

/// The English key of the screenshot button's row (Windows: [`fill`] it).
pub const BUTTON_HELD: &str = if cfg!(windows) { n_!("Button held with {held}") } else { n_!("Button held with Guide") };

/// The English key of the volume shortcut's row (Windows: [`fill`] it).
pub const VOLUME: &str =
    if cfg!(windows) { n_!("{held} + ↑ / ↓: change the volume") } else { n_!("Guide + ↑ / ↓: change the volume") };

/// The English key of the moment shortcut's row (Windows: [`fill`] it).
pub const MOMENT: &str = if cfg!(windows) { n_!("{held} + Y: mark a moment") } else { n_!("Guide + Y: mark a moment") };

/// The English key of the replay shortcut's row (replays are Linux only).
pub const REPLAY: &str = n_!("Guide + X: save the replay");

/// [`BUTTON_HELD`], translated.
pub fn button_held() -> String {
    fill(tr(BUTTON_HELD))
}

/// [`VOLUME`], translated.
pub fn volume() -> String {
    fill(tr(VOLUME))
}

/// [`MOMENT`], translated.
pub fn moment() -> String {
    fill(tr(MOMENT))
}

/// [`REPLAY`], translated.
pub fn replay() -> &'static str {
    tr(REPLAY)
}

/// The screenshot shortcut's row, `button` written as after "Guide +".
pub fn screenshot(button: &str) -> String {
    if cfg!(windows) {
        tr!("{held} + {button}: take a screenshot", held = held_text(), button)
    } else {
        tr!("Guide + {button}: take a screenshot", button)
    }
}

pub fn screenshot_button_desc() -> String {
    if cfg!(windows) {
        tr!("Hold {held} and press this button. The game also receives the presses. ↑ / ↓ belong to the volume.", held = held_text())
    } else {
        tr!("The game does not get it while Guide is held. ↑ / ↓ belong to the volume.").into()
    }
}

/// Under the moment shortcut while Guide + Y takes the screenshot.
pub fn moment_taken_by_screenshot() -> String {
    if cfg!(windows) {
        tr!("Off while {held} + Y takes the screenshot: pick another button for it above.", held = held_text())
    } else {
        tr!("Off while Guide + Y takes the screenshot: pick another button for it above.").into()
    }
}

/// Under the replay shortcut while Guide + X takes the screenshot.
pub fn replay_taken_by_screenshot() -> String {
    if cfg!(windows) {
        tr!("Off while {held} + X takes the screenshot: pick another button for it above.", held = held_text())
    } else {
        tr!("Off while Guide + X takes the screenshot: pick another button for it above.").into()
    }
}

/// Under "Turn on the overlay" (Settings → Overlay).
pub fn turn_on_desc() -> String {
    if cfg!(windows) {
        tr!(
            "During a game opened by Heronite, {open} opens it; do it again or press B to close it. The game also receives controller input.",
            open = open_text()
        )
    } else {
        tr!("During a game opened by Heronite, press the controller's Guide button (the centre one) to open it; press it again or B to close it.").into()
    }
}

/// [`turn_on_desc`] in one line (console mode).
pub fn turn_on_short() -> String {
    if cfg!(windows) {
        tr!("{open} opens it during a game opened by Heronite", open = open_text())
    } else {
        tr!("The Guide button opens it during a game opened by Heronite").into()
    }
}

/// Under "Open it without a game too" (Settings → Overlay).
pub fn without_game_desc() -> String {
    if cfg!(windows) {
        tr!("{open} and the keyboard shortcut open it at any time Heronite is running. Heronite keeps reading XInput controllers; other apps still receive their input. The keyboard shortcut is reserved for the overlay: it stops working in every other app while Heronite runs.", open = open_text())
    } else {
        tr!("Guide and the keyboard shortcut open it at any time Heronite is running, with the volume, the controllers and a way back to Heronite. Heronite then reads the controllers all the time, and Guide is the overlay's even outside games.").into()
    }
}

/// [`without_game_desc`] in one line (console mode).
pub fn without_game_short() -> String {
    if cfg!(windows) {
        tr!("{open} and the keyboard shortcut open it at any time", open = open_text())
    } else {
        tr!("Guide and the keyboard shortcut open it at any time").into()
    }
}

pub fn section_blurb() -> &'static str {
    if cfg!(windows) {
        kept(tr!(
            "A panel {open} or a keyboard shortcut opens over a game launched by Heronite: screenshots, volume, music, quitting the game.",
            open = open_text()
        ))
    } else {
        tr!("A panel the controller's Guide button or a keyboard shortcut opens over a game launched by Heronite: screenshots, volume, music, quitting the game.")
    }
}

pub fn palette_help() -> &'static str {
    if cfg!(windows) {
        kept(tr!("{open} panel over games", open = open_text()))
    } else {
        tr!("Guide button panel over games")
    }
}

/// The pill of the overlay's picture in "Getting started".
pub fn opens_it() -> String {
    if cfg!(windows) {
        tr!("{open} opens it", open = open_text())
    } else {
        tr!("Guide opens it").into()
    }
}

/// The overlay's line in "Getting started".
pub fn onboarding_line() -> String {
    if cfg!(windows) {
        tr!(
            "{open} opens the overlay; {held} + Y marks a moment. The game also receives controller input.",
            open = open_text(),
            held = held_text()
        )
    } else {
        tr!("The overlay: Guide opens it, Guide + Y marks a moment").into()
    }
}

/// The empty session of the panel's Notes tab.
pub fn moment_hint() -> String {
    if cfg!(windows) {
        tr!("{held} + Y marks a moment without opening the panel.", held = held_text())
    } else {
        tr!("Guide + Y marks a moment without opening the panel.").into()
    }
}

/// A choice of the overlay's controller button, in a menu.
pub fn pad_open_label(pad: PadOpen) -> String {
    match pad {
        PadOpen::Sticks => tr!("L3 + R3 (press both sticks in)").into(),
        PadOpen::BackStart => "Back + Start".into(),
        PadOpen::Guide => tr!("Guide (the centre button)").into(),
        PadOpen::GuideTwice => tr!("Guide, pressed twice").into(),
        PadOpen::Custom => match crate::overlay::pad_combo() {
            combo if combo.is_valid() => tr!("Custom: {keys}", keys = combo.text()),
            _ => tr!("Custom: record a combination").into(),
        },
    }
}

/// Under Guide, and under Guide pressed twice.
const GAME_BAR: &str = n_!(
    "Game Bar and Steam may use Guide too: turn off \"Open Xbox Game Bar using this button on a controller\" in Windows Settings → Gaming, and \"Guide Button Focuses Steam\" in Steam."
);

/// Under the choice of the overlay's controller button.
pub fn pad_open_desc() -> &'static str {
    match crate::overlay::pad_open() {
        PadOpen::BackStart => tr!("Emulators such as RetroArch and PC ports often use Back + Start too: both then react."),
        PadOpen::Guide => tr(GAME_BAR),
        // A PlayStation controller does not report a second press of PS that
        // comes right after the first (measured on a DualShock 4 over
        // Bluetooth; its other buttons do): it never reaches the overlay.
        PadOpen::GuideTwice => kept(format!(
            "{} {}",
            tr!("Two taps within half a second. On a PlayStation controller leave a short pause between them: it does not report a second press of PS that comes right after the first."),
            tr(GAME_BAR)
        )),
        PadOpen::Sticks => tr!("Press both sticks in together: games and emulators rarely use them at once."),
        PadOpen::Custom => tr!(
            "Two or three buttons pressed together, recorded from the controller: choose Custom again to record another. The face buttons and ↑ / ↓ cannot be part of it: they belong to the game and to the shortcuts."
        ),
    }
}

pub(crate) fn audio_role(role: heronite_data::audio_prefs::Role) -> (&'static str, crate::icons::Icon) {
    use crate::icons::Icon;
    use heronite_data::audio_prefs::Role;
    match role {
        Role::System => (tr!("System"), Icon::VolumeUp),
        Role::Game => (tr!("Game"), Icon::SportsEsports),
        Role::Chat => (tr!("Chat"), Icon::Notes),
        Role::Media => (tr!("Media"), Icon::MusicNote),
        Role::Microphone => (tr!("Microphone"), Icon::Mic),
        Role::Other => (tr!("Output"), Icon::Headphones),
    }
}

pub(crate) fn channel_name(channel: &heronite_data::audio_prefs::Channel) -> &str {
    if channel.name.is_empty() {
        audio_role(channel.role).0
    } else {
        &channel.name
    }
}
