use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::clients::Client;
use heronite_data::proc::Cancel;
use heronite_data::Library;
use heronite_i18n::{tr, trn};
use heronite_wine::prefixes::{self, Prefix, PrefixKind};

use super::render::{fmt_size, question};
use super::usage::used_by;
use super::WineManagerPage;
use crate::icons::Icon;
use crate::pages::{caption_button, empty_row, icon_action, side_nav, status_pill};
use crate::theme;
use crate::ui::controls::{button_sm, button_sm_enabled, card, card_box, icon_button_sm, ButtonKind};
use crate::ui::fields;

/// With fewer prefixes there is nothing to search.
const SEARCH_FROM: usize = 6;

pub(super) struct PrefixesState {
    pub(super) list: Option<Vec<Prefix>>,
    /// The installed games that run through Wine, by app name; `None`: hidden
    /// from the Collection, so counted and never named.
    titles: HashMap<String, Option<String>>,
    /// Those with the name of a hidden game: not listed.
    veiled: HashSet<PathBuf>,
    sizes: HashMap<PathBuf, u64>,
    unmeasured: VecDeque<PathBuf>,
    /// Where new ones are made, so where most of them are.
    new_dir: PathBuf,
    pub(super) new_name: Entity<InputState>,
    /// The form for a new one is open.
    creating: bool,
    duplicate: Option<Duplicate>,
    copying: Option<(PathBuf, Arc<Cancel>)>,
    confirm_trash: Option<PathBuf>,
    /// Their sizes are being read, one after the other.
    measuring: bool,
}

/// The form that names a copy of the prefix `source`.
struct Duplicate {
    source: PathBuf,
    name: Entity<InputState>,
    _enter: Subscription,
}

impl PrefixesState {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            list: None,
            titles: HashMap::new(),
            veiled: HashSet::new(),
            sizes: HashMap::new(),
            unmeasured: VecDeque::new(),
            new_dir: PathBuf::new(),
            new_name: fields::new_input(window, cx, "", tr!("New prefix name")),
            creating: false,
            duplicate: None,
            copying: None,
            confirm_trash: None,
            measuring: false,
        }
    }

    /// Drops every open question and form.
    pub(super) fn close_questions(&mut self) {
        while self.close_question() {}
    }

    /// Drops the names no longer shown in `shown`, until they are read again.
    pub(super) fn forget_games(&mut self, shown: Option<&Library>) {
        self.titles.clear();
        self.veiled = super::usage::veiled(self.list.as_deref().unwrap_or_default(), shown);
    }

    /// Esc: drops the open question or form.
    pub(super) fn close_question(&mut self) -> bool {
        self.confirm_trash.take().is_some() || self.duplicate.take().is_some() || std::mem::take(&mut self.creating)
    }
}

/// The prefixes and what is known of their games.
pub(super) struct Found {
    pub(super) list: Vec<Prefix>,
    pub(super) new_dir: PathBuf,
    /// See [`PrefixesState::titles`].
    pub(super) titles: HashMap<String, Option<String>>,
    /// See [`PrefixesState::veiled`].
    pub(super) veiled: HashSet<PathBuf>,
}

/// Whether Wine made it already.
pub(super) fn filled(p: &Prefix) -> bool {
    matches!(p.kind, PrefixKind::Proton | PrefixKind::Wine)
}

/// The store client whose prefix `p` is (its settings file is what sets it).
fn client_of(p: &Prefix) -> Option<Client> {
    p.games.iter().find_map(|app| Client::from_config_app(app))
}

/// The default one stays, and a store client keeps its own: its games are
/// uninstalled in it.
pub(super) fn can_trash(p: &Prefix) -> bool {
    !p.default && p.kind != PrefixKind::NotCreated && client_of(p).is_none()
}

pub(super) fn home() -> String {
    crate::env::home().unwrap_or_else(|| "/".into())
}

fn open_folder(path: &std::path::Path) {
    if let Err(e) = heronite_platform::shell::open(path) {
        log::warn!("opening {}: {e}", path.display());
    }
}

impl WineManagerPage {
    pub(super) fn set_prefixes(&mut self, found: Found) {
        let Found { list, new_dir, titles, veiled } = found;
        let st = &mut self.prefixes;
        st.new_dir = new_dir;
        st.unmeasured = list.iter().filter(|p| filled(p)).map(|p| p.path.clone()).collect();
        st.sizes.retain(|p, _| st.unmeasured.contains(p));
        st.list = Some(list);
        st.titles = titles;
        st.veiled = veiled;
    }

    /// Reads the sizes of the prefixes, one after the other: they are walked,
    /// so only while the page lists them.
    pub(super) fn measure_prefixes(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.prefixes.measuring, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let next = |this: &mut Self| {
                let next = if this.view == super::View::Prefixes { this.prefixes.unmeasured.pop_front() } else { None };
                this.prefixes.measuring = next.is_some();
                next
            };
            while let Ok(Some(path)) = this.update(cx, |this, _| next(this)) {
                let p = path.clone();
                let size = cx.background_spawn(async move { prefixes::size_of(&p) }).await;
                this.update(cx, |this, cx| {
                    this.prefixes.sizes.insert(path, size);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn create_prefix(&mut self, name: String, cx: &mut Context<Self>) {
        let data_paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { prefixes::create(&data_paths, &home(), &name) }).await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(path) => {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        this.toast(tr!("Prefix {name} created. Choose it in a game's Wine settings.", name), false, cx);
                    }
                    Err(e) => this.toast(format!("{e:#}"), true, cx),
                }
                this.load_usage(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn duplicate_prefix(&mut self, source: PathBuf, name: String, cx: &mut Context<Self>) {
        if self.prefixes.copying.is_some() {
            return;
        }
        let cancel = Arc::new(Cancel::default());
        self.prefixes.copying = Some((source.clone(), cancel.clone()));
        self.prefixes.duplicate = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { prefixes::duplicate(&source, &name, &cancel) }).await;
            this.update(cx, |this, cx| {
                this.prefixes.copying = None;
                match res {
                    Ok(path) => {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        this.toast(tr!("Prefix copied to {name}", name), false, cx);
                    }
                    Err(e) => this.toast(format!("{e:#}"), true, cx),
                }
                this.load_usage(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn trash_prefix(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.prefixes.confirm_trash = None;
        let data_paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let res = cx.background_spawn(async move { prefixes::trash(&data_paths, &home(), &p) }).await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        this.toast(tr!("{name} moved to the trash", name), false, cx);
                    }
                    Err(e) => this.toast(format!("{e:#}"), true, cx),
                }
                this.load_usage(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The prefix being copied.
    pub(super) fn prefixes_copying(&self) -> Option<PathBuf> {
        self.prefixes.copying.as_ref().map(|(p, _)| p.clone())
    }

    pub(super) fn cancel_prefix_copy(&self) {
        if let Some((_, c)) = &self.prefixes.copying {
            c.request();
        }
    }

    /// Size text of a prefix: on disk, measuring, or not created.
    pub(super) fn prefix_size(&self, p: &Prefix) -> String {
        match (p.kind, self.prefixes.sizes.get(&p.path)) {
            (PrefixKind::Empty, _) => tr!("Empty until a game runs in it").to_string(),
            (PrefixKind::NotCreated, _) => tr!("Created on the next launch").to_string(),
            (_, Some(size)) => fmt_size(*size),
            (_, None) => tr!("Measuring\u{2026}").to_string(),
        }
    }

    /// The installed games set to `p`, and the store client it is the prefix
    /// of (settings of removed, uninstalled and Linux games do not count), by
    /// name; then how many of them are hidden.
    fn users(&self, p: &Prefix) -> (Vec<String>, usize) {
        let mut names = vec![];
        let mut hidden = 0;
        for app in &p.games {
            match (Client::from_config_app(app), self.prefixes.titles.get(app)) {
                (Some(client), _) => names.push(client.name().to_string()),
                (None, Some(Some(title))) => names.push(title.clone()),
                (None, Some(None)) => hidden += 1,
                (None, None) => {}
            }
        }
        (names, hidden)
    }

    /// "Used by Control, Hollow Knight and 3 more" or why none is listed.
    pub(super) fn prefix_users(&self, p: &Prefix) -> String {
        let (names, hidden) = self.users(p);
        used_by(&names, hidden).unwrap_or_else(|| {
            match (p.default, self.usage.loaded) {
                (true, _) => tr!("Default for new games"),
                (_, true) => tr!("No game uses it"),
                (_, false) => self.unknown_note(),
            }
            .to_string()
        })
    }

    /// Whether the page lists `p`: a prefix not created yet only matters when
    /// a game will create it, and one that only a hidden game was set to is
    /// named after that game.
    fn listed(&self, p: &Prefix) -> bool {
        let veiled = self.prefixes.veiled.contains(&p.path);
        p.default || !self.users(p).0.is_empty() || (!veiled && p.kind != PrefixKind::NotCreated)
    }

    /// The prefix at `path` as it was last read.
    pub(super) fn prefix_at(&self, path: &Path) -> Option<Prefix> {
        self.prefixes.list.iter().flatten().find(|p| p.path == path).cloned()
    }

    /// The prefixes matching `q` (in lower case), the default one first.
    pub(super) fn visible_prefixes(&self, q: &str) -> Vec<Prefix> {
        let has = |text: &str| text.to_lowercase().contains(q);
        let list = self.prefixes.list.as_deref().unwrap_or_default();
        let mut rows: Vec<Prefix> = list
            .iter()
            .filter(|p| self.listed(p))
            .filter(|p| q.is_empty() || has(&p.name) || has(&p.path.to_string_lossy()) || self.users(p).0.iter().any(|n| has(n)))
            .cloned()
            .collect();
        rows.sort_by_key(|p| !p.default);
        rows
    }

    /// How many the page lists; `None` until they were read.
    pub(super) fn prefix_count(&self) -> Option<usize> {
        self.prefixes.list.as_ref().map(|l| l.iter().filter(|p| self.listed(p)).count())
    }

    pub(super) fn render_prefixes_header(&self, cx: &mut Context<Self>) -> Div {
        let lead = tr!("Where your games keep their Windows files and saves. Choose the prefix of a game in its Wine settings.");
        let new = icon_button_sm(
            "prefix-new",
            ButtonKind::Glass,
            Icon::Add,
            tr!("New prefix\u{2026}"),
            !self.prefixes.creating,
            cx.listener(|this, _, window, cx| {
                this.prefixes.creating = true;
                this.prefixes.new_name.update(cx, |s, cx| s.set_value("", window, cx));
                this.scroll_to_top(cx);
                this.prefixes.new_name.update(cx, |s, cx| s.focus(window, cx));
                cx.notify();
            }),
        );
        side_nav::header(Icon::Folder, tr!("Prefixes"), [], lead, Some(new.into_any_element()))
    }

    pub(super) fn render_prefixes(&self, cx: &mut Context<Self>) -> Div {
        let total = self.prefix_count().unwrap_or_default();
        let search = (total >= SEARCH_FROM || !self.query.is_empty()).then(|| div().w(px(240.)).child(fields::search_box(&self.search)));
        let rows = self.visible_prefixes(&self.query);
        let body = match &self.prefixes.list {
            None => card([empty_row(tr!("Looking for prefixes\u{2026}")).into_any_element()]),
            Some(_) if rows.is_empty() => card([empty_row(match self.query.is_empty() {
                true => tr!("No prefixes yet: Wine makes one the first time a game runs."),
                false => tr!("No prefix matches your search."),
            })
            .into_any_element()]),
            Some(_) => card(rows.iter().enumerate().map(|(i, p)| self.render_prefix(i, p, cx).into_any_element())),
        };
        div()
            .flex()
            .flex_col()
            .children(self.prefixes.creating.then(|| self.render_new_prefix(cx)))
            .child(caption_button(trn!(total, "{n} prefix", "{n} prefixes"), div().children(search)))
            .child(body)
    }

    fn render_new_prefix(&self, cx: &mut Context<Self>) -> Div {
        card_box()
            .mt(px(14.))
            .py(px(14.))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_grow(1.).flex_basis(px(220.)).min_w_0().child(fields::input_box(&self.prefixes.new_name, false)))
                    .child(button_sm("prefix-create-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, window, cx| {
                        this.end_new_prefix(window, cx);
                    })))
                    .child(
                        button_sm("prefix-create", ButtonKind::Primary, tr!("Create prefix"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit_new_prefix(window, cx))),
                    ),
            )
            .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_muted()).child(tr!(
                "It goes to {folder}. Wine fills it the first time a game runs in it.",
                folder = self.prefixes.new_dir.display()
            )))
    }

    fn ask_copy_name(&mut self, source: PathBuf, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.prefixes.copying.is_some() {
            return;
        }
        let name = fields::new_input(window, cx, name, tr!("Name of the copy"));
        let enter = cx.subscribe(&name, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.submit_copy(cx);
            }
        });
        name.update(cx, |s, cx| s.focus(window, cx));
        self.prefixes.duplicate = Some(Duplicate { source, name, _enter: enter });
        self.prefixes.confirm_trash = None;
        cx.notify();
    }

    fn submit_copy(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.prefixes.duplicate else { return };
        let name = form.name.read(cx).value().trim().to_string();
        if !name.is_empty() {
            self.duplicate_prefix(form.source.clone(), name, cx);
        }
    }

    pub(super) fn submit_new_prefix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.prefixes.new_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.end_new_prefix(window, cx);
        self.create_prefix(name, cx);
    }

    fn end_new_prefix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prefixes.creating = false;
        self.prefixes.new_name.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    fn render_prefix(&self, i: usize, p: &Prefix, cx: &mut Context<Self>) -> Div {
        let st = &self.prefixes;
        let copying = st.copying.as_ref().is_some_and(|(c, _)| c == &p.path);
        let busy = st.copying.is_some();
        let path = p.path.clone();
        let mut actions = div().flex().flex_none().items_center().gap(px(6.));
        if copying {
            actions =
                actions.child(button_sm("prefix-copy-cancel", ButtonKind::Glass, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_prefix_copy();
                    cx.notify();
                })));
        } else if p.kind != PrefixKind::NotCreated {
            let open = path.clone();
            actions = actions.child(
                icon_action(SharedString::from(format!("prefix-open-{i}")), Icon::FolderOpen, true)
                    .tooltip(crate::ui::tooltip(tr!("Open folder")))
                    .on_click(move |_, _, _| open_folder(&open)),
            );
            let source = path.clone();
            let name = tr!("{name} copy", name = p.name);
            // There is nothing to copy before Wine made it.
            actions = actions.children(filled(p).then(|| {
                icon_action(SharedString::from(format!("prefix-dup-{i}")), Icon::ContentCopy, !busy)
                    .tooltip(crate::ui::tooltip(tr!("Duplicate")))
                    .on_click(cx.listener(move |this, _, window, cx| this.ask_copy_name(source.clone(), &name, window, cx)))
            }));
            if can_trash(p) {
                let target = path.clone();
                actions = actions.child(
                    icon_action(SharedString::from(format!("prefix-trash-{i}")), Icon::DeleteOutline, true)
                        .tooltip(crate::ui::tooltip(tr!("Move to trash")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.retry_usage(cx);
                            let asked = this.prefixes.confirm_trash.as_ref() == Some(&target);
                            this.prefixes.confirm_trash = (!asked).then(|| target.clone());
                            this.prefixes.duplicate = None;
                            cx.notify();
                        })),
                );
            }
        }
        let kind = match p.kind {
            PrefixKind::Proton => Some("Proton".to_string()),
            PrefixKind::Wine => Some("Wine".to_string()),
            PrefixKind::Empty | PrefixKind::NotCreated => None,
        };
        let state = if copying { tr!("Copying\u{2026}").to_string() } else { self.prefix_size(p) };
        let about: Vec<String> = kind.into_iter().chain([state, self.prefix_users(p)]).collect();
        let elsewhere = p.path.parent() != Some(&st.new_dir);
        let text = |s: String| div().text_size(px(12.5)).line_height(px(17.)).child(s);
        let row = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .py(px(10.))
            .child(side_nav::mark_box(Icon::Folder, theme::text_muted()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(theme::W_BOLD)
                                    .text_color(theme::text_primary())
                                    .child(p.name.clone()),
                            )
                            .when(p.default, |d| d.child(status_pill(tr!("Default"), theme::accent()))),
                    )
                    .child(text(about.join(" \u{b7} ")).text_color(theme::text_muted()))
                    .when(elsewhere, |d| d.child(text(p.path.display().to_string()).text_color(theme::text_dim()))),
            )
            .child(actions);

        let mut block = div().flex().flex_col().child(row);
        if let Some(form) = st.duplicate.as_ref().filter(|d| d.source == p.path) {
            block = block.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .pb(px(12.))
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Copy as")))
                    .child(div().flex_grow(1.).flex_basis(px(200.)).min_w_0().child(fields::input_box(&form.name, false)))
                    .child(button_sm("prefix-dup-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                        this.prefixes.duplicate = None;
                        cx.notify();
                    })))
                    .child(
                        button_sm("prefix-dup-go", ButtonKind::Primary, tr!("Duplicate"))
                            .on_click(cx.listener(|this, _, _, cx| this.submit_copy(cx))),
                    ),
            );
        }
        if st.confirm_trash.as_ref() == Some(&p.path) {
            let target = path.clone();
            let note = self.trash_note(p);
            let known = note.is_some();
            block = block.child(question(
                tr!("Move {name} to the trash?", name = p.name),
                note.unwrap_or_else(|| self.unknown_note().into()),
                button_sm("prefix-trash-no", ButtonKind::Glass, tr!("Keep it")).on_click(cx.listener(|this, _, _, cx| {
                    this.prefixes.confirm_trash = None;
                    cx.notify();
                })),
                button_sm_enabled("prefix-trash-yes", ButtonKind::Danger, tr!("Move to trash"), known)
                    .when(known, |b| b.on_click(cx.listener(move |this, _, _, cx| this.trash_prefix(target.clone(), cx)))),
            ));
        }
        block
    }

    /// What trashing `p` changes; `None` until it is known.
    pub(super) fn trash_note(&self, p: &Prefix) -> Option<String> {
        let (names, hidden) = self.users(p);
        self.usage.loaded.then(|| match names.len() + hidden {
            0 => tr!("No game uses it. You can restore it from the trash.").into(),
            n => trn!(
                n,
                "The game that uses it gets a new, empty prefix the next time it starts. Its saves stored in this one go with it.",
                "The {n} games that use it get a new, empty prefix the next time they start. Their saves stored in this one go with it."
            ),
        })
    }
}
