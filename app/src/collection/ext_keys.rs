//! The keyboard shortcuts the running extensions give their commands
//! (`[[contributes.keybindings]]`).
//!
//! A shortcut fires on the desktop only, once Heronite's own key handling
//! (the palette's global keys, a page's, the Collection's) has let the key
//! go, while no dialog, menu, palette, page modal or screenshot viewer is up
//! and no field has the keyboard. It runs the command as its palette entry
//! does. Heronite's own shortcuts ([`heronite_ext::keybinding::RESERVED`])
//! never reach an extension: the manifest check refuses them, and they are
//! left out here again.
//! When two extensions name the same key, the first in the order of the
//! `keybindings` slot has it (the installed extensions' order, by id, unless
//! the slot holds one); one the user switched off leaves it to the next.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::keybinding::{self, Chord};
use heronite_ext::manifest::Manifest;
use heronite_ext::ExtSnapshot;
use heronite_themes::ExtThemeData;

use super::CollectionView;
use crate::ui::hui::{self, contribution_slot, Contribution, ExtWhenGame};

/// A shortcut that fires now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    pub ext_id: String,
    pub ext_name: String,
    pub command: String,
    /// The command's label (`[[contributes.commands]]`).
    pub label: String,
    /// As manifests keep it: `ctrl+shift+e`.
    pub key: String,
}

impl Binding {
    /// The key as the interface shows it: `Ctrl Shift E`.
    pub fn key_label(&self) -> String {
        keybinding::label(&self.key)
    }
}

/// The shortcuts that fire now, each key once: the running extensions' in
/// the user's order (`keybindings` slot), less those switched off, those
/// whose `when` does not hold and Heronite's own. Only running extensions are
/// in `manifests`; a `when` reads the extension's own global data.
pub(super) fn active(manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot, prefs: &BTreeMap<String, ExtSlotPrefs>) -> Vec<Binding> {
    let mut data: Option<ExtThemeData> = None;
    let mut items = Vec::new();
    for m in manifests {
        for b in &m.contributes.keybindings {
            if keybinding::reserved(&b.key).is_some() {
                continue;
            }
            if let Some(expr) = &b.when {
                let data = data.get_or_insert_with(|| ExtThemeData {
                    installed: std::sync::Arc::new(snapshot.installed_ids.clone()),
                    global: snapshot.global.clone(),
                    ..ExtThemeData::default()
                });
                if !hui::eval_ext_when(expr, &m.id, Some(data), ExtWhenGame::default()) {
                    continue;
                }
            }
            let Some(cmd) = m.contributes.commands.iter().find(|c| c.id == b.command) else { continue };
            let binding = Binding {
                ext_id: m.id.clone(),
                ext_name: m.name.clone(),
                command: cmd.id.clone(),
                label: cmd.label.clone(),
                key: b.key.clone(),
            };
            items.push((contribution_slot(Contribution::KeyBinding, &m.id, &b.key).1, binding));
        }
    }
    let slot = contribution_slot(Contribution::KeyBinding, "", "").0;
    let mut out: Vec<Binding> = Vec::new();
    for (_, b) in hui::slots::apply_prefs(prefs.get(slot), items) {
        if !out.iter().any(|o| o.key == b.key) {
            out.push(b);
        }
    }
    out
}

/// The shortcuts that fire now.
pub(super) fn current() -> Vec<Binding> {
    active(&hui::cached_manifests(), &hui::cached_snapshot(), &hui::slots::prefs())
}

/// A key pressed, written as manifests keep shortcuts; `None` for a key no
/// shortcut can be (Super, a key that is not a letter, a digit or F1-F12).
pub(super) fn chord_of(ks: &Keystroke) -> Option<String> {
    let m = &ks.modifiers;
    if m.platform || m.function {
        return None;
    }
    let key = ks.key.to_ascii_lowercase();
    keybinding::is_key(&key).then(|| Chord { ctrl: m.control, alt: m.alt, shift: m.shift, key }.text())
}

/// The shortcut of `bindings` that `ks` is, if any.
pub(super) fn find<'a>(bindings: &'a [Binding], ks: &Keystroke) -> Option<&'a Binding> {
    let key = chord_of(ks)?;
    bindings.iter().find(|b| b.key == key)
}

impl CollectionView {
    /// Runs the command of the extension shortcut `ev` is, when one fires
    /// here and now (after Heronite's own keys, `on_key_down`).
    pub(super) fn ext_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &ev.keystroke.modifiers;
        if ev.is_held || !(m.control || m.alt) {
            return false;
        }
        if self.keys_taken() || self.page_modal(cx) || self.typing(window, cx) {
            return false;
        }
        let bindings = current();
        let Some(b) = find(&bindings, &ev.keystroke) else { return false };
        self.run_ext_command_for_user(b.ext_id.clone(), b.command.clone(), cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use gpui_kit::{Keystroke, Modifiers};
    use heronite_data::ui_state::ExtSlotPrefs;
    use heronite_ext::manifest::Manifest;
    use heronite_ext::ExtSnapshot;

    use super::{active, chord_of, find, Binding};
    use crate::ui::hui::{contribution_slot, Contribution};

    fn manifest(id: &str, body: &str) -> Arc<Manifest> {
        let text = format!(
            "api = 1\nid = \"{id}\"\nname = \"Ext {id}\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
             [[contributes.commands]]\nid = \"go\"\nlabel = \"Go {id}\"\n{body}"
        );
        Arc::new(heronite_ext::manifest::parse(&text).unwrap())
    }

    fn binding(key: &str, extra: &str) -> String {
        format!("[[contributes.keybindings]]\ncommand = \"go\"\nkey = \"{key}\"\n{extra}\n")
    }

    fn ks(key: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke { key: key.into(), key_char: None, modifiers }
    }

    fn ctrl_shift() -> Modifiers {
        Modifiers { control: true, shift: true, ..Modifiers::default() }
    }

    fn owner<'a>(bindings: &'a [Binding], key: &Keystroke) -> Option<&'a str> {
        find(bindings, key).map(|b| b.ext_id.as_str())
    }

    fn switched_off(items: &[&str]) -> BTreeMap<String, ExtSlotPrefs> {
        BTreeMap::from([(
            contribution_slot(Contribution::KeyBinding, "", "").0.to_owned(),
            ExtSlotPrefs { hidden: items.iter().map(|s| (*s).to_owned()).collect(), order: Vec::new() },
        )])
    }

    #[test]
    fn a_keystroke_is_written_as_manifests_keep_shortcuts() {
        assert_eq!(chord_of(&ks("i", ctrl_shift())).as_deref(), Some("ctrl+shift+i"));
        assert_eq!(chord_of(&ks("I", ctrl_shift())).as_deref(), Some("ctrl+shift+i"));
        assert_eq!(chord_of(&ks("f5", Modifiers { alt: true, ..Modifiers::default() })).as_deref(), Some("alt+f5"));
        assert_eq!(chord_of(&ks("space", Modifiers::control())), None);
        assert_eq!(chord_of(&ks("e", Modifiers { platform: true, ..Modifiers::default() })), None);
    }

    #[test]
    fn the_first_extension_in_order_has_a_key_and_a_switched_off_one_leaves_it_to_the_next() {
        let m = [
            manifest("aa", &format!("{}{}", binding("ctrl+shift+i", ""), binding("alt+g", ""))),
            manifest("bb", &binding("shift+ctrl+i", "")),
        ];
        let s = ExtSnapshot::default();
        let all = active(&m, &s, &BTreeMap::new());
        assert_eq!(all.len(), 2, "one binding per key");
        assert_eq!(owner(&all, &ks("i", ctrl_shift())), Some("aa"));
        assert_eq!(all[0].label, "Go aa");
        assert_eq!(all[0].key_label(), "Ctrl Shift I");
        assert_eq!(owner(&all, &ks("g", Modifiers { alt: true, ..Modifiers::default() })), Some("aa"));
        assert_eq!(owner(&all, &ks("i", Modifiers::control())), None, "ctrl+i is not ctrl+shift+i");

        let off = active(&m, &s, &switched_off(&["ext:aa.ctrl+shift+i"]));
        assert_eq!(owner(&off, &ks("i", ctrl_shift())), Some("bb"));
        let both = active(&m, &s, &switched_off(&["ext:aa.ctrl+shift+i", "ext:bb.ctrl+shift+i"]));
        assert_eq!(owner(&both, &ks("i", ctrl_shift())), None);
    }

    #[test]
    fn a_shortcut_fires_only_while_its_when_holds_and_only_for_a_running_extension() {
        // Turned off, removed, stopped or in safe mode: not among the manifests.
        assert!(active(&[], &ExtSnapshot::default(), &BTreeMap::new()).is_empty());
        let m = [manifest("aa", &binding("ctrl+e", "when = \"data.ready\""))];
        assert!(active(&m, &ExtSnapshot::default(), &BTreeMap::new()).is_empty());
        let mut ready = ExtSnapshot::default();
        ready.installed_ids.insert("aa".into());
        std::sync::Arc::make_mut(&mut ready.global).insert("aa.ready".into(), serde_json::json!(true));
        assert_eq!(owner(&active(&m, &ready, &BTreeMap::new()), &ks("e", Modifiers::control())), Some("aa"));
    }

    #[test]
    fn heronites_own_shortcuts_never_reach_an_extension() {
        // The manifest check refuses it; a manifest that holds one all the same.
        let mut m = (*manifest("aa", &binding("ctrl+e", ""))).clone();
        m.contributes.keybindings[0].key = "ctrl+k".into();
        assert!(active(&[Arc::new(m)], &ExtSnapshot::default(), &BTreeMap::new()).is_empty());
    }
}
