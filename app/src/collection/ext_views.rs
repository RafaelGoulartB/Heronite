//! The running extensions' collections, filters and sort orders on the
//! desktop Collection (`[[contributes.collections]]`, `[[contributes.filters]]`
//! and `[[contributes.sorts]]`).
//!
//! What they read (a list of `data.publishList`, the values of a game-scoped
//! `[[data]]` key) is gathered into [`ExtViews`] once per change of the
//! published data (its epoch), of the running extensions, of the user's
//! switches or of the library (`sync_ext_views`, one check a frame), so
//! filtering thousands of games on every keystroke of the search reads plain
//! maps, never the extensions' store. Nothing goes to an extension: it is not
//! told what the user picks.
//!
//! The picks are kept in the UI state as a smart group's are: a collection in
//! `smart_groups` (`ext:<extension id>.<collection id>`), a filter's value in
//! `ext_filters`, a sort order in `ext_sort`. Once the installed extensions
//! are read, the picks of one that is gone (off, removed, stopped after
//! errors, safe mode) or switched off in Settings are dropped, on screen and
//! in the saved views, as a deleted smart group's are.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::text::locale_cmp;
use heronite_data::ui_state::{ExtSlotPrefs, UiState, EXT_SORT_LISTED};
use heronite_data::CollectionGame;
use heronite_ext::library_views::FilterKind;
use heronite_ext::manifest::{DataType, Manifest};
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use heronite_themes::ExtThemeData;
use serde_json::Value;

use super::CollectionView;
use crate::icons::Icon;
use crate::ui::hui::{self, contribution_slot, Contribution, ExtWhenGame};

/// How the id of an extension's collection, filter or sort order starts.
const EXT_PREFIX: &str = "ext:";

/// The id is an extension's collection, filter or sort order.
pub(super) fn is_ext_id(id: &str) -> bool {
    id.starts_with(EXT_PREFIX)
}

/// What the running extensions offer, as last gathered.
#[derive(Default)]
pub(super) struct ExtViews {
    /// In the user's order (`collection.collections` slot), as each kind.
    pub collections: Vec<Collection>,
    pub filters: Vec<Filter>,
    pub sorts: Vec<Sort>,
}

pub(super) struct Collection {
    /// `ext:<extension id>.<collection id>`.
    pub id: String,
    pub ext_name: String,
    pub label: String,
    pub icon: Icon,
    /// Its `when` holds: the menus and the palette offer it.
    pub offered: bool,
    /// Its list was published since its extension started.
    published: bool,
    /// The place of each game of the list (the first, for a key given twice).
    order: HashMap<String, usize>,
    /// Games of the library in it (those it does not have, or does not
    /// show, left out).
    pub count: usize,
}

impl Collection {
    pub fn has(&self, key: &str) -> bool {
        self.order.contains_key(key)
    }

    /// A pick of it narrows the Collection: it is offered and its list was
    /// published. Until then the Collection is not emptied by an extension
    /// that has not answered yet.
    pub fn narrows(&self) -> bool {
        self.offered && self.published
    }
}

pub(super) struct Filter {
    /// `ext:<extension id>.<filter id>`.
    pub id: String,
    pub ext_name: String,
    pub label: String,
    pub offered: bool,
    /// A value of its key was published since its extension started.
    published: bool,
    /// A `bool` key: one switch (its one choice is `"true"`).
    pub switch: bool,
    /// The value of each game that has one, by game key (`"true"` for a
    /// switch's games; a status's text).
    values: HashMap<String, String>,
    /// In the order offered: an enum's `values`, a status's texts as
    /// published (sorted).
    pub choices: Vec<FilterChoice>,
    /// The values are the manifest's (a switch, an enum): another one is
    /// dropped from the saved filters.
    fixed: bool,
}

impl Filter {
    /// A pick of it narrows the Collection (see [`Collection::narrows`]).
    pub fn narrows(&self) -> bool {
        self.offered && self.published
    }

    /// The game `key` passes the filter set to `value`.
    pub fn keeps(&self, key: &str, value: &str) -> bool {
        self.values.get(key).is_some_and(|v| v == value)
    }

    /// `value` may stay picked.
    fn knows(&self, value: &str) -> bool {
        !self.fixed || self.choices.iter().any(|c| c.value == value)
    }

    /// How a pick of `value` reads in a chip or the palette: the label of a
    /// switch, "Handheld: Verified" for a choice.
    pub fn pick_label(&self, value: &str) -> String {
        if self.switch {
            return self.label.clone();
        }
        let choice = self.choices.iter().find(|c| c.value == value).map_or_else(|| title_case(value), |c| c.label.clone());
        format!("{}: {choice}", self.label)
    }
}

pub(super) struct FilterChoice {
    pub value: String,
    pub label: String,
    /// Games of the library with it.
    pub count: usize,
}

pub(super) struct Sort {
    /// `ext:<extension id>.<sort id>`.
    pub id: String,
    pub ext_name: String,
    pub label: String,
    pub offered: bool,
    /// A `number` key (else a `string` one).
    pub numeric: bool,
    values: HashMap<String, SortValue>,
}

enum SortValue {
    Number(f64),
    Text(String),
}

/// The order of the Collection an extension gives.
pub(super) enum ExtOrder<'a> {
    /// "As listed": the list of the one collection picked.
    Listed(&'a Collection),
    By(&'a Sort),
}

impl ExtOrder<'_> {
    pub fn label(&self) -> String {
        match self {
            Self::Listed(_) => tr!("As listed").to_owned(),
            Self::By(s) => s.label.clone(),
        }
    }

    /// The order's words, as the built-in sorts' ("Lowest first").
    pub fn direction(&self, descending: bool) -> &'static str {
        let (natural, turned) = match self {
            Self::Listed(_) => (tr!("As listed"), tr!("Reversed")),
            Self::By(s) if s.numeric => (tr!("Lowest first"), tr!("Highest first")),
            Self::By(_) => (tr!("A → Z"), tr!("Z → A")),
        };
        if descending {
            turned
        } else {
            natural
        }
    }

    /// `a` before `b`: by the list's place or the value, turned around when
    /// `descending`; a game without one goes last in both directions, then
    /// by title.
    pub fn compare(&self, a: &CollectionGame, b: &CollectionGame, descending: bool) -> Ordering {
        let by = match self {
            Self::Listed(c) => missing_last(c.order.get(&a.key), c.order.get(&b.key), |x, y| x.cmp(y), descending),
            Self::By(s) => missing_last(s.values.get(&a.key), s.values.get(&b.key), compare_values, descending),
        };
        by.then_with(|| locale_cmp(&a.title, &b.title))
    }
}

fn compare_values(a: &SortValue, b: &SortValue) -> Ordering {
    match (a, b) {
        (SortValue::Number(x), SortValue::Number(y)) => x.total_cmp(y),
        (SortValue::Text(x), SortValue::Text(y)) => locale_cmp(x, y),
        // One key has one type; a number goes first should one slip in.
        (SortValue::Number(_), SortValue::Text(_)) => Ordering::Less,
        (SortValue::Text(_), SortValue::Number(_)) => Ordering::Greater,
    }
}

fn missing_last<T>(a: Option<T>, b: Option<T>, cmp: impl Fn(T, T) -> Ordering, descending: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) if descending => cmp(a, b).reverse(),
        (Some(a), Some(b)) => cmp(a, b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// "playable" → "Playable", "not yet" → "Not Yet".
pub(super) fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if start {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        start = c.is_whitespace();
    }
    out
}

impl ExtViews {
    pub fn collection(&self, id: &str) -> Option<&Collection> {
        self.collections.iter().find(|c| c.id == id)
    }

    pub fn filter(&self, id: &str) -> Option<&Filter> {
        self.filters.iter().find(|f| f.id == id)
    }

    pub fn sort(&self, id: &str) -> Option<&Sort> {
        self.sorts.iter().find(|s| s.id == id)
    }

    /// The collection `id` while a pick of it narrows the Collection.
    pub fn narrowing(&self, id: &str) -> Option<&Collection> {
        self.collection(id).filter(|c| c.narrows())
    }

    /// The game `key` passes every filter of `picked` (value by filter id)
    /// that narrows the Collection; the others let every game through.
    pub fn filters_keep(&self, picked: &BTreeMap<String, String>, key: &str) -> bool {
        picked.iter().all(|(id, value)| self.filter(id).filter(|f| f.narrows()).is_none_or(|f| f.keeps(key, value)))
    }

    /// Nothing is offered now.
    pub fn nothing_offered(&self) -> bool {
        !self.collections.iter().any(|c| c.offered) && !self.filters.iter().any(|f| f.offered)
    }

    /// The collection "As listed" orders by: the one collection picked, with
    /// no other collection, smart group or category beside it (they would
    /// bring games that are not in its list).
    pub fn listed(&self, ui: &UiState) -> Option<&Collection> {
        let mut picked = ui.smart_groups.iter();
        let (Some(id), None, true) = (picked.next(), picked.next(), ui.categories.is_empty()) else { return None };
        self.collection(id)
    }

    /// The order an extension gives the Collection now; `None`: the built-in
    /// sort's (none picked, or the picked one is not offered now, or "As
    /// listed" while its collection does not narrow).
    pub fn order(&self, ui: &UiState) -> Option<ExtOrder<'_>> {
        match ui.ext_sort.as_deref()? {
            EXT_SORT_LISTED => self.listed(ui).and_then(|c| self.narrowing(&c.id)).map(ExtOrder::Listed),
            id => self.sort(id).filter(|s| s.offered).map(ExtOrder::By),
        }
    }
}

/// Gathers what `manifests` (the running extensions) offer from `snapshot`,
/// less what is switched off in `prefs`; `in_library` says whether the
/// Collection shows a game (for the counts). `before` is what was gathered
/// last: a list or key published then and emptied since stays published.
pub(super) fn build(
    manifests: &[Arc<Manifest>],
    snapshot: &ExtSnapshot,
    prefs: &BTreeMap<String, ExtSlotPrefs>,
    in_library: &dyn Fn(&str) -> bool,
    before: &ExtViews,
) -> ExtViews {
    let data =
        ExtThemeData { installed: Arc::new(snapshot.installed_ids.clone()), global: snapshot.global.clone(), ..ExtThemeData::default() };
    let holds =
        |m: &Manifest, when: Option<&str>| when.is_none_or(|expr| hui::eval_ext_when(expr, &m.id, Some(&data), ExtWhenGame::default()));
    // One pass over the games' values for every key a filter or sort reads.
    let mut wanted: HashMap<String, HashMap<String, Value>> = HashMap::new();
    for m in manifests {
        for from in m.contributes.filters.iter().map(|f| &f.from).chain(m.contributes.sorts.iter().map(|s| &s.from)) {
            wanted.entry(format!("{}.{from}", m.id)).or_default();
        }
    }
    if !wanted.is_empty() {
        for ((game, full), value) in snapshot.game.iter() {
            if let Some(values) = wanted.get_mut(full) {
                values.insert(game.clone(), value.clone());
            }
        }
    }
    let values_of = |m: &Manifest, from: &str| wanted.get(&format!("{}.{from}", m.id));

    let mut collections = Vec::new();
    let mut filters = Vec::new();
    let mut sorts = Vec::new();
    for m in manifests {
        for c in &m.contributes.collections {
            let list = snapshot.get_list(&m.id, &c.from);
            let mut order = HashMap::new();
            for (i, key) in list.unwrap_or_default().iter().enumerate() {
                order.entry(key.clone()).or_insert(i);
            }
            let count = order.keys().filter(|k| in_library(k)).count();
            let id = contribution_slot(Contribution::Collection, &m.id, &c.id).1;
            // The store keeps no empty list: one emptied since is still published.
            let published = list.is_some() || before.collection(&id).is_some_and(|c| c.published);
            collections.push((
                id.clone(),
                Collection {
                    id,
                    ext_name: m.name.clone(),
                    label: c.label.clone(),
                    icon: c.icon.as_deref().map_or(Icon::Extension, hui::ext_icon),
                    offered: holds(m, c.when.as_deref()),
                    published,
                    order,
                    count,
                },
            ));
        }
        for f in &m.contributes.filters {
            let Some(key) = m.data_key(&f.from) else { continue };
            let Some(kind) = FilterKind::of(key.kind) else { continue };
            let switch = kind == FilterKind::Switch;
            let raw = values_of(m, &f.from);
            let mut values: HashMap<String, String> = HashMap::new();
            for (game, v) in raw.into_iter().flatten() {
                let picked = match (key.kind, v) {
                    (DataType::Bool, Value::Bool(true)) => Some("true".to_owned()),
                    (DataType::Enum, Value::String(s)) => Some(s.clone()),
                    (DataType::Status, Value::Object(o)) => o.get("text").and_then(Value::as_str).map(str::to_owned),
                    _ => None,
                };
                if let Some(picked) = picked.filter(|p| !p.is_empty()) {
                    values.insert(game.clone(), picked);
                }
            }
            let offered_values: Vec<String> = match key.kind {
                DataType::Bool => vec!["true".to_owned()],
                DataType::Enum => key.values.clone(),
                _ => {
                    let texts: BTreeSet<&String> = values.values().collect();
                    let mut texts: Vec<String> = texts.into_iter().cloned().collect();
                    texts.sort_by(|a, b| locale_cmp(a, b));
                    texts
                }
            };
            let choices = offered_values
                .into_iter()
                .map(|value| FilterChoice {
                    label: if switch { f.label.clone() } else { title_case(&value) },
                    count: values.iter().filter(|(game, v)| **v == value && in_library(game)).count(),
                    value,
                })
                .collect();
            let id = contribution_slot(Contribution::Filter, &m.id, &f.id).1;
            let published = raw.is_some_and(|r| !r.is_empty()) || before.filter(&id).is_some_and(|f| f.published);
            let filter = Filter {
                id: id.clone(),
                ext_name: m.name.clone(),
                label: f.label.clone(),
                offered: holds(m, f.when.as_deref()),
                published,
                switch,
                values,
                choices,
                fixed: key.kind != DataType::Status,
            };
            filters.push((id, filter));
        }
        for s in &m.contributes.sorts {
            let Some(key) = m.data_key(&s.from) else { continue };
            let numeric = key.kind == DataType::Number;
            let values = values_of(m, &s.from)
                .into_iter()
                .flatten()
                .filter_map(|(game, v)| {
                    let value = match v {
                        Value::Number(n) => SortValue::Number(n.as_f64()?),
                        Value::String(t) => SortValue::Text(t.clone()),
                        _ => return None,
                    };
                    Some((game.clone(), value))
                })
                .collect();
            let id = contribution_slot(Contribution::Sort, &m.id, &s.id).1;
            sorts.push((
                id.clone(),
                Sort { id, ext_name: m.name.clone(), label: s.label.clone(), offered: holds(m, s.when.as_deref()), numeric, values },
            ));
        }
    }
    ExtViews {
        collections: switched_on(prefs, Contribution::Collection, collections),
        filters: switched_on(prefs, Contribution::Filter, filters),
        sorts: switched_on(prefs, Contribution::Sort, sorts),
    }
}

/// `items` (by slot item id) less those switched off, in the user's order.
fn switched_on<T>(prefs: &BTreeMap<String, ExtSlotPrefs>, kind: Contribution, items: Vec<(String, T)>) -> Vec<T> {
    let slot = contribution_slot(kind, "", "").0;
    hui::slots::apply_prefs(prefs.get(slot), items).into_iter().map(|(_, item)| item).collect()
}

/// Drops from `ui` (and its saved views) the extensions' picks `views` do
/// not have: a collection, a filter or a value of it, a sort order. True when
/// one went.
pub(super) fn prune_picks(ui: &mut UiState, views: &ExtViews) -> bool {
    let collections = ui.prune_smart_groups(|id| !is_ext_id(id) || views.collection(id).is_some());
    let rest =
        ui.prune_ext(|id, value| views.filter(id).is_some_and(|f| f.knows(value)), |id| id == EXT_SORT_LISTED || views.sort(id).is_some());
    collections || rest
}

/// What [`ExtViews`] were last gathered from.
#[derive(Default, PartialEq, Eq)]
pub(super) struct BuiltFrom {
    epoch: u64,
    manifests: Vec<usize>,
    prefs: u64,
    library: usize,
    settled: bool,
}

impl CollectionView {
    /// Gathers [`ExtViews`] again when what they read changed (one check a
    /// frame, from `render`), drops the picks of what is gone once the
    /// installed extensions are read, and lists the games again when an
    /// extension's pick is on.
    pub(super) fn sync_ext_views(&mut self, cx: &mut Context<Self>) {
        let snapshot = hui::cached_snapshot();
        let manifests = hui::cached_manifests();
        // Until the installed extensions are read, none of them runs yet:
        // nothing the user picked of theirs is dropped.
        let settled = crate::services::extensions::extensions_started(cx).is_some_and(|s| !s.read(cx).loading());
        let from = BuiltFrom {
            epoch: snapshot.epoch,
            manifests: manifests.iter().map(|m| Arc::as_ptr(m) as usize).collect(),
            prefs: hui::slots::generation(),
            library: self.lib.as_ref().map_or(0, |l| Arc::as_ptr(l) as usize),
            settled,
        };
        if from == self.ext_views_from {
            return;
        }
        self.ext_views_from = from;
        self.ext_settled = settled;
        let lib = self.lib.clone();
        let in_library = |key: &str| lib.as_ref().is_some_and(|l| l.get(key).is_some());
        self.ext_views = Rc::new(build(&manifests, &snapshot, &hui::slots::prefs(), &in_library, &self.ext_views));
        if self.prune_ext_picks() {
            // Not written from `render`: saved shortly after.
            self.ui_focus_dirty = true;
            self.schedule_ui_save(cx);
        }
        if self.ext_picked() {
            self.refresh_groups();
        }
    }

    /// An extension's collection, filter or sort order is picked.
    fn ext_picked(&self) -> bool {
        self.ui.smart_groups.iter().any(|id| is_ext_id(id)) || !self.ui.ext_filters.is_empty() || self.ui.ext_sort.is_some()
    }

    /// Drops the picks of what the running extensions no longer offer (gone,
    /// or switched off), on screen and in the saved views; nothing until the
    /// installed extensions are read. True when one went.
    fn prune_ext_picks(&mut self) -> bool {
        self.ext_settled && prune_picks(&mut self.ui, &self.ext_views)
    }

    /// The smart group (or extension's collection) `id` may stay picked:
    /// one that exists, or an extension's while the installed extensions are
    /// still being read.
    pub(super) fn keeps_group_pick(&self, id: &str) -> bool {
        if is_ext_id(id) {
            !self.ext_settled || self.ext_views.collection(id).is_some()
        } else {
            self.smart_groups.get(id).is_some()
        }
    }

    /// `g` passes every extension's filter that is on; one that does not
    /// narrow (not gathered, not offered, or nothing published for it yet)
    /// lets every game through.
    pub(super) fn ext_filters_keep(&self, g: &CollectionGame) -> bool {
        self.ext_views.filters_keep(&self.ui.ext_filters, &g.key)
    }

    /// Picks `value` of the extension's filter `id`, or clears it (`None`,
    /// or the value already picked).
    pub(super) fn toggle_ext_filter(&mut self, id: &str, value: Option<&str>, cx: &mut Context<Self>) {
        let next = value.filter(|v| self.ui.ext_filters.get(id).map(String::as_str) != Some(*v));
        self.ui.set_ext_filter(id, next);
        self.save_ui();
        self.refresh_groups();
        self.scroll_list_to_top();
        cx.notify();
    }

    /// After a collection was picked or dropped: picking the one collection
    /// sorts as listed; once it is no longer the one, its order goes (the
    /// sort picked before is back).
    pub(super) fn follow_listed_sort(&mut self, picked: &str) {
        let listed = self.ext_views.listed(&self.ui).is_some_and(|c| c.id == picked);
        if listed && self.ui.smart_groups.contains(picked) {
            self.ui.ext_sort = Some(EXT_SORT_LISTED.to_owned());
        } else if self.ui.ext_sort.as_deref() == Some(EXT_SORT_LISTED) && self.ext_views.listed(&self.ui).is_none() {
            self.ui.ext_sort = None;
        }
    }

    /// The sort shown in the menus: its icon and its name.
    pub(super) fn sort_shown(&self) -> (Icon, SharedString) {
        match self.ext_views.order(&self.ui) {
            Some(o) => (if matches!(o, ExtOrder::Listed(_)) { Icon::ViewList } else { Icon::Extension }, o.label().into()),
            None => (super::view_menu::organize::sort_icon(self.ui.sort), super::view_menu::organize::sort_label(self.ui.sort).into()),
        }
    }

    /// The sort's direction as shown: its arrow and its words.
    pub(super) fn sort_direction_shown(&self) -> (Icon, &'static str) {
        let descending = self.ui.sort_descending;
        match self.ext_views.order(&self.ui) {
            Some(o) => (if descending { Icon::ArrowDownward } else { Icon::ArrowUpward }, o.direction(descending)),
            None => {
                use super::view_menu::organize::{sort_direction, sort_direction_icon};
                (sort_direction_icon(self.ui.sort, descending), sort_direction(self.ui.sort, descending))
            }
        }
    }
}

#[cfg(test)]
#[path = "ext_views_tests.rs"]
pub(in crate::collection) mod tests;
