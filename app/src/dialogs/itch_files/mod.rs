//! The files of an installed itch.io game: which one Play starts, the other installed ones, and the ones itch.io still has.

mod console;
mod render;

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_itch::files::{self, GameFile, InstalledFile, System};
use heronite_itch::itch_app;

use super::DialogEvent;
use crate::icons::Icon;
use crate::services::downloads::{Downloads, DownloadsEvent};

/// What the Collection does for the dialog.
#[derive(Clone)]
pub struct Actions {
    /// Plays the game with the install of this id (from now on Play starts it).
    pub play: Rc<dyn Fn(String, &mut App)>,
    /// Opens the install dialog on the file of this id.
    pub install: Rc<dyn Fn(i64, &mut App)>,
}

pub struct ItchFilesDialog {
    data_paths: DataPaths,
    svc: Entity<Downloads>,
    app_name: String,
    title: String,
    actions: Actions,
    installed: Vec<InstalledFile>,
    signed_in: bool,
    /// `None` while itch.io is asked.
    available: Option<Result<Vec<GameFile>, String>>,
    load_token: u64,
    /// The install whose removal waits for a yes.
    confirm: Option<String>,
    error: Option<String>,
    scroll: ScrollHandle,
    console_list: crate::console::list::ListNav,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for ItchFilesDialog {}

impl ItchFilesDialog {
    pub fn new(data_paths: DataPaths, app_name: String, title: String, actions: Actions, cx: &mut Context<Self>) -> Self {
        let svc = crate::services::downloads(cx);
        let subs = vec![
            cx.observe(&svc, |_, _, cx| cx.notify()),
            // An install or uninstall that ended changes both lists.
            cx.subscribe(&svc, |this, _, ev: &DownloadsEvent, cx| {
                if matches!(ev, DownloadsEvent::LibraryChanged) {
                    this.load(cx);
                }
            }),
        ];
        let mut this = Self {
            data_paths,
            svc,
            app_name,
            title,
            actions,
            installed: Vec::new(),
            signed_in: false,
            available: None,
            load_token: 0,
            confirm: None,
            error: None,
            scroll: ScrollHandle::new(),
            console_list: Default::default(),
            _subs: subs,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_token += 1;
        let token = self.load_token;
        let (paths, app) = (self.data_paths.clone(), self.app_name.clone());
        cx.spawn(async move |this, cx| {
            let (installed, signed_in) = {
                let (paths, app) = (paths.clone(), app.clone());
                cx.background_spawn(async move { (files::installed(&paths, &app), heronite_itch::user::is_logged_in(&paths)) }).await
            };
            let fetch = this
                .update(cx, |this, cx| {
                    if this.load_token != token {
                        return false;
                    }
                    this.signed_in = signed_in;
                    match installed {
                        Ok(list) if list.is_empty() && !signed_in => cx.emit(DialogEvent::Close),
                        Ok(list) => this.installed = list,
                        Err(err) => this.error = Some(format!("{err:#}")),
                    }
                    cx.notify();
                    signed_in
                })
                .unwrap_or(false);
            if !fetch {
                return;
            }
            let available = cx.background_spawn(async move { files::available(&paths, &app) }).await;
            this.update(cx, |this, cx| {
                if this.load_token == token {
                    this.available = Some(available.map_err(|err| format!("{err:#}")));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Something else works on the game: its files stay as they are meanwhile.
    fn busy(&self, cx: &App) -> bool {
        let s = self.svc.read(cx);
        s.queued(&self.app_name).is_some() || s.busy_of(&self.app_name).is_some() || self.running(cx)
    }

    fn running(&self, cx: &App) -> bool {
        self.svc.read(cx).playing_app_names().contains(&self.app_name)
    }

    fn set_main(&mut self, cave: String, cx: &mut Context<Self>) {
        self.error = None;
        let (paths, app) = (self.data_paths.clone(), self.app_name.clone());
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_spawn(async move {
                    files::set_main(&paths, &app, &cave)?;
                    files::installed(&paths, &app)
                })
                .await;
            this.update(cx, |this, cx| {
                match done {
                    Ok(list) => {
                        this.installed = list;
                        cx.emit(DialogEvent::Changed);
                    }
                    Err(err) => this.error = Some(format!("{err:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove(&mut self, cave: String, cx: &mut Context<Self>) {
        self.confirm = None;
        let app = self.app_name.clone();
        self.svc.update(cx, |s, cx| s.itch_remove_file(&app, &cave, cx));
        cx.notify();
    }

    /// Runs `f` once this dialog's own update is over (it opens another dialog in its place).
    fn play(&self, cave: String, cx: &mut Context<Self>) {
        let f = self.actions.play.clone();
        cx.defer(move |cx| f(cave, cx));
    }

    fn install(&self, file: i64, cx: &mut Context<Self>) {
        let f = self.actions.install.clone();
        cx.defer(move |cx| f(file, cx));
    }
}

struct Removal {
    label: &'static str,
    message: &'static str,
    icon: Icon,
}

fn removal(cave: &str) -> Removal {
    if itch_app::linked(cave) {
        Removal { label: tr!("Unlink"), message: tr!("Unlink this file? It stays on disk."), icon: Icon::Close }
    } else {
        Removal { label: tr!("Uninstall"), message: tr!("Uninstall this file? Its folder is deleted."), icon: Icon::DeleteOutline }
    }
}

fn installed_note(file: &InstalledFile) -> String {
    let system = if file.system == System::Windows { "Windows" } else { "Linux" };
    let cpu = if file.foreign { " ARM" } else { "" };
    let mut parts = vec![format!("{system}{cpu}")];
    if file.size > 0 {
        parts.push(heronite_epic::util::file_size_local(file.size as f64));
    }
    if itch_app::linked(&file.cave) {
        parts.push(tr!("Managed by the itch app").to_string());
    }
    parts.join(" \u{b7} ")
}
