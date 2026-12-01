//! Host-side validation and `when`/`visible`/`enabled` expression evaluation
//! for Settings Schema v2 (`heronite_ext::schema`).

use std::collections::BTreeMap;
use std::path::Path;

use heronite_ext::permissions::origin_of;
use heronite_ext::schema::{FieldKind, SettingField, SettingsSchema};
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use serde_json::Value;

/// Validates every visible and enabled value-holding field of `schema`.
/// Returns a map from field key (or nested key) to the translated error text.
pub(super) fn validate_all(
    schema: &SettingsSchema,
    ext_id: &str,
    values: &BTreeMap<String, Value>,
    secrets_set: &BTreeMap<String, bool>,
    secret_edits: &BTreeMap<String, Option<String>>,
    snapshot: &ExtSnapshot,
) -> BTreeMap<String, String> {
    let mut errors = BTreeMap::new();
    for field in &schema.fields {
        if !field.kind.has_value() {
            continue;
        }
        if !is_visible(field, ext_id, values, snapshot) || !is_enabled(field, ext_id, values, snapshot) {
            continue;
        }
        if field.kind == FieldKind::Secret {
            let pending = secret_edits.get(&field.key);
            let stored = secrets_set.get(&field.key).copied().unwrap_or(false);
            let err = match pending {
                Some(Some(new_val)) => validate_text_rules(field, new_val, true),
                Some(None) => {
                    if field.validate.required {
                        Some(tr!("This field is required.").into())
                    } else {
                        None
                    }
                }
                None => {
                    if field.validate.required && !stored {
                        Some(tr!("This field is required.").into())
                    } else {
                        None
                    }
                }
            };
            if let Some(msg) = err {
                errors.insert(field.key.clone(), msg);
            }
        } else if let Some(msg) = validate_field(field, values.get(&field.key)) {
            errors.insert(field.key.clone(), msg);
        }
    }
    errors
}

/// Validates a single non-secret field value.
pub(super) fn validate_field(field: &SettingField, value: Option<&Value>) -> Option<String> {
    match &field.kind {
        FieldKind::Text => {
            let s = value.and_then(Value::as_str).unwrap_or("");
            validate_text_rules(field, s, false)
        }
        FieldKind::Secret => {
            let s = value.and_then(Value::as_str).unwrap_or("");
            validate_text_rules(field, s, true)
        }
        FieldKind::LocalOrigin => {
            let s = value.and_then(Value::as_str).unwrap_or("").trim();
            if s.is_empty() {
                return field.validate.required.then(|| tr!("This field is required.").into());
            }
            if origin_of(s).is_err() {
                return Some(tr!("Enter a valid http:// or https:// address.").into());
            }
            validate_text_rules(field, s, false)
        }
        FieldKind::Url { grants_host } => {
            let s = value.and_then(Value::as_str).unwrap_or("").trim();
            if s.is_empty() {
                return field.validate.required.then(|| tr!("This field is required.").into());
            }
            let valid =
                if *grants_host { heronite_package::id::https_url(s) } else { s.starts_with("https://") || s.starts_with("http://") };
            if !valid {
                return Some(tr!("Enter a valid https:// URL.").into());
            }
            validate_text_rules(field, s, false)
        }
        FieldKind::Number { min, max, step } => {
            let step = *step;
            let lo = min.or(field.validate.min);
            let hi = max.or(field.validate.max);
            match value {
                None | Some(Value::Null) => field.validate.required.then(|| tr!("This field is required.").into()),
                Some(Value::String(s)) if s.trim().is_empty() => field.validate.required.then(|| tr!("This field is required.").into()),
                Some(Value::String(s)) => match s.trim().parse::<f64>() {
                    Ok(n) if n.is_finite() => check_number(n, lo, hi, step),
                    _ => Some(tr!("Enter a valid number.").into()),
                },
                Some(Value::Number(n)) => match n.as_f64() {
                    Some(n) if n.is_finite() => check_number(n, lo, hi, step),
                    _ => Some(tr!("Enter a valid number.").into()),
                },
                _ => Some(tr!("Enter a valid number.").into()),
            }
        }
        FieldKind::Switch => None,
        FieldKind::Select { .. } => {
            let s = value.and_then(Value::as_str).unwrap_or("").trim();
            if field.validate.required && s.is_empty() {
                return Some(tr!("Choose an option.").into());
            }
            stale_option(field, value)
        }
        FieldKind::Multiselect { .. } => {
            let selected: Vec<&str> =
                value.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            if field.validate.required && selected.is_empty() {
                return Some(tr!("Select at least one option.").into());
            }
            stale_option(field, value)
        }
        FieldKind::Folder { .. } | FieldKind::File { .. } => {
            let s = value.and_then(Value::as_str).unwrap_or("").trim();
            if s.is_empty() {
                return field.validate.required.then(|| tr!("This field is required.").into());
            }
            // A handle id (`h...`) was granted by the host; check extension/existence only when a path is present.
            if Path::new(s).is_absolute() {
                if field.validate.must_exist && !Path::new(s).exists() {
                    return Some(tr!("The selected path does not exist.").into());
                }
                if matches!(field.kind, FieldKind::File { .. }) && !field.validate.ext.is_empty() {
                    let ext = Path::new(s).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
                    if !field.validate.ext.iter().any(|allowed| allowed == &ext) {
                        return Some(tr!("Allowed file types: {types}", types = field.validate.ext.join(", ")));
                    }
                }
            }
            None
        }
        FieldKind::List { min, max, item } => {
            let items = value.and_then(Value::as_array);
            let len = items.map_or(0, Vec::len) as u32;
            if len < *min || (field.validate.required && len == 0) {
                return Some(tr!("Add at least {min} item(s).", min = (*min).max(u32::from(field.validate.required))));
            }
            if len > *max {
                return Some(tr!("At most {max} items are allowed.", max = *max));
            }
            if let Some(arr) = items {
                for (idx, row) in arr.iter().enumerate() {
                    let obj = row.as_object();
                    for sub in item {
                        let sub_val = obj.and_then(|m| m.get(&sub.key));
                        if let Some(err) = validate_field(sub, sub_val) {
                            let label = sub.label.as_deref().unwrap_or(&sub.key);
                            return Some(tr!("Item {n} ({label}): {err}", n = idx + 1, label = label.to_owned(), err = err));
                        }
                    }
                }
            }
            None
        }
        FieldKind::Table { column, .. } => {
            if let Some(map) = value.and_then(Value::as_object) {
                for (row_id, row_val) in map {
                    let obj = row_val.as_object();
                    for col in column {
                        if let Some(err) = validate_field(col, obj.and_then(|m| m.get(&col.key))) {
                            let label = col.label.as_deref().unwrap_or(&col.key);
                            return Some(tr!("{row} ({label}): {err}", row = row_id.clone(), label = label.to_owned(), err = err));
                        }
                    }
                }
            }
            None
        }
        FieldKind::Button { .. } | FieldKind::Status { .. } | FieldKind::Info | FieldKind::Link { .. } | FieldKind::View { .. } => None,
    }
}

/// What is wrong with the path the user picked for the folder or file field
/// `field` (`None` when it is fine): a handle id hides the path afterwards, so
/// `must_exist`, `ext` and the file `filters` are checked here, at pick time.
/// `is_dir` / `is_file` are what the path is on disk.
pub(super) fn pick_problem(field: &SettingField, is_dir: bool, is_file: bool, path: &Path) -> Option<String> {
    match &field.kind {
        FieldKind::Folder { .. } => {
            if is_file {
                return Some(tr!("Pick a folder, not a file.").into());
            }
            (field.validate.must_exist && !is_dir).then(|| tr!("The selected path does not exist.").into())
        }
        FieldKind::File { filters, .. } => {
            if is_dir {
                return Some(tr!("Pick a file, not a folder.").into());
            }
            if !is_file {
                return field.validate.must_exist.then(|| tr!("The selected path does not exist.").into());
            }
            let mut allowed: Vec<String> =
                filters.iter().chain(&field.validate.ext).map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase()).collect();
            allowed.retain(|e| !e.is_empty());
            allowed.dedup();
            if allowed.is_empty() {
                return None;
            }
            let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
            (!allowed.contains(&ext)).then(|| tr!("Allowed file types: {types}", types = allowed.join(", ")))
        }
        _ => None,
    }
}

/// A saved choice the (listed) options no longer have: invalid until the
/// user picks again. Options read from the host catalog are not checked here.
pub(super) fn stale_option(field: &SettingField, value: Option<&Value>) -> Option<String> {
    let (options, options_from) = match &field.kind {
        FieldKind::Select { options, options_from } | FieldKind::Multiselect { options, options_from } => (options, options_from),
        _ => return None,
    };
    if options_from.is_some() || options.is_empty() {
        return None;
    }
    let chosen: Vec<&str> = match value {
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    chosen.iter().any(|c| !options.iter().any(|o| o.value == *c)).then(|| tr!("This option is no longer available.").into())
}

/// Bounds, then the step: the value is a whole number of steps from the
/// minimum (from 0 without one).
fn check_number(n: f64, lo: Option<f64>, hi: Option<f64>, step: Option<f64>) -> Option<String> {
    if let Some(err) = check_number_bounds(n, lo, hi) {
        return Some(err);
    }
    let step = step.filter(|s| s.is_finite() && *s > 0.0)?;
    (!on_step(n, lo.unwrap_or(0.0), step)).then(|| tr!("Must be a multiple of {step}.", step = format_num(step)))
}

/// Whether `n` is `base` plus a whole number of `step`s (floating point
/// error of a few ulps allowed).
pub(super) fn on_step(n: f64, base: f64, step: f64) -> bool {
    let k = (n - base) / step;
    (k - k.round()).abs() < 1e-9 * k.abs().max(1.0)
}

fn check_number_bounds(n: f64, lo: Option<f64>, hi: Option<f64>) -> Option<String> {
    if let Some(min) = lo {
        if n < min {
            return Some(tr!("Must be at least {min}.", min = format_num(min)));
        }
    }
    if let Some(max) = hi {
        if n > max {
            return Some(tr!("Must be at most {max}.", max = format_num(max)));
        }
    }
    None
}

pub(super) fn format_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn validate_text_rules(field: &SettingField, s: &str, trim_required_only: bool) -> Option<String> {
    let check = if trim_required_only { s } else { s.trim() };
    if check.is_empty() {
        return field.validate.required.then(|| tr!("This field is required.").into());
    }
    let len = s.chars().count() as u32;
    if let Some(min) = field.validate.min_len {
        if len < min {
            return Some(tr!("Must be at least {min} characters.", min = min));
        }
    }
    if let Some(max) = field.validate.max_len {
        if len > max {
            return Some(tr!("Must be at most {max} characters.", max = max));
        }
    }
    if let Some(pat) = &field.validate.pattern {
        if !matches_pattern(pat, s) {
            return Some(tr!("Value does not match the required format.").into());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Visibility & enablement expression evaluator (`visible`, `enabled`).

pub(super) fn is_visible(field: &SettingField, ext_id: &str, values: &BTreeMap<String, Value>, snapshot: &ExtSnapshot) -> bool {
    match field.visible.as_deref() {
        Some(expr) => eval_when(expr, ext_id, values, snapshot),
        None => true,
    }
}

pub(super) fn is_enabled(field: &SettingField, ext_id: &str, values: &BTreeMap<String, Value>, snapshot: &ExtSnapshot) -> bool {
    match field.enabled.as_deref() {
        Some(expr) => eval_when(expr, ext_id, values, snapshot),
        None => true,
    }
}

/// Evaluates a host `WhenExpr` over `setting.<key>` and `ext.<id>.<key>`.
pub(super) fn eval_when(expr: &str, ext_id: &str, values: &BTreeMap<String, Value>, snapshot: &ExtSnapshot) -> bool {
    let expr = expr.trim();
    if expr.is_empty() {
        return true;
    }
    // Split on top-level `||`, then `&&`.
    let or_parts = split_top_level(expr, "||");
    if or_parts.len() > 1 {
        return or_parts.into_iter().any(|p| eval_when(p, ext_id, values, snapshot));
    }
    let and_parts = split_top_level(expr, "&&");
    if and_parts.len() > 1 {
        return and_parts.into_iter().all(|p| eval_when(p, ext_id, values, snapshot));
    }
    if let Some(inner) = strip_parens(expr) {
        return eval_when(inner, ext_id, values, snapshot);
    }
    if let Some(rest) = expr.strip_prefix('!') {
        return !eval_when(rest, ext_id, values, snapshot);
    }
    if let Some((lhs, rhs)) = split_once_outside_quotes(expr, "==") {
        return resolve_operand(lhs.trim(), ext_id, values, snapshot) == resolve_operand(rhs.trim(), ext_id, values, snapshot);
    }
    if let Some((lhs, rhs)) = split_once_outside_quotes(expr, "!=") {
        return resolve_operand(lhs.trim(), ext_id, values, snapshot) != resolve_operand(rhs.trim(), ext_id, values, snapshot);
    }
    is_truthy(&resolve_operand(expr, ext_id, values, snapshot))
}

fn resolve_operand(token: &str, ext_id: &str, values: &BTreeMap<String, Value>, snapshot: &ExtSnapshot) -> Value {
    match token {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" => Value::Null,
        t if (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2) || (t.starts_with('"') && t.ends_with('"') && t.len() >= 2) => {
            Value::String(t[1..t.len() - 1].to_owned())
        }
        t if t.parse::<f64>().is_ok() => t.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map_or(Value::Null, Value::Number),
        t => {
            if let Some(key) = t.strip_prefix("setting.") {
                return values.get(key).cloned().unwrap_or(Value::Null);
            }
            if let Some(rest) = t.strip_prefix("ext.") {
                if let Some((id, key)) = rest.split_once('.') {
                    return snapshot.get_global(id, key).cloned().unwrap_or(Value::Null);
                }
            }
            if let Some(key) = t.strip_prefix("data:") {
                return snapshot.get_global(ext_id, key).cloned().unwrap_or(Value::Null);
            }
            values.get(t).cloned().unwrap_or(Value::Null)
        }
    }
}

fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

fn strip_parens(s: &str) -> Option<&str> {
    if !(s.starts_with('(') && s.ends_with(')')) {
        return None;
    }
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'\'' | b'"' => quote = Some(b),
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 && i + 1 < bytes.len() {
                    return None;
                }
            }
            _ => {}
        }
    }
    (depth == 0).then(|| &s[1..s.len() - 1])
}

fn split_top_level<'a>(s: &'a str, sep: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut start = 0;
    let bytes = s.as_bytes();
    let sep_b = sep.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' => quote = Some(b),
            b'(' => depth += 1,
            b')' => depth = (depth - 1).max(0),
            _ if depth == 0 && bytes[i..].starts_with(sep_b) => {
                out.push(&s[start..i]);
                i += sep_b.len();
                start = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

fn split_once_outside_quotes<'a>(s: &'a str, sep: &str) -> Option<(&'a str, &'a str)> {
    let parts = split_top_level(s, sep);
    (parts.len() == 2).then(|| (parts[0], parts[1]))
}

// ---------------------------------------------------------------------------
// Bounded, linear-time Thompson NFA regex matcher for `validate.pattern`.
// `schema.rs` specifies: "A regular expression the whole value must match".

/// Matches `pattern` against the entire string `text` in linear time (Thompson NFA).
pub(super) fn matches_pattern(pattern: &str, text: &str) -> bool {
    let Some(prog) = compile_nfa(pattern) else {
        // Manifest already checked syntax; fail safe if an exotic feature appears.
        return true;
    };
    run_nfa(&prog, text)
}

#[derive(Clone, Debug)]
enum CharMatch {
    Any,
    Literal(char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
    Class { negated: bool, items: Vec<ClassItem> },
}

#[derive(Clone, Debug)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit,
    Word,
    Space,
}

impl CharMatch {
    fn matches(&self, c: char) -> bool {
        match self {
            Self::Any => c != '\n',
            Self::Literal(x) => c == *x,
            Self::Digit => c.is_ascii_digit(),
            Self::NonDigit => !c.is_ascii_digit(),
            Self::Word => c.is_ascii_alphanumeric() || c == '_',
            Self::NonWord => !(c.is_ascii_alphanumeric() || c == '_'),
            Self::Space => c.is_ascii_whitespace(),
            Self::NonSpace => !c.is_ascii_whitespace(),
            Self::Class { negated, items } => {
                let hit = items.iter().any(|it| match it {
                    ClassItem::Single(x) => c == *x,
                    ClassItem::Range(a, b) => c >= *a && c <= *b,
                    ClassItem::Digit => c.is_ascii_digit(),
                    ClassItem::Word => c.is_ascii_alphanumeric() || c == '_',
                    ClassItem::Space => c.is_ascii_whitespace(),
                });
                if *negated {
                    !hit
                } else {
                    hit
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Inst {
    Match(CharMatch, usize),
    Split(usize, usize),
    Jump(usize),
    AnchorStart(usize),
    AnchorEnd(usize),
    Accept,
}

#[derive(Clone, Debug)]
enum Ast {
    Empty,
    AnchorStart,
    AnchorEnd,
    Atom(CharMatch),
    Seq(Vec<Ast>),
    Alt(Vec<Ast>),
    Repeat { node: Box<Ast>, min: usize, max: Option<usize> },
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn parse_alt(&mut self) -> Option<Ast> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.next();
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Some(branches.pop().unwrap())
        } else {
            Some(Ast::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Option<Ast> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == ')' || c == '|' {
                break;
            }
            let atom = self.parse_atom()?;
            let repeated = self.parse_quantifier(atom)?;
            items.push(repeated);
        }
        if items.is_empty() {
            Some(Ast::Empty)
        } else if items.len() == 1 {
            Some(items.pop().unwrap())
        } else {
            Some(Ast::Seq(items))
        }
    }

    fn parse_atom(&mut self) -> Option<Ast> {
        let c = self.next()?;
        match c {
            '^' => Some(Ast::AnchorStart),
            '$' => Some(Ast::AnchorEnd),
            '.' => Some(Ast::Atom(CharMatch::Any)),
            '(' => {
                // Handle non-capturing `(?:...)`.
                if self.peek() == Some('?') && self.chars.get(self.pos + 1) == Some(&':') {
                    self.pos += 2;
                }
                let inner = self.parse_alt()?;
                if self.next() != Some(')') {
                    return None;
                }
                Some(inner)
            }
            '[' => self.parse_class(),
            '\\' => self.parse_escape().map(Ast::Atom),
            other => Some(Ast::Atom(CharMatch::Literal(other))),
        }
    }

    fn parse_escape(&mut self) -> Option<CharMatch> {
        let c = self.next()?;
        Some(match c {
            'd' => CharMatch::Digit,
            'D' => CharMatch::NonDigit,
            'w' => CharMatch::Word,
            'W' => CharMatch::NonWord,
            's' => CharMatch::Space,
            'S' => CharMatch::NonSpace,
            'n' => CharMatch::Literal('\n'),
            'r' => CharMatch::Literal('\r'),
            't' => CharMatch::Literal('\t'),
            other => CharMatch::Literal(other),
        })
    }

    fn parse_class(&mut self) -> Option<Ast> {
        let negated = if self.peek() == Some('^') {
            self.next();
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        while let Some(c) = self.next() {
            if c == ']' && !first {
                return Some(Ast::Atom(CharMatch::Class { negated, items }));
            }
            first = false;
            if c == '\\' {
                let esc = self.next()?;
                match esc {
                    'd' => items.push(ClassItem::Digit),
                    'w' => items.push(ClassItem::Word),
                    's' => items.push(ClassItem::Space),
                    'n' => items.push(ClassItem::Single('\n')),
                    'r' => items.push(ClassItem::Single('\r')),
                    't' => items.push(ClassItem::Single('\t')),
                    other => items.push(ClassItem::Single(other)),
                }
                continue;
            }
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&n| n != ']') {
                self.next(); // '-'
                let end = match self.next()? {
                    '\\' => self.next()?,
                    x => x,
                };
                items.push(ClassItem::Range(c, end));
            } else {
                items.push(ClassItem::Single(c));
            }
        }
        None
    }

    fn parse_quantifier(&mut self, node: Ast) -> Option<Ast> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.next();
                (0, None)
            }
            Some('+') => {
                self.next();
                (1, None)
            }
            Some('?') => {
                self.next();
                (0, Some(1))
            }
            Some('{') => {
                let save = self.pos;
                self.next();
                if let Some(bounds) = self.parse_brace_bounds() {
                    bounds
                } else {
                    self.pos = save;
                    return Some(node);
                }
            }
            _ => return Some(node),
        };
        // Optional lazy `?` suffix doesn't affect full-string acceptance.
        if self.peek() == Some('?') {
            self.next();
        }
        Some(Ast::Repeat { node: Box::new(node), min, max })
    }

    fn parse_brace_bounds(&mut self) -> Option<(usize, Option<usize>)> {
        let min = self.read_usize()?;
        match self.next()? {
            '}' => Some((min, Some(min))),
            ',' => {
                if self.peek() == Some('}') {
                    self.next();
                    Some((min, None))
                } else {
                    let max = self.read_usize()?;
                    if self.next() != Some('}') || max < min || max > 256 {
                        return None;
                    }
                    Some((min, Some(max)))
                }
            }
            _ => None,
        }
    }

    fn read_usize(&mut self) -> Option<usize> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.next();
        }
        if self.pos == start {
            return None;
        }
        let s: String = self.chars[start..self.pos].iter().collect();
        s.parse::<usize>().ok().filter(|&n| n <= 256)
    }
}

fn compile_nfa(pattern: &str) -> Option<Vec<Inst>> {
    let mut parser = Parser { chars: pattern.chars().collect(), pos: 0 };
    let ast = parser.parse_alt()?;
    if parser.pos != parser.chars.len() {
        return None;
    }
    let mut prog = Vec::new();
    emit(&ast, &mut prog)?;
    prog.push(Inst::Accept);
    Some(prog)
}

fn emit(ast: &Ast, prog: &mut Vec<Inst>) -> Option<()> {
    if prog.len() > 4096 {
        return None;
    }
    match ast {
        Ast::Empty => {}
        Ast::AnchorStart => {
            let next = prog.len() + 1;
            prog.push(Inst::AnchorStart(next));
        }
        Ast::AnchorEnd => {
            let next = prog.len() + 1;
            prog.push(Inst::AnchorEnd(next));
        }
        Ast::Atom(m) => {
            let next = prog.len() + 1;
            prog.push(Inst::Match(m.clone(), next));
        }
        Ast::Seq(items) => {
            for item in items {
                emit(item, prog)?;
            }
        }
        Ast::Alt(branches) => {
            if branches.is_empty() {
                return Some(());
            }
            let mut end_jumps = Vec::new();
            for (i, branch) in branches.iter().enumerate() {
                let last = i + 1 == branches.len();
                if last {
                    emit(branch, prog)?;
                } else {
                    let split_idx = prog.len();
                    prog.push(Inst::Split(split_idx + 1, 0));
                    emit(branch, prog)?;
                    let jmp_idx = prog.len();
                    prog.push(Inst::Jump(0));
                    end_jumps.push(jmp_idx);
                    let next_branch = prog.len();
                    if let Inst::Split(_, alt) = &mut prog[split_idx] {
                        *alt = next_branch;
                    }
                }
            }
            let end = prog.len();
            for idx in end_jumps {
                if let Inst::Jump(target) = &mut prog[idx] {
                    *target = end;
                }
            }
        }
        Ast::Repeat { node, min, max } => {
            for _ in 0..*min {
                emit(node, prog)?;
            }
            match max {
                None => {
                    let loop_start = prog.len();
                    prog.push(Inst::Split(loop_start + 1, 0));
                    emit(node, prog)?;
                    prog.push(Inst::Jump(loop_start));
                    let after = prog.len();
                    if let Inst::Split(_, out) = &mut prog[loop_start] {
                        *out = after;
                    }
                }
                Some(max) => {
                    for _ in *min..*max {
                        let split_idx = prog.len();
                        prog.push(Inst::Split(split_idx + 1, 0));
                        emit(node, prog)?;
                        let after = prog.len();
                        if let Inst::Split(_, out) = &mut prog[split_idx] {
                            *out = after;
                        }
                    }
                }
            }
        }
    }
    Some(())
}

fn add_state(prog: &[Inst], pc: usize, pos: usize, total: usize, out: &mut Vec<usize>, seen: &mut [bool]) {
    if pc >= prog.len() || seen[pc] {
        return;
    }
    seen[pc] = true;
    match prog[pc] {
        Inst::Jump(target) => add_state(prog, target, pos, total, out, seen),
        Inst::Split(a, b) => {
            add_state(prog, a, pos, total, out, seen);
            add_state(prog, b, pos, total, out, seen);
        }
        Inst::AnchorStart(next) => {
            if pos == 0 {
                add_state(prog, next, pos, total, out, seen);
            }
        }
        Inst::AnchorEnd(next) => {
            if pos == total {
                add_state(prog, next, pos, total, out, seen);
            }
        }
        Inst::Match(_, _) | Inst::Accept => out.push(pc),
    }
}

fn run_nfa(prog: &[Inst], text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    let mut current = Vec::new();
    let mut seen = vec![false; prog.len()];
    add_state(prog, 0, 0, total, &mut current, &mut seen);

    for (i, c) in chars.iter().enumerate() {
        let mut next = Vec::new();
        seen.fill(false);
        for &pc in &current {
            if let Inst::Match(ref matcher, target) = prog[pc] {
                if matcher.matches(*c) {
                    add_state(prog, target, i + 1, total, &mut next, &mut seen);
                }
            }
        }
        current = next;
        if current.is_empty() {
            return false;
        }
    }
    current.iter().any(|&pc| matches!(prog[pc], Inst::Accept))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heronite_ext::ExtSnapshot;
    use serde_json::json;

    use super::{eval_when, matches_pattern, on_step};

    #[test]
    fn pattern_matcher_handles_fixture_patterns() {
        assert!(matches_pattern(r"^[^/\\]+$", "{title}"));
        assert!(!matches_pattern(r"^[^/\\]+$", "bad/path"));
        assert!(!matches_pattern(r"^[^/\\]+$", r"bad\path"));
        assert!(matches_pattern("^[A-F0-9]{32}$", "0123456789ABCDEF0123456789ABCDEF"));
        assert!(!matches_pattern("^[A-F0-9]{32}$", "short"));
        assert!(!matches_pattern("^[A-F0-9]{32}$", "0123456789abcdef0123456789abcdef"));
        assert!(matches_pattern(r"^\d{1,3}\.\d{1,3}$", "12.345"));
        assert!(matches_pattern("^(foo|bar)+$", "foobarfoo"));
        assert!(!matches_pattern("^(foo|bar)+$", "baz"));
    }

    #[test]
    fn numbers_must_sit_on_the_step() {
        assert!(on_step(10.0, 0.0, 5.0));
        assert!(!on_step(12.0, 0.0, 5.0));
        assert!(on_step(2.5, 1.0, 0.5));
        assert!(on_step(0.3, 0.0, 0.1), "0.1 steps survive floating point");
        assert!(on_step(-4.0, -10.0, 2.0));
        assert!(!on_step(7.0, 2.0, 2.0));
    }

    #[test]
    fn when_expr_evaluates_settings_and_ext_data() {
        let mut vals = BTreeMap::new();
        vals.insert("mode".into(), json!("auto"));
        vals.insert("enabled".into(), json!(true));
        let mut snap = ExtSnapshot::default();
        snap.global.insert("demo.signed_in".into(), json!(false));

        assert!(eval_when("!ext.demo.signed_in", "demo", &vals, &snap));
        assert!(eval_when("setting.mode == 'auto' && setting.enabled", "demo", &vals, &snap));
        assert!(!eval_when("setting.mode == 'manual' || !setting.enabled", "demo", &vals, &snap));
    }
}
