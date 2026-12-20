//! What keeps MangoHud from showing in some games though it is installed: no 32-bit copy for
//! 32-bit games, no `mangoapp` for games in gamescope, and variables of the user's session that
//! override its settings file.

use std::path::Path;

use crate::probe::Probe;

/// Where Vulkan looks for implicit layers (MangoHud's is `MangoHud.x86_64.json` / `MangoHud.x86.json`).
const LAYER_DIRS: [&str; 5] = [
    "/usr/share/vulkan/implicit_layer.d",
    "/usr/local/share/vulkan/implicit_layer.d",
    "/etc/vulkan/implicit_layer.d",
    // Inside Heronite's Flatpak: the runtime's MangoHud extension.
    "/usr/lib/extensions/vulkan/MangoHud/share/vulkan/implicit_layer.d",
    "/usr/lib/extensions/vulkan/share/vulkan/implicit_layer.d",
];

/// A variable of the session that changes what MangoHud reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Override {
    /// `MANGOHUD_CONFIG` without `read_cfg`: MangoHud reads no settings file at all.
    Config(String),
    /// `MANGOHUD_CONFIGFILE`: MangoHud reads that file, not the user's.
    ConfigFile(String),
    /// `DISABLE_MANGOHUD=1`: the Vulkan layer stays off.
    Disabled,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// What `mangohud --version` says (`v0.8.4`), when it says it.
    pub version: Option<String>,
    /// MangoHud's 64-bit Vulkan layer is installed (`None`: no layer found where Vulkan looks, so
    /// nothing is known about either).
    pub layer_64: Option<bool>,
    pub layer_32: Option<bool>,
    pub gamescope: bool,
    pub mangoapp: bool,
    pub overrides: Vec<Override>,
}

impl Health {
    /// 32-bit games (and 32-bit Windows games outside WoW64) get no HUD.
    pub fn misses_32_bit(&self) -> bool {
        self.layer_64 == Some(true) && self.layer_32 == Some(false)
    }

    /// Games in gamescope get no HUD: gamescope draws it through `mangoapp`.
    pub fn misses_mangoapp(&self) -> bool {
        self.gamescope && !self.mangoapp
    }
}

/// Looks at this computer (a few small files; `mangohud --version` when `version`).
pub fn check(probe: &dyn Probe, version: bool) -> Health {
    let layers: Vec<String> = LAYER_DIRS.iter().flat_map(|d| probe.list_dir(d)).filter(|n| n.starts_with("MangoHud")).collect();
    // The Flatpak's 32-bit layer is merged where this does not look.
    let (layer_64, layer_32) = if layers.is_empty() || heronite_platform::flatpak::active() {
        (None, None)
    } else {
        (Some(layers.iter().any(|n| n.contains("x86_64"))), Some(layers.iter().any(|n| n.ends_with(".x86.json"))))
    };
    Health {
        version: version.then(|| probe.which("mangohud")).flatten().and_then(|bin| version_of(&bin)),
        layer_64,
        layer_32,
        gamescope: probe.which("gamescope").is_some(),
        mangoapp: probe.which("mangoapp").is_some(),
        overrides: overrides(&|k| probe.env_var(k)),
    }
}

fn overrides(var: &dyn Fn(&str) -> Option<String>) -> Vec<Override> {
    let mut out = Vec::new();
    if let Some(c) = var("MANGOHUD_CONFIG").filter(|c| !c.split([',', ':', ';']).any(|o| o.trim() == "read_cfg")) {
        out.push(Override::Config(c));
    }
    if let Some(f) = var("MANGOHUD_CONFIGFILE").filter(|f| !f.trim().is_empty()) {
        out.push(Override::ConfigFile(f));
    }
    if var("DISABLE_MANGOHUD").is_some_and(|v| v.trim() == "1") {
        out.push(Override::Disabled);
    }
    out
}

/// `mangohud --version` (MangoHud 0.8 and later; older ones have no such option).
fn version_of(bin: &str) -> Option<String> {
    if !Path::new(bin).is_file() {
        return None;
    }
    let out = std::process::Command::new(bin).arg("--version").stdin(std::process::Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next()?.trim();
    let looks_like_one = first.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit()) && first.len() < 40;
    (out.status.success() && looks_like_one).then(|| first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;

    #[test]
    fn a_64_bit_layer_alone_misses_32_bit_games() {
        let probe = FakeProbe::new("/h")
            .with_path("/usr/share/vulkan/implicit_layer.d/MangoHud.x86_64.json")
            .with_path("/usr/share/vulkan/implicit_layer.d/other.json");
        let h = check(&probe, false);
        assert_eq!((h.layer_64, h.layer_32), (Some(true), Some(false)));
        assert!(h.misses_32_bit());
        let both = FakeProbe::new("/h")
            .with_path("/usr/share/vulkan/implicit_layer.d/MangoHud.x86_64.json")
            .with_path("/usr/share/vulkan/implicit_layer.d/MangoHud.x86.json");
        assert!(!check(&both, false).misses_32_bit());
        assert!(!check(&FakeProbe::new("/h"), false).misses_32_bit(), "no layer found: nothing to say");
    }

    #[test]
    fn gamescope_without_mangoapp_shows_no_hud() {
        let probe = FakeProbe::new("/h").with_bin("gamescope", "/usr/bin/gamescope");
        assert!(check(&probe, false).misses_mangoapp());
        let with = FakeProbe::new("/h").with_bin("gamescope", "/usr/bin/gamescope").with_bin("mangoapp", "/usr/bin/mangoapp");
        assert!(!check(&with, false).misses_mangoapp());
        assert!(!check(&FakeProbe::new("/h"), false).misses_mangoapp(), "no gamescope: nothing to say");
    }

    #[test]
    fn session_variables_that_override_the_file_are_found() {
        let env =
            |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert_eq!(overrides(&env(&[("MANGOHUD_CONFIG", "fps,ram")])), [Override::Config("fps,ram".into())]);
        assert!(overrides(&env(&[("MANGOHUD_CONFIG", "fps,read_cfg")])).is_empty(), "read_cfg keeps the file");
        assert_eq!(
            overrides(&env(&[("MANGOHUD_CONFIGFILE", "/x.conf"), ("DISABLE_MANGOHUD", "1")])),
            [Override::ConfigFile("/x.conf".into()), Override::Disabled]
        );
    }
}
