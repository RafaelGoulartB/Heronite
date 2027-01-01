mod actions;
mod art;
mod console;
mod debug;
mod dropped;
mod form;
mod logic;
pub mod picker;
mod reactions;

use std::path::Path;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::game_config::{self, Settings};
use heronite_data::models::{CompletionStatus, GameInfo};
use heronite_data::sideload::{self, SideloadPlatform};
use heronite_data::{sideload_uninstall, ui_state};
use heronite_i18n::tr;
use heronite_launch::SystemProbe;
use heronite_wine::WineInstallation;
use serde_json::Value;

use super::art_images::DialogImages;
use super::script_install::{BackToForm, ScriptInstallDialog};
use super::settings_panel::logic::wine_of;
use super::{DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::ui::controls::{action_button, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{meta_text, new_input};
pub(crate) use actions::run_setup;
use logic::*;
pub(crate) use logic::{clean_title, init_wine, install_folder, suggested_prefix};
use picker::{ImagePicker, Slot};

const STORE_NOTE: &str = "add-game-stores";

#[derive(Clone, Debug)]
pub enum Mode {
    Add,
    Edit(String),
    Install(Prefill),
}

/// What [`Mode::Install`] starts with. `app_name`: the sideloaded entry to
/// install into (it keeps its playtime and status); `None` adds a new local
/// game (a game of another store).
#[derive(Clone, Debug, Default)]
pub struct Prefill {
    pub app_name: Option<String>,
    pub title: String,
    pub square: String,
    pub hero: String,
    /// An emulated game becoming a PC game (a native port or a PC version):
    /// same form, its own title and note.
    pub convert: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Select {
    Wine,
    Status,
}

#[derive(Clone, Default, PartialEq)]
struct FormState {
    texts: [String; 9],
    by_command: bool,
    name_only: bool,
    status_id: String,
    favourite: bool,
    fullscreen: bool,
    shared_prefix: bool,
    sandbox: bool,
    platform: Option<SideloadPlatform>,
    bottle: String,
}

pub struct AddGameDialog {
    ctx: DialogCtx,
    mode: Mode,
    app_name: String,
    home: String,
    global: Settings,
    title: Entity<InputState>,
    square: Entity<InputState>,
    hero: Entity<InputState>,
    exe: Entity<InputState>,
    /// Linux: the game's folder, and the command run in it when the game is
    /// started by a command (`by_command`) instead of an executable.
    folder: Entity<InputState>,
    command: Entity<InputState>,
    by_command: bool,
    /// Only the name: a game the user does not have yet, kept in the library
    /// as not installed (installed later with "Install manually").
    name_only: bool,
    /// A new game added by its name: the status and favourite it starts with.
    statuses: Vec<CompletionStatus>,
    status_id: String,
    favourite: bool,
    url: Entity<InputState>,
    user_agent: Entity<InputState>,
    prefix: Entity<InputState>,
    bottle: String,
    fullscreen: bool,
    platform: SideloadPlatform,
    platform_manual: bool,
    open_select: Option<Select>,
    shared_prefix: bool,
    store_note: bool,
    art_menu: Option<Slot>,
    art_hover: Option<Slot>,
    /// The art slot whose address field shows under the images (until it
    /// loses focus).
    art_address: Option<Slot>,
    sandbox: heronite_launch::sandbox::Sandbox,
    show_wine: bool,
    last_suggested: String,
    last_auto_title: String,
    wine_list: Option<Vec<WineInstallation>>,
    wine: Option<WineInstallation>,
    images: Entity<DialogImages>,
    picker: Option<(Entity<ImagePicker>, Subscription)>,
    script: Option<(Entity<ScriptInstallDialog>, [Subscription; 2])>,
    existing_run_as: Option<String>,
    finding: bool,
    /// What the last art search put in the cover and background fields: a
    /// new search may replace it, not an image the user chose.
    found_art: [String; 2],
    auto_art_tried: Option<String>,
    saving: bool,
    installer_running: bool,
    initial: FormState,
    confirm_discard: bool,
    confirm_remove: bool,
    remove_prefix_too: bool,
    removable_prefix: Option<String>,
    prefix_shared: Option<String>,
    error: String,
    notice: String,
    /// Console mode: focus of the rows, and the sheet / keyboard / picker on top.
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for AddGameDialog {}

pub(super) fn text_of(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}

fn extra_str(g: &GameInfo, key: &str) -> String {
    g.rest.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

impl AddGameDialog {
    pub fn new(ctx: DialogCtx, mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let home = crate::env::home().unwrap_or_else(|| "/".into());
        let global = game_config::load_global(&ctx.data_paths, &home);
        let edited: Option<Game> = match &mode {
            Mode::Edit(app) => ctx.lib.games.iter().find(|g| &g.app_name == app && g.runner == "sideload").cloned(),
            Mode::Add | Mode::Install(_) => None,
        };
        let app_name = match (&mode, &edited) {
            (Mode::Edit(app), _) => app.clone(),
            (Mode::Install(Prefill { app_name: Some(app), .. }), _) => app.clone(),
            _ => sideload::generate_app_name(),
        };

        // Initial values: empty for a new game, the stored ones when editing.
        let (mut title, mut square, mut hero, mut exe, mut url, mut ua, mut fullscreen) =
            (String::new(), String::new(), String::new(), String::new(), String::new(), String::new(), false);
        let mut platform = SideloadPlatform::Windows;
        let mut existing_run_as = None;
        let (mut folder, mut command) = (String::new(), String::new());
        if let Some(game) = &edited {
            let g = &game.game;
            // What the game shows (Collection title first), not the sideload one.
            title = game.title.clone();
            square = g.art_square.clone().unwrap_or_default();
            let cover = g.art_cover.clone().unwrap_or_default();
            hero = if cover != square { cover } else { String::new() };
            exe = g.install.executable.clone().unwrap_or_default();
            url = extra_str(g, "browserUrl");
            ua = extra_str(g, "customUserAgent");
            fullscreen = g.rest.get("launchFullScreen").and_then(Value::as_bool).unwrap_or(false);
            existing_run_as = game.meta.as_ref().and_then(|m| m.run_as.clone());
            folder = g.install.install_path.clone().unwrap_or_default();
            command = extra_str(g, sideload::COMMAND_KEY);
            platform = if !url.is_empty() || g.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser")) {
                SideloadPlatform::Browser
            } else {
                match heronite_launch::native::effective_platform(g, game.meta.as_deref(), &exe, &SystemProbe) {
                    heronite_launch::native::Platform::Linux => SideloadPlatform::Linux,
                    heronite_launch::native::Platform::Windows => SideloadPlatform::Windows,
                }
            };
        }
        if let Mode::Install(p) = &mode {
            // A port usually runs natively; picking a Windows program switches
            // it. On Windows a PC game is a Windows program (Linux ones do not run).
            if p.convert && logic::platforms().contains(&SideloadPlatform::Linux) {
                platform = SideloadPlatform::Linux;
            }
            title = p.title.clone();
            square = p.square.clone();
            hero = if p.hero != p.square { p.hero.clone() } else { String::new() };
        }
        let removable_prefix = edited.as_ref().and_then(|_| {
            if platform != SideloadPlatform::Windows {
                return None;
            }
            let prefix = game_config::load_game(&ctx.data_paths, &app_name, &home).get("winePrefix")?.as_str()?.to_string();
            let shared = global.get("winePrefix").and_then(Value::as_str).filter(|p| !p.is_empty());
            let is_shared = prefix == game_config::shared_wine_prefix(&home) || Some(prefix.as_str()) == shared;
            (!prefix.is_empty() && Path::new(&prefix).exists() && !is_shared).then_some(prefix)
        });
        let prefix_shared = removable_prefix
            .as_deref()
            .and_then(|p| sideload_uninstall::prefix_shared_note(&ctx.data_paths, &ctx.lib, &app_name, Path::new(p), &home));

        let prefix_dir = global.get("defaultWinePrefixDir").and_then(Value::as_str).unwrap_or("").to_string();
        // Named after the title: none yet, no name (a random one would show).
        let suggested = if title.trim().is_empty() { String::new() } else { suggested_prefix(&prefix_dir, &title, &app_name) };

        let mut subs = Vec::new();
        let title_in = new_input(window, cx, &title, tr!("Add a title to your Game/App"));
        let square_in = new_input(window, cx, &square, "https://");
        let hero_in = new_input(window, cx, &hero, "https://");
        let exe_in = new_input(window, cx, &exe, tr!("Select Executable"));
        let by_command = !command.is_empty();
        // A game added by its name alone opens the same way to be edited.
        let name_only = edited.as_ref().is_some_and(|g| !g.installed && exe.is_empty() && url.is_empty() && command.is_empty());
        let folder_in = new_input(window, cx, &folder, tr!("The folder the game is in"));
        let command_in = new_input(window, cx, &command, "./start.sh");
        let url_in = new_input(window, cx, &url, tr!("Paste the Game URL here"));
        let ua_in = new_input(window, cx, &ua, tr!("Write a custom user agent here to be used on this browser app/game"));
        let prefix_in = new_input(window, cx, &suggested, tr!("Named after the game's title"));

        subs.push(cx.subscribe_in(&title_in, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                let raw = input.read(cx).value().to_string();
                let clean = clean_title(&raw);
                if clean != raw {
                    input.update(cx, |s, cx| s.set_value(clean, window, cx));
                    return;
                }
                this.title_changed(window, cx);
                cx.notify();
            }
            // Heroic searches an image when the title field loses focus.
            InputEvent::Blur => this.auto_find_art(window, cx),
            _ => {}
        }));
        for (input, slot) in [(&square_in, Slot::Square), (&hero_in, Slot::Cover)] {
            subs.push(cx.subscribe_in(input, window, move |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::Blur if this.art_address == Some(slot) => {
                    this.art_address = None;
                    cx.notify();
                }
                _ => {}
            }));
        }
        for input in [&url_in, &ua_in, &prefix_in, &folder_in, &command_in] {
            subs.push(cx.subscribe_in(input, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        subs.push(cx.subscribe_in(&exe_in, window, |this, input, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change | InputEvent::Blur) {
                let path = input.read(cx).value().to_string();
                this.executable_changed(&path);
                this.fill_title_from(&path, window, cx);
                // A path typed or pasted: the art once the field is left.
                if matches!(ev, InputEvent::Blur) {
                    this.auto_find_art(window, cx);
                }
                cx.notify();
            }
        }));

        let images = cx.new(|cx| DialogImages::new(&ctx, cx));
        cx.observe(&images, |_, _, cx| cx.notify()).detach();

        let statuses = heronite_data::status::load_statuses(&ctx.data_paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
        let status_id = heronite_data::status::fallback_status_id("plan-to-play", &statuses);
        let store_note = matches!(mode, Mode::Add) && !ui_state::note_dismissed(&ctx.app, STORE_NOTE);
        let wine_global = {
            let w = wine_of(&global);
            (global.get("wineVersion").is_some()).then_some(w)
        };
        let sandbox = if heronite_launch::sandbox::supported() {
            heronite_launch::sandbox::Sandbox::from_map(&game_config::load_game(&ctx.data_paths, &app_name, &home))
        } else {
            Default::default()
        };
        let mut this = Self {
            ctx,
            mode,
            app_name,
            home,
            global,
            title: title_in,
            square: square_in,
            hero: hero_in,
            exe: exe_in,
            folder: folder_in,
            command: command_in,
            by_command,
            name_only,
            statuses,
            status_id,
            favourite: false,
            url: url_in,
            user_agent: ua_in,
            prefix: prefix_in,
            bottle: String::new(),
            fullscreen,
            platform,
            platform_manual: edited.is_some(),
            open_select: None,
            shared_prefix: false,
            store_note,
            art_menu: None,
            art_hover: None,
            art_address: None,
            sandbox,
            show_wine: true,
            last_suggested: suggested,
            last_auto_title: String::new(),
            wine_list: None,
            wine: wine_global,
            images,
            picker: None,
            script: None,
            existing_run_as,
            finding: false,
            found_art: Default::default(),
            auto_art_tried: None,
            saving: false,
            installer_running: false,
            initial: FormState::default(),
            confirm_discard: false,
            confirm_remove: false,
            remove_prefix_too: false,
            removable_prefix,
            prefix_shared,
            error: String::new(),
            notice: String::new(),
            console_list: Default::default(),
            layer: Default::default(),
            _subs: subs,
        };
        this.initial = this.form_state(cx);
        if !this.is_edit() {
            this.load_wine_list(cx);
        }
        this
    }

    fn form_state(&self, cx: &App) -> FormState {
        let texts =
            [&self.title, &self.square, &self.hero, &self.exe, &self.folder, &self.command, &self.url, &self.user_agent, &self.prefix]
                .map(|input| text_of(input, cx));
        FormState {
            texts,
            by_command: self.by_command,
            name_only: self.name_only,
            status_id: self.status_id.clone(),
            favourite: self.favourite,
            fullscreen: self.fullscreen,
            shared_prefix: self.shared_prefix,
            sandbox: self.sandbox.enabled,
            platform: Some(self.platform),
            bottle: self.bottle.clone(),
        }
    }

    fn dirty(&self, cx: &App) -> bool {
        self.form_state(cx) != self.initial
    }

    /// Esc, offered by the host before it closes the dialog. True when used:
    /// the picker closed, a question was answered or asked.
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.script.take().is_some() {
            cx.notify();
            return true;
        }
        if self.art_menu.take().is_some() {
            cx.notify();
            return true;
        }
        let step = escape(self.picker.is_some(), self.confirm_discard, self.confirm_remove, !self.saving && self.dirty(cx));
        match step {
            Escape::ClosePicker => self.picker = None,
            Escape::KeepEditing => self.confirm_discard = false,
            Escape::BackFromRemove => {
                self.confirm_remove = false;
                self.error.clear();
            }
            Escape::AskDiscard => self.ask_discard(),
            Escape::Close => return false,
        }
        cx.notify();
        true
    }

    fn ask_discard(&mut self) {
        self.confirm_discard = true;
        self.confirm_remove = false;
        self.error.clear();
        self.notice.clear();
    }

    /// X, a click outside and Cancel: closes, or asks first when it would
    /// lose what was typed.
    fn request_close(&mut self, cx: &mut Context<Self>) {
        match close_request(self.dirty(cx), self.confirm_discard, self.saving) {
            CloseRequest::Close => cx.emit(DialogEvent::Close),
            CloseRequest::AskDiscard => self.ask_discard(),
            CloseRequest::Stay => {}
        }
        cx.notify();
    }

    fn open_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ctx = self.ctx.clone();
        let view = cx.new(|cx| ScriptInstallDialog::inside_add_game(ctx, window, cx));
        let events = cx.subscribe(&view, |this, _, ev: &DialogEvent, cx| match ev {
            // The X: what the form's own X does (it may ask about what was typed).
            DialogEvent::Close => {
                this.script = None;
                this.request_close(cx);
            }
            other => cx.emit(other.clone()),
        });
        let back = cx.subscribe(&view, |this, _, _: &BackToForm, cx| {
            this.script = None;
            cx.notify();
        });
        self.script = Some((view, [events, back]));
        cx.notify();
    }

    fn is_edit(&self) -> bool {
        matches!(self.mode, Mode::Edit(_))
    }

    fn top_note(&self) -> Option<&'static str> {
        match self.mode {
            Mode::Add => Some(tr!(
                "Important! Are you adding a game from Epic, GOG or Amazon? Do NOT use this feature for that. Log into the store from the menu, look for the game in your library and use Install / Import instead."
            )),
            Mode::Edit(_) => None,
            Mode::Install(Prefill { convert: true, .. }) => Some(tr!(
                "Play this game as a PC game (a native port or a PC version) instead of through its emulator: choose how it starts. Its playtime, status and art stay."
            )),
            // Windows has no "Run installer first" (it runs in a Wine prefix).
            Mode::Install(_) if !uses_wine() => Some(tr!(
                "Install this game without its store: run its setup program, then select the installed game's executable. Or select the executable of a copy you already have."
            )),
            Mode::Install(_) => Some(tr!(
                "Install this game without its store: use Run installer first to run its setup program in the game's Wine prefix, then select the installed game's executable. Or select the executable of a copy you already have."
            )),
        }
    }

    /// Only the name can be added: a new game, or one added that way being edited.
    fn offers_name_only(&self) -> bool {
        match self.mode {
            Mode::Add => true,
            Mode::Edit(_) => self.initial.name_only,
            Mode::Install(_) => false,
        }
    }

    fn start<'a>(&self, exe: &'a str, folder: &'a str, command: &'a str) -> Start<'a> {
        if self.name_only {
            Start::NameOnly
        } else if self.platform == SideloadPlatform::Linux && self.by_command {
            Start::Command { folder, command }
        } else {
            Start::Executable(exe)
        }
    }

    fn missing_now(&self, cx: &App) -> Option<&'static str> {
        let url = normalize_url(&text_of(&self.url, cx));
        let (exe, folder, command) = (text_of(&self.exe, cx), text_of(&self.folder, cx), text_of(&self.command, cx));
        missing_hint(&text_of(&self.title, cx), self.platform, self.start(&exe, &folder, &command), &url)
    }

    fn dialog_icon(&self) -> Icon {
        match self.mode {
            _ if self.confirm_remove => Icon::DeleteOutline,
            Mode::Add => Icon::Add,
            Mode::Edit(_) => Icon::Edit,
            Mode::Install(_) => Icon::Download,
        }
    }

    fn dialog_title(&self) -> &'static str {
        match self.mode {
            Mode::Add => tr!("Add game"),
            Mode::Edit(_) => tr!("Edit game"),
            Mode::Install(Prefill { convert: true, .. }) => tr!("Play as a PC game"),
            Mode::Install(_) => tr!("Install game"),
        }
    }
}

impl Render for AddGameDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.update(cx, |im, _| im.frame(window));
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        if let Some((script, _)) = &self.script {
            return div().absolute().inset_0().child(script.clone()).into_any_element();
        }
        let edit = self.is_edit();
        let asking = self.confirm_discard || self.confirm_remove;
        let entity = cx.entity().downgrade();
        let vw = f32::from(crate::ui::content_size(window).width);

        let (title, body, footer) = if self.confirm_discard {
            let footer = div()
                .flex()
                .gap(px(10.))
                .child(action_button(
                    "ag-discard-back",
                    ButtonKind::Ghost,
                    tr!("Keep editing"),
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.confirm_discard = false;
                        cx.notify();
                    }),
                ))
                .child(action_button(
                    "ag-discard-yes",
                    ButtonKind::Danger,
                    tr!("Discard"),
                    true,
                    cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close)),
                ));
            let body = div().text_size(px(14.)).line_height(px(20.)).text_color(crate::theme::text_primary()).child(if edit {
                tr!("Your changes to this game have not been saved. Close and discard them?")
            } else {
                tr!("This game has not been saved. Close and discard what you typed?")
            });
            (tr!("Discard changes?"), body, footer)
        } else if self.confirm_remove {
            let footer = div()
                .flex()
                .gap(px(10.))
                .child(action_button(
                    "ag-remove-back",
                    ButtonKind::Ghost,
                    tr!("Back"),
                    !self.saving,
                    cx.listener(|this, _, _, cx| {
                        this.confirm_remove = false;
                        this.error.clear();
                        cx.notify();
                    }),
                ))
                .child(action_button(
                    "ag-remove-yes",
                    ButtonKind::Danger,
                    if self.saving { tr!("Removing\u{2026}") } else { tr!("Remove game") },
                    !self.saving,
                    cx.listener(|this, _, _, cx| this.remove(cx)),
                ));
            (tr!("Remove game"), self.remove_confirmation(cx), footer)
        } else {
            let can_save = !self.saving && !self.installer_running;
            let missing = self.missing_now(cx);
            let finish_label = match (edit, self.saving) {
                (false, false) => tr!("Add game"),
                (true, false) => tr!("Save"),
                (_, true) => tr!("Saving\u{2026}"),
            };
            let mut footer = div().flex().items_center().w_full().gap(px(16.));
            if edit {
                footer = footer.child(action_button(
                    "ag-remove",
                    ButtonKind::Glass,
                    tr!("Remove game"),
                    can_save,
                    cx.listener(|this, _, _, cx| {
                        this.confirm_remove = true;
                        this.error.clear();
                        this.notice.clear();
                        cx.notify();
                    }),
                ));
            }
            footer = footer
                .child(div().flex_1().min_w_0().children(missing.filter(|_| !self.saving).map(|m| meta_text(m).text_right())))
                .child(action_button(
                    "ag-cancel",
                    ButtonKind::Ghost,
                    tr!("Cancel"),
                    !self.saving,
                    cx.listener(|this, _, _, cx| this.request_close(cx)),
                ))
                .child(action_button(
                    "ag-finish",
                    ButtonKind::Primary,
                    finish_label,
                    can_save && missing.is_none(),
                    cx.listener(|this, _, _, cx| this.save(cx)),
                ));
            (self.dialog_title(), self.form(window, cx), footer)
        };

        let mut props = DialogProps::new("add-game", self.dialog_icon(), title, 860f32.min(vw * 0.96))
            .height(super::settings_panel::debug_dialog_height());
        if !asking {
            if matches!(self.mode, Mode::Add) {
                props = props.lead(tr!("A game or an app from outside your stores, from its files or by its name alone."));
            }
            props = props.bar(self.platform_tabs(cx));
        }
        let main = dialog(props, body.into_any_element(), Some(footer.into_any_element()), move |_, cx| {
            entity.update(cx, |this, cx| this.request_close(cx)).ok();
        });
        let nested = self.picker.as_ref().map(|(p, _)| AnyView::from(p.clone()));
        div().absolute().inset_0().child(main).children(nested).into_any_element()
    }
}
