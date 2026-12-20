//! The MangoHud parameters Heronite knows, in the order MangoHud draws its HUD's rows (its legacy
//! layout's order, so a file converted from it looks the same), each followed by what changes it.

/// Where a parameter belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Frames,
    Gpu,
    Cpu,
    Memory,
    System,
    Look,
    Colours,
    Graphics,
    Keys,
    Logging,
}

impl Group {
    /// What the HUD shows (rows and what changes them), not how it looks or behaves.
    pub fn is_element(self) -> bool {
        matches!(self, Group::Frames | Group::Gpu | Group::Cpu | Group::Memory | Group::System)
    }
}

/// What a parameter does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Makes a row of the HUD (its line's place is the row's place).
    Row,
    /// A switch that changes a row or the HUD (where its line is does not matter).
    Switch,
    /// `key=value`.
    Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Param {
    pub key: &'static str,
    pub group: Group,
    pub kind: Kind,
    /// MangoHud's own value (what shows when the file does not set it).
    pub default: Option<&'static str>,
}

const fn row(key: &'static str, group: Group) -> Param {
    Param { key, group, kind: Kind::Row, default: None }
}

const fn switch(key: &'static str, group: Group) -> Param {
    Param { key, group, kind: Kind::Switch, default: None }
}

const fn value(key: &'static str, group: Group, default: &'static str) -> Param {
    Param { key, group, kind: Kind::Value, default: Some(default) }
}

use Group::*;

/// Every parameter Heronite writes in its place; the others stay at the end of the file, in
/// their order (`custom_text` and the `exec` after it, say).
pub const ALL: &[Param] = &[
    row("time", System),
    switch("time_no_label", System),
    row("version", System),
    row("gpu_stats", Gpu),
    switch("gpu_temp", Gpu),
    switch("gpu_junction_temp", Gpu),
    switch("gpu_core_clock", Gpu),
    switch("gpu_power", Gpu),
    switch("gpu_fan", Gpu),
    switch("gpu_voltage", Gpu),
    switch("gpu_load_change", Gpu),
    row("cpu_stats", Cpu),
    switch("cpu_temp", Cpu),
    switch("cpu_power", Cpu),
    switch("cpu_mhz", Cpu),
    switch("cpu_load_change", Cpu),
    row("core_load", Cpu),
    switch("core_bars", Cpu),
    row("io_read", Memory),
    row("io_write", Memory),
    row("vram", Gpu),
    switch("gpu_mem_temp", Gpu),
    switch("gpu_mem_clock", Gpu),
    row("proc_vram", Gpu),
    row("ram", Memory),
    switch("swap", Memory),
    row("procmem", Memory),
    row("cgroup_mem", Memory),
    row("network", System),
    row("battery", System),
    switch("battery_icon", System),
    switch("battery_watt", System),
    switch("battery_time", System),
    row("fan", System),
    row("fsr", System),
    row("hdr", System),
    row("throttling_status", Gpu),
    row("fps", Frames),
    switch("frametime", Frames),
    switch("fps_color_change", Frames),
    row("graphs", Frames),
    row("fps_metrics", Frames),
    row("fps_only", Frames),
    row("engine_version", System),
    switch("engine_short_names", System),
    row("gpu_name", Gpu),
    row("vulkan_driver", Gpu),
    row("arch", System),
    row("wine", System),
    row("frame_timing", Frames),
    switch("histogram", Frames),
    row("frame_count", Frames),
    row("debug", System),
    row("gamemode", System),
    row("vkbasalt", System),
    row("show_fps_limit", Frames),
    row("resolution", System),
    row("device_battery", System),
    row("media_player", System),
    row("exec_name", System),
    row("duration", System),
    row("winesync", System),
    row("present_mode", Frames),
    row("refresh_rate", System),
    row("display_server", System),
    row("fex_stats", System),
    row("ftrace", System),
    value("position", Look, "top-left"),
    value("offset_x", Look, "0"),
    value("offset_y", Look, "0"),
    switch("horizontal", Look),
    switch("horizontal_stretch", Look),
    value("table_columns", Look, "3"),
    switch("hud_compact", Look),
    switch("hud_no_margin", Look),
    value("font_size", Look, "24"),
    value("round_corners", Look, "0"),
    value("background_alpha", Look, "0.5"),
    switch("text_outline", Look),
    switch("temp_fahrenheit", Look),
    value("text_color", Colours, "FFFFFF"),
    value("background_color", Colours, "020202"),
    value("gpu_color", Colours, "2E9762"),
    value("cpu_color", Colours, "2E97CB"),
    value("vram_color", Colours, "AD64C1"),
    value("ram_color", Colours, "C26693"),
    value("engine_color", Colours, "EB5B5B"),
    value("io_color", Colours, "A491D3"),
    value("frametime_color", Colours, "00FF00"),
    value("wine_color", Colours, "EB5B5B"),
    value("battery_color", Colours, "FF9078"),
    value("vsync", Graphics, "-1"),
    value("gl_vsync", Graphics, "-2"),
    value("af", Graphics, "-1"),
    switch("bicubic", Graphics),
    switch("trilinear", Graphics),
    switch("retro", Graphics),
    value("toggle_hud", Keys, "Shift_R+F12"),
    value("toggle_hud_position", Keys, "Shift_R+F11"),
    value("toggle_logging", Keys, "Shift_L+F2"),
    value("reload_cfg", Keys, "Shift_L+F4"),
    value("output_folder", Logging, ""),
    value("log_duration", Logging, "0"),
];

/// The rows MangoHud draws when a file does not say `legacy_layout=0` and turns none of them off.
pub const LEGACY_DEFAULTS: [&str; 4] = ["gpu_stats", "cpu_stats", "fps", "frame_timing"];

/// Switches that are on until the file turns them off (`key=0`).
const ON_BY_DEFAULT: [&str; 3] = ["frametime", "text_outline", "horizontal_stretch"];

/// Rows MangoHud draws whenever their key is listed with a value, whatever it says (lists like
/// `graphs=gpu_load,cpu_load`, or rows that ignore their switch).
const LISTED_IS_ON: [&str; 11] = [
    "hdr",
    "refresh_rate",
    "winesync",
    "present_mode",
    "network",
    "graphs",
    "duration",
    "fps_metrics",
    "device_battery",
    "ftrace",
    "fex_stats",
];

pub fn find(key: &str) -> Option<&'static Param> {
    ALL.iter().find(|p| p.key == key)
}

/// Where `key` is in [`ALL`] (MangoHud's order of rows, then the rest).
pub fn rank(key: &str) -> Option<usize> {
    ALL.iter().position(|p| p.key == key)
}

/// Rows MangoHud draws once per line of them: every line is kept.
pub fn repeats(key: &str) -> bool {
    key == "graphs"
}

pub fn on_by_default(key: &str) -> bool {
    ON_BY_DEFAULT.contains(&key)
}

pub fn listed_is_on(key: &str) -> bool {
    LISTED_IS_ON.contains(&key)
}

pub fn is_row(key: &str) -> bool {
    find(key).is_some_and(|p| p.kind == Kind::Row)
}

/// MangoHud's own value of `key` (`None`: a switch or a row).
pub fn default_of(key: &str) -> Option<&'static str> {
    find(key).and_then(|p| p.default)
}

/// A colour as MangoHud reads it: six hex digits, no `#`.
pub fn colour(value: &str) -> Option<(u8, u8, u8)> {
    let v = value.trim().trim_start_matches("0x").trim_start_matches("0X");
    if v.len() != 6 || !v.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(v, 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

/// `(r, g, b)` as MangoHud writes a colour.
pub fn colour_text((r, g, b): (u8, u8, u8)) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

/// The positions MangoHud knows, in reading order.
pub const POSITIONS: [&str; 8] =
    ["top-left", "top-center", "top-right", "middle-left", "middle-right", "bottom-left", "bottom-center", "bottom-right"];

/// Whether `keys` is a key combination MangoHud can read: XKB key names joined with `+`
/// (`Shift_R+F12`). `#`, `,` and spaces would break the line.
pub fn valid_keys(keys: &str) -> bool {
    !keys.is_empty() && keys.split('+').all(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}
