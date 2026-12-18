//! An extension's own search in the command palette
//! (`[[contributes.search]]`, the `onSearch` handler): how a `keyword` is
//! written, the words the palette keeps for itself, what the handler is
//! given and how much time it has, and how its answer is read.
//!
//! The palette sends a search only what is typed after its own keyword
//! (`wiki mario` gives the search `wiki` the query `mario`), never the
//! user's other searches. The answer is `{ items: [...] }`; an item that
//! breaks a rule is left out (and said why), the others still show.

use std::time::Duration;

use heronite_package::id::{check_text, one_line};
use serde_json::{json, Value};

use crate::manifest::Manifest;
use crate::supervisor::{InvokeOptions, TURN_BUDGET_EVENT};

/// The handler the palette calls.
pub const HANDLER: &str = "onSearch";
/// The most searches one manifest declares.
pub const MAX_SEARCHES: usize = 8;
/// The most characters of a query the handler is given.
pub const MAX_QUERY: usize = 200;
/// The most items an answer shows; the rest are left out.
pub const MAX_ITEMS: usize = 20;
/// The most characters of an item's `title`.
pub const MAX_TITLE: usize = 120;
/// The most characters of an item's `subtitle`.
pub const MAX_SUBTITLE: usize = 240;
/// The most bytes of an item's `args`, as JSON.
pub const MAX_ARGS: usize = 2048;
/// The most characters of an item's `id`.
pub const MAX_ITEM_ID: usize = 128;
/// How long one call may take, its host calls included.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// The limits of an `onSearch` call: each turn as `onCommand`'s, the whole
/// call [`TIMEOUT`].
pub const fn options() -> InvokeOptions {
    InvokeOptions::new(TURN_BUDGET_EVENT, TIMEOUT)
}

/// Words the palette reads itself when they start what is typed (`play
/// elden`, `hades settings`): no search may take one as its keyword, so
/// typing them never sends anything to an extension. A test of the app keeps
/// this list and the palette's own together.
pub const RESERVED_KEYWORDS: &[&str] = &[
    "play",
    "launch",
    "run",
    "jogar",
    "iniciar",
    "executar",
    "stop",
    "kill",
    "close",
    "parar",
    "encerrar",
    "fechar",
    "install",
    "download",
    "instalar",
    "baixar",
    "settings",
    "config",
    "configure",
    "options",
    "configuracoes",
    "configuracao",
    "configurar",
    "opcoes",
    "open",
    "folder",
    "abrir",
    "pasta",
    "fav",
    "favourite",
    "favorite",
    "unfavourite",
    "unfavorite",
    "favorito",
    "favoritar",
    "desfavoritar",
    "hide",
    "unhide",
    "ocultar",
    "mostrar",
    "esconder",
    "log",
    "logs",
    "registro",
    "actions",
    "menu",
    "acoes",
];

/// Checks a search's `keyword`: 2 to 16 characters of `a`-`z`, `0`-`9` and
/// `-`, starting with a letter, and not one of [`RESERVED_KEYWORDS`]. The
/// error says what is wrong, without the field's name.
pub fn check_keyword(keyword: &str) -> Result<(), String> {
    let shown = one_line(&keyword.chars().take(40).collect::<String>());
    let well_formed = (2..=16).contains(&keyword.len())
        && keyword.starts_with(|c: char| c.is_ascii_lowercase())
        && keyword.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !well_formed {
        return Err(format!(
            "\"{shown}\" is not a keyword: 2 to 16 characters of a to z, 0 to 9 and -, starting with a letter, such as wiki"
        ));
    }
    if RESERVED_KEYWORDS.contains(&keyword) {
        return Err(format!(
            "\"{shown}\" is a word the command palette reads itself (as in \"{shown} <game>\"), so it cannot start a search; pick another"
        ));
    }
    Ok(())
}

/// What is typed after a keyword, as the handler is given it: trimmed, at
/// most [`MAX_QUERY`] characters.
pub fn query_text(typed: &str) -> String {
    typed.trim().chars().take(MAX_QUERY).collect::<String>().trim_end().to_owned()
}

/// The payload of an `onSearch` call.
pub fn payload(search_id: &str, query: &str) -> Value {
    json!({ "search": search_id, "query": query })
}

/// One item of an answer, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    /// An icon name as the contributions take them (`None`: the default).
    pub icon: Option<String>,
    /// One of the extension's `[[contributes.commands]]`.
    pub command: String,
    /// Given to the command as `onCommand`'s `args` (`null` without).
    pub args: Value,
}

/// An answer, read: the items that show, and why the others were left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchAnswer {
    pub items: Vec<SearchItem>,
    /// One line for each item left out (for the log).
    pub dropped: Vec<String>,
}

/// Reads what `m`'s `onSearch` answered. An answer that is not
/// `{ items: [...] }` is an error; past [`MAX_ITEMS`] the items are cut, and
/// an item that breaks a rule is left out.
pub fn read_answer(m: &Manifest, answer: &Value) -> Result<SearchAnswer, String> {
    let Some(items) = answer.get("items").and_then(Value::as_array) else {
        return Err("onSearch did not answer { items: [...] }".to_owned());
    };
    let mut out = SearchAnswer::default();
    if items.len() > MAX_ITEMS {
        out.dropped.push(format!("{} items past the first {MAX_ITEMS} were left out", items.len() - MAX_ITEMS));
    }
    for (i, item) in items.iter().take(MAX_ITEMS).enumerate() {
        match read_item(m, item) {
            Ok(item) if out.items.iter().any(|o| o.id == item.id) => {
                out.dropped.push(format!("items[{i}]: the id \"{}\" is given twice", one_line(&item.id)));
            }
            Ok(item) => out.items.push(item),
            Err(why) => out.dropped.push(format!("items[{i}]: {why}")),
        }
    }
    Ok(out)
}

fn read_item(m: &Manifest, item: &Value) -> Result<SearchItem, String> {
    if !item.is_object() {
        return Err("an item is an object { id, title, command }".to_owned());
    }
    let id = match item.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err("id is missing (a string)".to_owned()),
    };
    check_text("id", &id, MAX_ITEM_ID, false)?;
    let title = item.get("title").and_then(Value::as_str).ok_or("title is missing (a string)")?;
    check_text("title", title, MAX_TITLE, false)?;
    let subtitle = match item.get("subtitle") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) => {
            check_text("subtitle", s, MAX_SUBTITLE, false)?;
            Some(s.clone())
        }
        Some(_) => return Err("subtitle is not a string".to_owned()),
    };
    // An icon the contributions do not take shows the default one.
    let icon = item.get("icon").and_then(Value::as_str).and_then(|s| crate::manifest::icon("icon", Some(s)).ok().flatten());
    let command = item.get("command").and_then(Value::as_str).ok_or("command is missing (a string)")?;
    if !m.contributes.commands.iter().any(|c| c.id == command) {
        return Err(format!(
            "command \"{}\" is none of its [[contributes.commands]]",
            one_line(&command.chars().take(80).collect::<String>())
        ));
    }
    let args = item.get("args").cloned().unwrap_or(Value::Null);
    let size = serde_json::to_string(&args).map_or(usize::MAX, |s| s.len());
    if size > MAX_ARGS {
        return Err(format!("args is {size} bytes of JSON, more than {MAX_ARGS}"));
    }
    Ok(SearchItem { id, title: title.to_owned(), subtitle, icon, command: command.to_owned(), args })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{check_keyword, options, payload, query_text, read_answer, MAX_ITEMS};
    use crate::manifest::{parse, Manifest};

    fn manifest() -> Manifest {
        parse(
            "api = 1\nid = \"wiki\"\nname = \"Wiki\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
             [[contributes.commands]]\nid = \"open-page\"\nlabel = \"Open a page\"\n",
        )
        .unwrap()
    }

    fn item(id: usize) -> serde_json::Value {
        json!({ "id": format!("p{id}"), "title": format!("Page {id}"), "command": "open-page", "args": { "id": id } })
    }

    #[test]
    fn a_keyword_is_a_short_lowercase_word_the_palette_does_not_read_itself() {
        for ok in ["wiki", "ab", "my-notes", "x1", "abcdefghijklmnop"] {
            assert_eq!(check_keyword(ok), Ok(()), "{ok}");
        }
        for bad in ["w", "Wiki", "1wiki", "-wiki", "wi ki", "wiki:", "abcdefghijklmnopq", "", "wíki"] {
            assert!(check_keyword(bad).unwrap_err().contains("is not a keyword"), "{bad}");
        }
        for own in ["play", "settings", "open", "hide", "jogar"] {
            assert!(check_keyword(own).unwrap_err().contains("a word the command palette reads itself"), "{own}");
        }
    }

    #[test]
    fn the_query_is_trimmed_and_cut_to_200_characters() {
        assert_eq!(query_text("  mario kart  "), "mario kart");
        assert_eq!(query_text(&"é".repeat(300)).chars().count(), 200);
        assert_eq!(query_text(&format!("{} b", "a".repeat(199))), "a".repeat(199));
        assert_eq!(payload("pages", "mario"), json!({ "search": "pages", "query": "mario" }));
    }

    #[test]
    fn the_handler_has_the_turns_of_on_command_and_five_seconds_in_all() {
        let o = options();
        assert_eq!((o.turn_budget.as_millis(), o.timeout.as_secs()), (500, 5));
        assert_eq!(o.turn_budget, crate::supervisor::InvokeOptions::command().turn_budget);
    }

    #[test]
    fn an_answer_is_cut_at_20_items() {
        let items: Vec<_> = (0..25).map(item).collect();
        let a = read_answer(&manifest(), &json!({ "items": items })).unwrap();
        assert_eq!(a.items.len(), MAX_ITEMS);
        assert_eq!(a.items[19].title, "Page 19");
        assert_eq!(a.dropped, ["5 items past the first 20 were left out"]);
    }

    #[test]
    fn an_item_that_breaks_a_rule_is_left_out_and_the_others_show() {
        let mut bad_title = item(1);
        bad_title["title"] = json!("Page\u{200b}1");
        let a = read_answer(&manifest(), &json!({ "items": [item(0), bad_title, item(2)] })).unwrap();
        assert_eq!(a.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["p0", "p2"]);
        assert_eq!(a.dropped, ["items[1]: title has invisible formatting characters"]);
        assert_eq!(a.items[0].args, json!({ "id": 0 }));
        assert_eq!(a.items[0].subtitle, None);
    }

    #[test]
    fn an_item_whose_command_the_extension_does_not_have_is_left_out() {
        let mut other = item(1);
        other["command"] = json!("delete-everything");
        let a = read_answer(&manifest(), &json!({ "items": [other] })).unwrap();
        assert!(a.items.is_empty());
        assert_eq!(a.dropped, ["items[0]: command \"delete-everything\" is none of its [[contributes.commands]]"]);
    }

    #[test]
    fn an_item_with_args_over_2048_bytes_is_left_out() {
        let mut big = item(1);
        big["args"] = json!({ "text": "x".repeat(2048) });
        let mut fits = item(2);
        fits["args"] = json!("x".repeat(2046));
        let a = read_answer(&manifest(), &json!({ "items": [big, fits] })).unwrap();
        assert_eq!(a.items.len(), 1);
        assert_eq!(a.items[0].id, "p2");
        assert!(a.dropped[0].starts_with("items[0]: args is 2059 bytes of JSON, more than 2048"), "{:?}", a.dropped);
    }

    #[test]
    fn titles_subtitles_ids_and_icons_are_checked() {
        let m = manifest();
        let one = |extra: serde_json::Value| {
            let mut it = item(0);
            for (k, v) in extra.as_object().unwrap() {
                it[k] = v.clone();
            }
            read_answer(&m, &json!({ "items": [it] })).unwrap()
        };
        assert!(one(json!({ "title": "x".repeat(121) })).dropped[0].contains("title is longer than 120 characters"));
        assert!(one(json!({ "subtitle": "x".repeat(241) })).dropped[0].contains("subtitle is longer than 240 characters"));
        assert!(one(json!({ "subtitle": "two\nlines" })).dropped[0].contains("subtitle has control characters"));
        assert_eq!(one(json!({ "subtitle": "A summary" })).items[0].subtitle.as_deref(), Some("A summary"));
        assert!(one(json!({ "title": null })).dropped[0].contains("title is missing"));
        assert_eq!(one(json!({ "id": 42 })).items[0].id, "42");
        assert_eq!(one(json!({ "icon": "search" })).items[0].icon.as_deref(), Some("search"));
        assert_eq!(one(json!({ "icon": "Not An Icon" })).items[0].icon, None, "an unknown icon shows the default");
        let twice = read_answer(&m, &json!({ "items": [item(0), item(0)] })).unwrap();
        assert_eq!((twice.items.len(), twice.dropped[0].as_str()), (1, "items[1]: the id \"p0\" is given twice"));
    }

    #[test]
    fn an_answer_that_is_not_a_list_of_items_shows_nothing() {
        for bad in [json!(null), json!([item(0)]), json!({ "items": "p0" }), json!({ "results": [] })] {
            assert_eq!(read_answer(&manifest(), &bad).unwrap_err(), "onSearch did not answer { items: [...] }");
        }
        assert_eq!(read_answer(&manifest(), &json!({ "items": [] })).unwrap().items, []);
    }
}
