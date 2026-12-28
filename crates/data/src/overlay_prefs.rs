use anyhow::Result;
use serde_json::{json, Value};

use crate::audio_prefs::MixerPrefs;
use crate::json_store;
use crate::paths::AppPaths;

/// Volume steps offered in Settings.
pub const VOLUME_STEPS: [u8; 3] = [2, 5, 10];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Left,
    Right,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "left" => Some(Side::Left),
            "right" => Some(Side::Right),
            _ => None,
        }
    }
}

/// The button held with Guide for a screenshot. Not ↑ / ↓ (the volume) nor
/// the triggers (many controllers report them as axes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChordButton {
    #[default]
    RB,
    LB,
    A,
    B,
    X,
    Y,
    Left,
    Right,
    Start,
    Select,
}

impl ChordButton {
    pub const ALL: [ChordButton; 10] = [
        ChordButton::RB,
        ChordButton::LB,
        ChordButton::A,
        ChordButton::B,
        ChordButton::X,
        ChordButton::Y,
        ChordButton::Left,
        ChordButton::Right,
        ChordButton::Start,
        ChordButton::Select,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ChordButton::RB => "RB",
            ChordButton::LB => "LB",
            ChordButton::A => "A",
            ChordButton::B => "B",
            ChordButton::X => "X",
            ChordButton::Y => "Y",
            ChordButton::Left => "Left",
            ChordButton::Right => "Right",
            ChordButton::Start => "Start",
            ChordButton::Select => "Select",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.as_str() == value)
    }
}

/// What on the controller opens the overlay (and is held for its shortcuts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadOpen {
    /// Guide (the Xbox / PS / Home button).
    Guide,
    /// Guide pressed twice in a row; held, it still makes the shortcuts.
    GuideTwice,
    /// Back + Start pressed together.
    BackStart,
    /// Both sticks pressed in together (L3 + R3).
    Sticks,
    /// The buttons of [`OverlayPrefs::pad_combo`] pressed together.
    Custom,
}

impl PadOpen {
    pub const ALL: [PadOpen; 5] = [PadOpen::Sticks, PadOpen::BackStart, PadOpen::Guide, PadOpen::GuideTwice, PadOpen::Custom];

    /// The ones this system reads, in the order Settings lists them. Linux
    /// reads Guide itself and keeps the game from seeing it; on Windows,
    /// Game Bar and Steam may want Guide, and Back + Start clashes with
    /// emulator hotkeys, hence the choice (and L3 + R3 first).
    pub fn offered() -> &'static [PadOpen] {
        if cfg!(windows) {
            &Self::ALL
        } else {
            &[PadOpen::Guide]
        }
    }

    /// The one used when none is saved.
    pub fn default_here() -> Self {
        Self::offered()[0]
    }

    /// This one if the system reads it, else [`Self::default_here`] (a
    /// choice copied from another system).
    pub fn resolved(self) -> Self {
        if Self::offered().contains(&self) {
            self
        } else {
            Self::default_here()
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PadOpen::Guide => "guide",
            PadOpen::GuideTwice => "guideTwice",
            PadOpen::BackStart => "backStart",
            PadOpen::Sticks => "sticks",
            PadOpen::Custom => "custom",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.as_str() == value)
    }
}

/// A button that can be part of a custom combination ([`PadCombo`]), by its
/// Xbox name. Not the face buttons nor ↑ / ↓: they belong to the game and to
/// the shortcuts held with the overlay's button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadKey {
    LB,
    RB,
    LT,
    RT,
    Back,
    Start,
    L3,
    R3,
    Guide,
    Left,
    Right,
}

impl PadKey {
    pub const ALL: [PadKey; 11] = [
        PadKey::LB,
        PadKey::RB,
        PadKey::LT,
        PadKey::RT,
        PadKey::Back,
        PadKey::Start,
        PadKey::L3,
        PadKey::R3,
        PadKey::Guide,
        PadKey::Left,
        PadKey::Right,
    ];

    /// Its name, saved and shown (not translated).
    pub fn as_str(self) -> &'static str {
        match self {
            PadKey::LB => "LB",
            PadKey::RB => "RB",
            PadKey::LT => "LT",
            PadKey::RT => "RT",
            PadKey::Back => "Back",
            PadKey::Start => "Start",
            PadKey::L3 => "L3",
            PadKey::R3 => "R3",
            PadKey::Guide => "Guide",
            PadKey::Left => "←",
            PadKey::Right => "→",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == value)
    }

    fn bit(self) -> u16 {
        1 << Self::ALL.iter().position(|k| *k == self).unwrap_or_default()
    }
}

/// The buttons of a custom combination ([`PadOpen::Custom`]), in
/// [`PadKey::ALL`]'s order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct PadCombo(u16);

impl PadCombo {
    /// How many buttons a combination has: one alone would open the overlay
    /// in the middle of a game.
    pub const KEYS: std::ops::RangeInclusive<usize> = 2..=3;
    pub const EMPTY: PadCombo = PadCombo(0);

    pub fn with(mut self, key: PadKey) -> Self {
        self.0 |= key.bit();
        self
    }

    pub fn without(mut self, key: PadKey) -> Self {
        self.0 &= !key.bit();
        self
    }

    pub fn contains(self, key: PadKey) -> bool {
        self.0 & key.bit() != 0
    }

    pub fn keys(self) -> impl Iterator<Item = PadKey> {
        PadKey::ALL.into_iter().filter(move |k| self.contains(*k))
    }

    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// It can open the overlay ([`Self::KEYS`] buttons).
    pub fn is_valid(self) -> bool {
        Self::KEYS.contains(&self.len())
    }

    /// "LB + Back".
    pub fn text(self) -> String {
        self.keys().map(PadKey::as_str).collect::<Vec<_>>().join(" + ")
    }
}

/// A tab of the panel the user can leave out and put in another place (Home always comes first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelTab {
    Screenshots,
    Achievements,
    Audio,
    Notes,
    Controller,
    /// MAKO's settings, changed while the game runs.
    FrameGen,
}

impl PanelTab {
    /// In the order they have unless changed.
    pub const ALL: [PanelTab; 6] =
        [PanelTab::Screenshots, PanelTab::Achievements, PanelTab::Audio, PanelTab::Notes, PanelTab::Controller, PanelTab::FrameGen];

    pub fn as_str(self) -> &'static str {
        match self {
            PanelTab::Screenshots => "screenshots",
            PanelTab::Notes => "notes",
            PanelTab::Audio => "audio",
            PanelTab::Controller => "controller",
            PanelTab::Achievements => "achievements",
            PanelTab::FrameGen => "frameGen",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == value)
    }

    /// Whether it shows unless changed.
    fn default_on(self) -> bool {
        !matches!(self, PanelTab::Controller | PanelTab::FrameGen)
    }
}

/// Every tab of the panel in its order, each with whether it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelTabs(Vec<(PanelTab, bool)>);

impl Default for PanelTabs {
    fn default() -> Self {
        Self(PanelTab::ALL.map(|t| (t, t.default_on())).into())
    }
}

impl PanelTabs {
    pub fn iter(&self) -> impl Iterator<Item = (PanelTab, bool)> + '_ {
        self.0.iter().copied()
    }

    /// The ones that show, in order.
    pub fn shown(&self) -> impl Iterator<Item = PanelTab> + '_ {
        self.iter().filter(|(_, on)| *on).map(|(t, _)| t)
    }

    pub fn shows(&self, tab: PanelTab) -> bool {
        self.shown().any(|t| t == tab)
    }

    pub fn show(&mut self, tab: PanelTab, on: bool) {
        self.0.iter_mut().filter(|(t, _)| *t == tab).for_each(|t| t.1 = on);
    }

    /// Puts `tab` in the place `other` has; the ones between move over.
    pub fn move_to(&mut self, tab: PanelTab, other: PanelTab) {
        let at = |t: PanelTab| self.0.iter().position(|(x, _)| *x == t);
        if let (Some(from), Some(to)) = (at(tab), at(other)) {
            let moved = self.0.remove(from);
            self.0.insert(to, moved);
        }
    }

    /// `[{"id": "audio", "on": true}, ...]`. Tabs it does not name (from a newer version) come last,
    /// as they are unless changed.
    fn read(value: Option<&Value>) -> Self {
        let mut tabs: Vec<(PanelTab, bool)> = Vec::new();
        for t in value.and_then(Value::as_array).into_iter().flatten() {
            let Some(tab) = t.get("id").and_then(Value::as_str).and_then(PanelTab::parse) else { continue };
            if !tabs.iter().any(|(x, _)| *x == tab) {
                tabs.push((tab, t.get("on").and_then(Value::as_bool).unwrap_or(tab.default_on())));
            }
        }
        for tab in PanelTab::ALL {
            if !tabs.iter().any(|(x, _)| *x == tab) {
                tabs.push((tab, tab.default_on()));
            }
        }
        Self(tabs)
    }

    fn to_value(&self) -> Value {
        self.iter().map(|(t, on)| json!({"id": t.as_str(), "on": on})).collect()
    }
}

/// The keyboard shortcut that opens the overlay unless changed.
pub const DEFAULT_KEYBOARD_ACCELERATOR: &str = if cfg!(windows) { "CommandOrControl+Shift+G" } else { "Super+G" };

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayPrefs {
    pub enabled: bool,
    /// As saved: use [`OverlayPrefs::pad`].
    pub pad_open: PadOpen,
    /// The buttons of [`PadOpen::Custom`] (kept when another is chosen).
    pub pad_combo: PadCombo,
    pub screenshot_shortcut: bool,
    pub screenshot_button: ChordButton,
    pub volume_shortcut: bool,
    pub moment_shortcut: bool,
    pub replay_shortcut: bool,
    pub volume_step: u8,
    pub side: Side,
    pub keyboard_shortcut: bool,
    pub keyboard_accelerator: String,
    pub without_game: bool,
    pub tabs: PanelTabs,
    pub mixer: MixerPrefs,
}

impl Default for OverlayPrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            pad_open: PadOpen::default_here(),
            pad_combo: PadCombo::default(),
            screenshot_shortcut: true,
            screenshot_button: ChordButton::RB,
            volume_shortcut: true,
            moment_shortcut: true,
            replay_shortcut: true,
            volume_step: 5,
            side: Side::Left,
            keyboard_shortcut: true,
            keyboard_accelerator: DEFAULT_KEYBOARD_ACCELERATOR.into(),
            without_game: false,
            tabs: PanelTabs::default(),
            mixer: MixerPrefs::default(),
        }
    }
}

impl OverlayPrefs {
    /// What opens the overlay here: the choice if this system reads it, and
    /// a custom one only with a combination recorded.
    pub fn pad(&self) -> PadOpen {
        match self.pad_open.resolved() {
            PadOpen::Custom if !self.pad_combo.is_valid() => PadOpen::default_here(),
            pad => pad,
        }
    }

    /// Loads the options; a missing or invalid file (or key) gives the defaults.
    pub fn load(paths: &AppPaths) -> Self {
        let value = json_store::read_value(&paths.overlay_prefs()).unwrap_or(Value::Null);
        let d = Self::default();
        let flag = |key: &str, default: bool| value.get(key).and_then(Value::as_bool).unwrap_or(default);
        let step = value
            .get("volumeStep")
            .and_then(Value::as_u64)
            .and_then(|n| VOLUME_STEPS.iter().copied().find(|s| u64::from(*s) == n))
            .unwrap_or(d.volume_step);
        Self {
            enabled: flag("enabled", d.enabled),
            pad_open: value.get("padOpen").and_then(Value::as_str).and_then(PadOpen::parse).unwrap_or(
                // Saved before there was a choice (2.2.0 and older): Windows
                // opened the overlay with Back + Start, and keeps doing so.
                if value.is_object() { PadOpen::BackStart } else { d.pad_open },
            ),
            pad_combo: value
                .get("padCombo")
                .and_then(Value::as_array)
                .map(|keys| keys.iter().filter_map(Value::as_str).filter_map(PadKey::parse).fold(PadCombo::default(), PadCombo::with))
                .unwrap_or_default(),
            screenshot_shortcut: flag("screenshotShortcut", d.screenshot_shortcut),
            screenshot_button: value
                .get("screenshotButton")
                .and_then(Value::as_str)
                .and_then(ChordButton::parse)
                .unwrap_or(d.screenshot_button),
            volume_shortcut: flag("volumeShortcut", d.volume_shortcut),
            moment_shortcut: flag("momentShortcut", d.moment_shortcut),
            replay_shortcut: flag("replayShortcut", d.replay_shortcut),
            volume_step: step,
            side: value.get("side").and_then(Value::as_str).and_then(Side::parse).unwrap_or(d.side),
            keyboard_shortcut: flag("keyboardShortcut", d.keyboard_shortcut),
            keyboard_accelerator: value
                .get("keyboardAccelerator")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .map_or(d.keyboard_accelerator, str::to_string),
            without_game: flag("withoutGame", d.without_game),
            tabs: PanelTabs::read(value.get("tabs")),
            mixer: MixerPrefs::read(&value["mixer"]),
        }
    }

    /// Writes the options atomically, keeping keys this struct does not model.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        json_store::update_value(&paths.overlay_prefs(), |doc| {
            if !doc.is_object() {
                *doc = json!({});
            }
            doc["enabled"] = json!(self.enabled);
            doc["padOpen"] = json!(self.pad_open.as_str());
            doc["padCombo"] = json!(self.pad_combo.keys().map(PadKey::as_str).collect::<Vec<_>>());
            doc["screenshotShortcut"] = json!(self.screenshot_shortcut);
            doc["screenshotButton"] = json!(self.screenshot_button.as_str());
            doc["volumeShortcut"] = json!(self.volume_shortcut);
            doc["momentShortcut"] = json!(self.moment_shortcut);
            doc["replayShortcut"] = json!(self.replay_shortcut);
            doc["volumeStep"] = json!(self.volume_step);
            doc["side"] = json!(self.side.as_str());
            doc["keyboardShortcut"] = json!(self.keyboard_shortcut);
            doc["keyboardAccelerator"] = json!(self.keyboard_accelerator);
            doc["withoutGame"] = json!(self.without_game);
            doc["tabs"] = self.tabs.to_value();
            doc["mixer"] = json!(self.mixer);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_shortcuts_are_not_replaced_by_the_platform_default() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&crate::DataPaths::at(dir.path().join("heroic")));
        for accelerator in ["Super+G", "Ctrl+Shift+O", "CommandOrControl+Alt+G"] {
            let prefs = OverlayPrefs { keyboard_accelerator: accelerator.into(), ..OverlayPrefs::default() };
            prefs.save(&paths).unwrap();
            assert_eq!(OverlayPrefs::load(&paths).keyboard_accelerator, accelerator);
        }
    }

    #[test]
    fn the_tabs_keep_their_order_and_a_new_one_comes_last() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&crate::DataPaths::at(dir.path().join("heroic")));
        use PanelTab::*;
        let mut prefs = OverlayPrefs::load(&paths);
        assert_eq!(prefs.tabs.shown().collect::<Vec<_>>(), [Screenshots, Achievements, Audio, Notes]);
        prefs.tabs.show(PanelTab::Notes, false);
        prefs.tabs.show(PanelTab::FrameGen, true);
        prefs.tabs.move_to(PanelTab::FrameGen, PanelTab::Screenshots);
        prefs.tabs.move_to(PanelTab::Screenshots, PanelTab::Audio);
        prefs.save(&paths).unwrap();
        let tabs = OverlayPrefs::load(&paths).tabs;
        assert_eq!(tabs, prefs.tabs);
        assert_eq!(tabs.shown().collect::<Vec<_>>(), [FrameGen, Achievements, Audio, Screenshots]);

        let odd = r#"{"tabs": [{"id": "audio", "on": false}, {"id": "later"}, {"id": "audio", "on": true}, 3, {"id": "notes"}]}"#;
        std::fs::write(paths.overlay_prefs(), odd).unwrap();
        let tabs = OverlayPrefs::load(&paths).tabs;
        assert_eq!(tabs.iter().map(|(t, _)| t).collect::<Vec<_>>(), [Audio, Notes, Screenshots, Achievements, Controller, FrameGen]);
        assert_eq!(tabs.shown().collect::<Vec<_>>(), [Notes, Screenshots, Achievements]);
    }

    #[test]
    fn the_controller_button_is_saved_and_a_foreign_one_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&crate::DataPaths::at(dir.path().join("heroic")));
        assert_eq!(OverlayPrefs::load(&paths).pad_open, PadOpen::default_here(), "nothing saved");
        for pad in PadOpen::ALL {
            OverlayPrefs { pad_open: pad, ..OverlayPrefs::default() }.save(&paths).unwrap();
            let loaded = OverlayPrefs::load(&paths).pad_open;
            assert_eq!(loaded, pad, "kept as saved, even when this system does not read it");
            assert!(PadOpen::offered().contains(&loaded.resolved()));
        }
        assert_eq!(PadOpen::Guide.resolved(), PadOpen::Guide, "every system reads Guide");

        // A file from before the choice keeps Back + Start (Guide where only Guide is read).
        std::fs::write(paths.overlay_prefs(), r#"{"enabled": true}"#).unwrap();
        let old = OverlayPrefs::load(&paths);
        assert_eq!((old.pad_open, old.pad()), (PadOpen::BackStart, if cfg!(windows) { PadOpen::BackStart } else { PadOpen::Guide }));

        let combo = PadCombo::default().with(PadKey::LB).with(PadKey::Back);
        OverlayPrefs { pad_open: PadOpen::Custom, pad_combo: combo, ..OverlayPrefs::default() }.save(&paths).unwrap();
        let loaded = OverlayPrefs::load(&paths);
        assert_eq!(loaded.pad_combo, combo);
        assert_eq!(combo.text(), "LB + Back");
        if cfg!(windows) {
            assert_eq!(loaded.pad(), PadOpen::Custom);
        }
        let lone = OverlayPrefs { pad_open: PadOpen::Custom, pad_combo: PadCombo::default().with(PadKey::LB), ..loaded };
        assert_eq!(lone.pad(), PadOpen::default_here(), "one button is no combination");
        if cfg!(windows) {
            assert_eq!(PadOpen::default_here(), PadOpen::Sticks, "not Back + Start: emulators use it");
        } else {
            assert_eq!(PadOpen::Sticks.resolved(), PadOpen::Guide);
        }
    }
}
