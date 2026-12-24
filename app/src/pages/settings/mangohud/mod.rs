//! Settings → MangoHud (Linux): what MangoHud's HUD shows and how it looks, written into the
//! config MangoHud reads for every game (`~/.config/MangoHud/MangoHud.conf`), and installing
//! MangoHud when it is missing. Whether a game shows the HUD stays each game's own setting
//! (Performance → MangoHud).

mod catalog;
mod extras;
mod install;
mod keys;
mod look;
mod preview;
mod shows;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::InputState;
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::mangohud::install::Install;
use heronite_launch::mangohud::{conf, Conf};

use super::SettingsPage;
use crate::icons::Icon;
use crate::theme;
use crate::ui::colour_picker::ColourPicker;
use crate::ui::controls::caption;
use crate::ui::fields::meta_text;

/// The settings tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tab {
    Shows,
    Look,
    Graphics,
    Keys,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Shows => tr!("What it shows"),
            Tab::Look => tr!("Look"),
            Tab::Graphics => tr!("Graphics"),
            Tab::Keys => tr!("Keys and logs"),
        }
    }

    fn parse(s: &str) -> Option<Tab> {
        match s {
            "shows" => Some(Tab::Shows),
            "look" => Some(Tab::Look),
            "graphics" => Some(Tab::Graphics),
            "keys" => Some(Tab::Keys),
            _ => None,
        }
    }
}

/// What this computer has, looked up when the section shows.
pub(super) struct Found {
    /// The `mangohud` program.
    mangohud: Option<String>,
    install: Install,
    /// A small 3D program MangoHud can be tried on (`vkcube`, `glxgears`).
    tester: Option<String>,
    /// `/etc/MangoHud.conf`: MangoHud prefers it to the user's file in games Heronite does not start.
    system_file: bool,
    /// The files of single games beside the user's (`<program>.conf`), which those games read instead.
    game_files: usize,
    health: heronite_launch::mangohud::check::Health,
}

/// The settings of every user of the computer, which MangoHud reads before the user's own.
const SYSTEM_FILE: &str = "/etc/MangoHud.conf";

/// The sliders of the Look tab: key, least, most, step.
const SLIDERS: [(&str, f32, f32, f32); 5] = [
    ("font_size", 12., 48., 1.),
    ("background_alpha", 0., 100., 5.),
    ("round_corners", 0., 20., 1.),
    ("offset_x", 0., 200., 5.),
    ("offset_y", 0., 200., 5.),
];

pub struct State {
    path: PathBuf,
    conf: Option<Conf>,
    found: Option<Found>,
    looking: bool,
    error: Option<SharedString>,
    tab: Tab,
    preview_open: bool,
    /// The open menu of a select field.
    open_select: Option<&'static str>,
    /// The colour whose picker is open.
    picker: Option<(&'static str, Entity<ColourPicker>)>,
    sliders: Vec<(&'static str, Entity<SliderState>)>,
    /// The fields that record MangoHud's keys.
    keys: [(&'static str, FocusHandle); 4],
    log_folder: Entity<InputState>,
    /// Why the log folder was not written.
    log_folder_error: Option<SharedString>,
    install: install::Progress,
    confirm_reset: bool,
    /// Bumped by every change: a save waits a moment and only the last one writes.
    save_gen: u64,
    /// A save is writing the file: the next one waits for it.
    saving: bool,
    /// The file's text as Heronite last read or wrote it: a save finding another one (another
    /// program saved it meanwhile) reads that instead of writing over it.
    disk: Option<String>,
    /// The sliders and fields must move to the settings (they changed under them).
    resync: bool,
    /// The copy of the user's own file Heronite kept beside it, the latest.
    backup: Option<PathBuf>,
    /// Something to say about the file that is not an error.
    notice: Option<SharedString>,
    art: Option<Arc<RenderImage>>,
    art_task: Option<Task<()>>,
    /// `HERONITE_DEBUG_MANGOHUD` ran.
    debug_done: bool,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let path = heronite_launch::mangohud::user_config_path(&heronite_launch::SystemProbe);
        let mut sliders = Vec::new();
        for (key, min, max, step) in SLIDERS {
            let start = slider_value(key, &Conf::default());
            let state = cx.new(|_| SliderState::new().max(max).min(min).step(step).default_value(start));
            cx.subscribe_in(&state, window, move |d: &mut SettingsPage, _, ev: &SliderEvent, _, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
                if let SliderValue::Single(v) = *v {
                    look::slider_moved(d, key, v, cx);
                }
            })
            .detach();
            sliders.push((key, state));
        }
        let log_folder = crate::ui::fields::new_input(window, cx, "", "");
        crate::ui::fields::on_commit(&log_folder, window, cx, |d: &mut SettingsPage, text, _, cx| extras::folder_typed(d, text, cx));
        // `HERONITE_DEBUG_PAGE=settings:mangohud:<tab>` (shows, look, graphics, keys).
        let debug = crate::env::value("HERONITE_DEBUG_PAGE").unwrap_or_default();
        let tab = debug.strip_prefix("settings:mangohud:").and_then(Tab::parse).unwrap_or(Tab::Shows);
        Self {
            path,
            conf: None,
            found: None,
            looking: false,
            error: None,
            tab,
            preview_open: true,
            open_select: None,
            picker: None,
            sliders,
            keys: keys::KEYS.map(|key| (key, cx.focus_handle())),
            log_folder,
            log_folder_error: None,
            install: Default::default(),
            confirm_reset: false,
            save_gen: 0,
            saving: false,
            disk: None,
            resync: false,
            backup: None,
            notice: None,
            art: None,
            art_task: None,
            debug_done: false,
        }
    }
}

/// The slider's position for the file's value of `key` (or MangoHud's own).
fn slider_value(key: &str, c: &Conf) -> f32 {
    let v: f32 = c.value_or_default(key).and_then(|v| v.parse().ok()).unwrap_or(0.);
    if key == "background_alpha" {
        v * 100.
    } else {
        v
    }
}

/// The section shows: reads the file again (another program may have changed it) and looks for
/// MangoHud.
pub fn shown(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let path = d.mangohud.path.clone();
    cx.spawn_in(window, async move |this, cx| {
        let loaded = cx
            .background_spawn(async move {
                let text = conf::read_text(&path)?;
                // No file of the user's yet: MangoHud shows what /etc/MangoHud.conf says, so the
                // section starts from it (the first change writes the user's file).
                let start =
                    if path.is_file() { text.clone() } else { conf::read_text(std::path::Path::new(SYSTEM_FILE)).unwrap_or_default() };
                Ok::<_, std::io::Error>((Conf::parse(&start), text, latest_backup(&path)))
            })
            .await;
        this.update_in(cx, |d, window, cx| {
            match loaded {
                Ok((conf, text, backup)) => {
                    d.mangohud.conf = Some(conf);
                    d.mangohud.disk = Some(text);
                    d.mangohud.backup = backup;
                    d.mangohud.notice = None;
                    sync_controls(d, window, cx);
                }
                Err(e) => {
                    d.mangohud.error = Some(tr!("Could not read {path}: {error}", path = d.mangohud.path.display(), error = e).into())
                }
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
    look_around(d, cx);
    load_art(d, cx);
}

/// The newest copy of the user's file kept beside it.
fn latest_backup(path: &std::path::Path) -> Option<PathBuf> {
    conf::backup_paths(path).into_iter().max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Looks for MangoHud, what installs it and what can try it (off the UI thread).
fn look_around(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    if d.mangohud.looking {
        return;
    }
    d.mangohud.looking = true;
    let dir = d.mangohud.path.parent().map(PathBuf::from).unwrap_or_default();
    cx.spawn(async move |this, cx| {
        let found = cx.background_spawn(async move { find(&dir) }).await;
        this.update(cx, |d, cx| {
            d.mangohud.found = Some(found);
            d.mangohud.looking = false;
            cx.notify();
        })
        .ok();
    })
    .detach();
}

fn find(dir: &std::path::Path) -> Found {
    use heronite_launch::Probe;
    let probe = heronite_launch::SystemProbe;
    // `HERONITE_DEBUG_NO_MANGOHUD=1`: as if MangoHud were not installed.
    let mangohud = (!crate::env::flag("HERONITE_DEBUG_NO_MANGOHUD")).then(|| probe.which("mangohud")).flatten();
    let tester = ["vkcube", "vkcube-wayland", "glxgears"].into_iter().find_map(|t| probe.which(t));
    let game_files = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    name.ends_with(".conf")
                        && name != "MangoHud.conf"
                        && name != "presets.conf"
                        && name != heronite_launch::mangohud::steam::FILE_NAME
                })
                .count()
        })
        .unwrap_or(0);
    Found {
        mangohud,
        install: heronite_launch::mangohud::install::detect(&probe),
        tester,
        system_file: probe.exists(SYSTEM_FILE),
        game_files,
        health: heronite_launch::mangohud::check::check(&probe, true),
    }
}

/// The focused game's art behind the preview, sharp.
fn load_art(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    let (chain, opts) = d.appearance.art();
    if chain.is_empty() || d.mangohud.art.is_some() {
        return;
    }
    d.mangohud.art_task = Some(cx.spawn(async move |this, cx| {
        let decoded = cx.background_spawn(async move { heronite_images::load_stage(&chain, 960, 540, 0., 1., &opts) }).await;
        let Ok(decoded) = decoded else { return };
        let frame = image::Frame::new(decoded.into_image_buffer());
        let img = Arc::new(RenderImage::new(smallvec::smallvec![frame]));
        this.update(cx, |d, cx| {
            d.mangohud.art = Some(img);
            cx.notify();
        })
        .ok();
    }));
}

/// Moves the sliders and fields to the file's values.
fn sync_controls(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let Some(conf) = d.mangohud.conf.clone() else { return };
    for (key, state) in &d.mangohud.sliders {
        let v = slider_value(key, &conf);
        state.update(cx, |s, cx| s.set_value(v, window, cx));
    }
    let folder = conf.value("output_folder").unwrap_or_default().to_string();
    d.mangohud.log_folder.update(cx, |s, cx| s.set_value(folder, window, cx));
}

/// Changes the settings: the preview follows at once, the file a moment later.
pub(super) fn edit(d: &mut SettingsPage, cx: &mut Context<SettingsPage>, change: impl FnOnce(&mut Conf)) {
    let Some(conf) = d.mangohud.conf.as_mut() else { return };
    let before = conf.clone();
    change(conf);
    if *conf == before {
        return;
    }
    d.mangohud.confirm_reset = false;
    d.mangohud.save_gen += 1;
    let gen = d.mangohud.save_gen;
    cx.notify();
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(Duration::from_millis(250)).await;
        // One save at a time: each one checks the file is still the one the last left.
        loop {
            match this.update(cx, |d, _| d.mangohud.saving) {
                Ok(true) => cx.background_executor().timer(Duration::from_millis(50)).await,
                Ok(false) => break,
                Err(_) => return,
            }
        }
        let Ok(Some((conf, path, expected, paths))) = this.update(cx, |d, _| {
            let st = &mut d.mangohud;
            let conf = st.conf.clone().filter(|_| st.save_gen == gen)?;
            st.saving = true;
            Some((conf, st.path.clone(), st.disk.clone(), d.ctx.data_paths.clone()))
        }) else {
            return;
        };
        let res: std::io::Result<Result<(String, Option<PathBuf>), String>> = cx
            .background_spawn(async move {
                let now = conf::read_text(&path)?;
                if expected.as_ref().is_some_and(|e| *e != now) {
                    return Ok(Err(now));
                }
                let text = conf.save(&path)?;
                steam_games_follow(&paths);
                Ok(Ok((text, latest_backup(&path))))
            })
            .await;
        this.update(cx, |d, cx| {
            let st = &mut d.mangohud;
            st.saving = false;
            match res {
                Ok(Ok((text, backup))) => {
                    st.error = None;
                    st.disk = Some(text);
                    st.backup = backup;
                    if let Some(c) = st.conf.as_mut() {
                        c.ours = true;
                    }
                }
                // Changed outside Heronite: what is there now shows, and stays.
                Ok(Err(now)) => {
                    st.conf = Some(Conf::parse(&now));
                    st.disk = Some(now);
                    st.resync = true;
                    st.notice = Some(
                        tr!("MangoHud.conf changed outside Heronite, so it was read again and the last change here was not saved.").into(),
                    );
                }
                Err(e) => st.error = Some(tr!("Could not save {path}: {error}", path = st.path.display(), error = e).into()),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// The settings file of Steam games follows the user's (Game defaults → MangoHud → Also in Steam
/// games).
fn steam_games_follow(paths: &heronite_data::DataPaths) {
    let global = heronite_launch::settings::GlobalSettings::load(paths);
    if let Err(e) = heronite_launch::mangohud::steam::refresh(&global, &heronite_launch::SystemProbe) {
        log::warn!("MangoHud: the settings of Steam games: {e}");
    }
}

/// Turns the switch `key` on or off.
pub(super) fn set_on(d: &mut SettingsPage, key: &str, on: bool, cx: &mut Context<SettingsPage>) {
    let key = key.to_string();
    edit(d, cx, |c| {
        if key == "fps_metrics" {
            if on {
                c.set(&key, catalog::FPS_METRICS)
            } else {
                c.remove(&key)
            }
        } else {
            c.set_on(&key, on)
        }
    });
}

/// Back to MangoHud's own settings (the user's own file is kept beside it).
fn reset(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let path = d.mangohud.path.clone();
    let paths = d.ctx.data_paths.clone();
    d.mangohud.confirm_reset = false;
    d.mangohud.save_gen += 1;
    cx.spawn_in(window, async move |this, cx| {
        let res = cx
            .background_spawn(async move {
                let res = Conf::reset(&path).map(|text| (text, latest_backup(&path)));
                steam_games_follow(&paths);
                res
            })
            .await;
        this.update_in(cx, |d, window, cx| {
            match res {
                Ok((text, backup)) => {
                    d.mangohud.conf = Some(Conf::parse(&text));
                    d.mangohud.disk = Some(text);
                    d.mangohud.backup = backup;
                    d.mangohud.error = None;
                    d.mangohud.notice = None;
                    sync_controls(d, window, cx);
                }
                Err(e) => {
                    d.mangohud.error = Some(tr!("Could not save {path}: {error}", path = d.mangohud.path.display(), error = e).into())
                }
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// The search picked one of the section's settings: its tab shows.
pub fn reveal(d: &mut SettingsPage, label: &str) {
    let tab = if look::LABELS.contains(&label) {
        Tab::Look
    } else if extras::GRAPHICS_LABELS.contains(&label) {
        Tab::Graphics
    } else if extras::KEYS_LABELS.contains(&label) {
        Tab::Keys
    } else {
        Tab::Shows
    };
    if matches!(label, "Presets" | "Preview") {
        d.mangohud.preview_open = true;
    }
    d.mangohud.tab = tab;
    d.mangohud.picker = None;
    d.mangohud.open_select = None;
}

/// `HERONITE_DEBUG_MANGOHUD=<action>[,<action>...]`, run once the section has its settings and
/// knows what is installed (for screenshots): `preset:<id>`, `colour:<key>` (opens its picker),
/// `install` (as if Install MangoHud were pressed), `reset` (asks to remove the file),
/// `set:<key>=<value>`, `on:<key>`, `off:<key>`, `find:<label>` (as if the search picked it).
fn debug_actions(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    if d.mangohud.debug_done || d.mangohud.conf.is_none() || d.mangohud.found.is_none() {
        return;
    }
    d.mangohud.debug_done = true;
    let Some(actions) = crate::env::value("HERONITE_DEBUG_MANGOHUD") else { return };
    for action in actions.split(',') {
        let (what, arg) = action.split_once(':').unwrap_or((action, ""));
        match what {
            "preset" => {
                if let Some(p) = catalog::PRESETS.iter().find(|p| p.id == arg) {
                    shows::apply_preset(d, p, cx);
                }
            }
            "colour" => look::open_picker(d, arg, window, cx),
            "install" => install::start(d, cx),
            "reset" => d.mangohud.confirm_reset = true,
            "set" => {
                if let Some((k, v)) = arg.split_once('=') {
                    let (k, v) = (k.to_string(), v.to_string());
                    edit(d, cx, move |c| c.set(&k, &v));
                }
            }
            "on" | "off" => set_on(d, arg, what == "on", cx),
            "find" => {
                let labels = look::LABELS.iter().chain(extras::GRAPHICS_LABELS).chain(extras::KEYS_LABELS);
                if let Some(&label) = labels.into_iter().find(|l| **l == arg) {
                    let setting = super::search::Setting { label, tab: None };
                    d.pick(super::search::Pick::Setting(super::Section::MangoHud, setting), window, cx);
                }
            }
            _ => {}
        }
    }
    sync_controls(d, window, cx);
    cx.notify();
}

/// Window height from which the preview stays in view while the settings under it scroll.
const PIN_PREVIEW_FROM: f32 = 960.;

/// Whether there is room for it: not with the presets under the sketch.
fn preview_pinned(window: &Window) -> bool {
    f32::from(crate::ui::content_size(window).height) >= PIN_PREVIEW_FROM && preview::beside(super::column_w(window))
}

/// Under the section's title, above what scrolls: the preview (when the window has room for it) and the tabs.
pub fn header(d: &SettingsPage, window: &Window, cx: &mut Context<SettingsPage>) -> Option<Div> {
    let conf = d.mangohud.conf.as_ref()?;
    let preview = preview_pinned(window).then(|| preview_card(d, conf, window, cx));
    Some(div().flex().flex_col().gap(px(12.)).children(preview).child(tabs(d).render(cx)))
}

/// The sketch of the HUD and the presets, under a line that folds them.
fn preview_card(d: &SettingsPage, conf: &Conf, window: &Window, cx: &mut Context<SettingsPage>) -> Div {
    let open = d.mangohud.preview_open;
    let toggle = div()
        .id("mangohud-preview-toggle")
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(theme::r_item()))
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.06)))
        .child(crate::ui::icon(Icon::Visibility, px(17.), theme::accent()))
        .child(div().flex_1().text_size(px(14.)).font_weight(theme::W_BOLD).child(format!("{} · {}", tr!("Preview"), tr!("Presets"))))
        .child(crate::ui::icon(if open { Icon::ExpandLess } else { Icon::ExpandMore }, px(18.), theme::nav_text()))
        .on_click(cx.listener(|d, _, _, cx| {
            d.mangohud.preview_open = !d.mangohud.preview_open;
            cx.notify();
        }));
    let content = open.then(|| preview::content(d, conf, super::column_w(window), cx));
    crate::ui::controls::card_box().p_0().child(toggle).children(content)
}

pub fn render(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> AnyElement {
    debug_actions(d, window, cx);
    if std::mem::take(&mut d.mangohud.resync) {
        sync_controls(d, window, cx);
    }
    let status = install::status(d, cx);
    let Some(conf) = d.mangohud.conf.clone() else {
        let text = d.mangohud.error.clone().unwrap_or_else(|| tr!("Reading MangoHud's settings\u{2026}").into());
        return div().flex().flex_col().child(status).child(div().mt(px(14.)).child(meta_text(text))).into_any_element();
    };
    let preview = (!preview_pinned(window)).then(|| preview_card(d, &conf, window, cx).mt(px(10.)));
    let body = match d.mangohud.tab {
        Tab::Shows => shows::render(d, &conf, cx),
        Tab::Look => look::render(d, &conf, window, cx),
        Tab::Graphics => extras::graphics(d, &conf, cx),
        Tab::Keys => extras::keys(d, window, cx),
    };
    let error = d.mangohud.error.clone().map(|e| div().mt(px(10.)).text_size(px(12.5)).text_color(crate::theme::danger_text()).child(e));
    let notice = d.mangohud.notice.clone().map(|n| div().mt(px(10.)).text_size(px(12.5)).text_color(crate::theme::warning()).child(n));
    div()
        .flex()
        .flex_col()
        .child(status)
        .children(preview)
        .children(error)
        .children(notice)
        .child(body)
        .child(caption(tr!("Settings file")))
        .child(install::file_card(d, cx))
        .into_any_element()
}

pub(super) fn tabs(d: &SettingsPage) -> super::topics::Tabs<Tab> {
    let items = [(Tab::Shows, Icon::BarChart), (Tab::Look, Icon::Palette), (Tab::Graphics, Icon::Memory), (Tab::Keys, Icon::Description)]
        .map(|(t, ic)| (t, t.label().into(), ic));
    super::topics::Tabs {
        items: items.into(),
        active: d.mangohud.tab,
        select: |d, t, _, _| {
            d.mangohud.tab = t;
            d.mangohud.picker = None;
            d.mangohud.open_select = None;
        },
    }
}
