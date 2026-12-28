use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::clients::Client;
use heronite_data::{game_config, store_folders, DataPaths};
use heronite_i18n::tr;

use crate::console::browser::PickKind;
use crate::console::layers::{open_browser, HasLayer};
use crate::console::list::Row;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, caption, card, icon_button_sm, row, ButtonKind};
use crate::ui::fields::{choose_path, meta_text};
use crate::ui::icon;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Store(&'static str, &'static str),
    Client(Client),
    Recomps,
}

impl Owner {
    fn key(self) -> &'static str {
        match self {
            Owner::Store(key, _) => key,
            Owner::Client(c) => c.id(),
            Owner::Recomps => store_folders::RECOMPS,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Owner::Store(_, name) => name,
            Owner::Client(c) => c.name(),
            Owner::Recomps => tr!("Recomps"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Folder {
    own: Option<String>,
    default: String,
    windows: Option<String>,
}

pub struct StoreFolder {
    paths: DataPaths,
    owner: Owner,
    folder: Option<Folder>,
    saving: bool,
    error: Option<String>,
    reopen: bool,
}

fn home() -> String {
    if cfg!(windows) {
        heronite_platform::dirs::home().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        std::env::var("HOME").unwrap_or_default()
    }
}

/// `path` with the home folder written `~`.
fn tilde(path: &str, home: &str) -> String {
    match Path::new(path).strip_prefix(home) {
        Ok(rest) if !home.is_empty() && home != "/" && !cfg!(windows) => {
            if rest.as_os_str().is_empty() {
                "~".to_string()
            } else {
                format!("~/{}", rest.to_string_lossy())
            }
        }
        _ => path.to_string(),
    }
}

/// Reads the folder of `owner` (a few small file reads: off the UI thread).
fn read(paths: &DataPaths, owner: Owner) -> Folder {
    let home = home();
    let global = game_config::load_global(paths, &home);
    let own = store_folders::own(&global, owner.key(), &home);
    let windows = match (owner, &own) {
        (Owner::Client(_), Some(f)) => Some(heronite_clients::games_folder::windows_path(Path::new(f))),
        _ => None,
    };
    Folder { own, default: store_folders::default_dir(&global, &home), windows }
}

impl StoreFolder {
    pub fn new(paths: DataPaths, owner: Owner, cx: &mut Context<Self>) -> Self {
        // Screenshots: `HERONITE_DEBUG_STORE_FOLDER=reopen` (with an open client).
        let reopen = crate::env::value("HERONITE_DEBUG_STORE_FOLDER").as_deref() == Some("reopen");
        let mut this = Self { paths, owner, folder: None, saving: false, error: None, reopen };
        this.reload(cx);
        this
    }

    /// Reads the folder again (the default one may have changed in Settings).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let (paths, owner) = (self.paths.clone(), self.owner);
        cx.spawn(async move |this, cx| {
            let folder = cx.background_spawn(async move { read(&paths, owner) }).await;
            this.update(cx, |this, cx| {
                if !this.saving && this.folder.as_ref() != Some(&folder) {
                    this.folder = Some(folder);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Chooses `folder` for the store (`None`: back to the default).
    pub fn set(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        let (paths, owner) = (self.paths.clone(), self.owner);
        let old = self.folder.as_ref().and_then(|f| f.own.clone());
        let reset = folder.is_none();
        self.saving = true;
        self.error = None;
        self.reopen = self.client_open(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (saved, folder) = cx
                .background_spawn(async move {
                    let home = home();
                    let saved = store_folders::set(&paths, &home, owner.key(), folder.as_deref()).map_err(|e| format!("{e:#}"));
                    if let (Ok(()), Owner::Client(client)) = (&saved, owner) {
                        if let Some(old) = old.filter(|o| folder.as_deref() != Some(o)) {
                            heronite_clients::games_folder::release(&paths, client, &home, Path::new(&old));
                        }
                        heronite_clients::games_folder::apply(&paths, client, &home);
                    }
                    (saved, read(&paths, owner))
                })
                .await;
            if saved.is_ok() && owner.key() == store_folders::ITCH {
                cx.update(|cx| crate::services::downloads(cx).update(cx, |s, cx| s.itch_scan_folder(reset, cx)));
            }
            this.update(cx, |this, cx| {
                this.saving = false;
                this.error = saved.err();
                this.folder = Some(folder);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the store is a client that is open now.
    fn client_open(&self, cx: &App) -> bool {
        let Owner::Client(c) = self.owner else { return false };
        crate::services::clients_started(cx).is_some_and(|s| s.read(cx).state(c).running)
    }

    fn own(&self) -> Option<&str> {
        self.folder.as_ref().and_then(|f| f.own.as_deref())
    }

    /// The folder new games go to, when Heronite knows it (a client's own
    /// folder is the client's).
    fn current(&self) -> Option<&str> {
        let f = self.folder.as_ref()?;
        match self.owner {
            Owner::Store(..) | Owner::Recomps => Some(f.own.as_deref().unwrap_or(&f.default)),
            Owner::Client(_) => f.own.as_deref(),
        }
    }

    /// Where the folder picker opens.
    fn start(&self) -> Option<PathBuf> {
        self.current().map(PathBuf::from).filter(|p| p.is_dir())
    }

    fn id(&self, name: &str) -> SharedString {
        SharedString::from(format!("store-folder-{}-{name}", self.owner.key()))
    }

    fn prompt(&self) -> String {
        tr!("Choose the install folder of {store}", store = self.owner.name())
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.prompt();
        choose_path(window, cx, true, &prompt, |this: &mut Self, path, _, cx| this.set(Some(path), cx));
    }

    fn open(&self) {
        if let Some(f) = self.own() {
            crate::ui::open_external(f);
        }
    }

    /// The path shown, and the line under it.
    fn lines(&self) -> (String, String) {
        let home = home();
        let name = self.owner.name();
        let Some(f) = &self.folder else { return ("\u{2026}".into(), String::new()) };
        match (self.owner, &f.own) {
            (_, Some(own)) => (tilde(own, &home), tr!("Only for {store}", store = name)),
            (Owner::Store(..) | Owner::Recomps, None) => {
                (tilde(&f.default, &home), tr!("Default install folder, from Settings → General").to_string())
            }
            (Owner::Client(_), None) => (tr!("Inside its Wine prefix").to_string(), tr!("{client}'s own folder", client = name)),
        }
    }

    /// The note under the card.
    fn hint(&self) -> String {
        let name = self.owner.name();
        match (self.owner, self.own()) {
            (Owner::Recomps, _) => {
                tr!("Each new recomp gets a folder of its own here. The ones already installed stay where they are.").into()
            }
            (Owner::Store(..), _) => {
                tr!("New {store} games are installed here. The install dialog can still put one somewhere else.", store = name)
            }
            (Owner::Client(_), None) => tr!("Choose a folder to keep the games of {client} out of its Wine prefix.", client = name),
            (Owner::Client(c), Some(_)) if heronite_clients::games_folder::sets_it(c) => tr!(
                "Heronite sets this folder in {client} each time it opens it, so new games go here. Games already installed stay where they are.",
                client = name
            ),
            (Owner::Client(_), Some(_)) => {
                let path = self.folder.as_ref().and_then(|f| f.windows.clone()).unwrap_or_default();
                tr!(
                    "{client} asks where to install each game: choose {path}. Games already installed stay where they are.",
                    client = name,
                    path = path
                )
            }
        }
    }

    /// The console rows (`folder-change`, `folder-copy`, `folder-default`),
    /// under a heading.
    pub fn console_rows(&self) -> Vec<Row> {
        let (path, line) = self.lines();
        let mut rows = vec![
            Row::header(tr!("Install folder")),
            Row::action("folder-change", path).desc(line).icon(Icon::FolderOpen).enabled(!self.saving && self.folder.is_some()),
        ];
        if self.own().is_some() {
            if let Some(win) = self.folder.as_ref().and_then(|f| f.windows.clone()) {
                rows.push(
                    Row::action("folder-copy", tr!("Path in {client}", client = self.owner.name())).desc(win).icon(Icon::ContentCopy),
                );
            }
            rows.push(Row::action("folder-default", tr!("Use the default folder")).icon(Icon::Undo).enabled(!self.saving));
        }
        rows
    }

    /// Runs a console row of [`console_rows`](Self::console_rows); `false`
    /// when `id` is not one.
    pub fn console_activate<V: HasLayer + 'static>(
        this: &Entity<Self>,
        id: &str,
        layer: &mut crate::console::Layer,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> bool {
        match id {
            "folder-change" => {
                let (title, start) = this.read_with(cx, |f, _| (f.prompt(), f.start()));
                let folder = this.clone();
                open_browser(layer, &title, PickKind::Folder, start.as_deref(), window, cx, move |_, picked, _, cx| {
                    let picked = picked.to_string_lossy().into_owned();
                    folder.update(cx, |f, cx| f.set(Some(picked), cx));
                });
            }
            "folder-default" => this.update(cx, |f, cx| f.set(None, cx)),
            "folder-copy" => {
                if let Some(win) = this.read(cx).folder.as_ref().and_then(|f| f.windows.clone()) {
                    cx.write_to_clipboard(ClipboardItem::new_string(win));
                }
            }
            _ => return false,
        }
        true
    }
}

impl Render for StoreFolder {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reopen &= self.client_open(cx);
        let (path, line) = self.lines();
        let own = self.own().is_some();
        let idle = !self.saving && self.folder.is_some();
        let content = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(div().text_size(px(14.)).text_color(theme::text_primary()).truncate().child(path))
            .child(div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(line));
        let mut actions = div().flex().items_center().gap(px(6.));
        if own {
            actions = actions
                .child(icon_button_sm(
                    self.id("open"),
                    ButtonKind::Glass,
                    Icon::FolderOpen,
                    tr!("Open"),
                    true,
                    cx.listener(|this, _, _, _| this.open()),
                ))
                .child(
                    button_sm(self.id("change"), ButtonKind::Glass, tr!("Change…"))
                        .when(idle, |b| b.on_click(cx.listener(|this, _, window, cx| this.choose(window, cx)))),
                )
                .child(
                    button_sm(self.id("default"), ButtonKind::Ghost, tr!("Use default"))
                        .when(idle, |b| b.on_click(cx.listener(|this, _, _, cx| this.set(None, cx)))),
                );
        } else {
            let label = if matches!(self.owner, Owner::Client(_)) { tr!("Choose…") } else { tr!("Change…") };
            actions = actions.child(
                button_sm(self.id("change"), ButtonKind::Glass, label)
                    .when(idle, |b| b.on_click(cx.listener(|this, _, window, cx| this.choose(window, cx)))),
            );
        }
        let lead =
            icon(if own { Icon::FolderOpen } else { Icon::Folder }, px(26.), if own { theme::accent() } else { theme::text_muted() });
        let mut rows = vec![div()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .py(px(12.))
            .items_center()
            .child(lead)
            .child(content.flex_grow(1.).flex_basis(px(210.)))
            .child(actions.flex_wrap())
            .into_any_element()];
        if let Some(win) = self.folder.as_ref().filter(|_| own).and_then(|f| f.windows.clone()) {
            let copied = win.clone();
            let copy = icon_button_sm(
                self.id("copy"),
                ButtonKind::Ghost,
                Icon::ContentCopy,
                tr!("Copy"),
                true,
                cx.listener(move |_, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
            );
            rows.push(row(tr!("Path in {client}", client = self.owner.name()), Some(&win), copy).into_any_element());
        }
        let note = match &self.error {
            Some(e) => div()
                .mt(px(8.))
                .mx(px(6.))
                .text_size(px(12.))
                .text_color(theme::danger_text())
                .child(e.lines().next().unwrap_or("").to_string()),
            None if self.reopen => div()
                .mt(px(8.))
                .mx(px(6.))
                .text_size(px(12.))
                .text_color(theme::warning())
                .child(tr!("{client} is open: close it and open it again for the change to apply.", client = self.owner.name())),
            None => div().mt(px(8.)).mx(px(6.)).child(meta_text(self.hint())),
        };
        div().flex().flex_col().child(caption(tr!("Install folder"))).child(card(rows)).child(note)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` attribute would come with it.
    use super::{home, read, Folder, Owner};
    use heronite_data::clients::Client;
    use heronite_data::{game_config, store_folders, DataPaths};

    #[test]
    fn a_store_without_its_own_folder_shows_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = home();
        game_config::set_global_setting(&paths, &home, "defaultInstallPath", serde_json::json!("/data/Games")).unwrap();
        let f = read(&paths, Owner::Store(store_folders::EPIC, "Epic Games"));
        assert_eq!(f, Folder { own: None, default: "/data/Games".into(), windows: None });
        store_folders::set(&paths, &home, Client::Ea.id(), Some("/data/EA")).unwrap();
        let ea = read(&paths, Owner::Client(Client::Ea));
        assert_eq!(ea.own.as_deref(), Some("/data/EA"));
        assert_eq!(ea.windows.as_deref(), Some(r"Z:\data\EA"));
    }
}
