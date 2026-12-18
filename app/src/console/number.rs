use gpui_kit::SharedString;
use serde_json::{json, Number, Value as Json};

use super::list::{Row, Value};

/// The most values a fractional range may have to be offered as a choice.
const MAX_CHOICES: f64 = 500.;
const MAX_DECIMALS: u32 = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumSpec {
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Always above 0.
    pub step: f64,
    pub decimals: u32,
}

/// How a spec is shown, and so how its row's changes are read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Stepper,
    /// ◀ ▶ over the listed values of a short fractional range.
    Choices,
    Typed,
}

fn decimals_of(v: f64) -> u32 {
    let mut d = 0;
    let mut x = v.abs();
    while d < MAX_DECIMALS && (x - x.round()).abs() > 1e-9 {
        x *= 10.;
        d += 1;
    }
    d
}

impl NumSpec {
    /// The spec of a field with these bounds and `step` (1 when none), whose current value is `value`.
    pub fn new(min: Option<f64>, max: Option<f64>, step: Option<f64>, value: f64) -> Self {
        let step = step.filter(|s| s.is_finite() && *s > 0.).unwrap_or(1.);
        let decimals = [step, min.unwrap_or(0.), value].into_iter().map(decimals_of).max().unwrap_or(0);
        Self { min: min.filter(|v| v.is_finite()), max: max.filter(|v| v.is_finite()), step, decimals }
    }

    pub fn shape(&self) -> Shape {
        if self.decimals == 0 {
            return Shape::Stepper;
        }
        match (self.min, self.max) {
            (Some(lo), Some(hi)) if (hi - lo) / self.step <= MAX_CHOICES => Shape::Choices,
            _ => Shape::Typed,
        }
    }

    /// `v` inside the bounds.
    pub fn clamp(&self, v: f64) -> f64 {
        let v = self.min.map_or(v, |lo| v.max(lo));
        self.max.map_or(v, |hi| v.min(hi))
    }

    /// `v` as text with the spec's decimals (no trailing zeros).
    pub fn format(&self, v: f64) -> String {
        let text = format!("{v:.*}", self.decimals as usize);
        if self.decimals == 0 {
            return text;
        }
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }

    /// What the user typed, inside the bounds; `None` when it is not a number.
    pub fn parse(&self, text: &str) -> Option<f64> {
        let v: f64 = text.trim().replace(',', ".").parse().ok().filter(|v: &f64| v.is_finite())?;
        Some(self.clamp(v))
    }

    /// The JSON number for `v` (a whole number when the spec has no decimals).
    pub fn to_json(self, v: f64) -> Json {
        if self.decimals == 0 {
            return json!(v.round() as i64);
        }
        Number::from_f64(v).map_or(Json::Null, Json::Number)
    }

    fn choice_count(&self) -> usize {
        match (self.min, self.max) {
            (Some(lo), Some(hi)) => ((hi - lo) / self.step).floor() as usize + 1,
            _ => 1,
        }
    }

    /// The row `id` showing `value`.
    pub fn row(&self, id: impl Into<SharedString>, label: impl Into<SharedString>, value: f64) -> Row {
        match self.shape() {
            Shape::Stepper => {
                let lo = self.min.map_or(i64::MIN / 4, |v| v.ceil() as i64);
                let hi = self.max.map_or(i64::MAX / 4, |v| v.floor() as i64);
                Row::number(id, label, value.round() as i64, lo, hi, self.step.round().max(1.) as i64, "")
            }
            Shape::Choices => {
                let lo = self.min.unwrap_or(0.);
                let options: Vec<SharedString> = (0..self.choice_count()).map(|i| self.format(lo + i as f64 * self.step).into()).collect();
                let index = ((self.clamp(value) - lo) / self.step).round().max(0.) as usize;
                Row::choice(id, label, options, index).compact()
            }
            Shape::Typed => Row::text(id, label, self.format(value)),
        }
    }

    /// The number a ◀ ▶ change of the row says; `None` for typed rows.
    pub fn read(&self, value: &Value) -> Option<f64> {
        match value {
            Value::Number { value, .. } => Some(*value as f64),
            Value::Choice { index, .. } => Some(self.clamp(self.min.unwrap_or(0.) + *index as f64 * self.step)),
            _ => None,
        }
    }
}
