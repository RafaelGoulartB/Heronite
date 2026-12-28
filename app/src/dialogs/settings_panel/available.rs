//! Which settings a game (or Game defaults) has, and which of them fold under
//! "More options".

use super::layout::{blocks, Setting};
use super::logic::{self, RunKind, Section};
use super::{SettingsPanel, View};

/// What the panel edits, as far as its settings go.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Defaults,
    /// A store client's own Wine (Stores → the client).
    StoreClient,
    /// A game its store client starts.
    ClientGame,
    Wine,
    Native,
    Steam,
    /// A Steam game Steam starts as it is.
    SteamDirect,
}

/// A caption and the settings under it that this game has.
pub(super) type Shown = (&'static str, Vec<Setting>);

impl SettingsPanel {
    fn kind(&self) -> Kind {
        let Some(f) = self.facts() else { return Kind::Defaults };
        match f.run_kind {
            _ if f.client.is_some() => Kind::ClientGame,
            RunKind::Steam => Kind::Steam,
            RunKind::SteamDirect => Kind::SteamDirect,
            RunKind::Native => Kind::Native,
            _ if f.game.is_none() => Kind::StoreClient,
            _ => Kind::Wine,
        }
    }

    /// Whether this game has `setting`, on this system and with what it runs
    /// with now.
    pub(super) fn has(&self, setting: Setting) -> bool {
        use Kind as K;
        use Setting as S;
        let kind = self.kind();
        if self.is_xbox_pc() && matches!(setting, S::Args | S::Logs | S::UmuId | S::DisableUmu | S::FrameGen | S::ReShade) {
            return false;
        }
        // Launch options written by hand hide their fields (only their text is left).
        let steam = kind == K::Steam && self.steam.as_ref().is_some_and(|s| s.editable);
        let of_steam = matches!(kind, K::Steam | K::SteamDirect);
        let sideload = self.facts().is_some_and(|f| f.is_sideload());
        // Read only by the settings that depend on it: it is parsed each time.
        let wine = || self.wine_version();
        let proton = || wine().kind == "proton";
        // Its Wine is set here (a client's game runs with the client's).
        let own_wine = matches!(kind, K::Defaults | K::Wine | K::StoreClient);
        let prefix = || own_wine && self.xodus_notice().is_none() && wine().kind != "crossover";
        // Linux's wrappers and overlays around the game.
        let tools = match kind {
            K::Defaults | K::Wine | K::ClientGame => true,
            K::Native => logic::wrappers(),
            K::Steam => steam,
            K::StoreClient | K::SteamDirect => false,
        };
        let extras = match kind {
            K::Steam => false,
            K::SteamDirect => heronite_launch::steam_extras::supported(),
            _ => logic::extras(),
        };
        match setting {
            S::LaunchOption => !self.launch_options.is_empty(),
            S::Args => steam || matches!(kind, K::Wine | K::Native | K::StoreClient),
            S::Offline => matches!(kind, K::Wine | K::Native) && self.facts().is_some_and(|f| f.runner == "legendary"),
            S::IgnoreUpdates => matches!(kind, K::Wine | K::Native) && !sideload,
            S::Language => matches!(kind, K::Defaults | K::Wine | K::Native) && !sideload,
            S::TargetExe => self.is_game() && !of_steam && !sideload,
            S::Env | S::Logs => steam || !of_steam,
            S::SteamLine => kind == K::Steam || self.steam_line_only(),
            S::Scripts => steam || extras,
            S::Companions | S::AntiMicroX => extras && self.is_game(),
            S::Wrappers => steam || (!of_steam && logic::wrappers()),
            S::Presets => steam || (!of_steam && extras),
            S::SteamRuntime => kind == K::Native && logic::wrappers(),
            S::Preview => !of_steam && self.has_preview(),
            S::Wine => own_wine,
            S::ProtonTool => kind == K::Steam,
            S::Prefix => prefix() || kind == K::Steam,
            S::SharedFolders => kind == K::Defaults && prefix(),
            S::Dxvk => prefix() && logic::offers_dxvk(&wine()),
            S::Vkd3d => prefix() && !proton(),
            S::WineD3d => steam,
            S::SystemLibs => self.is_game() && prefix() && logic::offers_system_libs(&wine()),
            S::AntiCheat => self.is_game() && prefix(),
            S::UmuId => own_wine && self.shows_game_fixes(),
            S::DisableUmu => own_wine && self.is_game() && proton(),
            S::Sync | S::Wow64 | S::Wayland | S::Nvapi => steam || prefix(),
            S::GpuDevice
            | S::GpuVendor
            | S::GpuVram
            | S::Vsync
            | S::Dlss
            | S::Fsr4
            | S::Xess
            | S::SmoothMotion
            | S::Reflex
            | S::AntiLag
            | S::ShaderCache
            | S::ThreadedGl => (steam || !of_steam) && !self.gpu_rows(setting, false).is_empty(),
            S::WineFsr => matches!(kind, K::Defaults | K::Wine | K::ClientGame),
            S::Gamescope | S::FpsLimit | S::FrameGen | S::MangoHud | S::GameMode => tools,
            S::FpsCounter => tools && kind != K::Native,
            S::ReShade => match kind {
                K::Steam => steam && self.reshade_applies(),
                K::StoreClient => false,
                // Linux games get a line about vkBasalt instead.
                K::Native => self.reshade_applies() || cfg!(not(windows)),
                _ => self.reshade_applies(),
            },
            S::Replay => !matches!(kind, K::SteamDirect | K::StoreClient) && self.has_replay(),
            // Steam keeps the computer awake itself while a game runs.
            S::KeepAwake => !of_steam && kind != K::StoreClient,
            S::Sdl => steam || (!of_steam && kind != K::Native && proton()),
            S::CloudSaves => self.facts().is_some_and(|f| logic::saves_tab(f.run_kind, &f.runner, f.cloud_saves)),
            S::Sandbox => self.sections.contains(&Section::Sandbox),
        }
    }

    /// The blocks of `section` with what this game has, in order.
    pub(super) fn blocks_of(&self, section: Section) -> Vec<Shown> {
        let list = blocks(section, !self.is_game()).into_iter();
        list.map(|(h, s)| (h, s.iter().copied().filter(|s| self.has(*s)).collect::<Vec<_>>())).filter(|(_, s)| !s.is_empty()).collect()
    }

    pub(super) fn settings_of(&self, section: Section) -> Vec<Setting> {
        self.blocks_of(section).into_iter().flat_map(|(_, s)| s).collect()
    }

    /// The blocks of `section` that show, then the ones under "More options"
    /// (none when it would hide a single setting, or leave nothing out).
    pub(super) fn folded_blocks(&self, section: Section) -> (Vec<Shown>, Vec<Shown>) {
        let all = self.blocks_of(section);
        let hidden = |s: &Setting| s.rare() && !self.raised.contains(s);
        let part = |keep: &dyn Fn(&Setting) -> bool| -> Vec<Shown> {
            let list = all.iter().map(|(h, s)| (*h, s.iter().copied().filter(|s| keep(s)).collect::<Vec<_>>()));
            list.filter(|(_, s)| !s.is_empty()).collect()
        };
        let more = part(&hidden);
        let main = part(&|s| !hidden(s));
        if main.is_empty() || more.iter().map(|(_, s)| s.len()).sum::<usize>() < 2 {
            return (all, Vec::new());
        }
        (main, more)
    }

    /// Less used settings that are changed leave "More options". They come out
    /// while it is closed, so nothing moves under the pointer. "Changed" keeps
    /// what it listed until it is left, for the same reason.
    pub(super) fn raise_changed(&mut self) {
        if self.view == View::Changed {
            let changed: Vec<Setting> = self.changed_blocks().into_iter().flat_map(|(_, (_, list))| list).collect();
            self.raised.extend(changed);
        } else if !self.more_open {
            let changed: Vec<Setting> =
                self.settings_of(self.section).into_iter().filter(|s| s.rare() && self.setting_changed(*s)).collect();
            self.raised.extend(changed);
        }
    }

    /// The settings `query` finds, by category and block; the ones whose name
    /// says it first.
    pub(super) fn found(&self, query: &str) -> Vec<(Section, Shown)> {
        let folded = heronite_data::fuzzy::fold(query);
        let words: Vec<&str> = folded.split_whitespace().collect();
        if words.is_empty() {
            return Vec::new();
        }
        let named = |s: &Setting| words.iter().all(|w| heronite_data::fuzzy::fold(s.name()).contains(w));
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for section in self.sections.iter().copied() {
            for (heading, list) in self.blocks_of(section) {
                let hits: Vec<Setting> = list
                    .into_iter()
                    .filter(|s| {
                        let text = s.haystack(heading, section);
                        words.iter().all(|w| text.contains(w))
                    })
                    .collect();
                if hits.is_empty() {
                    continue;
                }
                let to = if hits.iter().any(&named) { &mut first } else { &mut rest };
                to.push((section, (heading, hits)));
            }
        }
        first.extend(rest);
        first
    }

    /// The search shown finds none of the panel's settings.
    pub fn search_empty(&self) -> bool {
        matches!(&self.view, View::Search(query) if self.found(query).is_empty())
    }

    /// Whether what is on screen has the game's cloud saves.
    pub(super) fn shows_cloud_saves(&self) -> bool {
        let listed = |found: Vec<(Section, Shown)>| found.iter().any(|(_, (_, list))| list.contains(&Setting::CloudSaves));
        match &self.view {
            View::Section => self.section == Section::Saves,
            View::Changed => listed(self.changed_blocks()),
            View::Search(query) => listed(self.found(query)),
        }
    }

    /// What is changed (or was, when "Changed" opened), by category and block.
    pub(super) fn changed_blocks(&self) -> Vec<(Section, Shown)> {
        let mut out = Vec::new();
        for section in self.sections.iter().copied() {
            for (heading, list) in self.blocks_of(section) {
                let list: Vec<Setting> = list.into_iter().filter(|s| self.raised.contains(s) || self.setting_changed(*s)).collect();
                if !list.is_empty() {
                    out.push((section, (heading, list)));
                }
            }
        }
        out
    }

    /// Whether the host offers `section` and this game has something in it.
    pub fn offers(&self, section: Section) -> bool {
        self.sections.contains(&section) && !self.blocks_of(section).is_empty()
    }

    /// Whether console mode has rows for `section`: ReShade is set up on the
    /// desktop only.
    pub fn console_offers(&self, section: Section) -> bool {
        self.sections.contains(&section) && self.settings_of(section).iter().any(|s| *s != Setting::ReShade)
    }

    /// How many settings are changed, in every category.
    pub fn changed_total(&self) -> usize {
        self.sections.iter().map(|s| self.changed_count(*s)).sum()
    }

    /// Opens "More options" of the category shown when the setting labelled
    /// `label` (in English) is in there, and the setting that has it under it.
    pub fn uncover(&mut self, label: &str) {
        let shown = heronite_i18n::tr(label);
        let (_, more) = self.folded_blocks(self.section);
        if more.iter().any(|(h, list)| *h == label || list.iter().any(|s| s.name() == shown || s.has_label(label))) {
            self.more_open = true;
        }
        for s in self.settings_of(self.section).into_iter().filter(|s| s.has_label(label)) {
            self.unfold(s);
        }
    }
}
