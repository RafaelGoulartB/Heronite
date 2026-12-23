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
const MAX_UNKNOWN_AFTER: usize = 64;

/// One extension section's place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtPlace {
    pub id: String,
    spot: Spot,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Spot {
    /// Never placed: after [`DEFAULT_AFTER`], after the placed ones.
    Unplaced,
    /// After the page's own section; `None`: before them all.
    After(Option<Section>),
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

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ExtSections {
    places: Vec<ExtPlace>,
    /// Where each extension section asks to go until the user places it; never saved.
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
        self.placed_as(sections, ids, &blocks, block)
    }

    /// The order with the blocks of one column as `column` lists them: the
    /// Focus page's two columns are each ordered on their own, so the blocks
    /// of the other one stay where they are. `moved` is the one dragged;
    /// `head`: an extension's section may come before all the page's own
    /// there (it then keeps to the main column).
    pub fn arranged(&self, sections: &Sections, ids: &[String], column: &[Block], moved: &Block, head: bool) -> (Sections, ExtSections) {
        let own = |b: &Block| match b {
            Block::Own(s) => Some(*s),
            Block::Ext(_) => None,
        };
        let first = column.iter().find_map(own).filter(|_| !head);
        // Each extension's section goes with the one it follows in the column,
        // not with what comes before it in the order of the whole page.
        let mut after = first;
        let mut exts: Vec<(Option<Section>, &Block)> = Vec::new();
        for b in column {
            match own(b) {
                Some(s) => after = Some(s),
                None => exts.push((after, b)),
            }
        }
        let following = |after: Option<Section>| exts.iter().filter(move |(a, _)| *a == after).map(|(_, b)| (*b).clone());
        let mut order = column.iter().filter_map(own);
        let mut out: Vec<Block> = following(None).collect();
        for b in self.blocks(sections, ids) {
            match own(&b) {
                Some(_) if column.contains(&b) => {
                    let s = order.next();
                    out.extend(s.map(Block::Own));
                    out.extend(s.into_iter().flat_map(|s| following(Some(s))));
                }
                None if column.contains(&b) => {}
                _ => out.push(b),
            }
        }
        self.placed_as(sections, ids, &out, moved)
    }

    /// The page's own order and the extensions' places that give `blocks`.
    fn placed_as(&self, sections: &Sections, ids: &[String], blocks: &[Block], block: &Block) -> (Sections, ExtSections) {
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
        for b in blocks {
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

    /// Every extension's section shown, where the extension asks for it.
    pub fn reset(&self) -> Self {
        Self { places: Vec::new(), suggested: self.suggested.clone() }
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
    fn a_section_goes_where_its_extension_asks_until_placed() {
        let ids = ids(&["ext:pc.w", "ext:news.w"]);
        let ext = ExtSections::default().with_suggested(HashMap::from([("ext:pc.w".to_owned(), Section::Related)]));
        let blocks = ext.blocks(&Sections::DEFAULT, &ids);
        let at = blocks.iter().position(|b| *b == Block::Ext("ext:pc.w".into())).unwrap();
        assert_eq!(blocks[at - 1], Block::Own(Section::Related));
        assert_eq!(ext.after("ext:news.w"), Some(DEFAULT_AFTER));
        assert_eq!(ext.toggled("ext:pc.w").after("ext:pc.w"), Some(Section::Related));
        let (_, moved) = ext.moved(&Sections::DEFAULT, &ids, &Block::Ext("ext:pc.w".into()), -20);
        assert_eq!(moved.after("ext:pc.w"), None);
        assert!(!moved.to_value().to_string().contains("related"));
        assert_eq!(ExtSections::from_value(&json!({ KEY: moved.to_value() })).after("ext:pc.w"), None);
    }

    #[test]
    fn a_column_is_ordered_without_touching_the_other_one() {
        let ids = ids(&["ext:a.main", "ext:b.side"]);
        let ext = ExtSections::default().with_suggested(HashMap::from([("ext:a.main".to_owned(), Section::Related)]));
        let is_side = |b: &Block| match b {
            Block::Own(s) => matches!(s, Section::Details | Section::Dlc | Section::Hltb | Section::Achievements | Section::Links),
            Block::Ext(id) => id == "ext:b.side",
        };
        let column = |blocks: Vec<Block>, side: bool| blocks.into_iter().filter(|b| is_side(b) == side).collect::<Vec<_>>();
        let all = ext.blocks(&Sections::DEFAULT, &ids);
        let (main, side) = (column(all.clone(), false), column(all.clone(), true));

        // Every block of a column to every place of it: the column reads as
        // dragged, the other one as before, and nothing changes column.
        for (blocks, is_main) in [(&main, true), (&side, false)] {
            for from in 0..blocks.len() {
                for to in 0..blocks.len() {
                    let mut wanted = blocks.clone();
                    let b = wanted.remove(from);
                    wanted.insert(to, b.clone());
                    let (own, placed) = ext.arranged(&Sections::DEFAULT, &ids, &wanted, &b, is_main);
                    let got = placed.blocks(&own, &ids);
                    assert_eq!(got.len(), all.len());
                    // The side column's first place belongs to one of the page's own sections.
                    if !is_main && matches!(wanted[0], Block::Ext(_)) {
                        wanted.swap(0, 1);
                    }
                    let (other, got_other) = if is_main { (&side, column(got.clone(), true)) } else { (&main, column(got.clone(), false)) };
                    assert_eq!(column(got, !is_main), wanted, "{from} -> {to}");
                    assert_eq!(&got_other, other, "{from} -> {to}");
                }
            }
        }

        let (own, placed) = ext.arranged(&Sections::DEFAULT, &ids, &all, &all[0], true);
        assert_eq!((own, placed.blocks(&own, &ids)), (Sections::DEFAULT, all));
        assert_eq!(placed.reset().after("ext:a.main"), Some(Section::Related));
    }

    #[test]
    fn a_place_after_a_section_this_build_does_not_know_is_kept() {
        let doc = json!({ KEY: [{ "id": "ext:a.b", "after": "fromTheFuture", "hidden": true }] });
        let read = ExtSections::from_value(&doc);
        assert_eq!(read.after("ext:a.b"), Some(DEFAULT_AFTER));
        assert!(read.hidden("ext:a.b"));
        assert_eq!(read.to_value(), doc[KEY]);
        assert_eq!(read.toggled("ext:a.b").toggled("ext:a.b").to_value(), doc[KEY]);
        let ids = ids(&["ext:a.b", "ext:c.d"]);
        let (_, moved) = read.moved(&Sections::DEFAULT, &ids, &Block::Ext("ext:c.d".into()), -1);
        let saved = moved.to_value();
        assert_eq!(saved.as_array().unwrap().iter().find(|p| p["id"] == "ext:a.b"), Some(&doc[KEY][0]));
        let (_, moved) = read.moved(&Sections::DEFAULT, &ids, &Block::Ext("ext:a.b".into()), -1);
        assert_eq!(moved.after("ext:a.b"), Some(Section::Links));
        assert!(moved.hidden("ext:a.b"));
    }
}
