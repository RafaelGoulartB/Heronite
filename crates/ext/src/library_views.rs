use crate::manifest::{
    err, expression, icon, line, local_id, opt_line, reads_game, shown, unique, CollectionContribution, CommandContribution, Contributes,
    DataKey, DataScope, DataType, FilterContribution, GameField, GameFieldTone, SortContribution,
};
use crate::ExtError;

pub const MAX_PER_KIND: usize = 16;
const MAX_GAME_FIELDS: usize = 8;
pub(crate) const MAX_FIELD_TOOLTIP: usize = 120;
pub const MAX_LABEL: usize = 40;
pub const MAX_LIST_ID: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    Switch,
    Choices,
}

impl FilterKind {
    pub fn of(t: DataType) -> Option<Self> {
        match t {
            DataType::Bool => Some(Self::Switch),
            DataType::Enum | DataType::Status => Some(Self::Choices),
            DataType::Number | DataType::String | DataType::Color | DataType::List => None,
        }
    }
}

pub fn sortable(t: DataType) -> bool {
    matches!(t, DataType::Number | DataType::String)
}

pub fn is_list_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_LIST_ID && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}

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

pub(crate) fn check(c: &mut Contributes, data: &[DataKey]) -> Result<(), ExtError> {
    check_game_fields(&mut c.game_fields, data, &c.commands)?;
    check_collections(&c.collections)?;
    check_filters(&c.filters, data)?;
    check_sorts(&c.sorts, data)
}

fn check_game_fields(fields: &mut [GameField], data: &[DataKey], commands: &[CommandContribution]) -> Result<(), ExtError> {
    if fields.len() > MAX_GAME_FIELDS {
        return Err(err(format!("contributes.game_fields lists more than {MAX_GAME_FIELDS} rows")));
    }
    for field in fields.iter_mut() {
        local_id("contributes.game_fields.id", &field.id)?;
        let at = format!("contributes.game_fields.{}", field.id);
        field.label = line(&format!("{at}.label"), &field.label, MAX_LABEL)?;
        let key = game_key(&format!("{at}.from"), &field.from, data)?;
        if matches!(key.kind, DataType::List | DataType::Color) {
            return Err(err(format!(
                "{at}.from: \"{}\" has type {}; a game field takes text, a number, a bool, an enum or a status",
                key.key,
                type_name(key.kind)
            )));
        }
        if let Some(icon) = &field.icon {
            if icon != "dot" && !crate::hui::is_allowed_icon(icon) {
                return Err(err(format!("{at}.icon: \"{}\" is not a built-in icon", shown(icon))));
            }
        }
        if field.format.is_some() && key.kind != DataType::Number {
            return Err(err(format!("{at}.format: grouped needs a number key")));
        }
        if field.tone == Some(GameFieldTone::Status) && key.kind != DataType::Status {
            return Err(err(format!("{at}.tone: status needs a status key")));
        }
        field.tooltip = opt_line(&format!("{at}.tooltip"), field.tooltip.as_deref(), MAX_FIELD_TOOLTIP)?;
        if let Some(from) = &field.tooltip_from {
            if game_key(&format!("{at}.tooltip_from"), from, data)?.kind != DataType::String {
                return Err(err(format!("{at}.tooltip_from: \"{}\" must be a string key", shown(from))));
            }
        }
        if let Some(id) = &field.command {
            if !commands.iter().any(|cmd| cmd.id == *id) {
                return Err(err(format!("{at}.command: \"{}\" names no command of contributes.commands", shown(id))));
            }
        }
    }
    unique("contributes.game_fields", fields.iter().map(|f| f.id.as_str()))
}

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

fn game_key<'a>(at: &str, from: &str, data: &'a [DataKey]) -> Result<&'a DataKey, ExtError> {
    match data.iter().find(|d| d.key == from) {
        Some(d) if d.scope == DataScope::Game => Ok(d),
        Some(_) => Err(err(format!("{at}: \"{}\" is a [[data]] key whose scope is not game; it must be scope = \"game\"", shown(from)))),
        None => Err(err(format!("{at}: \"{}\" names no [[data]] key", shown(from)))),
    }
}

fn check_filters(filters: &[FilterContribution], data: &[DataKey]) -> Result<(), ExtError> {
    let entries = filters.iter().map(|f| (f.id.as_str(), f.label.as_str(), f.when.as_deref()));
    check_common("filters", "a filter", entries)?;
    for f in filters {
        let at = format!("contributes.filters.{}", f.id);
        let key = game_key(&format!("{at}.from"), &f.from, data)?;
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
        let key = game_key(&format!("{at}.from"), &s.from, data)?;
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
