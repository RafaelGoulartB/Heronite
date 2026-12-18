//! The searches the running extensions add to the palette
//! (`[[contributes.search]]`, answered by their `onSearch`).
//!
//! Each search is an entry of the palette; choosing it puts its keyword and
//! a space in the field. While the field starts with a search's keyword and
//! a space, the palette is in that search's scope ([`scope`]): it lists only
//! that search's answers, and what follows the keyword is the query. The
//! extension is given that query and nothing else: never what is typed
//! outside its scope, nor the Collection's search field.
//!
//! A query goes out once the typing pauses ([`PAUSE`]); an answer for a
//! query that is no longer in the field is dropped ([`SearchState::answer`]).
//! When two extensions name the same keyword, the first in the order of the
//! `palette.search` slot has it (the installed extensions' order, by id,
//! unless the slot holds one); one the user switched off leaves it to the
//! next. Console mode has no palette, so no search either.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::manifest::Manifest;
use heronite_ext::search::SearchItem;
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use heronite_themes::ExtThemeData;

use super::rank::{ItemRef, Results};
use super::sources::{Act, Entry, ExtArgs, Kind};
use crate::icons::Icon;
use crate::ui::hui::{self, contribution_slot, Contribution, ExtWhenGame};

/// How long the typing pauses before a query goes out.
pub(crate) const PAUSE: Duration = Duration::from_millis(250);

/// A search offered now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtSearch {
    pub ext_id: String,
    pub ext_name: String,
    /// Its `id` in the manifest.
    pub search_id: String,
    pub label: String,
    pub keyword: String,
    pub placeholder: Option<String>,
    pub icon: Option<String>,
}

/// The searches offered now, each keyword once: the running extensions' in
/// the user's order (`palette.search` slot), less those switched off and
/// those whose `when` does not hold. Only running extensions are in
/// `manifests`; a `when` reads the extension's own global data.
pub(crate) fn active(manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot, prefs: &BTreeMap<String, ExtSlotPrefs>) -> Vec<ExtSearch> {
    let mut data: Option<ExtThemeData> = None;
    let mut items = Vec::new();
    for m in manifests {
        for s in &m.contributes.search {
            if let Some(expr) = &s.when {
                let data = data.get_or_insert_with(|| ExtThemeData {
                    installed: std::sync::Arc::new(snapshot.installed_ids.clone()),
                    global: snapshot.global.clone(),
                    ..ExtThemeData::default()
                });
                if !hui::eval_ext_when(expr, &m.id, Some(data), ExtWhenGame::default()) {
                    continue;
                }
            }
            let search = ExtSearch {
                ext_id: m.id.clone(),
                ext_name: m.name.clone(),
                search_id: s.id.clone(),
                label: s.label.trim().to_owned(),
                keyword: s.keyword.clone(),
                placeholder: s.placeholder.as_deref().map(|p| p.trim().to_owned()),
                icon: s.icon.clone(),
            };
            items.push((contribution_slot(Contribution::Search, &m.id, &s.id).1, search));
        }
    }
    let slot = contribution_slot(Contribution::Search, "", "").0;
    let mut out: Vec<ExtSearch> = Vec::new();
    for (_, s) in hui::slots::apply_prefs(prefs.get(slot), items) {
        if !out.iter().any(|o| o.keyword == s.keyword) {
            out.push(s);
        }
    }
    out
}

/// The searches offered now.
pub(crate) fn current() -> Vec<ExtSearch> {
    active(&hui::cached_manifests(), &hui::cached_snapshot(), &hui::slots::prefs())
}

/// The search `field` is in, and its query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    /// Its index in the palette's searches.
    pub search: usize,
    /// What is typed after the keyword, as the extension is given it
    /// ([`heronite_ext::search::query_text`]); empty while nothing is.
    pub query: String,
}

/// The search whose scope `field` is in: it starts with the search's
/// keyword and a space. Only then is anything given to an extension, and
/// only what follows its own keyword.
pub(crate) fn scope(field: &str, searches: &[ExtSearch]) -> Option<Ask> {
    let (word, rest) = field.split_once(' ')?;
    let search = searches.iter().position(|s| s.keyword.eq_ignore_ascii_case(word))?;
    Some(Ask { search, query: heronite_ext::search::query_text(rest) })
}

/// What the palette knows of the search its field is in.
#[derive(Debug, Default)]
pub(crate) struct SearchState {
    /// The search and query the field asks for now.
    wanted: Option<Ask>,
    /// What the items (or the error) answer.
    shown: Option<Ask>,
    pub items: Vec<Entry>,
    /// Why the last call gave nothing (one short line).
    pub error: Option<String>,
}

impl SearchState {
    /// The field now reads `ask`; `true` when a call must go out for it.
    /// Leaving a search, or going to another, drops what the old one
    /// answered; a new query of the same search keeps the old items up while
    /// its answer is awaited.
    pub fn set(&mut self, ask: Option<Ask>) -> bool {
        if self.wanted == ask {
            return false;
        }
        if ask.as_ref().map(|a| a.search) != self.shown.as_ref().map(|a| a.search) {
            self.shown = None;
            self.items.clear();
            self.error = None;
        }
        self.wanted = ask;
        self.searching()
    }

    /// The search and query the field asks for now.
    pub fn wanted(&self) -> Option<&Ask> {
        self.wanted.as_ref()
    }

    /// A query is typed and its answer has not come yet.
    pub fn searching(&self) -> bool {
        self.wanted.as_ref().is_some_and(|w| !w.query.is_empty() && self.shown.as_ref() != Some(w))
    }

    /// The answer for `ask` came: kept when the field still asks for it
    /// (`true`), dropped when a newer query took its place.
    pub fn answer(&mut self, ask: &Ask, result: Result<Vec<Entry>, String>) -> bool {
        if self.wanted.as_ref() != Some(ask) {
            return false;
        }
        self.shown = Some(ask.clone());
        match result {
            Ok(items) => {
                self.items = items;
                self.error = None;
            }
            Err(why) => {
                self.items.clear();
                self.error = Some(why);
            }
        }
        true
    }
}

/// The palette's list in `search`'s scope: its answers under its label, or
/// nothing while no query is typed.
pub(super) fn results(search: &ExtSearch, state: &SearchState) -> Results {
    let mut out = Results::default();
    if state.wanted().is_none_or(|w| w.query.is_empty()) {
        return out;
    }
    let caption = if state.searching() { format!("{} \u{b7} {}", search.label, tr!("Searching\u{2026}")) } else { search.label.clone() };
    out.verbs = state.items.clone();
    out.push(&caption, (0..out.verbs.len()).map(ItemRef::Verb).collect());
    out
}

fn icon_of(name: Option<&str>, default: Icon) -> Icon {
    name.map_or(default, hui::ext_icon)
}

/// The palette's entry of `search`: its label, the extension's name, its
/// keyword where a shortcut shows.
pub(super) fn entry(search: &ExtSearch) -> Entry {
    let id = format!("ext-search:{}:{}", search.ext_id, search.search_id);
    let kw = format!("{} {} search extension", search.keyword, search.ext_name);
    let mut e = Entry::new(
        Kind::Action,
        Act::ExtSearch { keyword: search.keyword.clone() },
        id,
        &search.label,
        &search.ext_name,
        icon_of(search.icon.as_deref(), Icon::FaSearch),
        &kw,
    );
    e.shortcut = Some(search.keyword.clone().into());
    e
}

/// The entry of one item `search` answered.
pub(super) fn item_entry(search: &ExtSearch, item: SearchItem) -> Entry {
    let id = format!("ext-search:{}:{}:{}", search.ext_id, search.search_id, item.id);
    Entry::new(
        Kind::Action,
        Act::ExtResult { ext_id: search.ext_id.clone(), command: item.command, args: ExtArgs(item.args) },
        id,
        &item.title,
        item.subtitle.as_deref().unwrap_or(""),
        icon_of(item.icon.as_deref(), Icon::Extension),
        "",
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use heronite_data::ui_state::ExtSlotPrefs;
    use heronite_ext::manifest::Manifest;
    use heronite_ext::search::SearchItem;
    use heronite_ext::ExtSnapshot;
    use serde_json::json;

    use super::{active, entry, item_entry, results, scope, Ask, ExtSearch, SearchState};
    use crate::collection::palette::sources::{Act, ExtArgs};
    use crate::ui::hui::{contribution_slot, Contribution};

    fn manifest(id: &str, body: &str) -> Arc<Manifest> {
        let text = format!(
            "api = 1\nid = \"{id}\"\nname = \"Ext {id}\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
             [[contributes.commands]]\nid = \"open\"\nlabel = \"Open\"\n{body}"
        );
        Arc::new(heronite_ext::manifest::parse(&text).unwrap())
    }

    fn search_row(id: &str, keyword: &str, extra: &str) -> String {
        format!("[[contributes.search]]\nid = \"{id}\"\nlabel = \"Search {id}\"\nkeyword = \"{keyword}\"\n{extra}\n")
    }

    fn search(ext_id: &str, keyword: &str) -> ExtSearch {
        ExtSearch {
            ext_id: ext_id.into(),
            ext_name: format!("Ext {ext_id}"),
            search_id: keyword.into(),
            label: format!("Search {keyword}"),
            keyword: keyword.into(),
            placeholder: None,
            icon: None,
        }
    }

    fn ask(search: usize, query: &str) -> Option<Ask> {
        Some(Ask { search, query: query.into() })
    }

    fn found(search: &ExtSearch, titles: &[&str]) -> Vec<crate::collection::palette::Entry> {
        titles
            .iter()
            .map(|t| {
                let item = SearchItem {
                    id: (*t).into(),
                    title: (*t).into(),
                    subtitle: None,
                    icon: None,
                    command: "open".into(),
                    args: json!({ "id": t }),
                };
                item_entry(search, item)
            })
            .collect()
    }

    #[test]
    fn an_extension_is_given_only_what_is_typed_after_its_own_keyword() {
        let searches = [search("wiki-ext", "wiki"), search("notes-ext", "notes")];
        assert_eq!(scope("wiki mario kart", &searches), ask(0, "mario kart"));
        assert_eq!(scope("notes  shopping list  ", &searches), ask(1, "shopping list"));
        assert_eq!(scope("WIKI mario", &searches), ask(0, "mario"));
        // Only the keyword and a space: in its scope, with nothing to ask.
        assert_eq!(scope("wiki ", &searches), ask(0, ""));
        // Anything else typed in the palette reaches no extension.
        for other in ["", "wiki", "mario", "wikimario", "mario wiki kart", " wiki mario", "play wiki", "wik mario", "notes\tx"] {
            assert_eq!(scope(other, &searches), None, "{other:?}");
        }
        assert_eq!(scope("wiki mario", &[]), None, "no search, no scope");
        assert_eq!(scope(&format!("wiki {}", "a".repeat(300)), &searches).unwrap().query.len(), 200);
    }

    #[test]
    fn a_newer_query_takes_the_place_of_an_older_one_and_its_late_answer_is_dropped() {
        let s = search("wiki-ext", "wiki");
        let mut state = SearchState::default();
        assert!(state.set(ask(0, "mar")), "a query goes out");
        assert!(state.answer(&ask(0, "mar").unwrap(), Ok(found(&s, &["Mars"]))));
        assert!(state.set(ask(0, "mario")));
        // The old items stay up, marked as searching.
        assert!(state.searching());
        let r = results(&s, &state);
        assert_eq!(r.groups[0].caption, "Search wiki \u{b7} Searching\u{2026}");
        assert_eq!(r.verbs[0].title.as_ref(), "Mars");
        assert!(state.set(ask(0, "mario k")));
        // The answer for "mario" comes after "mario k" was typed: dropped.
        assert!(!state.answer(&ask(0, "mario").unwrap(), Ok(found(&s, &["Mario"]))));
        assert_eq!(state.items[0].title.as_ref(), "Mars");
        assert!(state.answer(&ask(0, "mario k").unwrap(), Ok(found(&s, &["Mario Kart", "Mario Kart 64"]))));
        let r = results(&s, &state);
        assert_eq!(r.groups[0].caption, "Search wiki");
        assert_eq!(r.verbs.iter().map(|e| e.title.to_string()).collect::<Vec<_>>(), ["Mario Kart", "Mario Kart 64"]);
        assert!(!state.set(ask(0, "mario k")), "the same query does not go out again");
        // A failure shows no items and says why.
        assert!(state.set(ask(0, "x")));
        assert!(state.answer(&ask(0, "x").unwrap(), Err("it did not finish within 5 s".into())));
        assert_eq!((results(&s, &state).count(), state.error.as_deref()), (0, Some("it did not finish within 5 s")));
        // Back to the keyword alone: nothing listed, nothing asked.
        assert!(!state.set(ask(0, "")));
        assert_eq!(results(&s, &state).count(), 0);
        // Out of the search: what it answered goes, and a late answer too.
        assert!(!state.set(None));
        assert!(state.items.is_empty() && state.wanted().is_none());
        assert!(!state.answer(&ask(0, "x").unwrap(), Ok(found(&s, &["late"]))));
    }

    #[test]
    fn choosing_a_search_s_entry_puts_its_keyword_in_the_field_and_an_answer_runs_its_command() {
        let mut s = search("wiki-ext", "wiki");
        s.icon = Some("book-open".into());
        let e = entry(&s);
        assert_eq!(e.act, Act::ExtSearch { keyword: "wiki".into() });
        assert_eq!((e.title.as_ref(), e.subtitle.as_ref()), ("Search wiki", "Ext wiki-ext"));
        assert_eq!(e.shortcut.as_ref().map(|k| k.as_ref()), Some("wiki"), "the keyword shows as a shortcut does");
        let item = &found(&s, &["Mario"])[0];
        assert_eq!(item.act, Act::ExtResult { ext_id: "wiki-ext".into(), command: "open".into(), args: ExtArgs(json!({ "id": "Mario" })) });
        assert_eq!(item.id.as_ref(), "ext-search:wiki-ext:wiki:Mario");
    }

    #[test]
    fn the_first_extension_in_order_has_a_keyword_and_a_switched_off_one_leaves_it_to_the_next() {
        let m = [manifest("aa", &search_row("pages", "wiki", "")), manifest("bb", &search_row("wiki", "wiki", ""))];
        let s = ExtSnapshot::default();
        let all = active(&m, &s, &BTreeMap::new());
        assert_eq!(all.len(), 1, "one search per keyword");
        assert_eq!((all[0].ext_id.as_str(), all[0].search_id.as_str()), ("aa", "pages"));
        let off = BTreeMap::from([(
            contribution_slot(Contribution::Search, "", "").0.to_owned(),
            ExtSlotPrefs { hidden: vec!["ext:aa.pages".into()], order: Vec::new() },
        )]);
        assert_eq!(active(&m, &s, &off)[0].ext_id, "bb");
    }

    #[test]
    fn a_search_is_offered_only_while_its_when_holds_and_only_for_a_running_extension() {
        // Turned off, removed, stopped or in safe mode: not among the manifests.
        assert!(active(&[], &ExtSnapshot::default(), &BTreeMap::new()).is_empty());
        let m = [manifest("aa", &search_row("pages", "wiki", "when = \"data.ready\"\nplaceholder = \"A page\""))];
        assert!(active(&m, &ExtSnapshot::default(), &BTreeMap::new()).is_empty());
        let mut ready = ExtSnapshot::default();
        ready.installed_ids.insert("aa".into());
        std::sync::Arc::make_mut(&mut ready.global).insert("aa.ready".into(), json!(true));
        let on = active(&m, &ready, &BTreeMap::new());
        assert_eq!(on[0].placeholder.as_deref(), Some("A page"));
    }
}
