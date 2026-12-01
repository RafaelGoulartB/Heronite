//! Where each kind of extension contribution is switched on and off
//! (Settings → Extensions → UI & Activity writes `UiState.ext_slots`) and where
//! the places that draw it read it: one function names both, so they cannot
//! drift apart.

use std::collections::BTreeMap;
use std::sync::RwLock;

use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::manifest::WidgetTarget;

/// A kind of contribution a manifest makes to the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contribution {
    /// A command of the palette.
    Command,
    /// An icon of the header.
    HeaderAction,
    /// An item of the sidebar (the ☰ menu on the desktop).
    Sidebar,
    /// An item of the Add-game menu.
    AddMenu,
    /// A row of a game's context menu.
    GameMenu,
    /// A page of the navigation.
    NavPage,
    /// A shelf of the console home.
    ConsoleShelf,
    /// A badge on a game's card.
    CardBadge,
    /// A widget, for each place it may be drawn in.
    Widget(WidgetTarget),
}

/// The slot (the key of `UiState.ext_slots`) and the item id inside it
/// (what `hidden` and `order` hold) of the contribution `local_id` of
/// `ext_id`.
pub fn contribution_slot(kind: Contribution, ext_id: &str, local_id: &str) -> (&'static str, String) {
    let slot = match kind {
        Contribution::Command => "palette.commands",
        Contribution::HeaderAction => "shell.header.actions",
        Contribution::Sidebar => "nav.sidebar",
        Contribution::AddMenu => "library.add_menu",
        Contribution::GameMenu => "game_menu",
        Contribution::NavPage => "nav.pages",
        Contribution::ConsoleShelf => "console.shelves",
        Contribution::CardBadge => "card.badges",
        Contribution::Widget(WidgetTarget::Focus) => "focus.panels",
        Contribution::Widget(WidgetTarget::Drawer) => "drawer.panels",
        Contribution::Widget(WidgetTarget::Shell) => "shell.widgets",
        Contribution::Widget(WidgetTarget::Console) => "console.widgets",
    };
    (slot, format!("ext:{ext_id}.{local_id}"))
}

/// Every `(slot, item id)` a widget with `targets` appears under (it is
/// switched off in each place it can be drawn).
pub fn widget_slots(ext_id: &str, widget_id: &str, targets: &[WidgetTarget]) -> Vec<(&'static str, String)> {
    targets.iter().map(|t| contribution_slot(Contribution::Widget(*t), ext_id, widget_id)).collect()
}

/// What the user switched off and the order she gave, as the places that draw
/// read it. Settings writes it when a toggle flips (the Collection's own copy
/// of `ui-state.json` would be stale until the next start) and the Collection
/// takes it over (`seed_prefs`, `prefs`) so what it saves keeps the change.
static PREFS: RwLock<Option<BTreeMap<String, ExtSlotPrefs>>> = RwLock::new(None);

/// Starts the shared prefs from `ui` (the file's, read at start) unless a
/// toggle or an earlier call set them already.
pub fn seed_prefs(ui: &BTreeMap<String, ExtSlotPrefs>) {
    let mut guard = PREFS.write().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(ui.clone());
    }
}

/// Sets the shared prefs (Settings → Extensions → UI & Activity).
pub fn set_prefs(prefs: BTreeMap<String, ExtSlotPrefs>) {
    *PREFS.write().unwrap_or_else(|e| e.into_inner()) = Some(prefs);
}

/// The shared prefs (empty before anything seeded them).
pub fn prefs() -> BTreeMap<String, ExtSlotPrefs> {
    PREFS.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Whether `item_id` is switched off in `slot`.
pub fn is_hidden(slot: &str, item_id: &str) -> bool {
    PREFS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(slot))
        .is_some_and(|p| p.hidden.iter().any(|h| h == item_id))
}

/// Drops from `items` (`(item id, T)`) what is switched off in `slot` and
/// puts the rest in the user's order (the others keep theirs, after).
pub fn filter_and_order<T>(slot: &str, items: Vec<(String, T)>) -> Vec<(String, T)> {
    let prefs = PREFS.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(slot).cloned());
    apply_prefs(prefs.as_ref(), items)
}

fn apply_prefs<T>(prefs: Option<&ExtSlotPrefs>, items: Vec<(String, T)>) -> Vec<(String, T)> {
    let Some(prefs) = prefs else { return items };
    let mut kept: Vec<(String, T)> = items.into_iter().filter(|(k, _)| !prefs.hidden.iter().any(|h| h == k)).collect();
    if !prefs.order.is_empty() {
        kept.sort_by_key(|(k, _)| prefs.order.iter().position(|o| o == k).unwrap_or(usize::MAX));
    }
    kept
}

#[cfg(test)]
mod tests {
    use heronite_data::ui_state::ExtSlotPrefs;
    use heronite_ext::manifest::WidgetTarget;

    use super::{apply_prefs, contribution_slot, widget_slots, Contribution};

    #[test]
    fn hidden_items_go_and_the_order_is_the_users() {
        let prefs = ExtSlotPrefs { order: vec!["c".into(), "a".into()], hidden: vec!["b".into()] };
        let items = vec![("a".to_owned(), 1), ("b".to_owned(), 2), ("c".to_owned(), 3), ("d".to_owned(), 4)];
        let out: Vec<_> = apply_prefs(Some(&prefs), items.clone()).into_iter().map(|(k, _)| k).collect();
        assert_eq!(out, ["c", "a", "d"]);
        assert_eq!(apply_prefs(None, items).len(), 4);
    }

    #[test]
    fn the_header_and_the_game_menu_keep_the_slots_their_consumers_read() {
        assert_eq!(contribution_slot(Contribution::HeaderAction, "a", "x"), ("shell.header.actions", "ext:a.x".to_owned()));
        assert_eq!(contribution_slot(Contribution::GameMenu, "a", "m"), ("game_menu", "ext:a.m".to_owned()));
    }

    #[test]
    fn a_widget_is_switched_off_per_place() {
        let slots = widget_slots("a", "w", &[WidgetTarget::Focus, WidgetTarget::Drawer]);
        assert_eq!(slots, [("focus.panels", "ext:a.w".to_owned()), ("drawer.panels", "ext:a.w".to_owned())]);
    }

    #[test]
    fn the_same_local_id_of_two_kinds_never_shares_a_slot() {
        let kinds = [
            Contribution::Command,
            Contribution::HeaderAction,
            Contribution::Sidebar,
            Contribution::AddMenu,
            Contribution::GameMenu,
            Contribution::NavPage,
            Contribution::ConsoleShelf,
            Contribution::CardBadge,
            Contribution::Widget(WidgetTarget::Focus),
            Contribution::Widget(WidgetTarget::Drawer),
            Contribution::Widget(WidgetTarget::Shell),
            Contribution::Widget(WidgetTarget::Console),
        ];
        let slots: std::collections::BTreeSet<_> = kinds.iter().map(|k| contribution_slot(*k, "a", "x").0).collect();
        assert_eq!(slots.len(), kinds.len());
    }
}
