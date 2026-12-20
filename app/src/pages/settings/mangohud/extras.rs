//! The Graphics tab (VSync and texture filtering MangoHud forces on games) and the Keys and logs
//! tab (MangoHud's own keys while playing, and its benchmark logs).

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::mangohud::{params, Conf};

use super::{edit, SettingsPage};
use crate::ui::controls::{caption, card, row};
use crate::ui::fields::{choose_path, input_box, meta_text, path_field, select_field};

/// The settings of the Graphics tab the search finds (`super::reveal`).
pub(super) const GRAPHICS_LABELS: &[&str] =
    &["VSync in Vulkan games", "VSync in OpenGL games", "Texture filtering", "Anisotropic filtering"];

/// The settings of the Keys and logs tab the search finds.
pub(super) const KEYS_LABELS: &[&str] =
    &["Show or hide the HUD", "Move the HUD", "Start or stop a log", "Read the settings again", "Log folder", "Log length"];

/// A select of `key`'s values: `(value, label)`, the first one (`None`) leaving it to the game.
fn choice(
    d: &SettingsPage,
    id: &'static str,
    current: usize,
    labels: Vec<&'static str>,
    cx: &mut Context<SettingsPage>,
    pick: impl Fn(&mut Conf, usize) + 'static,
) -> Div {
    let open = d.mangohud.open_select == Some(id);
    let options = labels.iter().enumerate().map(|(i, l)| (SharedString::from(*l), i == current)).collect();
    let value = labels.get(current).copied().unwrap_or_default();
    let pick = std::rc::Rc::new(pick);
    div().w(px(240.)).child(select_field(
        id,
        None,
        value,
        false,
        open,
        options,
        cx,
        move |d, _, cx| {
            d.mangohud.open_select = if d.mangohud.open_select == Some(id) { None } else { Some(id) };
            cx.notify();
        },
        move |d, i, _, cx| {
            d.mangohud.open_select = None;
            let pick = pick.clone();
            edit(d, cx, move |c| pick(c, i));
            cx.notify();
        },
    ))
}

/// The index of `key`'s value in `values` (`0`: not set, or a value not listed).
fn index_of(conf: &Conf, key: &str, values: &[&str]) -> usize {
    conf.value(key).and_then(|v| values.iter().position(|x| *x == v)).unwrap_or(0)
}

pub(super) fn graphics(d: &SettingsPage, conf: &Conf, cx: &mut Context<SettingsPage>) -> AnyElement {
    const VK: [&str; 5] = ["", "0", "1", "2", "3"];
    const GL: [&str; 3] = ["", "0", "1"];
    const AF: [&str; 5] = ["", "2", "4", "8", "16"];
    const FILTERS: [&str; 3] = ["bicubic", "trilinear", "retro"];
    let set_or_remove = |c: &mut Conf, key: &str, v: &str| if v.is_empty() { c.remove(key) } else { c.set(key, v) };
    let vk = choice(
        d,
        "mh-vsync",
        index_of(conf, "vsync", &VK),
        vec![tr!("The game's choice"), tr!("Adaptive"), tr!("Off"), "Mailbox", tr!("On")],
        cx,
        move |c, i| set_or_remove(c, "vsync", VK[i]),
    );
    let gl = choice(
        d,
        "mh-gl-vsync",
        index_of(conf, "gl_vsync", &GL),
        vec![tr!("The game's choice"), tr!("Off"), tr!("On")],
        cx,
        move |c, i| set_or_remove(c, "gl_vsync", GL[i]),
    );
    let filter_now = FILTERS.iter().position(|f| conf.is_on(f)).map_or(0, |i| i + 1);
    let filter = choice(
        d,
        "mh-filter",
        filter_now,
        vec![tr!("The game's choice"), tr!("Bicubic"), tr!("Trilinear"), tr!("Retro (sharp pixels)")],
        cx,
        move |c, i| {
            for (n, f) in FILTERS.iter().enumerate() {
                c.set_on(f, n + 1 == i);
            }
        },
    );
    let af = choice(d, "mh-af", index_of(conf, "af", &AF), vec![tr!("The game's choice"), "2×", "4×", "8×", "16×"], cx, move |c, i| {
        set_or_remove(c, "af", AF[i])
    });
    div()
        .flex()
        .flex_col()
        .child(caption("VSync"))
        .child(card([
            row(tr!("VSync in Vulkan games"), Some(tr!("DXVK and VKD3D-Proton games too")), vk).into_any_element(),
            row(tr!("VSync in OpenGL games"), None, gl).into_any_element(),
        ]))
        .child(caption(tr!("Textures")))
        .child(card([
            row(tr!("Texture filtering"), Some(tr!("Retro keeps pixel art sharp")), filter).into_any_element(),
            row(tr!("Anisotropic filtering"), Some(tr!("Sharper textures seen at an angle")), af).into_any_element(),
        ]))
        .child(div().mt(px(14.)).px(px(6.)).child(meta_text(tr!(
            "These apply to every game MangoHud runs in. A game's FPS limit is set in its own settings: Performance → FPS limit."
        ))))
        .into_any_element()
}

/// A key combination (or the log folder) was typed: written when MangoHud can read it (an empty
/// field leaves MangoHud's own), else the file keeps the one it has and the field says why.
pub(super) fn key_typed(d: &mut SettingsPage, key: &'static str, text: String, cx: &mut Context<SettingsPage>) {
    let text = text.trim().to_string();
    if key == "output_folder" {
        if text.contains('#') {
            d.mangohud.key_error = Some((key, tr!("MangoHud cannot read a folder with # in its name.").into()));
            return cx.notify();
        }
        d.mangohud.key_error = None;
        return edit(d, cx, |c| c.set(key, &text));
    }
    if !text.is_empty() && !params::valid_keys(&text) {
        d.mangohud.key_error = Some((key, tr!("Key names joined with +, like Shift_R+F12.").into()));
        return cx.notify();
    }
    if d.mangohud.key_error.as_ref().is_some_and(|(k, _)| *k == key) {
        d.mangohud.key_error = None;
    }
    edit(d, cx, |c| c.set(key, &text));
}

fn key_row(d: &SettingsPage, key: &'static str, label: &'static str) -> AnyElement {
    let Some((_, input)) = d.mangohud.inputs.iter().find(|(k, _)| *k == key) else { return div().into_any_element() };
    let error = d.mangohud.key_error.as_ref().filter(|(k, _)| *k == key).map(|(_, e)| e.clone());
    let field = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .w(px(240.))
        .child(input_box(input, false))
        .children(error.map(|e| div().text_size(px(12.)).text_color(crate::theme::danger_text()).child(e)));
    row(label, None, field).into_any_element()
}

pub(super) fn keys(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let conf = d.mangohud.conf.clone().unwrap_or_default();
    let keys = card([
        key_row(d, "toggle_hud", tr!("Show or hide the HUD")),
        key_row(d, "toggle_hud_position", tr!("Move the HUD")),
        key_row(d, "toggle_logging", tr!("Start or stop a log")),
        key_row(d, "reload_cfg", tr!("Read the settings again")),
    ]);
    let folder_input = d.mangohud.inputs.iter().find(|(k, _)| *k == "output_folder").map(|(_, i)| i.clone());
    let has_folder = conf.value("output_folder").is_some();
    let folder = folder_input.map(|input| {
        let field = path_field("mh-log-folder", None, &input, has_folder, false, {
            let input = input.clone();
            cx.listener(move |d, _: &ClickEvent, window, cx| {
                if d.mangohud.conf.as_ref().is_some_and(|c| c.value("output_folder").is_some()) {
                    input.update(cx, |s, cx| s.set_value("", window, cx));
                    edit(d, cx, |c| c.remove("output_folder"));
                    return;
                }
                let input = input.clone();
                choose_path(window, cx, true, tr!("Folder for MangoHud's logs"), move |d, path, window, cx| {
                    input.update(cx, |s, cx| s.set_value(path.clone(), window, cx));
                    key_typed(d, "output_folder", path, cx);
                });
            })
        });
        let error = d.mangohud.key_error.as_ref().filter(|(k, _)| *k == "output_folder").map(|(_, e)| e.clone());
        div()
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(14.)).text_color(crate::theme::text_primary()).child(tr!("Log folder")))
            .child(field)
            .children(error.map(|e| div().text_size(px(12.)).text_color(crate::theme::danger_text()).child(e)))
            .child(meta_text(tr!("MangoHud logs only when it has a folder: a CSV of frame times, load and temperatures per log.")))
            .into_any_element()
    });
    const LENGTHS: [&str; 5] = ["", "30", "60", "120", "300"];
    let length = choice(
        d,
        "mh-log-length",
        index_of(&conf, "log_duration", &LENGTHS),
        vec![tr!("Until you stop it"), "30 s", "1 min", "2 min", "5 min"],
        cx,
        |c, i| if LENGTHS[i].is_empty() { c.remove("log_duration") } else { c.set("log_duration", LENGTHS[i]) },
    );
    div()
        .flex()
        .flex_col()
        .child(caption(tr!("While playing")))
        .child(keys)
        .child(div().mt(px(10.)).px(px(6.)).child(meta_text(tr!(
            "Key names joined with +: Shift_L and Shift_R are the left and right Shift, Control_L, Alt_L, F1 to F12. An empty field keeps MangoHud's own key, shown in grey."
        ))))
        .child(caption(tr!("Benchmark logs")))
        .child(card(folder.into_iter().chain([row(tr!("Log length"), None, length).into_any_element()])))
        .into_any_element()
}
