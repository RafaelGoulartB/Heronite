use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_launch::{fps_limit, gpu, lsfg, mako};
use serde_json::{Map, Value};

use super::layout::Setting;
use super::logic::Section;
use super::{SettingsPanel, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, ButtonKind};
use heronite_i18n::tr;

/// One value as the user sees it: what it is saved as. Where it shows is
/// [`Setting::groups`].
pub(super) struct Group {
    /// The row, input or setting key that shows it.
    pub id: &'static str,
    pub keys: &'static [&'static str],
    /// Its row gets the reset icon when changed. Plain settings (a switch
    /// anyone can flip back, a text box to empty) don't, so the categories
    /// don't fill up with icons; "Changed" and "Reset this category" still
    /// cover them.
    pub button: bool,
}

const fn g(id: &'static str, keys: &'static [&'static str]) -> Group {
    Group { id, keys, button: false }
}

const fn t(id: &'static str, keys: &'static [&'static str]) -> Group {
    Group { id, keys, button: true }
}

const FRAME_GEN_KEYS: [&str; lsfg::INHERITED_KEYS.len() + mako::INHERITED_KEYS.len()] = {
    let mut out = [""; lsfg::INHERITED_KEYS.len() + mako::INHERITED_KEYS.len()];
    let mut i = 0;
    while i < out.len() {
        out[i] =
            if i < lsfg::INHERITED_KEYS.len() { lsfg::INHERITED_KEYS[i] } else { mako::INHERITED_KEYS[i - lsfg::INHERITED_KEYS.len()] };
        i += 1;
    }
    out
};

const GROUPS: &[Group] = &[
    t("wine-version", &["wineVersion"]),
    g("crossoverBottle", &["wineCrossoverBottle"]),
    g("umuId", &[heronite_launch::umu_ids::KEY]),
    t("autoInstallDxvk", &["autoInstallDxvk"]),
    t("autoInstallVkd3d", &["autoInstallVkd3d"]),
    t("autoInstallDxvkNvapi", &["autoInstallDxvkNvapi"]),
    t("preferSystemLibs", &["preferSystemLibs"]),
    t("sync", &["enableEsync", "enableFsync", "enableNtsync"]),
    t("enableWineWayland", &["enableWineWayland"]),
    g("enableHDR", &["enableHDR"]),
    t("enableWoW64", &["enableWoW64"]),
    g("battlEyeRuntime", &["battlEyeRuntime"]),
    g("eacRuntime", &["eacRuntime"]),
    t(heronite_steam::options::KEY_NVAPI, &[heronite_steam::options::KEY_NVAPI]),
    t(heronite_steam::options::KEY_WINED3D, &[heronite_steam::options::KEY_WINED3D]),
    g("showFps", &["showFps"]),
    g("showMangohud", &["showMangohud"]),
    g(fps_limit::KEY_MANGOHUD_HIDDEN, &[fps_limit::KEY_MANGOHUD_HIDDEN]),
    t("fps", &[fps_limit::KEY_LIMIT, fps_limit::KEY_METHOD, fps_limit::KEY_SMOOTH, fps_limit::KEY_NO_FOCUS]),
    t("frame-gen", &FRAME_GEN_KEYS),
    g("enableFSR", &["enableFSR"]),
    t("fsr-sharpness", &["maxSharpness"]),
    t("gamescope", &["gamescope"]),
    g("useGameMode", &["useGameMode"]),
    g(heronite_launch::keep_awake::KEY, &[heronite_launch::keep_awake::KEY]),
    t(heronite_launch::env::KEY_PREFER_SDL, &[heronite_launch::env::KEY_PREFER_SDL]),
    t("gpu-device", &[gpu::KEY_DEVICE, gpu::KEY_PRIME]),
    t("gpu-preference", &[gpu::KEY_PREFERENCE]),
    g(gpu::KEY_SMOOTH_MOTION, &[gpu::KEY_SMOOTH_MOTION]),
    g(gpu::KEY_REFLEX, &[gpu::KEY_REFLEX]),
    t(gpu::KEY_SHADER_CACHE, &[gpu::KEY_SHADER_CACHE]),
    t(gpu::KEY_DLSS_UPGRADE, &[gpu::KEY_DLSS_UPGRADE]),
    t("gpu-dlss-preset", &[gpu::KEY_DLSS_PRESET]),
    g(gpu::KEY_DLSS_INDICATOR, &[gpu::KEY_DLSS_INDICATOR]),
    t(gpu::KEY_FSR4_UPGRADE, &[gpu::KEY_FSR4_UPGRADE]),
    g(gpu::KEY_FSR4_INDICATOR, &[gpu::KEY_FSR4_INDICATOR]),
    t(gpu::KEY_XESS_UPGRADE, &[gpu::KEY_XESS_UPGRADE]),
    g(gpu::KEY_ANTI_LAG, &[gpu::KEY_ANTI_LAG]),
    t(gpu::KEY_GLTHREAD, &[gpu::KEY_GLTHREAD]),
    t("gpu-vsync", &[gpu::KEY_VSYNC]),
    t("gpu-vendor", &[gpu::KEY_VENDOR]),
    t("gpu-vram", &[gpu::KEY_VRAM]),
    g("launch-option", &[heronite_launch::launch_option::KEY]),
    g("launcherArgs", &["launcherArgs"]),
    g("offlineMode", &["offlineMode"]),
    g("ignoreGameUpdates", &["ignoreGameUpdates"]),
    g("language", &["language"]),
    g("beforeScript", &["beforeLaunchScriptPath"]),
    g("afterScript", &["afterLaunchScriptPath"]),
    g("companions", &[heronite_launch::companions::KEY]),
    g("antimicrox", &[heronite_launch::antimicrox::KEY]),
    g("targetExe", &["targetExe"]),
    g("verboseLogs", &["verboseLogs"]),
    t("steam-runtime", &["steamRuntime"]),
    t("disableUMU", &["disableUMU"]),
    g("wrapperOptions", &["wrapperOptions"]),
    g("enviromentOptions", &["enviromentOptions"]),
    g("shared-folders", &[heronite_launch::shared_folders::KEY]),
    g(heronite_launch::mangohud::steam::KEY, &[heronite_launch::mangohud::steam::KEY]),
    g("sandbox", &[heronite_launch::sandbox::KEY, heronite_launch::sandbox::filesystem::KEY]),
    g("autoSyncSaves", &["autoSyncSaves"]),
    g("enableQuickSavesMenu", &["enableQuickSavesMenu"]),
];

/// Values Game defaults cannot compare: the Wine found first is the default,
/// and the language is the app's own.
const NO_FACTORY_VALUE: [&str; 2] = ["wine-version", "language"];

pub(super) fn group(id: &str) -> Option<&'static Group> {
    GROUPS.iter().find(|g| g.id == id)
}

#[cfg(test)]
pub(super) fn ids() -> impl Iterator<Item = &'static str> {
    GROUPS.iter().map(|g| g.id)
}

/// The switch `id` is under: its row shows only while that one is on.
fn parent(id: &str) -> Option<&'static str> {
    match id {
        fps_limit::KEY_MANGOHUD_HIDDEN | heronite_launch::mangohud::steam::KEY => Some("showMangohud"),
        "fsr-sharpness" => Some("enableFSR"),
        "gpu-dlss-preset" | gpu::KEY_DLSS_INDICATOR => Some(gpu::KEY_DLSS_UPGRADE),
        gpu::KEY_FSR4_INDICATOR => Some(gpu::KEY_FSR4_UPGRADE),
        _ => None,
    }
}

fn implicit(key: &str) -> Value {
    match key {
        heronite_launch::keep_awake::KEY | "verboseLogs" => Value::Bool(true),
        fps_limit::KEY_METHOD => Value::String(fps_limit::Method::Auto.id().into()),
        _ => Value::Null,
    }
}

fn norm(key: &str, v: Option<&Value>) -> Value {
    let v = v.filter(|v| !v.is_null()).cloned().unwrap_or_else(|| implicit(key));
    match v {
        Value::Bool(false) => Value::Null,
        Value::String(s) if s.trim().is_empty() => Value::Null,
        Value::String(s) => Value::String(s.trim().to_string()),
        Value::Number(n) if n.as_f64() == Some(0.0) => Value::Null,
        Value::Number(n) => Value::String(n.to_string()),
        Value::Array(a) if a.is_empty() => Value::Null,
        Value::Object(o) if o.is_empty() => Value::Null,
        v => v,
    }
}

fn print(group: &Group, m: &Map<String, Value>) -> String {
    match group.id {
        // The FPS limit also reads Heroic's old limiters.
        "fps" => format!("{:?}", fps_limit::FpsLimit::from_map(m)),
        "sandbox" => format!(
            "{:?} {:?}",
            heronite_launch::sandbox::Sandbox::from_map(m),
            heronite_launch::sandbox::filesystem::FilesystemPolicy::from_value(m.get(heronite_launch::sandbox::filesystem::KEY))
        ),
        "frame-gen" => format!("{:?} {:?}", lsfg::Lsfg::from_map(m), mako::Mako::from_map(m)),
        "gpu-device" => {
            let g = gpu::Gpu::from_map(m);
            format!("{}|{}", g.device, g.dedicated && g.device.is_empty())
        }
        "gamescope" => {
            let mut o = gamescope_defaults();
            if let Some(Value::Object(saved)) = m.get("gamescope") {
                o.extend(saved.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            // The limiter fields belong to the FPS limit.
            for f in fps_limit::LEGACY_GAMESCOPE {
                o.remove(f);
            }
            let fields: Vec<String> = o.iter().map(|(k, v)| format!("{k}={}", norm(k, Some(v)))).collect();
            fields.join(";")
        }
        _ => group.keys.iter().map(|k| norm(k, m.get(*k)).to_string()).collect::<Vec<_>>().join("|"),
    }
}

fn gamescope_defaults() -> Map<String, Value> {
    match serde_json::json!({
        "enableUpscaling": false, "enableLimiter": false, "enableForceGrabCursor": false, "windowType": "fullscreen",
        "gameWidth": "", "gameHeight": "", "upscaleHeight": "", "upscaleWidth": "", "upscaleMethod": "fsr",
        "enableHdr": false, "sharpness": "", "fpsLimiter": "", "fpsLimiterNoFocus": "", "additionalOptions": ""
    }) {
        Value::Object(o) => o,
        _ => unreachable!(),
    }
}

fn off_like(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Bool(_)) => Value::Bool(false),
        Some(Value::String(_)) => Value::String(String::new()),
        Some(Value::Number(_)) => Value::from(0),
        Some(Value::Array(_)) => Value::Array(Vec::new()),
        Some(Value::Object(_)) => Value::Object(Map::new()),
        _ => Value::Null,
    }
}

/// Persist a choice as a unit, including switches that didn't move (e.g.
/// switching from Auto to NTSync). Returning to the inherited choice clears
/// every key of the group, even those already equal to the default.
pub(super) fn game_edits(batch: &mut Vec<(String, Value)>, settings: &Map<String, Value>, base: &Map<String, Value>) {
    for group in GROUPS {
        if group.id == "sandbox" || !batch.iter().any(|(k, _)| group.keys.contains(&k.as_str())) {
            continue;
        }
        if !group.keys.iter().all(|k| heronite_data::game_config::inherits(k)) {
            continue;
        }
        // A legacy gamescope limiter belongs to FPS, so the settings
        // comparison deliberately hides it. Preserve an explicit opt-out.
        if group.id == "gamescope"
            && fps_limit::LEGACY_GAMESCOPE.iter().any(|&k| {
                let field = |m: &Map<String, Value>| norm(k, m.get("gamescope").and_then(|g| g.get(k)));
                field(settings) != field(base)
            })
        {
            continue;
        }
        let reset = print(group, settings) == print(group, base);
        if reset && group.id == "fps" {
            // Editing a limit disables the legacy limiters. Only drop the
            // modern keys if the same cap still applies after reloading.
            let mut restored = settings.clone();
            for &key in group.keys {
                restored.remove(key);
                if let Some(value) = base.get(key) {
                    restored.insert(key.into(), value.clone());
                }
            }
            if fps_limit::FpsLimit::from_map(&restored) != fps_limit::FpsLimit::from_map(base) {
                continue;
            }
        }
        if reset && !(group.id == "sync" && heronite_data::game_config::ntsync_by_variable(settings)) {
            batch.retain(|(key, _)| !group.keys.contains(&key.as_str()));
            batch.extend(group.keys.iter().map(|&key| (key.into(), Value::Null)));
            continue;
        }
        // A selector can be encoded by several switches. Persist them
        // together so a later global change cannot select a different mode.
        let switches = match group.id {
            "sync" | "gpu-device" => group.keys,
            "frame-gen" => &[mako::KEY_ENABLED, lsfg::KEY_ENABLED],
            _ => continue,
        };
        if batch.iter().any(|(key, _)| switches.contains(&key.as_str())) {
            batch.retain(|(key, _)| !switches.contains(&key.as_str()));
            for &key in switches {
                let value = settings.get(key).cloned().unwrap_or_else(|| {
                    if key == gpu::KEY_DEVICE {
                        Value::String(String::new())
                    } else {
                        Value::Bool(false)
                    }
                });
                batch.push((key.into(), value));
            }
        }
    }
}

impl SettingsPanel {
    /// Whether `group` differs from what it would be on its own: the game
    /// defaults for a game, what Heronite ships with for the defaults.
    /// What only counts under a switch does not while that one is off.
    pub(super) fn changed(&self, group: &Group) -> bool {
        parent(group.id).is_none_or(|switch| self.flag(switch, false)) && self.differs(group)
    }

    fn differs(&self, group: &Group) -> bool {
        if !self.is_game() && NO_FACTORY_VALUE.contains(&group.id) {
            return false;
        }
        self.inherited.as_ref().is_some_and(|base| print(group, &self.settings) != print(group, base))
    }

    fn changed_groups(&self, settings: &[Setting]) -> Vec<&'static Group> {
        settings.iter().flat_map(|s| s.groups()).filter_map(|id| group(id)).filter(|g| self.changed(g)).collect()
    }

    /// Whether `setting` (or one of its sub-settings) is changed.
    pub(super) fn setting_changed(&self, setting: Setting) -> bool {
        !self.changed_groups(&[setting]).is_empty()
    }

    fn changed_in(&self, section: Section) -> Vec<&'static Group> {
        self.changed_groups(&self.settings_of(section))
    }

    /// How many settings of `section` are changed.
    pub fn changed_count(&self, section: Section) -> usize {
        self.settings_of(section).into_iter().filter(|s| self.setting_changed(*s)).count()
    }

    fn reset_values(&self, groups: &[&Group]) -> Vec<(&'static str, Value)> {
        let Some(base) = self.inherited.as_ref() else { return Vec::new() };
        let mut out = Vec::new();
        for g in groups {
            for key in g.keys {
                let value = match base.get(*key).filter(|v| !v.is_null()) {
                    Some(v) => v.clone(),
                    None => match implicit(key) {
                        Value::Null => off_like(self.settings.get(*key)),
                        v => v,
                    },
                };
                if self.settings.get(*key) != Some(&value) {
                    out.push((*key, value));
                }
            }
        }
        out
    }

    /// Sets the groups back to the defaults. DXVK and its kind are installed
    /// or removed like their switches do.
    pub(super) fn reset(&mut self, groups: &[&Group], cx: &mut Context<Self>) {
        // With what is under them: a switch that comes back on brings those too.
        let resets = |key: &str| groups.iter().any(|g| g.keys.contains(&key));
        let under = GROUPS.iter().filter(|g| parent(g.id).is_some_and(resets) && self.differs(g));
        let groups: Vec<&Group> = groups.iter().copied().chain(under).collect();
        if groups.iter().any(|group| group.id == "sandbox") {
            self.inherit_sandbox(cx);
            self.inherit_filesystem(cx);
        }
        let mut plain = Vec::new();
        let other: Vec<_> = groups.into_iter().filter(|group| group.id != "sandbox").collect();
        for (key, value) in self.reset_values(&other) {
            if super::wine::prefix_tool(key).is_some() {
                if value.as_bool().unwrap_or(false) != self.flag(key, false) {
                    self.toggle(key, false, cx);
                }
            } else {
                plain.push((key, value));
            }
        }
        if !plain.is_empty() {
            self.set_all(plain, cx);
        }
        // A text field still holds what it had: `render` fills it again.
        self.inputs_stale = true;
        self.notice = None;
        self.confirm_reset = false;
        cx.notify();
    }

    /// A field (label above its control) with the reset button at the right
    /// end of the label line when its group differs from the defaults.
    pub(super) fn marked(&self, id: &str, el: impl IntoElement, cx: &mut Context<Self>) -> Div {
        div().relative().child(el).children(self.reset_button(id, cx).map(|b| b.absolute().top(px(-3.)).right(px(0.))))
    }

    /// A caption whose card is one setting (lists, gamescope),
    /// with the reset button after the text when it changed.
    pub(super) fn marked_heading(&self, text: &str, id: &str, cx: &mut Context<Self>) -> Div {
        let caption = super::parts::heading(text);
        match self.reset_button(id, cx) {
            Some(b) => caption.flex().items_center().gap(px(6.)).child(b),
            None => caption,
        }
    }

    /// Bare ↺ (accent under the pointer) that sets the group of `id` back to
    /// the defaults; `None` while it has not changed or is a plain setting
    /// (outside "Changed").
    pub(super) fn reset_button(&self, id: &str, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        // "Changed" lists what to undo: there every one has its icon.
        let g = group(id).filter(|g| (g.button || self.view == View::Changed) && self.changed(g))?;
        let hover = SharedString::from(format!("reset-{}", g.id));
        Some(
            div()
                .id(hover.clone())
                .group(hover.clone())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(theme::ink_a(0.06)))
                .child(crate::ui::icon(Icon::Replay, px(15.), theme::text_dim()).group_hover(hover, |s| s.text_color(theme::accent())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.reset(&[g], cx);
                })),
        )
    }

    /// Whether the category shown has settings that differ from the defaults.
    pub fn tab_changed(&self) -> bool {
        !self.changed_in(self.section).is_empty()
    }

    /// Whether "Reset this category" is waiting for its answer.
    pub fn asking_reset(&self) -> bool {
        self.confirm_reset
    }

    /// Starts the question before "Reset this category".
    pub fn ask_reset(&mut self, cx: &mut Context<Self>) {
        self.confirm_reset = true;
        cx.notify();
    }

    /// Drops the question; true when there was one (Esc, Cancel, B).
    pub fn cancel_reset(&mut self, cx: &mut Context<Self>) -> bool {
        let asking = std::mem::take(&mut self.confirm_reset);
        if asking {
            cx.notify();
        }
        asking
    }

    /// The footer row that replaces "Reset this category" while it is being
    /// asked: what will happen, Cancel and the danger button.
    pub fn reset_question(panel: &Entity<Self>, id: &'static str) -> Div {
        let (no, yes) = (panel.clone(), panel.clone());
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .text_color(theme::text_muted())
                    .child(tr!("This category's changed settings go back to the defaults.")),
            )
            .child(action_button(SharedString::from(format!("{id}-no")), ButtonKind::Ghost, tr!("Cancel"), true, move |_, _, cx| {
                no.update(cx, |p, cx| {
                    p.cancel_reset(cx);
                })
            }))
            .child(action_button(
                SharedString::from(format!("{id}-yes")),
                ButtonKind::Danger,
                tr!("Reset this category"),
                true,
                move |_, _, cx| yes.update(cx, |p, cx| p.reset_tab(cx)),
            ))
    }

    /// Sets every changed setting of the category shown back to the defaults.
    pub fn reset_tab(&mut self, cx: &mut Context<Self>) {
        let groups = self.changed_in(self.section);
        self.reset(&groups, cx);
    }

    /// Console: the group of a row id (`t:<key>`, `c:<id>`...) when it changed.
    pub(super) fn console_changed(&self, row_id: &str) -> Option<&'static Group> {
        let id = row_id.split_once(':').map_or(row_id, |(_, rest)| rest);
        let id = match id {
            "wine" => "wine-version",
            "fps-limit" => "fps",
            "sharp" => "fsr-sharpness",
            "runtime" => "steam-runtime",
            "mangohud" => "showMangohud",
            "env" => "enviromentOptions",
            "wrap" => "wrapperOptions",
            "enableUpscaling" if row_id.starts_with("g:") => "gamescope",
            other => other,
        };
        // A group of several keys is shown by the row of its first one.
        let found = group(id).or_else(|| GROUPS.iter().find(|g| g.keys.len() > 1 && g.keys[0] == id));
        let found = found.filter(|g| self.changed(g));
        // MangoHud's row also says whether it starts hidden.
        let hidden = || group(fps_limit::KEY_MANGOHUD_HIDDEN).filter(|g| id == "showMangohud" && self.changed(g));
        found.or_else(hidden)
    }

    /// Console: the category's changed groups, for "Reset this category".
    pub(super) fn console_tab_changes(&self) -> Vec<&'static Group> {
        self.changed_in(self.section)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's prelude has its own `test` attribute.
    use super::{game_edits, group, norm, print};
    use serde_json::{json, Map, Value};

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn groups_compare_by_meaning() {
        let fps = group("fps").unwrap();
        let heroic = map(json!({"enableDXVKFpsLimit": true, "DXVKFpsCap": "60"}));
        let ours = map(json!({"heroniteFpsLimit": "60", "heroniteFpsLimitMethod": "dxvk"}));
        assert_eq!(print(fps, &heroic), print(fps, &ours));
        let gs = group("gamescope").unwrap();
        let empty = map(json!({}));
        let limiter_only = map(json!({"gamescope": {"windowType": "fullscreen", "fpsLimiter": "60"}}));
        let upscaling = map(json!({"gamescope": {"enableUpscaling": true}}));
        assert_eq!(print(gs, &empty), print(gs, &limiter_only));
        assert_ne!(print(gs, &empty), print(gs, &upscaling));
        let fg = group("frame-gen").unwrap();
        let mako_on = map(json!({"heroniteMako": true, "heroniteMakoFlowScale": 80}));
        assert_eq!(print(fg, &mako_on), print(fg, &map(json!({"heroniteMako": true, "heroniteMakoFlowScale": "80"}))));
        assert_ne!(print(fg, &empty), print(fg, &mako_on));
        assert!(fg.keys.contains(&"heroniteLsfgMultiplier") && fg.keys.contains(&"heroniteMakoQuality"));
        let device = group("gpu-device").unwrap();
        assert_ne!(print(device, &empty), print(device, &map(json!({"nvidiaPrime": true}))));
        assert_eq!(norm("x", None), norm("x", Some(&json!(false))));
        assert_ne!(norm(heronite_launch::keep_awake::KEY, None), norm(heronite_launch::keep_awake::KEY, Some(&json!(false))));
    }

    #[test]
    fn deleting_an_inherited_wrapper_opts_out_and_restoring_it_resumes_inheritance() {
        let wrappers = json!([{"exe":"game-performance", "args":""}]);
        let base = json!({"wrapperOptions":wrappers});
        let off = json!({"wrapperOptions":[]});
        let edits = |current: &Value| {
            let mut batch = vec![("wrapperOptions".into(), current["wrapperOptions"].clone())];
            game_edits(&mut batch, current.as_object().unwrap(), base.as_object().unwrap());
            batch
        };
        assert_eq!(edits(&off), [("wrapperOptions".into(), json!([]))]);
        assert_eq!(edits(&base), [("wrapperOptions".into(), Value::Null)]);
    }

    #[test]
    fn sync_is_one_choice_even_when_only_two_switches_changed() {
        let auto = map(json!({"enableNtsync": true, "enableFsync": true, "enableEsync": true}));
        let nt = map(json!({"enableNtsync": true, "enableFsync": false, "enableEsync": false}));
        let mut batch = vec![("enableFsync".into(), json!(false)), ("enableEsync".into(), json!(false))];
        game_edits(&mut batch, &nt, &auto);
        assert_eq!(batch.into_iter().collect::<Map<_, _>>(), nt);
        let mut reset = vec![("enableFsync".into(), json!(true)), ("enableEsync".into(), json!(true))];
        game_edits(&mut reset, &auto, &auto);
        assert_eq!(reset.len(), 3);
        assert!(reset.iter().all(|(_, value)| value.is_null()));
    }

    #[test]
    fn choosing_one_frame_generator_disables_the_other_even_if_it_was_already_off() {
        let mut batch = vec![("heroniteLsfg".into(), json!(true))];
        game_edits(&mut batch, &map(json!({"heroniteLsfg":true})), &Map::new());
        assert_eq!(batch.into_iter().collect::<Map<_, _>>(), map(json!({"heroniteLsfg":true,"heroniteMako":false})));
    }

    #[test]
    fn matching_a_legacy_limit_keeps_the_cap_if_the_old_limiter_is_disabled() {
        let base = map(json!({"enableDXVKFpsLimit":true, "DXVKFpsCap":"40"}));
        let current = map(json!({"enableDXVKFpsLimit":false, "heroniteFpsLimit":"40", "heroniteFpsLimitMethod":"dxvk"}));
        let mut batch = vec![("heroniteFpsLimit".into(), json!("40"))];
        game_edits(&mut batch, &current, &base);
        assert_eq!(batch[0].1, "40");
    }

    #[test]
    fn clearing_a_legacy_gamescope_limit_is_an_override() {
        let base = map(json!({"gamescope":{"enableLimiter":true,"fpsLimiter":"40"}}));
        let off = json!({"enableLimiter":false,"fpsLimiter":""});
        let mut batch = vec![("gamescope".into(), off.clone())];
        game_edits(&mut batch, &map(json!({"gamescope":off})), &base);
        assert_eq!(batch[0].1, off);
    }
}
