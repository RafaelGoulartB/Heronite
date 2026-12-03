//! Where the extensions' sections (their widgets on a game's page) sit among
//! the page's own [`Sections`], and which are switched off: Settings →
//! Appearance → Game sections lists both in one order.
//!
//! Each placed extension section follows one of the page's own sections
//! (`after`, or `None`: before them all), so the page's own order is kept
//! as it always was (`sections` / `hiddenSections` of `appearance.json`,
//! which builds without extensions read) and the extensions' places are a
//! key of their own (`extSections`). A section never placed goes after
//! [`DEFAULT_AFTER`]; the places of extensions not installed are kept.

use serde_json::{json, Value};

use super::choices::{Section, Sections};
use crate::json_store;
use crate::AppPaths;

/// The key of `appearance.json` that holds them.
pub const KEY: &str = "extSections";
/// Where a section never placed goes: after Achievements, in the side column.
pub const DEFAULT_AFTER: Section = Section::Achievements;
const MAX_PLACES: usize = 64;

/// One extension section's place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtPlace {
    /// `ext:<extension>.<widget>`.
    pub id: String,
    /// The page's own section it follows; `None`: before them all.
    pub after: Option<Section>,
    pub hidden: bool,
}

/// A block of the page, in the one order of Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Own(Section),
    Ext(String),
}

/// See the module.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ExtSections {
    places: Vec<ExtPlace>,
}

impl ExtSections {
    /// From `appearance.json`'s document (nothing there: none placed).
    pub fn from_value(doc: &Value) -> Self {
        let mut places: Vec<ExtPlace> = Vec::new();
        for p in doc.get(KEY).and_then(Value::as_array).into_iter().flatten().take(MAX_PLACES) {
            let Some(id) = p.get("id").and_then(Value::as_str).filter(|id| id.starts_with("ext:") && id.len() <= 160) else { continue };
            if places.iter().any(|x| x.id == id) {
                continue;
            }
            let after = match p.get("after") {
                Some(Value::String(name)) => match Section::parse(name) {
                    Some(s) => Some(s),
                    None => continue,
                },
                _ => None,
            };
            places.push(ExtPlace { id: id.to_owned(), after, hidden: p.get("hidden").and_then(Value::as_bool).unwrap_or(false) });
        }
        Self { places }
    }

    pub fn to_value(&self) -> Value {
        Value::Array(self.places.iter().map(|p| json!({ "id": p.id, "after": p.after.map(Section::as_str), "hidden": p.hidden })).collect())
    }

    /// A missing or unreadable file: none placed.
    pub fn load(paths: &AppPaths) -> Self {
        json_store::read_value(&paths.appearance()).map(|doc| Self::from_value(&doc)).unwrap_or_default()
    }

    /// Writes its key alone; the rest of `appearance.json` stays.
    pub fn save(&self, paths: &AppPaths) -> anyhow::Result<()> {
        let value = self.to_value();
        json_store::update_value(&paths.appearance(), |doc| {
            if !doc.is_object() {
                *doc = Value::Object(Default::default());
            }
            doc.as_object_mut().expect("object").insert(KEY.to_owned(), value);
            Ok(())
        })
    }

    fn place(&self, id: &str) -> Option<&ExtPlace> {
        self.places.iter().find(|p| p.id == id)
    }

    /// Whether the section `id` is switched off.
    pub fn hidden(&self, id: &str) -> bool {
        self.place(id).is_some_and(|p| p.hidden)
    }

    /// The page's own section `id` follows.
    pub fn after(&self, id: &str) -> Option<Section> {
        self.place(id).map_or(Some(DEFAULT_AFTER), |p| p.after)
    }

    /// The page's blocks in order: its own `sections` and the extension
    /// sections `ids` (those of the installed extensions), each after the
    /// section it follows (placed ones in their order, then the others).
    pub fn blocks(&self, sections: &Sections, ids: &[String]) -> Vec<Block> {
        let mut ordered: Vec<&String> = self.places.iter().filter_map(|p| ids.iter().find(|id| **id == p.id)).collect();
        ordered.extend(ids.iter().filter(|id| self.place(id).is_none()));
        let following =
            |after: Option<Section>| ordered.iter().filter(move |id| self.after(id) == after).map(|id| Block::Ext((*id).clone()));
        let mut out: Vec<Block> = following(None).collect();
        for s in sections.order() {
            out.push(Block::Own(s));
            out.extend(following(Some(s)));
        }
        out
    }

    /// `block` moved `delta` places among [`Self::blocks`]: the page's own
    /// order and the extensions' places it gives.
    pub fn moved(&self, sections: &Sections, ids: &[String], block: &Block, delta: i32) -> (Sections, ExtSections) {
        let mut blocks = self.blocks(sections, ids);
        if let Some(i) = blocks.iter().position(|b| b == block) {
            let j = (i as i32 + delta).clamp(0, blocks.len() as i32 - 1) as usize;
            let b = blocks.remove(i);
            blocks.insert(j, b);
        }
        let order: Vec<&str> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Own(s) => Some(s.as_str()),
                Block::Ext(_) => None,
            })
            .collect();
        let own = Sections::from_names(order, sections.hidden_names());
        let mut places = Vec::new();
        let mut after = None;
        for b in &blocks {
            match b {
                Block::Own(s) => after = Some(*s),
                Block::Ext(id) => places.push(ExtPlace { id: id.clone(), after, hidden: self.hidden(id) }),
            }
        }
        // The places of extensions not installed now stay for when they are.
        places.extend(self.places.iter().filter(|p| !ids.contains(&p.id)).cloned());
        (own, ExtSections { places })
    }

    /// The section `id` switched on or off.
    pub fn toggled(&self, id: &str) -> Self {
        let mut out = self.clone();
        match out.places.iter_mut().find(|p| p.id == id) {
            Some(p) => p.hidden = !p.hidden,
            None => out.places.push(ExtPlace { id: id.to_owned(), after: Some(DEFAULT_AFTER), hidden: true }),
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_section_never_placed_follows_achievements() {
        let blocks = ExtSections::default().blocks(&Sections::DEFAULT, &ids(&["ext:news.w"]));
        let at = blocks.iter().position(|b| *b == Block::Ext("ext:news.w".into())).unwrap();
        assert_eq!(blocks[at - 1], Block::Own(Section::Achievements));
        assert_eq!(blocks.len(), Sections::DEFAULT.order().len() + 1);
    }

    #[test]
    fn moving_keeps_the_own_order_and_places_the_extension() {
        let ext = ExtSections::default();
        let ids = ids(&["ext:news.w"]);
        let news = Block::Ext("ext:news.w".into());
        // Up past Achievements and Links: it then follows Details.
        let (own, ext) = ext.moved(&Sections::DEFAULT, &ids, &news, -2);
        assert_eq!(own, Sections::DEFAULT);
        assert_eq!(ext.after("ext:news.w"), Some(Section::Details));
        // Links moved up a place swaps with it: the own order is the same,
        // the extension now follows Links; once more, Links passes Details
        // and the extension, which then follows Details.
        let (own2, ext2) = ext.moved(&own, &ids, &Block::Own(Section::Links), -1);
        assert_eq!(own2, own);
        assert_eq!(ext2.after("ext:news.w"), Some(Section::Links));
        let (own3, ext3) = ext2.moved(&own2, &ids, &Block::Own(Section::Links), -1);
        let order = own3.order();
        let links = order.iter().position(|s| *s == Section::Links).unwrap();
        assert_eq!(order[links + 1], Section::Details);
        assert_eq!(ext3.after("ext:news.w"), Some(Section::Details));
        // To the very top: before every own section.
        let (_, top) = ext.moved(&own, &ids, &news, -20);
        assert_eq!(top.after("ext:news.w"), None);
        assert_eq!(top.blocks(&own, &ids)[0], news);
    }

    #[test]
    fn hidden_and_uninstalled_places_round_trip() {
        let ext = ExtSections::default().toggled("ext:news.w");
        assert!(ext.hidden("ext:news.w"));
        // Moving another installed one keeps the place of one not installed now.
        let (_, moved) = ext.moved(&Sections::DEFAULT, &ids(&["ext:other.w"]), &Block::Ext("ext:other.w".into()), 1);
        assert!(moved.hidden("ext:news.w"));
        let doc = json!({ KEY: moved.to_value() });
        assert_eq!(ExtSections::from_value(&doc), moved);
        // What is not an extension section, or names no own section, is dropped.
        let junk = json!({ KEY: [{ "id": "overview" }, { "id": "ext:a.b", "after": "nope" }, { "id": "ext:c.d", "after": null }] });
        assert_eq!(ExtSections::from_value(&junk).blocks(&Sections::DEFAULT, &ids(&["ext:c.d"]))[0], Block::Ext("ext:c.d".into()));
    }
}
