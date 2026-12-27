//! API 2 desktop interactions. Layouts can compose these controls and
//! display values already available in the view. No markup, queries or
//! action names are ever evaluated from interpolated data.
use std::collections::BTreeMap;

use heronite_package::desktop_action::DesktopAction;
use serde_json::Value;

use super::{ext_data, is_valid_ext_ident, LayoutTarget};

pub type Values = BTreeMap<String, Value>;

pub const VIEW_FIELDS: &[&str] = &[
    "page.route",
    "page.title",
    "view.table",
    "view.list",
    "view.sort",
    "view.group",
    "view.descending",
    "view.install",
    "view.favourites",
    "view.updates",
    "view.offline",
    "view.filtered",
    "view.searching",
    "view.drawer",
    "view.expanded",
    "library.count",
    "library.visible",
    "library.selected",
];
pub const GAME_FIELDS: &[&str] = &[
    "game.title",
    "game.meta",
    "game.year",
    "game.score",
    "game.store",
    "game.status",
    "game.statusLabel",
    "game.playtime",
    "game.lastPlayed",
    "game.installSize",
    "game.system",
    "game.emulator",
    "game.hasOverview",
];
pub const CARD_FIELDS: &[&str] = &["game.title", "game.caption", "game.copies"];

pub fn fields(target: LayoutTarget) -> impl Iterator<Item = &'static str> {
    let (view, game) = match target {
        LayoutTarget::Card => (&[][..], CARD_FIELDS),
        LayoutTarget::Page => (VIEW_FIELDS, &[][..]),
        _ => (VIEW_FIELDS, GAME_FIELDS),
    };
    view.iter().chain(game).copied()
}

pub fn state_key(key: &str) -> bool {
    key.strip_prefix("state.").is_some_and(is_valid_ext_ident)
}

pub fn is_variable(name: &str) -> bool {
    VIEW_FIELDS.contains(&name) || GAME_FIELDS.contains(&name) || state_key(name)
}

pub fn check_field(target: LayoutTarget, name: &str) -> Result<(), String> {
    if fields(target).any(|s| s == name) || (target != LayoutTarget::Card && state_key(name)) {
        return Ok(());
    }
    Err(format!("unknown {} field {name:?}", target.as_str()))
}

pub fn check_template(target: LayoutTarget, template: &str) -> Result<(), String> {
    let mut rest = template;
    while let Some((prefix, suffix)) = rest.split_once('{') {
        if prefix.contains('}') {
            return Err("unexpected } in template".into());
        }
        let (token, tail) = suffix.split_once('}').ok_or("unclosed { in template")?;
        let (name, _) = ext_data::split_format(token).ok_or_else(|| format!("unknown format in {token:?}"))?;
        if ext_data::parse_ext_path(name).is_none() {
            check_field(target, name)?;
        }
        rest = tail;
    }
    if rest.contains('}') {
        return Err("unexpected } in template".into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ButtonAction {
    Desktop(DesktopAction),
    /// The full state key, including the state. prefix.
    Toggle(String),
    /// A published extension command. Both ids are static package text.
    Command {
        extension: String,
        command: String,
    },
}

impl ButtonAction {
    pub fn parse(action: &str, target: LayoutTarget) -> Result<Self, String> {
        if target == LayoutTarget::Card {
            return Err("a card is already a button".into());
        }
        if let Some(key) = action.strip_prefix("toggle.").filter(|id| is_valid_ext_ident(id)) {
            return Ok(Self::Toggle(format!("state.{key}")));
        }
        if let Some((ext, command)) = super::parse_ext_widget_id(action) {
            return Ok(Self::Command { extension: ext.into(), command: command.into() });
        }
        let native = DesktopAction::parse(action).ok_or_else(|| format!("unknown desktop action {action:?}"))?;
        if target == LayoutTarget::Page && native.needs_game() {
            return Err("a page has no game in focus".into());
        }
        Ok(Self::Desktop(native))
    }
}

/// Numeric value supplied by the host or an installed extension. Missing
/// values reserve no space. Never turn arbitrary strings into numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct Meter {
    pub field: String,
    pub max: f32,
    pub color: Option<super::ColorExpr>,
}

impl Meter {
    pub const FIELDS: &[&str] = &["game.score", "game.year", "game.copies", "library.count", "library.visible", "library.selected"];

    pub fn check_field(target: LayoutTarget, name: &str) -> Result<(), String> {
        if ext_data::parse_ext_path(name).is_some() {
            return Ok(());
        }
        if !Self::FIELDS.contains(&name) {
            return Err(format!("a meter needs a numeric field, got {name:?}"));
        }
        check_field(target, name)
    }

    pub fn fraction(&self, values: Option<&Values>, ext: Option<&super::ExtThemeData>) -> Option<f32> {
        let v = match ext_data::parse_ext_path(&self.field) {
            Some((id, path)) => ext?.get(id, path)?,
            None => values?.get(&self.field)?,
        };
        Some((v.as_f64()? / f64::from(self.max)).clamp(0., 1.) as f32)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextFont {
    #[default]
    Ui,
    Display,
    Mono,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub action: ButtonAction,
    pub label: Option<String>,
    pub icon: Option<String>,
    pub color: Option<super::ColorExpr>,
    pub hover: Option<super::ColorExpr>,
    pub size: f32,
}

#[cfg(test)]
mod tests {
    use super::super::{parse_layout, resolve_template};
    use super::*;
    use serde_json::json;

    #[test]
    fn text_templates_are_one_pass_and_scoped_to_the_layout() {
        let mut values = Values::new();
        values.insert("game.title".into(), json!("{game.year} <title>"));
        values.insert("game.year".into(), json!(2026));
        values.insert("game.score".into(), json!(92));
        let template = "{game.title} {game.year} {game.score|percent} {game.status}";
        check_template(LayoutTarget::Focus, template).unwrap();
        assert_eq!(resolve_template(template, Some(&values), None), "{game.year} <title> 2026 92% ");
        for bad in ["{game.typo}", "{game.title|eval}", "{game.title", "{game.title}}", "{game.{title}}", "{ext.}"] {
            assert!(check_template(LayoutTarget::Focus, bad).is_err(), "{bad}");
        }
        assert!(check_template(LayoutTarget::Card, "{game.title} · {game.caption}").is_ok());
        assert!(check_template(LayoutTarget::Card, "{game.score}").is_err());
        assert!(check_template(LayoutTarget::Page, "{game.title}").is_err());
    }

    #[test]
    fn meters_are_typed_bounded_and_prefer_the_current_game() {
        let mut meter = Meter { field: "game.score".into(), max: 100., color: None };
        for (value, expected) in [(json!(-2), Some(0.)), (json!(71), Some(0.71)), (json!(200), Some(1.)), (json!("22"), None)] {
            assert_eq!(meter.fraction(Some(&Values::from([("game.score".into(), value)])), None), expected);
        }
        meter.field = "ext.goals.percent".into();
        let mut ext = super::super::ExtThemeData::default();
        assert_eq!(meter.fraction(None, Some(&ext)), None);
        std::sync::Arc::make_mut(&mut ext.global).insert("goals.percent".into(), json!(44));
        assert_eq!(meter.fraction(None, Some(&ext)), Some(0.44));
        ext.game.insert("goals.percent".into(), json!(81));
        assert_eq!(meter.fraction(None, Some(&ext)), Some(0.81));
        for attr in [r#"field="game.store""#, r#"field="ext.bad""#, r#"field="game.score" max="0""#, r#"field="game.score" max="NaN""#] {
            assert!(parse_layout(LayoutTarget::Focus, &format!("<col><meter {attr}/></col>"), &[]).is_err());
        }
        let xml = r#"<col><meter field="ext.goals.percent"/></col>"#;
        let t = parse_layout(LayoutTarget::Card, xml, &[]).unwrap().0;
        assert!(t.needs_api_2() && t.uses_ext_data());
    }

    #[test]
    fn scoped_values_drive_only_their_own_branch() {
        let xml = r#"<col><when expr="game.score >= 80 &amp;&amp; !state.minimal"><widget id="game.rating"/></when></col>"#;
        let t = parse_layout(LayoutTarget::Focus, xml, &[]).unwrap().0;
        let options = BTreeMap::new();
        let mut values = Values::new();
        let shows = |v: &Values| {
            let ctx = super::super::EvalCtx { values: Some(v), ..super::super::EvalCtx::new(&options) };
            !t.evaluate(&ctx).children().is_empty()
        };
        assert!(!shows(&values));
        values.insert("game.score".into(), json!(81));
        assert!(shows(&values));
        values.insert("state.minimal".into(), json!(true));
        assert!(!shows(&values));
        assert!(parse_layout(LayoutTarget::Page, r#"<col><when expr="game.title"><widget id="page.content"/></when></col>"#, &[]).is_err());
        assert!(parse_layout(LayoutTarget::Card, r#"<col><when expr="state.more"/></col>"#, &[]).is_err());
    }

    #[test]
    fn buttons_are_static_and_declarative() {
        for attribute in [r#"action="view.grid""#, r#"action="toggle.more" label="More""#, r#"action="ext:planner.start""#] {
            let xml = format!("<row><button {attribute}/></row>");
            let (layout, warnings) = parse_layout(LayoutTarget::Focus, &xml, &[]).unwrap();
            assert!(warnings.is_empty() && layout.needs_api_2());
            assert!(parse_layout(LayoutTarget::Card, &xml, &[]).is_err());
        }
        for attribute in [
            r#"action="toggle.more""#,
            r#"action="toggle.*" label="X""#,
            r#"action="game.play""#,
            r#"action="ext:planner.start" label="Quit""#,
            r#"action="{ext.demo.command}""#,
            r#"action="exec:sh""#,
        ] {
            let xml = format!("<row><button {attribute}/></row>");
            assert!(parse_layout(LayoutTarget::Drawer, &xml, &[]).is_err(), "{attribute}");
        }
    }
}
