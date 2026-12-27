//! Layouts arrange validated HUI children in logical pixels. Colours stay tied to the desktop theme.

use heronite_package::id::one_line;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{opt_gap, Gap};
use crate::ExtError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutDirection {
    #[default]
    Column,
    Row,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutAlign {
    Start,
    Center,
    End,
    #[default]
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutJustify {
    #[default]
    Start,
    Center,
    End,
    Between,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutBackground {
    #[default]
    None,
    Panel,
    Card,
    Accent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutStyle {
    pub direction: LayoutDirection,
    pub align: LayoutAlign,
    pub justify: LayoutJustify,
    pub wrap: bool,
    /// An equal starting width for the children of a wrapping row.
    pub min_item_width: Option<u16>,
    pub gap: u16,
    pub padding: u16,
    pub max_width: Option<u16>,
    pub min_height: Option<u16>,
    /// Flex sizing of this layout in its parent.
    pub grow: u16,
    pub basis: Option<u16>,
    pub background: LayoutBackground,
    pub border: bool,
    pub radius: Option<u16>,
}

pub(super) fn flag(obj: &Map<String, Value>, name: &str, default: bool) -> Result<bool, ExtError> {
    match obj.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(ExtError::Hui(format!("{name} must be a boolean"))),
    }
}

fn choice<T: serde::de::DeserializeOwned + Default>(obj: &Map<String, Value>, name: &str) -> Result<T, ExtError> {
    match obj.get(name) {
        None | Some(Value::Null) => Ok(T::default()),
        Some(v @ Value::String(_)) => T::deserialize(v).map_err(|e| ExtError::Hui(format!("layout {name}: {}", one_line(&e.to_string())))),
        Some(_) => Err(ExtError::Hui(format!("layout {name} must be a string"))),
    }
}

pub(super) fn bounded(obj: &Map<String, Value>, name: &str, min: u16, max: u16) -> Result<Option<u16>, ExtError> {
    match obj.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| (min..=max).contains(n))
            .map(Some)
            .ok_or_else(|| ExtError::Hui(format!("{name} must be a whole number from {min} to {max}"))),
    }
}

impl LayoutStyle {
    pub(super) fn parse(obj: &Map<String, Value>) -> Result<Self, ExtError> {
        let number = |name, min, max| bounded(obj, name, min, max);
        let gap = match obj.get("gap") {
            Some(v) if v.is_number() => number("gap", 0, 64)?.unwrap_or(Gap::Normal.pixels()),
            value => opt_gap(value)?.pixels(),
        };
        let direction = choice(obj, "direction")?;
        let min_item_width = number("minItemWidth", 32, 2048)?;
        let wrap = flag(obj, "wrap", min_item_width.is_some())?;
        if min_item_width.is_some() && !wrap {
            return Err(ExtError::Hui("layout minItemWidth requires wrapping".into()));
        }
        if wrap && direction != LayoutDirection::Row {
            return Err(ExtError::Hui("layout wrap and minItemWidth need direction \"row\"".into()));
        }
        Ok(Self {
            direction,
            align: choice(obj, "align")?,
            justify: choice(obj, "justify")?,
            wrap,
            min_item_width,
            gap,
            padding: number("padding", 0, 96)?.unwrap_or(0),
            max_width: number("maxWidth", 32, 4096)?,
            min_height: number("minHeight", 0, 1024)?,
            grow: number("grow", 0, 12)?.unwrap_or(0),
            basis: number("basis", 0, 2048)?,
            background: choice(obj, "background")?,
            border: flag(obj, "border", false)?,
            radius: number("radius", 0, 64)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::hui::{parse_hui_surface, HuiNode, HuiSurface, MAX_HUI_DEPTH, MAX_HUI_NODES};

    fn widget(node: Value) -> Result<HuiSurface, ExtError> {
        parse_hui_surface("demo", "stats", json!({ "kind": "widget", "body": [node] }))
    }

    #[test]
    fn pages_choose_a_maximum_width_within_the_window() {
        let page = |width: Value| parse_hui_surface("demo", "stats", json!({"kind":"page","title":"Stats","maxWidth":width}));
        assert!(matches!(page(json!(1440)), Ok(HuiSurface::Page { max_width: Some(1440), .. })));
        assert!(matches!(page(Value::Null), Ok(HuiSurface::Page { max_width: None, .. })));
        assert!(page(json!(319)).is_err());
        assert!(page(json!(4097)).is_err());
    }

    #[test]
    fn responsive_layout_and_disclosure_round_trip() {
        let surface = widget(json!({
            "type":"layout", "direction":"row", "minItemWidth":180, "background":"panel", "padding":16, "border":true,
            "children":[
                {"type":"layout","align":"center","justify":"between","gap":"tight","children":[{"type":"text","text":"Games"}]},
                {"type":"disclosure","id":"settings","title":"Settings","children":[{"type":"button","action":"edit","label":"Edit"}]}
            ]
        }))
        .unwrap();
        let HuiSurface::Widget { body, .. } = &surface else { panic!() };
        let HuiNode::Layout { style, children, .. } = &body[0] else { panic!() };
        assert_eq!(style.min_item_width, Some(180));
        assert!(style.wrap && style.border);
        assert_eq!(style.background, LayoutBackground::Panel);
        assert_eq!(style.padding, 16);
        assert!(matches!(&children[0], HuiNode::Layout { style, .. } if style.direction == LayoutDirection::Column && style.gap == 6));
        assert!(matches!(&children[1], HuiNode::Disclosure { id, open: false, .. } if id == "ext:demo:stats:settings"));
        let encoded = serde_json::to_value(&surface).unwrap();
        assert_eq!(encoded["body"][0]["minItemWidth"], 180);
        assert_eq!(serde_json::from_value::<HuiSurface>(encoded).unwrap(), surface);
    }

    #[test]
    fn layout_rejects_unbounded_sizes_and_unknown_styles() {
        let layout = json!({
            "type":"layout","direction":"row","minItemWidth":32,"gap":0,"grow":12,"basis":0,"radius":64,
            "padding":96,"maxWidth":4096,"minHeight":1024,"align":"stretch","justify":"end","border":true
        });
        widget(layout.clone()).unwrap();
        for (field, value) in [
            ("minItemWidth", json!(31)),
            ("wrap", json!(false)),
            ("direction", json!("column")),
            ("gap", json!(64.5)),
            ("gap", json!(65)),
            ("padding", json!(-1)),
            ("padding", json!(97)),
            ("radius", json!(65)),
            ("maxWidth", json!(4097)),
            ("minHeight", json!(1025)),
            ("basis", json!(2049)),
            ("grow", json!(13)),
            ("align", json!("middle")),
            ("justify", json!("stretch")),
            ("background", json!("#000000")),
            ("border", json!(1)),
            ("direction", json!({"row":null})),
        ] {
            let mut bad = layout.clone();
            bad[field] = value;
            assert!(widget(bad).is_err(), "{field}");
        }
        for title in [json!(" "), json!("\u{202e}bad"), json!("ok".repeat(61))] {
            assert!(widget(json!({"type":"disclosure","title":title})).is_err());
        }
        assert!(widget(json!({"type":"disclosure","title":"More","open":"false"})).is_err());
    }

    #[test]
    fn hidden_children_still_obey_surface_limits_and_validation() {
        let hidden = |children: Value| json!({"type":"disclosure","id":"box","title":"More","children":children});
        assert!(widget(hidden(json!([{"type":"layout","id":"box"}]))).unwrap_err().to_string().contains("duplicate node id"));
        assert!(widget(hidden(json!([{"type":"image","src":"file:///bad"}]))).is_err());
        let mut nested = json!({"type":"divider"});
        for _ in 0..MAX_HUI_DEPTH {
            nested = json!({"type":"layout","children":[nested]});
        }
        assert!(widget(nested).unwrap_err().to_string().contains("maximum depth"));
        let too_many = hidden(Value::Array(vec![json!({"type":"divider"}); MAX_HUI_NODES]));
        assert!(widget(too_many).unwrap_err().to_string().contains("maximum of"));
    }
}
