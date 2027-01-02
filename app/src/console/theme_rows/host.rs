use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;
use heronite_data::console_theme::{store, ConsolePrefs, ConsoleTheme, MusicPlaylist};
use heronite_data::paths::{AppPaths, DataPaths};
use heronite_i18n::tr;

use super::{activate, export_name, movable, removable, run, Arg, Command, Ctx, Data, Step, StoreOp};
use crate::console::browser::PickKind;
use crate::console::list::{Outcome, Row, Value};
use crate::console::{hint, sound, themes, Btn, Hint, Pad};

/// What a view that shows the theme rows keeps.
pub struct ThemeState {
    pub prefs: ConsolePrefs,
    pub data: Data,
    /// The last result worth telling: `(text, is an error)`.
    pub notice: Option<(String, bool)>,
    /// ↑ ↓ move the focused row (after X).
    pub moving: bool,
    /// The theme before each change, for Undo (the latest last), and the ones undone, for Redo.
    pub undo: Vec<(ConsoleTheme, Option<usize>)>,
    pub redo: Vec<(ConsoleTheme, Option<usize>)>,
    /// The option changed last: more changes of the same number or colour (a drag) make one step of Undo.
    pub(super) last_change: Option<String>,
}

const UNDO_MAX: usize = 100;

impl ThemeState {
    /// Reads `console.json` (once per run); the saved themes come with [`load_saved`].
    pub fn new(app: &AppPaths) -> Self {
        Self {
            prefs: themes::prefs(app),
            data: Data::default(),
            notice: None,
            moving: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_change: None,
        }
    }

    pub fn ctx(&self) -> Ctx<'_> {
        Ctx { prefs: &self.prefs, data: &self.data }
    }

    pub fn set_error(&mut self, e: impl std::fmt::Display) {
        self.notice = Some((format!("{e:#}"), true));
    }
}

pub trait Host: Sized + 'static {
    fn app(&self) -> AppPaths;
    fn data(&self) -> DataPaths;
    /// `None` when the view is not showing the options any more (a job of the theme store may finish after it closed).
    fn theme_state(&mut self) -> Option<&mut ThemeState>;
    /// Keep the screen behind the editor on the tab whose shelves are changing.
    fn preview_shelves(&mut self);
    fn open_osk(
        &mut self,
        title: &str,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    );
    fn open_browser(
        &mut self,
        title: &str,
        kind: PickKind,
        start: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        picked: impl Fn(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
    );
    fn open_playlist(
        &mut self,
        title: String,
        playlist: MusicPlaylist,
        window: &mut Window,
        cx: &mut Context<Self>,
        changed: impl Fn(&mut Self, MusicPlaylist, &mut Context<Self>) + 'static,
    );
    /// A sheet of action rows; `chosen` gets the id of the one activated.
    fn open_sheet(
        &mut self,
        title: &str,
        message: Option<String>,
        rows: Vec<Row>,
        window: &mut Window,
        cx: &mut Context<Self>,
        chosen: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static,
    );
    /// `openIn` or `autoConsole` changed: the running app follows (the controller watcher starts or stops now, not at the next start).
    fn start_options_changed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}
}

/// Reads the saved and the installed themes off the UI thread.
pub fn load_saved<H: Host>(h: &mut H, cx: &mut Context<H>) {
    let (app, data) = (h.app(), h.data());
    cx.spawn(async move |this, cx| {
        let (list, installed) =
            cx.background_spawn(async move { (store::list(&app), heronite_themes::console::installed_looks(&data)) }).await;
        this.update(cx, |h, cx| {
            if let Some(st) = h.theme_state() {
                st.data.saved = list;
                st.data.installed = installed;
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Applies `cmd` through `themes::update` (the screen behind follows at once); whether anything changed.
pub fn change<H: Host>(h: &mut H, cmd: &Command, cx: &mut Context<H>) -> bool {
    let app = h.app();
    let Some(st) = h.theme_state() else { return false };
    if let ("shelf.target", Arg::Value(Value::Choice { index, .. })) = (cmd.id.as_str(), &cmd.arg) {
        st.data.shelf_tab = index.checked_sub(1).and_then(|n| super::shelves::targets(&st.prefs.theme).nth(n));
        st.end_step();
        h.preview_shelves();
        cx.notify();
        return true;
    }
    let mut probe = st.prefs.clone();
    if !run(&mut probe, cmd, &st.data) {
        return false;
    }
    let before = st.prefs.theme.clone();
    st.prefs = match cmd.id.as_str() {
        "startup.open_in" => {
            crate::console::startup::set_open_in(&app, probe.open_in);
            themes::prefs(&app)
        }
        "startup.fullscreen" => {
            crate::console::startup::set_fullscreen(&app, probe.fullscreen);
            themes::prefs(&app)
        }
        "startup.auto_console" => {
            crate::console::startup::set_auto_console(&app, probe.auto_console);
            crate::console::summon::options_changed(cx);
            themes::prefs(&app)
        }
        "startup.console_button" => {
            crate::console::startup::set_console_button(&app, probe.console_button);
            crate::console::summon::options_changed(cx);
            themes::prefs(&app)
        }
        // These preferences stay with the machine, outside the theme's Undo history.
        id if id.starts_with("music.") => themes::update_music(&app, |music| *music = probe.music),
        "interface.audio_output_button" => themes::update(&app, |p| p.audio_output_button = probe.audio_output_button),
        "controls.glyphs" | "controls.confirm" => themes::update(&app, |p| p.controller = probe.controller),
        _ => {
            st.remember(cmd);
            let data = &st.data;
            themes::update(&app, |p| {
                run(p, cmd, data);
            })
        }
    };
    let target = st.data.shelf_tab;
    st.data.shelf_tab = super::tabs::shelf_target(target, &cmd.id);
    st.notice = None;
    preview_sound(&app, &cmd.id, &st.prefs.theme);
    let after = st.prefs.theme.clone();
    if target != st.data.shelf_tab || cmd.id.starts_with("shelf.") {
        h.preview_shelves();
    }
    covers_notice(&before, &after, cx);
    cx.notify();
    true
}

/// A sound option changed (and sounds are on): plays a sound the way the options now make it, so the choice is heard when it is made.
fn preview_sound(app: &AppPaths, id: &str, theme: &ConsoleTheme) {
    let c = &theme.controls;
    if !c.sounds || !id.starts_with("controls.sound") {
        return;
    }
    let sound = if id == "controls.sound_volume" { sound::Sound::Move } else { sound::Sound::Confirm };
    sound::preview(&app.cache, sound, sound::Settings::of(c));
}

/// The theme now draws a cover family the one before did not: the line under the rows says how many games lack it, or that their download started (console mode's idiom of the Cover aspect notice).
fn covers_notice<H: Host>(before: &ConsoleTheme, after: &ConsoleTheme, cx: &mut Context<H>) {
    use crate::dialogs::covers::words;
    use crate::dialogs::metadata_update::hub::{hub, HubGlobal};
    use heronite_data::cover_family::{console_families, CoverFamily};
    let old = console_families(before);
    let Some(family) = console_families(after).into_iter().find(|f| *f != CoverFamily::Tall && !old.contains(f)) else { return };
    if !cx.has_global::<HubGlobal>() {
        return;
    }
    let service = hub(cx).read(cx).service.clone();
    cx.spawn(async move |this, cx| {
        let read =
            cx.background_spawn(async move { (service.family_lack(family, None), service.metadata_settings().fill_cover_families) }).await;
        let (Some(lack), fill) = read else { return };
        let n = lack.games.len();
        if n == 0 {
            return;
        }
        this.update(cx, |h, cx| {
            // The user may have changed the shape or fit while the count was loading.
            let Some(st) = h.theme_state() else { return };
            if !console_families(&st.prefs.theme).contains(&family) {
                return;
            }
            let whole = st.prefs.theme.tiles.whole_covers();
            let text = match (lack.can_download, fill) {
                (true, true) => words::downloading(family, n),
                (true, false) => format!("{} {}", words::lacking(family, n, whole), tr!("Download them in Settings \u{2192} Metadata.")),
                (false, _) => format!("{} {}", words::lacking(family, n, whole), words::no_source(family)),
            };
            st.notice = Some((text, false));
            cx.notify();
        })
        .ok();
    })
    .detach();
}

impl ThemeState {
    /// Empties Undo and Redo (another theme is in use, or it was saved).
    pub fn forget_steps(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.last_change = None;
    }

    /// The next change is a step of its own, even of the option changed last (a ↺ after a drag).
    pub fn end_step(&mut self) {
        self.last_change = None;
    }

    /// Keeps the theme as it is before `cmd` changes it, for Undo.
    fn remember(&mut self, cmd: &Command) {
        if matches!(cmd.id.as_str(), "theme.use" | "theme.reset") {
            self.forget_steps();
            return;
        }
        let drag = matches!(cmd.arg, Arg::Text(_) | Arg::Value(crate::console::list::Value::Number { .. }));
        let same = drag && self.last_change.as_deref() == Some(cmd.id.as_str());
        self.last_change = Some(cmd.id.clone());
        if same {
            return;
        }
        self.undo.push((self.prefs.theme.clone(), self.data.shelf_tab));
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
}

/// Puts back the theme as it was before the last change (`back`), or the change undone last.
pub fn undo<H: Host>(h: &mut H, back: bool, cx: &mut Context<H>) {
    let app = h.app();
    let Some(st) = h.theme_state() else { return };
    let (from, to) = if back { (&mut st.undo, &mut st.redo) } else { (&mut st.redo, &mut st.undo) };
    let Some((mut theme, target)) = from.pop() else { return };
    // The id says which saved theme Save writes: it stays the current one.
    theme.id = st.prefs.theme.id.clone();
    to.push((st.prefs.theme.clone(), st.data.shelf_tab));
    let follow = st.data.shelf_tab != target || super::shelves::rows_changed(&st.prefs.theme, &theme, target);
    st.data.shelf_tab = target;
    st.last_change = None;
    st.prefs = themes::update(&app, |p| p.theme = theme);
    st.notice = None;
    if follow {
        h.preview_shelves();
    }
    cx.notify();
}

/// What came out of a row list: a changed value or an activated row.
pub fn on_outcome<H: Host>(h: &mut H, outcome: Outcome, window: &mut Window, cx: &mut Context<H>) {
    match outcome {
        Outcome::Changed(id, value) => {
            if change(h, &Command::changed(&id, value), cx) && id.starts_with("startup.") {
                h.start_options_changed(window, cx);
            }
        }
        Outcome::Activate(id) if id.as_ref() == "music.setup" => setup_music(h, cx),
        Outcome::Activate(id) if id.as_ref() == "music.playlist" => {
            let playlist = themes::read(&h.app(), |p| p.music.menu.clone());
            h.open_playlist(tr!("Menu playlist").into(), playlist, window, cx, |h, playlist, cx| {
                update_menu_playlist(h, |p| *p = playlist, cx);
            });
        }
        Outcome::Activate(id) => {
            let Some(step) = h.theme_state().map(|st| activate(&id, &st.ctx())) else { return };
            do_step(h, step, window, cx);
        }
        _ => {}
    }
}

// One setup job at a time, even if the user closes and reopens Customize.
static MUSIC_SETUP: AtomicBool = AtomicBool::new(false);

pub(super) fn music_setup_busy() -> bool {
    MUSIC_SETUP.load(Ordering::Relaxed)
}

pub(super) fn music_setup_row(known: Option<bool>, busy: bool, download: bool) -> Option<Row> {
    if known == Some(true) && !busy {
        return None;
    }
    let label = if busy && known == Some(false) && download {
        tr!("Installing ffmpeg")
    } else if busy {
        tr!("Checking…")
    } else if known == Some(false) && download {
        tr!("Install ffmpeg")
    } else {
        tr!("Check again")
    };
    let desc = if !download {
        tr!("Install ffmpeg from your system's packages and check again, or turn the setting off.")
    } else {
        tr!("Music requires FFmpeg with audio output.")
    };
    Some(Row::action("music.setup", label).icon(crate::icons::Icon::MusicNote).desc(desc).enabled(!busy))
}

/// The user explicitly requests a check, or an install after a failed check.
fn setup_music<H: Host>(h: &mut H, cx: &mut Context<H>) {
    if MUSIC_SETUP.swap(true, Ordering::AcqRel) {
        return;
    }
    let paths = h.data();
    let install = heronite_media::stream::sound_known() == Some(false) && heronite_launch::ffmpeg_install::can_download();
    cx.spawn(async move |this, cx| {
        let result = cx
            .background_spawn(async move {
                let result = if install {
                    heronite_launch::ffmpeg_install::ensure(
                        &paths,
                        &[heronite_data::ffmpeg::Tool::Ffmpeg],
                        &heronite_launch::net::SystemNet,
                        &|| false,
                    )
                } else {
                    Ok(())
                };
                let ready = heronite_media::stream::refresh_sound_support();
                result.and_then(|()| if ready { Ok(()) } else { Err(tr!("Music requires FFmpeg with audio output.").to_owned()) })
            })
            .await;
        MUSIC_SETUP.store(false, Ordering::Release);
        this.update(cx, |h, cx| {
            if let Some(st) = h.theme_state() {
                st.notice = Some(match result {
                    Ok(()) => (tr!("Done").into(), false),
                    Err(e) => (e, true),
                });
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
    cx.notify();
}

/// Updates the menu playlist without changing the selected theme.
pub fn update_menu_playlist<H: Host>(h: &mut H, change: impl FnOnce(&mut MusicPlaylist), cx: &mut Context<H>) {
    let next = themes::update_music(&h.app(), |m| change(&mut m.menu));
    if let Some(st) = h.theme_state() {
        st.prefs = next;
    }
    cx.notify();
}

fn do_step<H: Host>(h: &mut H, step: Step, window: &mut Window, cx: &mut Context<H>) {
    match step {
        Step::Nothing => {}
        Step::Run(cmd) => {
            change(h, &cmd, cx);
        }
        Step::Store(op) => store_op(h, op, window, cx),
        Step::Text { id, title, initial } => {
            h.open_osk(&title, &initial, window, cx, move |h, text, window, cx| text_done(h, &id, text, window, cx));
        }
        Step::File { id, title, start } => {
            h.open_browser(
                &title,
                PickKind::File(vec!["png".into(), "jpg".into(), "jpeg".into(), "webp".into()]),
                start,
                window,
                cx,
                move |h, path, _, cx| {
                    change(h, &Command::new(id.clone(), Arg::Text(path.display().to_string())), cx);
                },
            );
        }
        Step::Pick { id, title, rows } => {
            h.open_sheet(&title, None, rows, window, cx, move |h, picked, _, cx| {
                change(h, &Command::new(id.clone(), Arg::Pick(picked.to_string())), cx);
            });
        }
        Step::Confirm { title, message, yes, then } => {
            let rows = vec![Row::action("no", tr!("Cancel")), Row::action("yes", yes).danger()];
            h.open_sheet(&title, Some(message), rows, window, cx, move |h, picked, window, cx| {
                if picked == "yes" {
                    store_op(h, then.clone(), window, cx);
                }
            });
        }
    }
}

/// A text typed for the row `id`.
pub fn text_done<H: Host>(h: &mut H, id: &str, text: String, window: &mut Window, cx: &mut Context<H>) {
    match id {
        "theme.save-as" => {
            let name = text.trim().to_string();
            if !name.is_empty() {
                store_op(
                    h,
                    StoreOp::SaveAs { name, author: String::new(), description: String::new(), version: String::new() },
                    window,
                    cx,
                );
            }
        }
        "theme.rename" => {
            let name = text.trim().to_string();
            if !name.is_empty() {
                store_op(h, StoreOp::Rename(name), window, cx);
            }
        }
        _ => {
            let colour = id.starts_with("colors.") || id == "interface.accent_hex";
            if colour && super::normalize_colour(&text).is_none() {
                if let Some(st) = h.theme_state() {
                    st.notice = Some((tr!("That is not a colour: write it as #rrggbb.").into(), true));
                }
                cx.notify();
                return;
            }
            change(h, &Command::new(id, Arg::Text(text)), cx);
        }
    }
}

fn fail<H: Host>(h: &mut H, e: anyhow::Error, cx: &mut Context<H>) {
    if let Some(st) = h.theme_state() {
        st.set_error(e);
    }
    cx.notify();
}

/// Makes `theme` the one in use, based on itself, and refreshes the list.
fn adopt<H: Host>(h: &mut H, theme: ConsoleTheme, list: Vec<ConsoleTheme>, note: String, cx: &mut Context<H>) {
    let app = h.app();
    let id = theme.id.clone();
    let next = themes::apply(&app, theme, Some(&id));
    if let Some(st) = h.theme_state() {
        if st.prefs.theme.tabs != next.theme.tabs {
            st.data.shelf_tab = None;
        }
        st.prefs = next;
        st.data.saved = list;
        st.notice = Some((note, false));
        // A step from before would bring back another theme's id or picture.
        st.forget_steps();
    }
    cx.notify();
}

/// Runs a theme operation off the UI thread; errors become the notice.
pub fn store_op<H: Host>(h: &mut H, op: StoreOp, window: &mut Window, cx: &mut Context<H>) {
    let app = h.app();
    let Some(current) = h.theme_state().map(|st| st.prefs.theme.clone()) else { return };
    match op {
        StoreOp::Save => save_job(h, app, current.clone(), current, tr!("Saved.").into(), cx),
        StoreOp::SaveAs { name, author, description, version } => {
            let mut t = current.clone();
            t.name = name;
            t.author = author;
            t.description = description;
            t.version = if version.is_empty() { "1".into() } else { version };
            t.id.clear();
            save_job(h, app, current, t, tr!("Saved as a new theme.").into(), cx);
        }
        StoreOp::Rename(name) => rename_job(h, app, name, cx),
        StoreOp::SaveDetails { name, author } => {
            let mut t = current.clone();
            t.name = name;
            t.author = author;
            save_job(h, app, current, t, tr!("Saved.").into(), cx);
        }
        StoreOp::Delete => {
            let id = h.theme_state().map(|st| st.prefs.based_on.clone()).unwrap_or_default();
            delete_job(h, app, id, cx);
        }
        StoreOp::DeleteSaved(id) => delete_job(h, app, id, cx),
        StoreOp::Export => export(h, current, window, cx),
        StoreOp::Import => import(h, window, cx),
    }
}

/// Deletes the saved theme `id`; the theme in use stops being based on it (it stays on screen, as "Customised").
fn delete_job<H: Host>(_h: &mut H, app: AppPaths, id: String, cx: &mut Context<H>) {
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn({
                let (app, id) = (app.clone(), id.clone());
                async move { store::delete(&app, &id).map(|()| store::list(&app)) }
            })
            .await;
        this.update(cx, |h, cx| match res {
            Ok(list) => {
                let app = h.app();
                let in_use = h.theme_state().is_some_and(|st| st.prefs.based_on == id);
                let prefs = in_use.then(|| themes::update(&app, |p| p.based_on.clear()));
                if let Some(st) = h.theme_state() {
                    st.data.saved = list;
                    if let Some(p) = prefs {
                        st.prefs = p;
                        st.forget_steps();
                    }
                    st.notice = Some((tr!("Deleted.").into(), false));
                }
                cx.notify();
            }
            Err(e) => {
                fail(h, e, cx);
            }
        })
        .ok();
    })
    .detach();
}

/// Renames the saved theme in use on disk and in use, leaving its other unsaved changes as they are.
fn rename_job<H: Host>(h: &mut H, app: AppPaths, name: String, cx: &mut Context<H>) {
    let Some(saved) = h.theme_state().and_then(|st| super::based_on_saved(&st.prefs, &st.data.saved).cloned()) else { return };
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn({
                let app = app.clone();
                async move {
                    let mut t = saved;
                    t.name = name;
                    store::save(&app, &t).map(|t| (t, store::list(&app)))
                }
            })
            .await;
        this.update(cx, |h, cx| match res {
            Ok((t, list)) => {
                let prefs = themes::update(&app, |p| p.theme.name = t.name.clone());
                if let Some(st) = h.theme_state() {
                    st.prefs = prefs;
                    st.data.saved = list;
                    st.notice = Some((tr!("Renamed.").into(), false));
                }
                cx.notify();
            }
            Err(e) => fail(h, e, cx),
        })
        .ok();
    })
    .detach();
}

/// Saves `theme` (made from `start`, the theme in use when the save began) and makes it the one in use.
fn save_job<H: Host>(_h: &mut H, app: AppPaths, start: ConsoleTheme, theme: ConsoleTheme, done: String, cx: &mut Context<H>) {
    cx.spawn(async move |this, cx| {
        let res = cx.background_spawn(async move { store::save(&app, &theme).map(|t| (t, store::list(&app))) }).await;
        this.update(cx, |h, cx| match res {
            Ok((t, list)) if h.theme_state().is_none_or(|st| st.prefs.theme == start) => adopt(h, t, list, done, cx),
            Ok((t, list)) => {
                let app = h.app();
                let next = themes::update(&app, |p| {
                    if p.theme.background.image == start.background.image {
                        p.theme.background.image = t.background.image.clone();
                    }
                    p.theme.id = t.id.clone();
                    p.theme.name = t.name.clone();
                    p.theme.author = t.author.clone();
                    p.theme.description = t.description.clone();
                    p.theme.version = t.version.clone();
                    p.based_on = t.id.clone();
                });
                if let Some(st) = h.theme_state() {
                    st.prefs = next;
                    st.data.saved = list;
                    st.notice = Some((done, false));
                    st.forget_steps();
                }
                cx.notify();
            }
            Err(e) => {
                fail(h, e, cx);
            }
        })
        .ok();
    })
    .detach();
}

fn downloads() -> PathBuf {
    dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."))
}

fn write_export<H: Host>(h: &mut H, theme: &ConsoleTheme, to: &Path, cx: &mut Context<H>) {
    let Some(st) = h.theme_state() else { return };
    st.notice = Some(match store::export(theme, to) {
        Ok(()) => (tr!("Exported to {path}", path = to.display()), false),
        Err(e) => (format!("{e:#}"), true),
    });
    cx.notify();
}

fn export<H: Host>(h: &mut H, theme: ConsoleTheme, window: &mut Window, cx: &mut Context<H>) {
    let name = export_name(&theme);
    if crate::console::active() {
        h.open_browser(tr!("Export to this folder (X)"), PickKind::Folder, Some(downloads()), window, cx, move |h, dir, _, cx| {
            write_export(h, &theme, &dir.join(&name), cx);
        });
        return;
    }
    let rx = cx.prompt_for_new_path(&downloads(), Some(&name));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(path))) = rx.await else { return };
        this.update(cx, |h, cx| write_export(h, &theme, &path, cx)).ok();
    })
    .detach();
}

fn import<H: Host>(h: &mut H, window: &mut Window, cx: &mut Context<H>) {
    if crate::console::active() {
        h.open_browser(tr!("Import a theme"), PickKind::File(vec!["json".into()]), Some(downloads()), window, cx, |h, path, _, cx| {
            import_from(h, path, cx);
        });
        return;
    }
    let rx =
        cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr!("Select").into()) });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        this.update(cx, |h, cx| import_from(h, path, cx)).ok();
    })
    .detach();
}

fn import_from<H: Host>(h: &mut H, path: PathBuf, cx: &mut Context<H>) {
    let app = h.app();
    cx.spawn(async move |this, cx| {
        // A theme that is already saved keeps its copy: this one gets a new id.
        let res = cx.background_spawn(async move { store::import(&app, &path).map(|t| (t, store::list(&app))) }).await;
        this.update(cx, |h, cx| match res {
            // Unsaved changes on screen are never replaced: the theme waits in the list.
            Ok((t, list)) if h.theme_state().is_some_and(|st| super::is_edited(&st.prefs, &st.data)) => {
                if let Some(st) = h.theme_state() {
                    st.data.saved = list;
                    st.notice = Some((tr!("“{name}” is with your themes.", name = t.name), false));
                }
                cx.notify();
            }
            Ok((t, list)) => adopt(h, t, list, tr!("Imported.").into(), cx),
            Err(e) => {
                fail(h, e, cx);
            }
        })
        .ok();
    })
    .detach();
}

/// How a press that only some rows take went.
pub enum Extra {
    /// Not for this layer: the list handles it.
    Pass,
    Handled,
    /// Apply this; when it changed something, move the focus by the number of rows.
    Run(Command, i32),
    Rename(String),
}

/// X starts moving a shelf or menu item (↑ ↓ move it, A / B / X end), LT removes a shelf.
pub fn extra_pad(st: &mut ThemeState, pad: Pad, focused: Option<&str>) -> Extra {
    if st.moving {
        let Some(id) = focused.filter(|id| movable(id)) else {
            st.moving = false;
            return Extra::Handled;
        };
        return match pad {
            Pad::Up => Extra::Run(Command::new(id, Arg::Move(-1)), -1),
            Pad::Down => Extra::Run(Command::new(id, Arg::Move(1)), 1),
            Pad::A | Pad::B | Pad::X => {
                st.moving = false;
                Extra::Handled
            }
            _ => Extra::Handled,
        };
    }
    match (pad, focused) {
        (Pad::X, Some(id)) if movable(id) => {
            st.moving = true;
            Extra::Handled
        }
        (Pad::RT, Some(id)) if removable(id) => Extra::Rename(id.to_string()),
        (Pad::LT, Some(id)) if removable(id) => Extra::Run(Command::new(id, Arg::Remove), 0),
        _ => Extra::Pass,
    }
}

pub fn extra_hints(st: &ThemeState, focused: Option<&str>) -> Vec<Hint> {
    if st.moving {
        return vec![hint(Btn::A, tr!("Done"))];
    }
    let mut h = Vec::new();
    if let Some(id) = focused {
        if movable(id) {
            h.push(hint(Btn::X, tr!("Move")));
        }
        if removable(id) {
            h.push(hint(Btn::LT, tr!("Remove")));
            h.push(hint(Btn::RT, tr!("Rename")));
        }
    }
    h
}

/// A button of an editor: the action row `id`.
pub fn run_press<H: Host>(h: &mut H, id: &str, cx: &mut Context<H>) {
    change(h, &Command::new(id, Arg::Press), cx);
}

/// A button of an editor: moves the shelf or menu item `id`.
pub fn run_move<H: Host>(h: &mut H, id: &str, dir: i32, cx: &mut Context<H>) {
    change(h, &Command::new(id, Arg::Move(dir)), cx);
}
