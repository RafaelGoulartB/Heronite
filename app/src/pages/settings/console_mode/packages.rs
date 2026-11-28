//! Console themes others made, as packages (`.heronite-console-theme`: a
//! zip, or its folder): one chosen or dropped on the themes, or one of the
//! Heronite list (Get more themes, the `Online` view). Each is shown
//! before it is installed, with its picture, who made it, where it comes
//! from and what that guarantees; nothing is installed or put in use until
//! the user says so. The installed ones sit in the gallery beside the
//! built-in and the user's themes, keyed `package:<id>`
//! (`theme_rows::PACKAGE`), and can be uninstalled there.
//!
//! The reading, downloads and installs run off the UI thread.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::presets;
use heronite_data::paths::AppPaths;
use heronite_i18n::tr;
use heronite_themes::console::{
    self, ConsoleIndexEntry, ConsoleListCopy, ConsoleLists, ConsoleThemeInfo, PreparedConsoleTheme, HERONITE_CONSOLE_THEMES_LIST,
};
use heronite_themes::lists::{ListLocation, Origin};
use heronite_themes::store::InstallAction;
use heronite_themes::ThemeError;

use super::home::{pick, pill, Status, PIC_R};
use super::{column_width, SettingsPage, View};
use crate::console::theme_rows::{self, Arg, Command, PACKAGE};
use crate::dialogs::themes::words;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, card_box, icon_button_sm, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::icon;

/// How a console theme gets into the list: the folder of the registry.
const SHARE_GUIDE: &str = "https://github.com/RafaelGoulartB/heronite-addons/tree/main/themes/console";

/// Where a package being shown comes from.
pub(in crate::pages::settings) enum Source {
    /// A file or a folder the user chose: read again when it is installed,
    /// and refused if it changed since.
    File(PathBuf),
    /// An entry of the list, downloaded and checked.
    List(Arc<PreparedConsoleTheme>),
}

/// A package read and waiting for the user.
pub(in crate::pages::settings) struct Installing {
    pub info: ConsoleThemeInfo,
    pub source: Source,
    /// Its preview, written to the cache so it can be shown.
    pub preview: Option<PathBuf>,
    /// Installing; `Some(true)`: and putting it in use after.
    pub busy: Option<bool>,
    pub error: Option<String>,
}

/// The list of console themes as Get more themes shows it.
#[derive(Default)]
pub(in crate::pages::settings) struct Online {
    pub lists: Option<ConsoleLists>,
    /// As last read (`None` until the copy kept is read).
    pub copy: Option<ConsoleListCopy>,
    /// Reading it from the network.
    pub reading: bool,
    /// The entries' previews as files, by [`preview_key`]; the ones being
    /// fetched and the ones that could not be.
    pub previews: HashMap<String, PathBuf>,
    pub loading: HashSet<String>,
    pub failed: HashSet<String>,
    /// The entry whose package is being downloaded and checked.
    pub preparing: Option<String>,
    /// The last entry that could not be installed, and why.
    pub error: Option<(String, String)>,
}

/// The list Get more themes reads: `HERONITE_CONSOLE_THEMES_INDEX` when set
/// (an `https` address or the path of an `index.json`), else in a debug
/// build `mirror/themes/console/index.json` of a clone of heronite-addons
/// next to this repository when it is there, else
/// [`HERONITE_CONSOLE_THEMES_LIST`].
fn own_list() -> String {
    if let Some(text) = crate::env::value("HERONITE_CONSOLE_THEMES_INDEX") {
        return match ListLocation::of(&text) {
            ListLocation::File(path) => ListLocation::File(std::path::absolute(&path).unwrap_or(path)).key(),
            address => address.key(),
        };
    }
    match checkout_index() {
        Some(index) => ListLocation::File(index).key(),
        None => HERONITE_CONSOLE_THEMES_LIST.to_owned(),
    }
}

/// `heronite-addons/mirror/themes/console/index.json` beside the folder of
/// the repository this build was made from (never in a release build).
#[cfg(debug_assertions)]
fn checkout_index() -> Option<PathBuf> {
    let addons = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()?.join("heronite-addons");
    Some(addons.join("mirror").join("themes").join("console").join("index.json")).filter(|p| p.is_file())
}

#[cfg(not(debug_assertions))]
fn checkout_index() -> Option<PathBuf> {
    None
}

/// Where the list's entries come from.
fn list_origin(list: &str) -> Origin {
    if heronite_themes::lists::is_local(list) {
        Origin::Local(list.to_owned())
    } else if list == HERONITE_CONSOLE_THEMES_LIST {
        Origin::Heronite
    } else {
        Origin::List(list.to_owned())
    }
}

/// A list on this computer that is this repository's own mirror.
fn is_checkout(list: &str) -> bool {
    checkout_index().is_some_and(|p| ListLocation::File(p).key() == list)
}

/// What went wrong with a console theme package, in a sentence (the
/// desktop's words, but for what only a console theme can get wrong).
fn error_words(e: &ThemeError) -> String {
    match e {
        ThemeError::NotAPackage(_) => {
            tr!("This is not a console theme. Choose its .heronite-console-theme file, or the console-theme.json in its folder.").into()
        }
        ThemeError::Manifest(_) => tr!("Its console-theme.json has a mistake, so it cannot be used.").into(),
        other => words::error(other),
    }
}

/// The words of `e` with the engine's own under them, for the author.
fn error_text(e: &ThemeError) -> String {
    match words::detail(e) {
        Some(detail) => format!("{}\n{detail}", error_words(e)),
        None => error_words(e),
    }
}

/// The key of an entry's preview: a new version has a new picture.
fn preview_key(e: &ConsoleIndexEntry) -> String {
    e.preview.sha256.clone()
}

/// Writes the preview of a package read to the cache, to show it.
fn cache_preview(app: &AppPaths, pkg: &console::ConsolePackage) -> Option<PathBuf> {
    let bytes = pkg.preview()?;
    let dir = app.cache.join("console-theme-install");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{}.webp", pkg.sha256));
    if !path.is_file() {
        heronite_data::temps::write_atomic(&path, bytes, None).ok()?;
    }
    Some(path)
}

// ---- a file ----------------------------------------------------------------

/// Whether `path` (dropped on the themes) is a console theme package rather
/// than a theme file.
pub(super) fn is_package(path: &Path) -> bool {
    path.to_string_lossy().ends_with(console::SUFFIX) || console::is_console_package(path)
}

/// Asks for a package: its file, or its folder.
pub(super) fn choose(cx: &mut Context<SettingsPage>) {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: true, multiple: false, prompt: Some(tr!("Select").into()) });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        this.update(cx, |d, cx| read(d, path, cx)).ok();
    })
    .detach();
}

/// Reads the package at `path` off the UI thread and shows it.
pub(super) fn read(d: &mut SettingsPage, path: PathBuf, cx: &mut Context<SettingsPage>) {
    let (app, data) = (d.ctx.app.clone(), d.ctx.data_paths.clone());
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn({
                let path = path.clone();
                async move {
                    let pkg = console::read(&path)?;
                    Ok::<_, ThemeError>((console::inspect_package(&data, &pkg), cache_preview(&app, &pkg)))
                }
            })
            .await;
        this.update(cx, |d, cx| {
            let Some(s) = d.console_mode.as_mut() else { return };
            match res {
                Ok((info, preview)) => {
                    s.installing = Some(Installing { info, source: Source::File(path), preview, busy: None, error: None });
                    s.importing = None;
                    s.theme.notice = None;
                    d.error = None;
                }
                Err(e) => d.error = Some(error_text(&e).into()),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

// ---- installing ------------------------------------------------------------

/// Installs the package shown and, when `use_it`, puts it in use.
fn install(d: &mut SettingsPage, use_it: bool, cx: &mut Context<SettingsPage>) {
    let Some(s) = d.console_mode.as_mut() else { return };
    let Some(inst) = s.installing.as_mut() else { return };
    if inst.busy.is_some() {
        return;
    }
    inst.busy = Some(use_it);
    inst.error = None;
    let key = format!("{PACKAGE}{}", inst.info.id);
    // The version in use, unchanged, is replaced: the new one shows.
    let in_use = s.theme.prefs.based_on == key && !theme_rows::is_edited(&s.theme.prefs, &s.theme.data);
    let data = d.ctx.data_paths.clone();
    let job = match &inst.source {
        Source::File(path) => Job::File(path.clone(), inst.info.sha256.clone()),
        Source::List(prepared) => match s.online.lists.clone() {
            Some(lists) => Job::List(Box::new(lists), prepared.clone()),
            None => return,
        },
    };
    cx.notify();
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn(async move {
                let outcome = match job {
                    Job::File(path, sha) => console::install_approved_as(&data, &path, &sha, &path.display().to_string()),
                    Job::List(lists, prepared) => lists.install_prepared(&data, &prepared, true),
                };
                outcome.map(|o| (o, console::installed_looks(&data)))
            })
            .await;
        this.update(cx, |d, cx| {
            match res {
                Ok((outcome, looks)) => {
                    let Some(s) = d.console_mode.as_mut() else { return };
                    let name = s.installing.take().map(|i| i.info.name).unwrap_or_default();
                    s.theme.data.installed = looks;
                    s.online.error = None;
                    s.theme.notice = Some((tr!("“{name}” is installed.", name = name), false));
                    // The gallery brings it into view.
                    s.reveal = true;
                    let key = format!("{PACKAGE}{}", outcome.id);
                    if use_it {
                        pick(d, &key, cx);
                    } else if in_use {
                        theme_rows::change(d, &Command::new("theme.use", Arg::Pick(key)), cx);
                    }
                }
                Err(e) => {
                    if let Some(inst) = d.console_mode.as_mut().and_then(|s| s.installing.as_mut()) {
                        inst.busy = None;
                        inst.error = Some(error_text(&e));
                    }
                }
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

enum Job {
    File(PathBuf, String),
    List(Box<ConsoleLists>, Arc<PreparedConsoleTheme>),
}

fn cancel(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    if let Some(s) = d.console_mode.as_mut() {
        if s.installing.as_ref().is_some_and(|i| i.busy.is_none()) {
            s.installing = None;
        }
    }
    cx.notify();
}

/// Uninstalls the installed theme `id`. The theme in use goes back to
/// Heronite's default look first: its picture is in the folder that goes.
pub(super) fn uninstall(d: &mut SettingsPage, id: &str, cx: &mut Context<SettingsPage>) {
    let key = format!("{PACKAGE}{id}");
    if d.console_mode.as_ref().is_some_and(|s| s.theme.prefs.based_on == key) {
        theme_rows::change(d, &Command::new("theme.use", Arg::Pick(presets::DEFAULT.to_string())), cx);
    }
    let data = d.ctx.data_paths.clone();
    let id = id.to_string();
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn(async move { console::remove(&data, &id).map(|_| console::installed_looks(&data)).map_err(|e| (id, e)) })
            .await;
        this.update(cx, |d, cx| {
            let Some(s) = d.console_mode.as_mut() else { return };
            match res {
                Ok(looks) => {
                    s.theme.data.installed = looks;
                    s.theme.notice = Some((tr!("The theme is uninstalled.").into(), false));
                }
                Err((_, e)) => s.theme.notice = Some((error_text(&e), true)),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// The labels of the two install buttons, worded for what installing does.
fn install_labels(action: InstallAction) -> (&'static str, &'static str) {
    match action {
        InstallAction::Upgrade => (tr!("Update only"), tr!("Update and apply")),
        InstallAction::Reinstall => (tr!("Install again only"), tr!("Install again and apply")),
        InstallAction::Downgrade => (tr!("Install the older version only"), tr!("Install the older version and apply")),
        InstallAction::New => (tr!("Install only"), tr!("Install and apply")),
    }
}

/// What replacing the installed version does, for anything but a new install.
fn replacing(info: &ConsoleThemeInfo) -> Option<String> {
    let installed = info.installed.clone().unwrap_or_default();
    Some(match info.action {
        InstallAction::New => return None,
        InstallAction::Upgrade => tr!("It replaces version {installed}.", installed),
        InstallAction::Reinstall => tr!("Version {installed} is installed already: this puts its files back.", installed),
        InstallAction::Downgrade => tr!("Version {installed} is installed: this replaces it with an older one.", installed),
    })
}

/// The preview picture of a package (`path`, a file), `w` px wide (16:9).
pub(super) fn picture(d: &mut SettingsPage, path: Option<&Path>, w: f32, window: &Window) -> Div {
    let h = (w * 9. / 16.).round();
    let scale = window.scale_factor();
    let src = path.and_then(|p| d.console_mode.as_mut().and_then(|s| s.covers.as_mut()).and_then(|c| c.get_file(p, w, h, scale)));
    div()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(px(PIC_R))
        .overflow_hidden()
        .bg(theme::ink_a(0.08))
        .flex()
        .items_center()
        .justify_center()
        .child(match src {
            Some(src) => img(src).size_full().object_fit(ObjectFit::Cover).into_any_element(),
            None => icon(Icon::Image, px(22.), theme::text_dim()).into_any_element(),
        })
}

/// The card of the package read, above the themes (Home) or the list's
/// entries (Get more themes).
pub(super) fn render_installing(
    d: &mut SettingsPage,
    st: &Status,
    col_w: f32,
    window: &mut Window,
    cx: &mut Context<SettingsPage>,
) -> Option<Div> {
    let s = d.console_mode.as_ref()?;
    let inst = s.installing.as_ref()?;
    let (info, preview, busy, error) = (inst.info.clone(), inst.preview.clone(), inst.busy, inst.error.clone());
    let origin = match &inst.source {
        Source::File(_) => Origin::File,
        Source::List(p) => list_origin(&p.list),
    };
    let checkout = matches!(&inst.source, Source::List(p) if is_checkout(&p.list));
    let wide = col_w >= 700.;
    let pic_w = if wide { (col_w * 0.38).floor() } else { col_w - 34. };
    let pic = picture(d, preview.as_deref(), pic_w, window);

    let name = info.name.clone();
    let title = match (info.action, info.installed.clone()) {
        (InstallAction::Upgrade, Some(from)) => tr!("Update {name} {from} \u{2192} {to}", name, from, to = info.version.clone()),
        (InstallAction::Reinstall, _) => tr!("Install {name} {version} again", name, version = info.version.clone()),
        (InstallAction::Downgrade, _) => tr!("Go back to {name} {version}", name, version = info.version.clone()),
        _ => tr!("Install {name}", name),
    };
    let by = (!info.author.trim().is_empty()).then(|| tr!("by {author}", author = info.author.clone()));
    let layouts = info
        .layouts
        .iter()
        .filter_map(|l| heronite_data::console_theme::Layout::parse(l))
        .map(|l| tr(theme_rows::layout_name(l)).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let tabs = heronite_i18n::trn!(info.tabs, "{n} tab", "{n} tabs", n = info.tabs);
    let meta =
        [by, Some(tr!("version {version}", version = info.version.clone())), info.license.clone(), Some(format!("{tabs} · {layouts}"))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
    let warn = (busy.is_none() && st.unsaved())
        .then(|| meta_text(tr!("Your changes to “{name}” are not saved: using another theme replaces them.", name = st.name())));
    let (only, and_use) = install_labels(info.action);
    let buttons = match busy {
        Some(_) => div().flex().items_center().gap(px(8.)).child(meta_text(tr!("Installing\u{2026}"))),
        None => div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(button_sm("cm-pkg-install-use", ButtonKind::Primary, and_use).on_click(cx.listener(|d, _, _, cx| install(d, true, cx))))
            .child(button_sm("cm-pkg-install", ButtonKind::Glass, only).on_click(cx.listener(|d, _, _, cx| install(d, false, cx))))
            .child(button_sm("cm-pkg-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|d, _, _, cx| cancel(d, cx)))),
    };
    let caution = words::cautious(&origin);
    let trust = div()
        .flex()
        .items_start()
        .gap(px(8.))
        .p(px(10.))
        .rounded(px(8.))
        .bg(if caution { Hsla::from(Rgba { a: 0.1, ..theme::warning() }) } else { theme::ink_a(0.05) })
        .child(icon(
            if caution { Icon::Warning } else { Icon::Check },
            px(15.),
            if caution { theme::caution_text() } else { theme::accent() },
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(div().text_size(px(12.5)).text_color(theme::text_primary()).child(match &origin {
                    // Not installed yet.
                    Origin::File => tr!("From a file").to_string(),
                    o => words::origin(o, checkout),
                }))
                .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(words::guarantee(&origin))),
        );
    let info_col = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .flex_1()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(Icon::Download, px(16.), theme::accent()))
                .child(meta_text(tr!("A console theme to install"))),
        )
        .child(
            div()
                .font_family(theme::font_heading())
                .font_weight(theme::W_BOLD)
                .text_size(px(19.))
                .text_color(theme::text_primary())
                .child(title),
        )
        .child(meta_text(meta))
        .when(!info.description.trim().is_empty(), |d| {
            d.child(div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(info.description.clone()))
        })
        .children(replacing(&info).map(|t| div().text_size(px(13.)).text_color(theme::text_primary()).child(t)))
        .child(trust)
        .children(warn)
        .children(error.map(|e| div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::danger_text()).child(e)))
        .child(div().pt(px(4.)).child(buttons));
    let pic = div().flex_none().child(pic);
    let body = if wide {
        div().flex().items_start().gap(px(20.)).child(pic).child(info_col)
    } else {
        div().flex().flex_col().gap(px(14.)).child(pic).child(info_col)
    };
    Some(card_box().mb(px(14.)).p(px(16.)).border_color(theme::accent_alpha(0.6)).child(body))
}

// ---- Get more themes -------------------------------------------------------

/// Opens Get more themes: the copy kept shows at once, then the list is read
/// from the network.
pub(super) fn open_online(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    let Some(s) = d.console_mode.as_mut() else { return };
    s.view = View::Online;
    s.theme.notice = None;
    if s.online.lists.is_none() {
        s.online.lists = Some(ConsoleLists::new(own_list(), heronite_metadata::http::Http::default()));
    }
    let first = s.online.copy.is_none();
    cx.notify();
    if first {
        read_list(d, false, cx);
    }
    read_list(d, true, cx);
}

/// Reads the list: the copy kept, or (`network`) from the network.
fn read_list(d: &mut SettingsPage, network: bool, cx: &mut Context<SettingsPage>) {
    let Some(s) = d.console_mode.as_mut() else { return };
    let Some(lists) = s.online.lists.clone() else { return };
    if network {
        if s.online.reading {
            return;
        }
        s.online.reading = true;
    }
    let data = d.ctx.data_paths.clone();
    cx.spawn(async move |this, cx| {
        let copy = cx
            .background_spawn(async move {
                if network {
                    lists.refresh(&data)
                } else {
                    lists.cached(&data)
                }
            })
            .await;
        this.update(cx, |d, cx| {
            if let Some(s) = d.console_mode.as_mut() {
                if network {
                    s.online.reading = false;
                }
                // The copy kept never replaces what the network gave.
                if network || s.online.copy.as_ref().is_none_or(|c| c.read_at.is_none()) {
                    s.online.copy = Some(copy);
                }
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Fetches the preview of `entry` unless it is fetched, being fetched, or failed.
fn want_preview(d: &mut SettingsPage, entry: &ConsoleIndexEntry, cx: &mut Context<SettingsPage>) {
    let Some(s) = d.console_mode.as_mut() else { return };
    let key = preview_key(entry);
    let o = &mut s.online;
    if o.previews.contains_key(&key) || o.loading.contains(&key) || o.failed.contains(&key) {
        return;
    }
    let Some(lists) = o.lists.clone() else { return };
    o.loading.insert(key.clone());
    let (data, entry) = (d.ctx.data_paths.clone(), entry.clone());
    cx.spawn(async move |this, cx| {
        let res = cx.background_spawn(async move { lists.load_preview(&data, &entry) }).await;
        this.update(cx, |d, cx| {
            if let Some(s) = d.console_mode.as_mut() {
                s.online.loading.remove(&key);
                match res {
                    Ok(path) => {
                        s.online.previews.insert(key, path);
                    }
                    Err(e) => {
                        log::info!("console theme preview: {e}");
                        s.online.failed.insert(key);
                    }
                }
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Downloads and checks the package of `entry`, then shows it to install.
fn prepare(d: &mut SettingsPage, entry: ConsoleIndexEntry, cx: &mut Context<SettingsPage>) {
    let Some(s) = d.console_mode.as_mut() else { return };
    if s.online.preparing.is_some() {
        return;
    }
    let Some(lists) = s.online.lists.clone() else { return };
    s.online.preparing = Some(entry.id.clone());
    s.online.error = None;
    let (app, data) = (d.ctx.app.clone(), d.ctx.data_paths.clone());
    let id = entry.id.clone();
    cx.notify();
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn(async move {
                let p = lists.prepare(&data, &entry)?;
                let preview = cache_preview(&app, &p.package);
                Ok::<_, ThemeError>((p, preview))
            })
            .await;
        this.update(cx, |d, cx| {
            let Some(s) = d.console_mode.as_mut() else { return };
            s.online.preparing = None;
            match res {
                Ok((p, preview)) => {
                    s.installing =
                        Some(Installing { info: p.info.clone(), source: Source::List(Arc::new(p)), preview, busy: None, error: None });
                    s.importing = None;
                }
                Err(e) => s.online.error = Some((id, error_text(&e))),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// How an entry stands with what is installed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Offer {
    New,
    Update,
    Installed,
    InUse,
    /// Made for a newer Heronite.
    Unsupported,
}

fn offer_of(entry: &ConsoleIndexEntry, installed: &[theme_rows::InstalledLook], based_on: &str) -> Offer {
    if !entry.supported() {
        return Offer::Unsupported;
    }
    let Some(look) = installed.iter().find(|l| l.theme.id == entry.id) else { return Offer::New };
    match semver::Version::parse(&look.version) {
        Ok(have) if have >= entry.version => {
            if based_on == theme_rows::package_key(look) {
                Offer::InUse
            } else {
                Offer::Installed
            }
        }
        _ => Offer::Update,
    }
}

/// Get more themes: the list's console themes as cards, each with its
/// picture, who made it, where its code is, and Install / Update / Use.
pub(super) fn render_online(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> Div {
    let Some(st) = Status::of(d) else { return div() };
    let col_w = column_width(window);
    let Some(s) = d.console_mode.as_ref() else { return div() };
    let o = &s.online;
    let (copy, reading, preparing, entry_error) = (o.copy.clone(), o.reading, o.preparing.clone(), o.error.clone());
    let installed = s.theme.data.installed.clone();
    let list = o.lists.as_ref().map(|l| l.list.clone()).unwrap_or_default();

    let back = icon_button_sm("cm-online-back", ButtonKind::Ghost, Icon::ChevronLeft, tr!("Console mode"), true, {
        let entity = cx.entity().downgrade();
        move |_, _, cx| {
            entity
                .update(cx, |d, cx| {
                    if let Some(s) = d.console_mode.as_mut() {
                        s.view = View::Home;
                        s.online.error = None;
                        s.reveal = true;
                    }
                    cx.notify();
                })
                .ok();
        }
    });
    let refresh = icon_button_sm("cm-online-refresh", ButtonKind::Ghost, Icon::Refresh, tr!("Refresh"), !reading, {
        let entity = cx.entity().downgrade();
        move |_, _, cx| {
            entity.update(cx, |d, cx| read_list(d, true, cx)).ok();
        }
    });
    let from_file = icon_button_sm("cm-online-file", ButtonKind::Ghost, Icon::Download, tr!("Install from a file…"), true, {
        let entity = cx.entity().downgrade();
        move |_, _, cx| {
            entity.update(cx, |_, cx| choose(cx)).ok();
        }
    });
    let head =
        div().flex().flex_wrap().items_center().gap(px(10.)).pb(px(4.)).child(back).child(div().flex_1()).child(from_file).child(refresh);
    let origin = list_origin(&list);
    let list_name = match &origin {
        Origin::Local(_) if is_checkout(&list) => tr!("This copy of the repository").to_string(),
        Origin::Local(_) => tr!("A list on this computer").to_string(),
        Origin::Heronite => tr!("The Heronite list").to_string(),
        _ => heronite_themes::lists::host_of(&list),
    };
    let intro = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(6.))
        .pb(px(12.))
        .child(
            div()
                .font_family(theme::font_heading())
                .font_weight(theme::W_BOLD)
                .text_size(px(20.))
                .text_color(theme::text_primary())
                .child(tr!("Get more console themes")),
        )
        .child(meta_text(tr!("Themes others made for console mode. A theme only changes how console mode looks: nothing in it runs.")))
        .child(meta_text(format!("{list_name} · {}", words::guarantee(&origin))))
        .child(
            div()
                .id("cm-online-share")
                .flex()
                .items_center()
                .gap(px(4.))
                .pt(px(2.))
                .text_size(px(12.5))
                .text_color(theme::readable(theme::accent()))
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .on_click(|_, _, _| crate::ui::open_external(SHARE_GUIDE))
                .child(tr!("Made one? How to share it here"))
                .child(icon(Icon::OpenInNew, px(12.), theme::readable(theme::accent()))),
        );

    let mut body = div().flex().flex_col().child(head).child(intro);
    if let Some(card) = render_installing(d, &st, col_w, window, cx) {
        body = body.child(card);
    }
    let status = match &copy {
        None => Some(meta_text(tr!("Reading the list\u{2026}"))),
        Some(c) => c.error.as_ref().map(|e| {
            let text = match words::list_detail(e) {
                Some(detail) => format!("{}\n{detail}", words::list_error(e)),
                None => words::list_error(e),
            };
            let text = if c.index.is_some() { tr!("{error} The copy read before is shown.", error = text) } else { text };
            div().px(px(6.)).pb(px(10.)).text_size(px(12.5)).text_color(theme::danger_text()).child(text)
        }),
    };
    body = body.children(status);
    let entries = copy.and_then(|c| c.index).map(|i| i.entries).unwrap_or_default();
    if entries.is_empty() {
        if !reading && d.console_mode.as_ref().is_some_and(|s| s.online.copy.as_ref().is_some_and(|c| c.index.is_some())) {
            body = body.child(card_box().p(px(16.)).child(meta_text(tr!("There are no console themes in the list yet."))));
        }
        return body;
    }
    let per_row = if col_w >= 760. { 3. } else { 2. };
    let card_w = ((col_w - (per_row - 1.) * 12.) / per_row).floor();
    let mut grid = div().flex().flex_wrap().gap(px(12.));
    for e in entries {
        want_preview(d, &e, cx);
        let offer = offer_of(&e, &installed, &st.based_on);
        let path = d.console_mode.as_ref().and_then(|s| s.online.previews.get(&preview_key(&e)).cloned());
        let pic = picture(d, path.as_deref(), card_w - 12., window);
        let busy = preparing.as_deref() == Some(e.id.as_str());
        let err = entry_error.as_ref().filter(|(id, _)| *id == e.id).map(|(_, m)| m.clone());
        grid = grid.child(entry_card(e, offer, busy, preparing.is_some(), err, pic, card_w, cx));
    }
    body.child(grid)
}

#[allow(clippy::too_many_arguments)]
fn entry_card(
    e: ConsoleIndexEntry,
    offer: Offer,
    busy: bool,
    any_busy: bool,
    error: Option<String>,
    pic: Div,
    w: f32,
    cx: &mut Context<SettingsPage>,
) -> Stateful<Div> {
    let layouts = e
        .layouts
        .iter()
        .filter_map(|l| heronite_data::console_theme::Layout::parse(l))
        .map(|l| tr(theme_rows::layout_name(l)).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let meta = [Some(tr!("by {author}", author = e.author.clone())), Some(tr!("version {version}", version = e.version.to_string()))]
        .into_iter()
        .flatten()
        .chain((!layouts.is_empty()).then_some(layouts))
        .collect::<Vec<_>>()
        .join(" · ");
    let badge = match offer {
        Offer::InUse => Some(pill(tr!("In use"), true)),
        Offer::Installed => Some(pill(tr!("Installed"), false)),
        Offer::Update => Some(pill(tr!("Update"), true)),
        _ => None,
    };
    let id = e.id.clone();
    let action: AnyElement = match offer {
        Offer::Unsupported => meta_text(tr!("It was made for a newer Heronite. Update Heronite to use it.")).into_any_element(),
        _ if busy => meta_text(tr!("Downloading\u{2026}")).into_any_element(),
        Offer::New | Offer::Update => {
            let label = if offer == Offer::Update { tr!("Update") } else { tr!("Install") };
            let entry = e.clone();
            button_sm(SharedString::from(format!("cm-online-{id}-install")), ButtonKind::Primary, label)
                .when(any_busy, |b| b.opacity(0.5))
                .on_click(cx.listener(move |d, _, _, cx| prepare(d, entry.clone(), cx)))
                .into_any_element()
        }
        Offer::Installed => {
            let key = format!("{PACKAGE}{id}");
            button_sm(SharedString::from(format!("cm-online-{id}-use")), ButtonKind::Glass, tr!("Use it"))
                .on_click(cx.listener(move |d, _, _, cx| pick(d, &key, cx)))
                .into_any_element()
        }
        Offer::InUse => div().into_any_element(),
    };
    let link = e
        .repo
        .clone()
        .or_else(|| e.homepage.clone())
        .map(|url| crate::ui::source_link(SharedString::from(format!("cm-online-{id}-repo")), &url));
    div()
        .id(SharedString::from(format!("cm-online-{id}")))
        .flex()
        .flex_col()
        .gap(px(8.))
        .w(px(w))
        .flex_none()
        .p(px(6.))
        .pb(px(12.))
        .rounded(px(theme::R_TILE))
        .border_1()
        .border_color(if offer == Offer::InUse { theme::accent().into() } else { theme::card_border() })
        .bg(if offer == Offer::InUse { theme::accent_tint() } else { theme::card_fill() })
        .child(pic)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(theme::font_heading())
                                .font_weight(theme::W_BOLD)
                                .text_size(px(14.))
                                .text_color(theme::text_primary())
                                .child(e.name.clone()),
                        )
                        .children(badge),
                )
                .child(div().text_size(px(11.5)).text_color(theme::text_dim()).truncate().child(meta))
                .when(!e.description.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(theme::text_muted())
                            .line_clamp(3)
                            .child(e.description.clone()),
                    )
                })
                .children(error.map(|m| div().text_size(px(12.)).line_height(px(16.)).text_color(theme::danger_text()).child(m)))
                .child(
                    div().flex().items_end().justify_between().gap(px(10.)).pt(px(4.)).child(div().min_w_0().children(link)).child(action),
                ),
        )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use heronite_data::console_theme::presets;
    use heronite_themes::console::{ConsoleIndexEntry, HERONITE_CONSOLE_THEMES_LIST};
    use heronite_themes::lists::Origin;

    use super::{list_origin, offer_of, theme_rows, Offer};

    fn entry(id: &str, version: &str, format: u32) -> ConsoleIndexEntry {
        let file = heronite_themes::lists::IndexFile { url: "https://example.org/x".into(), sha256: "0".repeat(64), size: 1 };
        ConsoleIndexEntry {
            id: id.into(),
            name: id.into(),
            version: semver::Version::parse(version).unwrap(),
            format,
            author: "Me".into(),
            license: None,
            homepage: None,
            repo: None,
            description: String::new(),
            tags: Vec::new(),
            layouts: Vec::new(),
            preview: file.clone(),
            package: file,
        }
    }

    fn look(id: &str, version: &str) -> theme_rows::InstalledLook {
        let mut theme = presets::default_theme();
        theme.id = id.into();
        theme_rows::InstalledLook {
            theme,
            version: version.into(),
            dir: PathBuf::from("/x"),
            preview: PathBuf::from("/x/preview.webp"),
            list: None,
        }
    }

    #[test]
    fn an_entry_says_how_it_stands_with_what_is_installed() {
        let installed = [look("night", "1.0.0"), look("dawn", "2.0.0")];
        assert_eq!(offer_of(&entry("new-one", "1.0.0", 1), &installed, ""), Offer::New);
        assert_eq!(offer_of(&entry("night", "1.1.0", 1), &installed, ""), Offer::Update);
        assert_eq!(offer_of(&entry("night", "1.0.0", 1), &installed, ""), Offer::Installed);
        assert_eq!(offer_of(&entry("dawn", "2.0.0", 1), &installed, "package:dawn"), Offer::InUse);
        assert_eq!(offer_of(&entry("later", "1.0.0", 999), &installed, ""), Offer::Unsupported);
    }

    #[test]
    fn only_the_heronite_address_is_the_heronite_list() {
        assert_eq!(list_origin(HERONITE_CONSOLE_THEMES_LIST), Origin::Heronite);
        assert!(matches!(list_origin("https://example.org/index.json"), Origin::List(_)));
        assert!(matches!(list_origin("/home/me/index.json"), Origin::Local(_)));
    }
}
