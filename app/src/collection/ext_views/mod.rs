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
use serde_json::Value;

mod gather;

pub(super) use gather::BuiltFrom;

use super::CollectionView;
use crate::icons::Icon;
use crate::ui::hui::{self, contribution_slot, holds_in, Contribution};

const EXT_PREFIX: &str = "ext:";

pub(super) fn is_ext_id(id: &str) -> bool {
    id.starts_with(EXT_PREFIX)
}

#[derive(Default)]
pub(super) struct ExtViews {
    pub collections: Vec<Collection>,
    pub filters: Vec<Filter>,
    pub sorts: Vec<Sort>,
}

pub(super) struct Collection {
    pub id: String,
    pub ext_name: String,
    pub label: String,
    pub icon: Icon,
    pub offered: bool,
    published: bool,
    order: HashMap<String, usize>,
    pub count: usize,
}

impl Collection {
    pub fn has(&self, key: &str) -> bool {
        self.order.contains_key(key)
    }

    /// True once offered and published (avoids emptying the list before the extension responds).
    pub fn narrows(&self) -> bool {
        self.offered && self.published
    }
}

pub(super) struct Filter {
    pub id: String,
    pub ext_name: String,
    pub label: String,
    pub offered: bool,
    published: bool,
    pub switch: bool,
    values: HashMap<String, String>,
    pub choices: Vec<FilterChoice>,
}

impl Filter {
    pub fn narrows(&self) -> bool {
        self.offered && self.published
    }

    pub fn keeps(&self, key: &str, value: &str) -> bool {
        self.values.get(key).is_some_and(|v| v == value)
    }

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
    pub count: usize,
}

pub(super) struct Sort {
    pub id: String,
    pub ext_name: String,
    pub label: String,
    pub offered: bool,
    pub numeric: bool,
    ranks: HashMap<String, usize>,
}

enum SortValue {
    Number(f64),
    Text(String),
}

pub(super) enum ExtOrder<'a> {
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

    pub fn narrowing(&self, id: &str) -> Option<&Collection> {
        self.collection(id).filter(|c| c.narrows())
    }

    pub fn filters_keep(&self, picked: &BTreeMap<String, String>, key: &str) -> bool {
        picked.iter().all(|(id, value)| self.filter(id).filter(|f| f.narrows()).is_none_or(|f| f.keeps(key, value)))
    }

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

    pub fn nothing_offered(&self) -> bool {
        !self.collections.iter().any(|c| c.offered) && !self.filters.iter().any(|f| f.offered)
    }

    /// The single picked collection eligible for "As listed" ordering (no other groups or categories active).
    pub fn listed(&self, ui: &UiState) -> Option<&Collection> {
        let mut picked = ui.smart_groups.iter();
        let (Some(id), None, true) = (picked.next(), picked.next(), ui.categories.is_empty()) else { return None };
        self.collection(id)
    }

    pub fn order(&self, ui: &UiState) -> Option<ExtOrder<'_>> {
        match ui.ext_sort.as_deref()? {
            EXT_SORT_LISTED => self.listed(ui).and_then(|c| self.narrowing(&c.id)).map(ExtOrder::Listed),
            id => self.sort(id).filter(|s| s.offered).map(ExtOrder::By),
        }
    }
}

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

const MAX_STATUS_CHOICES: usize = 32;

/// Caps `status` filter choices to the most frequent values to avoid pill/palette clutter.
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

fn read_keys(manifests: &[Arc<Manifest>]) -> HashSet<String> {
    let mut keys = HashSet::new();
    for m in manifests {
        for from in m.contributes.filters.iter().map(|f| &f.from).chain(m.contributes.sorts.iter().map(|s| &s.from)) {
            keys.insert(format!("{}.{from}", m.id));
        }
    }
    keys
}

fn switched_on<T>(prefs: &BTreeMap<String, ExtSlotPrefs>, kind: Contribution, items: Vec<(String, T)>) -> Vec<T> {
    let slot = contribution_slot(kind, "", "").0;
    hui::slots::apply_prefs(prefs.get(slot), items).into_iter().map(|(_, item)| item).collect()
}

impl CollectionView {
    pub(super) fn ext_filters_keep(&self, g: &CollectionGame) -> bool {
        self.ext_views.filters_keep(&self.ui.ext_filters, &g.key)
    }

    pub(super) fn toggle_ext_filter(&mut self, id: &str, value: Option<&str>, cx: &mut Context<Self>) {
        let next = value.filter(|v| self.ui.ext_filters.get(id).map(String::as_str) != Some(*v));
        self.ui.set_ext_filter(id, next);
        self.save_ui();
        self.refresh_groups();
        self.scroll_list_to_top();
        cx.notify();
    }

    pub(super) fn follow_listed_sort(&mut self, picked: &str) {
        let listed = self.ext_views.listed(&self.ui).is_some_and(|c| c.id == picked);
        if listed && self.ui.smart_groups.contains(picked) {
            self.ui.sort_as_listed();
        } else if self.ext_views.listed(&self.ui).is_none() {
            self.ui.end_sort_as_listed();
        }
    }

    pub(super) fn sort_shown(&self) -> (Icon, SharedString) {
        match self.ext_views.order(&self.ui) {
            Some(o) => (if matches!(o, ExtOrder::Listed(_)) { Icon::ViewList } else { Icon::Extension }, o.label().into()),
            None => match self.active_column_sort() {
                Some(field) => (Icon::ViewList, self.column_label(field)),
                None => (super::view_menu::organize::sort_icon(self.ui.sort), super::view_menu::organize::sort_label(self.ui.sort).into()),
            },
        }
    }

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
