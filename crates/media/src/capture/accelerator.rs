use serde::Deserialize;

use super::BIND_DESCRIPTION;

/// A parsed Electron accelerator (`CommandOrControl+Shift+F10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accelerator {
    /// Modifier names as written, in order.
    pub modifiers: Vec<String>,
    /// The key as written (`F10`, `Esc`, `PrintScreen`, `a`).
    pub key: String,
}

/// Parses an Electron-style accelerator. Returns `None` when there is no key
/// (only modifiers, as in `Ctrl+`) or it contains characters that cannot be
/// a key name.
pub fn parse_accelerator(accelerator: &str) -> Option<Accelerator> {
    let mut parts: Vec<&str> = accelerator.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let key = parts.pop()?;
    if !key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b' ' | b'-')) || is_modifier(key) {
        return None;
    }
    Some(Accelerator { modifiers: parts.into_iter().map(str::to_owned).collect(), key: key.to_owned() })
}

fn is_modifier(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "commandorcontrol" | "control" | "ctrl" | "command" | "super" | "meta" | "win" | "windows" | "alt" | "option" | "shift"
    )
}

/// Whether the shortcut backends of this system can register `accelerator`,
/// for a recorder to refuse the keys they cannot (punctuation, a modifier
/// alone) when they are pressed, not when a game starts.
pub fn is_bindable(accelerator: &str) -> bool {
    if cfg!(windows) {
        to_windows_hotkey(accelerator).is_some()
    } else {
        to_hyprland_binding(accelerator).is_some() && to_portal_trigger(accelerator).is_some()
    }
}

/// Hyprland modifier masks (`modmask` in `hyprctl binds -j`).
pub const MOD_SHIFT: u32 = 1;
pub const MOD_CTRL: u32 = 4;
pub const MOD_ALT: u32 = 8;
pub const MOD_SUPER: u32 = 64;

/// How a shortcut is expressed for Hyprland.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HyprlandBinding {
    /// `CTRL + SHIFT + F10`, the string given to `hl.bind` / `hl.unbind`.
    pub keys: String,
    /// The key alone (`F10`).
    pub key: String,
    pub modmask: u32,
}

fn hypr_modifier(name: &str) -> Option<(&'static str, u32)> {
    Some(match name.to_ascii_lowercase().as_str() {
        "commandorcontrol" | "control" | "ctrl" => ("CTRL", MOD_CTRL),
        "command" | "super" | "meta" => ("SUPER", MOD_SUPER),
        "alt" | "option" => ("ALT", MOD_ALT),
        "shift" => ("SHIFT", MOD_SHIFT),
        _ => return None,
    })
}

/// `toHyprlandAccelerator`.
pub fn to_hyprland_binding(accelerator: &str) -> Option<HyprlandBinding> {
    let acc = parse_accelerator(accelerator)?;
    let mut names = Vec::new();
    let mut modmask = 0;
    for m in &acc.modifiers {
        let (name, mask) = hypr_modifier(m)?;
        names.push(name);
        modmask |= mask;
    }
    // Hyprland takes XKB keysym names, whatever their case.
    let key = match acc.key.as_str() {
        "Esc" => "Escape",
        "Up" => "UP",
        "Down" => "DOWN",
        "Left" => "LEFT",
        "Right" => "RIGHT",
        "PrintScreen" => "Print",
        other => named_keysym(other).unwrap_or(other),
    };
    names.push(key);
    Some(HyprlandBinding { keys: names.join(" + "), key: key.to_owned(), modmask })
}

/// Trigger string for the XDG GlobalShortcuts portal
/// (`CTRL+SHIFT+F10`; modifiers `SHIFT CTRL ALT LOGO`, key = XKB keysym name).
pub fn to_portal_trigger(accelerator: &str) -> Option<String> {
    let acc = parse_accelerator(accelerator)?;
    let mut out: Vec<String> = Vec::new();
    for m in &acc.modifiers {
        out.push(
            match m.to_ascii_lowercase().as_str() {
                "commandorcontrol" | "control" | "ctrl" => "CTRL",
                "command" | "super" | "meta" => "LOGO",
                "alt" | "option" => "ALT",
                "shift" => "SHIFT",
                _ => return None,
            }
            .to_owned(),
        );
    }
    out.push(keysym_name(&acc.key));
    Some(out.join("+"))
}

fn named_keysym(key: &str) -> Option<&'static str> {
    Some(match key.to_ascii_lowercase().as_str() {
        "esc" | "escape" => "Escape",
        "printscreen" | "print" => "Print",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "space" => "space",
        "plus" => "plus",
        "minus" | "-" => "minus",
        "enter" | "return" => "Return",
        "backspace" => "BackSpace",
        "pageup" | "page_up" => "Page_Up",
        "pagedown" | "page_down" => "Page_Down",
        "capslock" | "caps_lock" => "Caps_Lock",
        "scrolllock" | "scroll_lock" => "Scroll_Lock",
        "numlock" | "num_lock" => "Num_Lock",
        "tab" => "Tab",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pause" => "Pause",
        "menu" => "Menu",
        _ => return None,
    })
}

fn keysym_name(key: &str) -> String {
    if let Some(mapped) = named_keysym(key) {
        return mapped.to_owned();
    }
    // F1..F24 keep their case; single letters are lowercase keysyms.
    if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
        return key.to_ascii_lowercase();
    }
    let b = key.as_bytes();
    if b.len() >= 2 && (b[0] == b'f' || b[0] == b'F') && b[1..].iter().all(u8::is_ascii_digit) {
        return format!("F{}", &key[1..]);
    }
    key.to_owned()
}

// ---------------------------------------------------------------------------
// Windows `RegisterHotKey`

/// `RegisterHotKey` modifier flags (`MOD_*` of `winuser.h`).
pub const WIN_MOD_ALT: u32 = 0x0001;
pub const WIN_MOD_CONTROL: u32 = 0x0002;
pub const WIN_MOD_SHIFT: u32 = 0x0004;
pub const WIN_MOD_WIN: u32 = 0x0008;
/// Holding the keys down does not repeat the hotkey.
pub const WIN_MOD_NOREPEAT: u32 = 0x4000;

/// How a shortcut is given to Windows' `RegisterHotKey`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowsHotkey {
    /// `MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN` (without `MOD_NOREPEAT`).
    pub modifiers: u32,
    /// The virtual-key code (`VK_F10`).
    pub vk: u32,
}

/// The `RegisterHotKey` modifiers and virtual key of an accelerator; `None`
/// for a modifier or key Windows has no hotkey for.
pub fn to_windows_hotkey(accelerator: &str) -> Option<WindowsHotkey> {
    let acc = parse_accelerator(accelerator)?;
    let mut modifiers = 0;
    for m in &acc.modifiers {
        modifiers |= match m.to_ascii_lowercase().as_str() {
            "commandorcontrol" | "control" | "ctrl" => WIN_MOD_CONTROL,
            "command" | "super" | "meta" | "win" | "windows" => WIN_MOD_WIN,
            "alt" | "option" => WIN_MOD_ALT,
            "shift" => WIN_MOD_SHIFT,
            _ => return None,
        };
    }
    Some(WindowsHotkey { modifiers, vk: virtual_key(&acc.key)? })
}

fn virtual_key(key: &str) -> Option<u32> {
    let lower = key.to_ascii_lowercase();
    let b = lower.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_alphabetic() || b[0].is_ascii_digit()) {
        return Some(u32::from(b[0].to_ascii_uppercase()));
    }
    // F1..F24: VK_F1 = 0x70.
    if b.len() >= 2 && b[0] == b'f' && b[1..].iter().all(u8::is_ascii_digit) {
        let n: u32 = lower[1..].parse().ok()?;
        return (1..=24).contains(&n).then(|| 0x70 + n - 1);
    }
    // num0..num9: VK_NUMPAD0 = 0x60.
    if let Some(d) = lower.strip_prefix("num").filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit()) {
        return Some(0x60 + u32::from(d.as_bytes()[0] - b'0'));
    }
    Some(match lower.as_str() {
        "space" => 0x20,
        "esc" | "escape" => 0x1B,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" | "ins" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "printscreen" | "print" => 0x2C,
        "pause" => 0x13,
        "capslock" => 0x14,
        "numlock" => 0x90,
        "scrolllock" => 0x91,
        "plus" => 0xBB,
        "-" | "minus" => 0xBD,
        "numdec" => 0x6E,
        "numadd" => 0x6B,
        "numsub" => 0x6D,
        "nummult" => 0x6A,
        "numdiv" => 0x6F,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Hyprland bind inspection (`hyprctl binds -j`)

/// One entry of `hyprctl binds -j`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HyprlandBind {
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub modmask: Option<u32>,
    #[serde(default)]
    pub description: Option<String>,
}

impl HyprlandBind {
    /// Same key and modifiers (key compared case-insensitively).
    pub fn is_same_trigger(&self, binding: &HyprlandBinding) -> bool {
        self.key.as_deref().map(str::to_uppercase).as_deref() == Some(binding.key.to_uppercase().as_str())
            && self.modmask == Some(binding.modmask)
    }

    /// One of ours (left behind by a crashed session) with this trigger.
    pub fn is_ours(&self, binding: &HyprlandBinding) -> bool {
        self.is_ours_as(binding, BIND_DESCRIPTION)
    }

    /// [`is_ours`](Self::is_ours) for the bind described as `description`.
    pub fn is_ours_as(&self, binding: &HyprlandBinding, description: &str) -> bool {
        self.description.as_deref() == Some(description) && self.is_same_trigger(binding)
    }

    /// The string `hl.unbind` takes for this bind; `None` for one with
    /// modifiers Heronite never binds (so not one of its own).
    pub fn keys(&self) -> Option<String> {
        let key = self.key.as_deref().filter(|k| !k.is_empty())?;
        let modmask = self.modmask.unwrap_or(0);
        if modmask & !(MOD_SHIFT | MOD_CTRL | MOD_ALT | MOD_SUPER) != 0 {
            return None;
        }
        let mut names: Vec<&str> = [(MOD_CTRL, "CTRL"), (MOD_SUPER, "SUPER"), (MOD_ALT, "ALT"), (MOD_SHIFT, "SHIFT")]
            .iter()
            .filter(|(m, _)| modmask & m != 0)
            .map(|(_, n)| *n)
            .collect();
        names.push(key);
        Some(names.join(" + "))
    }
}

/// The shell command a Hyprland bind runs to send the process `pid`, named
/// `comm` (its `/proc/<pid>/comm`), the signal `signal`. The bind outlives a
/// Heronite that crashed and process ids are reused: the signal, whose
/// default action ends the process that gets it, only goes to one still
/// called `comm`.
pub fn hyprland_signal_command(signal: &str, pid: u32, comm: &str) -> String {
    if comm.is_empty() {
        return format!("kill -{signal} {pid}");
    }
    let quoted = format!("'{}'", comm.replace('\'', r"'\''"));
    format!("grep -qxF -- {quoted} /proc/{pid}/comm 2>/dev/null && kill -{signal} {pid}")
}

/// A temporary bind that runs `command`. `consume`: the focused window (the
/// game) does not get the keys.
pub fn hyprland_bind_expression_as(binding: &HyprlandBinding, command: &str, description: &str, consume: bool) -> String {
    let q = |s: &str| serde_json::to_string(s).expect("string");
    format!(
        "hl.bind({}, hl.dsp.exec_cmd({}), {{ non_consuming = {}, dont_inhibit = true, allow_input_capture = true, description = {} }})",
        q(&binding.keys),
        q(command),
        !consume,
        q(description),
    )
}

/// The Lua expression that removes a bind.
pub fn hyprland_unbind_expression(keys: &str) -> String {
    format!("hl.unbind({})", serde_json::to_string(keys).expect("string"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_accelerators() {
        assert_eq!(
            parse_accelerator("CommandOrControl + Shift+F10"),
            Some(Accelerator { modifiers: vec!["CommandOrControl".into(), "Shift".into()], key: "F10".into() })
        );
        assert_eq!(parse_accelerator("F12").unwrap().modifiers.len(), 0);
        assert!(parse_accelerator("").is_none());
        assert!(parse_accelerator("Ctrl+?").is_none());
        for only_modifiers in ["Ctrl+", "Ctrl++", "Shift", "CommandOrControl+Alt", "Super+shift"] {
            assert!(parse_accelerator(only_modifiers).is_none(), "{only_modifiers}");
        }
    }
}
