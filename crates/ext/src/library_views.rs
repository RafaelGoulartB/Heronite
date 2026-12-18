//! The ways an extension offers to look at the library on the desktop
//! (`[[contributes.collections]]`, `[[contributes.filters]]` and
//! `[[contributes.sorts]]`): what each reads of what the extension publishes,
//! and the rules of the manifest.
//!
//! All three read only the data the extension publishes already (a list of
//! `data.publishList`, the values of a game-scoped `[[data]]` key). The
//! extension is never told that the user picked one of them.

use crate::manifest::{
    err, expression, icon, line, local_id, reads_game, shown, unique, CollectionContribution, Contributes, DataKey, DataScope, DataType,
    FilterContribution, SortContribution,
};
use crate::ExtError;

/// The most entries of each kind one manifest declares.
pub const MAX_PER_KIND: usize = 16;
/// The most characters of a `label`.
pub const MAX_LABEL: usize = 40;
/// The most characters of a list id (`data.publishList`).
pub const MAX_LIST_ID: usize = 64;

/// How a filter offers a `[[data]]` key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    /// A `bool` key: one switch, the games whose value is true.
    Switch,
    /// An `enum` key (its `values`) or a `status` key (the texts published):
    /// one choice per value.
    Choices,
}

impl FilterKind {
    /// What a filter on a key of type `t` is; `None` for a type a filter
    /// does not take.
    pub fn of(t: DataType) -> Option<Self> {
        match t {
            DataType::Bool => Some(Self::Switch),
            DataType::Enum | DataType::Status => Some(Self::Choices),
            DataType::Number | DataType::String | DataType::Color | DataType::List => None,
        }
    }
}

/// Whether a sort order takes a key of type `t`.
pub fn sortable(t: DataType) -> bool {
    matches!(t, DataType::Number | DataType::String)
}

/// A list id as `data.publishList` takes it: lowercase letters, digits, `-`,
/// `_` and `.`, at most [`MAX_LIST_ID`] characters.
pub fn is_list_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_LIST_ID && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}

/// The name of a type as a manifest writes it.
fn type_name(t: DataType) -> &'static str {
    match t {
        DataType::Bool => "bool",
        DataType::Number => "number",
        DataType::String => "string",
        DataType::Enum => "enum",
        DataType::Color => "color",
        DataType::List => "list",
        DataType::Status => "status",
    }
}

/// Checks the three kinds of `c` against the manifest's `[[data]]`.
pub(crate) fn check(c: &Contributes, data: &[DataKey]) -> Result<(), ExtError> {
    check_collections(&c.collections)?;
    check_filters(&c.filters, data)?;
    check_sorts(&c.sorts, data)
}

/// The rules every entry of `kind` shares: at most [`MAX_PER_KIND`], an id
/// given once, a label, and a `when` that never reads a game.
fn check_common<'a>(
    kind: &str,
    what: &str,
    entries: impl ExactSizeIterator<Item = (&'a str, &'a str, Option<&'a str>)> + Clone,
) -> Result<(), ExtError> {
    let at = format!("contributes.{kind}");
    if entries.len() > MAX_PER_KIND {
        return Err(err(format!("{at} lists more than {MAX_PER_KIND} {kind}")));
    }
    for (id, label, when) in entries.clone() {
        local_id(&format!("{at}.id"), id)?;
        line(&format!("{at}.{id}.label"), label, MAX_LABEL)?;
        let field = format!("{at}.{id}.when");
        expression(&field, when)?;
        if when.is_some_and(reads_game) {
            return Err(err(format!("{field} reads a game; {what} is the same for every game, so it may read only the extension's data")));
        }
    }
    unique(&at, entries.map(|(id, _, _)| id))
}

fn check_collections(collections: &[CollectionContribution]) -> Result<(), ExtError> {
    let entries = collections.iter().map(|c| (c.id.as_str(), c.label.as_str(), c.when.as_deref()));
    check_common("collections", "a collection", entries)?;
    for c in collections {
        let at = format!("contributes.collections.{}", c.id);
        icon(&format!("{at}.icon"), c.icon.as_deref())?;
        if !is_list_id(&c.from) {
            return Err(err(format!(
                "{at}.from: \"{}\" is not a list id such as backlog (lowercase letters, digits, -, _ and ., at most {MAX_LIST_ID}), \
                 the list the script publishes with data.publishList",
                shown(&c.from)
            )));
        }
    }
    Ok(())
}

/// The `[[data]]` key `from` names, which must be game-scoped.
fn game_key<'a>(at: &str, from: &str, data: &'a [DataKey]) -> Result<&'a DataKey, ExtError> {
    match data.iter().find(|d| d.key == from) {
        Some(d) if d.scope == DataScope::Game => Ok(d),
        Some(_) => {
            Err(err(format!("{at}.from: \"{}\" is a [[data]] key whose scope is not game; it must be scope = \"game\"", shown(from))))
        }
        None => Err(err(format!("{at}.from: \"{}\" names no [[data]] key", shown(from)))),
    }
}

fn check_filters(filters: &[FilterContribution], data: &[DataKey]) -> Result<(), ExtError> {
    let entries = filters.iter().map(|f| (f.id.as_str(), f.label.as_str(), f.when.as_deref()));
    check_common("filters", "a filter", entries)?;
    for f in filters {
        let at = format!("contributes.filters.{}", f.id);
        let key = game_key(&at, &f.from, data)?;
        if FilterKind::of(key.kind).is_none() {
            return Err(err(format!(
                "{at}.from: \"{}\" is a [[data]] key of type {}; a filter takes a bool, enum or status key",
                key.key,
                type_name(key.kind)
            )));
        }
    }
    Ok(())
}

fn check_sorts(sorts: &[SortContribution], data: &[DataKey]) -> Result<(), ExtError> {
    let entries = sorts.iter().map(|s| (s.id.as_str(), s.label.as_str(), s.when.as_deref()));
    check_common("sorts", "a sort order", entries)?;
    for s in sorts {
        let at = format!("contributes.sorts.{}", s.id);
        let key = game_key(&at, &s.from, data)?;
        if !sortable(key.kind) {
            return Err(err(format!(
                "{at}.from: \"{}\" is a [[data]] key of type {}; a sort order takes a number or string key",
                key.key,
                type_name(key.kind)
            )));
        }
    }
    Ok(())
}
