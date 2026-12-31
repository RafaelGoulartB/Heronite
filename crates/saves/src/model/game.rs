//! The game a save lookup is made for.

/// Identifies a game across stores: title and app name for title matching,
/// store ids for exact matching.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameRef {
    pub app_name: String,
    pub title: String,
    pub steam_app_id: Option<String>,
    pub gog_id: Option<String>,
}

impl GameRef {
    pub fn new(title: impl Into<String>, app_name: impl Into<String>) -> Self {
        Self { title: title.into(), app_name: app_name.into(), ..Default::default() }
    }
}
