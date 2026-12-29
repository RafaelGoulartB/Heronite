use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde_json::Value;

use super::DialogEvent;
use crate::icons::Icon;
use crate::services::downloads::Store;
use crate::theme;
use crate::ui::controls::{button, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{meta_text, new_input};

/// Whose games the picker lists.
pub trait ImportSource: Copy + Send + 'static {
    /// Names the element ids.
    const ID: &'static str;
    const CONSOLE_ID: &'static str;

    /// Prefix of the ids of the game rows.
    fn row_id(self) -> &'static str;
    fn search_text(self) -> String;
    /// The games not installed.
    fn importable(self, paths: &DataPaths) -> Vec<Value>;
}

impl ImportSource for Store {
    const ID: &'static str = "store";
    const CONSOLE_ID: &'static str = "console-store-import";

    fn row_id(self) -> &'static str {
        self.runner()
    }

    fn search_text(self) -> String {
        tr!("Search your {store} library", store = self.name())
    }

    fn importable(self, paths: &DataPaths) -> Vec<Value> {
        match self {
            Store::Gog => heronite_gog::library::not_installed(paths),
            Store::Amazon => heronite_amazon::library::not_installed(paths),
            // butler cannot import a copy already on disk (the page does not offer it).
            Store::Itch => Vec::new(),
        }
    }
}

pub type StoreImportPicker = ImportPicker<Store>;

pub struct ImportPicker<S> {
    store: S,
    games: Vec<Value>,
    loaded: bool,
    filter: Entity<InputState>,
    /// Chosen game (read by the host after `DialogEvent::Close`).
    pub picked: Option<Value>,
    console_list: crate::console::list::ListNav,
    console_query: String,
    layer: crate::console::Layer,
}

impl<S: ImportSource> EventEmitter<DialogEvent> for ImportPicker<S> {}

fn title_of(g: &Value) -> String {
    g.get("title").and_then(Value::as_str).unwrap_or_default().to_string()
}

fn importable<S: ImportSource>(paths: &DataPaths, store: S) -> Vec<Value> {
    let mut list = store.importable(paths);
    list.retain(|g| !g.pointer("/install/is_dlc").and_then(Value::as_bool).unwrap_or(false));
    list.sort_by_key(|g| title_of(g).to_lowercase());
    list
}

impl StoreImportPicker {
    pub fn new(data_paths: DataPaths, store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::of_source(data_paths, store, window, cx)
    }
}

impl<S: ImportSource> ImportPicker<S> {
    pub(super) fn of_source(data_paths: DataPaths, store: S, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = new_input(window, cx, "", &store.search_text());
        cx.subscribe_in(&filter, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let games = cx.background_spawn(async move { importable(&data_paths, store) }).await;
            this.update(cx, |this, cx| {
                this.games = games;
                this.loaded = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            store,
            games: Vec::new(),
            loaded: false,
            filter,
            picked: None,
            console_list: Default::default(),
            console_query: String::new(),
            layer: Default::default(),
        }
    }
}

impl<S: ImportSource> Render for ImportPicker<S> {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console();
        }
        let needle = self.filter.read(cx).value().trim().to_lowercase();
        let matches: Vec<(usize, String)> = self
            .games
            .iter()
            .enumerate()
            .map(|(i, g)| (i, title_of(g)))
            .filter(|(_, t)| needle.is_empty() || t.to_lowercase().contains(&needle))
            .collect();
        let total = matches.len();
        let mut list = div().flex().flex_col().gap(px(2.)).max_h(px(320.)).overflow_hidden();
        for (i, title) in matches.into_iter().take(10) {
            list = list.child(
                div()
                    .id(SharedString::from(format!("{}-pick-{i}", self.store.row_id())))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(theme::R_ITEM))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .text_color(theme::text_primary())
                    .hover(|s| s.bg(theme::menu_item_hover()))
                    .child(title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picked = this.games.get(i).cloned();
                        cx.emit(DialogEvent::Close);
                    })),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().flex().child(crate::ui::fields::input_box(&self.filter, false)))
            .child(if !self.loaded {
                meta_text(tr!("Loading..."))
            } else if self.games.is_empty() {
                meta_text(tr!("No games to import. Refresh your library first."))
            } else {
                div().child(list)
            })
            .child(if total > 10 { meta_text(tr!("{count} more - type to narrow the list", count = total - 10)) } else { div() });
        let footer = button(format!("{}-pick-close", S::ID), ButtonKind::Glass, tr!("Close"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close)))
            .into_any_element();
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps::new(format!("{}-import-pick", S::ID), Icon::FolderOpen, tr!("Import game"), 520.)
                .lead(tr!("Choose the game you already have on disk, then pick its folder.")),
            body.into_any_element(),
            Some(footer),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
        .into_any_element()
    }
}

impl<S: ImportSource> ImportPicker<S> {
    fn console_rows(&self) -> Vec<crate::console::list::Row> {
        use crate::console::list::Row;
        let q = self.console_query.to_lowercase();
        let mut rows = vec![Row::text("search", tr!("Search"), self.console_query.clone()).icon(crate::icons::Icon::FaSearch)];
        rows.extend(
            self.games
                .iter()
                .enumerate()
                .map(|(i, g)| (i, title_of(g)))
                .filter(|(_, t)| q.is_empty() || t.to_lowercase().contains(&q))
                .map(|(i, t)| Row::action(SharedString::from(format!("g{i}")), t)),
        );
        rows
    }

    fn render_console(&mut self) -> AnyElement {
        let rows = self.console_rows();
        let message = if !self.loaded {
            tr!("Loading\u{2026}")
        } else if self.games.is_empty() {
            tr!("No games to import. Refresh your library first.")
        } else {
            tr!("Choose the game you already have on disk, then pick its folder.")
        };
        div()
            .absolute()
            .inset_0()
            .child(crate::console::list::simple_dialog(&mut self.console_list, S::CONSOLE_ID, tr!("Import game"), message, None, &rows))
            .children(self.layer.view())
            .into_any_element()
    }
}

impl<S: ImportSource> crate::console::PadTarget for ImportPicker<S> {
    fn on_pad(&mut self, pad: crate::console::Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::console::list::Outcome;
        use crate::console::osk::{Osk, OskEvent};
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let rows = self.console_rows();
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) if id.as_ref() == "search" => {
                let osk = cx.new(|_| Osk::new(self.store.search_text(), &self.console_query));
                let sub = cx.subscribe(&osk, |this, _, ev: &OskEvent, cx| {
                    if let OskEvent::Done(t) = ev {
                        this.console_query = t.trim().to_string();
                    }
                    this.layer.close();
                    cx.notify();
                });
                self.layer.open(&osk, sub);
            }
            Outcome::Activate(id) => {
                if let Some(i) = id.strip_prefix('g').and_then(|n| n.parse::<usize>().ok()) {
                    self.picked = self.games.get(i).cloned();
                    cx.emit(DialogEvent::Close);
                }
            }
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<crate::console::Hint> {
        use crate::console::{hint, Btn};
        self.layer.hints(cx).unwrap_or_else(|| vec![hint(Btn::A, tr!("Select")), hint(Btn::B, tr!("Close"))])
    }
}
