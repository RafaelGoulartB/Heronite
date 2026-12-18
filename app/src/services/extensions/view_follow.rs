//! What the Collection's view state (`ui-state.json`) says of a category or
//! a smart category an extension renames, deletes or puts back: the filter
//! on screen, the saved views that pick it, and a category's colour and pin.
//! It follows as it follows the user's own edits in Manage categories, and an
//! undo puts back exactly what was there.

use heronite_data::ui_state::{CategoryLook, UiState};
use serde_json::{json, Value};

/// Where a category or a smart category is picked, kept to put it back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewRefs {
    /// Picked in the filter on screen.
    pub on_screen: bool,
    /// The names of the saved views that pick it.
    pub views: Vec<String>,
    /// A category's colour and pin, as `categoryLooks` keeps them.
    pub look: Option<Value>,
}

impl ViewRefs {
    /// As an undo entry keeps it: `{ onScreen, views, look }`.
    pub fn to_value(&self) -> Value {
        json!({ "onScreen": self.on_screen, "views": self.views, "look": self.look })
    }

    /// What [`Self::to_value`] wrote; what does not read is left out.
    pub fn from_value(value: &Value) -> Self {
        Self {
            on_screen: value.get("onScreen").and_then(Value::as_bool).unwrap_or(false),
            views: value
                .get("views")
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                .unwrap_or_default(),
            look: value.get("look").filter(|l| l.is_object()).cloned(),
        }
    }
}

/// What the view state follows.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewFollow {
    /// As Manage categories renames one.
    CategoryRenamed { from: String, to: String },
    /// As Manage categories removes one: its look goes, and it picks nothing.
    CategoryRemoved(String),
    /// A category deleted is back: where it was picked, and its look.
    CategoryBack { name: String, refs: ViewRefs },
    /// A smart category deleted: it picks nothing.
    SmartGroupRemoved(String),
    /// A smart category deleted is back: where it was picked.
    SmartGroupBack { id: String, refs: ViewRefs },
}

/// Where category `name` is picked in `ui`, and its look.
pub fn category_refs(ui: &UiState, name: &str) -> ViewRefs {
    ViewRefs {
        on_screen: ui.categories.contains(name),
        views: ui.saved_views.iter().filter(|v| v.filters.categories.contains(name)).map(|v| v.name.clone()).collect(),
        look: ui.category_looks.get(name).map(CategoryLook::to_value),
    }
}

/// Where smart category `id` is picked in `ui`.
pub fn smart_group_refs(ui: &UiState, id: &str) -> ViewRefs {
    ViewRefs {
        on_screen: ui.smart_groups.contains(id),
        views: ui.saved_views.iter().filter(|v| v.filters.smart_groups.contains(id)).map(|v| v.name.clone()).collect(),
        look: None,
    }
}

impl ViewFollow {
    /// Follows in `ui`; true when it changed. Applying it twice changes
    /// nothing the second time, so the file and the Collection's own copy
    /// may both follow.
    pub fn apply(&self, ui: &mut UiState) -> bool {
        match self {
            Self::CategoryRenamed { from, to } => ui.rename_category(from, to),
            Self::CategoryRemoved(name) => ui.forget_category(name) | ui.prune_categories(|n| n != name),
            Self::CategoryBack { name, refs } => {
                let mut changed = false;
                if refs.on_screen {
                    changed |= ui.categories.insert(name.clone());
                }
                for view in ui.saved_views.iter_mut().filter(|v| refs.views.contains(&v.name)) {
                    changed |= view.filters.categories.insert(name.clone());
                }
                if let Some(look) = refs.look.as_ref().and_then(CategoryLook::from_value).filter(|l| !l.is_plain()) {
                    if ui.category_looks.get(name) != Some(&look) {
                        ui.category_looks.insert(name.clone(), look);
                        changed = true;
                    }
                }
                changed
            }
            Self::SmartGroupRemoved(id) => ui.prune_smart_groups(|g| g != id),
            Self::SmartGroupBack { id, refs } => {
                let mut changed = false;
                if refs.on_screen {
                    changed |= ui.smart_groups.insert(id.clone());
                }
                for view in ui.saved_views.iter_mut().filter(|v| refs.views.contains(&v.name)) {
                    changed |= view.filters.smart_groups.insert(id.clone());
                }
                changed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use heronite_data::ui_state::{SavedView, ViewFilters};

    use super::*;

    fn ui_with(name: &str) -> UiState {
        let mut ui = UiState::default();
        ui.categories.insert(name.into());
        ui.smart_groups.insert("g1".into());
        let mut picks = ViewFilters::default();
        picks.categories.insert(name.into());
        picks.smart_groups.insert("g1".into());
        ui.saved_views = vec![SavedView::new("Climbing view", picks), SavedView::new("Other", ViewFilters::default())];
        ui.set_category_look(name, |l| {
            l.colour = Some("#f5cd5b".into());
            l.pinned = true;
        });
        ui
    }

    #[test]
    fn a_deleted_category_comes_back_where_it_was_picked_with_its_look() {
        let before = ui_with("Climbing");
        let refs = ViewRefs::from_value(&category_refs(&before, "Climbing").to_value());
        assert_eq!((refs.on_screen, refs.views.as_slice()), (true, ["Climbing view".to_owned()].as_slice()));
        let mut ui = before.clone();
        assert!(ViewFollow::CategoryRemoved("Climbing".into()).apply(&mut ui));
        assert!(ui.categories.is_empty() && ui.category_looks.is_empty() && ui.saved_views[0].filters.categories.is_empty());
        assert!(!ViewFollow::CategoryRemoved("Climbing".into()).apply(&mut ui), "twice changes nothing");
        let back = ViewFollow::CategoryBack { name: "Climbing".into(), refs };
        assert!(back.apply(&mut ui));
        assert_eq!(ui, before);
        assert!(!back.apply(&mut ui));
    }

    #[test]
    fn a_renamed_category_is_followed_and_renamed_back() {
        let before = ui_with("Shelf");
        let mut ui = before.clone();
        assert!(ViewFollow::CategoryRenamed { from: "Shelf".into(), to: "Later".into() }.apply(&mut ui));
        assert!(ui.categories.contains("Later") && ui.category_look("Later").pinned);
        assert!(ui.saved_views[0].filters.categories.contains("Later"));
        ViewFollow::CategoryRenamed { from: "Later".into(), to: "Shelf".into() }.apply(&mut ui);
        assert_eq!(ui, before);
    }

    #[test]
    fn a_deleted_smart_category_comes_back_where_it_was_picked() {
        let before = ui_with("Climbing");
        let refs = smart_group_refs(&before, "g1");
        let mut ui = before.clone();
        assert!(ViewFollow::SmartGroupRemoved("g1".into()).apply(&mut ui));
        assert!(ui.smart_groups.is_empty() && ui.saved_views[0].filters.smart_groups.is_empty());
        ViewFollow::SmartGroupBack { id: "g1".into(), refs }.apply(&mut ui);
        assert_eq!(ui, before);
    }
}
