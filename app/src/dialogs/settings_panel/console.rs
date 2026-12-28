use heronite_platform::{supported, Feature};
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_launch::wine_tools::WineTool;
use serde_json::{json, Value};

use super::advanced::{PairTable, ENV};
use super::gamescope::{has_sharpness, sharpness_index, sharpness_options, sharpness_value, UPSCALE_METHODS, WINDOW_TYPES};
use super::layout::Setting;
use super::logic::{self, pairs};
use super::saves::{GOG_MODES, MODES};
use super::{GlobalView, Section, SettingsPanel, View};
use crate::console::browser::{Browser, BrowserEvent, PickKind};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row, Value as RowValue};
use crate::console::osk::{Osk, OskEvent};
use crate::console::sheet::{Sheet, SheetEvent};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::system::settings::{can_close_on_launch, KEY_CLOSE_ON_LAUNCH, KEY_MINIMIZE_ON_LAUNCH, KEY_RESTORE_AFTER_GAME};
use heronite_i18n::tr;
use heronite_launch::outside::KEY_OUTSIDE_PROGRAMS;
use heronite_launch::steam::{KEY_CLOSE_AFTER_GAME, KEY_START_SILENT};
use heronite_launch::{KEY_FOCUS_ONLY, KEY_OUTSIDE_GAMES};

mod antimicrox;
mod fps;
mod frame_gen;
mod gpu;
mod lsfg;
mod sandbox;
mod settings;
mod steam;
mod tweaks;
mod winetricks;

type Pick = Rc<dyn Fn(&mut SettingsPanel, usize, &mut Context<SettingsPanel>)>;
type Run = Rc<dyn Fn(&mut SettingsPanel, &mut Window, &mut Context<SettingsPanel>)>;

#[derive(Clone)]
pub(super) enum Act {
    None,
    Toggle(&'static str, bool),
    GsToggle(&'static str),
    Choice(Pick),
    Text(&'static str, SharedString),
    Path(&'static str, bool, SharedString),
    Do(Run),
    Sandbox(Option<heronite_launch::sandbox::Exception>),
    SandboxSystemHome,
    /// A row of the host's: it does what the row says.
    Host,
}

/// Rows of the host's drawn before the panel's own (Play and the actions,
/// before what the Start category sets).
#[derive(Default)]
pub struct HostRows {
    rows: Vec<Row>,
    /// They take the whole list (one of the host's editors).
    alone: bool,
    outcome: Option<Outcome>,
}

pub(super) struct Item {
    row: Row,
    act: Act,
}

pub(super) fn item(row: Row, act: Act) -> Item {
    Item { row, act }
}

impl Item {
    fn desc_item(mut self, d: &str) -> Self {
        self.row = self.row.desc(d.to_string());
        self
    }

    /// Makes the row a sub-setting of the row `parent` (`t:<key>`, `c:<id>`...).
    pub(super) fn under(mut self, parent: &str) -> Self {
        self.row = self.row.child_of(parent.to_string());
        self
    }
}

/// The items of `list` after the first made sub-settings of the first.
pub(super) fn grouped(mut list: Vec<Item>) -> Vec<Item> {
    let Some(parent) = list.first().map(|i| i.row.id.to_string()) else { return list };
    for i in list.iter_mut().skip(1) {
        i.row = i.row.clone().child_of(parent.clone());
    }
    list
}

/// Adds the rows of a block to `list`, with a space before the ones that have
/// no caption.
fn apart(list: &mut Vec<Item>, block: Vec<Item>) {
    if !list.is_empty() && block.first().is_some_and(|i| i.row.value != RowValue::Header) {
        list.push(SettingsPanel::c_header(""));
    }
    list.extend(block);
}

/// Whether a caption `title` over `rows` would only repeat their one row.
fn only_row(rows: &[Item], title: &str) -> bool {
    rows.first().is_some_and(|i| i.row.label.as_ref() == title) && rows.iter().skip(1).all(|i| i.row.parent.is_some())
}

/// What a closed "Tools" group of a prefix says.
pub(super) fn prefix_tools_summary() -> String {
    format!("Winecfg, Winetricks, {}", tr!("Run .exe in prefix"))
}

impl SettingsPanel {
    /// MangoHud: off, on, or on and hidden at start (the desktop row's eye
    /// button).
    pub(super) fn c_mangohud(&self, disabled: bool) -> Item {
        use heronite_launch::fps_limit::KEY_MANGOHUD_HIDDEN;
        let index = match (self.flag("showMangohud", false), self.flag(KEY_MANGOHUD_HIDDEN, false)) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        };
        let options = vec![tr!("Off").into(), tr!("On").into(), tr!("On, starts hidden").into()];
        let desc = self.mangohud_help(index == 2);
        item(
            Row::choice("c:mangohud", "MangoHud", options, index).desc(desc).enabled(!disabled),
            Act::Choice(Rc::new(|this, i, cx| {
                this.set("showMangohud", Value::Bool(i > 0), cx);
                // Off keeps the choice for the next time it is on.
                if i > 0 {
                    this.set(KEY_MANGOHUD_HIDDEN, Value::Bool(i == 2), cx);
                }
            })),
        )
    }

    fn c_toggle(&self, key: &'static str, default: bool, label: &str, desc: Option<&str>, disabled: bool) -> Item {
        let mut r = Row::toggle(SharedString::from(format!("t:{key}")), label.to_string(), self.flag(key, default)).enabled(!disabled);
        if let Some(d) = desc {
            r = r.desc(d.to_string());
        }
        item(r, Act::Toggle(key, default))
    }

    fn c_text(&self, id: &'static str, label: &str, cx: &App) -> Item {
        item(
            Row::text(SharedString::from(format!("x:{id}")), label.to_string(), self.input_text(id, cx)).icon(Icon::Edit),
            Act::Text(id, SharedString::from(label.to_string())),
        )
    }

    fn c_path(&self, id: &'static str, label: &str, dir: bool, cx: &App) -> Item {
        item(
            Row::text(SharedString::from(format!("p:{id}")), label.to_string(), self.input_text(id, cx)).icon(if dir {
                Icon::FolderOpen
            } else {
                Icon::Description
            }),
            Act::Path(id, dir, SharedString::from(label.to_string())),
        )
    }

    pub(super) fn c_header(text: &str) -> Item {
        item(Row::header(text.to_string()), Act::None)
    }

    pub(super) fn c_info(id: &str, label: &str, value: impl Into<SharedString>) -> Item {
        item(Row::info(SharedString::from(format!("i:{id}")), label.to_string(), value), Act::None)
    }

    pub(super) fn c_do(
        id: &str,
        label: &str,
        ic: Icon,
        enabled: bool,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Item {
        item(Row::action(SharedString::from(format!("d:{id}")), label.to_string()).icon(ic).enabled(enabled), Act::Do(Rc::new(run)))
    }

    fn console_items(&self, cx: &App) -> Vec<Item> {
        if self.shows_winetricks() {
            return self.c_winetricks(cx);
        }
        let mut v = match (&self.view, self.section) {
            (View::Section, Section::General) => self.c_global(self.global_view, cx),
            (View::Section, _) => {
                let host = self.host_rows.rows.iter().map(|r| item(r.clone(), Act::Host));
                if self.host_rows.alone {
                    return host.collect();
                }
                let notes = self.c_notes();
                let mut v: Vec<Item> = notes.into_iter().chain(host).chain(self.c_category(cx)).collect();
                // With nothing to say but how it is, Steam is out of the way.
                if self.steam_shown() && !self.steam_needs_attention() {
                    apart(&mut v, self.c_steam_status());
                }
                v
            }
            _ => self.c_notes().into_iter().chain(self.c_changed(cx)).collect(),
        };
        if let Some(n) = &self.notice {
            v.push(Self::c_info("notice", if n.error { tr!("Problem") } else { tr!("Done") }, n.text.clone()));
        }
        for i in &mut v {
            i.row.changed = self.console_changed(&i.row.id).is_some();
        }
        if self.view == View::Section && !self.console_tab_changes().is_empty() {
            apart(&mut v, vec![self.c_reset()]);
        }
        v
    }

    /// "Reset this category", the last row: A asks, A again resets.
    fn c_reset(&self) -> Item {
        let reset = Self::c_do("reset-tab", tr!("Reset this category"), Icon::Replay, true, |this, _, cx| {
            if this.confirm_reset {
                let groups = this.console_tab_changes();
                this.reset(&groups, cx);
            } else {
                this.confirm_reset = true;
            }
        });
        let Item { row, act } = reset;
        let row = if self.confirm_reset {
            row.danger().desc(tr!("A again puts this category's settings back to the defaults."))
        } else if self.is_game() {
            row.desc(tr!("The marked settings go back to the game defaults"))
        } else {
            row.desc(tr!("The marked settings go back to how Heronite ships them"))
        };
        item(row, act)
    }

    /// Who starts the game, where its settings go.
    fn c_notes(&self) -> Vec<Item> {
        let mut v = Vec::new();
        if let (Some(client), Some(note)) = (self.client(), self.client_note()) {
            let label = tr!("Started by {client}", client = client.name());
            v.push(item(Row::info("i:client-game", label, "").desc(note), Act::None));
        }
        if self.steam_shown() && self.steam_needs_attention() {
            v.extend(self.c_steam_status());
        }
        v
    }

    fn steam_shown(&self) -> bool {
        self.is_steam() || (self.steam_line_only() && self.section == Section::Start)
    }

    /// The rows of the category shown: its blocks, then "More options" with
    /// the less used ones.
    fn c_category(&self, cx: &App) -> Vec<Item> {
        let mut v = Vec::new();
        let (main, more) = self.folded_blocks(self.section);
        main.into_iter().for_each(|b| apart(&mut v, self.c_block(b, cx)));
        if more.is_empty() {
            return v;
        }
        let names = more.iter().flat_map(|(_, s)| s.iter().map(|s| s.name())).collect::<Vec<_>>().join(", ");
        let open = self.more_open;
        let toggle = Self::c_do("more-options", tr!("More options"), Icon::Tune, true, |this, _, cx| {
            this.more_open = !this.more_open;
            // What is changed comes out above this row: the focus stays on it.
            this.raise_changed();
            let rows: Vec<Row> = this.console_items(cx).into_iter().map(|i| i.row).collect();
            this.console_list.focus_id(&rows, "d:more-options");
        });
        apart(&mut v, vec![item(toggle.row.desc(names).verb(if open { tr!("Hide") } else { tr!("Show") }), toggle.act)]);
        if open {
            more.into_iter().for_each(|b| apart(&mut v, self.c_block(b, cx)));
        }
        v
    }

    /// "Changed": what differs from the defaults, by category.
    fn c_changed(&self, cx: &App) -> Vec<Item> {
        let mut v = Vec::new();
        let mut last = None;
        for (section, (_, settings)) in self.changed_blocks() {
            let rows: Vec<Item> = settings.into_iter().flat_map(|s| self.c_setting(s, cx)).collect();
            if !rows.is_empty() && last != Some(section) {
                v.push(Self::c_header(section.label()));
                last = Some(section);
            }
            v.extend(rows);
        }
        if v.is_empty() {
            let text = tr!("This game uses the values of Settings → Game defaults.");
            v.push(item(Row::info("i:nothing-changed", tr!("Nothing changed"), "").desc(text), Act::None));
        }
        v
    }

    /// Draws `rows` before those of the category shown; `alone`: in their place.
    pub fn set_host_rows(&mut self, rows: Vec<Row>, alone: bool) {
        self.host_rows.rows = rows;
        self.host_rows.alone = alone;
    }

    /// What the last press did on one of the host's rows.
    pub fn take_host_outcome(&mut self) -> Option<Outcome> {
        self.host_rows.outcome.take()
    }

    fn c_block(&self, (title, settings): super::available::Shown, cx: &App) -> Vec<Item> {
        use Setting::*;
        let title = heronite_i18n::tr(title);
        // A list is a group row that says the same as the caption would, and
        // the page's title says it for a block named like its category.
        let list = matches!(settings[..], [Env | Wrappers | Companions | AntiMicroX | SharedFolders]);
        let rows: Vec<Item> = settings.into_iter().flat_map(|s| self.c_setting(s, cx)).collect();
        let bare = list || title == self.section.label() || only_row(&rows, title);
        let header = (!bare && !rows.is_empty()).then(|| Self::c_header(title));
        header.into_iter().chain(rows).collect()
    }

    /// The folders Proton sees, in Game defaults: a group, A on one removes it.
    fn c_shared_folders(&self) -> Vec<Item> {
        let list = heronite_launch::shared_folders::parse(self.settings.get(heronite_launch::shared_folders::KEY));
        let summary = if list.is_empty() { tr!("None").to_string() } else { list.join(", ") };
        let mut v =
            vec![item(Row::group("grp:shared-folders", tr!("Folders visible to Proton")).summary(summary).always_folds(), Act::None)];
        for (i, folder) in list.into_iter().enumerate() {
            v.push(item(
                Row::info(SharedString::from(format!("shared-folder:{i}")), folder, tr!("A removes")),
                Act::Do(Rc::new(move |this, _, cx| this.remove_shared_folder(i, cx))),
            ));
        }
        v.push(Self::c_do("shared-folder-add", tr!("Add folder"), Icon::Add, true, |this, window, cx| {
            let kind = PickKind::Folder;
            this.console_pick(tr!("Choose a folder for Proton to see"), kind, window, cx, |this, path, cx| this.add_shared_folder(path, cx))
        }));
        grouped(v)
    }

    fn c_global(&self, view: GlobalView, cx: &App) -> Vec<Item> {
        match view {
            GlobalView::General | GlobalView::Folders | GlobalView::GameBehaviour | GlobalView::Wine => self.c_general(cx),
            GlobalView::Downloads => self.c_downloads(cx),
            GlobalView::Advanced => vec![self.c_toggle(
                "disableLogs",
                false,
                tr!("Disable logs"),
                Some(tr!("Most log writes stop (critical information is always logged)")),
                false,
            )],
        }
    }

    /// The rows of category `section` (the global panel: of its `view`) as
    /// console mode draws them, the less used ones too, without showing them
    /// (Settings' Search).
    pub fn console_rows_of(&self, section: Section, view: GlobalView, cx: &App) -> Vec<Row> {
        let items = match section {
            Section::General => self.c_global(view, cx),
            _ => self.blocks_of(section).into_iter().flat_map(|b| self.c_block(b, cx)).collect(),
        };
        items.into_iter().map(|i| i.row).collect()
    }

    /// Focuses the row `id` of the category shown (a Search result), opening
    /// "More options" when it is in there.
    pub fn console_focus_row(&mut self, id: &str, cx: &App) {
        let rows = |this: &Self| -> Vec<Row> { this.console_items(cx).into_iter().map(|i| i.row).collect() };
        let shown = rows(self);
        if !self.console_list.focus_id(&shown, id) {
            self.more_open = true;
            let all = rows(self);
            self.console_list.focus_id(&all, id);
        }
    }

    /// Draws the rows as cards (Settings) or on the focus pill.
    pub fn set_console_style(&mut self, style: crate::console::list::RowStyle) {
        self.console_list.set_style(style);
    }

    /// The Wine version and what ProtonDB suggests.
    fn c_wine(&self, cx: &App) -> Vec<Item> {
        if let Some(message) = self.xodus_notice() {
            return vec![Self::c_info("wine", tr!("Wine / Proton version"), message)];
        }
        let wine = self.wine_version();
        let mut v = Vec::new();
        let list = self.wine_list.clone().unwrap_or_default();
        let options = logic::wine_options(&list, &wine);
        let names: Vec<SharedString> = options
            .iter()
            .map(|w| {
                let name = logic::display_wine_name(&w.name);
                SharedString::from(match self.global_wine.as_deref() == Some(w.name.as_str()) {
                    true => format!("{name} \u{b7} {}", tr!("default")),
                    false => name,
                })
            })
            .collect();
        let selected = options.iter().position(|w| w.name == wine.name).unwrap_or(0);
        let desc = if self.wine_list.is_some() && list.is_empty() {
            tr!("No Wine version was found, download one from the Wine Manager").to_string()
        } else if !std::path::Path::new(&wine.bin).exists() && !list.is_empty() {
            tr!("Wine path is invalid, please select another one").to_string()
        } else {
            String::new()
        };
        let pick: Pick = Rc::new(|this, i, cx| {
            let list = this.wine_list.clone().unwrap_or_default();
            let options = logic::wine_options(&list, &this.wine_version());
            if let Some(w) = options.get(i) {
                this.set("wineVersion", logic::wine_to_value(w), cx);
            }
        });
        if names.is_empty() {
            v.push(Self::c_info(
                "wine",
                tr!("Wine / Proton version"),
                if self.wine_list.is_none() { tr!("Loading\u{2026}").to_string() } else { tr!("None found").into() },
            ));
        } else {
            let row = Row::choice("c:wine", tr!("Wine / Proton version"), names, selected).icon(Icon::WineBar);
            let row = if desc.is_empty() { row } else { row.desc(desc) };
            v.push(item(row, Act::Choice(pick)));
        }
        v.extend(self.c_protondb(self.wine_recommendation(&options, &wine), Self::pick_wine));
        if wine.kind == "crossover" {
            v.push(self.c_text("crossoverBottle", tr!("CrossOver bottle"), cx));
            return v;
        }
        v
    }

    /// The prefix: which one, its folder, then its tools.
    fn c_prefix(&self, cx: &App) -> Vec<Item> {
        let mut v = Vec::new();
        if !self.is_game() {
            return vec![self.c_path("winePrefix", tr!("Prefix"), true, cx)];
        }
        let current = std::path::PathBuf::from(self.text("winePrefix").trim().trim_end_matches('/'));
        let label = self.prefix_choices().iter().find(|p| p.path == current).map(|p| p.name.clone());
        let mut it =
            Self::c_do("prefix-pick", tr!("Choose a prefix\u{2026}"), Icon::Folder, self.prefix_list.is_some(), |this, window, cx| {
                this.console_prefix_sheet(window, cx)
            });
        it.row = it.row.desc(label.unwrap_or_else(|| tr!("Another folder (below)").to_string()));
        v.push(it);
        v.push(self.c_path("winePrefix", tr!("Prefix folder"), true, cx));
        let idle = self.tool_busy.is_none();
        let mut tools = vec![
            item(Row::group("grp:prefix-tools", tr!("Tools")).summary(prefix_tools_summary()), Act::None),
            Self::c_do("winecfg", "Winecfg", Icon::Tune, idle, |this, _, cx| this.run_tool("winecfg", WineTool::Winecfg, cx)),
            Self::c_do("winetricks", "Winetricks", Icon::Build, idle, |this, window, cx| this.open_winetricks(window, cx)),
        ];
        tools.push(self.c_run_exe("runexe", idle));
        tools.push(Self::c_do("openpfx", tr!("Open prefix folder"), Icon::FolderOpen, true, |this, _, cx| this.open_wine_prefix(cx)));
        v.extend(grouped(tools));
        v
    }

    pub(super) fn c_run_exe(&self, id: &str, enabled: bool) -> Item {
        Self::c_do(id, tr!("Run a program in the prefix\u{2026}"), Icon::PlayArrow, enabled, |this, window, cx| {
            this.console_run_exe(window, cx)
        })
    }

    fn c_sync(&self, steam: bool) -> Item {
        let (names, index) = self.sync_options();
        let opts = names.into_iter().map(Into::into).collect();
        let enabled = !(steam && !self.steam_fields_editable());
        item(
            Row::choice("c:sync", tr!("Sync"), opts, index)
                .desc(tr!("Auto lets the runner choose. NTSync needs kernel and runner support."))
                .enabled(enabled),
            Act::Choice(Rc::new(|this, i, cx| {
                this.set_sync(i, cx);
            })),
        )
    }

    fn c_fsr(&self) -> Vec<Item> {
        let mut v = vec![self.c_toggle(
            "enableFSR",
            false,
            tr!("Wine FSR"),
            Some(tr!("Upscales fullscreen games running below the screen's resolution (needs a Wine build with the FSR hack)")),
            false,
        )];
        if self.flag("enableFSR", false) {
            let sharp = self.number("maxSharpness").unwrap_or(5).clamp(1, 5);
            let opts = (1..=5).map(|n| SharedString::from(n.to_string())).collect();
            v.push(
                item(
                    Row::choice("c:sharp", tr!("FSR sharpness"), opts, (sharp - 1) as usize),
                    Act::Choice(Rc::new(|this, i, cx| this.set("maxSharpness", json!(i as i64 + 1), cx))),
                )
                .under("t:enableFSR"),
            );
        }
        v
    }

    fn c_pairs(&self, t: PairTable) -> Vec<Item> {
        // A group: its list, Add (and typing several) inside.
        let list = pairs(self.settings.get(t.setting), t.k1, t.k2);
        let summary =
            if list.is_empty() { tr!("None").to_string() } else { list.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>().join(", ") };
        let title = heronite_i18n::tr(t.title).trim_end_matches(':').to_string();
        let mut v = vec![item(Row::group(format!("grp:{}", t.id), title).summary(summary).always_folds(), Act::None)];
        for (i, (a, b)) in list.into_iter().enumerate() {
            v.push(item(
                Row::info(SharedString::from(format!("pair:{}:{i}", t.id)), a.clone(), b.clone()),
                Act::Do(Rc::new(move |this, window, cx| this.console_pair_sheet(t, i, window, cx))),
            ));
        }
        let label = if t.env { tr!("Add an environment variable") } else { tr!("Add a wrapper") };
        v.push(Self::c_do(&format!("add-{}", t.id), label, Icon::Add, true, move |this, window, cx| {
            this.console_pair_edit(t, None, window, cx)
        }));
        if t.env {
            let mut paste = Self::c_do("env-text", tr!("Type several at once\u{2026}"), Icon::Edit, true, |this, window, cx| {
                // One line: values with spaces are quoted so they read back whole.
                let current = pairs(this.settings.get(ENV.setting), ENV.k1, ENV.k2)
                    .iter()
                    .map(|(k, v)| format!("{k}={}", shlex::try_quote(v).map(|q| q.into_owned()).unwrap_or_else(|_| v.clone())))
                    .collect::<Vec<_>>()
                    .join(" ");
                this.console_osk(tr!("Environment variables"), &current, window, cx, |this, text, _, cx| {
                    this.apply_env_text(&text, cx);
                });
            });
            paste.row = paste.row.desc(tr!("NAME=value pairs separated by spaces, like PROTON_NO_ESYNC=1 DXVK_ASYNC=1; replaces the list"));
            v.push(paste);
        }
        if t.env && !self.env_error.is_empty() {
            v.push(Self::c_info("env-error", tr!("Problem"), self.env_error.clone()));
        }
        grouped(v)
    }

    fn c_companions(&self) -> Vec<Item> {
        use super::companions::{delay_index, delay_label, file_name, DELAYS};
        let list = self.companions();
        let names: Vec<String> = list.iter().map(|c| file_name(&c.path)).collect();
        let summary = if names.is_empty() { tr!("None").to_string() } else { names.join(", ") };
        let mut v = vec![item(Row::group("grp:companions", tr!("Programs alongside the game")).summary(summary).always_folds(), Act::None)];
        for (i, c) in list.iter().enumerate() {
            // The switch and the delay are two rows: ◀ ▶ save each step, so an "Off" among the delays
            // would lose the delay on the way to it.
            let on = c.enabled;
            v.push(item(
                Row::toggle(SharedString::from(format!("companion:{i}")), file_name(&c.path), on).desc(c.path.clone()),
                Act::Do(Rc::new(move |this, _, cx| this.set_companion_enabled(i, !on, cx))),
            ));
            let options = DELAYS.iter().map(|d| SharedString::from(delay_label(*d))).collect();
            let delay = Row::choice(SharedString::from(format!("companion-delay:{i}")), tr!("Start"), options, delay_index(c.delay_secs));
            v.push(item(delay.enabled(on), Act::Choice(Rc::new(move |this, index, cx| this.set_companion_delay(i, DELAYS[index], cx)))));
        }
        v.push(Self::c_do("companion-add", tr!("Add a program\u{2026}"), Icon::Add, true, |this, window, cx| {
            this.console_pick_file(tr!("Program to run alongside the game"), Vec::new(), window, cx, |this, path, cx| {
                this.add_companion(path, cx)
            })
        }));
        if !list.is_empty() {
            v.push(Self::c_do("companion-remove", tr!("Remove a program\u{2026}"), Icon::DeleteOutline, true, |this, window, cx| {
                this.console_companion_remove(window, cx)
            }));
        }
        grouped(v)
    }

    fn console_prefix_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choices = self.prefix_choices();
        let mut rows: Vec<Row> = choices
            .iter()
            .enumerate()
            .map(|(i, p)| Row::action(SharedString::from(format!("pfx:{i}")), Self::prefix_label(p)).icon(Icon::Folder))
            .collect();
        rows.push(Row::action("pfx-new", tr!("New prefix for this game")).icon(Icon::Add));
        let paths: Vec<std::path::PathBuf> = choices.into_iter().map(|p| p.path).collect();
        let sheet = cx.new(|_| Sheet::new(tr!("Prefix"), None, rows));
        let sub = cx.subscribe_in(&sheet, window, move |this, _, ev: &SheetEvent, window, cx| {
            let SheetEvent::Activate(id) = ev;
            this.console_layer.close();
            if id.as_ref() == "pfx-new" {
                this.new_prefix_for_game(window, cx);
            } else if let Some(path) = id.strip_prefix("pfx:").and_then(|n| n.parse::<usize>().ok()).and_then(|i| paths.get(i)) {
                this.set_prefix(path, window, cx);
            }
            cx.notify();
        });
        self.console_layer.open(&sheet, sub);
    }

    fn console_companion_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self
            .companions()
            .iter()
            .enumerate()
            .map(|(i, c)| {
                Row::action(SharedString::from(format!("rm:{i}")), super::companions::file_name(&c.path)).icon(Icon::DeleteOutline).danger()
            })
            .collect();
        let sheet = cx.new(|_| Sheet::new(tr!("Remove a program"), None, rows));
        let sub = cx.subscribe_in(&sheet, window, move |this, _, ev: &SheetEvent, _, cx| {
            let SheetEvent::Activate(id) = ev;
            this.console_layer.close();
            if let Some(i) = id.strip_prefix("rm:").and_then(|n| n.parse::<usize>().ok()) {
                this.remove_companion(i, cx);
            }
            cx.notify();
        });
        self.console_layer.open(&sheet, sub);
    }

    fn c_gamescope(&self, cx: &App) -> Vec<Item> {
        let needs = (!self.gamescope_installed && self.steam_sandbox().is_some()).then(heronite_steam::mangohud::flatpak_needs_gamescope);
        // On in the launch options of a Steam whose games do not have it: it can still be turned off.
        let warning = needs.filter(|_| self.gs_flag("enableUpscaling"));
        if !self.gamescope_installed && warning.is_none() {
            let mut missing = Self::c_info("gs-missing", "gamescope", tr!("Not installed"));
            if let Some(needs) = needs {
                missing.row = missing.row.desc(needs);
            }
            return vec![missing];
        }
        let g = self.gamescope();
        let gs_choice = |id: &'static str, field: &'static str, label: &str, table: &'static [(&'static str, &'static str)]| {
            let current = g.get(field).and_then(Value::as_str).unwrap_or("").to_string();
            let opts = table.iter().map(|(_, l)| SharedString::from(heronite_i18n::tr(l))).collect();
            let index = table.iter().position(|(k, _)| *k == current).unwrap_or(0);
            item(
                Row::choice(id, label.to_string(), opts, index),
                Act::Choice(Rc::new(move |this, i, cx| this.set_gamescope(field, Value::String(table[i].0.into()), cx))),
            )
        };
        let gs_toggle = |field: &'static str, label: &str| {
            item(Row::toggle(SharedString::from(format!("g:{field}")), label.to_string(), self.gs_flag(field)), Act::GsToggle(field))
        };
        let mut v = vec![gs_toggle("enableUpscaling", tr!("gamescope"))];
        if let Some(needs) = warning {
            v[0].row = v[0].row.clone().desc(needs).danger();
        }
        if self.gs_flag("enableUpscaling") {
            v.push(gs_choice("c:gs-method", "upscaleMethod", tr!("Upscale method"), &UPSCALE_METHODS));
            if has_sharpness(g.get("upscaleMethod").and_then(Value::as_str).unwrap_or("")) {
                let current = g.get("sharpness").and_then(Value::as_str).unwrap_or("");
                let opts = sharpness_options().into_iter().map(SharedString::from).collect();
                v.push(item(
                    Row::choice("c:gs-sharpness", tr!("Sharpness"), opts, sharpness_index(current)),
                    Act::Choice(Rc::new(|this, i, cx| this.set_gamescope("sharpness", Value::String(sharpness_value(i)), cx))),
                ));
            }
            v.push(self.c_text("gs.gameWidth", tr!("Game width"), cx));
            v.push(self.c_text("gs.gameHeight", tr!("Game height"), cx));
            v.push(self.c_text("gs.upscaleWidth", tr!("Screen width"), cx));
            v.push(self.c_text("gs.upscaleHeight", tr!("Screen height"), cx));
            v.push(gs_choice("c:gs-window", "windowType", tr!("Window"), &WINDOW_TYPES));
            v.push(gs_toggle("enableHdr", "HDR"));
            v.push(gs_toggle("enableForceGrabCursor", tr!("Keep the mouse in the game")));
            v.push(self.c_text("gs.additionalOptions", tr!("Extra gamescope options"), cx));
        }
        grouped(v)
    }

    fn c_gog_saves(&self, cx: &App) -> Vec<Item> {
        let mut v = vec![Self::c_header(tr!("Location (beta: back up your saves first)"))];
        match &self.saves.gog.locations {
            None => v.push(Self::c_info("gog-loading", tr!("Save folders"), tr!("Loading\u{2026}"))),
            Some(Err(err)) => v.push(Self::c_info("gog-error", tr!("Save folders"), err.clone())),
            Some(Ok(list)) if list.is_empty() => {
                v.push(Self::c_info("gog-none", tr!("Cloud saves"), tr!("This game does not support them")))
            }
            Some(Ok(list)) => {
                for (i, l) in list.iter().enumerate() {
                    let name = if l.name == "__default" { tr!("Default folder").to_string() } else { l.name.clone() };
                    v.push(Self::c_info(&format!("gog-loc{i}"), &name, l.location.clone()));
                }
            }
        }
        let loading = self.saves.gog.loading;
        v.push(Self::c_do(
            "gog-refresh",
            if loading { tr!("Loading\u{2026}") } else { tr!("Refresh locations") },
            Icon::FaSearch,
            !loading,
            |this, _, cx| this.load_gog_locations(true, cx),
        ));
        let has_places = !self.gog_locations().is_empty();
        let syncing = self.gog_syncing(cx);
        v.push(Self::c_header(tr!("Sync")));
        let opts = GOG_MODES.iter().map(|(l, _)| SharedString::from(heronite_i18n::tr(l))).collect();
        v.push(item(
            Row::choice("c:saves-mode", tr!("Manual sync"), opts, self.saves.mode).enabled(has_places),
            Act::Choice(Rc::new(|this, i, cx| {
                this.saves.mode = i;
                cx.notify();
            })),
        ));
        v.push(Self::c_do(
            "sync",
            if syncing { tr!("Syncing\u{2026}") } else { tr!("Sync now") },
            Icon::CloudSync,
            has_places && !syncing,
            |this, _, cx| this.gog_sync(cx),
        ));
        v.push(Self::c_header(tr!("Automatic")));
        let no_cloud = matches!(&self.saves.gog.locations, Some(Ok(list)) if list.is_empty());
        v.push(self.c_toggle(
            "autoSyncSaves",
            false,
            tr!("Autosync saves"),
            Some(tr!("Before the game starts and after it ends")),
            no_cloud,
        ));
        v
    }

    fn c_saves(&self, cx: &App) -> Vec<Item> {
        if self.is_gog() {
            return self.c_gog_saves(cx);
        }
        if !self.facts().is_some_and(|f| f.cloud_saves) {
            return vec![Self::c_info("no-saves", tr!("Cloud saves"), tr!("This game does not support them"))];
        }
        if self.saves.detecting {
            return vec![Self::c_info("detecting", tr!("Saves folder"), tr!("Detecting\u{2026}"))];
        }
        let has_path = !self.text("savesPath").is_empty();
        let mut v = vec![
            Self::c_header(tr!("Location (beta: back up your saves first)")),
            self.c_path("savesPath", tr!("Saves folder"), true, cx),
            Self::c_do("detect", tr!("Detect the saves folder again"), Icon::FaSearch, true, |this, window, cx| {
                this.detect_saves(window, cx)
            }),
            Self::c_header(tr!("Sync")),
        ];
        let opts = MODES.iter().map(|(l, _)| SharedString::from(heronite_i18n::tr(l))).collect();
        v.push(item(
            Row::choice("c:saves-mode", tr!("Manual sync"), opts, self.saves.mode).enabled(has_path),
            Act::Choice(Rc::new(|this, i, cx| {
                this.saves.mode = i;
                cx.notify();
            })),
        ));
        v.push(Self::c_do(
            "sync",
            if self.saves.syncing { tr!("Syncing\u{2026}") } else { tr!("Sync now") },
            Icon::CloudSync,
            has_path && !self.saves.syncing,
            |this, _, cx| this.sync_saves(cx),
        ));
        if let Some(lines) = &self.saves.output {
            for (i, l) in lines.iter().rev().take(4).enumerate() {
                v.push(Self::c_info(&format!("out{i}"), "", l.clone()));
            }
        }
        v.push(Self::c_header(tr!("Automatic")));
        v.push(self.c_toggle(
            "autoSyncSaves",
            false,
            tr!("Autosync saves"),
            Some(tr!("Before the game starts and after it ends")),
            !has_path,
        ));
        if has_path {
            v.push(self.c_toggle("enableQuickSavesMenu", false, tr!("Quick save-sync menu on the game page"), None, false));
        }
        v
    }

    fn c_general(&self, cx: &App) -> Vec<Item> {
        let no_tray = self.flag("noTrayIcon", false);
        let with_system = self.flag("startWithSystem", false);
        let app_paths = heronite_data::AppPaths::for_data(&self.paths);
        let (choices, names, selected) = super::general::language_options(&app_paths);
        let (formats, format_names, format_selected) = super::general::time_format_options(&app_paths);
        // What this system has, as on the desktop (`general.rs`).
        let wine = supported(Feature::Wine);
        let stores = heronite_platform::features::any_store();
        let mut v = vec![
            Self::c_header(tr!("Language and region")),
            item(
                Row::choice("c:language", tr!("Interface language"), names, selected).icon(Icon::Language),
                Act::Choice(Rc::new({
                    let app_paths = app_paths.clone();
                    move |_, i, cx| {
                        if let Some(&p) = choices.get(i) {
                            crate::language::choose(&app_paths, p, cx);
                        }
                    }
                })),
            ),
            item(
                Row::choice("c:time-format", tr!("Time format"), format_names, format_selected).icon(Icon::AccessTime),
                Act::Choice(Rc::new(move |_, i, cx| {
                    if let Some(&f) = formats.get(i) {
                        crate::time_format::choose(&app_paths, f, cx);
                    }
                })),
            ),
        ];
        if stores || wine {
            v.extend([Self::c_header(tr!("Folders")), self.c_path("defaultInstallPath", tr!("Default install folder"), true, cx)]);
        }
        if wine {
            v.extend([
                self.c_path("defaultWinePrefixDir", tr!("Folder for new Wine prefixes"), true, cx),
                self.c_path("defaultSteamPath", tr!("Steam folder"), true, cx),
            ]);
        }
        if supported(Feature::Autostart) {
            v.extend([Self::c_header(tr!("Startup")), self.c_toggle("startWithSystem", false, tr!("Start with the system"), None, false)]);
            // Starting minimized belongs to starting with the system, as on the desktop.
            v.push(self.c_toggle("startInTray", false, tr!("Start minimized"), None, no_tray || !with_system).under("t:startWithSystem"));
        }
        if supported(Feature::Tray) {
            v.extend([
                Self::c_header(tr!("System tray")),
                self.c_toggle("exitToTray", false, tr!("Keep in the tray when closed"), None, no_tray),
                self.c_toggle("darkTrayIcon", false, tr!("Dark tray icon"), Some(tr!("Takes effect after Heronite restarts.")), no_tray),
                self.c_toggle("noTrayIcon", false, tr!("Hide the tray icon"), Some(tr!("Takes effect after Heronite restarts.")), false),
            ]);
        }
        use crate::system::screens::{Menu, KEY_OPEN_ON_SCREEN};
        if let Some(menu) = Menu::new(cx, &self.text(KEY_OPEN_ON_SCREEN)) {
            let (names, selected) = (menu.names.clone(), menu.selected);
            v.extend([
                Self::c_header(tr!("Window")),
                item(
                    Row::choice("c:open-on-screen", tr!("Open the window on"), names, selected)
                        .desc(tr!("Applies the next time the window opens.")),
                    Act::Choice(Rc::new(move |this, i, cx| this.set(KEY_OPEN_ON_SCREEN, Value::String(menu.key(i)), cx))),
                ),
            ]);
        }
        if self.restart_needed() {
            let free = crate::system::restart_blocker(cx).is_none();
            v.push(Self::c_do("restart-now", tr!("Restart now"), Icon::Replay, free, |_, _, cx| crate::system::restart_now(cx)));
        }
        v.extend([
            Self::c_header(tr!("When a game starts and ends")),
            self.c_toggle(KEY_MINIMIZE_ON_LAUNCH, false, tr!("Minimize when a game starts"), None, false),
        ]);
        // Bringing the window back belongs to minimizing it.
        v.push(
            self.c_toggle(KEY_RESTORE_AFTER_GAME, false, tr!("Show Heronite again when the game ends"), None, false)
                .under("t:minimizeOnLaunch"),
        );
        if can_close_on_launch() {
            v.push(self.c_toggle(
                KEY_CLOSE_ON_LAUNCH,
                false,
                tr!("Close Heronite when a game starts"),
                Some(tr!("While closed, Heronite can't track play time, run in-game features or back up and sync saves.")),
                false,
            ));
        }
        v.extend([
            self.c_toggle("hideWindowOnProtocolLaunch", false, tr!("Hide the window for heronite:// launches"), None, false),
            self.c_toggle(
                KEY_START_SILENT,
                true,
                tr!("Start Steam in the background"),
                Some(tr!("Keep Steam's window out of the way when Heronite opens it for a game")),
                false,
            ),
            self.c_toggle(
                KEY_CLOSE_AFTER_GAME,
                false,
                tr!("Close Steam when the game ends"),
                Some(tr!("Only when Steam was not running before Heronite started the game")),
                false,
            ),
            self.c_text("steamLaunchCommand", tr!("Steam launch command"), cx),
        ]);
        if !self.input_text("steamLaunchCommand", cx).trim().is_empty() {
            v.push(Self::c_do("steam-command-restore", tr!("Restore default"), Icon::Replay, true, |this, window, cx| {
                this.set_input("steamLaunchCommand", "", window, cx);
                this.commit("steamLaunchCommand", cx);
            }));
        }
        // Only where the desktop can say which window has the focus.
        if heronite_overlay::game_window::tells_focus() {
            v.push(self.c_toggle(
                KEY_FOCUS_ONLY,
                false,
                tr!("Count play time only while the game is in focus"),
                Some(tr!(
                    "Time with another window in focus for more than 10 seconds is not counted. A game whose window the desktop cannot identify counts the whole time"
                )),
                false,
            ));
        }
        v.push(self.c_toggle(
            KEY_OUTSIDE_GAMES,
            false,
            tr!("Count games started outside Heronite"),
            Some(tr!("Tracks Steam games and lets you enable detection for other launchers. Heronite must be open or in the tray.")),
            false,
        ));
        if self.flag(KEY_OUTSIDE_GAMES, false) {
            v.push(self.c_toggle(
                KEY_OUTSIDE_PROGRAMS,
                false,
                tr!("Also check running programs"),
                Some(tr!("Every 5 seconds, look for games in your Collection opened from other stores, shortcuts or directly. You can exclude individual games in their settings.")),
                false,
            ));
        }
        if supported(Feature::DesktopShortcuts) {
            v.extend([
                Self::c_header(tr!("Game shortcuts")),
                self.c_toggle("addDesktopShortcuts", false, tr!("Add desktop shortcuts automatically"), None, false),
                self.c_toggle("addStartMenuShortcuts", false, tr!("Add games to the start menu automatically"), None, false),
                self.c_toggle("addSteamShortcuts", false, tr!("Add games to Steam automatically"), None, false),
            ]);
        }
        if !wine {
            return v;
        }
        v.extend([
            Self::c_header(tr!("Wine and Proton")),
            self.c_toggle(
                "showValveProton",
                false,
                tr!("Allow Valve Proton builds"),
                Some(tr!("Custom forks (GE-Proton, Proton-CachyOS) are recommended")),
                false,
            ),
            self.c_toggle("downloadProtonToSteam", false, tr!("Download GE-Proton to Steam"), None, false),
            self.c_toggle(
                heronite_data::prefix_programs::KEY,
                true,
                tr!("Remember the programs run in a prefix"),
                Some(tr!("Run .exe in prefix lists them first, the newest on top.")),
                false,
            ),
        ]);
        // The other builds: a group, their list inside.
        let paths = self.custom_paths();
        let summary = if paths.is_empty() { tr!("None").to_string() } else { paths.join(", ") };
        v.push(item(Row::group("g:wine-paths", tr!("Custom Wine / Proton paths")).summary(summary).always_folds(), Act::None));
        let first = v.len();
        for (i, p) in paths.into_iter().enumerate() {
            v.push(item(
                Row::info(SharedString::from(format!("wp:{i}")), p.clone(), tr!("A removes")),
                Act::Do(Rc::new(move |this, _, cx| {
                    let mut now = this.custom_paths();
                    if i < now.len() {
                        now.remove(i);
                        this.set("customWinePaths", json!(now), cx);
                    }
                })),
            ));
        }
        v.push(Self::c_do("add-wine-path", tr!("Add a Wine or Proton binary\u{2026}"), Icon::Add, true, |this, window, cx| {
            this.console_pick_file(tr!("Wine or Proton binary"), Vec::new(), window, cx, |this, path, cx| {
                let mut now = this.custom_paths();
                if !now.contains(&path) {
                    now.push(path);
                    this.set("customWinePaths", json!(now), cx);
                }
            })
        }));
        for i in &mut v[first..] {
            i.row = i.row.clone().child_of("g:wine-paths");
        }
        v
    }

    fn c_downloads(&self, cx: &App) -> Vec<Item> {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let current = self.number("maxWorkers").unwrap_or(0).max(0) as usize;
        let mut opts: Vec<SharedString> = vec![tr!("Max").into()];
        opts.extend((1..=cores).map(|n| SharedString::from(n.to_string())));
        vec![
            Self::c_header(tr!("Downloads")),
            item(
                Row::choice("c:workers", tr!("Download workers"), opts, current.min(cores))
                    .desc(tr!("More workers download faster but use more CPU, memory and disk")),
                Act::Choice(Rc::new(|this, i, cx| this.set("maxWorkers", json!(i as i64), cx))),
            ),
        ]
        .into_iter()
        .chain(supported(Feature::EpicStore).then(|| self.c_path("altLegendaryBin", tr!("Alternative legendary binary"), false, cx)))
        .chain(supported(Feature::GogStore).then(|| self.c_path("altGogdlBin", tr!("Alternative gogdl binary"), false, cx)))
        .chain(supported(Feature::AmazonStore).then(|| self.c_path("altNileBin", tr!("Alternative nile binary"), false, cx)))
        .chain([
            self.c_toggle("downloadNoHttps", false, tr!("Download without HTTPS (LanCache)"), None, false),
            Self::c_header(tr!("Updates")),
            self.c_toggle("checkForUpdatesOnStartup", true, tr!("Check for game updates at startup"), None, false),
            self.c_toggle("autoUpdateGames", false, tr!("Update games automatically"), None, false),
        ])
        .collect()
    }

    // ------------------------------------------------------------- editors

    fn console_osk(
        &mut self,
        title: &str,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let osk = cx.new(|_| Osk::new(title.to_string(), initial));
        let sub = cx.subscribe_in(&osk, window, move |this, _, ev: &OskEvent, window, cx| {
            this.console_layer.close();
            if let OskEvent::Done(text) = ev {
                done(this, text.clone(), window, cx);
            }
            cx.notify();
        });
        self.console_layer.open(&osk, sub);
    }

    pub(super) fn console_pick_file(
        &mut self,
        title: &str,
        exts: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
    ) {
        self.console_pick(title, PickKind::File(exts), window, cx, done);
    }

    fn console_pick(
        &mut self,
        title: &str,
        kind: PickKind,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
    ) {
        let browser = cx.new(|cx| Browser::new(title.to_string(), kind, None, cx));
        let sub = cx.subscribe_in(&browser, window, move |this, _, ev: &BrowserEvent, _, cx| {
            this.console_layer.close();
            if let BrowserEvent::Picked(p) = ev {
                done(this, p.display().to_string(), cx);
            }
            cx.notify();
        });
        self.console_layer.open(&browser, sub);
    }

    fn console_pick_path(&mut self, id: &'static str, dir: bool, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.input_text(id, cx);
        let start = (!current.is_empty()).then(|| std::path::PathBuf::from(&current));
        let kind = if dir { PickKind::Folder } else { PickKind::File(Vec::new()) };
        let browser = cx.new(|cx| Browser::new(title.to_string(), kind, start.as_deref(), cx));
        let sub = cx.subscribe_in(&browser, window, move |this, _, ev: &BrowserEvent, window, cx| {
            this.console_layer.close();
            if let BrowserEvent::Picked(p) = ev {
                this.set_input(id, &p.display().to_string(), window, cx);
                this.commit(id, cx);
            }
            cx.notify();
        });
        self.console_layer.open(&browser, sub);
    }

    fn console_pair_edit(&mut self, t: PairTable, existing: Option<(String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        let (a, b) = existing.unwrap_or_default();
        let first = if t.env { tr!("Variable name") } else { tr!("Wrapper command") };
        let second = if t.env { tr!("Value") } else { tr!("Wrapper arguments") };
        self.console_osk(first, &a, window, cx, move |this, name, window, cx| {
            this.set_input(t.in1, &name, window, cx);
            let b = b.clone();
            this.console_osk(second, &b, window, cx, move |this, value, window, cx| {
                this.set_input(t.in2, &value, window, cx);
                this.pair_add(t, window, cx);
            });
        });
    }

    fn console_pair_sheet(&mut self, t: PairTable, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((a, b)) = pairs(self.settings.get(t.setting), t.k1, t.k2).get(i).cloned() else { return };
        let rows = vec![
            Row::action("edit", tr!("Edit")).icon(Icon::Edit),
            Row::action("remove", tr!("Remove")).icon(Icon::DeleteOutline).danger(),
        ];
        let sheet = cx.new(|_| Sheet::new(a.clone(), Some(b.clone()), rows));
        let sub = cx.subscribe_in(&sheet, window, move |this, _, ev: &SheetEvent, window, cx| {
            let SheetEvent::Activate(id) = ev;
            this.console_layer.close();
            match id.as_ref() {
                "edit" => this.console_pair_edit(t, Some((a.clone(), b.clone())), window, cx),
                "remove" => this.pair_remove(t, i, cx),
                _ => {}
            }
            cx.notify();
        });
        self.console_layer.open(&sheet, sub);
    }

    /// The rows in a scroll area, plus the open keyboard / picker over the
    /// whole window.
    pub fn render_console(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.raise_changed();
        self.note_steam_attention();
        let rows: Vec<Row> = self.console_items(cx).into_iter().map(|i| i.row).collect();
        self.follow_row(&rows);
        let active = !self.console_layer.is_open() && self.console_active;
        // Beside the host's own rows (Settings' sections), → gives them the focus.
        let entry = (!self.console_layer.is_open()).then_some(&[crate::console::Pad::Right][..]);
        let list = self.console_list.render_entered(SharedString::from(format!("console-hs-{:?}", self.section)), &rows, active, entry);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(kit::ring_room(list).flex_1().min_h_0().pb(u(10.)))
            .children(self.console_layer.view().map(|v| kit::window_layer(window, v)))
            .into_any_element()
    }

    /// There are rows above and under what shows.
    pub fn console_more(&self) -> (bool, bool) {
        self.console_list.more()
    }

    /// A keyboard, a picker or a menu of the panel's is open.
    pub fn console_busy(&self) -> bool {
        self.console_layer.is_open()
    }

    /// Whether the panel's rows have the focus (the host may focus its own
    /// rows, like the Settings section list).
    pub fn set_console_active(&mut self, on: bool) {
        self.console_active = on;
    }

    /// Keeps the focus on its row when others came or went by themselves
    /// (Steam read again), not by a press.
    fn follow_row(&mut self, rows: &[Row]) {
        if let Some((at, id)) = self.console_at.take() {
            if self.console_list.at() == at && rows.get(at).is_none_or(|r| r.id != id) {
                self.console_list.focus_id(rows, &id);
            }
        }
        self.note_row(rows);
    }

    fn note_row(&mut self, rows: &[Row]) {
        self.console_at = self.console_list.focused(rows).map(|r| (self.console_list.at(), r.id.clone()));
    }

    pub fn console_reset(&mut self) {
        self.console_at = None;
        self.console_list.reset();
    }
}

impl PadTarget for SettingsPanel {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.console_layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        // B leaves the Winetricks page (not while it installs).
        if pad == Pad::B && self.shows_winetricks() {
            self.close_winetricks(cx);
            return true;
        }
        if pad == Pad::B && self.cancel_reset(cx) {
            return true;
        }
        if pad != Pad::A {
            self.confirm_reset = false;
        }
        let items = self.console_items(cx);
        let rows: Vec<Row> = items.iter().map(|i| i.row.clone()).collect();
        self.follow_row(&rows);
        let act = |id: &SharedString| items.iter().find(|i| &i.row.id == id).map(|i| i.act.clone()).unwrap_or(Act::None);
        if pad == Pad::X {
            // Clears a path / text row.
            if let Some(Act::Path(input, ..) | Act::Text(input, _)) = self.console_list.focused(&rows).map(|r| act(&r.id)) {
                self.set_input(input, "", window, cx);
                self.commit(input, cx);
                cx.notify();
                return true;
            }
            return false;
        }
        if pad == Pad::Y {
            // Resets the focused setting when it differs from the defaults.
            let group = self.console_list.focused(&rows).and_then(|r| self.console_changed(&r.id));
            if let Some(g) = group {
                self.reset(&[g], cx);
                return true;
            }
            return false;
        }
        let outcome = self.console_list.on_pad(pad, &rows);
        self.note_row(&rows);
        // The question about "Reset this category" lasts for one press of A on that row.
        if !matches!(&outcome, Outcome::Activate(id) if id.as_ref() == "d:reset-tab") {
            self.confirm_reset = false;
        }
        if let Outcome::Changed(id, _) | Outcome::Activate(id) = &outcome {
            if matches!(act(id), Act::Host) {
                self.host_rows.outcome = Some(outcome);
                cx.notify();
                return true;
            }
        }
        match outcome {
            Outcome::Changed(id, value) => match (act(&id), value) {
                (Act::Toggle(key, default), _) => self.toggle(key, default, cx),
                (Act::Sandbox(e), _) => self.toggle_sandbox(e, cx),
                (Act::SandboxSystemHome, _) => self.toggle_system_home(cx),
                (Act::GsToggle(field), _) => {
                    let now = self.gs_flag(field);
                    self.set_gamescope(field, Value::Bool(!now), cx);
                }
                (Act::Choice(pick), RowValue::Choice { index, .. }) => pick(self, index, cx),
                // A switch that is not one setting (frame generation's).
                (Act::Do(run), RowValue::Toggle(_)) => run(self, window, cx),
                _ => {}
            },
            Outcome::Activate(id) => match act(&id) {
                Act::Text(input, title) => {
                    let current = self.input_text(input, cx);
                    self.console_osk(&title, &current, window, cx, move |this, text, window, cx| {
                        this.set_input(input, &text, window, cx);
                        this.commit(input, cx);
                    });
                }
                Act::Path(input, dir, title) => self.console_pick_path(input, dir, &title, window, cx),
                Act::Do(run) => run(self, window, cx),
                _ => {}
            },
            Outcome::Ignored => return false,
            Outcome::Edge(_) => return false,
            Outcome::Moved => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.console_layer.hints(cx) {
            return h;
        }
        // What the focused row takes: A or ◀ ▶, X on a text or a path, Y once changed.
        let items = self.console_items(cx);
        let rows: Vec<Row> = items.iter().map(|i| i.row.clone()).collect();
        let Some(row) = self.console_list.focused(&rows) else { return Vec::new() };
        let mut v = Vec::new();
        if row.changed {
            v.push(hint(Btn::Y, tr!("Reset")));
        }
        let clears = items.iter().any(|i| i.row.id == row.id && matches!(i.act, Act::Path(..) | Act::Text(..)));
        if clears && row.enabled {
            v.push(hint(Btn::X, tr!("Clear")));
        }
        v.extend(self.console_list.hints(&rows));
        v
    }
}
