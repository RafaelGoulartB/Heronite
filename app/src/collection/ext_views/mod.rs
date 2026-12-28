//! The running extensions' collections, filters and sort orders on the
//! desktop Collection (`[[contributes.collections]]`, `[[contributes.filters]]`
//! and `[[contributes.sorts]]`).
//!
//! What they read (a list of `data.publishList`, the values of a game-scoped
//! `[[data]]` key, the global values their `when` reads) is gathered into
//! [`ExtViews`] once per change of it, of the running extensions, of the
//! user's switches or of the library (`sync_ext_views`, one check a frame),
//! so filtering thousands of games on every keystroke of the search reads
//! plain maps, never the extensions' store; a publish of anything else (an
//! other key, an other extension's) gathers nothing. Nothing goes to an
//! extension: it is not told what the user picks.
//!
//! The picks are kept in the UI state as a smart group's are: a collection in
//! `smart_groups` (`ext:<extension id>.<collection id>`), a filter's value in
//! `ext_filters`, a sort order in `ext_sort`. A pick of what is not gathered
//! here (its extension does not run) applies nothing; which picks stay saved
//! is `ext_picks.rs`'s.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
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

mod gather;

pub(super) use gather::BuiltFrom;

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
    /// published (sorted; the most frequent ones, [`status_choices`]).
    pub choices: Vec<FilterChoice>,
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
    /// The rank of each game of the library with a value, lower first
    /// (equal values share one): a list sorts on these, not on the values.
    ranks: HashMap<String, usize>,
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

    /// The rank of the game `key`, lower first: its place in the list, or
    /// its value's ([`heronite_data::collection::RankedOrder`] turns it
    /// around and puts a game without one last).
    pub fn rank(&self, key: &str) -> Option<usize> {
        match self {
            Self::Listed(c) => c.order.get(key).copied(),
            Self::By(s) => s.ranks.get(key).copied(),
        }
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

/// Dense ranks of `values` by game: equal values share one.
fn ranks(mut values: Vec<(String, SortValue)>) -> HashMap<String, usize> {
    values.sort_by(|a, b| compare_values(&a.1, &b.1));
    let mut out = HashMap::with_capacity(values.len());
    let (mut rank, mut prev) = (0, None);
    for (game, value) in values {
        if prev.as_ref().is_some_and(|p| compare_values(p, &value).is_ne()) {
            rank += 1;
        }
        out.insert(game, rank);
        prev = Some(value);
    }
    out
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

    /// Whether the games listed for `ui`'s picks differ from those `before`
    /// listed: a picked collection's or filter's games, whether it narrows,
    /// the extension's order.
    pub fn changes_list(&self, before: &ExtViews, ui: &UiState) -> bool {
        fn collection<'a>(v: &'a ExtViews, id: &str) -> Option<&'a HashMap<String, usize>> {
            v.narrowing(id).map(|c| &c.order)
        }
        fn filter<'a>(v: &'a ExtViews, id: &str) -> Option<&'a HashMap<String, String>> {
            v.filter(id).filter(|f| f.narrows()).map(|f| &f.values)
        }
        let order = match (self.order(ui), before.order(ui)) {
            (None, None) => true,
            (Some(ExtOrder::Listed(a)), Some(ExtOrder::Listed(b))) => a.order == b.order,
            (Some(ExtOrder::By(a)), Some(ExtOrder::By(b))) => a.id == b.id && a.ranks == b.ranks,
            _ => false,
        };
        !order
            || ui.smart_groups.iter().filter(|id| is_ext_id(id)).any(|id| collection(self, id) != collection(before, id))
            || ui.ext_filters.keys().any(|id| filter(self, id) != filter(before, id))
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
    let holds = holds_in(snapshot);
    // One pass over the games' values for every key a filter or sort reads.
    let mut wanted: HashMap<String, HashMap<String, Value>> = read_keys(manifests).into_iter().map(|k| (k, HashMap::new())).collect();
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
            // Games of the library with each value, in one pass.
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for (game, v) in &values {
                *counts.entry(v.as_str()).or_default() += usize::from(in_library(game));
            }
            let offered_values: Vec<String> = match key.kind {
                DataType::Bool => vec!["true".to_owned()],
                DataType::Enum => key.values.clone(),
                _ => status_choices(&counts),
            };
            let choices = offered_values
                .into_iter()
                .map(|value| FilterChoice {
                    label: if switch { f.label.clone() } else { title_case(&value) },
                    count: counts.get(value.as_str()).copied().unwrap_or(0),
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
            };
            filters.push((id, filter));
        }
        for s in &m.contributes.sorts {
            let Some(key) = m.data_key(&s.from) else { continue };
            let numeric = key.kind == DataType::Number;
            let values = values_of(m, &s.from)
                .into_iter()
                .flatten()
                .filter(|(game, _)| in_library(game))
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
                Sort {
                    id,
                    ext_name: m.name.clone(),
                    label: s.label.clone(),
                    offered: holds(m, s.when.as_deref()),
                    numeric,
                    ranks: ranks(values),
                },
            ));
        }
    }
    ExtViews {
        collections: switched_on(prefs, Contribution::Collection, collections),
        filters: switched_on(prefs, Contribution::Filter, filters),
        sorts: switched_on(prefs, Contribution::Sort, sorts),
    }
}

/// The most texts a `status` filter offers as choices.
const MAX_STATUS_CHOICES: usize = 32;

/// A `status` filter's choices from the games of the library with each text
/// (`counts`): every text, or the [`MAX_STATUS_CHOICES`] most frequent ones
/// when there are more (each is a pill of the View menu and an entry of the
/// palette), in the texts' order.
fn status_choices(counts: &HashMap<&str, usize>) -> Vec<String> {
    let by_text = |a: &str, b: &str| locale_cmp(a, b).then_with(|| a.cmp(b));
    let mut texts: Vec<(&str, usize)> = counts.iter().map(|(text, n)| (*text, *n)).collect();
    if texts.len() > MAX_STATUS_CHOICES {
        texts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| by_text(a.0, b.0)));
        texts.truncate(MAX_STATUS_CHOICES);
    }
    texts.sort_by(|a, b| by_text(a.0, b.0));
    texts.into_iter().map(|(text, _)| text.to_owned()).collect()
}

/// Whether a contribution's `when` holds against its extension's global
/// data in `snapshot`.
fn holds_in(snapshot: &ExtSnapshot) -> impl Fn(&Manifest, Option<&str>) -> bool {
    let data =
        ExtThemeData { installed: Arc::new(snapshot.installed_ids.clone()), global: snapshot.global.clone(), ..ExtThemeData::default() };
    move |m, when| when.is_none_or(|expr| hui::eval_ext_when(expr, &m.id, Some(&data), ExtWhenGame::default()))
}

/// The `<extension id>.<key>` the filters and sort orders read.
fn read_keys(manifests: &[Arc<Manifest>]) -> HashSet<String> {
    let mut keys = HashSet::new();
    for m in manifests {
        for from in m.contributes.filters.iter().map(|f| &f.from).chain(m.contributes.sorts.iter().map(|s| &s.from)) {
            keys.insert(format!("{}.{from}", m.id));
        }
    }
    keys
}

/// `items` (by slot item id) less those switched off, in the user's order.
fn switched_on<T>(prefs: &BTreeMap<String, ExtSlotPrefs>, kind: Contribution, items: Vec<(String, T)>) -> Vec<T> {
    let slot = contribution_slot(kind, "", "").0;
    hui::slots::apply_prefs(prefs.get(slot), items).into_iter().map(|(_, item)| item).collect()
}

impl CollectionView {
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
            self.ui.sort_as_listed();
        } else if self.ext_views.listed(&self.ui).is_none() {
            self.ui.end_sort_as_listed();
        }
    }

    /// The sort shown in the menus: its icon and its name.
    pub(super) fn sort_shown(&self) -> (Icon, SharedString) {
        match self.ext_views.order(&self.ui) {
            Some(o) => (if matches!(o, ExtOrder::Listed(_)) { Icon::ViewList } else { Icon::Extension }, o.label().into()),
            None => match self.active_column_sort() {
                Some(field) => (Icon::ViewList, self.column_label(field)),
                None => (super::view_menu::organize::sort_icon(self.ui.sort), super::view_menu::organize::sort_label(self.ui.sort).into()),
            },
        }
    }

    /// The sort's direction as shown: its arrow and its words.
    pub(super) fn sort_direction_shown(&self) -> (Icon, &'static str) {
        let descending = self.ui.sort_descending;
        match self.ext_views.order(&self.ui) {
            Some(o) => (if descending { Icon::ArrowDownward } else { Icon::ArrowUpward }, o.direction(descending)),
            None => {
                use super::view_menu::organize::{sort_direction, sort_direction_icon};
                if let Some(field) = self.active_column_sort() {
                    return if field.descending(descending) {
                        (Icon::ArrowDownward, tr!("Descending"))
                    } else {
                        (Icon::ArrowUpward, tr!("Ascending"))
                    };
                }
                (sort_direction_icon(self.ui.sort, descending), sort_direction(self.ui.sort, descending))
            }
        }
    }
}

#[cfg(test)]
pub(in crate::collection) mod tests;
