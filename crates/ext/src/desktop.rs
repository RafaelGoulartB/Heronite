//! The public part of the desktop view. No game keys, search text,
//! user-defined names, hidden-game state, or ids from other extensions.
use heronite_data::collection::{InstallFilter, SortMode};
use heronite_data::organize::GroupBy;
use heronite_data::ui_state::UiState;
use heronite_package::desktop_action::DesktopAction;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const SEARCH_CHARS: usize = 256;

pub use heronite_data::ui_state::CollectionMode as Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum List {
    Covers,
    Rows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DesktopView {
    pub mode: Mode,
    pub list: List,
    pub sort: Option<SortMode>,
    pub descending: bool,
    pub group: &'static str,
    pub install: InstallFilter,
    pub favourites: bool,
    pub updates: bool,
    pub offline: bool,
}

impl From<&UiState> for DesktopView {
    fn from(ui: &UiState) -> Self {
        Self {
            mode: ui.mode,
            list: if ui.focus_list { List::Rows } else { List::Covers },
            sort: ui.builtin_sort(),
            descending: ui.sort_descending,
            group: ui.group_by.as_str(),
            install: ui.install_filter,
            favourites: ui.only.favourites,
            updates: ui.only.updates,
            offline: ui.only.offline,
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewPatch {
    pub mode: Option<Mode>,
    pub list: Option<List>,
    pub sort: Option<SortMode>,
    pub descending: Option<bool>,
    #[serde(default, deserialize_with = "parse_group")]
    pub group: Option<GroupBy>,
    pub install: Option<InstallFilter>,
    pub favourites: Option<bool>,
    pub updates: Option<bool>,
    pub offline: Option<bool>,
    /// Write only. The guest never sees what the user typed.
    pub search: Option<String>,
}

fn parse_group<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<GroupBy>, D::Error> {
    let id = String::deserialize(d)?;
    GroupBy::parse(&id).map(Some).ok_or_else(|| serde::de::Error::custom("unknown group"))
}

impl ViewPatch {
    pub fn parse(value: Value) -> Result<Self, String> {
        if !value.as_object().is_some_and(|map| !map.is_empty() && map.values().all(|v| !v.is_null())) {
            return Err("app.setView needs at least one view option and no nulls".into());
        }
        let patch: Self = serde_json::from_value(value).map_err(|e| format!("invalid view: {e}"))?;
        if let Some(text) = patch.search.as_deref().filter(|t| !t.is_empty()) {
            heronite_package::id::check_text("search", text, SEARCH_CHARS, false)?;
        }
        Ok(patch)
    }

    /// The view host updates its list metrics and search input separately.
    pub fn apply_filters(&self, ui: &mut UiState) {
        if let Some(sort) = self.sort {
            ui.set_sort(sort);
        }
        if let Some(group) = self.group {
            ui.group_by = group;
        }
        if let Some(install) = self.install {
            ui.install_filter = install;
        }
        if let Some(descending) = self.descending {
            ui.sort_descending = descending;
        }
        if let Some(on) = self.favourites {
            ui.only.favourites = on;
        }
        if let Some(on) = self.updates {
            ui.only.updates = on;
        }
        if let Some(on) = self.offline {
            ui.only.offline = on;
        }
    }
}

/// Keep game-specific flows on the existing explicit, visibility-checked
/// game operations. An extension cannot act on an implicit selection.
pub fn action(id: &str) -> Result<DesktopAction, String> {
    DesktopAction::parse(id).filter(|a| !a.needs_game()).ok_or_else(|| "unknown desktop action (see app.capabilities)".into())
}

/// Supported features, independent of the user's library and installed
/// add-ons. Availability never grants the permissions required to use one.
pub fn capabilities() -> Value {
    let gesture_ops: Vec<_> = crate::ops::OPS
        .iter()
        .copied()
        .filter(|op| crate::broker::needs_gesture(op) || matches!(*op, "games.addLocal" | "library.addLocal"))
        .collect();
    json!({
        "api": crate::API_VERSION,
        "hui": crate::HUI_VERSION,
        "operations": crate::ops::OPS, "gestureOperations": gesture_ops,
        "desktopPermission": "ui.desktop",
        "huiControls": crate::hui::capabilities(),
        "widgetTargets": crate::manifest::WidgetTarget::ALL.map(crate::manifest::WidgetTarget::text),
        "huiFeatures": ["layout", "disclosure", "page.maxWidth", "card.backgroundImage", "layout.backgroundImage", "image.game-hero"],
        "icons": crate::hui::ALLOWED_ICONS,
        "events": crate::events::EVENT_NAMES,
        "actionReplacements": DesktopAction::REPLACEABLE.iter().map(|(id, _)| id).collect::<Vec<_>>(),
        "widgetReplacements": crate::manifest::Widget::REPLACEABLE.map(|part| part.id()),
        "pageReplacements": heronite_package::ui_parts::Route::ALL.iter().filter(|r| r.replaceable()).map(|r| r.id()).collect::<Vec<_>>(),
        "hide": heronite_package::ui_parts::UiPart::ALL.iter().map(|p| p.id()).collect::<Vec<_>>(),
        "desktopActions": DesktopAction::ids().into_iter().filter(|id| action(id).is_ok()).collect::<Vec<_>>(),
        "view": {
            "mode": ["grid", "focus", "list"], "list": ["covers", "rows"],
            "group": GroupBy::ALL.map(GroupBy::as_str),
            "sort": SortMode::ALL.map(SortMode::as_str),
            "install": ["all", "installed", "uninstalled"],
            "descending": [false, true], "favourites": [false, true],
            "updates": [false, true], "offline": [false, true]
        },
        "viewWriteOnly": {"search": {"maxChars": SEARCH_CHARS}}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_are_partial_and_built_in_sorts_replace_extension_sorts() {
        let mut ui = UiState::default();
        ui.set_ext_sort(Some("ext:other.private"));
        ui.show_hidden = true;
        ui.only.favourites = true;
        let before = serde_json::to_value(DesktopView::from(&ui)).unwrap();
        assert!(before["sort"].is_null());
        assert!(!before.to_string().contains("other"));
        let patch =
            ViewPatch::parse(json!({"sort":"lastPlayed","group":"installed","offline":true,"install":"installed","search":""})).unwrap();
        patch.apply_filters(&mut ui);
        assert_eq!((ui.sort, ui.group_by, ui.install_filter), (SortMode::LastPlayed, GroupBy::Installed, InstallFilter::Installed));
        assert!(ui.only.offline && ui.only.favourites && ui.show_hidden && ui.ext_sort.is_none());
        let after = serde_json::to_value(DesktopView::from(&ui)).unwrap();
        assert_eq!(after["sort"], "lastPlayed");
        assert!(after.get("search").is_none() && after.get("showHidden").is_none());
    }

    #[test]
    fn list_is_an_independent_mode_and_does_not_publish_custom_columns() {
        use heronite_data::table::Column;
        let patch = ViewPatch::parse(json!({"mode": "list", "list": "rows"})).unwrap();
        assert_eq!((patch.mode, patch.list), (Some(Mode::List), Some(List::Rows)));
        assert_eq!(action("view.list"), Ok(DesktopAction::List));
        let mut ui = UiState { mode: Mode::List, focus_list: true, ..UiState::default() };
        let field = Column::Custom("private-field".into());
        ui.list_columns.toggle(field.clone());
        ui.sort_by_column(field);
        let view = serde_json::to_value(DesktopView::from(&ui)).unwrap();
        assert_eq!((view["mode"].as_str(), view["list"].as_str()), (Some("list"), Some("rows")));
        assert!(view["sort"].is_null());
        assert!(!view.to_string().contains("private-field"));
        ViewPatch::parse(json!({"sort":"title"})).unwrap().apply_filters(&mut ui);
        assert_eq!(DesktopView::from(&ui).sort, Some(SortMode::Title));
        assert_eq!(ui.column_sort, None);
    }

    #[test]
    fn the_published_view_choices_round_trip_and_separate_the_write_only_search() {
        let api = capabilities();
        let view = serde_json::to_value(DesktopView::from(&UiState::default())).unwrap();
        for (field, choices) in api["view"].as_object().unwrap() {
            assert!(choices.as_array().unwrap().contains(&view[field]));
            for value in choices.as_array().unwrap() {
                ViewPatch::parse(json!({(field): value})).unwrap();
            }
        }
        assert_eq!(view.as_object().unwrap().len(), api["view"].as_object().unwrap().len());
        assert_eq!(api["viewWriteOnly"]["search"]["maxChars"], SEARCH_CHARS);
        let gesture = api["gestureOperations"].as_array().unwrap();
        assert!(gesture.contains(&json!("app.runAction")) && gesture.contains(&json!("app.setView")));
        assert!(!gesture.contains(&json!("app.view")) && !gesture.contains(&json!("app.capabilities")));
    }

    #[test]
    fn invalid_patches_fail_before_any_option_changes() {
        for bad in [
            json!({}),
            json!({"group": "strange"}),
            json!({"sort":null}),
            json!({"install": "play"}),
            json!({"mode":"grid","hidden":true}),
            json!({"search":"x".repeat(257)}),
            json!({"search":"a\nb"}),
            json!({"list":"one"}),
        ] {
            assert!(ViewPatch::parse(bad.clone()).is_err(), "{bad}");
        }
        for id in capabilities()["desktopActions"].as_array().unwrap() {
            assert!(action(id.as_str().unwrap()).is_ok());
        }
        assert!(action("game.settings").is_err());
    }
}
