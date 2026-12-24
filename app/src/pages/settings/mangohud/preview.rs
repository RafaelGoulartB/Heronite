//! A sketch of MangoHud's HUD as the settings draw it, with made-up numbers, on the focused game's
//! art: it follows every change at once, before a game is started.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::mangohud::{params, Conf};

use super::catalog::PRESETS;
use super::{shows, SettingsPage};
use crate::theme;
use crate::ui::fields::meta_text;

/// The game screen the sketch stands for: MangoHud sizes are pixels of the game's picture.
const SCREEN_W: f32 = 1280.;
const PRESETS_W: f32 = 220.;
/// The sketch stays this wide at most, so the options under it are in sight.
const FRAME_MAX_W: f32 = 460.;
/// MangoHud's own colours of a load or frame rate coloured by how it goes (`gpu_load_color`,
/// `fps_color`): data drawn over the game, as MangoHud draws it.
const GOOD: (u8, u8, u8) = (0x39, 0xF9, 0x00);
const MIDDLE: (u8, u8, u8) = (0xFD, 0xFD, 0x09);
/// The picture behind the sketch when the focused game has none: a dark game scene.
const SCENE: [(u8, u8, u8); 2] = [(0x24, 0x3b, 0x55), (0x14, 0x12, 0x24)];
/// The frame time graph's made-up samples (ms).
const FRAMES: [f32; 48] = [
    7.1, 6.9, 7.0, 6.8, 7.4, 6.9, 7.0, 9.8, 7.1, 6.9, 6.8, 7.0, 7.2, 6.9, 7.0, 7.1, 12.4, 7.0, 6.9, 7.0, 6.8, 7.1, 7.0, 6.9, 7.3, 7.0, 6.9,
    7.1, 8.6, 7.0, 6.9, 7.0, 7.1, 6.8, 7.0, 6.9, 7.2, 7.0, 6.9, 10.9, 7.0, 7.1, 6.9, 7.0, 6.8, 7.0, 7.1, 6.9,
];

fn rgba((r, g, b): (u8, u8, u8)) -> Rgba {
    theme::rgb_a(r, g, b, 1.)
}

fn rgb_of(conf: &Conf, key: &str) -> Rgba {
    let (r, g, b) = conf.value_or_default(key).and_then(params::colour).unwrap_or((255, 255, 255));
    theme::rgb_a(r, g, b, 1.)
}

fn number(conf: &Conf, key: &str) -> f32 {
    conf.value_or_default(key).and_then(|v| v.parse().ok()).unwrap_or(0.)
}

/// One value of a row: the number and its unit (drawn smaller).
struct Cell {
    value: String,
    unit: &'static str,
    colour: Option<Rgba>,
}

fn cell(value: impl Into<String>, unit: &'static str) -> Cell {
    Cell { value: value.into(), unit, colour: None }
}

/// A row of the HUD: its label (in its colour) and its values; `graph` draws the frame times.
struct Row {
    label: String,
    colour: Rgba,
    cells: Vec<Cell>,
    graph: bool,
}

fn temp(conf: &Conf, c: u32) -> Cell {
    if conf.is_on("temp_fahrenheit") {
        cell(format!("{}", c * 9 / 5 + 32), "°F")
    } else {
        cell(format!("{c}"), "°C")
    }
}

/// The rows the settings show, in MangoHud's order.
fn rows(conf: &Conf) -> Vec<Row> {
    let text = rgb_of(conf, "text_color");
    let on = |k: &str| conf.is_on(k);
    let mut out: Vec<Row> = Vec::new();
    for (key, value) in conf.rows() {
        let mut push = |label: &str, colour: Rgba, cells: Vec<Cell>| out.push(Row { label: label.into(), colour, cells, graph: false });
        match key {
            "time" => push(if on("time_no_label") { "" } else { "TIME" }, text, vec![cell("21:47:09", "")]),
            "version" => push("MANGOHUD", text, vec![cell("v0.8.4", "")]),
            "gpu_stats" => {
                let mut load = cell("47", "%");
                if on("gpu_load_change") {
                    load.colour = Some(rgba(MIDDLE));
                }
                let mut cells = vec![load];
                if on("gpu_temp") {
                    cells.push(temp(conf, 62));
                }
                if on("gpu_junction_temp") {
                    cells.push(temp(conf, 78));
                }
                if on("gpu_core_clock") {
                    cells.push(cell("2450", "MHz"));
                }
                if on("gpu_power") {
                    cells.push(cell("186", "W"));
                }
                if on("gpu_fan") {
                    cells.push(cell("1450", "RPM"));
                }
                if on("gpu_voltage") {
                    cells.push(cell("1050", "mV"));
                }
                push("GPU", rgb_of(conf, "gpu_color"), cells);
            }
            "cpu_stats" => {
                let mut load = cell("23", "%");
                if on("cpu_load_change") {
                    load.colour = Some(rgba(GOOD));
                }
                let mut cells = vec![load];
                if on("cpu_temp") {
                    cells.push(temp(conf, 58));
                }
                if on("cpu_power") {
                    cells.push(cell("45", "W"));
                }
                if on("cpu_mhz") {
                    cells.push(cell("4800", "MHz"));
                }
                push("CPU", rgb_of(conf, "cpu_color"), cells);
            }
            "core_load" => {
                for (i, load) in [31, 18, 44, 12].into_iter().enumerate() {
                    let value = if on("core_bars") { "▮".repeat((load / 10).max(1)) } else { load.to_string() };
                    let unit = if on("core_bars") { "" } else { "%" };
                    push(&format!("CPU{i}"), rgb_of(conf, "cpu_color"), vec![cell(value, unit)]);
                }
            }
            "io_read" | "io_write" => {
                // One row for both.
                if key == "io_write" && on("io_read") {
                    continue;
                }
                let mut cells = Vec::new();
                if on("io_read") {
                    cells.push(cell("12", "MiB/s R"));
                }
                if on("io_write") {
                    cells.push(cell("3", "MiB/s W"));
                }
                push("IO", rgb_of(conf, "io_color"), cells);
            }
            "vram" => {
                let mut cells = vec![cell("5.2", "GiB")];
                if on("gpu_mem_temp") {
                    cells.push(temp(conf, 70));
                }
                if on("gpu_mem_clock") {
                    cells.push(cell("1250", "MHz"));
                }
                push("VRAM", rgb_of(conf, "vram_color"), cells);
            }
            "ram" => {
                let mut cells = vec![cell("9.8", "GiB")];
                if on("swap") {
                    cells.push(cell("0.4", "GiB"));
                }
                push("RAM", rgb_of(conf, "ram_color"), cells);
            }
            "procmem" => push("MEM", rgb_of(conf, "ram_color"), vec![cell("2.4", "GiB")]),
            "battery" => {
                let mut cells = vec![cell("76", "%")];
                if on("battery_watt") {
                    cells.push(cell("18", "W"));
                }
                if on("battery_time") {
                    cells.push(cell("2:14", ""));
                }
                push("BATT", rgb_of(conf, "battery_color"), cells);
            }
            "fsr" => push("FSR", text, vec![cell("OFF", "")]),
            "hdr" => push("HDR", text, vec![cell("OFF", "")]),
            "throttling_status" => push("Throttling", rgb_of(conf, "gpu_color"), vec![cell("Power", "")]),
            "fps" => {
                let mut fps = cell("144", "FPS");
                if on("fps_color_change") {
                    fps.colour = Some(rgba(GOOD));
                }
                let mut cells = vec![fps];
                if on("frametime") {
                    cells.push(cell("6.9", "ms"));
                }
                push("VULKAN", rgb_of(conf, "engine_color"), cells);
            }
            "fps_metrics" => {
                push("AVG", rgb_of(conf, "engine_color"), vec![cell("141", "FPS")]);
                push("1%", rgb_of(conf, "engine_color"), vec![cell("98", "FPS")]);
            }
            "fps_only" => push("", text, vec![cell("144", "")]),
            "engine_version" => push("DXVK", rgb_of(conf, "engine_color"), vec![cell("2.5.3", "")]),
            "gpu_name" => push("Radeon RX 7800 XT", rgb_of(conf, "gpu_color"), Vec::new()),
            "vulkan_driver" => push("RADV", rgb_of(conf, "gpu_color"), vec![cell("Mesa 25.3", "")]),
            "arch" => push("ARCH", rgb_of(conf, "engine_color"), vec![cell("64", "bit")]),
            "wine" => push("Proton 10.0", rgb_of(conf, "wine_color"), Vec::new()),
            "frame_timing" => out.push(Row { label: "Frametime".into(), colour: text, cells: Vec::new(), graph: true }),
            "frame_count" => push("Frames", text, vec![cell("81236", "")]),
            "gamemode" => push("GAMEMODE", text, vec![cell("ON", "")]),
            "vkbasalt" => push("VKBASALT", text, vec![cell("OFF", "")]),
            "show_fps_limit" => push("FPS limit", text, vec![cell("144", "")]),
            "resolution" => push("Resolution", text, vec![cell("2560x1440", "")]),
            "exec_name" => push("game.exe", text, Vec::new()),
            "winesync" => push("WSYNC", rgb_of(conf, "wine_color"), vec![cell("NTSync", "")]),
            "present_mode" => push("Present mode", text, vec![cell("FIFO", "")]),
            "refresh_rate" => push("Display", text, vec![cell("144", "Hz")]),
            "display_server" => push("Display server", text, vec![cell("Wayland", "")]),
            "network" => push("NET", text, vec![cell("12", "KiB/s")]),
            "device_battery" => push("Gamepad", rgb_of(conf, "battery_color"), vec![cell("80", "%")]),
            "graphs" => out.push(Row {
                label: value.unwrap_or_default().split(',').next().unwrap_or_default().to_uppercase(),
                colour: text,
                cells: Vec::new(),
                graph: true,
            }),
            "custom_text" | "custom_text_center" => push(value.unwrap_or_default(), text, Vec::new()),
            "exec" => push("", text, vec![cell("\u{2026}", "")]),
            _ => {}
        }
    }
    out
}

/// The frame time graph: a line, or bars (`histogram`).
fn graph(colour: Rgba, bars: bool, w: f32, h: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (x0, y0) = (bounds.origin.x, bounds.origin.y);
            let step = f32::from(bounds.size.width) / FRAMES.len() as f32;
            let height = f32::from(bounds.size.height);
            let y_of = |ms: f32| height - (ms / 16.).min(1.) * height;
            if bars {
                for (i, ms) in FRAMES.iter().enumerate() {
                    let y = y_of(*ms);
                    let b = Bounds::new(point(x0 + px(i as f32 * step), y0 + px(y)), size(px((step - 1.).max(1.)), px(height - y)));
                    window.paint_quad(fill(b, colour));
                }
                return;
            }
            let mut path = PathBuilder::stroke(px(1.2));
            for (i, ms) in FRAMES.iter().enumerate() {
                let p = point(x0 + px(i as f32 * step), y0 + px(y_of(*ms)));
                if i == 0 {
                    path.move_to(p);
                } else {
                    path.line_to(p);
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        },
    )
    .w(px(w))
    .h(px(h))
}

/// The HUD drawn at `s` px per pixel of the game.
fn hud(conf: &Conf, s: f32, frame_w: f32) -> Div {
    let fs = (number(conf, "font_size") * s).max(5.);
    let small = (fs * 0.55).max(4.);
    let text = rgb_of(conf, "text_color");
    let (r, g, b) = conf.value_or_default("background_color").and_then(params::colour).unwrap_or((2, 2, 2));
    let alpha = number(conf, "background_alpha").clamp(0., 1.);
    let horizontal = conf.is_on("horizontal");
    let pad = if conf.is_on("hud_compact") { 3. * s } else { 6. * s };
    let columns = (number(conf, "table_columns") as usize).clamp(1, 6);
    let label_w = fs * 4.;
    let cell_w = fs * 4.8;
    let value = |c: &Cell| {
        div()
            .flex()
            .items_baseline()
            .gap(px(fs * 0.12))
            .when(!horizontal, |d| d.w(px(cell_w)).justify_end())
            .child(div().text_size(px(fs)).text_color(c.colour.unwrap_or(text)).child(c.value.clone()))
            .when(!c.unit.is_empty(), |d| d.child(div().text_size(px(small)).text_color(text).child(c.unit)))
    };
    let mut body = div().flex().text_color(text).line_height(px(fs * 1.15));
    body = if horizontal { body.flex_row().items_center().gap(px(fs * 0.7)) } else { body.flex_col().gap(px(fs * 0.08)) };
    for row in rows(conf) {
        if row.graph {
            let w = if horizontal { fs * 5. } else { label_w + cell_w * (columns.saturating_sub(1)) as f32 };
            let bars = conf.is_on("histogram");
            let colour = rgb_of(conf, "frametime_color");
            body = body.child(
                div().flex().flex_col().when(!horizontal, |d| d.child(div().text_size(px(small)).child(row.label.clone()))).child(graph(
                    colour,
                    bars,
                    w.max(20.),
                    fs * if horizontal { 1. } else { 2.2 },
                )),
            );
            continue;
        }
        let label =
            || div().flex_none().when(!horizontal, |d| d.w(px(label_w))).text_size(px(fs)).text_color(row.colour).child(row.label.clone());
        if horizontal {
            body = body.child(div().flex().items_baseline().gap(px(fs * 0.35)).child(label()).children(row.cells.iter().map(value)));
            continue;
        }
        // MangoHud's table: the label, then its values `table_columns - 1` to a line.
        let per_line = columns.saturating_sub(1).max(1);
        let mut lines = div().flex().flex_col();
        let chunks: Vec<&[Cell]> = if row.cells.is_empty() { vec![&[]] } else { row.cells.chunks(per_line).collect() };
        for (i, chunk) in chunks.into_iter().enumerate() {
            let lead = if i == 0 { label() } else { div().flex_none().w(px(label_w)) };
            lines = lines.child(div().flex().items_baseline().child(lead).children(chunk.iter().map(value)));
        }
        body = body.child(lines);
    }
    let stretch = horizontal && conf.is_on("horizontal_stretch");
    div()
        .when(stretch, |d| d.w(px(frame_w)))
        .p(px(pad))
        .rounded(px(number(conf, "round_corners") * s))
        .bg(theme::rgb_a(r, g, b, alpha))
        .child(body)
}

/// The sketch: the art (or a dark gradient), and the HUD where `position` and the offsets put it.
fn frame(d: &SettingsPage, conf: &Conf, w: f32) -> Stateful<Div> {
    let h = w * 9. / 16.;
    let s = w / SCREEN_W;
    let position = conf.value_or_default("position").unwrap_or("top-left");
    let (vertical, horizontal) = position.split_once('-').unwrap_or(("top", "left"));
    let margin = 10. * s;
    let (ox, oy) = (number(conf, "offset_x") * s, number(conf, "offset_y") * s);
    let stretch = conf.is_on("horizontal") && conf.is_on("horizontal_stretch");
    let hud = hud(conf, s, w);
    let place = div()
        .absolute()
        .inset_0()
        .flex()
        .p(px(if stretch { 0. } else { margin }))
        .map(|d| match vertical {
            "middle" => d.items_center(),
            "bottom" => d.items_end().pb(px(margin + oy)),
            _ => d.items_start().pt(px(margin + oy)),
        })
        .map(|d| match horizontal {
            "center" => d.justify_center(),
            "right" => d.justify_end().pr(px(margin + ox)),
            _ => d.justify_start().pl(px(margin + ox)),
        })
        .child(hud);
    let art = d
        .mangohud
        .art
        .clone()
        .map(|img| gpui_kit::img(ImageSource::Render(img)).absolute().inset_0().size_full().object_fit(ObjectFit::Cover));
    div()
        .id("mangohud-preview")
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(px(12.))
        .overflow_hidden()
        .bg(linear_gradient(160., linear_color_stop(rgba(SCENE[0]), 0.), linear_color_stop(rgba(SCENE[1]), 1.)))
        .children(art)
        .child(place)
}

/// Whether the presets go beside the sketch in a column `room` wide.
pub(super) fn beside(room: f32) -> bool {
    room >= 700.
}

/// The preview card: the sketch, and the presets beside it (under it in a narrow window).
pub(super) fn content(d: &SettingsPage, conf: &Conf, room: f32, cx: &mut Context<SettingsPage>) -> Div {
    let wide = beside(room);
    let inner = room - 34.;
    let frame_w = if wide { (inner - PRESETS_W - 18.).min(FRAME_MAX_W) } else { inner.min(FRAME_MAX_W) };
    let current = shows::current_preset(conf);
    let mut presets = div().flex().flex_col().gap(px(6.)).when(wide, |d| d.flex_1().min_w(px(PRESETS_W)));
    presets = presets.child(div().text_size(px(12.)).font_weight(theme::W_BOLD).text_color(theme::text_muted()).child(tr!("Presets")));
    for p in PRESETS {
        let active = current == Some(p.id);
        presets = presets.child(
            div()
                .id(SharedString::from(format!("mangohud-preset-{}", p.id)))
                .flex()
                .flex_col()
                .gap(px(1.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(12.))
                .border_1()
                .border_color(if active { theme::accent().into() } else { theme::ink_a(0.08) })
                .bg(if active { theme::accent_tint() } else { theme::ink_a(0.04) })
                .cursor_pointer()
                .hover(|s| s.bg(theme::ink_a(0.08)))
                .child(div().text_size(px(13.5)).text_color(theme::text_primary()).child(heronite_i18n::tr(p.label).to_string()))
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(15.))
                        .text_color(theme::text_dim())
                        .child(heronite_i18n::tr(p.note).to_string()),
                )
                .on_click(cx.listener(move |d, _, _, cx| shows::apply_preset(d, p, cx))),
        );
    }
    presets = presets.child(div().pt(px(4.)).child(meta_text(tr!("A preset changes what shows and its direction; the look stays."))));
    let sketch = div().flex().flex_col().flex_none().w(px(frame_w)).gap(px(8.)).child(frame(d, conf, frame_w)).child(meta_text(tr!(
        "A sketch with made-up numbers on a 1280 × 720 game: changes show here at once, and in running games a moment later."
    )));
    let body = if wide {
        div().flex().items_start().gap(px(18.)).child(sketch).child(presets)
    } else {
        div().flex().flex_col().gap(px(14.)).child(sketch).child(presets)
    };
    body.px(px(16.)).pb(px(14.))
}
