//! HUI (Heronite UI) declarative UI AST and strict off-UI-thread validator.

use std::collections::HashSet;

use heronite_package::id::{https_url, is_format_char, one_line};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ExtError;

mod layout;
pub use layout::{BackgroundFit, BackgroundImage, LayoutAlign, LayoutBackground, LayoutDirection, LayoutJustify, LayoutStyle};

/// Vocabulary understood by the document reader, independent of which
/// packages happen to be installed or running.
pub(crate) fn capabilities() -> Value {
    serde_json::json!({
        "surfaces": ["dialog", "wizard", "page", "sheet", "widget", "overlay"],
        "nodes": [
            "layout", "disclosure", "stack", "row", "section", "card", "tabs", "divider", "spacer",
            "text", "rich", "image", "video", "icon", "badge", "kv", "stat", "banner", "empty", "progress",
            "list", "table", "gameGrid", "externalGrid", "chart", "diff",
            "textInput", "search", "number", "switch", "select", "segmented", "checkbox",
            "folderPicker", "filePicker", "button", "link"
        ],
        "effects": [
            "http", "pickFolder", "pickFile", "schedule", "startJob", "toast", "close", "navigate",
            "openMetadataEditor", "openCovers", "openGameSettings", "openSurface", "authWebSignIn", "moveDir"
        ],
        "limits": {
            "depth": MAX_HUI_DEPTH, "nodes": MAX_HUI_NODES, "stateBytes": MAX_HUI_STATE_BYTES,
            "wizardSteps": MAX_WIZARD_STEPS, "widgetActions": MAX_WIDGET_ACTIONS,
            "effects": MAX_EFFECTS, "titleChars": MAX_TITLE_CHARS, "textChars": MAX_TEXT_CHARS,
            "richChars": MAX_RICH_CHARS
        }
    })
}

/// Current HUI schema version.
pub const HUI_VERSION: u32 = 1;
/// Maximum nesting depth of a HUI node tree.
pub const MAX_HUI_DEPTH: usize = 24;
/// Maximum number of nodes across a single HUI surface.
pub const MAX_HUI_NODES: usize = 4_000;
/// Maximum serialized byte size of a HUI surface's `state` payload (256 KiB).
pub const MAX_HUI_STATE_BYTES: usize = 256 * 1024;
/// Maximum characters in titles, labels, and headings.
pub const MAX_TITLE_CHARS: usize = 120;
/// Maximum characters in body text fields.
pub const MAX_TEXT_CHARS: usize = 4_000;
/// Maximum characters in `Rich` markdown blocks.
pub const MAX_RICH_CHARS: usize = 32_768;
/// Maximum wizard steps in a `Wizard` surface.
pub const MAX_WIZARD_STEPS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    Sm,
    #[default]
    Md,
    Lg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gap {
    Tight,
    #[default]
    Normal,
    Loose,
}

impl Gap {
    pub fn pixels(self) -> u16 {
        match self {
            Self::Tight => 6,
            Self::Normal => 12,
            Self::Loose => 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DialogWidth {
    Narrow,
    #[default]
    Normal,
    Wide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ButtonVariant {
    Primary,
    #[default]
    Secondary,
    Danger,
    Ghost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartKind {
    #[default]
    Bar,
    Line,
    Donut,
}

/// Top-level HUI surface rendered by Desktop or Console host views.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HuiSurface {
    Overlay {
        body: Vec<HuiNode>,
        dismissible: bool,
        on_dismiss: Option<String>,
    },
    Dialog {
        title: String,
        width: DialogWidth,
        body: Vec<HuiNode>,
        footer: Vec<HuiNode>,
    },
    Wizard {
        title: String,
        steps: Vec<WizardStep>,
        current_step: usize,
    },
    Page {
        title: String,
        #[serde(default, rename = "maxWidth", skip_serializing_if = "Option::is_none")]
        max_width: Option<u16>,
        body: Vec<HuiNode>,
    },
    Sheet {
        title: String,
        body: Vec<HuiNode>,
    },
    Widget {
        body: Vec<HuiNode>,
        actions: Vec<HuiNode>,
    },
}

/// How a video fills its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoFit {
    #[default]
    Contain,
    Cover,
}

/// Whether `src` is a source a `video` node may name.
pub fn video_src_ok(src: &str) -> bool {
    if let Some(name) = src.strip_prefix("ext-asset:") {
        return heronite_ext_runtime::loader::check_path(name).is_ok()
            && crate::package::AssetKind::of(name) == Some(crate::package::AssetKind::Video);
    }
    if let Some(handle) = src.strip_prefix("handle:") {
        return (1..=128).contains(&handle.len()) && handle.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    }
    false
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WizardStep {
    pub id: String,
    pub title: String,
    pub body: Vec<HuiNode>,
    pub footer: Vec<HuiNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabItem {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub body: Vec<HuiNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvPair {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default)]
    pub tone: Tone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableColumn {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRow {
    pub id: String,
    pub cells: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalGridItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSeries {
    pub label: String,
    pub points: Vec<(String, f64)>,
    #[serde(default)]
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffItem {
    pub label: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub tone: Tone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SegmentVariant {
    #[default]
    Default,
    Compact,
    Scale,
}

/// Validated semantic HUI node. Every `id` is namespaced as `ext:<ext_id>:<surface>:<node>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HuiNode {
    Layout {
        id: String,
        #[serde(flatten)]
        style: LayoutStyle,
        #[serde(default, rename = "backgroundImage", skip_serializing_if = "Option::is_none")]
        background_image: Option<BackgroundImage>,
        children: Vec<HuiNode>,
    },
    Disclosure {
        id: String,
        title: String,
        open: bool,
        children: Vec<HuiNode>,
    },
    Stack {
        id: String,
        gap: Gap,
        children: Vec<HuiNode>,
    },
    Row {
        id: String,
        gap: Gap,
        wrap: bool,
        children: Vec<HuiNode>,
    },
    Section {
        id: String,
        title: String,
        description: Option<String>,
        children: Vec<HuiNode>,
    },
    Card {
        id: String,
        title: Option<String>,
        tone: Tone,
        #[serde(default, rename = "backgroundImage", skip_serializing_if = "Option::is_none")]
        background_image: Option<BackgroundImage>,
        children: Vec<HuiNode>,
    },
    Tabs {
        id: String,
        active: Option<String>,
        tabs: Vec<TabItem>,
    },
    Divider {
        id: String,
    },
    Spacer {
        id: String,
        size: Size,
    },
    Text {
        id: String,
        text: String,
        tone: Tone,
        size: Size,
        bold: bool,
    },
    Rich {
        id: String,
        markdown: String,
    },
    Image {
        id: String,
        src: String,
        alt: Option<String>,
        size: Size,
    },
    Video {
        id: String,
        src: String,
        size: Size,
        autoplay: bool,
        looped: bool,
        muted: bool,
        volume: f32,
        fit: VideoFit,
        on_end: Option<String>,
    },
    Icon {
        id: String,
        name: String,
        tone: Tone,
        size: Size,
    },
    Badge {
        id: String,
        #[serde(default)]
        size: Size,
        #[serde(default)]
        preview_for: Option<String>,
        text: String,
        tone: Tone,
        icon: Option<String>,
    },
    Kv {
        id: String,
        items: Vec<KvPair>,
    },
    Stat {
        id: String,
        label: String,
        value: String,
        detail: Option<String>,
        tone: Tone,
    },
    Banner {
        id: String,
        title: Option<String>,
        text: String,
        tone: Tone,
        icon: Option<String>,
    },
    Empty {
        id: String,
        title: String,
        detail: Option<String>,
        icon: Option<String>,
        action_label: Option<String>,
        action: Option<String>,
    },
    Progress {
        id: String,
        label: Option<String>,
        value: Option<f64>,
        indeterminate: bool,
    },
    List {
        id: String,
        items: Vec<ListItem>,
    },
    Table {
        id: String,
        columns: Vec<TableColumn>,
        rows: Vec<TableRow>,
    },
    GameGrid {
        id: String,
        game_keys: Vec<String>,
        on_select: Option<String>,
    },
    ExternalGrid {
        id: String,
        items: Vec<ExternalGridItem>,
        on_select: Option<String>,
    },
    Chart {
        id: String,
        kind: ChartKind,
        title: Option<String>,
        series: Vec<ChartSeries>,
    },
    Diff {
        id: String,
        items: Vec<DiffItem>,
    },
    TextInput {
        id: String,
        name: String,
        label: Option<String>,
        value: String,
        placeholder: Option<String>,
        disabled: bool,
        on_change: Option<String>,
    },
    Search {
        id: String,
        name: String,
        value: String,
        placeholder: Option<String>,
        on_change: Option<String>,
        on_submit: Option<String>,
    },
    Number {
        id: String,
        name: String,
        label: Option<String>,
        value: f64,
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
        disabled: bool,
        on_change: Option<String>,
    },
    Switch {
        id: String,
        name: String,
        label: String,
        checked: bool,
        disabled: bool,
        on_change: Option<String>,
    },
    Select {
        id: String,
        name: String,
        label: Option<String>,
        value: Option<String>,
        options: Vec<SelectOption>,
        disabled: bool,
        on_change: Option<String>,
    },
    Segmented {
        id: String,
        #[serde(default)]
        variant: SegmentVariant,
        name: String,
        label: Option<String>,
        value: Option<String>,
        options: Vec<SelectOption>,
        disabled: bool,
        on_change: Option<String>,
    },
    Checkbox {
        id: String,
        name: String,
        label: String,
        checked: bool,
        disabled: bool,
        on_change: Option<String>,
    },
    FolderPicker {
        id: String,
        name: String,
        label: Option<String>,
        pick_id: String,
        handle_id: Option<String>,
        display: Option<String>,
        on_pick: Option<String>,
    },
    FilePicker {
        id: String,
        name: String,
        label: Option<String>,
        pick_id: String,
        handle_id: Option<String>,
        display: Option<String>,
        filters: Vec<String>,
        on_pick: Option<String>,
    },
    Button {
        id: String,
        label: String,
        variant: ButtonVariant,
        icon: Option<String>,
        disabled: bool,
        action: String,
        confirm: Option<String>,
    },
    Link {
        id: String,
        label: String,
        url: String,
        icon: Option<String>,
    },
    Unsupported {
        id: String,
        raw_type: String,
    },
}

/// Declarative side-effects a HUI `update()` handler may request the host to perform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "camelCase")]
pub enum HuiEffect {
    Http {
        request_id: String,
        method: String,
        url: String,
        #[serde(default)]
        headers: std::collections::BTreeMap<String, String>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        local: bool,
        /// `"follow"` (`None`) or `"manual"`, as the http host calls take it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redirect: Option<String>,
    },
    PickFolder {
        pick_id: String,
        on_result: String,
    },
    PickFile {
        pick_id: String,
        #[serde(default)]
        filters: Vec<String>,
        on_result: String,
    },
    Schedule {
        delay_ms: u64,
        action: String,
    },
    StartJob {
        job_id: String,
        handler: String,
        #[serde(default)]
        args: Value,
    },
    Toast {
        message: String,
        #[serde(default)]
        tone: Tone,
    },
    Close,
    Navigate {
        route: String,
    },
    OpenMetadataEditor {
        game_key: String,
    },
    OpenCovers {
        game_key: String,
    },
    OpenGameSettings {
        game_key: String,
    },
    OpenSurface {
        surface: String,
        #[serde(default)]
        args: Value,
    },
    AuthWebSignIn {
        login_id: String,
        on_complete: String,
    },
    MoveDir {
        move_id: String,
        src_handle: String,
        src_rel: String,
        dest_handle: String,
        dest_name: String,
        #[serde(default)]
        on_progress: Option<String>,
        on_done: String,
    },
}

impl HuiEffect {
    /// Whether the host may carry it out only for a turn the user caused
    /// (a click), never for a timer's, a job's or a request's.
    pub fn needs_gesture(&self) -> bool {
        matches!(self, Self::MoveDir { .. } | Self::OpenSurface { .. })
    }
}

/// Complete response of a HUI `view()` or `update()` turn: surface + optional
/// persisted state (capped at 256 KiB) + optional effects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HuiFrame {
    pub version: u32,
    pub surface: HuiSurface,
    #[serde(default)]
    pub state: Value,
    #[serde(default)]
    pub effects: Vec<HuiEffect>,
}

pub const ALLOWED_ICONS: &[&str] = &[
    "activity",
    "alert",
    "alert-circle",
    "alert-triangle",
    "archive",
    "arrow-down",
    "arrow-left",
    "arrow-right",
    "arrow-up",
    "award",
    "bell",
    "bookmark",
    "box",
    "brand-epic-games",
    "brand-gog",
    "brand-igdb",
    "brand-metacritic",
    "brand-steam",
    "calendar",
    "cast",
    "check",
    "check-circle",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "clock",
    "cloud",
    "code",
    "cog",
    "compass",
    "copy",
    "database",
    "download",
    "edit",
    "external-link",
    "eye",
    "file",
    "filter",
    "flag",
    "folder",
    "folder-open",
    "folder-plus",
    "gamepad",
    "globe",
    "grid",
    "hard-drive",
    "heart",
    "help",
    "home",
    "image",
    "inbox",
    "info",
    "key",
    "layers",
    "library",
    "link",
    "list",
    "lock",
    "log-in",
    "log-out",
    "menu",
    "minus",
    "monitor",
    "news",
    "package",
    "palette",
    "pause",
    "pin",
    "play",
    "plus",
    "puzzle",
    "refresh",
    "rss",
    "save",
    "search",
    "server",
    "settings",
    "share",
    "shield",
    "sliders",
    "sparkle",
    "star",
    "stop",
    "sync",
    "tag",
    "terminal",
    "trash",
    "trophy",
    "undo",
    "unlock",
    "upload",
    "user",
    "wifi",
    "wrench",
    "x",
    "x-circle",
    "zap",
];

/// Whether `name` is an allowed semantic icon name for HUI nodes.
pub fn is_allowed_icon(name: &str) -> bool {
    ALLOWED_ICONS.contains(&name)
}

struct Validator<'a> {
    ext_id: &'a str,
    surface_id: &'a str,
    seen_ids: HashSet<String>,
    node_count: usize,
    auto_seq: usize,
}

impl<'a> Validator<'a> {
    fn new(ext_id: &'a str, surface_id: &'a str) -> Self {
        Self { ext_id, surface_id, seen_ids: HashSet::new(), node_count: 0, auto_seq: 0 }
    }

    fn next_id(&mut self, explicit: Option<&str>) -> Result<String, ExtError> {
        let local = match explicit {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() || trimmed.len() > 64 || !trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)) {
                    return Err(ExtError::Hui(format!("invalid node id \"{}\"", one_line(trimmed))));
                }
                trimmed.to_owned()
            }
            None => {
                self.auto_seq += 1;
                format!("_n{}", self.auto_seq)
            }
        };
        let namespaced = format!("ext:{}:{}:{}", self.ext_id, self.surface_id, local);
        if !self.seen_ids.insert(namespaced.clone()) {
            return Err(ExtError::Hui(format!("duplicate node id \"{namespaced}\"")));
        }
        Ok(namespaced)
    }

    fn count_node(&mut self, depth: usize) -> Result<(), ExtError> {
        if depth > MAX_HUI_DEPTH {
            return Err(ExtError::Hui(format!("HUI tree exceeds maximum depth of {MAX_HUI_DEPTH}")));
        }
        self.node_count += 1;
        if self.node_count > MAX_HUI_NODES {
            return Err(ExtError::Hui(format!("HUI tree exceeds maximum of {MAX_HUI_NODES} nodes")));
        }
        Ok(())
    }

    fn parse_nodes(&mut self, value: Option<&Value>, depth: usize) -> Result<Vec<HuiNode>, ExtError> {
        let Some(v) = value else { return Ok(Vec::new()) };
        let arr = v.as_array().ok_or_else(|| ExtError::Hui("node list must be a JSON array".into()))?;
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            out.push(self.parse_node(item, depth)?);
        }
        Ok(out)
    }

    fn parse_node(&mut self, value: &Value, depth: usize) -> Result<HuiNode, ExtError> {
        self.count_node(depth)?;
        let obj = value.as_object().ok_or_else(|| ExtError::Hui("HUI node must be a JSON object".into()))?;
        let raw_type =
            obj.get("type").and_then(Value::as_str).ok_or_else(|| ExtError::Hui("HUI node is missing string \"type\"".into()))?;
        let id = self.next_id(obj.get("id").and_then(Value::as_str))?;

        let node = match raw_type {
            "layout" => HuiNode::Layout {
                id,
                style: LayoutStyle::parse(obj)?,
                background_image: layout::background_image(obj)?,
                children: self.parse_nodes(obj.get("children"), depth + 1)?,
            },
            "disclosure" => {
                let title = req_text(obj, "title", MAX_TITLE_CHARS, false)?;
                if title.trim().is_empty() {
                    return Err(ExtError::Hui("disclosure needs a title".into()));
                }
                HuiNode::Disclosure {
                    id,
                    title,
                    open: layout::flag(obj, "open", false)?,
                    children: self.parse_nodes(obj.get("children"), depth + 1)?,
                }
            }
            "stack" => HuiNode::Stack { id, gap: opt_gap(obj.get("gap"))?, children: self.parse_nodes(obj.get("children"), depth + 1)? },
            "row" => HuiNode::Row {
                id,
                gap: opt_gap(obj.get("gap"))?,
                wrap: opt_bool(obj, "wrap", false),
                children: self.parse_nodes(obj.get("children"), depth + 1)?,
            },
            "section" => HuiNode::Section {
                id,
                title: req_text(obj, "title", MAX_TITLE_CHARS, false)?,
                description: opt_text(obj, "description", MAX_TEXT_CHARS, true)?,
                children: self.parse_nodes(obj.get("children"), depth + 1)?,
            },
            "card" => HuiNode::Card {
                id,
                title: opt_text(obj, "title", MAX_TITLE_CHARS, false)?,
                tone: opt_tone(obj.get("tone"))?,
                background_image: layout::background_image(obj)?,
                children: self.parse_nodes(obj.get("children"), depth + 1)?,
            },
            "tabs" => {
                let raw_tabs =
                    obj.get("tabs").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("tabs node requires a \"tabs\" array".into()))?;
                let mut tabs = Vec::with_capacity(raw_tabs.len());
                for t in raw_tabs {
                    let tobj = t.as_object().ok_or_else(|| ExtError::Hui("tab entry must be an object".into()))?;
                    let tid = req_ident(tobj, "id")?;
                    let label = req_text(tobj, "label", MAX_TITLE_CHARS, false)?;
                    let icon = opt_icon(tobj.get("icon"))?;
                    let body = self.parse_nodes(tobj.get("body"), depth + 1)?;
                    tabs.push(TabItem { id: tid, label, icon, body });
                }
                HuiNode::Tabs { id, active: opt_ident(obj, "active")?, tabs }
            }
            "divider" => HuiNode::Divider { id },
            "spacer" => HuiNode::Spacer { id, size: opt_size(obj.get("size"))? },
            "text" => HuiNode::Text {
                id,
                text: req_text(obj, "text", MAX_TEXT_CHARS, true)?,
                tone: opt_tone(obj.get("tone"))?,
                size: opt_size(obj.get("size"))?,
                bold: opt_bool(obj, "bold", false),
            },
            "rich" => HuiNode::Rich { id, markdown: req_text(obj, "markdown", MAX_RICH_CHARS, true)? },
            "image" => {
                let src = req_text(obj, "src", 2048, false)?;
                // Older image nodes also accept unresolved game keys and package assets as placeholders.
                if !(src.starts_with("game-art:") || src.starts_with("ext-asset:")) {
                    validate_image_src(&src, "image src")?;
                }
                HuiNode::Image { id, src, alt: opt_text(obj, "alt", MAX_TITLE_CHARS, false)?, size: opt_size(obj.get("size"))? }
            }
            "video" => {
                let src = req_text(obj, "src", 512, false)?;
                if !video_src_ok(&src) {
                    return Err(ExtError::Hui("video src must be ext-asset:<a video in assets/> or handle:<id>".into()));
                }
                let volume = obj.get("volume").and_then(Value::as_f64).unwrap_or(1.0);
                if !(0.0..=1.0).contains(&volume) {
                    return Err(ExtError::Hui("video volume must be from 0 to 1".into()));
                }
                let fit = match obj.get("fit").and_then(Value::as_str) {
                    None | Some("contain") => VideoFit::Contain,
                    Some("cover") => VideoFit::Cover,
                    Some(other) => return Err(ExtError::Hui(format!("video fit \"{}\" is not contain or cover", one_line(other)))),
                };
                HuiNode::Video {
                    id,
                    src,
                    size: opt_size(obj.get("size"))?,
                    autoplay: opt_bool(obj, "autoplay", true),
                    looped: opt_bool(obj, "loop", false),
                    muted: opt_bool(obj, "muted", false),
                    volume: volume as f32,
                    fit,
                    on_end: opt_ident(obj, "onEnd")?,
                }
            }
            "icon" => {
                let fallback = req_icon(obj.get("name"))?;
                let name = opt_icon(obj.get("preferred"))?.unwrap_or(fallback);
                HuiNode::Icon { id, name, tone: opt_tone(obj.get("tone"))?, size: opt_size(obj.get("size"))? }
            }
            "badge" => HuiNode::Badge {
                id,
                size: opt_size(obj.get("size"))?,
                preview_for: opt_ident(obj, "previewFor")?,
                text: req_text(obj, "text", 64, false)?,
                tone: opt_tone(obj.get("tone"))?,
                icon: opt_icon(obj.get("icon"))?,
            },
            "kv" => {
                let arr = obj.get("items").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("kv node requires \"items\"".into()))?;
                let mut items = Vec::with_capacity(arr.len());
                for it in arr {
                    let io = it.as_object().ok_or_else(|| ExtError::Hui("kv item must be an object".into()))?;
                    items.push(KvPair {
                        label: req_text(io, "label", MAX_TITLE_CHARS, false)?,
                        value: req_text(io, "value", MAX_TEXT_CHARS, false)?,
                        tone: opt_tone(io.get("tone"))?,
                    });
                }
                HuiNode::Kv { id, items }
            }
            "stat" => HuiNode::Stat {
                id,
                label: req_text(obj, "label", MAX_TITLE_CHARS, false)?,
                value: req_text(obj, "value", 64, false)?,
                detail: opt_text(obj, "detail", MAX_TITLE_CHARS, false)?,
                tone: opt_tone(obj.get("tone"))?,
            },
            "banner" => HuiNode::Banner {
                id,
                title: opt_text(obj, "title", MAX_TITLE_CHARS, false)?,
                text: req_text(obj, "text", MAX_TEXT_CHARS, true)?,
                tone: opt_tone(obj.get("tone"))?,
                icon: opt_icon(obj.get("icon"))?,
            },
            "empty" => HuiNode::Empty {
                id,
                title: req_text(obj, "title", MAX_TITLE_CHARS, false)?,
                detail: opt_text(obj, "detail", MAX_TEXT_CHARS, true)?,
                icon: opt_icon(obj.get("icon"))?,
                action_label: opt_text(obj, "actionLabel", 64, false)?,
                action: opt_ident(obj, "action")?,
            },
            "progress" => {
                let value = obj.get("value").and_then(Value::as_f64).map(|v| v.clamp(0.0, 1.0));
                let indeterminate = opt_bool(obj, "indeterminate", value.is_none());
                HuiNode::Progress { id, label: opt_text(obj, "label", MAX_TITLE_CHARS, false)?, value, indeterminate }
            }
            "list" => {
                let arr = obj.get("items").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("list node requires \"items\"".into()))?;
                let mut items = Vec::with_capacity(arr.len());
                for it in arr {
                    let io = it.as_object().ok_or_else(|| ExtError::Hui("list item must be an object".into()))?;
                    items.push(ListItem {
                        id: req_ident(io, "id")?,
                        title: req_text(io, "title", MAX_TITLE_CHARS, false)?,
                        subtitle: opt_text(io, "subtitle", 300, false)?,
                        badge: opt_text(io, "badge", 40, false)?,
                        tone: opt_tone(io.get("tone"))?,
                        icon: opt_icon(io.get("icon"))?,
                        action: opt_ident(io, "action")?,
                    });
                }
                HuiNode::List { id, items }
            }
            "table" => {
                let cols =
                    obj.get("columns").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("table requires \"columns\"".into()))?;
                let mut columns = Vec::with_capacity(cols.len());
                for c in cols {
                    let co = c.as_object().ok_or_else(|| ExtError::Hui("table column must be an object".into()))?;
                    columns.push(TableColumn { key: req_ident(co, "key")?, label: req_text(co, "label", 64, false)? });
                }
                let raw_rows = obj.get("rows").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut rows = Vec::with_capacity(raw_rows.len());
                for r in &raw_rows {
                    let ro = r.as_object().ok_or_else(|| ExtError::Hui("table row must be an object".into()))?;
                    let cells_arr =
                        ro.get("cells").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("table row requires \"cells\"".into()))?;
                    let mut cells = Vec::with_capacity(cells_arr.len());
                    for cell in cells_arr {
                        let s = cell.as_str().ok_or_else(|| ExtError::Hui("table cell must be a string".into()))?;
                        cells.push(clean_text("cell", s, 300, false)?);
                    }
                    rows.push(TableRow { id: req_ident(ro, "id")?, cells, action: opt_ident(ro, "action")? });
                }
                HuiNode::Table { id, columns, rows }
            }
            "gameGrid" => {
                let keys =
                    obj.get("gameKeys").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("gameGrid requires \"gameKeys\"".into()))?;
                let mut game_keys = Vec::with_capacity(keys.len());
                for k in keys {
                    let s = k.as_str().ok_or_else(|| ExtError::Hui("gameKey must be a string".into()))?;
                    game_keys.push(clean_text("gameKey", s, 128, false)?);
                }
                HuiNode::GameGrid { id, game_keys, on_select: opt_ident(obj, "onSelect")? }
            }
            "externalGrid" => {
                let arr =
                    obj.get("items").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("externalGrid requires \"items\"".into()))?;
                let mut items = Vec::with_capacity(arr.len());
                for it in arr {
                    let io = it.as_object().ok_or_else(|| ExtError::Hui("externalGrid item must be an object".into()))?;
                    let image = opt_text(io, "image", 2048, false)?;
                    if let Some(ref img) = image {
                        if !https_url(img) {
                            return Err(ExtError::Hui("externalGrid item image must be https://".into()));
                        }
                    }
                    items.push(ExternalGridItem {
                        id: req_ident(io, "id")?,
                        title: req_text(io, "title", MAX_TITLE_CHARS, false)?,
                        subtitle: opt_text(io, "subtitle", 200, false)?,
                        image,
                        badge: opt_text(io, "badge", 40, false)?,
                    });
                }
                HuiNode::ExternalGrid { id, items, on_select: opt_ident(obj, "onSelect")? }
            }
            "chart" => {
                let kind = match obj.get("kind").and_then(Value::as_str).unwrap_or("bar") {
                    "bar" => ChartKind::Bar,
                    "line" => ChartKind::Line,
                    "donut" => ChartKind::Donut,
                    other => return Err(ExtError::Hui(format!("unknown chart kind \"{}\"", one_line(other)))),
                };
                let raw_series =
                    obj.get("series").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("chart requires \"series\"".into()))?;
                let mut series = Vec::with_capacity(raw_series.len());
                for s in raw_series {
                    let so = s.as_object().ok_or_else(|| ExtError::Hui("chart series must be an object".into()))?;
                    let raw_pts = so
                        .get("points")
                        .and_then(Value::as_array)
                        .ok_or_else(|| ExtError::Hui("chart series requires \"points\"".into()))?;
                    let mut points = Vec::with_capacity(raw_pts.len());
                    for pt in raw_pts {
                        let pair = pt.as_array().ok_or_else(|| ExtError::Hui("chart point must be [label, number]".into()))?;
                        if pair.len() != 2 {
                            return Err(ExtError::Hui("chart point must have 2 elements".into()));
                        }
                        let lbl = pair[0].as_str().ok_or_else(|| ExtError::Hui("chart point label must be string".into()))?;
                        let val = pair[1]
                            .as_f64()
                            .filter(|v| v.is_finite())
                            .ok_or_else(|| ExtError::Hui("chart point value must be finite number".into()))?;
                        points.push((clean_text("point", lbl, 64, false)?, val));
                    }
                    series.push(ChartSeries { label: req_text(so, "label", 64, false)?, points, tone: opt_tone(so.get("tone"))? });
                }
                HuiNode::Chart { id, kind, title: opt_text(obj, "title", MAX_TITLE_CHARS, false)?, series }
            }
            "diff" => {
                let arr = obj.get("items").and_then(Value::as_array).ok_or_else(|| ExtError::Hui("diff requires \"items\"".into()))?;
                let mut items = Vec::with_capacity(arr.len());
                for it in arr {
                    let io = it.as_object().ok_or_else(|| ExtError::Hui("diff item must be an object".into()))?;
                    items.push(DiffItem {
                        label: req_text(io, "label", MAX_TITLE_CHARS, false)?,
                        before: req_text(io, "before", 500, false)?,
                        after: req_text(io, "after", 500, false)?,
                    });
                }
                HuiNode::Diff { id, items }
            }
            "textInput" => HuiNode::TextInput {
                id,
                name: req_ident(obj, "name")?,
                label: opt_text(obj, "label", MAX_TITLE_CHARS, false)?,
                value: opt_text(obj, "value", MAX_TEXT_CHARS, false)?.unwrap_or_default(),
                placeholder: opt_text(obj, "placeholder", MAX_TITLE_CHARS, false)?,
                disabled: opt_bool(obj, "disabled", false),
                on_change: opt_ident(obj, "onChange")?,
            },
            "search" => HuiNode::Search {
                id,
                name: req_ident(obj, "name")?,
                value: opt_text(obj, "value", 300, false)?.unwrap_or_default(),
                placeholder: opt_text(obj, "placeholder", MAX_TITLE_CHARS, false)?,
                on_change: opt_ident(obj, "onChange")?,
                on_submit: opt_ident(obj, "onSubmit")?,
            },
            "number" => HuiNode::Number {
                id,
                name: req_ident(obj, "name")?,
                label: opt_text(obj, "label", MAX_TITLE_CHARS, false)?,
                value: obj.get("value").and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.0),
                min: obj.get("min").and_then(Value::as_f64).filter(|v| v.is_finite()),
                max: obj.get("max").and_then(Value::as_f64).filter(|v| v.is_finite()),
                step: obj.get("step").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0),
                disabled: opt_bool(obj, "disabled", false),
                on_change: opt_ident(obj, "onChange")?,
            },
            "switch" => HuiNode::Switch {
                id,
                name: req_ident(obj, "name")?,
                label: req_text(obj, "label", MAX_TITLE_CHARS, false)?,
                checked: opt_bool(obj, "checked", false),
                disabled: opt_bool(obj, "disabled", false),
                on_change: opt_ident(obj, "onChange")?,
            },
            "select" => HuiNode::Select {
                id,
                name: req_ident(obj, "name")?,
                label: opt_text(obj, "label", MAX_TITLE_CHARS, false)?,
                value: opt_text(obj, "value", 128, false)?,
                options: parse_select_options(obj.get("options"), false)?,
                disabled: opt_bool(obj, "disabled", false),
                on_change: opt_ident(obj, "onChange")?,
            },
            "segmented" => HuiNode::Segmented {
                id,
                variant: match obj.get("variant") {
                    None | Some(Value::Null) => SegmentVariant::Default,
                    Some(Value::String(v)) if v == "default" => SegmentVariant::Default,
                    Some(Value::String(v)) if v == "compact" => SegmentVariant::Compact,
                    Some(Value::String(v)) if v == "scale" => SegmentVariant::Scale,
                    _ => return Err(ExtError::Hui("segmented variant must be default, compact or scale".into())),
                },
                name: req_ident(obj, "name")?,
                label: opt_text(obj, "label", MAX_TITLE_CHARS, false)?,
                value: opt_text(obj, "value", 128, false)?,
                options: parse_select_options(obj.get("options"), true)?,
                disabled: opt_bool(obj, "disabled", false),
                on_change: opt_ident(obj, "onChange")?,
            },
            "checkbox" => HuiNode::Checkbox {
                id,
                name: req_ident(obj, "name")?,
                label: req_text(obj, "label", MAX_TITLE_CHARS, false)?,
                checked: opt_bool(obj, "checked", false),
                disabled: opt_bool(obj, "disabled", false),
                on_change: opt_ident(obj, "onChange")?,
            },
            "folderPicker" => HuiNode::FolderPicker {
                id,
                name: req_ident(obj, "name")?,
                label: opt_text(obj, "label", MAX_TITLE_CHARS, false)?,
                pick_id: req_ident(obj, "pickId")?,
                handle_id: opt_text(obj, "handleId", 64, false)?,
                display: opt_text(obj, "display", 200, false)?,
                on_pick: opt_ident(obj, "onPick")?,
            },
            "filePicker" => {
                let filters = obj
                    .get("filters")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                            .filter(|s| !s.is_empty() && s.len() <= 16)
                            .collect()
                    })
                    .unwrap_or_default();
                HuiNode::FilePicker {
                    id,
                    name: req_ident(obj, "name")?,
                    label: opt_text(obj, "label", MAX_TITLE_CHARS, false)?,
                    pick_id: req_ident(obj, "pickId")?,
                    handle_id: opt_text(obj, "handleId", 64, false)?,
                    display: opt_text(obj, "display", 200, false)?,
                    filters,
                    on_pick: opt_ident(obj, "onPick")?,
                }
            }
            "button" => HuiNode::Button {
                id,
                label: req_text(obj, "label", 64, false)?,
                variant: opt_button_variant(obj.get("variant"))?,
                icon: opt_icon(obj.get("icon"))?,
                disabled: opt_bool(obj, "disabled", false),
                action: req_ident(obj, "action")?,
                confirm: opt_text(obj, "confirm", 300, false)?,
            },
            "link" => {
                let url = req_text(obj, "url", 2048, false)?;
                if !https_url(&url) {
                    return Err(ExtError::Hui("link url must be an https:// address".into()));
                }
                HuiNode::Link { id, label: req_text(obj, "label", MAX_TITLE_CHARS, false)?, url, icon: opt_icon(obj.get("icon"))? }
            }
            unknown => HuiNode::Unsupported { id, raw_type: one_line(&unknown.chars().take(64).collect::<String>()) },
        };
        Ok(node)
    }
}

/// Validates and parses a JSON HUI surface document off the UI thread.
pub fn parse_hui_surface(ext_id: &str, surface_id: &str, value: Value) -> Result<HuiSurface, ExtError> {
    let obj = value.as_object().ok_or_else(|| ExtError::Hui("HUI surface must be a JSON object".into()))?;
    if let Some(ver) = obj.get("version") {
        let v = ver.as_u64().ok_or_else(|| ExtError::Hui("HUI version must be an integer".into()))?;
        if v != u64::from(HUI_VERSION) {
            return Err(ExtError::Hui(format!("unsupported HUI version {v} (expected {HUI_VERSION})")));
        }
    }
    if let Some(state) = obj.get("state") {
        validate_state_size(state)?;
    }

    let kind = obj
        .get("kind")
        .or_else(|| obj.get("surface"))
        .and_then(Value::as_str)
        .ok_or_else(|| ExtError::Hui("HUI surface is missing \"kind\" (dialog, wizard, page, sheet, widget, overlay)".into()))?;

    let mut v = Validator::new(ext_id, surface_id);
    match kind {
        "dialog" => Ok(HuiSurface::Dialog {
            title: req_text(obj, "title", MAX_TITLE_CHARS, false)?,
            width: opt_dialog_width(obj.get("width"))?,
            body: v.parse_nodes(obj.get("body"), 1)?,
            footer: v.parse_nodes(obj.get("footer"), 1)?,
        }),
        "wizard" => {
            let raw_steps = obj
                .get("steps")
                .and_then(Value::as_array)
                .ok_or_else(|| ExtError::Hui("wizard requires a non-empty \"steps\" array".into()))?;
            if raw_steps.is_empty() || raw_steps.len() > MAX_WIZARD_STEPS {
                return Err(ExtError::Hui(format!("wizard must have 1 to {MAX_WIZARD_STEPS} steps")));
            }
            let mut steps = Vec::with_capacity(raw_steps.len());
            let mut step_ids = HashSet::new();
            for s in raw_steps {
                let so = s.as_object().ok_or_else(|| ExtError::Hui("wizard step must be an object".into()))?;
                let sid = req_ident(so, "id")?;
                if !step_ids.insert(sid.clone()) {
                    return Err(ExtError::Hui(format!("duplicate wizard step id \"{sid}\"")));
                }
                steps.push(WizardStep {
                    id: sid,
                    title: req_text(so, "title", MAX_TITLE_CHARS, false)?,
                    body: v.parse_nodes(so.get("body"), 1)?,
                    footer: v.parse_nodes(so.get("footer"), 1)?,
                });
            }
            let current_step = obj.get("currentStep").and_then(Value::as_u64).unwrap_or(0) as usize;
            if current_step >= steps.len() {
                return Err(ExtError::Hui(format!("wizard currentStep {current_step} is out of range")));
            }
            Ok(HuiSurface::Wizard { title: req_text(obj, "title", MAX_TITLE_CHARS, false)?, steps, current_step })
        }
        "page" => Ok(HuiSurface::Page {
            title: req_text(obj, "title", MAX_TITLE_CHARS, false)?,
            max_width: layout::bounded(obj, "maxWidth", 320, 4096)?,
            body: v.parse_nodes(obj.get("body"), 1)?,
        }),
        "sheet" => {
            Ok(HuiSurface::Sheet { title: req_text(obj, "title", MAX_TITLE_CHARS, false)?, body: v.parse_nodes(obj.get("body"), 1)? })
        }
        "widget" => {
            // The body first: its nodes' automatic ids do not change with the
            // number of actions.
            let body = v.parse_nodes(obj.get("body"), 1)?;
            let actions = v.parse_nodes(obj.get("actions"), 1)?;
            if actions.len() > MAX_WIDGET_ACTIONS {
                return Err(ExtError::Hui(format!("a widget has at most {MAX_WIDGET_ACTIONS} actions")));
            }
            if !actions.iter().all(|a| matches!(a, HuiNode::Button { icon: Some(_), confirm: None, .. })) {
                return Err(ExtError::Hui("a widget's actions are buttons with an icon (and no confirm)".into()));
            }
            Ok(HuiSurface::Widget { body, actions })
        }
        "overlay" => Ok(HuiSurface::Overlay {
            body: v.parse_nodes(obj.get("body"), 1)?,
            dismissible: opt_bool(obj, "dismissible", true),
            on_dismiss: opt_ident(obj, "onDismiss")?,
        }),
        other => Err(ExtError::Hui(format!("unknown HUI surface kind \"{}\"", one_line(other)))),
    }
}

/// The most actions a widget's title has.
pub const MAX_WIDGET_ACTIONS: usize = 3;

/// The most effects one frame may ask for.
pub const MAX_EFFECTS: usize = 32;
/// The most `schedule` effects (timers) in one frame.
pub const MAX_SCHEDULES: usize = 8;
/// The most `startJob` effects in one frame.
pub const MAX_JOBS: usize = 8;
/// The most `moveDir` effects in one frame.
pub const MAX_MOVES: usize = 8;
const MAX_MOVE_PATH_CHARS: usize = 1024;
/// The shortest and longest a `schedule` waits.
pub const MIN_SCHEDULE_MS: u64 = 100;
pub const MAX_SCHEDULE_MS: u64 = 60 * 60 * 1000;
/// The longest a toast's message, a route and a game key may be.
pub const MAX_TOAST_CHARS: usize = 500;
pub const MAX_ROUTE_CHARS: usize = 256;
/// The largest an effect's JSON arguments or request body may be.
pub const MAX_EFFECT_ARGS_BYTES: usize = 64 * 1024;
pub const MAX_EFFECT_BODY_BYTES: usize = 256 * 1024;
const MAX_EFFECT_HEADERS: usize = 16;
const MAX_URL_CHARS: usize = 2048;

/// Checks every effect of a frame (serde only reads their shape): how many
/// there are, the length and characters of every text, the range of a
/// `schedule`, a request's method and address (`https`, or any `http(s)` host
/// for a local one, which the broker then checks against the manifest's hosts
/// and the user's local origins), names and sizes.
pub fn validate_effects(effects: &[HuiEffect]) -> Result<(), ExtError> {
    let bad = |m: String| Err(ExtError::Hui(format!("effect: {m}")));
    if effects.len() > MAX_EFFECTS {
        return bad(format!("a frame may ask for at most {MAX_EFFECTS} effects, it has {}", effects.len()));
    }
    let count = |f: fn(&HuiEffect) -> bool| effects.iter().filter(|e| f(e)).count();
    if count(|e| matches!(e, HuiEffect::Schedule { .. })) > MAX_SCHEDULES {
        return bad(format!("more than {MAX_SCHEDULES} schedules in a frame"));
    }
    if count(|e| matches!(e, HuiEffect::StartJob { .. })) > MAX_JOBS {
        return bad(format!("more than {MAX_JOBS} jobs in a frame"));
    }
    if count(|e| matches!(e, HuiEffect::MoveDir { .. })) > MAX_MOVES {
        return bad(format!("more than {MAX_MOVES} moves in a frame"));
    }
    let ident = |what: &str, v: &str| -> Result<(), ExtError> {
        if v.is_empty() || v.len() > 128 || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)) {
            return Err(ExtError::Hui(format!("effect: {what} \"{}\" is not a name", one_line(&v.chars().take(40).collect::<String>()))));
        }
        Ok(())
    };
    let json_size = |what: &str, v: &Value, max: usize| -> Result<(), ExtError> {
        if serde_json::to_vec(v).map_or(true, |b| b.len() > max) {
            return Err(ExtError::Hui(format!("effect: {what} is larger than {max} bytes")));
        }
        Ok(())
    };
    for effect in effects {
        match effect {
            HuiEffect::Http { request_id, method, url, headers, body, local, redirect } => {
                ident("request id", request_id)?;
                if let Some(mode) = redirect {
                    crate::net_broker::RedirectMode::parse(mode).map_err(|e| ExtError::Hui(format!("effect: {e}")))?;
                }
                if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD") {
                    return bad(format!(
                        "method \"{}\" is not GET, POST, PUT, PATCH, DELETE or HEAD",
                        one_line(&method.chars().take(16).collect::<String>())
                    ));
                }
                let parsed = (url.chars().count() <= MAX_URL_CHARS).then(|| url::Url::parse(url).ok()).flatten();
                let ok = parsed.as_ref().is_some_and(|u| {
                    let scheme_ok = u.scheme() == "https" || (*local && u.scheme() == "http");
                    scheme_ok && u.host_str().is_some() && u.username().is_empty() && u.password().is_none()
                });
                if !ok {
                    return bad(if *local {
                        "a local request needs an http(s) address with a host and no user name".into()
                    } else {
                        "a request needs an https address with a host and no user name".into()
                    });
                }
                if headers.len() > MAX_EFFECT_HEADERS {
                    return bad(format!("more than {MAX_EFFECT_HEADERS} headers"));
                }
                for (k, v) in headers {
                    let name_ok = !k.is_empty() && k.len() <= 64 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
                    if !name_ok || v.len() > 1024 || v.chars().any(char::is_control) {
                        return bad(format!("header \"{}\" is not valid", one_line(&k.chars().take(40).collect::<String>())));
                    }
                }
                if body.as_ref().is_some_and(|b| b.len() > MAX_EFFECT_BODY_BYTES) {
                    return bad(format!("a request body larger than {MAX_EFFECT_BODY_BYTES} bytes"));
                }
            }
            HuiEffect::PickFolder { pick_id, on_result } => {
                ident("pick id", pick_id)?;
                ident("onResult", on_result)?;
            }
            HuiEffect::PickFile { pick_id, filters, on_result } => {
                ident("pick id", pick_id)?;
                ident("onResult", on_result)?;
                let ok = filters.len() <= 16
                    && filters.iter().all(|f| (1..=10).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_alphanumeric()));
                if !ok {
                    return bad("filters are at most 16 file extensions such as \"zip\"".into());
                }
            }
            HuiEffect::Schedule { delay_ms, action } => {
                ident("action", action)?;
                if !(MIN_SCHEDULE_MS..=MAX_SCHEDULE_MS).contains(delay_ms) {
                    return bad(format!("a schedule waits {MIN_SCHEDULE_MS} ms to {MAX_SCHEDULE_MS} ms, not {delay_ms}"));
                }
            }
            HuiEffect::StartJob { job_id, handler, args } => {
                ident("job id", job_id)?;
                ident("handler", handler)?;
                json_size("job arguments", args, MAX_EFFECT_ARGS_BYTES)?;
            }
            HuiEffect::Toast { message, .. } => {
                if message.trim().is_empty() {
                    return bad("a toast has no message".into());
                }
                clean_text("toast message", message, MAX_TOAST_CHARS, false)?;
            }
            HuiEffect::Close => {}
            HuiEffect::Navigate { route } => {
                if route.trim().is_empty() {
                    return bad("a route is empty".into());
                }
                clean_text("route", route, MAX_ROUTE_CHARS, false)?;
            }
            HuiEffect::OpenMetadataEditor { game_key } | HuiEffect::OpenCovers { game_key } | HuiEffect::OpenGameSettings { game_key } => {
                if game_key.trim().is_empty() {
                    return bad("a game key is empty".into());
                }
                clean_text("game key", game_key, 256, false)?;
            }
            HuiEffect::OpenSurface { surface, args } => {
                ident("surface", surface)?;
                json_size("surface arguments", args, MAX_EFFECT_ARGS_BYTES)?;
            }
            HuiEffect::AuthWebSignIn { login_id, on_complete } => {
                ident("login id", login_id)?;
                ident("onComplete", on_complete)?;
            }
            HuiEffect::MoveDir { move_id, src_handle, src_rel, dest_handle, dest_name, on_progress, on_done } => {
                ident("move id", move_id)?;
                ident("source handle", src_handle)?;
                ident("destination handle", dest_handle)?;
                ident("onDone", on_done)?;
                if let Some(a) = on_progress {
                    ident("onProgress", a)?;
                }
                // The broker confines them; here only their size and characters.
                clean_text("source path", src_rel, MAX_MOVE_PATH_CHARS, false)?;
                if dest_name.trim().is_empty() {
                    return bad("a move's destination name is empty".into());
                }
                clean_text("destination name", dest_name, MAX_MOVE_PATH_CHARS, false)?;
            }
        }
    }
    Ok(())
}

/// Validates a full HUI frame (`{ version?, surface | kind..., state?, effects? }`).
pub fn parse_hui_frame(ext_id: &str, surface_id: &str, value: Value) -> Result<HuiFrame, ExtError> {
    let obj = value.as_object().ok_or_else(|| ExtError::Hui("HUI frame must be a JSON object".into()))?;
    let state = obj.get("state").cloned().unwrap_or(Value::Null);
    validate_state_size(&state)?;
    let effects: Vec<HuiEffect> = match obj.get("effects") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| ExtError::Hui(format!("invalid HUI effects: {e}")))?,
        None => Vec::new(),
    };
    validate_effects(&effects)?;
    let surface_val = obj.get("surface").cloned().unwrap_or_else(|| value.clone());
    let surface = parse_hui_surface(ext_id, surface_id, surface_val)?;
    Ok(HuiFrame { version: HUI_VERSION, surface, state, effects })
}

/// What one `onSurface` answer asks for: a new frame, or only effects
/// and/or state (`{ effects: [{ type: "close" }] }`), the surface on screen
/// staying as it is.
#[derive(Debug, Clone, PartialEq)]
pub struct HuiUpdate {
    pub surface: Option<HuiSurface>,
    pub state: Option<Value>,
    pub effects: Vec<HuiEffect>,
}

/// Reads an `onSurface` answer that may leave the surface as it is
/// ([`HuiUpdate`]); one with a surface is read as [`parse_hui_frame`] does.
pub fn parse_hui_update(ext_id: &str, surface_id: &str, value: Value) -> Result<HuiUpdate, ExtError> {
    let obj = value.as_object().ok_or_else(|| ExtError::Hui("HUI frame must be a JSON object".into()))?;
    if obj.contains_key("surface") || obj.contains_key("kind") {
        let has_state = obj.contains_key("state");
        let frame = parse_hui_frame(ext_id, surface_id, value)?;
        return Ok(HuiUpdate { surface: Some(frame.surface), state: has_state.then_some(frame.state), effects: frame.effects });
    }
    let state = obj.get("state").cloned();
    if let Some(s) = &state {
        validate_state_size(s)?;
    }
    let effects: Vec<HuiEffect> = match obj.get("effects") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| ExtError::Hui(format!("invalid HUI effects: {e}")))?,
        None => Vec::new(),
    };
    validate_effects(&effects)?;
    Ok(HuiUpdate { surface: None, state, effects })
}

/// Enforces the [`MAX_HUI_STATE_BYTES`] (256 KiB) cap on a surface's `state` JSON.
pub fn validate_state_size(state: &Value) -> Result<(), ExtError> {
    let encoded = serde_json::to_vec(state).map_err(|e| ExtError::Hui(e.to_string()))?;
    if encoded.len() > MAX_HUI_STATE_BYTES {
        return Err(ExtError::Hui(format!("HUI state exceeds {} bytes (got {})", MAX_HUI_STATE_BYTES, encoded.len())));
    }
    Ok(())
}

fn clean_text(field: &str, value: &str, max_chars: usize, allow_newlines: bool) -> Result<String, ExtError> {
    if value.chars().count() > max_chars {
        return Err(ExtError::Hui(format!("{field} exceeds {max_chars} characters")));
    }
    if value.chars().any(|c| (c.is_control() && !(allow_newlines && (c == '\n' || c == '\t'))) || is_format_char(c)) {
        return Err(ExtError::Hui(format!("{field} contains disallowed control or invisible characters")));
    }
    Ok(value.to_owned())
}

fn req_text(obj: &serde_json::Map<String, Value>, key: &str, max_chars: usize, allow_newlines: bool) -> Result<String, ExtError> {
    let s = obj.get(key).and_then(Value::as_str).ok_or_else(|| ExtError::Hui(format!("missing required string field \"{key}\"")))?;
    clean_text(key, s, max_chars, allow_newlines)
}

fn opt_text(obj: &serde_json::Map<String, Value>, key: &str, max_chars: usize, allow_newlines: bool) -> Result<Option<String>, ExtError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(clean_text(key, s, max_chars, allow_newlines)?)),
        Some(_) => Err(ExtError::Hui(format!("field \"{key}\" must be a string"))),
    }
}

fn validate_image_src(src: &str, field: &str) -> Result<(), ExtError> {
    let valid = if let Some(key) = src.strip_prefix("game-art:").or_else(|| src.strip_prefix("game-hero:")) {
        !key.trim().is_empty()
    } else if let Some(name) = src.strip_prefix("ext-asset:") {
        let name = name.trim_start_matches('/');
        if name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("svg")) {
            return Err(ExtError::Hui(format!("{field} requires a raster image, such as PNG or WebP")));
        }
        heronite_ext_runtime::loader::check_path(name).is_ok()
            && crate::package::AssetKind::of(name) == Some(crate::package::AssetKind::Image)
    } else {
        https_url(src)
    };
    if !valid {
        return Err(ExtError::Hui(format!("{field} must be https://, game-art:<key>, game-hero:<key>, or ext-asset:<image>")));
    }
    Ok(())
}

fn req_ident(obj: &serde_json::Map<String, Value>, key: &str) -> Result<String, ExtError> {
    let s = obj.get(key).and_then(Value::as_str).ok_or_else(|| ExtError::Hui(format!("missing required identifier \"{key}\"")))?;
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || !trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)) {
        return Err(ExtError::Hui(format!("invalid identifier \"{}\" for \"{key}\"", one_line(trimmed))));
    }
    Ok(trimmed.to_owned())
}

fn opt_ident(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<String>, ExtError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => Ok(Some(req_ident(obj, key)?)),
    }
}

fn opt_bool(obj: &serde_json::Map<String, Value>, key: &str, default: bool) -> bool {
    obj.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn opt_tone(val: Option<&Value>) -> Result<Tone, ExtError> {
    match val {
        None | Some(Value::Null) => Ok(Tone::Neutral),
        Some(Value::String(s)) => match s.as_str() {
            "neutral" => Ok(Tone::Neutral),
            "accent" => Ok(Tone::Accent),
            "success" => Ok(Tone::Success),
            "warning" => Ok(Tone::Warning),
            "danger" => Ok(Tone::Danger),
            "muted" => Ok(Tone::Muted),
            other => Err(ExtError::Hui(format!("unknown tone \"{}\"", one_line(other)))),
        },
        Some(_) => Err(ExtError::Hui("tone must be a string".into())),
    }
}

fn opt_size(val: Option<&Value>) -> Result<Size, ExtError> {
    match val {
        None | Some(Value::Null) => Ok(Size::Md),
        Some(Value::String(s)) => match s.as_str() {
            "sm" => Ok(Size::Sm),
            "md" => Ok(Size::Md),
            "lg" => Ok(Size::Lg),
            other => Err(ExtError::Hui(format!("unknown size \"{}\"", one_line(other)))),
        },
        Some(_) => Err(ExtError::Hui("size must be a string".into())),
    }
}

fn opt_gap(val: Option<&Value>) -> Result<Gap, ExtError> {
    match val {
        None | Some(Value::Null) => Ok(Gap::Normal),
        Some(Value::String(s)) => match s.as_str() {
            "tight" => Ok(Gap::Tight),
            "normal" => Ok(Gap::Normal),
            "loose" => Ok(Gap::Loose),
            other => Err(ExtError::Hui(format!("unknown gap \"{}\"", one_line(other)))),
        },
        Some(_) => Err(ExtError::Hui("gap must be a string".into())),
    }
}

fn opt_dialog_width(val: Option<&Value>) -> Result<DialogWidth, ExtError> {
    match val {
        None | Some(Value::Null) => Ok(DialogWidth::Normal),
        Some(Value::String(s)) => match s.as_str() {
            "narrow" => Ok(DialogWidth::Narrow),
            "normal" => Ok(DialogWidth::Normal),
            "wide" => Ok(DialogWidth::Wide),
            other => Err(ExtError::Hui(format!("unknown dialog width \"{}\"", one_line(other)))),
        },
        Some(_) => Err(ExtError::Hui("width must be a string".into())),
    }
}

fn opt_button_variant(val: Option<&Value>) -> Result<ButtonVariant, ExtError> {
    match val {
        None | Some(Value::Null) => Ok(ButtonVariant::Secondary),
        Some(Value::String(s)) => match s.as_str() {
            "primary" => Ok(ButtonVariant::Primary),
            "secondary" => Ok(ButtonVariant::Secondary),
            "danger" => Ok(ButtonVariant::Danger),
            "ghost" => Ok(ButtonVariant::Ghost),
            other => Err(ExtError::Hui(format!("unknown button variant \"{}\"", one_line(other)))),
        },
        Some(_) => Err(ExtError::Hui("variant must be a string".into())),
    }
}

fn req_icon(val: Option<&Value>) -> Result<String, ExtError> {
    let s = val.and_then(Value::as_str).ok_or_else(|| ExtError::Hui("icon name must be a string".into()))?;
    if !is_allowed_icon(s) {
        return Err(ExtError::Hui(format!("icon \"{}\" is not in the HUI allowlist", one_line(s))));
    }
    Ok(s.to_owned())
}

fn opt_icon(val: Option<&Value>) -> Result<Option<String>, ExtError> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(req_icon(Some(v))?)),
    }
}

fn parse_select_options(val: Option<&Value>, segmented: bool) -> Result<Vec<SelectOption>, ExtError> {
    let arr = val.and_then(Value::as_array).ok_or_else(|| ExtError::Hui("options must be an array".into()))?;
    let mut out = Vec::with_capacity(arr.len());
    for opt in arr {
        if let Some(s) = opt.as_str() {
            let clean = clean_text("option", s, 128, false)?;
            out.push(SelectOption { value: clean.clone(), label: clean, icon: None, tone: Tone::Neutral });
        } else if let Some(o) = opt.as_object() {
            let value = req_text(o, "value", 128, false)?;
            let label = opt_text(o, "label", 128, false)?.unwrap_or_else(|| value.clone());
            let (icon, tone) = if segmented { (opt_icon(o.get("icon"))?, opt_tone(o.get("tone"))?) } else { (None, Tone::Neutral) };
            out.push(SelectOption { value, label, icon, tone });
        } else {
            return Err(ExtError::Hui("select option must be a string or { value, label }".into()));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn advertised_surfaces_and_nodes_are_understood_by_the_reader() {
        let caps = capabilities();
        for kind in caps["surfaces"].as_array().unwrap() {
            let frame = json!({"kind":kind,"title":"Example","steps":[{"id":"step","title":"One"}]});
            parse_hui_surface("demo", "test", frame).unwrap();
        }
        for kind in caps["nodes"].as_array().unwrap() {
            let mut node = json!({
                "type":kind, "label":"Example", "text":"Sample", "title":"Title", "name":"star",
                "tabs":[], "markdown":"Hello", "action":"click", "items":[], "gameKeys":[],
                "columns":[], "series":[], "options":["one","two"], "pickId":"folder",
                "url":"https://example.org", "src":"ext-asset:assets/demo.mp4"
            });
            if kind == "stat" {
                node["value"] = json!("10");
            }
            let parsed = Validator::new("demo", "test").parse_node(&node, 1).unwrap_or_else(|e| panic!("{kind}: {e}"));
            assert!(!matches!(parsed, HuiNode::Unsupported { .. }), "{kind}");
        }
    }

    #[test]
    fn scale_options_and_previews_are_validated() {
        let parse = |body: Value| parse_hui_surface("demo", "test", json!({"kind":"widget", "body":body}));
        let body = json!([
            {"type":"badge","text":"—","size":"lg","previewFor":"level"},
            {"type":"segmented","name":"level","variant":"scale","options":[{"value":"low","label":"1","tone":"danger"},"high"]},
            {"type":"segmented","name":"source","variant":"compact","options":[{"value":"s","icon":"brand-steam"}]},
            {"type":"segmented","name":"size","options":["M","L"]},
            {"type":"icon","name":"award","preferred":"brand-igdb"}
        ]);
        let HuiSurface::Widget { body: nodes, .. } = parse(body.clone()).unwrap() else { panic!() };
        assert!(matches!(&nodes[0], HuiNode::Badge { size: Size::Lg, preview_for: Some(name), .. } if name == "level"));
        assert!(matches!(&nodes[1], HuiNode::Segmented { variant: SegmentVariant::Scale, options, .. }
            if options[0].tone == Tone::Danger && options[1].tone == Tone::Neutral));
        assert!(matches!(&nodes[2], HuiNode::Segmented { variant: SegmentVariant::Compact, options, .. }
            if options[0].icon.as_deref() == Some("brand-steam")));
        assert!(matches!(&nodes[3], HuiNode::Segmented { variant: SegmentVariant::Default, .. }));
        assert!(matches!(&nodes[4], HuiNode::Icon { name, .. } if name == "brand-igdb"));
        for path in ["/0/previewFor", "/0/size", "/1/variant", "/1/options/0/tone", "/2/options/0/icon", "/4/preferred"] {
            let mut invalid = body.clone();
            *invalid.pointer_mut(path).unwrap() = json!("not allowed");
            assert!(parse(invalid).is_err(), "{path}");
        }
    }

    fn frame_with(effects: Value) -> Result<HuiFrame, ExtError> {
        parse_hui_frame("ext-a", "home", json!({ "surface": { "kind": "widget", "body": [] }, "effects": effects }))
    }

    #[test]
    fn effects_are_validated_not_only_read() {
        let good = json!([
            { "effect": "http", "request_id": "r1", "method": "GET", "url": "https://api.example.org/x?a=1", "headers": { "Accept": "application/json" } },
            { "effect": "http", "request_id": "r2", "method": "POST", "url": "http://192.168.1.5:8080/x", "local": true, "body": "{}" },
            { "effect": "http", "request_id": "r3", "method": "GET", "url": "https://api.example.org/auth", "redirect": "manual" },
            { "effect": "pickFolder", "pick_id": "work", "on_result": "picked" },
            { "effect": "pickFile", "pick_id": "archive", "filters": ["zip", "7z"], "on_result": "picked" },
            { "effect": "schedule", "delay_ms": 1000, "action": "tick" },
            { "effect": "startJob", "job_id": "sync", "handler": "syncAll", "args": { "full": true } },
            { "effect": "toast", "message": "Done", "tone": "success" },
            { "effect": "navigate", "route": "/library" },
            { "effect": "openMetadataEditor", "game_key": "steam:1" },
            { "effect": "openCovers", "game_key": "steam:1" },
            { "effect": "openGameSettings", "game_key": "steam:1" },
            { "effect": "openSurface", "surface": "details", "args": { "a": 1 } },
            { "effect": "authWebSignIn", "login_id": "backloggd", "on_complete": "signedIn" },
            { "effect": "moveDir", "move_id": "m1", "src_handle": "h0123", "src_rel": "Game", "dest_handle": "h4567", "dest_name": "Games/Game", "on_progress": "moving", "on_done": "moved" },
            { "effect": "close" },
        ]);
        let advertised = capabilities();
        let effects = advertised["effects"].as_array().unwrap();
        let names: std::collections::BTreeSet<_> = effects.iter().map(|e| e.as_str().unwrap()).collect();
        assert_eq!(names.len(), effects.len());
        assert_eq!(names, good.as_array().unwrap().iter().map(|e| e["effect"].as_str().unwrap()).collect());
        assert_eq!(frame_with(good).unwrap().effects.len(), 16);
        let refused = |effect: Value, why: &str| {
            let e = frame_with(json!([effect.clone()])).unwrap_err().to_string();
            assert!(e.contains(why), "{effect}: expected \"{why}\" in {e}");
        };
        refused(json!({ "effect": "http", "request_id": "r", "method": "TRACE", "url": "https://a.org/" }), "method");
        refused(json!({ "effect": "http", "request_id": "r", "method": "GET", "url": "http://a.org/" }), "https");
        refused(json!({ "effect": "http", "request_id": "r", "method": "GET", "url": "https://u:p@a.org/" }), "https");
        refused(json!({ "effect": "http", "request_id": "r", "method": "GET", "url": "file:///etc/passwd", "local": true }), "http(s)");
        refused(json!({ "effect": "http", "request_id": "bad id", "method": "GET", "url": "https://a.org/" }), "request id");
        refused(
            json!({ "effect": "http", "request_id": "r", "method": "GET", "url": "https://a.org/", "redirect": "never" }),
            "\"follow\" or \"manual\"",
        );
        refused(
            json!({ "effect": "http", "request_id": "r", "method": "GET", "url": "https://a.org/", "headers": { "X\nY": "1" } }),
            "header",
        );
        refused(
            json!({ "effect": "http", "request_id": "r", "method": "POST", "url": "https://a.org/", "body": "x".repeat(300_000) }),
            "body",
        );
        refused(json!({ "effect": "schedule", "delay_ms": 5, "action": "a" }), "a schedule waits");
        refused(json!({ "effect": "schedule", "delay_ms": 999_999_999, "action": "a" }), "a schedule waits");
        refused(json!({ "effect": "toast", "message": "x".repeat(501) }), "exceeds 500");
        refused(json!({ "effect": "toast", "message": "  " }), "no message");
        refused(json!({ "effect": "toast", "message": "a\u{202e}b" }), "invisible");
        refused(json!({ "effect": "navigate", "route": "r".repeat(300) }), "exceeds 256");
        refused(json!({ "effect": "navigate", "route": "a\nb" }), "control");
        refused(json!({ "effect": "openSurface", "surface": "../x" }), "surface");
        refused(json!({ "effect": "openSurface", "surface": "ok", "args": "x".repeat(70_000) }), "larger");
        refused(json!({ "effect": "startJob", "job_id": "j", "handler": "h h" }), "handler");
        refused(json!({ "effect": "pickFile", "pick_id": "p", "filters": ["a/b"], "on_result": "r" }), "filters");
        refused(json!({ "effect": "openCovers", "game_key": "" }), "game key");
        let mv = |patch: Value| {
            let mut m = json!({ "effect": "moveDir", "move_id": "m", "src_handle": "h1", "src_rel": "A", "dest_handle": "h2", "dest_name": "A", "on_done": "done" });
            m.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
            m
        };
        refused(mv(json!({ "move_id": "a b" })), "move id");
        refused(mv(json!({ "src_handle": "../h" })), "source handle");
        refused(mv(json!({ "on_progress": "x y" })), "onProgress");
        refused(mv(json!({ "dest_name": " " })), "destination name is empty");
        refused(mv(json!({ "src_rel": "a\nb" })), "control");
        refused(mv(json!({ "dest_name": "x".repeat(1025) })), "exceeds 1024");
        assert!(frame_with(json!([{ "effect": "moveDir", "move_id": "m" }])).is_err(), "handles and onDone are required");
        assert!(frame_with(json!([mv(json!({}))])).unwrap().effects[0].needs_gesture());
        assert!(!HuiEffect::Close.needs_gesture());
        let many = |n: usize, one: Value| Value::Array(vec![one; n]);
        assert!(frame_with(many(32, json!({ "effect": "close" }))).is_ok());
        assert!(frame_with(many(33, json!({ "effect": "close" }))).unwrap_err().to_string().contains("at most 32"));
        assert!(frame_with(many(9, json!({ "effect": "schedule", "delay_ms": 1000, "action": "a" })))
            .unwrap_err()
            .to_string()
            .contains("schedules"));
        assert!(frame_with(many(8, json!({ "effect": "schedule", "delay_ms": 1000, "action": "a" }))).is_ok());
        assert!(frame_with(many(9, json!({ "effect": "startJob", "job_id": "j", "handler": "h" })))
            .unwrap_err()
            .to_string()
            .contains("jobs"));
        assert!(frame_with(many(9, mv(json!({})))).unwrap_err().to_string().contains("moves"));
        assert!(frame_with(many(8, mv(json!({})))).is_ok());
    }
}
