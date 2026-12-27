//! The user's own fields ("Game engine", "Price paid"): one list for the whole
//! library and a value per game (`local_library/custom-fields.json`).
//!
//! They live apart from `metadata.json`, so no metadata update, "Replace
//! everything" or undo of one ever touches what was typed here.

use std::collections::HashMap;

use anyhow::{bail, Result};
use heronite_i18n::tr;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json_store;
use crate::models::Extra;
use crate::paths::DataPaths;
use crate::text::facet_key;

/// The longest name of a field, in characters.
pub const NAME_MAX: usize = 40;
/// Longer values are text to read, not something to filter by.
const FILTER_MAX: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomField {
    /// Made from the first name and kept through renames.
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The fields in their order, and what each game has in them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomFields {
    pub fields: Vec<CustomField>,
    /// By game key, then field id; a field without a value is not there.
    values: HashMap<String, HashMap<String, String>>,
    /// The file could not be read: no fields here does not mean there are none.
    unread: bool,
}

/// Values stay raw JSON so an odd entry never blocks the others.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    fields: Vec<Value>,
    #[serde(default)]
    games: IndexMap<String, Value>,
    /// The ids of the fields removed: a new one never takes them, so nothing
    /// that was about the old field (a filter, a late save) is taken for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<Value>,
    #[serde(flatten)]
    extra: Extra,
}

impl File {
    fn fields(&self) -> Vec<CustomField> {
        let mut out: Vec<CustomField> = Vec::with_capacity(self.fields.len());
        for field in self.fields.iter().filter_map(|v| serde_json::from_value::<CustomField>(v.clone()).ok()) {
            if known(&field) && !out.iter().any(|f| f.id == field.id) {
                out.push(field);
            }
        }
        out
    }

    /// Entries this version does not read stay, after the others.
    fn set_fields(&mut self, fields: &[CustomField]) -> Result<()> {
        let unknown = |v: &Value| serde_json::from_value::<CustomField>(v.clone()).map_or(true, |f| !known(&f));
        let unknown: Vec<Value> = self.fields.iter().filter(|v| unknown(v)).cloned().collect();
        self.fields = fields.iter().map(serde_json::to_value).collect::<Result<_, _>>()?;
        self.fields.extend(unknown);
        Ok(())
    }
}

/// An entry this version can use (a `:` in the id would split a filter wrongly).
fn known(field: &CustomField) -> bool {
    !field.id.is_empty() && !field.id.contains(':') && !field.name.trim().is_empty()
}

/// `text` as a value is kept: on one line, without spaces at its ends.
pub fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A value as the filters, the saved views and the smart categories hold it:
/// `<field id>:<value>`, which a rename of the field does not change.
/// [`CustomFields::filter_label`] is how it reads. `None` for a text too long
/// to be picked from a list.
pub fn filter_value(id: &str, value: &str) -> Option<String> {
    (value.chars().count() <= FILTER_MAX).then(|| format!("{id}:{value}"))
}

/// Whether `filter` ([`filter_value`]) is of the field `id`, whatever its spelling.
pub fn is_filter_of(filter: &str, id: &str) -> bool {
    filter.split_once(':').is_some_and(|(of, _)| facet_key(of) == facet_key(id))
}

impl CustomFields {
    /// A missing file gives no fields; so does one that cannot be read, which
    /// [`Self::removed_since`] tells apart.
    pub fn load(paths: &DataPaths) -> Self {
        match json_store::read::<File>(&paths.custom_fields()) {
            Ok(file) => Self::of(&file),
            Err(err) => {
                log::warn!("reading the custom fields: {err:#}");
                Self { unread: true, ..Self::default() }
            }
        }
    }

    fn of(file: &File) -> Self {
        let value_of = |v: &Value| v.as_str().map(tidy).filter(|v| !v.is_empty());
        let values = file.games.iter().filter_map(|(key, game)| {
            let values: HashMap<String, String> = game.as_object()?.iter().filter_map(|(id, v)| Some((id.clone(), value_of(v)?))).collect();
            (!values.is_empty()).then(|| (key.clone(), values))
        });
        Self { fields: file.fields(), values: values.collect(), unread: false }
    }

    /// What the game has in field `id`, "" for nothing.
    pub fn value(&self, game: &str, id: &str) -> &str {
        self.values.get(game).and_then(|v| v.get(id)).map_or("", String::as_str)
    }

    /// The fields the game has something in, in order.
    pub fn of_game<'a>(&'a self, game: &str) -> impl Iterator<Item = (&'a CustomField, &'a str)> + 'a {
        let values = self.values.get(game);
        self.fields.iter().filter_map(move |f| Some((f, values?.get(&f.id)?.as_str())))
    }

    /// The game's values as [`filter_value`] writes them.
    pub(crate) fn filters_of(&self, game: &str) -> Vec<String> {
        self.of_game(game).filter_map(|(f, v)| filter_value(&f.id, v)).collect()
    }

    /// `filter` ([`filter_value`]) as it reads: "Game engine: Unity".
    pub fn filter_label(&self, filter: &str) -> String {
        let field = self.fields.iter().find(|f| is_filter_of(filter, &f.id));
        match (field, filter.split_once(':')) {
            (Some(field), Some((_, value))) => format!("{}: {value}", field.name),
            _ => filter.to_owned(),
        }
    }

    /// Every value field `id` has in the games `shown` accepts, each once, in
    /// alphabetical order: what a hidden game has is not suggested to others.
    pub fn known_values(&self, id: &str, shown: impl Fn(&str) -> bool) -> Vec<String> {
        let mut seen: HashMap<String, &String> = HashMap::new();
        for (_, values) in self.values.iter().filter(|(game, _)| shown(game)) {
            if let Some(value) = values.get(id) {
                seen.entry(facet_key(value)).or_insert(value);
            }
        }
        let mut out: Vec<String> = seen.into_values().cloned().collect();
        out.sort_by_key(|v| facet_key(v));
        out
    }

    /// How many games have something in field `id`.
    pub fn games_with(&self, id: &str) -> usize {
        self.values.values().filter(|v| v.contains_key(id)).count()
    }

    /// The ids of the fields `before` had and these do not. None while either
    /// could not be read: that is no removal.
    pub fn removed_since<'a>(&self, before: &'a CustomFields) -> Vec<&'a str> {
        if self.unread || before.unread {
            return Vec::new();
        }
        before.fields.iter().map(|f| f.id.as_str()).filter(|id| !self.fields.iter().any(|f| f.id == *id)).collect()
    }
}

/// `name` as a field may be called; an error when another one (not `id`) has it.
fn checked_name(name: &str, fields: &[CustomField], id: Option<&str>) -> Result<String> {
    let name: String = tidy(name).chars().take(NAME_MAX).collect();
    let name = name.trim().to_owned();
    if name.is_empty() {
        bail!(tr!("Give the field a name."));
    }
    if fields.iter().any(|f| Some(f.id.as_str()) != id && facet_key(&f.name) == facet_key(&name)) {
        bail!(tr!("There is already a field called “{name}”.", name = name));
    }
    Ok(name)
}

/// "Game engine" → `game-engine`, or `game-engine-2` when a field has or had that one.
fn new_id(name: &str, file: &File) -> String {
    let words: Vec<String> =
        name.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect();
    let base = if words.is_empty() { "field".to_owned() } else { words.join("-") };
    // As the filters compare them.
    let fields = file.fields();
    let used: Vec<String> =
        fields.iter().map(|f| f.id.as_str()).chain(file.removed.iter().filter_map(Value::as_str)).map(facet_key).collect();
    let taken = |id: &str| used.contains(&facet_key(id));
    if !taken(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !taken(id)).expect("some number is free")
}

fn edit(paths: &DataPaths, f: impl FnOnce(&mut Vec<CustomField>, &mut File) -> Result<()>) -> Result<CustomFields> {
    json_store::update::<File, _>(&paths.custom_fields(), |file| {
        let mut fields = file.fields();
        f(&mut fields, file)?;
        file.set_fields(&fields)?;
        Ok(CustomFields::of(file))
    })
}

/// Adds a field after the others.
pub fn add(paths: &DataPaths, name: &str) -> Result<CustomFields> {
    edit(paths, |fields, file| {
        let name = checked_name(name, fields, None)?;
        fields.push(CustomField { id: new_id(&name, file), name, extra: Extra::default() });
        Ok(())
    })
}

/// Renames a field; the games keep their values.
pub fn rename(paths: &DataPaths, id: &str, name: &str) -> Result<CustomFields> {
    edit(paths, |fields, _| {
        let name = checked_name(name, fields, Some(id))?;
        if let Some(field) = fields.iter_mut().find(|f| f.id == id) {
            field.name = name;
        }
        Ok(())
    })
}

/// Puts the fields in the order of `ids`; the ones it leaves out go last.
pub fn reorder(paths: &DataPaths, ids: &[String]) -> Result<CustomFields> {
    edit(paths, |fields, _| {
        fields.sort_by_key(|f| ids.iter().position(|id| *id == f.id).unwrap_or(usize::MAX));
        Ok(())
    })
}

/// Removes a field and what every game had in it.
pub fn remove(paths: &DataPaths, id: &str) -> Result<CustomFields> {
    edit(paths, |fields, file| {
        let before = fields.len();
        fields.retain(|f| f.id != id);
        if fields.len() < before {
            file.removed.push(id.into());
        }
        for game in file.games.values_mut().filter_map(Value::as_object_mut) {
            game.shift_remove(id);
        }
        file.games.retain(|_, game| game.as_object().is_none_or(|g| !g.is_empty()));
        Ok(())
    })
}

/// Writes the `(field id, value)`s of one game; an empty value clears its field.
pub fn set_values(paths: &DataPaths, game: &str, values: &[(String, String)]) -> Result<CustomFields> {
    if values.is_empty() {
        return Ok(CustomFields::load(paths));
    }
    json_store::update::<File, _>(&paths.custom_fields(), |file| {
        let mut own = file.games.get(game).and_then(Value::as_object).cloned().unwrap_or_default();
        // One removed meanwhile gets nothing.
        let fields = file.fields();
        for (id, value) in values.iter().filter(|(id, _)| fields.iter().any(|f| f.id == *id)) {
            match tidy(value) {
                value if value.is_empty() => {
                    own.shift_remove(id);
                }
                value => {
                    own.insert(id.clone(), Value::String(value));
                }
            }
        }
        if own.is_empty() {
            file.games.shift_remove(game);
        } else {
            file.games.insert(game.to_owned(), Value::Object(own));
        }
        Ok(CustomFields::of(file))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.local_library()).unwrap();
        (dir, paths)
    }

    fn names(f: &CustomFields) -> Vec<&str> {
        f.fields.iter().map(|f| f.name.as_str()).collect()
    }

    fn set(paths: &DataPaths, game: &str, id: &str, value: &str) {
        set_values(paths, game, &[(id.into(), value.into())]).unwrap();
    }

    #[test]
    fn fields_are_added_renamed_ordered_and_removed_with_their_values() {
        let (_dir, p) = paths();
        assert_eq!(CustomFields::load(&p), CustomFields::default());
        add(&p, "  Game   engine ").unwrap();
        let f = add(&p, "Price paid").unwrap();
        assert_eq!(names(&f), ["Game engine", "Price paid"]);
        assert_eq!(f.fields[0].id, "game-engine");
        assert!(add(&p, "game ENGINE").is_err(), "one name, one field");
        assert!(add(&p, "   ").is_err());

        set(&p, "sideload_a", "game-engine", " Unity ");
        set(&p, "sideload_a", "price-paid", "1600 taka");
        set(&p, "sideload_b", "game-engine", "Godot");
        let f = rename(&p, "game-engine", "Engine").unwrap();
        assert_eq!(f.value("sideload_a", "game-engine"), "Unity", "a rename keeps the values");
        let f = reorder(&p, &["price-paid".into()]).unwrap();
        let row: Vec<_> = f.of_game("sideload_a").map(|(f, v)| (f.name.as_str(), v)).collect();
        assert_eq!(row, [("Price paid", "1600 taka"), ("Engine", "Unity")]);
        assert_eq!(
            (f.games_with("game-engine"), f.known_values("game-engine", |_| true)),
            (2, vec!["Godot".to_owned(), "Unity".to_owned()])
        );

        assert_eq!(f.known_values("game-engine", |game| game == "sideload_a"), ["Unity"], "nothing of a hidden game");

        let f = remove(&p, "game-engine").unwrap();
        assert_eq!(names(&f), ["Price paid"]);
        assert_eq!(f, CustomFields::load(&p));
        set(&p, "sideload_a", "game-engine", "late");
        assert_eq!(CustomFields::load(&p), f, "a save that comes after the removal brings nothing back");
        let doc = json_store::read_value(&p.custom_fields()).unwrap();
        assert!(doc["games"].get("sideload_b").is_none(), "no game left with nothing in it");
        set(&p, "sideload_a", "price-paid", "");
        assert_eq!(CustomFields::load(&p).of_game("sideload_a").count(), 0);
    }

    #[test]
    fn a_new_field_never_takes_the_id_of_a_renamed_one() {
        let (_dir, p) = paths();
        add(&p, "Engine").unwrap();
        rename(&p, "engine", "Made with").unwrap();
        let f = add(&p, "Engine").unwrap();
        assert_eq!(f.fields.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["engine", "engine-2"]);
        assert_eq!(add(&p, "★").unwrap().fields[2].id, "field");
        add(&p, "Preço").unwrap();
        rename(&p, "preço", "Valor").unwrap();
        assert_eq!(add(&p, "Preco").unwrap().fields[4].id, "preco-2", "the filters take ç and c for the same");
    }

    #[test]
    fn a_field_made_again_is_another_one() {
        let (_dir, p) = paths();
        let before = add(&p, "Engine").unwrap();
        remove(&p, "engine").unwrap();
        let f = add(&p, "Engine").unwrap();
        assert_eq!(f.fields[0].id, "engine-2");
        assert_eq!(f.removed_since(&before), ["engine"], "even when the library saw neither step alone");
        set(&p, "sideload_a", "engine", "late");
        assert_eq!(CustomFields::load(&p), f, "a late save of the old one is not taken for it");
        remove(&p, "engine-2").unwrap();
        remove(&p, "engine-2").unwrap();
        assert_eq!(json_store::read_value(&p.custom_fields()).unwrap()["removed"], serde_json::json!(["engine", "engine-2"]));
    }

    #[test]
    fn a_filter_is_of_its_field_whatever_it_is_called() {
        let (_dir, p) = paths();
        add(&p, "Store").unwrap();
        add(&p, "Store: US").unwrap();
        set(&p, "sideload_a", "store", "US: Steam");
        set(&p, "sideload_b", "store-us", "Steam");
        set(&p, "sideload_c", "store", &"long ".repeat(20));
        let f = CustomFields::load(&p);
        assert_eq!(
            (f.filters_of("sideload_a"), f.filters_of("sideload_b")),
            (vec!["store:US: Steam".into()], vec!["store-us:Steam".into()])
        );
        assert!(f.filters_of("sideload_c").is_empty(), "a long text is no filter");
        assert_eq!((f.filter_label("store:US: Steam"), f.filter_label("STORE-US:x")), ("Store: US: Steam".into(), "Store: US: x".into()));
        let renamed = rename(&p, "store", "Shop").unwrap();
        assert_eq!(renamed.filters_of("sideload_a"), f.filters_of("sideload_a"));
        assert_eq!(renamed.filter_label("store:US: Steam"), "Shop: US: Steam");
    }

    #[test]
    fn a_file_that_cannot_be_read_removed_nothing() {
        let (_dir, p) = paths();
        let before = add(&p, "Engine").unwrap();
        std::fs::write(p.custom_fields(), "{broken").unwrap();
        let broken = CustomFields::load(&p);
        assert!(broken.fields.is_empty() && broken.removed_since(&before).is_empty());
        assert!(add(&p, "Other").is_err(), "nor is it written over");
        std::fs::write(p.custom_fields(), "").unwrap();
        assert_eq!(CustomFields::load(&p).removed_since(&before), ["engine"]);
        assert!(before.removed_since(&broken).is_empty());
    }

    #[test]
    fn odd_entries_and_unknown_keys_survive() {
        let (_dir, p) = paths();
        let doc =
            r#"{"version":2,"fields":[7,{"id":"engine","name":"Engine","kind":"list"}],"games":{"a":{"engine":3},"b":{"engine":"Unity"}}}"#;
        std::fs::write(p.custom_fields(), doc).unwrap();
        let f = CustomFields::load(&p);
        assert_eq!((names(&f), f.value("a", "engine"), f.value("b", "engine")), (vec!["Engine"], "", "Unity"));
        rename(&p, "engine", "Made with").unwrap();
        let doc = json_store::read_value(&p.custom_fields()).unwrap();
        assert_eq!((&doc["version"], &doc["fields"][0]["kind"]), (&2.into(), &"list".into()));
        assert_eq!(doc["fields"][1], 7);
    }
}
