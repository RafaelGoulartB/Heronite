//! Where the extensions' sections (their widgets on a game's page) sit among
//! the page's own [`Sections`], and which are switched off: Settings →
//! Appearance → Game sections lists both in one order.
//!
//! Each placed extension section follows one of the page's own sections
//! (`after`, or `None`: before them all), so the page's own order is kept
//! as it always was (`sections` / `hiddenSections` of `appearance.json`,
//! which builds without extensions read) and the extensions' places are a
//! key of their own (`extSections`). A section never placed goes after the
//! section its extension asks for (its widget's `default_anchor`, see
//! [`ExtSections::with_suggested`]), else after [`DEFAULT_AFTER`], after the
//! placed ones. Moving any block in Settings places every section where it
//! shows then, a suggested one included, and that is what is saved;
//! switching it off records that
//! alone (no `after`), so it stays where it shows. The places of extensions
//! not installed are kept, and so is a place after a section this build does
//! not know (a newer build's): it shows after [`DEFAULT_AFTER`] here.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::choices::{Section, Sections};
use crate::json_store;
use crate::AppPaths;

/// The key of `appearance.json` that holds them.
pub const KEY: &str = "extSections";
/// Where a section never placed goes: after Achievements, in the side column.
pub const DEFAULT_AFTER: Section = Section::Achievements;
const MAX_PLACES: usize = 64;
/// The longest name of a section this build does not know that is kept.
const MAX_UNKNOWN_AFTER: usize = 64;

/// One extension section's place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtPlace {
    /// `ext:<extension>.<widget>`.
    pub id: String,
    spot: Spot,
    pub hidden: bool,
}

/// Where a section sits.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Spot {
    /// Never placed: after [`DEFAULT_AFTER`], after the placed ones.
    Unplaced,
    /// After the page's own section; `None`: before them all.
    After(Option<Section>),
    /// After a section this build does not know, by its name: shown after
    /// [`DEFAULT_AFTER`], and written back as it was.
    Unknown(String),
}

impl ExtPlace {
    /// The page's own section it follows; `None`: before them all.
    pub fn after(&self) -> Option<Section> {
        match &self.spot {
            Spot::After(after) => *after,
            Spot::Unplaced | Spot::Unknown(_) => Some(DEFAULT_AFTER),
        }
    }

    fn placed(&self) -> bool {
        self.spot != Spot::Unplaced
    }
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
    /// The section each extension section asks to follow until the user
    /// places it, by id; never saved.
    suggested: HashMap<String, Section>,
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
            let spot = match p.get("after") {
                None => Spot::Unplaced,
                Some(Value::String(name)) => match Section::parse(name) {
                    Some(s) => Spot::After(Some(s)),
                    None if name.chars().count() <= MAX_UNKNOWN_AFTER => Spot::Unknown(name.clone()),
                    None => Spot::After(Some(DEFAULT_AFTER)),
                },
                Some(_) => Spot::After(None),
            };
            places.push(ExtPlace { id: id.to_owned(), spot, hidden: p.get("hidden").and_then(Value::as_bool).unwrap_or(false) });
        }
        Self { places, suggested: HashMap::new() }
    }

    /// With the sections the extensions' sections ask to follow until the
    /// user places them (a widget's `default_anchor = "after:game.related"`).
    pub fn with_suggested(mut self, suggested: HashMap<String, Section>) -> Self {
        self.suggested = suggested;
        self
    }

    pub fn to_value(&self) -> Value {
        let place = |p: &ExtPlace| match &p.spot {
            Spot::Unplaced => json!({ "id": p.id, "hidden": p.hidden }),
            Spot::After(after) => json!({ "id": p.id, "after": after.map(Section::as_str), "hidden": p.hidden }),
            Spot::Unknown(name) => json!({ "id": p.id, "after": name, "hidden": p.hidden }),
        };
        Value::Array(self.places.iter().map(place).collect())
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
        match self.place(id) {
            Some(p) if p.placed() => p.after(),
            _ => Some(self.suggested.get(id).copied().unwrap_or(DEFAULT_AFTER)),
        }
    }

    fn placed(&self, id: &str) -> bool {
        self.place(id).is_some_and(ExtPlace::placed)
    }

    /// The page's blocks in order: its own `sections` and the extension
    /// sections `ids` (those of the installed extensions), each after the
    /// section it follows (placed ones in their order, then the others).
    pub fn blocks(&self, sections: &Sections, ids: &[String]) -> Vec<Block> {
        let mut ordered: Vec<&String> =
            self.places.iter().filter(|p| p.placed()).filter_map(|p| ids.iter().find(|id| **id == p.id)).collect();
        ordered.extend(ids.iter().filter(|id| !self.placed(id)));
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
                Block::Ext(id) => {
                    // A newer build's place stays while this one shows it where it did.
                    let spot = match self.place(id) {
                        Some(p @ ExtPlace { spot: Spot::Unknown(_), .. }) if b != block && p.after() == after => p.spot.clone(),
                        _ => Spot::After(after),
                    };
                    places.push(ExtPlace { id: id.clone(), spot, hidden: self.hidden(id) });
                }
            }
        }
        // The places of extensions not installed now stay for when they are.
        places.extend(self.places.iter().filter(|p| !ids.contains(&p.id)).cloned());
        (own, ExtSections { places, suggested: self.suggested.clone() })
    }

    /// The section `id` switched on or off; where it shows stays the same.
    pub fn toggled(&self, id: &str) -> Self {
        let mut out = self.clone();
        match out.places.iter().position(|p| p.id == id) {
            // Never placed and on again: nothing left to keep.
            Some(i) if out.places[i].hidden && !out.places[i].placed() => {
                out.places.remove(i);
            }
            Some(i) => out.places[i].hidden = !out.places[i].hidden,
            None => out.places.push(ExtPlace { id: id.to_owned(), spot: Spot::Unplaced, hidden: true }),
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
    fn a_section_goes_where_its_extension_asks_until_placed() {
        let ids = ids(&["ext:pc.w", "ext:news.w"]);
        let ext = ExtSections::default().with_suggested(HashMap::from([("ext:pc.w".to_owned(), Section::Related)]));
        let blocks = ext.blocks(&Sections::DEFAULT, &ids);
        let at = blocks.iter().position(|b| *b == Block::Ext("ext:pc.w".into())).unwrap();
        assert_eq!(blocks[at - 1], Block::Own(Section::Related));
        assert_eq!(ext.after("ext:news.w"), Some(DEFAULT_AFTER));
        // Switched off, it stays where it asked to be.
        assert_eq!(ext.toggled("ext:pc.w").after("ext:pc.w"), Some(Section::Related));
        // Placed by the user: their place wins, and is what is saved.
        let (_, moved) = ext.moved(&Sections::DEFAULT, &ids, &Block::Ext("ext:pc.w".into()), -20);
        assert_eq!(moved.after("ext:pc.w"), None);
        assert!(!moved.to_value().to_string().contains("related"));
        assert_eq!(ExtSections::from_value(&json!({ KEY: moved.to_value() })).after("ext:pc.w"), None);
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
        // What is not an extension section is dropped.
        let junk = json!({ KEY: [{ "id": "overview" }, { "id": "ext:c.d", "after": null }] });
        let read = ExtSections::from_value(&junk);
        assert_eq!(read.places.len(), 1);
        assert_eq!(read.blocks(&Sections::DEFAULT, &ids(&["ext:c.d"]))[0], Block::Ext("ext:c.d".into()));
    }

    #[test]
    fn a_place_after_a_section_this_build_does_not_know_is_kept() {
        let doc = json!({ KEY: [{ "id": "ext:a.b", "after": "fromTheFuture", "hidden": true }] });
        let read = ExtSections::from_value(&doc);
        // Shown after the default section, still switched off.
        assert_eq!(read.after("ext:a.b"), Some(DEFAULT_AFTER));
        assert!(read.hidden("ext:a.b"));
        // Saved again as it was, switched on and off and with another moved.
        assert_eq!(read.to_value(), doc[KEY]);
        assert_eq!(read.toggled("ext:a.b").toggled("ext:a.b").to_value(), doc[KEY]);
        let ids = ids(&["ext:a.b", "ext:c.d"]);
        let (_, moved) = read.moved(&Sections::DEFAULT, &ids, &Block::Ext("ext:c.d".into()), -1);
        let saved = moved.to_value();
        assert_eq!(saved.as_array().unwrap().iter().find(|p| p["id"] == "ext:a.b"), Some(&doc[KEY][0]));
        // Moved itself: placed in this build's terms.
        let (_, moved) = read.moved(&Sections::DEFAULT, &ids, &Block::Ext("ext:a.b".into()), -1);
        assert_eq!(moved.after("ext:a.b"), Some(Section::Links));
        assert!(moved.hidden("ext:a.b"));
    }

    #[test]
    fn switching_a_section_off_keeps_its_place() {
        let ids = ids(&["ext:a.w", "ext:b.w"]);
        let blocks = ExtSections::default().blocks(&Sections::DEFAULT, &ids);
        let off = ExtSections::default().toggled("ext:b.w");
        assert!(off.hidden("ext:b.w"));
        assert_eq!(off.blocks(&Sections::DEFAULT, &ids), blocks);
        // Back on: as if never touched.
        assert_eq!(off.toggled("ext:b.w"), ExtSections::default());
        // A placed one keeps its place too.
        let (_, placed) = ExtSections::default().moved(&Sections::DEFAULT, &ids, &Block::Ext("ext:b.w".into()), -1);
        let placed_blocks = placed.blocks(&Sections::DEFAULT, &ids);
        assert_eq!(placed.toggled("ext:b.w").blocks(&Sections::DEFAULT, &ids), placed_blocks);
        assert_eq!(placed.toggled("ext:a.w").blocks(&Sections::DEFAULT, &ids), placed_blocks);
    }
}
