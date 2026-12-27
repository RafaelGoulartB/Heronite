//! InputPlumber's DeviceProfile v1 accepts JSON as well as YAML. Start from
//! the user's mappings so hardware shortcuts survive a game override.
use std::collections::BTreeMap;

use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const OUTPUTS: &[(&str, &str)] = &[
    ("xb360", "Xbox 360"),
    ("xbox-series", "Xbox Series"),
    ("xbox-elite", "Xbox Elite"),
    ("ds5", "DualSense"),
    ("ds5-edge", "DualSense Edge"),
    ("deck", "Steam Deck"),
];
// In the daemon's normalized layout North is BTN_X (307), West is BTN_Y (308).
pub const BUTTONS: &[(&str, &str)] = &[
    ("South", "A"),
    ("East", "B"),
    ("North", "X"),
    ("West", "Y"),
    ("LeftBumper", "LB"),
    ("RightBumper", "RB"),
    ("LeftStick", "L3"),
    ("RightStick", "R3"),
    ("Start", "Menu"),
    ("Select", "View"),
    ("Guide", "Guide"),
    ("DPadUp", "↑"),
    ("DPadDown", "↓"),
    ("DPadLeft", "←"),
    ("DPadRight", "→"),
    ("LeftTrigger", "LT"),
    ("RightTrigger", "RT"),
    ("LeftPaddle1", "L4"),
    ("RightPaddle1", "R4"),
    ("LeftPaddle2", "L5"),
    ("RightPaddle2", "R5"),
    ("LeftPaddle3", "L6"),
    ("RightPaddle3", "R6"),
    ("LeftTop", "L Top"),
    ("RightTop", "R Top"),
];
pub const KEYS: &[&str] = &[
    "Space",
    "Enter",
    "Esc",
    "Tab",
    "LeftShift",
    "LeftCtrl",
    "LeftAlt",
    "Backspace",
    "Up",
    "Down",
    "Left",
    "Right",
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];
pub const MOUSE: &[&str] = &["Left", "Right", "Middle", "WheelUp", "WheelDown"];
pub fn label(code: &str) -> &str {
    BUTTONS.iter().chain(OUTPUTS).find(|(id, _)| *id == code).map_or(code, |(_, label)| *label)
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Profile {
    pub output: String,
    pub buttons: BTreeMap<String, String>,
    pub wasd: bool,
    pub pointer: bool,
    // Keep the actual bindings in the original fields. InputPlumber only
    // needs those. Save the displaced bindings so switches survive a restart.
    #[serde(skip_serializing_if = "Presets::empty")]
    pub presets: Presets,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Presets {
    xy: Option<[Option<String>; 2]>,
    keyboard: Option<KeyboardRestore>,
}

impl Presets {
    fn empty(&self) -> bool {
        self.xy.is_none() && self.keyboard.is_none()
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct KeyboardRestore {
    buttons: BTreeMap<String, String>,
    wasd: bool,
    pointer: bool,
}

const KEYBOARD: [(&str, &str); 8] = [
    ("South", "KeySpace"),
    ("East", "KeyE"),
    ("North", "KeyR"),
    ("West", "KeyF"),
    ("Start", "KeyEsc"),
    ("Select", "KeyTab"),
    ("LeftBumper", "MouseRight"),
    ("RightBumper", "MouseLeft"),
];

const X: &str = "North";
const Y: &str = "West";

impl Profile {
    pub fn xy_swapped(&self) -> bool {
        // Plain X ↔ Y bindings are also how the first editor saved the swap.
        self.presets.xy.is_some() || (self.buttons.get(X).is_some_and(|v| v == Y) && self.buttons.get(Y).is_some_and(|v| v == X))
    }

    pub fn set_xy_swapped(&mut self, on: bool) {
        if self.xy_swapped() == on {
            return;
        }
        if on {
            let [x, y] = [self.buttons.remove(X), self.buttons.remove(Y)];
            self.buttons.insert(X.into(), y.as_deref().unwrap_or(Y).into());
            self.buttons.insert(Y.into(), x.as_deref().unwrap_or(X).into());
            if x.is_some() || y.is_some() {
                self.presets.xy = Some([x, y]);
            }
        } else {
            for (key, previous) in [X, Y].into_iter().zip(self.presets.xy.take().unwrap_or_default()) {
                self.buttons.remove(key);
                if let Some(value) = previous {
                    self.buttons.insert(key.into(), value);
                }
            }
        }
    }

    pub fn keyboard_enabled(&self) -> bool {
        self.presets.keyboard.is_some()
            || (self.wasd
                && self.pointer
                && KEYBOARD.iter().all(|&(key, value)| {
                    let binding = match (&self.presets.xy, key) {
                        (Some([x, _]), X) => x.as_ref(),
                        (Some([_, y]), Y) => y.as_ref(),
                        _ => self.buttons.get(key),
                    };
                    binding.is_some_and(|b| b == value)
                }))
    }

    pub fn set_keyboard(&mut self, on: bool) {
        if self.keyboard_enabled() == on {
            return;
        }
        // The swap is always on top, regardless of which switch came first.
        let swapped = self.xy_swapped();
        self.set_xy_swapped(false);
        if on {
            let mut previous = KeyboardRestore { wasd: self.wasd, pointer: self.pointer, ..Default::default() };
            for (key, value) in KEYBOARD {
                if let Some(old) = self.buttons.insert(key.into(), value.into()) {
                    previous.buttons.insert(key.into(), old);
                }
            }
            self.wasd = true;
            self.pointer = true;
            self.presets.keyboard = Some(previous);
        } else {
            let mut previous = self.presets.keyboard.take().unwrap_or_default();
            for (key, value) in KEYBOARD {
                // Keep individual changes made after enabling this preset.
                if self.buttons.get(key).is_some_and(|v| v == value) {
                    self.buttons.remove(key);
                    if let Some(old) = previous.buttons.remove(key) {
                        self.buttons.insert(key.into(), old);
                    }
                }
            }
            self.wasd &= previous.wasd;
            self.pointer &= previous.pointer;
        }
        self.set_xy_swapped(swapped);
    }

    pub fn bind(&mut self, key: &str, dst: &str) {
        if matches!(key, X | Y) {
            self.set_xy_swapped(false);
        }
        if dst.is_empty() {
            self.buttons.remove(key);
        } else {
            self.buttons.insert(key.into(), dst.into());
        }
    }

    pub fn keyboard() -> Self {
        let mut profile = Self::default();
        profile.set_keyboard(true);
        profile
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Original {
    pub yaml: String,
    pub targets: Vec<String>,
}
fn button(code: &str) -> Result<Value> {
    ensure!(BUTTONS.iter().any(|(id, _)| *id == code), "Unknown button {code}");
    Ok(json!({"gamepad":{"button":code}}))
}

fn replace(maps: &mut Vec<Value>, category: &str, key: &str) {
    maps.retain(|m| {
        let event = &m["source_event"]["gamepad"][category];
        event != key && event["name"] != key
    });
}
fn bind(maps: &mut Vec<Value>, source: Value, dest: Value) {
    maps.push(json!({"name":format!("Heronite {}",maps.len()),"source_event":source,"target_events":[dest]}));
}
fn add(targets: &mut Vec<String>, id: &str) {
    if !targets.iter().any(|t| t == id) {
        targets.push(id.to_owned());
    }
}
impl Original {
    pub(crate) fn render(&self, p: &Profile, name: &str, supported: &[String]) -> Result<(String, Vec<String>)> {
        let mut doc: Value = serde_saphyr::from_str(&self.yaml)?;
        ensure!(doc["kind"] == "DeviceProfile" && doc["version"] == 1, "Unsupported InputPlumber profile");
        let mut targets = self.targets.clone();
        if !p.output.is_empty() {
            ensure!(OUTPUTS.iter().any(|(code, _)| *code == p.output) && supported.contains(&p.output), "Unknown output {}", p.output);
            targets.retain(|t| crate::bus::auxiliary(t));
            targets.insert(0, p.output.clone());
        }
        let Some(maps) = doc["mapping"].as_array_mut() else { bail!("Invalid profile mappings") };
        for (src, dst) in &p.buttons {
            let dest = if let Some(key) = dst.strip_prefix("Key") {
                ensure!(KEYS.contains(&key), "Unknown key {key}");
                add(&mut targets, "keyboard");
                json!({"keyboard":dst})
            } else if let Some(mouse) = dst.strip_prefix("Mouse") {
                ensure!(MOUSE.contains(&mouse), "Unknown mouse button {mouse}");
                add(&mut targets, "mouse");
                json!({"mouse":{"button":mouse}})
            } else if matches!(dst.as_str(), "LeftTrigger" | "RightTrigger") {
                json!({"gamepad":{"trigger":{"name":dst}}})
            } else {
                button(dst)?
            };
            replace(maps, "button", src);
            if matches!(src.as_str(), "LeftTrigger" | "RightTrigger") {
                replace(maps, "trigger", src);
                bind(maps, json!({"gamepad":{"trigger":{"name":src,"deadzone":0.3}}}), dest.clone());
            }
            bind(maps, button(src)?, dest);
        }
        if p.wasd {
            add(&mut targets, "keyboard");
            replace(maps, "axis", "LeftStick");
            for (direction, key) in [("up", "KeyW"), ("left", "KeyA"), ("down", "KeyS"), ("right", "KeyD")] {
                bind(maps, json!({"gamepad":{"axis":{"name":"LeftStick","direction":direction,"deadzone":0.3}}}), json!({"keyboard":key}));
            }
        }
        if p.pointer {
            add(&mut targets, "mouse");
            replace(maps, "axis", "RightStick");
            bind(maps, json!({"gamepad":{"axis":{"name":"RightStick"}}}), json!({"mouse":{"motion":{"speed_pps":800}}}));
        }
        doc["name"] = json!(name);
        // Apply targets separately only when needed. Reloading a profile must
        // not make a game lose an already active controller.
        doc.as_object_mut().unwrap().remove("target_devices");
        Ok((serde_json::to_string(&doc)?, targets))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom() -> Profile {
        let mut p = Profile { output: "ds5".into(), wasd: true, ..Default::default() };
        p.bind(X, "KeyQ");
        p.bind(Y, "LeftStick");
        p.bind("RightPaddle1", "MouseLeft");
        p.bind("South", "KeyT");
        p
    }

    #[test]
    fn switch_twice_restores_custom_and_implicit_bindings() {
        for original in [Profile::default(), custom()] {
            let mut p = original.clone();
            p.set_xy_swapped(true);
            assert!(p.xy_swapped());
            assert_eq!(p.buttons[X], original.buttons.get(Y).map(String::as_str).unwrap_or(Y));
            p.set_xy_swapped(false);
            assert_eq!(p, original);
            p.set_keyboard(true);
            assert!(p.keyboard_enabled() && p.wasd && p.pointer);
            assert_eq!(p.output, original.output);
            assert_eq!(p.buttons.get("RightPaddle1"), original.buttons.get("RightPaddle1"));
            p.set_keyboard(false);
            assert_eq!(p, original);
        }
    }

    #[test]
    fn both_switches_can_be_turned_off_in_either_order_after_save() {
        let original = custom();
        for swap_first in [true, false] {
            for undo_swap_first in [true, false] {
                let mut p = original.clone();
                p.set_xy_swapped(swap_first);
                p.set_keyboard(true);
                p.set_xy_swapped(true);
                assert_eq!(p.buttons[X], "KeyF");
                assert_eq!(p.buttons[Y], "KeyR");
                let mut p: Profile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
                assert!(p.xy_swapped() && p.keyboard_enabled());
                if undo_swap_first {
                    p.set_xy_swapped(false);
                    assert_eq!(p.buttons[X], "KeyR");
                    assert!(p.keyboard_enabled());
                }
                p.set_keyboard(false);
                assert_eq!(p.xy_swapped(), !undo_swap_first);
                p.set_xy_swapped(false);
                assert_eq!(p, original);
            }
        }
    }

    #[test]
    fn new_edits_survive_turning_off_keyboard_and_mouse() {
        let mut p = custom();
        p.set_keyboard(true);
        p.bind("South", "KeyP");
        p.bind("LeftPaddle1", "LeftTrigger");
        p.output = "xb360".into();
        p.wasd = false;
        p.set_keyboard(false);
        assert_eq!(p.buttons["South"], "KeyP");
        assert_eq!(p.buttons["LeftPaddle1"], "LeftTrigger");
        assert_eq!(p.output, "xb360");
        assert!(!p.wasd);
        p.set_xy_swapped(true);
        p.bind(X, "KeyA");
        assert!(!p.xy_swapped());
        assert_eq!(p.buttons[Y], "LeftStick");
    }

    #[test]
    fn old_profiles_have_working_switches_without_changing_their_wire_format() {
        let mut p: Profile = serde_json::from_str(r#"{"buttons":{"North":"West","West":"North"}}"#).unwrap();
        assert!(p.xy_swapped());
        p.set_xy_swapped(false);
        assert_eq!(p, Profile::default());
        let mut old = serde_json::to_value(Profile::keyboard()).unwrap();
        old.as_object_mut().unwrap().remove("presets");
        let mut p: Profile = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(&p).unwrap(), old);
        assert!(p.keyboard_enabled());
        p.set_keyboard(false);
        assert_eq!(p, Profile::default());
    }

    #[test]
    fn keyboard_preset_triggers_and_paddles_have_typed_events() {
        let original = Original {
            yaml: "version: 1\nkind: DeviceProfile\nname: Default\ntarget_devices: [xb360]\nmapping: []".into(),
            targets: vec!["xb360".into()],
        };
        let mut p = Profile::keyboard();
        p.buttons.insert("RightPaddle1".into(), "RightTrigger".into());
        p.buttons.insert("LeftTrigger".into(), "MouseLeft".into());
        let (doc, targets) = original.render(&p, "Game", &[]).unwrap();
        assert!(targets.contains(&"keyboard".into()) && targets.contains(&"mouse".into()));
        let value: Value = serde_saphyr::from_str(&doc).unwrap();
        assert!(value.get("target_devices").is_none());
        let maps = value["mapping"].as_array().unwrap();
        assert!(maps.iter().any(|m| m["source_event"]["gamepad"]["button"] == "RightPaddle1"
            && m["target_events"][0]["gamepad"]["trigger"]["name"] == "RightTrigger"));
        assert!(maps.iter().any(
            |m| m["source_event"]["gamepad"]["trigger"]["name"] == "LeftTrigger" && m["target_events"][0]["mouse"]["button"] == "Left"
        ));
        assert_eq!(maps.iter().filter(|m| m["source_event"]["gamepad"]["axis"]["name"] == "LeftStick").count(), 4);
        assert!(maps.iter().any(|m| m["target_events"][0]["mouse"]["motion"]["speed_pps"] == 800));
    }

    #[test]
    fn replaces_matching_sources_only_and_keeps_auxiliary_targets() {
        let original=Original{yaml:"version: 1\nkind: DeviceProfile\nname: Custom\nmapping:\n- {name: old, source_event: {gamepad: {button: North}}, target_events: []}\n- {name: keep, source_event: {gamepad: {button: Guide}}, target_events: []}".into(),targets:vec!["ds5".into(),"touchpad".into()]};
        let mut p = Profile { output: "xb360".into(), ..Default::default() };
        p.set_xy_swapped(true);
        p.buttons.insert("LeftPaddle1".into(), "KeySpace".into());
        let (doc, targets) = original.render(&p, "Heronite", &["xb360".into()]).unwrap();
        assert_eq!(targets, ["xb360", "touchpad", "keyboard"]);
        let v: Value = serde_json::from_str(&doc).unwrap();
        assert_eq!(v["mapping"][0]["name"], "keep");
        assert_eq!(v["mapping"][1]["target_events"][0]["keyboard"], "KeySpace");
        assert_eq!(v["mapping"][2]["target_events"][0]["gamepad"]["button"], "West");
        p.set_xy_swapped(false);
        assert_eq!(p.buttons.len(), 1);
        p.output = "null".into();
        assert!(original.render(&p, "test", &["null".into()]).is_err());
    }
}
