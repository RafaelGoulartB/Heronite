//! The "Frame generation" tab: MAKO's settings in the running game, changed while it plays (`heronite_launch::mako::live`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::frame_gen::Method;
use heronite_launch::mako::{self, live, Mako, Quality};
use heronite_overlay::frame_gen::{find, Mako as Found};
use heronite_steam::{options, wrap, Change};

use super::{OverlayPanel, Tab};
use crate::console::kit::u;
use crate::console::list::{Row, Value};
use crate::dialogs::settings_panel::quality_label;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

const ON: &str = "fg-on";
const MODE: &str = "fg-mode";
const MULTIPLIER: &str = "fg-multiplier";
const TARGET: &str = "fg-target";
const HIGHEST: &str = "fg-highest";
const QUALITY: &str = "fg-quality";
const FLOW: &str = "fg-flow";
const FPS: &str = "fg-overlay";
const SAVE: &str = "fg-save";
/// A Steam game whose launch options give MAKO settings it reads once: writes them again, the way they are now.
const UPGRADE: &str = "fg-upgrade";

/// MAKO in the running game.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameGen {
    /// The game started without it.
    Off,
    /// It read its settings once: nothing changes until it starts again.
    Fixed,
    /// It follows `file`.
    Live { file: PathBuf, now: Mako },
}

/// The settings kept for the game's next start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Saving {
    #[default]
    Idle,
    Running,
    Done,
}

/// Number of the last change asked for, and of the last one written: presses in a row may finish out of order.
static ASKED: AtomicU64 = AtomicU64::new(0);
static WRITTEN: Mutex<u64> = Mutex::new(0);

fn write(file: &Path, now: &Mako, change: u64) -> Result<(), String> {
    let mut last = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if *last > change {
        return Ok(());
    }
    *last = change;
    live::write(file, now)
}

/// Looks at the game's processes, then reads the file they follow (blocking).
fn look(paths: &DataPaths, pid: u32, steam_app_id: Option<&str>) -> FrameGen {
    match find(pid, steam_app_id) {
        None => FrameGen::Off,
        Some(Found::Fixed) => FrameGen::Fixed,
        // A file of the user's own is theirs to change.
        Some(Found::File(file)) if !live::is_ours(paths, &file) => FrameGen::Fixed,
        Some(Found::File(file)) => of_file(file),
    }
}

fn of_file(file: PathBuf) -> FrameGen {
    match live::read(&file) {
        Ok(now) => FrameGen::Live { file, now },
        Err(e) => {
            log::warn!("overlay: MAKO settings: {e}");
            FrameGen::Fixed
        }
    }
}

/// Where a game's settings are saved.
enum Owner {
    /// Its launch options in Steam.
    Steam(String),
    Heronite(String),
}

/// Saves `m` for the next start of the game; `None` writes a Steam game's launch options again as they are (blocking).
fn save(paths: &DataPaths, owner: &Owner, m: Option<&Mako>) -> Result<(), String> {
    let changes = m.map(live::to_settings).unwrap_or_default();
    match owner {
        Owner::Heronite(app_name) => {
            let home = crate::env::home().unwrap_or_default();
            heronite_data::game_config::set_game_settings(paths, app_name, &home, &changes).map_err(|e| format!("{e:#}"))
        }
        Owner::Steam(app_id) => {
            let steam = crate::services::steam_library::steam(paths);
            let snapshot = steam.read(app_id)?;
            let mut parsed = options::parse(&snapshot.launch_options);
            if !parsed.editable || Method::of(&parsed.settings) != Method::Mako {
                return Err(tr!("Heronite did not write this game's launch options").into());
            }
            parsed.settings.extend(changes);
            mako::refresh(paths)?;
            let wrap = wrap::path(paths, snapshot.sandbox.as_deref());
            let line = options::build(&parsed.settings, &wrap.to_string_lossy());
            if line == snapshot.launch_options {
                return Ok(());
            }
            steam.apply(app_id, &Change { launch_options: Some(line), compat_tool: None }).map(|_| ())
        }
    }
}

/// `choices` with `current` among them.
fn steps(choices: &[u32], current: u32) -> Vec<u32> {
    let mut v = choices.to_vec();
    if !v.contains(&current) {
        v.push(current);
        v.sort_unstable();
    }
    v
}

fn number_row(
    id: &'static str,
    label: &'static str,
    choices: &[u32],
    now: u32,
    text: impl Fn(u32) -> String,
    ic: Icon,
    desc: &'static str,
) -> Row {
    let v = steps(choices, now);
    let index = v.iter().position(|n| *n == now).unwrap_or(0);
    Row::choice(id, label, v.into_iter().map(|n| text(n).into()).collect(), index).icon(ic).desc(desc).compact()
}

fn live_rows(m: &Mako, saving: Saving) -> Vec<Row> {
    let times = |n: u32| format!("{n}×");
    let (ic, desc) =
        if m.enabled { (Icon::PlayArrow, tr!("Pause it to compare")) } else { (Icon::Pause, tr!("Paused: only the game's own frames")) };
    let mut rows = vec![
        Row::toggle(ON, tr!("Frame generation"), m.enabled).icon(ic).desc(desc),
        Row::choice(MODE, tr!("Mode"), vec![tr!("Fixed").into(), tr!("Adaptive").into()], usize::from(m.adaptive))
            .icon(Icon::Tune)
            .desc(if m.adaptive { tr!("Fills up to a target FPS") } else { tr!("Always multiplies") })
            .compact(),
    ];
    let heavier = tr!("Higher may freeze a moment");
    if m.adaptive {
        rows.push(number_row(
            TARGET,
            tr!("Target FPS"),
            &mako::TARGET_FPS,
            m.target_fps,
            |n| n.to_string(),
            Icon::Flag,
            tr!("Often your screen's Hz"),
        ));
        rows.push(number_row(HIGHEST, tr!("Highest multiplier"), &mako::MULTIPLIERS, m.max_multiplier, times, Icon::BarChart, heavier));
    } else {
        rows.push(number_row(MULTIPLIER, tr!("Multiplier"), &mako::MULTIPLIERS, m.multiplier, times, Icon::BarChart, heavier));
    }
    rows.extend([
        Row::choice(
            QUALITY,
            tr!("Quality"),
            Quality::ALL.iter().map(|q| quality_label(*q).into()).collect(),
            Quality::ALL.iter().position(|q| *q == m.quality).unwrap_or(0),
        )
        .icon(Icon::Star),
        number_row(FLOW, tr!("Flow scale"), &mako::FLOW_SCALES, m.flow_scale, |n| format!("{n}%"), Icon::GridView, tr!("Lower is lighter")),
        Row::toggle(FPS, tr!("MAKO overlay"), m.overlay).icon(Icon::Visibility).desc(tr!("The real and the generated FPS")),
        match saving {
            Saving::Idle => Row::action(SAVE, tr!("Keep for this game")).icon(Icon::Save).desc(tr!("Until then, only for this session")),
            Saving::Running => Row::info(SAVE, tr!("Keep for this game"), tr!("Saving…")).icon(Icon::Save).enabled(false),
            Saving::Done => Row::info(SAVE, tr!("Keep for this game"), tr!("Saved")).icon(Icon::Check).enabled(false),
        },
    ]);
    rows
}

/// Changes `m` as the row `id` says; `false` when it is not one of these rows.
fn apply(m: &mut Mako, id: &str, value: &Value) -> bool {
    let pick = |choices: &[u32], now: u32, i: usize| steps(choices, now).get(i).copied().unwrap_or(now);
    match (id, value) {
        (ON, Value::Toggle(on)) => m.enabled = *on,
        (FPS, Value::Toggle(on)) => m.overlay = *on,
        (MODE, Value::Choice { index, .. }) => m.adaptive = *index == 1,
        (MULTIPLIER, Value::Choice { index, .. }) => m.multiplier = pick(&mako::MULTIPLIERS, m.multiplier, *index),
        (TARGET, Value::Choice { index, .. }) => m.target_fps = pick(&mako::TARGET_FPS, m.target_fps, *index),
        (HIGHEST, Value::Choice { index, .. }) => m.max_multiplier = pick(&mako::MULTIPLIERS, m.max_multiplier, *index),
        (FLOW, Value::Choice { index, .. }) => m.flow_scale = pick(&mako::FLOW_SCALES, m.flow_scale, *index),
        (QUALITY, Value::Choice { index, .. }) => m.quality = Quality::ALL.get(*index).copied().unwrap_or(m.quality),
        _ => return false,
    }
    true
}

impl OverlayPanel {
    /// The app id of a game Steam runs (the metadata's id is on other stores' copies too).
    pub(super) fn steam_app_id(&self) -> Option<String> {
        let game = self.game.as_ref()?;
        let by_name = game.game.app_name.strip_prefix("steam_").map(String::from);
        by_name.or_else(|| game.info.as_ref().filter(|i| i.runner == "steam").and_then(|i| i.steam_app_id.clone()))
    }

    /// Whether the running game has MAKO, and its settings now.
    pub(super) fn load_frame_gen(&mut self, cx: &mut Context<Self>) {
        if !self.tabs().contains(&Tab::FrameGen) {
            return;
        }
        // `HERONITE_DEBUG_OVERLAY_MAKO`: `off`, `fixed`, or the settings file the debug game pretends to follow (it is written).
        if let Some(v) = crate::env::value("HERONITE_DEBUG_OVERLAY_MAKO") {
            self.data.frame_gen = Some(match v.as_str() {
                "off" => FrameGen::Off,
                "fixed" => FrameGen::Fixed,
                file => of_file(file.into()),
            });
            return;
        }
        let Some(pid) = self.game.as_ref().and_then(|g| g.game.pid) else { return };
        let (paths, steam) = (self.paths.clone(), self.steam_app_id());
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { look(&paths, pid, steam.as_deref()) }).await;
            this.update(cx, |this, cx| {
                this.data.frame_gen = Some(found);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn frame_gen_rows(&self) -> Vec<Row> {
        match &self.data.frame_gen {
            Some(FrameGen::Live { now, .. }) => live_rows(now, self.data.frame_gen_saving),
            Some(FrameGen::Fixed) if self.steam_app_id().is_some() => vec![match self.data.frame_gen_saving {
                Saving::Idle => {
                    Row::action(UPGRADE, tr!("Allow changes from here")).icon(Icon::Tune).desc(tr!("From the game's next start"))
                }
                Saving::Running => Row::info(UPGRADE, tr!("Allow changes from here"), tr!("Saving…")).icon(Icon::Tune).enabled(false),
                Saving::Done => Row::info(UPGRADE, tr!("Allow changes from here"), tr!("Ready")).icon(Icon::Check).enabled(false),
            }],
            _ => Vec::new(),
        }
    }

    /// What the tab says when there is nothing to change.
    pub(super) fn render_frame_gen_note(&self) -> Option<Div> {
        let (title, text) = match self.data.frame_gen.as_ref()? {
            FrameGen::Live { .. } => return None,
            FrameGen::Off => (
                tr!("This game runs without MAKO"),
                tr!("Turn on MAKO FG in the game's settings, under Performance → Frame generation, and start the game again. Its settings then change here while you play."),
            ),
            FrameGen::Fixed if self.steam_app_id().is_none() => {
                (tr!("Not while this game is open"), tr!("It read MAKO's settings when it started. Start it again to change them here."))
            }
            FrameGen::Fixed if self.data.frame_gen_saving == Saving::Done => {
                (tr!("Start the game again"), tr!("From then on its frame generation changes here while you play."))
            }
            FrameGen::Fixed => (
                tr!("Not while this game is open"),
                tr!("Its launch options in Steam give MAKO settings it reads only once. Heronite can update them."),
            ),
        };
        let mark = div().size(u(56.)).rounded_full().bg(theme::white_a(0.08)).flex().items_center().justify_center().child(icon(
            Icon::Animation,
            u(26.),
            theme::text_muted(),
        ));
        Some(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(u(8.))
                .px(u(28.))
                .pt(u(36.))
                .pb(u(16.))
                .text_center()
                .child(mark)
                .child(div().mt(u(6.)).text_size(u(18.)).font_weight(theme::W_BOLD).child(title))
                .child(div().text_size(u(14.)).line_height(u(20.)).text_color(theme::text_muted()).child(text)),
        )
    }

    pub(super) fn frame_gen_changed(&mut self, id: &str, value: &Value, cx: &mut Context<Self>) -> bool {
        let Some(FrameGen::Live { file, now }) = &mut self.data.frame_gen else { return false };
        if !apply(now, id, value) {
            return false;
        }
        let (file, now) = (file.clone(), now.clone());
        // Pausing is for this session: nothing to keep.
        if id != ON {
            self.data.frame_gen_saving = Saving::Idle;
        }
        let change = ASKED.fetch_add(1, Ordering::SeqCst) + 1;
        let writing = cx.background_spawn(async move { write(&file, &now, change) });
        cx.spawn(async move |this, cx| {
            if let Err(e) = writing.await {
                log::warn!("overlay: MAKO settings: {e}");
                this.update(cx, |this, cx| {
                    this.error = Some(tr!("Could not change frame generation: {err}", err = e).into());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        true
    }

    pub(super) fn frame_gen_activate(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let now = match (id, &self.data.frame_gen) {
            (SAVE, Some(FrameGen::Live { now, .. })) => Some(now.clone()),
            (UPGRADE, _) => None,
            _ => return false,
        };
        let Some(app_name) = self.game.as_ref().map(|g| g.game.app_name.clone()) else { return true };
        let owner = self.steam_app_id().map_or(Owner::Heronite(app_name), Owner::Steam);
        let paths = self.paths.clone();
        self.data.frame_gen_saving = Saving::Running;
        let debug = crate::env::value("HERONITE_DEBUG_OVERLAY").is_some();
        cx.spawn(async move |this, cx| {
            let asked = now.clone();
            let res = cx
                .background_spawn(async move {
                    if debug {
                        log::info!("overlay debug: saving the frame generation skipped");
                        return Ok(());
                    }
                    save(&paths, &owner, now.as_ref())
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        // Changed again meanwhile: that is not saved.
                        let same = match (&this.data.frame_gen, &asked) {
                            (Some(FrameGen::Live { now, .. }), Some(asked)) => live::to_settings(now) == live::to_settings(asked),
                            _ => true,
                        };
                        this.data.frame_gen_saving = if same { Saving::Done } else { Saving::Idle };
                    }
                    Err(e) => {
                        this.data.frame_gen_saving = Saving::Idle;
                        this.error = Some(tr!("Could not save: {err}", err = e).into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{apply, live, mako, save, steps, write, Mako, Method, Ordering, Owner, Quality, Value, ASKED};
    use super::{FLOW, HIGHEST, MODE, MULTIPLIER, ON, QUALITY, TARGET};

    #[test]
    fn a_row_changes_only_its_setting() {
        let choice = |index: usize| Value::Choice { options: Vec::new(), index };
        let start = Mako { enabled: true, target_fps: 100, ..Mako::default() };
        let after = |id: &str, v: Value| {
            let mut m = start.clone();
            assert!(apply(&mut m, id, &v));
            m
        };
        assert_eq!(after(ON, Value::Toggle(false)), Mako { enabled: false, ..start.clone() });
        assert_eq!(after(MODE, choice(1)), Mako { adaptive: true, ..start.clone() });
        assert_eq!(after(MULTIPLIER, choice(3)), Mako { multiplier: 5, ..start.clone() });
        assert_eq!(after(HIGHEST, choice(0)), Mako { max_multiplier: 2, ..start.clone() });
        assert_eq!(after(FLOW, choice(0)), Mako { flow_scale: 25, ..start.clone() });
        assert_eq!(after(QUALITY, choice(3)), Mako { quality: Quality::ExtraPerformance, ..start.clone() });
        // A value that is not a choice keeps its place among them.
        assert_eq!(steps(&mako::TARGET_FPS, 100)[3], 100);
        assert_eq!(after(TARGET, choice(3)), start);
        assert_eq!(after(TARGET, choice(4)).target_fps, 120);
        assert!(!apply(&mut start.clone(), "fps", &choice(0)));
    }

    #[test]
    fn a_late_write_does_not_undo_a_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("g.toml");
        std::fs::write(&file, "version = 2\n[[profile]]\nname = \"Heronite\"\n").unwrap();
        let of = |multiplier| Mako { enabled: true, multiplier, ..Mako::default() };
        let n = ASKED.fetch_add(2, Ordering::SeqCst) + 2;
        write(&file, &of(4), n).unwrap();
        write(&file, &of(3), n - 1).unwrap();
        assert_eq!(live::read(&file).unwrap(), of(4));
    }

    #[test]
    fn the_settings_are_kept_and_a_pause_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let on = Method::Mako.select().map(|(k, v)| (k.to_string(), v));
        heronite_data::game_config::set_game_settings(&paths, "g", "/h", &on).unwrap();
        let now = Mako { enabled: false, adaptive: true, target_fps: 144, flow_scale: 65, overlay: true, ..Mako::default() };
        save(&paths, &Owner::Heronite("g".into()), Some(&now)).unwrap();
        let saved = Mako::from_map(&heronite_data::game_config::load_game(&paths, "g", "/h"));
        assert_eq!(saved, Mako { enabled: true, ..now });
    }
}
