mod tabs;

use futures::FutureExt;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::overlay_prefs::{
    ChordButton, OverlayPrefs, PadCombo, PadKey, PadOpen, Side, DEFAULT_KEYBOARD_ACCELERATOR, VOLUME_STEPS,
};
use heronite_i18n::{tr, trn};
use heronite_overlay::input::Controller;
use heronite_platform::{supported, Feature};

use super::shortcuts::{self, Shortcut};
use super::topics::Topic;
use super::SettingsPage;
use crate::icons::Icon;
use crate::overlay::{labels, HotkeyState};
use crate::pages::PageCtx;
use crate::theme;
use crate::ui::controls::{caption, card, icon_badge, row, row_lead, tabs as seg_tabs, toggle, toggle_row, with_sub_rows};
use crate::ui::fields::{hotkey_box, hotkey_press, labeled, meta_text, needs_modifier_text, select_field, HotkeyPress};

pub struct State {
    pub(super) prefs: OverlayPrefs,
    saving: Option<futures::future::Shared<Task<()>>>,
    controllers: Option<Vec<Controller>>,
    hotkey: FocusHandle,
    hotkey_refused: Option<String>,
    button_open: bool,
    pad_open_menu: bool,
    record: Record,
    panel: tabs::State,
}

/// Recording a custom combination from the controller (Windows only).
#[derive(Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) enum Record {
    #[default]
    Idle,
    Listening(Listening),
    /// Why the last one was refused.
    Failed(String),
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) struct Listening {
    /// Reading the controllers: dropping it stops.
    #[cfg(windows)]
    _thread: crate::console::input::PadThread,
    _task: Task<()>,
    /// For the countdown until it gives up.
    started: std::time::Instant,
    held: PadCombo,
    /// The most buttons held together so far.
    most: PadCombo,
    /// Buttons down that cannot be part of it (names).
    others: Vec<&'static str>,
    /// The first of them pressed.
    refused: Option<&'static str>,
}

impl Drop for Listening {
    /// Settings closed while recording: the desktop controller acts again.
    fn drop(&mut self) {
        crate::overlay::set_recording(false);
    }
}

/// How long recording waits for a press.
const RECORD_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl State {
    pub fn new(ctx: &PageCtx, cx: &mut Context<SettingsPage>) -> Self {
        // The shortcut's state (registered, failed) changes in the service.
        if let Some(service) = crate::overlay::get(cx) {
            cx.observe(&service, |_, _, cx| cx.notify()).detach();
        }
        Self {
            prefs: OverlayPrefs::load(&ctx.app),
            saving: None,
            controllers: None,
            hotkey: cx.focus_handle(),
            hotkey_refused: None,
            button_open: false,
            pad_open_menu: false,
            record: Record::Idle,
            panel: tabs::State::default(),
        }
    }
}

/// Lists the controllers when the section shows.
pub fn shown(cx: &mut Context<SettingsPage>) {
    cx.spawn(async move |this, cx| {
        let list = cx.background_spawn(async { heronite_overlay::input::list_controllers() }).await;
        this.update(cx, |d, cx| {
            crate::console::look::controllers_found(&list);
            d.overlay.controllers = Some(list);
            cx.notify();
        })
        .ok();
    })
    .detach();
}

impl SettingsPage {
    /// The in-game overlay is on (Settings → Screenshots dims its rows when not).
    pub(super) fn overlay_enabled(&self) -> bool {
        self.overlay.prefs.enabled
    }
}

/// Changes the options, saves them (off the UI thread) and hands them to the
/// overlay.
pub(super) fn update(d: &mut SettingsPage, cx: &mut Context<SettingsPage>, change: impl FnOnce(&mut OverlayPrefs)) {
    change(&mut d.overlay.prefs);
    let prefs = d.overlay.prefs.clone();
    let app = d.ctx.app.clone();
    let saved = prefs.clone();
    let previous = d.overlay.saving.take();
    let write = cx
        .background_spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            if let Err(e) = saved.save(&app) {
                log::warn!("saving the overlay options: {e:#}");
            }
        })
        .shared();
    d.overlay.saving = Some(write.clone());
    cx.background_spawn(write).detach();
    if let Some(service) = crate::overlay::get(cx) {
        service.update(cx, |s, cx| s.set_prefs(prefs, cx));
    }
    cx.notify();
}

/// Turns the overlay on (Settings → Controller, while its shortcuts wait for it).
pub(super) fn turn_on(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    update(d, cx, |p| p.enabled = true);
}

/// The controllers found; `None` while they are looked for.
pub(super) fn controllers(d: &SettingsPage) -> Option<&[Controller]> {
    d.overlay.controllers.as_deref()
}

/// The controllers found again (Settings → Controller looks every few seconds).
pub(super) fn set_controllers(d: &mut SettingsPage, list: Vec<Controller>) {
    d.overlay.controllers = Some(list);
}

/// The controllers found; `None` while they are looked for.
fn overlay_controllers(d: &SettingsPage) -> Option<Vec<&Controller>> {
    d.overlay.controllers.as_ref().map(|l| l.iter().collect())
}

fn controllers_text(list: Option<&[&Controller]>) -> String {
    match list {
        None => tr!("Looking for controllers…").into(),
        Some([]) => tr!("None found. Connect a controller; it is looked for again when a game starts.").into(),
        Some(l) => l.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "),
    }
}

pub(super) fn step_label(step: u8) -> &'static str {
    match step {
        2 => "2%",
        10 => "10%",
        _ => "5%",
    }
}

/// The button as written after "Guide +".
pub(super) fn button_short(b: ChordButton) -> String {
    match b {
        ChordButton::Left => "←".into(),
        ChordButton::Right => "→".into(),
        ChordButton::Start => tr!("Menu").into(),
        ChordButton::Select => heronite_i18n::trc!("controller", "View").into(),
        b => b.as_str().into(),
    }
}

/// The button in the menu.
pub(super) fn button_label(b: ChordButton) -> String {
    match b {
        ChordButton::Left => tr!("D-pad left").into(),
        ChordButton::Right => tr!("D-pad right").into(),
        ChordButton::Start => tr!("Menu (Start)").into(),
        ChordButton::Select => tr!("View (Select / Back)").into(),
        b => b.as_str().into(),
    }
}

pub(super) fn shot_title(p: &OverlayPrefs) -> String {
    labels::screenshot(&button_short(screenshot_button(p)))
}

/// The button is one of those that open the overlay (Windows), so it cannot
/// be held with them for the screenshot.
fn stands_for_guide(b: ChordButton) -> bool {
    let key = match b {
        ChordButton::RB => PadKey::RB,
        ChordButton::LB => PadKey::LB,
        ChordButton::Left => PadKey::Left,
        ChordButton::Right => PadKey::Right,
        ChordButton::Start => PadKey::Start,
        ChordButton::Select => PadKey::Back,
        _ => return false,
    };
    cfg!(windows)
        && match crate::overlay::pad_open() {
            PadOpen::BackStart => matches!(key, PadKey::Start | PadKey::Back),
            PadOpen::Custom => crate::overlay::pad_combo().contains(key),
            PadOpen::Guide | PadOpen::GuideTwice | PadOpen::Sticks => false,
        }
}

/// The overlay's controller buttons this system offers: a choice on Windows.
pub(super) fn pad_choices() -> &'static [PadOpen] {
    PadOpen::offered()
}

/// Whether Settings offers a choice of the overlay's controller button.
pub(super) fn pad_choosable() -> bool {
    pad_choices().len() > 1
}

/// The buttons the screenshot can use here.
pub(super) fn screenshot_buttons() -> Vec<ChordButton> {
    ChordButton::ALL.into_iter().filter(|b| !stands_for_guide(*b)).collect()
}

/// The saved one, or the first free one while it opens the overlay (what the
/// input thread uses too).
pub(super) fn screenshot_button(p: &OverlayPrefs) -> ChordButton {
    let free = screenshot_buttons();
    if free.contains(&p.screenshot_button) {
        p.screenshot_button
    } else {
        free.first().copied().unwrap_or(ChordButton::RB)
    }
}

/// While the saved screenshot button opens the overlay.
fn reserved_note(p: &OverlayPrefs) -> String {
    tr!(
        "This button opens the overlay, so the screenshot uses {other} until you choose another.",
        other = button_label(screenshot_button(p))
    )
}

fn controller_limits() -> String {
    tr!("Windows cannot block the controller: the game also receives {held}. The open panel takes the focus, which keeps its buttons out of most games; games that read the controller in the background still receive them.", held = labels::held_text())
}

fn controller_support() -> &'static str {
    tr!("Xbox controllers are read through XInput, others (PlayStation, Switch, D-input) through SDL. If a tool such as DS4Windows also presents a controller as an Xbox one, hide the original with HidHide, or each press counts twice.")
}

/// The choice of the overlay's controller button (Windows).
fn pad_open_card(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let current = d.overlay.prefs.pad();
    let options: Vec<(SharedString, bool)> = pad_choices().iter().map(|b| (labels::pad_open_label(*b).into(), *b == current)).collect();
    let select = select_field(
        "overlay-pad-open",
        None,
        labels::pad_open_label(current),
        false,
        d.overlay.pad_open_menu,
        options,
        cx,
        |d: &mut SettingsPage, _, cx| {
            d.overlay.pad_open_menu = !d.overlay.pad_open_menu;
            cx.notify();
        },
        |d: &mut SettingsPage, i, _, cx| {
            d.overlay.pad_open_menu = false;
            set_pad_open(d, pad_choices()[i], cx);
        },
    );
    let desc = pad_open_status(d);
    let Record::Listening(listening) = &d.overlay.record else {
        return card([row(tr!("Controller button"), Some(desc.as_str()), div().w(px(260.)).child(select)).into_any_element()]);
    };
    // Recording: the choice gives way to what is being recorded.
    let cancel = crate::ui::controls::button_sm("overlay-pad-record-cancel", crate::ui::controls::ButtonKind::Glass, tr!("Cancel"))
        .on_click(cx.listener(|d, _, _, cx| stop_recording(d, Record::Idle, cx)));
    card([row(tr!("Controller button"), Some(desc.as_str()), cancel).into_any_element(), recording_panel(listening).into_any_element()])
}

/// What is being recorded: the buttons held now as the controller names
/// them, empty places before the first one, and what it takes.
fn recording_panel(l: &Listening) -> Div {
    let shown = if l.held.is_empty() { l.most } else { l.held };
    let dot = div().size(px(10.)).rounded_full().bg(theme::danger());
    let dot = if theme::animations() {
        dot.with_animation(
            "overlay-pad-record-dot",
            Animation::new(std::time::Duration::from_millis(1100)).repeat().with_max_fps(30.),
            |el, t| el.opacity(0.3 + 0.7 * (1. - (2. * t - 1.).abs())),
        )
        .into_any_element()
    } else {
        dot.into_any_element()
    };
    let left = RECORD_WAIT.saturating_sub(l.started.elapsed()).as_secs() + 1;
    let countdown = (shown.is_empty() && l.refused.is_none()).then(|| trn!(left, "Stops in {n} second", "Stops in {n} seconds"));
    let place = || div().h(px(22.)).w(px(34.)).rounded_full().border_1().border_dashed().border_color(theme::ink_a(0.3));
    let plus = || div().text_size(px(13.)).text_color(theme::text_muted()).child("+");
    let mut keys = div().flex().items_center().gap(px(8.)).min_h(px(30.));
    if shown.is_empty() {
        keys = keys.child(place()).child(plus()).child(place());
    } else {
        for (i, key) in shown.keys().enumerate() {
            if i > 0 {
                keys = keys.child(plus());
            }
            keys = keys.child(super::controls::glyph(key.as_str()));
        }
    }
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .mb(px(12.))
        .p(px(14.))
        .rounded(px(12.))
        .border_1()
        .border_color(theme::accent())
        .bg(theme::accent_tint())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(dot)
                .child(div().text_size(px(13.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(tr!("Recording")))
                .child(div().flex_1())
                .children(countdown.map(|c| div().text_size(px(12.)).text_color(theme::text_muted()).child(c))),
        )
        .child(keys)
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme::text_muted())
                .child(tr!("Hold two or three of LB, RB, LT, RT, Back, Start, L3, R3, Guide, ← and →, then let go to save.")),
        )
}

/// Under the choice: the recording's state, else what the button is.
pub(super) fn pad_open_status(d: &SettingsPage) -> String {
    match &d.overlay.record {
        Record::Listening(_) => tr!("Press the buttons together on the controller, then let go.").into(),
        Record::Failed(why) => why.clone(),
        Record::Idle => labels::pad_open_desc().into(),
    }
}

/// The recording's state while it is not idle, for Settings → Controller.
pub(super) fn recording_note(d: &SettingsPage) -> Option<String> {
    (!matches!(d.overlay.record, Record::Idle)).then(|| pad_open_status(d))
}

/// Changes the overlay's controller button. Custom without a combination, or
/// chosen again, records one from the controller.
pub(super) fn set_pad_open(d: &mut SettingsPage, pad: PadOpen, cx: &mut Context<SettingsPage>) {
    if pad == PadOpen::Custom && (!d.overlay.prefs.pad_combo.is_valid() || d.overlay.prefs.pad() == PadOpen::Custom) {
        return start_recording(d, cx);
    }
    if !matches!(d.overlay.record, Record::Idle) {
        stop_recording(d, Record::Idle, cx);
    }
    update(d, cx, |p| p.pad_open = pad);
}

#[cfg(windows)]
fn start_recording(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    use futures::StreamExt;
    let Some((thread, mut rx)) = crate::console::input::start_raw() else {
        d.overlay.record = Record::Failed(tr!("No controller found").into());
        return cx.notify();
    };
    let task = cx.spawn(async move |this, cx| loop {
        // Ticks redraw the countdown; a press ends the wait.
        let tick = cx.background_executor().timer(std::time::Duration::from_millis(250));
        let alive = match futures::future::select(rx.next(), tick).await {
            futures::future::Either::Left((None, _)) => break,
            futures::future::Either::Left((Some(ev), _)) => this.update(cx, |d, cx| recorded(d, ev, cx)).is_ok(),
            futures::future::Either::Right(_) => this
                .update(cx, |d, cx| {
                    let Record::Listening(l) = &d.overlay.record else { return };
                    if l.most.is_empty() && l.refused.is_none() && l.started.elapsed() >= RECORD_WAIT {
                        stop_recording(d, Record::Failed(tr!("Nothing was pressed: choose Custom again to record.").into()), cx);
                    } else {
                        cx.notify();
                    }
                })
                .is_ok(),
        };
        if !alive {
            break;
        }
    });
    let listening = Listening {
        _thread: thread,
        _task: task,
        started: std::time::Instant::now(),
        held: PadCombo::EMPTY,
        most: PadCombo::EMPTY,
        others: Vec::new(),
        refused: None,
    };
    stop_recording(d, Record::Listening(listening), cx);
}

/// Only Windows offers a choice.
#[cfg(not(windows))]
fn start_recording(_d: &mut SettingsPage, _cx: &mut Context<SettingsPage>) {}

fn stop_recording(d: &mut SettingsPage, next: Record, cx: &mut Context<SettingsPage>) {
    // The one replaced lets go of the flag as it drops: set after.
    d.overlay.record = next;
    crate::overlay::set_recording(matches!(d.overlay.record, Record::Listening(_)));
    cx.notify();
}

/// A controller event while recording.
#[cfg(windows)]
fn recorded(d: &mut SettingsPage, ev: heronite_platform::controllers::Event, cx: &mut Context<SettingsPage>) {
    use heronite_platform::controllers::{Axis, Event};
    let Record::Listening(l) = &mut d.overlay.record else { return };
    let (key, down) = match ev {
        Event::Button { button, down, .. } => (record_key(button), down),
        Event::Axis { axis: Axis::LeftTrigger, value, .. } if !(0.3..=0.6).contains(&value) => (Ok(PadKey::LT), value > 0.6),
        Event::Axis { axis: Axis::RightTrigger, value, .. } if !(0.3..=0.6).contains(&value) => (Ok(PadKey::RT), value > 0.6),
        _ => return,
    };
    match (key, down) {
        (Ok(k), true) => l.held = l.held.with(k),
        (Ok(k), false) => l.held = l.held.without(k),
        (Err(name), true) => {
            l.refused.get_or_insert(name);
            l.others.push(name);
        }
        (Err(name), false) => l.others.retain(|n| *n != name),
    }
    if l.held.len() > l.most.len() {
        l.most = l.held;
    }
    // Done once everything is let go.
    if !l.held.is_empty() || !l.others.is_empty() || (l.most.is_empty() && l.refused.is_none()) {
        return cx.notify();
    }
    let (most, refused) = (l.most, l.refused);
    if let Some(name) = refused {
        let why = tr!("{key} cannot be part of it: the face buttons and ↑ / ↓ belong to the game and to the shortcuts.", key = name);
        return stop_recording(d, Record::Failed(why), cx);
    }
    if !most.is_valid() {
        return stop_recording(d, Record::Failed(tr!("Press two or three buttons together.").into()), cx);
    }
    stop_recording(d, Record::Idle, cx);
    update(d, cx, |p| {
        p.pad_open = PadOpen::Custom;
        p.pad_combo = most;
    });
}

/// The button of a combination, or the name of one that cannot be part of it.
#[cfg(windows)]
fn record_key(button: heronite_platform::controllers::Button) -> Result<PadKey, &'static str> {
    use heronite_platform::controllers::Button as B;
    Ok(match button {
        B::LeftShoulder => PadKey::LB,
        B::RightShoulder => PadKey::RB,
        B::Back => PadKey::Back,
        B::Start => PadKey::Start,
        B::LeftStick => PadKey::L3,
        B::RightStick => PadKey::R3,
        B::Guide => PadKey::Guide,
        B::DPadLeft => PadKey::Left,
        B::DPadRight => PadKey::Right,
        B::South => return Err("A"),
        B::East => return Err("B"),
        B::West => return Err("X"),
        B::North => return Err("Y"),
        B::DPadUp => return Err("↑"),
        B::DPadDown => return Err("↓"),
    })
}

/// The Guide screenshot toggle and its button, here and in Settings →
/// Screenshots.
pub(super) fn pad_shot_card(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let p = &d.overlay.prefs;
    let options: Vec<(SharedString, bool)> =
        screenshot_buttons().iter().map(|b| (button_label(*b).into(), *b == screenshot_button(p))).collect();
    let select = select_field(
        "overlay-shot-button",
        None,
        button_label(screenshot_button(p)),
        false,
        d.overlay.button_open,
        options,
        cx,
        |d: &mut SettingsPage, _, cx| {
            d.overlay.button_open = !d.overlay.button_open;
            cx.notify();
        },
        |d: &mut SettingsPage, i, _, cx| {
            d.overlay.button_open = false;
            update(d, cx, |p| p.screenshot_button = screenshot_buttons()[i]);
        },
    );
    card([with_sub_rows(
        toggle_row("overlay-shot", shot_title(p), Some(&shot_desc(d)), p.screenshot_shortcut)
            .on_click(cx.listener(|d, _, _, cx| update(d, cx, |p| p.screenshot_shortcut = !p.screenshot_shortcut)))
            .into_any_element(),
        vec![row(
            labels::button_held(),
            Some(if screenshot_button(p) != p.screenshot_button { reserved_note(p) } else { labels::screenshot_button_desc() }.as_str()),
            div().w(px(220.)).child(select),
        )
        .into_any_element()],
    )])
}

fn moment_desc(p: &OverlayPrefs) -> String {
    if p.screenshot_shortcut && p.screenshot_button == ChordButton::Y {
        labels::moment_taken_by_screenshot()
    } else {
        tr!("Adds the time and a screenshot to the game's journal, to write about later in the overlay's Notes tab or the game's Journal.")
            .into()
    }
}

/// Where Guide + RB puts the screenshot: said without its settings on their page.
fn shot_desc(d: &SettingsPage) -> String {
    let own = super::Section::Screenshots;
    if d.section == own {
        return tr!("Saved in the game's folder, with a notice in the corner.").into();
    }
    tr!("Saved in the game's folder of {place}, with a notice in the corner.", place = own.place())
}

fn replay_desc(d: &SettingsPage) -> String {
    let (p, own) = (&d.overlay.prefs, super::Section::Replay);
    if p.screenshot_shortcut && p.screenshot_button == ChordButton::X {
        tr!("Off while Guide + X takes the screenshot: pick another button for it.").into()
    } else if !p.enabled {
        tr!("Needs the overlay: turn it on in Settings → Overlay.").into()
    } else if d.section == own {
        tr!("Saves the replay and marks it as a moment in the game's journal.").into()
    } else {
        tr!("Saves the replay ({place}) and marks it as a moment in the game's journal.", place = own.place())
    }
}

/// The Guide + X toggle, here and in Settings → Replay.
pub(super) fn replay_shortcut_row(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let p = &d.overlay.prefs;
    toggle_row("overlay-replay", labels::replay(), Some(replay_desc(d).as_str()), p.replay_shortcut)
        .on_click(cx.listener(|d, _, _, cx| update(d, cx, |p| p.replay_shortcut = !p.replay_shortcut)))
        .into_any_element()
}

/// [`replay_shortcut_row`] in a card of its own.
pub(super) fn replay_shortcut_card(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    card([replay_shortcut_row(d, cx)])
}

/// Console row of Guide + X, here and in Settings → Replay.
pub(super) fn console_replay_rows(d: &SettingsPage) -> Vec<crate::console::list::Row> {
    if !supported(Feature::Replay) {
        return Vec::new();
    }
    let p = &d.overlay.prefs;
    vec![crate::console::list::Row::toggle("pad-replay", labels::replay(), p.replay_shortcut).desc(replay_desc(d))]
}

/// Applies a change of [`console_replay_rows`]; `false` when it is not one.
pub(super) fn console_apply_replay(d: &mut SettingsPage, outcome: &crate::console::list::Outcome, cx: &mut Context<SettingsPage>) -> bool {
    use crate::console::list::{Outcome, Value};
    if !supported(Feature::Replay) {
        return false;
    }
    match outcome {
        Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == "pad-replay" => {
            let on = *on;
            update(d, cx, |p| p.replay_shortcut = on);
            true
        }
        _ => false,
    }
}

fn hotkey_status(d: &SettingsPage, cx: &App) -> Option<(String, bool)> {
    if let Some(why) = &d.overlay.hotkey_refused {
        return Some((why.clone(), true));
    }
    let p = &d.overlay.prefs;
    if !p.enabled || !p.keyboard_shortcut {
        return None;
    }
    let state = crate::overlay::get(cx).map(|s| s.read(cx).hotkey_state().clone()).unwrap_or_default();
    Some(match state {
        HotkeyState::Idle => (tr!("The shortcut activates automatically when a game starts.").into(), false),
        HotkeyState::Registering => (tr!("Registering the shortcut…").into(), false),
        HotkeyState::Ready(_) => (tr!("Shortcut registered and ready.").into(), false),
        HotkeyState::Failed(e) => (e, true),
    })
}

pub fn render(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> AnyElement {
    let p = d.overlay.prefs.clone();
    let steps: Vec<(u8, &'static str)> = VOLUME_STEPS.iter().map(|s| (*s, step_label(*s))).collect();
    let step_tabs = {
        let page = cx.entity().downgrade();
        seg_tabs("overlay-step", &steps, p.volume_step, move |v, _, cx| {
            page.update(cx, |d, cx| update(d, cx, |p| p.volume_step = v)).ok();
        })
    };
    let side_tabs = {
        let page = cx.entity().downgrade();
        seg_tabs("overlay-side", &[(Side::Left, tr!("Left")), (Side::Right, tr!("Right"))], p.side, move |v, _, cx| {
            page.update(cx, |d, cx| update(d, cx, |p| p.side = v)).ok();
        })
    };
    let (desktop, desktop_ok) = crate::overlay::desktop_status();
    let status_line = |text: String, ok: bool| {
        div().text_size(px(13.)).text_color(if ok { theme::text_primary() } else { theme::danger_text() }).max_w(px(420.)).child(text)
    };
    let controllers = overlay_controllers(d);
    let found = controllers.as_ref().is_none_or(|l| !l.is_empty());

    let switch = row_lead(
        icon_badge(Icon::ViewSidebar),
        tr!("Turn on the overlay"),
        Some(labels::turn_on_desc().as_str()),
        toggle("overlay-enabled-sw", p.enabled, false),
    )
    .id("overlay-enabled")
    .cursor_pointer()
    .on_click(cx.listener(|d, _, _, cx| update(d, cx, |p| p.enabled = !p.enabled)));
    let main = card([switch.into_any_element()]);

    let pad_open = pad_choosable().then(|| pad_open_card(d, cx));

    let focused = d.overlay.hotkey.is_focused(window);
    let hotkey = hotkey_box(
        div().id("overlay-hotkey").track_focus(&d.overlay.hotkey).cursor_pointer().on_key_down(cx.listener(
            |d, ev: &KeyDownEvent, window, cx| {
                cx.stop_propagation();
                let a = match hotkey_press(&ev.keystroke, false) {
                    HotkeyPress::Set(a) => a,
                    HotkeyPress::Leave => {
                        d.overlay.hotkey_refused = None;
                        return d.leave_hotkey_field(window, cx);
                    }
                    HotkeyPress::NeedsModifier(a) => {
                        d.overlay.hotkey_refused = Some(needs_modifier_text(&a.replace("CommandOrControl", "Ctrl")));
                        return cx.notify();
                    }
                    HotkeyPress::Clear | HotkeyPress::Ignore => return,
                };
                d.overlay.hotkey_refused = shortcuts::taken_by(d, Shortcut::Overlay, &a, cx);
                if d.overlay.hotkey_refused.is_none() {
                    update(d, cx, |p| p.keyboard_accelerator = a);
                }
                cx.notify();
            },
        )),
        p.keyboard_accelerator.clone(),
        focused,
    );
    let keyboard = card([with_sub_rows(
        toggle_row(
            "overlay-keyboard",
            tr!("Open it with a keyboard shortcut"),
            Some(if cfg!(windows) {
                tr!("The same shortcut closes it. The panel takes keyboard focus: arrows, Enter, Esc and Q / E for the tabs. Games using raw input may still receive keys.")
            } else {
                tr!("The same shortcut closes it. Opened from the keyboard, the keyboard drives it: arrows, Enter, Esc and Q / E for the tabs; the game gets no keys until it closes.")
            }),
            p.keyboard_shortcut,
        )
        .on_click(cx.listener(|d, _, _, cx| update(d, cx, |p| p.keyboard_shortcut = !p.keyboard_shortcut)))
        .into_any_element(),
        vec![div()
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(labeled(tr!("Keyboard shortcut"), hotkey))
            .child(meta_text(tr!(
                "Click the field and press the key combination ({default} unless changed). It is registered with the desktop only while the overlay can open.",
                default = DEFAULT_KEYBOARD_ACCELERATOR
            )))
            .children(hotkey_status(d, cx).map(|(text, error)| {
                div().text_size(px(12.)).text_color(if error { theme::danger_text() } else { theme::success() }).child(text)
            }))
            .into_any_element()],
    )]);

    let shot = pad_shot_card(d, cx);
    let volume = card([
        toggle_row(
            "overlay-volume",
            labels::volume(),
            Some(tr!("Each press moves the system volume one step and shows the level.")),
            p.volume_shortcut,
        )
        .on_click(cx.listener(|d, _, _, cx| update(d, cx, |p| p.volume_shortcut = !p.volume_shortcut)))
        .into_any_element(),
        row(tr!("Volume step"), Some(tr!("Also used by the volume rows of the overlay.")), step_tabs).into_any_element(),
    ]);

    let moment = card([toggle_row("overlay-moment", labels::moment(), Some(moment_desc(&p).as_str()), p.moment_shortcut)
        .on_click(cx.listener(|d, _, _, cx| update(d, cx, |p| p.moment_shortcut = !p.moment_shortcut)))
        .into_any_element()]);

    let look = card([
        row(tr!("Side of the screen"), None, side_tabs).into_any_element(),
        toggle_row("overlay-without-game", tr!("Open it without a game too"), Some(labels::without_game_desc().as_str()), p.without_game)
            .on_click(cx.listener(|d, _, _, cx| update(d, cx, |p| p.without_game = !p.without_game)))
            .into_any_element(),
    ]);

    let status = card([
        row(tr!("Desktop"), None, status_line(desktop, desktop_ok)).into_any_element(),
        row(tr!("Controllers"), None, status_line(controllers_text(controllers.as_deref()), found)).into_any_element(),
    ]);

    let notes = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(6.))
        .when(cfg!(windows), |d| d.child(meta_text(controller_limits())).child(meta_text(controller_support())))
        .when(!cfg!(windows), |d| {
            d.child(meta_text(tr!("While the overlay is open, or the Guide button is held, the game does not get the controller's buttons.")))
                .child(meta_text(tr!(
                    "If Steam is open with Steam Input on, it uses the Guide button too: turn off \"Guide Button Focuses Steam\" in Steam → Settings → Controller."
                )))
                .child(meta_text(tr!(
                    "Games that read a controller directly (some PlayStation and Switch controllers) may still get the presses."
                )))
        });

    let dim = |el: Div| div().when(!p.enabled, |d| d.opacity(0.5)).child(el);
    let page = div().flex().flex_col();
    if d.topic == Some(Topic::Audio) {
        return page
            .when(!p.enabled, |col| col.child(div().mt(px(8.)).child(main)))
            .child(super::audio::render_mixer(d, window, cx))
            .into_any_element();
    }
    if d.topic == Some(Topic::Shortcuts) {
        return page
            // Off, nothing here does anything yet: its switch comes along.
            .when(!p.enabled, |col| col.child(div().mt(px(8.)).child(main)))
            .when_some(pad_open, |col, card| col.child(caption(tr!("Controller"))).child(dim(card)))
            .child(caption(tr!("Keyboard")))
            .child(dim(keyboard))
            .child(caption(tr!("Shortcuts without opening it")))
            .child(dim(div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(shot)
                .child(volume)
                .child(moment)
                .when(supported(Feature::Replay), |col| col.child(replay_shortcut_card(d, cx)))))
            .child(caption(tr!("Good to know")))
            .child(notes)
            .into_any_element();
    }
    page.child(div().mt(px(8.)).child(main))
        .child(caption(tr!("Tabs of the panel")))
        .child(dim(tabs::content(d, window, cx)))
        .child(caption(tr!("Opening it")))
        .child(dim(look))
        .child(caption(tr!("Status")))
        .child(status)
        .into_any_element()
}

const CONSOLE_ACCELERATORS: [&str; 4] = if cfg!(windows) {
    ["CommandOrControl+Shift+G", "CommandOrControl+Shift+O", "CommandOrControl+Alt+G", "CommandOrControl+Alt+O"]
} else {
    ["Super+G", "Super+O", "Super+Shift+G", "CommandOrControl+Shift+G"]
};

fn console_accelerators(current: &str) -> Vec<String> {
    let mut v: Vec<String> = CONSOLE_ACCELERATORS.iter().map(|s| s.to_string()).collect();
    if !v.iter().any(|s| s == current) {
        v.insert(0, current.to_string());
    }
    v
}

/// Console rows of the Guide screenshot, here and in Settings → Screenshots.
pub(super) fn console_pad_shot_rows(d: &SettingsPage) -> Vec<crate::console::list::Row> {
    use crate::console::list::Row;
    let p = &d.overlay.prefs;
    let index = screenshot_buttons().iter().position(|b| *b == screenshot_button(p)).unwrap_or(0);
    vec![
        Row::toggle("pad-shot", shot_title(p), p.screenshot_shortcut).desc(if cfg!(windows) { controller_limits() } else { String::new() }),
        Row::choice(
            "pad-shot-button",
            labels::button_held(),
            screenshot_buttons().iter().map(|b| button_label(*b).into()).collect(),
            index,
        )
        .desc(if screenshot_button(p) != p.screenshot_button { reserved_note(p) } else { String::new() }),
    ]
}

/// Applies a change of [`console_pad_shot_rows`]; `false` when it is not one.
pub(super) fn console_apply_pad_shot(
    d: &mut SettingsPage,
    outcome: &crate::console::list::Outcome,
    cx: &mut Context<SettingsPage>,
) -> bool {
    use crate::console::list::{Outcome, Value};
    match outcome {
        Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == "pad-shot" => {
            let on = *on;
            update(d, cx, |p| p.screenshot_shortcut = on);
        }
        Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "pad-shot-button" => {
            let button = screenshot_buttons().get(*index).copied().unwrap_or_default();
            update(d, cx, |p| p.screenshot_button = button);
        }
        _ => return false,
    }
    true
}

/// Console mode rows.
pub(super) fn console_rows(d: &SettingsPage, cx: &App) -> Vec<crate::console::list::Row> {
    use crate::console::list::Row;
    let p = &d.overlay.prefs;
    let step_index = VOLUME_STEPS.iter().position(|s| *s == p.volume_step).unwrap_or(1);
    let accelerators = console_accelerators(&p.keyboard_accelerator);
    let accel_index = accelerators.iter().position(|a| *a == p.keyboard_accelerator).unwrap_or(0);
    let (desktop, desktop_ok) = crate::overlay::desktop_status();
    let controllers = overlay_controllers(d);
    let found = match &controllers {
        None => String::new(),
        Some(l) => trn!(l.len(), "{n} controller found", "{n} controllers found"),
    };
    let mut rows = vec![
        Row::toggle("enabled", tr!("Turn on the overlay"), p.enabled).desc(labels::turn_on_short()),
        Row::toggle("without-game", tr!("Open it without a game too"), p.without_game)
            .desc(labels::without_game_short())
            .child_of("enabled"),
    ];
    rows.extend(tabs::console_rows(d));
    if pad_choosable() {
        let current = p.pad();
        rows.extend([
            Row::header(tr!("Controller")),
            Row::choice(
                "pad-open",
                tr!("Controller button"),
                pad_choices().iter().map(|b| labels::pad_open_label(*b).into()).collect(),
                pad_choices().iter().position(|b| *b == current).unwrap_or(0),
            )
            .desc(pad_open_status(d)),
        ]);
    }
    rows.extend([
        Row::header(tr!("Keyboard")),
        Row::toggle("keyboard", tr!("Open it with a keyboard shortcut"), p.keyboard_shortcut)
            .desc(tr!("The keyboard drives it while open: arrows, Enter, Esc, Q / E")),
        Row::choice("accelerator", tr!("Keyboard shortcut"), accelerators.into_iter().map(SharedString::from).collect(), accel_index)
            .desc(hotkey_status(d, cx).map(|(text, _)| text).unwrap_or_default())
            .child_of("keyboard"),
        Row::header(tr!("Shortcuts without opening it")),
    ]);
    rows.extend(console_pad_shot_rows(d));
    rows.extend([
        Row::toggle("volume", labels::volume(), p.volume_shortcut),
        Row::choice("step", tr!("Volume step"), VOLUME_STEPS.iter().map(|s| SharedString::from(step_label(*s))).collect(), step_index)
            .child_of("volume"),
        Row::toggle("moment", labels::moment(), p.moment_shortcut).desc(moment_desc(p)),
    ]);
    rows.extend(console_replay_rows(d));
    rows.extend(super::audio::mixer_rows(d));
    rows.extend([
        Row::header(tr!("Position")),
        Row::choice("side", tr!("Side of the screen"), vec![tr!("Left").into(), tr!("Right").into()], usize::from(p.side == Side::Right)),
        Row::header(tr!("Status")),
        Row::info("desktop", tr!("Desktop"), if desktop_ok { tr!("Supported") } else { tr!("Not supported") }).desc(desktop),
        Row::info("controllers", tr!("Controllers"), found).desc(controllers_text(controllers.as_deref())),
    ]);
    if cfg!(windows) {
        rows.extend([
            Row::header(tr!("Good to know")),
            Row::info("input-limits", tr!("Controller input"), "").desc(controller_limits()),
            Row::info("input-support", tr!("Controllers"), "").desc(controller_support()),
        ]);
    }
    rows
}

/// Applies a change; the row that keeps the focus when the rows change places.
pub(super) fn console_apply(
    d: &mut SettingsPage,
    outcome: crate::console::list::Outcome,
    cx: &mut Context<SettingsPage>,
) -> Option<SharedString> {
    let moved = tabs::console_apply(d, &outcome, cx);
    if moved.is_none() {
        console_change(d, outcome, cx);
    }
    moved
}

fn console_change(d: &mut SettingsPage, outcome: crate::console::list::Outcome, cx: &mut Context<SettingsPage>) {
    use crate::console::list::{Outcome, Value};
    if console_apply_pad_shot(d, &outcome, cx) || console_apply_replay(d, &outcome, cx) {
        return;
    }
    match outcome {
        Outcome::Changed(id, Value::Toggle(on)) => match id.as_ref() {
            "enabled" => update(d, cx, |p| p.enabled = on),
            "keyboard" => update(d, cx, |p| p.keyboard_shortcut = on),
            "without-game" => update(d, cx, |p| p.without_game = on),
            "volume" => update(d, cx, |p| p.volume_shortcut = on),
            "moment" => update(d, cx, |p| p.moment_shortcut = on),
            _ => {}
        },
        Outcome::Changed(id, Value::Choice { index, options }) => match id.as_ref() {
            "accelerator" => {
                if let Some(a) = options.get(index) {
                    let a = a.to_string();
                    update(d, cx, |p| p.keyboard_accelerator = a);
                }
            }
            "step" => update(d, cx, |p| p.volume_step = VOLUME_STEPS.get(index).copied().unwrap_or(5)),
            "pad-open" => {
                if let Some(pad) = pad_choices().get(index) {
                    set_pad_open(d, *pad, cx);
                }
            }
            "side" => update(d, cx, |p| p.side = if index == 1 { Side::Right } else { Side::Left }),
            _ => {}
        },
        _ => {}
    }
}
