//! Settings Schema v2: the options an extension declares in its manifest,
//! drawn by the host (Desktop and Console) without running any of its
//! script. The host always draws the chrome around them (name, version,
//! the Permissions and Activity tabs); the author only fills the
//! Settings tab.
//!
//! Two ways to write them:
//!
//! ```toml
//! [[settings]]                 # fields only
//! key = "openMetadata"
//! type = "switch"
//! label = "Open the editor after importing"
//! default = true
//! ```
//!
//! ```toml
//! [[settings.pages]]           # with pages and sections
//! id = "general"
//! label = "General"
//! [[settings.sections]]
//! id = "account"
//! page = "general"
//! label = "Account"
//! [[settings.fields]]
//! key = "signIn"
//! section = "account"
//! type = "button"
//! action = "signIn"
//! ```
//!
//! Every key is checked and unknown ones are refused; a key that does not
//! belong to the field's type (`options` on a `text`) too.

use heronite_package::net::HostRule;
use serde::Deserialize;

use crate::manifest::{
    err, expression, handler_name, icon, line, local_id, opt_line, shown, unique, FileAccess, FileGrantTarget, Permissions, PickKind,
};
use crate::ExtError;

/// Fields at the top level.
pub const MAX_FIELDS: usize = 64;
pub const MAX_PAGES: usize = 8;
pub const MAX_SECTIONS: usize = 32;
/// The most records a `list` may hold.
pub const MAX_LIST_ITEMS: u32 = 64;
/// Fields of a list's records, columns of a table.
pub const MAX_SUBFIELDS: usize = 16;
pub const MAX_OPTIONS: usize = 100;
/// The longest a text value may be when the field does not say.
pub const MAX_TEXT: u32 = 4096;

/// A sub-tab of the Settings tab (LB/RB on the console).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPage {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
}

/// A group of fields on a page.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsSection {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub help: Option<String>,
}

/// One choice of a `select` or `multiselect`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What is stored.
    pub value: String,
    /// What is shown (the value when none).
    pub label: Option<String>,
}

/// Where a `select`'s choices or a `table`'s rows come from: ids the host
/// keeps (never their translated names), or the records of a `list`
/// setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionsSource {
    Statuses,
    Categories,
    Platforms,
    Stores,
    SmartGroups,
    /// `setting:<key>`: the records of that `list`.
    Setting(String),
}

impl OptionsSource {
    fn parse(at: &str, text: &str) -> Result<Self, ExtError> {
        Ok(match text.trim() {
            "heronite:statuses" => Self::Statuses,
            "heronite:categories" => Self::Categories,
            "heronite:platforms" => Self::Platforms,
            "heronite:stores" => Self::Stores,
            "heronite:smart_groups" => Self::SmartGroups,
            t => match t.strip_prefix("setting:") {
                Some(key) if valid_key(key) => Self::Setting(key.to_owned()),
                _ => {
                    return Err(err(format!(
                        "{at}: \"{}\" is not heronite:statuses, categories, platforms, stores, smart_groups or setting:<key>",
                        shown(t)
                    )))
                }
            },
        })
    }
}

/// How a button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ButtonVariant {
    #[default]
    Default,
    Primary,
    Danger,
}

/// `validate = { ... }`: checked by the host before a value is saved.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Validation {
    pub required: bool,
    pub min_len: Option<u32>,
    pub max_len: Option<u32>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// A regular expression the whole value must match (its syntax is
    /// checked here; the host matches it with `regex`, linear time).
    pub pattern: Option<String>,
    /// The folder or file must exist.
    pub must_exist: bool,
    /// The extensions a file may have (`zip`, lowercase, no dot).
    pub ext: Vec<String>,
}

/// What a field is, with what only that type has.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    Text,
    /// Kept only in the system's keyring, never in a file, a log or a view.
    Secret,
    Number {
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
    },
    Switch,
    Select {
        options: Vec<Choice>,
        options_from: Option<OptionsSource>,
    },
    Multiselect {
        options: Vec<Choice>,
        options_from: Option<OptionsSource>,
    },
    /// An address on this computer or the local network the user types
    /// (`[permissions.network] local`).
    LocalOrigin,
    /// A public address the user types; with `grants_host` its host may be
    /// reached once the user confirms it.
    Url {
        grants_host: bool,
    },
    /// Picking one grants a handle of `pick` (a `[permissions.files] pick`
    /// id) with `access`.
    Folder {
        pick: String,
        access: FileAccess,
        /// Its `default`: a folder every system has, offered to the user
        /// in one click beside the picker (never granted unasked).
        suggested: Option<WellKnownFolder>,
    },
    File {
        pick: String,
        access: FileAccess,
        filters: Vec<String>,
    },
    /// Records of `item` fields (no list in a list).
    List {
        min: u32,
        max: u32,
        item: Vec<SettingField>,
    },
    /// One row per id of `rows_from`, a value per `column`.
    Table {
        rows_from: OptionsSource,
        column: Vec<SettingField>,
    },
    /// Runs the extension's `action` with a user-gesture token.
    Button {
        action: String,
        variant: ButtonVariant,
        /// Asked by the host before the action runs.
        confirm: Option<String>,
    },
    /// A banner of `bind` (`data:<key>`, a `{ tone, text }` the extension
    /// publishes).
    Status {
        bind: String,
    },
    Info,
    Link {
        url: String,
    },
    /// A HUI surface of the extension, embedded.
    View {
        surface: String,
    },
}

/// A folder of the user's that a `folder` setting may suggest
/// (`default = "downloads"`). Only these names are accepted, never a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WellKnownFolder {
    Downloads,
    Documents,
    Desktop,
    Pictures,
    Home,
}

impl WellKnownFolder {
    pub const ALL: [Self; 5] = [Self::Downloads, Self::Documents, Self::Desktop, Self::Pictures, Self::Home];

    /// The name a manifest writes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Downloads => "downloads",
            Self::Documents => "documents",
            Self::Desktop => "desktop",
            Self::Pictures => "pictures",
            Self::Home => "home",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    /// Where it is on this system, when it has one (reads the platform's
    /// user folders: not for a render path).
    pub fn resolve(self) -> Option<std::path::PathBuf> {
        let dir = match self {
            Self::Downloads => dirs::download_dir(),
            Self::Documents => dirs::document_dir(),
            Self::Desktop => dirs::desktop_dir(),
            Self::Pictures => dirs::picture_dir(),
            Self::Home => dirs::home_dir(),
        }?;
        dir.is_dir().then_some(dir)
    }
}

impl FieldKind {
    /// The `type` as written.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Secret => "secret",
            Self::Number { .. } => "number",
            Self::Switch => "switch",
            Self::Select { .. } => "select",
            Self::Multiselect { .. } => "multiselect",
            Self::LocalOrigin => "local-origin",
            Self::Url { .. } => "url",
            Self::Folder { .. } => "folder",
            Self::File { .. } => "file",
            Self::List { .. } => "list",
            Self::Table { .. } => "table",
            Self::Button { .. } => "button",
            Self::Status { .. } => "status",
            Self::Info => "info",
            Self::Link { .. } => "link",
            Self::View { .. } => "view",
        }
    }

    /// Whether it holds a value the user sets (and that is saved).
    pub fn has_value(&self) -> bool {
        !matches!(self, Self::Button { .. } | Self::Status { .. } | Self::Info | Self::Link { .. } | Self::View { .. })
    }
}

/// One field of the schema.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingField {
    pub key: String,
    pub label: Option<String>,
    pub help: Option<String>,
    pub placeholder: Option<String>,
    pub page: Option<String>,
    pub section: Option<String>,
    /// `WhenExpr` over `setting.<key>` and `ext.<id>.*`.
    pub visible: Option<String>,
    pub enabled: Option<String>,
    pub default: Option<serde_json::Value>,
    pub validate: Validation,
    pub kind: FieldKind,
}

/// The settings of a manifest.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsSchema {
    pub pages: Vec<SettingsPage>,
    pub sections: Vec<SettingsSection>,
    pub fields: Vec<SettingField>,
}

impl SettingsSchema {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// The top-level field `key`.
    pub fn field(&self, key: &str) -> Option<&SettingField> {
        self.fields.iter().find(|f| f.key == key)
    }

    /// Every field, those of lists and tables after their parent.
    pub fn all_fields(&self) -> impl Iterator<Item = &SettingField> {
        self.fields.iter().flat_map(|f| {
            let nested: &[SettingField] = match &f.kind {
                FieldKind::List { item, .. } => item,
                FieldKind::Table { column, .. } => column,
                _ => &[],
            };
            std::iter::once(f).chain(nested.iter())
        })
    }

    /// The keys of `secret` fields (kept in the keyring under
    /// `heronite-ext:<id>:<key>`).
    pub fn secret_keys(&self) -> Vec<&str> {
        self.fields.iter().filter(|f| f.kind == FieldKind::Secret).map(|f| f.key.as_str()).collect()
    }

    /// The page a field is drawn on: its own, its section's, or the first.
    pub fn page_of<'a>(&'a self, field: &'a SettingField) -> Option<&'a str> {
        field
            .page
            .as_deref()
            .or_else(|| field.section.as_ref().and_then(|s| self.sections.iter().find(|x| &x.id == s)).and_then(|s| s.page.as_deref()))
            .or_else(|| self.pages.first().map(|p| p.id.as_str()))
    }
}

/// What the schema is checked against.
pub(crate) struct Context<'a> {
    pub permissions: &'a Permissions,
    pub homepage: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawChoice {
    Plain(String),
    Labeled { value: String, label: String },
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawValidation {
    #[serde(default)]
    required: bool,
    #[serde(default, alias = "minLen")]
    min_len: Option<u32>,
    #[serde(default, alias = "maxLen")]
    max_len: Option<u32>,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default, alias = "mustExist")]
    must_exist: bool,
    #[serde(default)]
    ext: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawField {
    key: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    help: Option<String>,
    #[serde(default)]
    placeholder: Option<String>,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    section: Option<String>,
    #[serde(default)]
    visible: Option<String>,
    #[serde(default)]
    enabled: Option<String>,
    #[serde(default)]
    default: Option<toml::Value>,
    #[serde(default)]
    validate: Option<RawValidation>,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    step: Option<f64>,
    #[serde(default)]
    options: Option<Vec<RawChoice>>,
    #[serde(default, alias = "optionsFrom")]
    options_from: Option<String>,
    #[serde(default, alias = "grantsHost")]
    grants_host: Option<bool>,
    #[serde(default)]
    access: Option<FileAccess>,
    #[serde(default)]
    pick: Option<String>,
    #[serde(default)]
    filters: Option<Vec<String>>,
    #[serde(default)]
    item: Option<Vec<RawField>>,
    #[serde(default, alias = "rowsFrom")]
    rows_from: Option<String>,
    #[serde(default)]
    column: Option<Vec<RawField>>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    variant: Option<ButtonVariant>,
    #[serde(default)]
    confirm: Option<String>,
    #[serde(default)]
    bind: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    surface: Option<String>,
}

impl RawField {
    /// The type-specific keys it has.
    fn present(&self) -> Vec<&'static str> {
        [
            ("placeholder", self.placeholder.is_some()),
            ("default", self.default.is_some()),
            ("min", self.min.is_some()),
            ("max", self.max.is_some()),
            ("step", self.step.is_some()),
            ("options", self.options.is_some()),
            ("options_from", self.options_from.is_some()),
            ("grants_host", self.grants_host.is_some()),
            ("access", self.access.is_some()),
            ("pick", self.pick.is_some()),
            ("filters", self.filters.is_some()),
            ("item", self.item.is_some()),
            ("rows_from", self.rows_from.is_some()),
            ("column", self.column.is_some()),
            ("action", self.action.is_some()),
            ("variant", self.variant.is_some()),
            ("confirm", self.confirm.is_some()),
            ("bind", self.bind.is_some()),
            ("url", self.url.is_some()),
            ("surface", self.surface.is_some()),
        ]
        .into_iter()
        .filter_map(|(k, on)| on.then_some(k))
        .collect()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSchema {
    #[serde(default)]
    pages: Vec<SettingsPage>,
    #[serde(default)]
    sections: Vec<SettingsSection>,
    #[serde(default)]
    fields: Vec<RawField>,
}

/// Where a field sits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place<'a> {
    Top,
    /// A record's field of the list with this key.
    ListItem(&'a str),
    TableColumn,
}

/// A field key: a letter, then letters, digits and `_`, at most 64 bytes.
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn to_json(at: &str, value: &toml::Value) -> Result<serde_json::Value, ExtError> {
    serde_json::to_value(value).map_err(|e| err(format!("{at}.default: {e}")))
}

/// Reads `settings` (an array of fields, or a table of pages, sections
/// and fields).
pub(crate) fn parse(value: toml::Value, cx: &Context<'_>) -> Result<SettingsSchema, ExtError> {
    let raw = match value {
        toml::Value::Array(items) => {
            for item in &items {
                if let Some(t) = item.as_table() {
                    if t.contains_key("pages") || t.contains_key("sections") {
                        return Err(err(
                            "settings: with pages or sections, write [[settings.pages]], [[settings.sections]] and [[settings.fields]] \
                             (not [[settings]])",
                        ));
                    }
                }
            }
            let fields: Vec<RawField> = toml::Value::Array(items).try_into().map_err(|e: toml::de::Error| err(format!("settings: {e}")))?;
            RawSchema { pages: Vec::new(), sections: Vec::new(), fields }
        }
        table @ toml::Value::Table(_) => table.try_into().map_err(|e: toml::de::Error| err(format!("settings: {e}")))?,
        _ => return Err(err("settings must be [[settings]] fields or a [settings] table")),
    };
    if raw.pages.len() > MAX_PAGES {
        return Err(err(format!("settings.pages lists more than {MAX_PAGES} pages")));
    }
    if raw.sections.len() > MAX_SECTIONS {
        return Err(err(format!("settings.sections lists more than {MAX_SECTIONS} sections")));
    }
    if raw.fields.len() > MAX_FIELDS {
        return Err(err(format!("settings lists more than {MAX_FIELDS} fields")));
    }
    let mut pages = Vec::new();
    for p in raw.pages {
        let id = local_id("settings.pages.id", p.id.trim())?;
        pages.push(SettingsPage {
            label: line(&format!("settings.pages.{id}.label"), &p.label, 40)?,
            icon: icon(&format!("settings.pages.{id}.icon"), p.icon.as_deref())?,
            id,
        });
    }
    unique("settings.pages", pages.iter().map(|p| p.id.as_str()))?;
    let page_exists = |at: &str, page: &Option<String>| -> Result<(), ExtError> {
        match page {
            Some(p) if !pages.iter().any(|x| &x.id == p) => Err(err(format!("{at}: page \"{}\" is not in settings.pages", shown(p)))),
            _ => Ok(()),
        }
    };
    let mut sections = Vec::new();
    for s in raw.sections {
        let id = local_id("settings.sections.id", s.id.trim())?;
        let at = format!("settings.sections.{id}");
        page_exists(&at, &s.page)?;
        sections.push(SettingsSection {
            label: line(&format!("{at}.label"), &s.label, 60)?,
            help: opt_line(&format!("{at}.help"), s.help.as_deref(), 300)?,
            page: s.page,
            id,
        });
    }
    unique("settings.sections", sections.iter().map(|s| s.id.as_str()))?;

    let mut fields = Vec::new();
    for raw_field in raw.fields {
        let f = field(raw_field, Place::Top, cx)?;
        let at = format!("setting {}", f.key);
        page_exists(&at, &f.page)?;
        if let Some(section) = &f.section {
            let Some(s) = sections.iter().find(|s| &s.id == section) else {
                return Err(err(format!("{at}: section \"{}\" is not in settings.sections", shown(section))));
            };
            if let (Some(fp), Some(sp)) = (&f.page, &s.page) {
                if fp != sp {
                    return Err(err(format!("{at}: page \"{fp}\" is not the page of its section ({sp})")));
                }
            }
        }
        fields.push(f);
    }
    unique("settings", fields.iter().map(|f| f.key.as_str()))?;
    // `setting:<key>` names a list of this schema.
    for f in &fields {
        let sources: Vec<&OptionsSource> = match &f.kind {
            FieldKind::Select { options_from: Some(s), .. } | FieldKind::Multiselect { options_from: Some(s), .. } => vec![s],
            FieldKind::Table { rows_from, column } => std::iter::once(rows_from)
                .chain(column.iter().filter_map(|c| match &c.kind {
                    FieldKind::Select { options_from: Some(s), .. } | FieldKind::Multiselect { options_from: Some(s), .. } => Some(s),
                    _ => None,
                }))
                .collect(),
            FieldKind::List { item, .. } => item
                .iter()
                .filter_map(|c| match &c.kind {
                    FieldKind::Select { options_from: Some(s), .. } | FieldKind::Multiselect { options_from: Some(s), .. } => Some(s),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        for s in sources {
            if let OptionsSource::Setting(key) = s {
                let ok = key != &f.key && fields.iter().any(|g| &g.key == key && matches!(g.kind, FieldKind::List { .. }));
                if !ok {
                    return Err(err(format!("setting {}: setting:{key} names no other list setting", f.key)));
                }
            }
        }
    }
    Ok(SettingsSchema { pages, sections, fields })
}

/// The type-specific keys each type may have.
fn allowed(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "text" => &["placeholder", "default"],
        "secret" => &["placeholder"],
        "number" => &["placeholder", "default", "min", "max", "step"],
        "switch" => &["default"],
        "select" | "multiselect" => &["default", "options", "options_from"],
        "local-origin" => &["placeholder"],
        "url" => &["placeholder", "default", "grants_host"],
        "folder" => &["access", "pick", "default"],
        "file" => &["access", "pick", "filters"],
        "list" => &["min", "max", "item"],
        "table" => &["rows_from", "column"],
        "button" => &["action", "variant", "confirm"],
        "status" => &["bind"],
        "info" => &[],
        "link" => &["url"],
        "view" => &["surface"],
        _ => return None,
    })
}

fn choices(at: &str, raw: Option<Vec<RawChoice>>) -> Result<Vec<Choice>, ExtError> {
    let raw = raw.unwrap_or_default();
    if raw.len() > MAX_OPTIONS {
        return Err(err(format!("{at}.options lists more than {MAX_OPTIONS} choices")));
    }
    let mut out = Vec::new();
    for c in raw {
        let (value, label) = match c {
            RawChoice::Plain(v) => (v, None),
            RawChoice::Labeled { value, label } => (value, Some(label)),
        };
        out.push(Choice {
            value: line(&format!("{at}.options"), &value, 64)?,
            label: opt_line(&format!("{at}.options.label"), label.as_deref(), 60)?,
        });
    }
    unique(&format!("{at}.options"), out.iter().map(|c| c.value.as_str()))?;
    Ok(out)
}

fn validation(at: &str, kind: &str, raw: Option<RawValidation>) -> Result<Validation, ExtError> {
    let Some(raw) = raw else { return Ok(Validation::default()) };
    let texty = matches!(kind, "text" | "secret" | "url" | "local-origin");
    let not_for = |key: &str| err(format!("{at}: validate.{key} does not apply to a {kind} field"));
    if (raw.min_len.is_some() || raw.max_len.is_some() || raw.pattern.is_some()) && !texty {
        return Err(not_for(if raw.pattern.is_some() { "pattern" } else { "min_len/max_len" }));
    }
    if (raw.min.is_some() || raw.max.is_some()) && kind != "number" {
        return Err(not_for("min/max"));
    }
    if raw.must_exist && !matches!(kind, "folder" | "file") {
        return Err(not_for("must_exist"));
    }
    if !raw.ext.is_empty() && kind != "file" {
        return Err(not_for("ext"));
    }
    if raw.required && matches!(kind, "button" | "status" | "info" | "link" | "view") {
        return Err(not_for("required"));
    }
    if let (Some(a), Some(b)) = (raw.min_len, raw.max_len) {
        if a > b {
            return Err(err(format!("{at}: validate.min_len is more than max_len")));
        }
    }
    if raw.max_len.is_some_and(|m| m == 0 || m > MAX_TEXT) {
        return Err(err(format!("{at}: validate.max_len must be 1 to {MAX_TEXT}")));
    }
    if let (Some(a), Some(b)) = (raw.min, raw.max) {
        if !(a.is_finite() && b.is_finite()) || a > b {
            return Err(err(format!("{at}: validate.min must be a number no more than max")));
        }
    }
    let pattern = match raw.pattern {
        Some(p) => Some(check_pattern(at, &p)?),
        None => None,
    };
    let mut ext = Vec::new();
    for e in raw.ext {
        let e = e.trim().trim_start_matches('.').to_ascii_lowercase();
        if e.is_empty() || e.len() > 16 || !e.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(err(format!("{at}: validate.ext \"{}\" is not an extension such as zip", shown(&e))));
        }
        ext.push(e);
    }
    Ok(Validation {
        required: raw.required,
        min_len: raw.min_len,
        max_len: raw.max_len,
        min: raw.min,
        max: raw.max,
        pattern,
        must_exist: raw.must_exist,
        ext,
    })
}

/// A `pattern`: at most 200 characters, its syntax read by `regex-syntax`
/// (no look-around or back-references, which the host's `regex` does not
/// have), nested at most 16 deep.
pub fn check_pattern(at: &str, pattern: &str) -> Result<String, ExtError> {
    if pattern.is_empty() || pattern.chars().count() > 200 {
        return Err(err(format!("{at}: validate.pattern must be 1 to 200 characters")));
    }
    let mut parser = regex_syntax::ParserBuilder::new().nest_limit(16).build();
    parser.parse(pattern).map_err(|e| err(format!("{at}: validate.pattern is not a regular expression: {}", shown(&e.to_string()))))?;
    Ok(pattern.to_owned())
}

/// Whether `default` fits a field of `kind`.
fn check_default(at: &str, kind: &FieldKind, value: &serde_json::Value, validate: &Validation) -> Result<(), ExtError> {
    use serde_json::Value as J;
    let bad = || err(format!("{at}: default does not fit a {} field", kind.name()));
    let in_options = |v: &str, options: &[Choice], from: &Option<OptionsSource>| from.is_some() || options.iter().any(|c| c.value == v);
    match (kind, value) {
        (FieldKind::Text | FieldKind::Url { .. }, J::String(s)) => {
            if s.chars().count() > validate.max_len.unwrap_or(MAX_TEXT) as usize {
                return Err(bad());
            }
        }
        (FieldKind::Switch, J::Bool(_)) => {}
        (FieldKind::Number { min, max, .. }, J::Number(n)) => {
            let n = n.as_f64().ok_or_else(bad)?;
            let lo = min.or(validate.min);
            let hi = max.or(validate.max);
            if lo.is_some_and(|l| n < l) || hi.is_some_and(|h| n > h) {
                return Err(err(format!("{at}: default is outside min and max")));
            }
        }
        (FieldKind::Select { options, options_from }, J::String(s)) => {
            if !in_options(s, options, options_from) {
                return Err(err(format!("{at}: default \"{}\" is not one of the options", shown(s))));
            }
        }
        (FieldKind::Multiselect { options, options_from }, J::Array(items)) => {
            for item in items {
                let s = item.as_str().ok_or_else(bad)?;
                if !in_options(s, options, options_from) {
                    return Err(err(format!("{at}: default \"{}\" is not one of the options", shown(s))));
                }
            }
        }
        _ => return Err(bad()),
    }
    Ok(())
}

/// The most bytes a setting's value may be as JSON.
pub const MAX_VALUE_BYTES: usize = 256 * 1024;
/// The most rows a `table` setting may hold.
pub const MAX_TABLE_ROWS: usize = 1000;

/// Whether `value` is one the user may save in `field`: its type, bounds,
/// length, pattern, options (when they are static), the size of a list and the
/// shape of its records or of a table. `null` is always fine (it clears the
/// value). The host checks this before anything is stored, whatever drew
/// the control.
pub fn check_value(field: &SettingField, value: &serde_json::Value) -> Result<(), ExtError> {
    if value.is_null() {
        return Ok(());
    }
    let size = serde_json::to_vec(value).map_or(usize::MAX, |b| b.len());
    if size > MAX_VALUE_BYTES {
        return Err(bad_value(field, format!("is larger than {MAX_VALUE_BYTES} bytes")));
    }
    check_typed(field, value, 0)
}

fn bad_value(field: &SettingField, why: impl std::fmt::Display) -> ExtError {
    ExtError::Permission(format!("setting \"{}\" {why}", shown(&field.key)))
}

fn check_typed(field: &SettingField, value: &serde_json::Value, depth: usize) -> Result<(), ExtError> {
    use serde_json::Value as J;
    let v = &field.validate;
    let text = |value: &J| -> Result<(), ExtError> {
        let J::String(s) = value else { return Err(bad_value(field, format!("must be text (a {} field)", field.kind.name()))) };
        let len = s.chars().count();
        if v.required && s.trim().is_empty() {
            return Err(bad_value(field, "is required"));
        }
        if len > v.max_len.unwrap_or(MAX_TEXT) as usize {
            return Err(bad_value(field, format!("is longer than {} characters", v.max_len.unwrap_or(MAX_TEXT))));
        }
        if v.min_len.is_some_and(|m| (len as u32) < m) && !(s.is_empty() && !v.required) {
            return Err(bad_value(field, format!("is shorter than {} characters", v.min_len.unwrap_or(0))));
        }
        if let Some(pattern) = &v.pattern {
            if !s.is_empty() || v.required {
                let re =
                    regex::Regex::new(&format!("^(?:{pattern})$")).map_err(|_| bad_value(field, "has a pattern that cannot be used"))?;
                if !re.is_match(s) {
                    return Err(bad_value(field, "does not match the pattern it must follow"));
                }
            }
        }
        Ok(())
    };
    let in_options = |s: &str, options: &[Choice], from: &Option<OptionsSource>| from.is_some() || options.iter().any(|c| c.value == s);
    match (&field.kind, value) {
        (FieldKind::Text | FieldKind::Secret, _) => text(value),
        (FieldKind::Url { .. }, J::String(s)) => {
            text(value)?;
            if !s.is_empty()
                && (s.len() > 2048
                    || !url::Url::parse(s.trim()).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some()))
            {
                return Err(bad_value(field, "must be an http or https address"));
            }
            Ok(())
        }
        (FieldKind::LocalOrigin, J::String(s)) => {
            text(value)?;
            if !s.is_empty() && crate::permissions::origin_of(s).is_err() {
                return Err(bad_value(field, "must be an http or https address"));
            }
            Ok(())
        }
        (FieldKind::Folder { .. } | FieldKind::File { .. }, J::String(s)) => {
            if s.len() > 4096 {
                return Err(bad_value(field, "is too long"));
            }
            Ok(())
        }
        (FieldKind::Switch, J::Bool(_)) => Ok(()),
        (FieldKind::Number { min, max, .. }, J::Number(n)) => {
            let n = n.as_f64().filter(|n| n.is_finite()).ok_or_else(|| bad_value(field, "must be a finite number"))?;
            if min.or(v.min).is_some_and(|l| n < l) || max.or(v.max).is_some_and(|h| n > h) {
                return Err(bad_value(field, format!("is outside {} to {}", fmt_bound(min.or(v.min)), fmt_bound(max.or(v.max)))));
            }
            Ok(())
        }
        (FieldKind::Select { options, options_from }, J::String(s)) => {
            if in_options(s, options, options_from) {
                Ok(())
            } else {
                Err(bad_value(field, format!("\"{}\" is not one of its options", shown(s))))
            }
        }
        (FieldKind::Multiselect { options, options_from }, J::Array(items)) => {
            if items.len() > MAX_OPTIONS.max(MAX_LIST_ITEMS as usize) {
                return Err(bad_value(field, "has too many choices"));
            }
            let mut seen = std::collections::HashSet::new();
            for item in items {
                let s = item.as_str().ok_or_else(|| bad_value(field, "must be a list of texts"))?;
                if !in_options(s, options, options_from) {
                    return Err(bad_value(field, format!("\"{}\" is not one of its options", shown(s))));
                }
                if !seen.insert(s) {
                    return Err(bad_value(field, format!("lists \"{}\" twice", shown(s))));
                }
            }
            if v.required && items.is_empty() {
                return Err(bad_value(field, "is required"));
            }
            Ok(())
        }
        (FieldKind::List { min, max, item }, J::Array(records)) => {
            if depth > 0 {
                return Err(bad_value(field, "cannot hold a list in a list"));
            }
            if records.len() > *max as usize || records.len() < *min as usize {
                return Err(bad_value(field, format!("needs {min} to {max} records, it has {}", records.len())));
            }
            for (i, record) in records.iter().enumerate() {
                check_record(field, item, record, &format!("record {}", i + 1))?;
            }
            Ok(())
        }
        (FieldKind::Table { column, .. }, J::Object(rows)) => {
            if rows.len() > MAX_TABLE_ROWS {
                return Err(bad_value(field, format!("has more than {MAX_TABLE_ROWS} rows")));
            }
            for (row, record) in rows {
                check_record(field, column, record, &format!("row \"{}\"", shown(row)))?;
            }
            Ok(())
        }
        (kind, other) => Err(bad_value(field, format!("does not fit a {} field (got {})", kind.name(), json_kind(other)))),
    }
}

/// One record of a list or row of a table: an object of `fields` (no other
/// key), each value fitting its field, the required ones present.
fn check_record(parent: &SettingField, fields: &[SettingField], record: &serde_json::Value, at: &str) -> Result<(), ExtError> {
    let Some(map) = record.as_object() else { return Err(bad_value(parent, format!("{at} must be an object"))) };
    if let Some(extra) = map.keys().find(|k| !fields.iter().any(|f| &f.key == *k)) {
        return Err(bad_value(parent, format!("{at} has no field \"{}\"", shown(extra))));
    }
    for f in fields {
        match map.get(&f.key) {
            None | Some(serde_json::Value::Null) if f.validate.required && f.default.is_none() => {
                return Err(bad_value(parent, format!("{at}: \"{}\" is required", shown(&f.key))));
            }
            None | Some(serde_json::Value::Null) => {}
            Some(value) => check_typed(f, value, 1).map_err(|e| match e {
                ExtError::Permission(m) => ExtError::Permission(format!("{} ({at})", m.replacen("setting", "field", 1))),
                other => other,
            })?,
        }
    }
    Ok(())
}

fn fmt_bound(b: Option<f64>) -> String {
    b.map_or_else(|| "any".to_owned(), |b| b.to_string())
}

fn json_kind(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a switch",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "text",
        serde_json::Value::Array(_) => "a list",
        serde_json::Value::Object(_) => "an object",
    }
}

fn field(mut raw: RawField, place: Place<'_>, cx: &Context<'_>) -> Result<SettingField, ExtError> {
    let key = raw.key.trim().to_owned();
    if !valid_key(&key) {
        return Err(err(format!("settings: key \"{}\" must be a letter then letters, digits or _ (64 at most)", shown(&key))));
    }
    let at = match place {
        Place::Top => format!("setting {key}"),
        Place::ListItem(list) => format!("setting {list}.item.{key}"),
        Place::TableColumn => format!("setting column {key}"),
    };
    let kind_name = raw.kind.trim().to_owned();
    let Some(allowed) = allowed(&kind_name) else {
        return Err(err(format!(
            "{at}: type \"{}\" is not text, secret, number, switch, select, multiselect, local-origin, url, folder, file, list, table, \
             button, status, info, link or view",
            shown(&kind_name)
        )));
    };
    match place {
        Place::Top => {}
        Place::ListItem(_) => {
            if !matches!(kind_name.as_str(), "text" | "number" | "switch" | "select" | "multiselect" | "folder" | "file" | "url") {
                return Err(err(format!("{at}: a list's record cannot hold a {kind_name} field (no lists in lists)")));
            }
        }
        Place::TableColumn => {
            if !matches!(kind_name.as_str(), "text" | "number" | "switch" | "select") {
                return Err(err(format!("{at}: a table's column is text, number, switch or select, not {kind_name}")));
            }
        }
    }
    if place != Place::Top && (raw.page.is_some() || raw.section.is_some()) {
        return Err(err(format!("{at}: only top-level fields have a page or a section")));
    }
    if let Some(extra) = raw.present().into_iter().find(|k| !allowed.contains(k)) {
        return Err(err(format!("{at}: {extra} does not apply to a {kind_name} field")));
    }
    let label = opt_line(&format!("{at}.label"), raw.label.as_deref(), 80)?;
    if label.is_none() && !matches!(kind_name.as_str(), "status" | "view" | "info") {
        return Err(err(format!("{at}: label is missing")));
    }
    let help = opt_line(&format!("{at}.help"), raw.help.as_deref(), 300)?;
    if kind_name == "info" && label.is_none() && help.is_none() {
        return Err(err(format!("{at}: an info field needs a label or help")));
    }
    let validate = validation(&at, &kind_name, raw.validate)?;
    let page = raw.page.map(|p| p.trim().to_owned());
    let section = raw.section.map(|s| s.trim().to_owned());

    let kind = match kind_name.as_str() {
        "text" => FieldKind::Text,
        "secret" => FieldKind::Secret,
        "number" => {
            for (k, v) in [("min", raw.min), ("max", raw.max), ("step", raw.step)] {
                if v.is_some_and(|v| !v.is_finite()) {
                    return Err(err(format!("{at}: {k} is not a number")));
                }
            }
            if let (Some(a), Some(b)) = (raw.min, raw.max) {
                if a > b {
                    return Err(err(format!("{at}: min is more than max")));
                }
            }
            if raw.step.is_some_and(|s| s <= 0.0) {
                return Err(err(format!("{at}: step must be more than 0")));
            }
            FieldKind::Number { min: raw.min, max: raw.max, step: raw.step }
        }
        "switch" => FieldKind::Switch,
        "select" | "multiselect" => {
            let options = choices(&at, raw.options)?;
            let options_from = raw.options_from.as_deref().map(|s| OptionsSource::parse(&format!("{at}.options_from"), s)).transpose()?;
            match (options.is_empty(), &options_from) {
                (true, None) => return Err(err(format!("{at}: options or options_from is missing"))),
                (false, Some(_)) => return Err(err(format!("{at}: options and options_from: give one of them"))),
                _ => {}
            }
            if kind_name == "select" {
                FieldKind::Select { options, options_from }
            } else {
                FieldKind::Multiselect { options, options_from }
            }
        }
        "local-origin" => {
            if place != Place::Top {
                return Err(err(format!("{at}: a local-origin field is a top-level field")));
            }
            FieldKind::LocalOrigin
        }
        "url" => FieldKind::Url { grants_host: raw.grants_host.unwrap_or(false) },
        "folder" | "file" => {
            let pick_kind = if kind_name == "folder" { PickKind::Folder } else { PickKind::File };
            let pick_id = match (&raw.pick, place) {
                (Some(p), _) => p.trim().to_owned(),
                (None, Place::ListItem(list)) => list.to_owned(),
                (None, _) => key.clone(),
            };
            let Some(pick) = cx.permissions.files.pick(&pick_id) else {
                return Err(err(format!(
                    "{at}: a {kind_name} field grants access to what the user picks; declare it in [permissions.files] pick \
                     (id \"{}\", or say pick = \"<id>\")",
                    shown(&pick_id)
                )));
            };
            if pick.kind != pick_kind {
                return Err(err(format!("{at}: pick \"{pick_id}\" is not a {kind_name}")));
            }
            let access = raw.access.unwrap_or(pick.access);
            if !pick.access.covers(access) {
                return Err(err(format!("{at}: access {} is more than pick \"{pick_id}\" allows ({})", access.text(), pick.access.text())));
            }
            if kind_name == "folder" {
                // Taken here: a suggestion is not a value the script reads.
                let suggested = match raw.default.take() {
                    None => None,
                    Some(_) if place != Place::Top => {
                        return Err(err(format!("{at}: only a top-level folder field may suggest a folder")));
                    }
                    Some(toml::Value::String(name)) => Some(WellKnownFolder::parse(name.trim()).ok_or_else(|| {
                        err(format!("{at}: default \"{}\" is not downloads, documents, desktop, pictures or home", shown(&name)))
                    })?),
                    Some(_) => return Err(err(format!("{at}: default is not downloads, documents, desktop, pictures or home"))),
                };
                FieldKind::Folder { pick: pick_id, access, suggested }
            } else {
                if pick.grant == FileGrantTarget::Parent {
                    return Err(err(format!(
                        "{at}: pick \"{pick_id}\" grants a file's folder (grant = \"parent\"), which a file setting cannot hold"
                    )));
                }
                let mut filters = Vec::new();
                for f in raw.filters.unwrap_or_default() {
                    let f = f.trim().trim_start_matches("*.").trim_start_matches('.').to_ascii_lowercase();
                    if f.is_empty() || f.len() > 16 || !f.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        return Err(err(format!("{at}: filters \"{}\" is not an extension such as zip", shown(&f))));
                    }
                    filters.push(f);
                }
                FieldKind::File { pick: pick_id, access, filters }
            }
        }
        "list" => {
            let min = num_u32(&at, "min", raw.min)?.unwrap_or(0);
            let max = num_u32(&at, "max", raw.max)?.unwrap_or(MAX_LIST_ITEMS);
            if max == 0 || max > MAX_LIST_ITEMS || min > max {
                return Err(err(format!("{at}: a list holds min..=max records, max 1 to {MAX_LIST_ITEMS}")));
            }
            let raw_items = raw.item.unwrap_or_default();
            if raw_items.is_empty() || raw_items.len() > MAX_SUBFIELDS {
                return Err(err(format!("{at}: a list's record has 1 to {MAX_SUBFIELDS} [[settings.item]] fields")));
            }
            let item = raw_items.into_iter().map(|f| field(f, Place::ListItem(&key), cx)).collect::<Result<Vec<_>, _>>()?;
            unique(&format!("{at}.item"), item.iter().map(|f| f.key.as_str()))?;
            FieldKind::List { min, max, item }
        }
        "table" => {
            let rows_from = OptionsSource::parse(
                &format!("{at}.rows_from"),
                raw.rows_from.as_deref().ok_or_else(|| err(format!("{at}: rows_from is missing")))?,
            )?;
            let raw_columns = raw.column.unwrap_or_default();
            if raw_columns.is_empty() || raw_columns.len() > MAX_SUBFIELDS {
                return Err(err(format!("{at}: a table has 1 to {MAX_SUBFIELDS} [[settings.column]] fields")));
            }
            let column = raw_columns.into_iter().map(|f| field(f, Place::TableColumn, cx)).collect::<Result<Vec<_>, _>>()?;
            unique(&format!("{at}.column"), column.iter().map(|f| f.key.as_str()))?;
            FieldKind::Table { rows_from, column }
        }
        "button" => FieldKind::Button {
            action: handler_name(&format!("{at}.action"), raw.action.as_deref().ok_or_else(|| err(format!("{at}: action is missing")))?)?,
            variant: raw.variant.unwrap_or_default(),
            confirm: opt_line(&format!("{at}.confirm"), raw.confirm.as_deref(), 200)?,
        },
        "status" => {
            let bind = raw.bind.ok_or_else(|| err(format!("{at}: bind is missing")))?;
            let ok = bind
                .strip_prefix("data:")
                .is_some_and(|k| !k.is_empty() && k.len() <= 64 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b)));
            if !ok {
                return Err(err(format!("{at}: bind \"{}\" is not data:<key>", shown(&bind))));
            }
            FieldKind::Status { bind }
        }
        "info" => FieldKind::Info,
        "link" => {
            let url = raw.url.ok_or_else(|| err(format!("{at}: url is missing")))?.trim().to_owned();
            if !link_allowed(&url, &cx.permissions.network.hosts, cx.homepage) {
                return Err(err(format!(
                    "{at}: url \"{}\" must be https, on the homepage's host or a [permissions.network] host",
                    shown(&url)
                )));
            }
            FieldKind::Link { url }
        }
        "view" => FieldKind::View {
            surface: handler_name(
                &format!("{at}.surface"),
                raw.surface.as_deref().ok_or_else(|| err(format!("{at}: surface is missing")))?,
            )?,
        },
        _ => unreachable!("checked by allowed()"),
    };
    let default = match &raw.default {
        Some(v) => {
            let v = to_json(&at, v)?;
            check_default(&at, &kind, &v, &validate)?;
            Some(v)
        }
        None => None,
    };
    Ok(SettingField {
        key,
        label,
        help,
        placeholder: opt_line(&format!("{at}.placeholder"), raw.placeholder.as_deref(), 120)?,
        page,
        section,
        visible: expression(&format!("{at}.visible"), raw.visible.as_deref())?,
        enabled: expression(&format!("{at}.enabled"), raw.enabled.as_deref())?,
        default,
        validate,
        kind,
    })
}

fn num_u32(at: &str, key: &str, value: Option<f64>) -> Result<Option<u32>, ExtError> {
    match value {
        None => Ok(None),
        Some(v) if v.is_finite() && v >= 0.0 && v.fract() == 0.0 && v <= f64::from(u32::MAX) => Ok(Some(v as u32)),
        Some(_) => Err(err(format!("{at}: {key} must be a whole number"))),
    }
}

/// Whether a `link` may point at `url`: `https`, on the homepage's host or
/// one of `hosts`.
fn link_allowed(url: &str, hosts: &[HostRule], homepage: Option<&str>) -> bool {
    if !heronite_package::id::https_url(url) {
        return false;
    }
    let host = |u: &str| url::Url::parse(u).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase));
    if homepage.and_then(host).is_some_and(|h| Some(h) == host(url)) {
        return true;
    }
    heronite_package::net::check(url, hosts).is_ok()
}
