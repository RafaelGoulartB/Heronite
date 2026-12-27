//! Controller profiles: what InputPlumber emulates and what each button
//! sends. The same draft drives the desktop editor and the console list.
mod console;
mod desktop;
mod names;
mod work;
use super::{overlay, pad::Part, Section, SettingsPage};
pub(crate) use console::{apply, rows};
pub(in crate::pages::settings) use desktop::header;
pub(super) use desktop::{card, editor, pick, typed};
use gpui_kit::{component::input::InputState, *};
use heronite_i18n::tr;
use heronite_input::{self as input, pads::Loose, tester::Reading, Device, Profile, Service, Settings};
use heronite_launch::input_setup::{JoyConPair, Plan};
use heronite_overlay::controller::Battery;
use std::collections::HashMap;
pub(super) use work::refresh;
use work::{run, Action};

/// What a controller nobody configured is offered as.
const COMMON_OUTPUT: &str = "xb360";

#[derive(Default)]
pub struct State {
    pub open: bool,
    busy: bool,
    advanced: bool,
    snapshot: Snapshot,
    /// The id of a managed controller or of a loose one.
    selected: String,
    /// The game being edited, empty for all of them.
    scope: String,
    draft: Profile,
    pending: HashMap<(String, String), Profile>,
    /// What the selected loose controller will be emulated as.
    takeover: String,
    alias: Option<Entity<InputState>>,
    filter: Option<Entity<InputState>>,
    menu: &'static str,
    page: desktop::Kind,
    /// The last action worked.
    done: bool,
    /// What it said, and whether it failed.
    message: Option<(String, bool)>,
    confirm: Option<Action>,
    test: Option<Reading>,
    generation: u64,
    scan: u64,
}

#[derive(Default, PartialEq, Eq)]
struct Snapshot {
    service: Option<Service>,
    setup: Option<Plan>,
    settings: Settings,
    /// Controllers InputPlumber leaves to Linux.
    loose: Vec<Loose>,
    batteries: HashMap<String, Battery>,
    problem: Option<String>,
}

/// Who keeps a controller managed when Heronite is not running.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Keeper {
    /// Our rule, emulating this.
    Rule(String),
    /// InputPlumber manages every controller, only while Heronite asks it to.
    Everything,
    /// A rule Heronite did not write.
    System,
}

/// Shared by the desktop switches and the gamepad-driven settings list.
#[derive(Clone, Copy)]
enum Shortcut {
    Swap,
    Keyboard,
    Wasd,
    Pointer,
}

impl Shortcut {
    const ALL: [Self; 4] = [Self::Swap, Self::Keyboard, Self::Wasd, Self::Pointer];

    fn id(self) -> &'static str {
        match self {
            Self::Swap => "input-swap",
            Self::Keyboard => "input-keys",
            Self::Wasd => "input-wasd",
            Self::Pointer => "input-pointer",
        }
    }

    fn label(self) -> String {
        match self {
            Self::Swap => tr!("Swap X and Y").into(),
            Self::Keyboard => tr!("Keyboard and mouse").into(),
            Self::Wasd => format!("{} → WASD", tr!("Left stick")),
            Self::Pointer => format!("{} → {}", tr!("Right stick"), tr!("Mouse")),
        }
    }

    fn enabled(self, p: &Profile) -> bool {
        match self {
            Self::Swap => p.xy_swapped(),
            Self::Keyboard => p.keyboard_enabled(),
            Self::Wasd => p.wasd,
            Self::Pointer => p.pointer,
        }
    }
}

impl State {
    pub fn new() -> Self {
        let mut s = Self::default();
        s.open = crate::env::value("HERONITE_DEBUG_CONTROLS").as_deref() == Some("devices");
        s
    }

    fn device(&self) -> Option<&Device> {
        self.snapshot.service.as_ref()?.devices.iter().find(|d| d.id == self.selected)
    }

    fn loose(&self) -> Option<&Loose> {
        self.snapshot.loose.iter().find(|p| p.id == self.selected)
    }

    fn name(&self, d: &Device) -> String {
        self.snapshot.settings.name(d).to_owned()
    }

    /// Every controller found, `(id, name)`: the managed ones first, in the players' order.
    fn controllers(&self) -> Vec<(String, String)> {
        let managed = self.snapshot.service.iter().flat_map(|s| &s.devices).map(|d| (d.id.clone(), self.name(d)));
        managed.chain(self.snapshot.loose.iter().map(|p| (p.id.clone(), p.name.clone()))).collect()
    }

    fn position(&self) -> usize {
        self.snapshot.service.as_ref().and_then(|s| s.devices.iter().position(|d| d.id == self.selected)).unwrap_or(0)
    }

    fn keeper(&self, d: &Device) -> Keeper {
        let setup = self.snapshot.setup.as_ref();
        if let Some(rule) = setup.and_then(|p| p.pad(&d.ids)) {
            Keeper::Rule(rule.output.clone())
        } else if setup.is_some_and(|p| p.others.contains(&d.config)) {
            Keeper::System
        } else if self.snapshot.service.as_ref().is_some_and(|s| s.manage) {
            Keeper::Everything
        } else {
            Keeper::System
        }
    }

    /// What a rule for `d` starts with: what all games see now.
    fn kept_output(&self, d: &Device) -> String {
        let chosen = self.snapshot.settings.devices.get(&d.id).and_then(|p| p.profiles.get("")).map(|p| p.output.as_str());
        let wanted = chosen.filter(|o| !o.is_empty()).unwrap_or(&d.output);
        if input::OUTPUTS.iter().any(|(id, _)| *id == wanted) { wanted } else { COMMON_OUTPUT }.into()
    }

    /// Half of a pair of Joy-Con 2 is here, or was joined before.
    fn joycons(&self) -> bool {
        let half = |ids: &str| JoyConPair::HALVES.contains(&ids);
        self.snapshot.setup.as_ref().is_some_and(|p| p.joycons)
            || self.snapshot.loose.iter().any(|p| half(&p.ids))
            || self.snapshot.service.iter().flat_map(|s| &s.devices).any(|d| half(&d.ids))
    }

    fn profile(&self, scope: &str) -> Option<&Profile> {
        self.snapshot.settings.devices.get(&self.selected)?.profiles.get(scope)
    }

    fn saved(&self) -> Profile {
        self.profile(&self.scope).or_else(|| self.profile("")).cloned().unwrap_or_default()
    }

    fn dirty(&self) -> bool {
        self.draft != self.saved()
    }

    /// A change of the draft: what the last action said is over.
    fn edited(&mut self) {
        self.done = false;
        self.message = None;
    }

    fn stash(&mut self) {
        if !self.selected.is_empty() && self.dirty() {
            self.pending.insert((self.selected.clone(), self.scope.clone()), self.draft.clone());
        }
    }

    fn switch_game(&mut self, scope: String) {
        self.stash();
        self.scope = scope;
        self.load();
    }

    fn load(&mut self) {
        self.draft = self.pending.remove(&(self.selected.clone(), self.scope.clone())).unwrap_or_else(|| self.saved());
        self.menu = "";
        self.confirm = None;
        self.edited();
    }

    fn select(&mut self, id: String) {
        self.stop();
        self.stash();
        self.selected = id;
        self.alias = None;
        self.takeover = COMMON_OUTPUT.into();
        self.load();
    }

    /// Keeps the controller shown while it is there.
    fn reselect(&mut self) {
        if self.device().is_none() && self.loose().is_none() {
            let first = self.controllers().into_iter().next().map(|(id, _)| id).unwrap_or_default();
            if first != self.selected {
                self.select(first);
            }
        }
    }

    fn shortcut(&mut self, shortcut: Shortcut, on: bool) {
        match shortcut {
            Shortcut::Swap => self.draft.set_xy_swapped(on),
            Shortcut::Keyboard => self.draft.set_keyboard(on),
            Shortcut::Wasd => self.draft.wasd = on,
            Shortcut::Pointer => self.draft.pointer = on,
        }
        self.edited();
    }

    fn undo_changes(&mut self) {
        self.draft = self.saved();
        self.menu = "";
        self.edited();
    }

    fn reset_mappings(&mut self) {
        let output = std::mem::take(&mut self.draft.output);
        self.draft = Profile { output, ..Default::default() };
        self.edited();
    }

    fn has_mappings(&self) -> bool {
        !self.draft.buttons.is_empty() || self.draft.pointer || self.draft.wasd || self.draft.keyboard_enabled()
    }

    /// `dst` empty, or the button itself: it sends what it always did.
    fn bind(&mut self, key: &str, dst: &str) {
        self.draft.bind(key, if dst == key { "" } else { dst });
        self.edited();
    }

    /// The buttons the controller reports.
    fn sources(&self) -> Vec<&'static str> {
        let Some(d) = self.device() else { return vec![] };
        input::BUTTONS
            .iter()
            .filter(|(k, _)| d.buttons.iter().any(|s| s == k || s.strip_prefix("Axis") == Some(*k)))
            .map(|(k, _)| *k)
            .collect()
    }

    /// The controllers this InputPlumber can emulate.
    fn outputs(&self) -> Vec<&'static str> {
        let supported = self.snapshot.service.as_ref().map(|s| s.outputs.as_slice()).unwrap_or_default();
        input::OUTPUTS.iter().filter(|(k, _)| supported.iter().any(|id| id == k)).map(|(k, _)| *k).collect()
    }

    /// What the draft makes games see.
    fn output(&self) -> String {
        if !self.draft.output.is_empty() {
            return self.draft.output.clone();
        }
        self.device().map(|d| self.snapshot.settings.native_output(d).to_owned()).unwrap_or_default()
    }

    /// The buttons that controller has: only the Elite has back ones.
    fn targets(&self) -> Vec<&'static str> {
        let count = if self.output() == "xbox-elite" { 21 } else { 17 };
        input::BUTTONS.iter().take(count).map(|(k, _)| *k).collect()
    }

    pub(super) fn stop(&mut self) {
        self.generation += 1;
        if self.test.take().is_some() {
            crate::overlay::set_recording(false);
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.stop();
    }
}

fn part(code: &str) -> Part {
    match code {
        "South" => Part::A,
        "East" => Part::B,
        "North" => Part::X,
        "West" => Part::Y,
        "LeftBumper" => Part::LB,
        "RightBumper" => Part::RB,
        "LeftStick" => Part::LStick,
        "RightStick" => Part::RStick,
        "LeftTrigger" => Part::LT,
        "RightTrigger" => Part::RT,
        "Start" => Part::Menu,
        "Select" => Part::View,
        "Guide" => Part::Guide,
        _ => Part::DPad,
    }
}

struct Game {
    key: String,
    title: String,
    store: String,
    /// It has a profile of its own.
    own: bool,
    /// It has changes to save.
    pending: bool,
}

/// The games of the library by name, those with a profile first.
fn games(d: &SettingsPage) -> Vec<Game> {
    let s = &d.controls.devices;
    let mut games: Vec<Game> = d
        .storage
        .library()
        .iter()
        .flat_map(|lib| &lib.games)
        .filter(|g| !g.hidden)
        .map(|g| Game {
            own: s.profile(&g.key).is_some(),
            pending: s.pending.contains_key(&(s.selected.clone(), g.key.clone())),
            key: g.key.clone(),
            title: g.title.clone(),
            store: g.source_label.to_string(),
        })
        .collect();
    games.sort_by_cached_key(|g| (!(g.own || g.pending), g.title.to_lowercase()));
    games.insert(0, Game { key: String::new(), title: tr!("All games").into(), store: String::new(), own: false, pending: false });
    games
}

#[cfg(test)]
mod tests {
    use super::{Device, Keeper, Loose, Service, Snapshot, State};

    fn state() -> State {
        let device = Device { id: "pad".into(), ids: "054c:05c4".into(), output: "xb360".into(), ..Default::default() };
        let service = Service { devices: vec![device], outputs: vec!["xb360".into(), "ds5".into()], ..Default::default() };
        let loose =
            Loose { id: "loose".into(), name: "Pad".into(), ids: "2dc8:6009".into(), node: "/dev/input/event1".into(), bluetooth: None };
        let mut s = State::default();
        s.snapshot = Snapshot { service: Some(service), loose: vec![loose], ..Default::default() };
        s.reselect();
        s
    }

    #[test]
    fn drafts_wait_for_their_controller_and_game() {
        let mut s = state();
        assert_eq!(s.selected, "pad");
        s.bind("South", "KeySpace");
        s.switch_game("game".into());
        assert!(!s.dirty());
        s.select("loose".into());
        assert!(s.device().is_none() && s.loose().is_some());
        s.select("pad".into());
        s.switch_game(String::new());
        assert_eq!(s.draft.buttons["South"], "KeySpace");
        s.bind("South", "South");
        assert!(!s.dirty(), "a button that sends itself is not a change");
    }

    #[test]
    fn falls_back_to_a_controller_that_is_there() {
        let mut s = state();
        s.snapshot.service.as_mut().unwrap().devices.clear();
        s.reselect();
        assert_eq!(s.selected, "loose");
        s.snapshot.loose.clear();
        s.reselect();
        assert_eq!(s.selected, "");
    }

    #[test]
    fn says_who_keeps_a_controller_managed() {
        let mut s = state();
        let device = s.device().unwrap().clone();
        assert_eq!(s.keeper(&device), Keeper::System);
        s.snapshot.service.as_mut().unwrap().manage = true;
        assert_eq!(s.keeper(&device), Keeper::Everything);
    }
}
