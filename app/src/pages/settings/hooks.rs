//! Settings → Hooks: the user's programs or scripts that run when Heronite or
//! a game opens or closes (`crate::services::hooks`).

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::hooks::{is_own_script, Hook};
use heronite_i18n::tr;

use super::SettingsPage;
use crate::console::browser::PickKind;
use crate::console::layers;
use crate::console::list::{Outcome, Row};
use crate::icons::Icon;
use crate::pages::icon_action;
use crate::services::hooks::{self as service, HooksService};
use crate::theme;
use crate::ui::controls::{button_sm, caption, card, row, ButtonKind};
use crate::ui::fields::choose_path;
use crate::ui::tooltip;

const HERONITE: [Hook; 4] = [Hook::HeroniteStart, Hook::HeroniteStop, Hook::Foreground, Hook::Background];
const GAMES: [Hook; 2] = [Hook::GameStart, Hook::GameStop];

fn label(hook: Hook) -> &'static str {
    match hook {
        Hook::HeroniteStart => tr!("When Heronite opens"),
        Hook::HeroniteStop => tr!("When Heronite closes"),
        Hook::Foreground => tr!("When Heronite comes to the front"),
        Hook::Background => tr!("When Heronite leaves the front"),
        Hook::GameStart => tr!("When any game starts"),
        Hook::GameStop => tr!("When any game ends"),
    }
}

fn about(hook: Hook) -> &'static str {
    match hook {
        Hook::HeroniteStart => tr!("Once per start, in the tray too."),
        Hook::HeroniteStop => tr!("Not when only its window closes and it stays in the tray."),
        Hook::Foreground => tr!("Its window gets the focus, also when it opens."),
        Hook::Background => tr!("A game or another program is in front, or the window closed to the tray."),
        Hook::GameStart => tr!("Besides the script in the game's own settings. The game does not wait for it."),
        Hook::GameStop => tr!("Besides the script in the game's own settings."),
    }
}

/// What a row says of its hook.
struct Shown {
    hook: Hook,
    path: Option<String>,
    problem: Option<String>,
    /// Made here: it opens in a text editor.
    editable: bool,
}

impl Shown {
    fn of(hook: Hook, cx: &App) -> Self {
        let Some(service) = service::get(cx) else { return Self { hook, path: None, problem: None, editable: false } };
        let service = service.read(cx);
        let path = service.path(hook).map(str::to_owned);
        let editable = path.as_ref().is_some_and(|p| is_own_script(service.app_paths(), p));
        Self { hook, path, problem: service.problem(hook).map(str::to_owned), editable }
    }
}

fn change(cx: &mut App, f: impl FnOnce(&mut HooksService, &mut Context<HooksService>)) {
    if let Some(service) = service::get(cx) {
        service.update(cx, f);
    }
}

/// The section came on screen: asks again which files are there.
pub(super) fn shown(cx: &mut Context<SettingsPage>) {
    change(cx, |s, cx| s.check(cx));
}

fn open_scripts_folder(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    let dir = d.ctx.app.hooks_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!("creating {}: {e}", dir.display());
    }
    d.open_dir(dir, cx);
}

fn hook_row(shown: Shown, cx: &mut Context<SettingsPage>) -> AnyElement {
    let Shown { hook, path, problem, editable } = shown;
    let id = |what: &str| SharedString::from(format!("hook-{what}-{}", hook.name()));
    let choose =
        button_sm(id("choose"), ButtonKind::Glass, if path.is_some() { tr!("Choose another file…") } else { tr!("Choose a file…") })
            .on_click(cx.listener(move |_, _, window, cx| {
                choose_path(window, cx, false, label(hook), move |_, path, _, cx| change(cx, |s, cx| s.set(hook, &path, cx)));
            }));
    let new = path.is_none().then(|| {
        button_sm(id("new"), ButtonKind::Glass, tr!("New script"))
            .tooltip(tooltip(tr!("Makes a script that does nothing yet and opens it for you to edit.")))
            .on_click(cx.listener(move |_, _, _, cx| change(cx, |s, cx| s.create(hook, cx))))
    });
    let edit = editable.then(|| {
        button_sm(id("edit"), ButtonKind::Glass, tr!("Edit")).on_click(cx.listener(move |_, _, _, cx| change(cx, |s, cx| s.edit(hook, cx))))
    });
    let remove = path.is_some().then(|| {
        icon_action(id("remove"), Icon::Close, true)
            .tooltip(tooltip(tr!("Stop running it. The file stays.")))
            .on_click(cx.listener(move |_, _, _, cx| change(cx, |s, cx| s.set(hook, "", cx))))
    });
    let buttons = div().flex().flex_wrap().items_center().gap(px(8.)).children(new).children(edit).child(choose).children(remove);
    let line = |text: String, colour: Rgba| div().text_size(px(12.)).line_height(px(16.)).text_color(colour).child(text);
    let under = path.is_some() || problem.is_some();
    div()
        .flex()
        .flex_col()
        .when(under, |d| d.pb(px(11.)))
        .child(row(label(hook), Some(about(hook)), buttons))
        .children(path.map(|path| line(path, theme::text_muted()).font_family(theme::font_mono())))
        .children(problem.map(|why| line(why, theme::danger_text())))
        .into_any_element()
}

pub(super) fn render(cx: &mut Context<SettingsPage>) -> AnyElement {
    let heronite = HERONITE.map(|hook| hook_row(Shown::of(hook, cx), cx));
    let games = GAMES.map(|hook| hook_row(Shown::of(hook, cx), cx));
    let folder = row(
        tr!("Scripts folder"),
        Some(tr!("The scripts made here. What a hook prints goes to hooks.log, beside this app's own logs.")),
        button_sm("hooks-folder", ButtonKind::Glass, tr!("Open")).on_click(cx.listener(|d, _, _, cx| open_scripts_folder(d, cx))),
    );
    div()
        .flex()
        .flex_col()
        .child(caption("Heronite"))
        .child(card(heronite))
        .child(caption(tr!("Games")))
        .child(card(games))
        .child(caption(tr!("Folders")))
        .child(card([folder.into_any_element()]))
        .into_any_element()
}

/// A script is written with a keyboard, on the desktop: here a hook gets a
/// file that is already there, or loses its own.
pub(super) fn console_rows(cx: &App) -> Vec<Row> {
    let row = |hook: Hook| {
        let shown = Shown::of(hook, cx);
        let (desc, verb) = match shown.path {
            Some(path) => (shown.problem.map_or(path.clone(), |why| format!("{path}\n{why}")), tr!("Change")),
            None => (about(hook).to_string(), tr!("Choose")),
        };
        Row::action(hook.name(), label(hook)).desc(desc).verb(verb)
    };
    let mut rows = vec![Row::header("Heronite")];
    rows.extend(HERONITE.map(row));
    rows.push(Row::header(tr!("Games")));
    rows.extend(GAMES.map(row));
    rows
}

pub(super) fn console_apply(d: &mut SettingsPage, outcome: Outcome, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let Outcome::Activate(id) = outcome else { return };
    let Some(hook) = Hook::parse(&id) else { return };
    let Some(path) = Shown::of(hook, cx).path else { return console_choose(d, hook, window, cx) };
    let rows = vec![
        Row::action("choose", tr!("Choose another file…")).icon(Icon::FolderOpen),
        Row::action("remove", tr!("Remove")).icon(Icon::DeleteOutline).desc(tr!("Stop running it. The file stays.")).danger(),
    ];
    layers::open_sheet(&mut d.console.layer, label(hook), Some(path), rows, window, cx, move |d, id, window, cx| match id {
        "choose" => console_choose(d, hook, window, cx),
        _ => change(cx, |s, cx| s.set(hook, "", cx)),
    });
}

fn console_choose(d: &mut SettingsPage, hook: Hook, window: &mut Window, cx: &mut Context<SettingsPage>) {
    // The folder of the file it has, else the one of the scripts made here.
    let now = Shown::of(hook, cx).path.and_then(|p| Some(std::path::Path::new(&p).parent()?.to_path_buf()));
    let start = now.or_else(|| Some(d.ctx.app.hooks_dir())).filter(|dir| dir.is_dir());
    d.console_browse(label(hook), PickKind::File(Vec::new()), start, window, cx, move |_, path, _, cx| {
        change(cx, |s, cx| s.set(hook, &path, cx));
    });
}
