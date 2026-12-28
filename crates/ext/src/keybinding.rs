//! The keyboard shortcuts an extension gives its commands
//! (`[[contributes.keybindings]]`): how a `key` is written, read and shown,
//! and the shortcuts that stay Heronite's own.
//!
//! A shortcut is modifiers and one key joined by `+`, in lowercase:
//! `ctrl+shift+e`. It holds `ctrl` or `alt` (a key alone, or with shift only,
//! types into the search field), and it is kept in one order,
//! `ctrl+alt+shift+<key>`, so the app compares texts. [`RESERVED`] lists the
//! shortcuts no extension may take: those of the `?` dialog and the
//! text-editing ones. The app checks the list again when a key is pressed, so
//! Heronite's own shortcuts always win.

/// The shortcuts that are Heronite's own, with what they do: every shortcut
/// with `ctrl` or `alt` that the `?` dialog lists (a test of the app keeps
/// the two together), and the text-editing ones every field answers.
pub const RESERVED: &[(&str, &str)] = &[
    ("ctrl+k", "the command palette"),
    ("ctrl+l", "switch Collection view"),
    ("ctrl+n", "add a game"),
    ("ctrl+0", "zoom back to the system's"),
    ("ctrl+1", "the Collection"),
    ("ctrl+2", "Downloads"),
    ("ctrl+3", "the Wine Manager"),
    ("ctrl+4", "the Stores"),
    ("ctrl+5", "Emulators"),
    ("ctrl+6", "Statistics"),
    ("ctrl+f", "search"),
    ("ctrl+a", "select all"),
    ("ctrl+z", "undo"),
    ("ctrl+shift+z", "redo"),
    ("ctrl+y", "redo"),
    ("ctrl+c", "copy"),
    ("ctrl+v", "paste"),
    ("ctrl+x", "cut"),
    ("alt+f4", "close the window"),
];

/// What Heronite does with `key` (a normalised shortcut), when it is one of
/// its own.
pub fn reserved(key: &str) -> Option<&'static str> {
    RESERVED.iter().find(|(k, _)| *k == key).map(|(_, what)| *what)
}

/// A shortcut read from a manifest's `key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// `a`-`z`, `0`-`9` or `f1`-`f12`.
    pub key: String,
}

/// Whether `key` is one a shortcut may end in.
pub fn is_key(key: &str) -> bool {
    if let [c] = key.as_bytes() {
        return c.is_ascii_lowercase() || c.is_ascii_digit();
    }
    key.strip_prefix('f').is_some_and(|n| {
        !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))
    })
}

impl Chord {
    /// Reads `text` (`ctrl+shift+e`); the error says what is wrong, without
    /// the field's name.
    pub fn parse(text: &str) -> Result<Chord, String> {
        if text != text.to_ascii_lowercase() {
            return Err(format!("\"{text}\" is written in lowercase: \"{}\"", text.to_ascii_lowercase()));
        }
        let (mut ctrl, mut alt, mut shift) = (false, false, false);
        let mut key: Option<&str> = None;
        for part in text.split('+') {
            let flag = match part {
                "ctrl" => &mut ctrl,
                "alt" => &mut alt,
                "shift" => &mut shift,
                _ if is_key(part) => {
                    if let Some(first) = key {
                        return Err(format!("\"{text}\" holds two keys, {first} and {part}; a shortcut is modifiers and one key"));
                    }
                    key = Some(part);
                    continue;
                }
                _ => {
                    return Err(format!(
                        "\"{part}\" in \"{text}\" is neither a modifier (ctrl, alt, shift) nor a key (a to z, 0 to 9, f1 to f12)"
                    ))
                }
            };
            if *flag {
                return Err(format!("\"{text}\" names {part} twice"));
            }
            *flag = true;
        }
        let Some(key) = key else {
            return Err(format!("\"{text}\" has no key after its modifiers, as in ctrl+shift+e"));
        };
        if !ctrl && !alt {
            return Err(format!("\"{text}\" needs ctrl or alt: a key alone, or with shift only, types into the search field"));
        }
        Ok(Chord { ctrl, alt, shift, key: key.to_owned() })
    }

    /// The shortcut as manifests are kept: `ctrl+alt+shift+<key>`.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (on, name) in [(self.ctrl, "ctrl+"), (self.alt, "alt+"), (self.shift, "shift+")] {
            if on {
                out.push_str(name);
            }
        }
        out.push_str(&self.key);
        out
    }

    /// The shortcut as the interface shows it, as the `?` dialog writes
    /// Heronite's own: `Ctrl Shift E`.
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (on, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")] {
            if on {
                parts.push(name.to_owned());
            }
        }
        parts.push(self.key.to_ascii_uppercase());
        parts.join(" ")
    }
}

/// [`Chord::label`] of a manifest's (normalised) `key`; the text itself when
/// it does not read.
pub fn label(key: &str) -> String {
    Chord::parse(key).map_or_else(|_| key.to_owned(), |c| c.label())
}

#[cfg(test)]
mod tests {
    use super::{is_key, label, reserved, Chord, RESERVED};

    #[test]
    fn keys_are_letters_digits_and_f1_to_f12() {
        for k in ["a", "f", "z", "0", "9", "f1", "f9", "f10", "f12"] {
            assert!(is_key(k), "{k}");
        }
        for k in ["", "A", "f0", "f01", "f13", "f+1", "ff", "space", "enter", ",", "+", "é"] {
            assert!(!is_key(k), "{k}");
        }
    }

    #[test]
    fn a_shortcut_is_kept_in_one_order_and_shown_as_the_dialog_writes_them() {
        let c = Chord::parse("shift+ctrl+e").unwrap();
        assert_eq!((c.text(), c.label()), ("ctrl+shift+e".to_owned(), "Ctrl Shift E".to_owned()));
        assert_eq!(Chord::parse("alt+shift+alt+g").unwrap_err(), "\"alt+shift+alt+g\" names alt twice");
        assert_eq!(Chord::parse("e+alt").unwrap().text(), "alt+e");
        assert_eq!(label("ctrl+alt+f5"), "Ctrl Alt F5");
    }

    #[test]
    fn every_reserved_shortcut_is_written_as_manifests_are_kept() {
        for (key, _) in RESERVED {
            assert_eq!(Chord::parse(key).map(|c| c.text()).as_deref(), Ok(*key));
        }
        assert_eq!(reserved("ctrl+k"), Some("the command palette"));
        assert_eq!(reserved("ctrl+shift+k"), None);
    }
}
