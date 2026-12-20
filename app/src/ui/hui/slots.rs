use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::manifest::WidgetTarget;

/// A kind of contribution a manifest makes to the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contribution {
    Command,
    HeaderAction,
    /// An item of the sidebar (the ☰ menu on the desktop).
    Sidebar,
    AddMenu,
    GameMenu,
    NavPage,
    ConsoleShelf,
    CardBadge,
    GameField,
    /// A widget, for each place it may be drawn in.
    Widget(WidgetTarget),
    /// A part of the interface it hides (`[[contributes.hide]]`, the
    /// target as the local id); switched off, the part shows again.
    Hide,
    /// A tab in the header (`[[contributes.nav_tabs]]`).
    NavTab,
    /// A keyboard shortcut of one of its commands
    /// (`[[contributes.keybindings]]`, its normalised key as the local id).
    KeyBinding,
    /// A search of its own in the command palette
    /// (`[[contributes.search]]`).
    Search,
    /// A page of Heronite one of its pages takes the place of
    /// (`[[contributes.nav_pages]] replaces`, the route as the local id);
    /// switched off, Heronite's own page is back.
    Replace,
    /// A collection of the Collection's filters (`[[contributes.collections]]`).
    Collection,
    /// A filter of the Collection (`[[contributes.filters]]`).
    Filter,
    /// A sort order of the Collection (`[[contributes.sorts]]`).
    Sort,
}

/// The slot (the key of `UiState.ext_slots`) and the item id inside it (what `hidden` and `order` hold) of the contribution `local_id` of `ext_id`.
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
        Contribution::GameField => "game.fields",
        Contribution::Widget(WidgetTarget::Focus) => "focus.panels",
        Contribution::Widget(WidgetTarget::Drawer) => "drawer.panels",
        Contribution::Widget(WidgetTarget::Shell) => "shell.widgets",
        Contribution::Widget(WidgetTarget::Console) => "console.widgets",
        Contribution::Hide => "ui.hide",
        Contribution::NavTab => "nav.tabs",
        Contribution::KeyBinding => "keybindings",
        Contribution::Search => "palette.search",
        Contribution::Replace => "nav.replace",
        Contribution::Collection => "collection.collections",
        Contribution::Filter => "collection.filters",
        Contribution::Sort => "collection.sorts",
    };
    (slot, format!("ext:{ext_id}.{local_id}"))
}

/// Every `(slot, item id)` a widget with `targets` appears under (it is switched off in each place it can be drawn).
pub fn widget_slots(ext_id: &str, widget_id: &str, targets: &[WidgetTarget]) -> Vec<(&'static str, String)> {
    targets.iter().map(|t| contribution_slot(Contribution::Widget(*t), ext_id, widget_id)).collect()
}

/// What the user switched off and the order she gave, as the places that draw read it.
static PREFS: RwLock<Option<BTreeMap<String, ExtSlotPrefs>>> = RwLock::new(None);
/// Bumped each time [`PREFS`] changes, so a view can tell with one atomic
/// load that what it built from them is stale.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Changes each time the prefs do.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Starts the shared prefs from `ui` (the file's, read at start) unless a toggle or an earlier call set them already.
pub fn seed_prefs(ui: &BTreeMap<String, ExtSlotPrefs>) {
    let mut guard = PREFS.write().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(ui.clone());
        drop(guard);
        GENERATION.fetch_add(1, Ordering::AcqRel);
        crate::ui::hidden_parts::rebuild_ext();
        crate::ui::replaced_pages::rebuild();
    }
}

/// Sets the shared prefs (Settings → Extensions → UI & Activity).
pub fn set_prefs(prefs: BTreeMap<String, ExtSlotPrefs>) {
    *PREFS.write().unwrap_or_else(|e| e.into_inner()) = Some(prefs);
    GENERATION.fetch_add(1, Ordering::AcqRel);
    crate::ui::hidden_parts::rebuild_ext();
    crate::ui::replaced_pages::rebuild();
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

/// Drops from `items` (`(item id, T)`) what is switched off in `slot` and puts the rest in the user's order (the others keep theirs, after).
pub fn filter_and_order<T>(slot: &str, items: Vec<(String, T)>) -> Vec<(String, T)> {
    let prefs = PREFS.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(slot).cloned());
    apply_prefs(prefs.as_ref(), items)
}

/// [`filter_and_order`] with the prefs of one slot given.
pub fn apply_prefs<T>(prefs: Option<&ExtSlotPrefs>, items: Vec<(String, T)>) -> Vec<(String, T)> {
    let Some(prefs) = prefs else { return items };
    let mut kept: Vec<(String, T)> = items.into_iter().filter(|(k, _)| !prefs.hidden.iter().any(|h| h == k)).collect();
    if !prefs.order.is_empty() {
        kept.sort_by_key(|(k, _)| prefs.order.iter().position(|o| o == k).unwrap_or(usize::MAX));
    }
    kept
}
