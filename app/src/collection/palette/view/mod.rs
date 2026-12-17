mod preview;
mod render;

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_images::ImageRef;

use super::ext_search::{self, ExtSearch, SearchState};
use super::rank::{actions_list, search, Filter, ItemRef, Results};
use super::sources::{Act, Entry};

/// Where the palette is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    InApp,
    Launcher,
}

/// What a palette opens with.
pub(crate) struct Setup {
    pub entries: Rc<Vec<Entry>>,
    /// Ids run lately, most recent first.
    pub recent: Rc<Vec<String>>,
    /// Each game's cover chain, by key.
    pub covers: Rc<HashMap<SharedString, Vec<ImageRef>>>,
    /// Where the image cache is.
    pub data_paths: DataPaths,
    pub mode: Mode,
    /// The extensions' searches it offers (`ext_search.rs`).
    pub searches: Rc<Vec<ExtSearch>>,
}

#[derive(Clone, Debug)]
pub(crate) enum PaletteEvent {
    /// Run `act`; `id` goes to the history.
    Run {
        act: Act,
        id: SharedString,
    },
    OpenGame(String),
    Close,
}

const ROW_H: f32 = 38.;
const CAPTION_H: f32 = 30.;
const LIST_PAD: f32 = 6.;
/// Room for about nine rows (and a caption); the rest scrolls.
const LIST_MAX_H: f32 = 9. * ROW_H + CAPTION_H;
const PANEL_W: f32 = 620.;
const INPUT_H: f32 = 54.;
const FOOTER_H: f32 = 42.;
const TOP: f32 = 90.;
fn root_placeholder() -> &'static str {
    tr!("Type a command, page or game\u{2026}")
}

/// The second level: one game's actions.
struct GameLevel {
    title: SharedString,
    entries: Rc<Vec<Entry>>,
    /// The main list as it was, restored by [`PaletteView::back`].
    root_query: String,
    root_selected: usize,
}

pub(crate) struct PaletteView {
    mode: Mode,
    entries: Rc<Vec<Entry>>,
    recent: Rc<Vec<String>>,
    game: Option<GameLevel>,
    input: Entity<InputState>,
    query: String,
    filter: Filter,
    results: Results,
    selected: usize,
    scroll: ScrollHandle,
    covers: preview::Covers,
    searches: Rc<Vec<ExtSearch>>,
    /// The search the field is in, and what it answered.
    search: SearchState,
    /// The pause before a query goes out, then the call (a newer query drops it).
    search_task: Option<Task<()>>,
    _sub: Subscription,
}

impl EventEmitter<PaletteEvent> for PaletteView {}

impl PaletteView {
    pub fn new(setup: Setup, query: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Setup { entries, recent, covers, data_paths, mode, searches } = setup;
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_placeholder(root_placeholder(), window, cx);
            s.set_value(query.to_string(), window, cx);
            s
        });
        let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _window, cx| {
            if matches!(ev, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                if value != this.query {
                    this.query = value;
                    this.recompute(cx);
                }
            }
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        let mut this = Self {
            mode,
            entries,
            recent,
            game: None,
            input,
            query: query.to_string(),
            filter: Filter::All,
            results: Results::default(),
            selected: 0,
            scroll: ScrollHandle::new(),
            covers: preview::Covers::new(covers, data_paths),
            searches,
            search: SearchState::default(),
            search_task: None,
            _sub: sub,
        };
        this.update_search(cx);
        this.results = this.rank();
        this
    }

    fn rank(&self) -> Results {
        if let Some(g) = &self.game {
            return actions_list(&g.entries, &self.query, &self.recent, &g.title);
        }
        // In an extension's search: its answers only.
        if let Some(s) = self.search.wanted().and_then(|w| self.searches.get(w.search)) {
            return ext_search::results(s, &self.search);
        }
        search(&self.entries, &self.query, self.filter, &self.recent)
    }

    /// The search the field is in now ([`ext_search::scope`]); asks it once
    /// the typing pauses when its query changed.
    fn update_search(&mut self, cx: &mut Context<Self>) {
        let ask = if self.game.is_none() { ext_search::scope(&self.query, &self.searches) } else { None };
        if self.search.set(ask) {
            self.ask_search(cx);
        } else if !self.search.searching() {
            self.search_task = None;
        }
    }

    fn ask_search(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.search.wanted().cloned() else { return };
        let Some(search) = self.searches.get(ask.search).cloned() else { return };
        // Replacing the task drops the one of the older query: its answer, should
        // it still come, is not waited for.
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ext_search::PAUSE).await;
            let call = this.update(cx, |_, cx| {
                crate::services::extensions::extensions_started(cx)
                    .map(|svc| svc.update(cx, |svc, cx| svc.search(&search.ext_id, &search.search_id, &ask.query, cx)))
            });
            let Ok(call) = call else { return };
            let answer = match call {
                Some(call) => call.await,
                None => Err("extensions are not running".to_owned()),
            };
            let entries = answer.map(|a| a.items.into_iter().map(|item| ext_search::item_entry(&search, item)).collect());
            this.update(cx, |this, cx| {
                if this.search.answer(&ask, entries) {
                    this.show_search_answer(cx);
                }
            })
            .ok();
        }));
    }

    /// Lists what the search answered; a row the user moved to stays selected.
    fn show_search_answer(&mut self, cx: &mut Context<Self>) {
        let kept = (self.selected != 0).then(|| self.selected_entry().map(|e| e.id.clone())).flatten();
        self.results = self.rank();
        let ids: Vec<SharedString> = self.results.items().map(|i| self.entry(i).id.clone()).collect();
        self.selected = reselect(&ids, kept.as_ref(), 0);
        self.reveal_selected();
        cx.notify();
    }

    /// Puts `keyword` and a space in the field: the palette is in that search's scope.
    pub fn enter_search(&mut self, keyword: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.query = format!("{keyword} ");
        self.filter = Filter::All;
        let value = self.query.clone();
        self.input.update(cx, |s, cx| s.set_value(value, window, cx));
        self.recompute(cx);
    }

    /// What the list says when it has no row: the search's placeholder while
    /// nothing is typed after its keyword, "Searching…" while its answer is
    /// awaited, "No results" (and why, after a failure) once it came.
    pub(super) fn empty_text(&self) -> (SharedString, Option<SharedString>) {
        let Some((wanted, s)) = self.search.wanted().and_then(|w| Some((w, self.searches.get(w.search)?))) else {
            let text = if self.query.trim().is_empty() { tr!("Nothing to show here") } else { tr!("No results") };
            return (text.into(), None);
        };
        if wanted.query.is_empty() {
            return (s.placeholder.clone().unwrap_or_else(|| s.label.clone()).into(), None);
        }
        if self.search.searching() {
            return (tr!("Searching\u{2026}").into(), None);
        }
        (tr!("No results").into(), self.search.error.clone().map(Into::into))
    }

    fn recompute(&mut self, cx: &mut Context<Self>) {
        self.update_search(cx);
        self.results = self.rank();
        self.selected = 0;
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn entry(&self, r: ItemRef) -> &Entry {
        match (r, &self.game) {
            (ItemRef::Entry(i), Some(g)) => &g.entries[i],
            (ItemRef::Entry(i), None) => &self.entries[i],
            (ItemRef::Verb(i), _) => &self.results.verbs[i],
        }
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.results.items().nth(self.selected).map(|i| self.entry(i))
    }

    fn selected_span(&self) -> Option<(f32, f32)> {
        let mut y = LIST_PAD;
        let mut n = 0;
        for g in &self.results.groups {
            let cap_top = y;
            y += CAPTION_H;
            for k in 0..g.items.len() {
                if n == self.selected {
                    return Some((if k == 0 { cap_top } else { y }, y + ROW_H));
                }
                y += ROW_H;
                n += 1;
            }
        }
        None
    }

    fn content_h(&self) -> f32 {
        let mut h = 2. * LIST_PAD;
        for g in &self.results.groups {
            h += CAPTION_H + ROW_H * g.items.len() as f32;
        }
        h
    }

    fn reveal_selected(&mut self) {
        let Some((top, bottom)) = self.selected_span() else { return };
        // The list as drawn: shorter than its most in a short window.
        let drawn = f32::from(self.scroll.bounds().size.height);
        let view_h = if drawn > 0. { drawn } else { self.content_h().min(LIST_MAX_H) };
        let shown = f32::from(-self.scroll.offset().y);
        let new = if top < shown {
            top
        } else if bottom > shown + view_h {
            bottom - view_h
        } else {
            return;
        };
        self.scroll.set_offset(point(px(0.), px(-new)));
    }

    /// Moves the selection by `delta` rows, wrapping around.
    pub(super) fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.results.count() as isize;
        if n == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(n) as usize;
        self.reveal_selected();
        cx.notify();
    }

    /// Next / previous filter (the main list only).
    pub(super) fn cycle_filter(&mut self, back: bool, cx: &mut Context<Self>) {
        if self.game.is_some() {
            return;
        }
        self.filter = if back { self.filter.prev() } else { self.filter.next() };
        self.recompute(cx);
    }

    fn set_filter(&mut self, f: Filter, cx: &mut Context<Self>) {
        if self.filter != f {
            self.filter = f;
            self.recompute(cx);
        }
    }

    /// Runs the selected item.
    pub fn activate(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.selected_entry() else { return };
        if e.disabled.is_some() {
            return;
        }
        let act = match self.mode {
            Mode::InApp => e.act.clone(),
            Mode::Launcher => super::launcher::enter_act(e),
        };
        let ev = match act {
            Act::GameActions(key) => PaletteEvent::OpenGame(key),
            act => PaletteEvent::Run { act, id: e.id.clone() },
        };
        cx.emit(ev);
    }

    fn show_in_app(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected_entry().and_then(|e| e.game_key()).map(str::to_string) else { return };
        cx.emit(PaletteEvent::Run { act: Act::SelectGame(key.clone()), id: format!("game:{key}").into() });
    }

    pub fn set_entries(&mut self, entries: Rc<Vec<Entry>>, covers: Rc<HashMap<SharedString, Vec<ImageRef>>>, cx: &mut Context<Self>) {
        self.entries = entries;
        self.covers.set_chains(covers);
        if self.game.is_none() {
            // A row the user moved to stays selected; else the new best match.
            let kept = (self.selected != 0).then(|| self.selected_entry().map(|e| e.id.clone())).flatten();
            self.recompute(cx);
            if let Some(i) = kept.and_then(|id| self.results.items().position(|i| self.entry(i).id == id)) {
                self.selected = i;
                self.reveal_selected();
            }
        }
    }

    pub fn refresh_entries(&mut self, entries: Rc<Vec<Entry>>, game_entries: Option<Vec<Entry>>, cx: &mut Context<Self>) {
        let kept = self.selected_entry().map(|e| e.id.clone());
        self.entries = entries;
        if let (Some(g), Some(v)) = (self.game.as_mut(), game_entries) {
            g.entries = Rc::new(v);
        }
        self.results = self.rank();
        let ids: Vec<SharedString> = self.results.items().map(|i| self.entry(i).id.clone()).collect();
        self.selected = reselect(&ids, kept.as_ref(), self.selected);
        self.reveal_selected();
        cx.notify();
    }

    /// What the main list knows of the game under `key`.
    pub fn game_bits_of(&self, key: &str) -> Option<super::sources::GameBits> {
        self.entries.iter().find(|e| matches!(&e.act, Act::SelectGame(k) if k == key)).and_then(|e| e.game.clone())
    }

    pub fn launcher_size() -> Size<Pixels> {
        size(px(PANEL_W + preview::PANE_W), px(INPUT_H + LIST_MAX_H + FOOTER_H + 2.))
    }

    /// The footer's height (the quick launcher puts its notice above it).
    pub fn footer_height() -> Pixels {
        px(FOOTER_H)
    }

    pub fn open_selected_game(&mut self, cx: &mut Context<Self>) -> bool {
        if self.game.is_some() {
            return false;
        }
        let Some(key) = self.selected_entry().and_then(|e| e.game_key()).map(str::to_string) else { return false };
        cx.emit(PaletteEvent::OpenGame(key));
        true
    }

    /// The second level, for the game `title` (entries from `action_entries`).
    pub fn show_game(&mut self, title: SharedString, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let (root_query, root_selected) = match self.game.take() {
            Some(g) => (g.root_query, g.root_selected),
            None => (std::mem::take(&mut self.query), self.selected),
        };
        self.query.clear();
        let placeholder = tr!("Search the actions of {title}\u{2026}", title);
        self.game = Some(GameLevel { title, entries: Rc::new(entries), root_query, root_selected });
        self.input.update(cx, |s, cx| {
            s.set_value(String::new(), window, cx);
            s.set_placeholder(placeholder, window, cx);
        });
        self.recompute(cx);
    }

    /// Back to the main list from a game's actions; `false` when on it.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.game.take() else { return false };
        self.query = g.root_query.clone();
        self.input.update(cx, |s, cx| {
            s.set_value(g.root_query, window, cx);
            s.set_placeholder(root_placeholder(), window, cx);
        });
        self.update_search(cx);
        self.results = self.rank();
        self.selected = g.root_selected.min(self.results.count().saturating_sub(1));
        self.reveal_selected();
        cx.notify();
        true
    }

    pub fn key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &ks.modifiers;
        let key = ks.key.as_str();
        if m.control && !m.alt && !m.platform && !m.shift && key == "enter" {
            self.open_selected_game(cx);
            return true;
        }
        if m.control || m.alt || m.platform {
            return false;
        }
        match key {
            "escape" => {
                if !self.back(window, cx) {
                    cx.emit(PaletteEvent::Close);
                }
            }
            // In the empty box of a game's actions: back to the main list.
            "backspace" if self.in_game() && self.query_is_empty() => {
                self.back(window, cx);
            }
            // On a game: its actions (else the input moves its caret).
            "right" => return self.open_selected_game(cx),
            "up" => self.move_selection(-1, cx),
            "down" => self.move_selection(1, cx),
            "pageup" => self.move_selection(-8, cx),
            "pagedown" => self.move_selection(8, cx),
            "tab" => self.cycle_filter(m.shift, cx),
            "enter" if m.shift && self.mode == Mode::Launcher => self.show_in_app(cx),
            "enter" => self.activate(cx),
            _ => return false,
        }
        true
    }

    pub fn in_game(&self) -> bool {
        self.game.is_some()
    }

    pub fn query_is_empty(&self) -> bool {
        self.query.is_empty()
    }

    /// Currently listed titles (tests and debugging).
    #[allow(dead_code)]
    pub fn listed(&self) -> Vec<String> {
        self.results.items().map(|i| self.entry(i).title.to_string()).collect()
    }
}

fn reselect(ids: &[SharedString], kept: Option<&SharedString>, old: usize) -> usize {
    kept.and_then(|k| ids.iter().position(|id| id == k)).unwrap_or(old.min(ids.len().saturating_sub(1)))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` macro would shadow `#[test]`.
    use super::reselect;
    use gpui_kit::SharedString;

    #[test]
    fn the_selected_row_stays_selected_when_the_rows_are_made_again() {
        let ids: Vec<SharedString> = ["game:a", "game:b:primary", "game:c"].into_iter().map(SharedString::from).collect();
        assert_eq!(reselect(&ids, Some(&"game:b:primary".into()), 0), 1);
        assert_eq!(reselect(&ids, Some(&"game:b:settings".into()), 2), 2);
        assert_eq!(reselect(&ids, Some(&"gone".into()), 7), 2);
        assert_eq!(reselect(&[], None, 3), 0);
    }
}
