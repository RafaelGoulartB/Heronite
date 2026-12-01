//! What enabled extensions contribute to console screens that are not a HUI
//! surface: menu entries (`sidebar` actions and `nav_pages`), shelves
//! (`console_shelves`) and the games they published for a shelf. Everything
//! reads the 0 ms UI cache; nothing runs a script.

use heronite_data::console_theme::parse_ext_ref;
use heronite_ext::manifest::Manifest;

use crate::ui::hui::{cached_manifests, cached_snapshot, eval_ext_when, ExtWhenGame};

/// What a menu entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtTarget {
    /// Runs this command of the extension.
    Command(String),
    /// Opens this HUI surface of the extension.
    Surface(String),
}

/// A contributed menu entry (`ext:<ext id>.<item id>` in a theme's menu).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtMenuEntry {
    pub ext_id: String,
    pub item_id: String,
    pub label: String,
    pub icon: Option<String>,
    pub target: ExtTarget,
}

impl ExtMenuEntry {
    /// The name a theme's menu gives it.
    pub fn name(&self) -> String {
        format!("ext:{}.{}", self.ext_id, self.item_id)
    }
}

fn entries_of(m: &Manifest) -> Vec<ExtMenuEntry> {
    let data = crate::services::extensions::theme_data(None);
    let shown = |when: &Option<String>| when.as_deref().is_none_or(|e| eval_ext_when(e, &m.id, data.as_deref(), ExtWhenGame::default()));
    let actions = m.contributes.sidebar.iter().filter(|a| shown(&a.when)).map(|a| ExtMenuEntry {
        ext_id: m.id.clone(),
        item_id: a.id.clone(),
        label: a.label.clone(),
        icon: a.icon.clone(),
        target: ExtTarget::Command(a.command.clone()),
    });
    let pages = m.contributes.nav_pages.iter().map(|p| ExtMenuEntry {
        ext_id: m.id.clone(),
        item_id: p.id.clone(),
        label: p.label.clone(),
        icon: p.icon.clone(),
        target: ExtTarget::Surface(p.surface.clone()),
    });
    actions.chain(pages).collect()
}

/// Every menu entry the enabled extensions contribute.
pub fn ext_menu_entries() -> Vec<ExtMenuEntry> {
    cached_manifests().iter().flat_map(|m| entries_of(m)).collect()
}

/// The entry a theme's menu names (`ext:<ext id>.<item id>`).
pub fn ext_menu_entry(name: &str) -> Option<ExtMenuEntry> {
    let (ext_id, item_id) = parse_ext_ref(name)?;
    ext_menu_entries().into_iter().find(|e| e.ext_id == ext_id && e.item_id == item_id)
}

/// The label of a menu entry of a theme, for the theme editor.
pub fn ext_menu_item_label(item: &str) -> Option<String> {
    ext_menu_entry(item).map(|e| e.label)
}

/// A shelf's display label for `"ext:<id>.<shelf>"`.
pub fn ext_shelf_label(kind: &str) -> Option<String> {
    let (ext_id, shelf_id) = parse_ext_ref(kind)?;
    let manifests = cached_manifests();
    manifests
        .iter()
        .find(|m| m.id == ext_id)
        .and_then(|m| m.contributes.console_shelves.iter().find(|s| s.id == shelf_id))
        .map(|s| s.label.clone())
        .or_else(|| Some(format!("{ext_id} \u{b7} {shelf_id}")))
}

/// Every enabled extension's console shelf as `(kind, label)`.
pub fn ext_console_shelves() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for m in cached_manifests() {
        for shelf in &m.contributes.console_shelves {
            out.push((format!("ext:{}.{}", m.id, shelf.id), shelf.label.clone()));
        }
    }
    out
}

/// The surface `"ext:<id>.<shelf>"` offers for more than its covers, with
/// its extension's id.
pub fn ext_shelf_surface(kind: &str) -> Option<(String, String)> {
    let (ext_id, shelf_id) = parse_ext_ref(kind)?;
    let manifests = cached_manifests();
    let shelf = manifests.iter().find(|m| m.id == ext_id)?.contributes.console_shelves.iter().find(|s| s.id == shelf_id)?;
    Some((ext_id.to_owned(), shelf.surface.clone()?))
}

/// The game keys `"ext:<id>.<shelf>"` published, in its order.
pub fn ext_shelf_game_keys(kind: &str) -> Vec<String> {
    let Some((ext_id, shelf_id)) = parse_ext_ref(kind) else { return Vec::new() };
    cached_snapshot().get_list(ext_id, shelf_id).map(<[String]>::to_vec).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{ext_menu_entry, ext_shelf_game_keys, ext_shelf_surface};

    #[test]
    fn what_no_extension_contributes_is_empty() {
        assert!(ext_shelf_game_keys("ext:nonexistent.shelf").is_empty());
        assert!(ext_shelf_game_keys("not-ext").is_empty());
        assert_eq!(ext_shelf_surface("ext:nonexistent.shelf"), None);
        assert_eq!(ext_menu_entry("ext:nonexistent.item"), None);
    }
}
