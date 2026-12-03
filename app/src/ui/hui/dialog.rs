//! Desktop HUI surface host view ([`HuiSurfaceView`]): renders `Dialog`,
//! `Wizard` (host-owned stepper + validation), `Page`, `Sheet`, and `Widget`,
//! retains `InputState` per namespaced node ID with debounced dispatch,
//! executes pending `HuiEffect`s, and isolates surface errors with a Retry
//! banner over the last good tree.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::{DialogWidth, Gap, HuiNode, HuiSurface, Tone, VideoFit, WizardStep};
use heronite_i18n::tr;
use serde_json::{json, Value};

use super::effects::{drain_pending_effects, trigger_path_pick_with};
use super::pictures;
use super::render::{render_nodes, HuiCallbacks, RenderState};
use super::walk::each_surface_node;
use super::{ext_display_name, host_badge, surface_title, tone_colors};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::extensions::{self, ActiveSurfaceId, ExtensionsEvent, ExtensionsService};
use crate::theme;
use crate::ui::controls::{action_button, button_sm, close_button, dialog_title, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, drawer, DialogProps, DrawerProps};
use crate::ui::icon;
use crate::ui::video::{VideoEvent, VideoOptions, VideoPlayer};

/// Debounce delay before `TextInput` / `Search` changes dispatch `onSurface`.
const INPUT_DEBOUNCE: Duration = Duration::from_millis(250);

/// Pending inline confirmation requested by a `HuiNode::Button { confirm }`.
struct PendingConfirm {
    label: String,
    prompt: String,
    action: String,
}

/// Interactive desktop host view for an open [`ActiveSurfaceId`].
pub struct HuiSurfaceView {
    surface_id: ActiveSurfaceId,
    ext_id: String,
    ext_name: String,
    svc: Entity<ExtensionsService>,
    scroll: ScrollHandle,
    /// Retained local `InputState` keyed by namespaced `ext:<id>:<surface>:<node>`.
    inputs: HashMap<String, Entity<InputState>>,
    /// Input subscriptions kept alive for the view's lifetime.
    input_subs: HashMap<String, Subscription>,
    /// Debounced pending dispatch task per input node id.
    debounce: HashMap<String, Task<()>>,
    /// Local active tab overrides for `HuiNode::Tabs`.
    tabs: HashMap<String, String>,
    /// Open `HuiNode::Select` popups.
    open_selects: HashSet<String>,
    /// Last message sent (used by the crash-isolation Retry banner).
    last_msg: Option<Value>,
    /// Optional inline confirm prompt for destructive extension buttons.
    confirm: Option<PendingConfirm>,
    /// Last known surface tree (kept visible if a later turn fails).
    last_good: Option<HuiSurface>,
    /// The text of each input the script last was told (by a change, a submit
    /// or the `values` of a click), or set itself: a frame whose value
    /// differs sets the field only if the user has not typed since.
    sent: HashMap<String, String>,
    /// The `name` each retained input reports under.
    input_names: HashMap<String, String>,
    /// The `active` each `Tabs` node had in the last frame: when the script
    /// changes it, it wins over the tab the user picked.
    tabs_seen: HashMap<String, Option<String>>,
    /// The click in flight (a second identical one waits for the answer).
    last_click: Option<Value>,
    mode: Mode,
    /// The players of the frame's `video` nodes: node id → (its `src`, player).
    videos: HashMap<String, (String, Entity<VideoPlayer>)>,
    video_subs: HashMap<String, Subscription>,
    /// `video` nodes whose source could not be found, already told.
    dead_videos: HashSet<String>,
    /// The overlay was dismissed (its close is on its way).
    dismissed: bool,
}

/// Where the view is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A dialog, wizard, sheet or page over the Collection.
    Dialog,
    /// A widget inside a panel, not a dialog of its own.
    Inline,
    /// The body of a navigable page (`Page::Ext`).
    Page,
    /// An `overlay` over the whole window (the Collection's top layer).
    Overlay,
}

impl EventEmitter<DialogEvent> for HuiSurfaceView {}

impl HuiSurfaceView {
    pub fn new(surface_id: ActiveSurfaceId, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(surface_id, Mode::Dialog, cx)
    }

    /// A `Widget` surface drawn inline (Focus and Drawer panels, the shell):
    /// interactive, with its callbacks routed to the surface.
    pub fn new_inline(surface_id: ActiveSurfaceId, cx: &mut Context<Self>) -> Self {
        Self::build(surface_id, Mode::Inline, cx)
    }

    /// A `Page` surface as the body of a navigable page.
    pub fn new_page(surface_id: ActiveSurfaceId, cx: &mut Context<Self>) -> Self {
        Self::build(surface_id, Mode::Page, cx)
    }

    /// An `Overlay` surface drawn over the whole window by the Collection.
    pub fn new_overlay(surface_id: ActiveSurfaceId, cx: &mut Context<Self>) -> Self {
        Self::build(surface_id, Mode::Overlay, cx)
    }

    /// The fields and tabs follow the frame when the view draws (it has the
    /// window then), so a view needs none to be made.
    fn build(surface_id: ActiveSurfaceId, mode: Mode, cx: &mut Context<Self>) -> Self {
        let svc = extensions::extensions_service(cx);
        let (ext_id, initial) = {
            let read = svc.read(cx);
            let s = read.surface(surface_id);
            (s.map(|a| a.ext_id.clone()).unwrap_or_default(), s.and_then(|a| a.surface.clone()))
        };
        let ext_name = ext_display_name(&ext_id);
        cx.subscribe(&svc, |this, svc, ev: &ExtensionsEvent, cx| match ev {
            ExtensionsEvent::Action(extensions::ExtAppAction::CloseSurface(id)) if *id == this.surface_id => {
                cx.emit(DialogEvent::Close);
            }
            ExtensionsEvent::Changed => {
                drain_pending_effects(this.surface_id, &svc, cx);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let this = Self {
            surface_id,
            ext_id,
            ext_name,
            svc: svc.clone(),
            scroll: ScrollHandle::new(),
            inputs: HashMap::new(),
            input_subs: HashMap::new(),
            debounce: HashMap::new(),
            tabs: HashMap::new(),
            open_selects: HashSet::new(),
            last_msg: None,
            confirm: None,
            last_good: initial,
            sent: HashMap::new(),
            input_names: HashMap::new(),
            tabs_seen: HashMap::new(),
            last_click: None,
            mode,
            videos: HashMap::new(),
            video_subs: HashMap::new(),
            dead_videos: HashSet::new(),
            dismissed: false,
        };
        drain_pending_effects(surface_id, &svc, cx);
        this
    }

    pub fn surface_id(&self) -> ActiveSurfaceId {
        self.surface_id
    }

    fn sync_from_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (surface, idle) = {
            let read = self.svc.read(cx);
            match read.surface(self.surface_id) {
                Some(a) => (a.surface.clone(), !a.busy && a.queue.is_empty()),
                None => (None, false),
            }
        };
        if idle {
            self.last_click = None;
        }
        if let Some(tree) = surface {
            self.sync_tabs(&tree);
            self.ensure_retained_inputs(&tree, idle, window, cx);
            self.sync_videos(&tree, window, cx);
            self.last_good = Some(tree);
        }
    }

    /// One player per `video` node of the frame, started when it first
    /// appears (or its `src` changes) and stopped when it leaves. A source
    /// that cannot be found, a video that ends or cannot play sends the
    /// node's `onEnd`.
    fn sync_videos(&mut self, surface: &HuiSurface, window: &mut Window, cx: &mut Context<Self>) {
        struct Wanted {
            id: String,
            src: String,
            size: heronite_ext::hui::Size,
            looped: bool,
            muted: bool,
            volume: f32,
            fill: bool,
            on_end: Option<String>,
        }
        let mut wanted = Vec::new();
        each_surface_node(surface, &mut |node| {
            if let HuiNode::Video { id, src, size, autoplay: true, looped, muted, volume, fit, on_end } = node {
                wanted.push(Wanted {
                    id: id.clone(),
                    src: src.clone(),
                    size: *size,
                    looped: *looped,
                    muted: *muted,
                    volume: *volume,
                    fill: *fit == VideoFit::Cover,
                    on_end: on_end.clone(),
                });
            }
        });
        let live: HashSet<String> = wanted.iter().map(|w| w.id.clone()).collect();
        self.videos.retain(|id, (_, player)| {
            let keep = live.contains(id);
            if !keep {
                player.update(cx, |p, _| p.stop());
            }
            keep
        });
        self.video_subs.retain(|id, _| live.contains(id));
        self.dead_videos.retain(|id| live.contains(id));
        let scale = window.scale_factor();
        let viewport = window.viewport_size();
        for w in wanted {
            if self.videos.get(&w.id).is_some_and(|(src, _)| *src == w.src) || self.dead_videos.contains(&w.id) {
                continue;
            }
            let path = self.svc.read(cx).manager().and_then(|m| m.media_path(&self.ext_id, &w.src));
            let Some(path) = path else {
                log::info!("extension {}: video {}: {} cannot be found", self.ext_id, w.id, w.src);
                self.dead_videos.insert(w.id.clone());
                self.video_ended(w.on_end.clone(), Some("not found"), cx);
                continue;
            };
            let (width, height) = if self.mode == Mode::Overlay {
                (f32::from(viewport.width) * scale, f32::from(viewport.height) * scale)
            } else {
                let box_w = match w.size {
                    heronite_ext::hui::Size::Sm => 320.,
                    heronite_ext::hui::Size::Md => 560.,
                    heronite_ext::hui::Size::Lg => 840.,
                } * scale;
                (box_w, box_w * 9. / 16.)
            };
            let opts = VideoOptions {
                path,
                width: width.max(2.) as u32,
                height: height.max(2.) as u32,
                sound: !w.muted,
                volume: w.volume,
                looped: w.looped,
                fill: w.fill,
            };
            let player = cx.new(|cx| VideoPlayer::new(opts, cx));
            let on_end = w.on_end.clone();
            let sub = cx.subscribe(&player, move |this, _, ev: &VideoEvent, cx| {
                let error = match ev {
                    VideoEvent::Ended => None,
                    VideoEvent::Failed(_) => Some("cannot play"),
                };
                this.video_ended(on_end.clone(), error, cx);
            });
            self.video_subs.insert(w.id.clone(), sub);
            self.videos.insert(w.id, (w.src, player));
        }
    }

    /// Sends a `video` node's `onEnd` (after this draw: never from inside it).
    fn video_ended(&mut self, on_end: Option<String>, error: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(action) = on_end else { return };
        cx.spawn(async move |this, cx| {
            this.update(cx, |this, cx| {
                let mut msg = json!({ "action": action });
                if let Some(e) = error {
                    msg["error"] = json!(e);
                }
                this.dispatch(msg, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The user pressed a key, clicked or pressed a controller button over an
    /// overlay: a dismissible one sends its `onDismiss` and closes at once
    /// (its videos stop). `false` when it is not dismissible.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(HuiSurface::Overlay { dismissible, on_dismiss, .. }) = self.last_good.clone() else { return false };
        if !dismissible {
            return false;
        }
        if std::mem::replace(&mut self.dismissed, true) {
            return true;
        }
        for (_, player) in self.videos.values() {
            player.update(cx, |p, _| p.stop());
        }
        if let Some(action) = on_dismiss {
            let id = self.surface_id;
            self.svc.update(cx, |s, cx| {
                let _ = s.send_surface_msg(id, json!({ "action": action }), cx);
            });
        }
        self.close(cx);
        true
    }

    /// A `Tabs` whose `active` the script changed leaves the tab the user
    /// picked: the script's wins.
    fn sync_tabs(&mut self, surface: &HuiSurface) {
        let mut live = HashSet::new();
        each_surface_node(surface, &mut |node| {
            if let HuiNode::Tabs { id, active, .. } = node {
                live.insert(id.clone());
                if self.tabs_seen.get(id) != Some(active) {
                    if self.tabs_seen.contains_key(id) {
                        self.tabs.remove(id);
                    }
                    self.tabs_seen.insert(id.clone(), active.clone());
                }
            }
        });
        self.tabs_seen.retain(|k, _| live.contains(k));
        self.tabs.retain(|k, _| live.contains(k));
    }

    /// Creates retained `InputState` entities for every `TextInput` / `Search`
    /// node in `tree` (keyed by namespaced node ID) so caret & IME never reset.
    fn ensure_retained_inputs(&mut self, surface: &HuiSurface, idle: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut live = HashSet::new();
        let mut inputs: Vec<(String, String, String, Option<String>, Option<String>, Option<String>)> = Vec::new();
        each_surface_node(surface, &mut |node| match node {
            HuiNode::TextInput { id, name, value, placeholder, on_change, .. } => {
                inputs.push((id.clone(), name.clone(), value.clone(), placeholder.clone(), on_change.clone(), None));
            }
            HuiNode::Search { id, name, value, placeholder, on_change, on_submit } => {
                inputs.push((id.clone(), name.clone(), value.clone(), placeholder.clone(), on_change.clone(), on_submit.clone()));
            }
            _ => {}
        });
        for (id, name, value, placeholder, on_change, on_submit) in inputs {
            live.insert(id.clone());
            self.ensure_input(&id, &name, &value, placeholder.as_deref(), on_change.as_deref(), on_submit.as_deref(), idle, window, cx);
        }
        self.inputs.retain(|k, _| live.contains(k));
        self.input_subs.retain(|k, _| live.contains(k));
        self.debounce.retain(|k, _| live.contains(k));
        self.sent.retain(|k, _| live.contains(k));
        self.input_names.retain(|k, _| live.contains(k));
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_input(
        &mut self,
        id: &str,
        name: &str,
        value: &str,
        placeholder: Option<&str>,
        on_change: Option<&str>,
        on_submit: Option<&str>,
        idle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input_names.insert(id.to_owned(), name.to_owned());
        if let Some(entity) = self.inputs.get(id).cloned() {
            // The script changed the value (a clear button, a suggestion): the
            // field follows, unless it is the last word of an older turn or
            // the user has typed since the script was told.
            let known = self.sent.get(id).map_or("", String::as_str);
            if idle && value != known && entity.read(cx).value().as_ref() == known {
                self.sent.insert(id.to_owned(), value.to_owned());
                let text = value.to_owned();
                entity.update(cx, |s, cx| s.set_value(text, window, cx));
            }
            return;
        }
        let ph = placeholder.unwrap_or("").to_owned();
        let initial = value.to_owned();
        self.sent.insert(id.to_owned(), initial.clone());
        let entity = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            if !ph.is_empty() {
                s.set_placeholder(ph, window, cx);
            }
            if !initial.is_empty() {
                s.set_value(initial, window, cx);
            }
            s
        });
        let node_id = id.to_owned();
        let field_name = name.to_owned();
        let change_act = on_change.unwrap_or(name).to_owned();
        let submit_act = on_submit.map(str::to_owned);
        let sub = cx.subscribe_in(&entity, window, move |this, state, ev: &InputEvent, _, cx| {
            let current = state.read(cx).value().to_string();
            let known = this.sent.get(&node_id).map_or("", String::as_str).to_owned();
            match ev {
                InputEvent::PressEnter { .. } => {
                    this.debounce.remove(&node_id);
                    let act = submit_act.as_deref().unwrap_or(&change_act);
                    this.send_field(&node_id, act, &field_name, current, cx);
                }
                InputEvent::Blur => {
                    this.debounce.remove(&node_id);
                    // Leaving the field tells the script what it holds, once.
                    if current != known {
                        this.send_field(&node_id, &change_act, &field_name, current, cx);
                    }
                }
                InputEvent::Change => {
                    if current == known {
                        // The echo of a value the script set, or typing undone.
                        this.debounce.remove(&node_id);
                        return;
                    }
                    let act = change_act.clone();
                    let fname = field_name.clone();
                    let nid = node_id.clone();
                    let task = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(INPUT_DEBOUNCE).await;
                        this.update(cx, |this, cx| {
                            this.debounce.remove(&nid);
                            this.send_field(&nid, &act, &fname, current, cx);
                        })
                        .ok();
                    });
                    this.debounce.insert(node_id.clone(), task);
                }
                _ => {}
            }
        });
        self.inputs.insert(id.to_owned(), entity);
        self.input_subs.insert(id.to_owned(), sub);
    }

    /// Tells the script what the field `name` (node `node_id`) holds now.
    fn send_field(&mut self, node_id: &str, action: &str, name: &str, value: String, cx: &mut Context<Self>) {
        self.sent.insert(node_id.to_owned(), value.clone());
        self.dispatch(json!({ "action": action, "name": name, "value": value }), cx);
    }

    /// What every text field holds now, by name: sent with what the user
    /// clicks, so a click right after typing never acts on older text.
    fn field_values(&mut self, cx: &mut Context<Self>) -> Option<Value> {
        if self.inputs.is_empty() {
            return None;
        }
        let mut values = serde_json::Map::new();
        for (id, entity) in &self.inputs {
            let text = entity.read(cx).value().to_string();
            self.sent.insert(id.clone(), text.clone());
            let name = self.input_names.get(id).cloned().unwrap_or_else(|| id.clone());
            values.insert(name, Value::String(text));
        }
        // They were just told: the typing that waited need not repeat it.
        self.debounce.clear();
        Some(Value::Object(values))
    }

    /// Sends what the user did. A field's own message carries its value;
    /// any other (a click, a choice) carries `values` of the text fields.
    fn dispatch(&mut self, mut msg: Value, cx: &mut Context<Self>) {
        let id = self.surface_id;
        if msg.get("name").is_none() {
            // The same click again while it is being answered is the same click.
            let in_flight = self.svc.read(cx).surface(id).is_some_and(|a| a.busy);
            if in_flight && self.last_click.as_ref() == Some(&msg) {
                return;
            }
            self.last_click = Some(msg.clone());
            if let (Some(values), Some(obj)) = (self.field_values(cx), msg.as_object_mut()) {
                obj.insert("values".into(), values);
            }
        }
        self.confirm = None;
        self.last_msg = Some(msg.clone());
        self.svc.update(cx, |s, cx| {
            let _ = s.send_surface_msg(id, msg, cx);
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let id = self.surface_id;
        self.svc.update(cx, |s, cx| s.close_surface(id, cx));
        cx.emit(DialogEvent::Close);
    }

    fn callbacks(&self, cx: &mut Context<Self>) -> HuiCallbacks {
        let weak_send = cx.entity().downgrade();
        let weak_tab = cx.entity().downgrade();
        let weak_sel = cx.entity().downgrade();
        let weak_pick = cx.entity().downgrade();
        let weak_conf = cx.entity().downgrade();
        HuiCallbacks {
            send: Rc::new(move |msg, _, cx| {
                weak_send.update(cx, |this, cx| this.dispatch(msg, cx)).ok();
            }),
            pick_tab: Rc::new(move |node_id, tab_id, _, cx| {
                weak_tab
                    .update(cx, |this, cx| {
                        this.tabs.insert(node_id, tab_id.clone());
                        this.dispatch(json!({ "action": "tab", "tab": tab_id }), cx);
                    })
                    .ok();
            }),
            toggle_select: Rc::new(move |node_id, _, cx| {
                weak_sel
                    .update(cx, |this, cx| {
                        if !this.open_selects.remove(&node_id) {
                            this.open_selects.insert(node_id);
                        }
                        cx.notify();
                    })
                    .ok();
            }),
            pick_path: Rc::new(move |req, _, cx| {
                weak_pick
                    .update(cx, |this, cx| {
                        let (id, ext) = (this.surface_id, this.ext_id.clone());
                        trigger_path_pick_with(id, ext, req.pick_id, req.directory, req.filters, req.on_pick, this.svc.clone(), cx);
                    })
                    .ok();
            }),
            request_confirm: Rc::new(move |label, prompt, action, _, cx| {
                weak_conf
                    .update(cx, |this, cx| {
                        this.confirm = Some(PendingConfirm { label, prompt, action });
                        cx.notify();
                    })
                    .ok();
            }),
        }
    }

    fn render_error_banner(&self, err: &str, cx: &mut Context<Self>) -> Div {
        let (fg, bg, border) = tone_colors(Tone::Warning);
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .w_full()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(theme::r_item()))
            .bg(bg)
            .border_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_1()
                    .min_w_0()
                    .child(icon(Icon::Warning, px(16.), fg))
                    .child(div().min_w_0().truncate().text_size(px(12.5)).text_color(theme::text_primary()).child(err.to_owned())),
            )
            .child(button_sm("hui-retry", ButtonKind::Glass, tr!("Retry")).on_click(cx.listener(|this, _, _, cx| {
                let msg = this.last_msg.clone().unwrap_or_else(|| json!({ "action": "retry" }));
                this.dispatch(msg, cx);
            })))
    }

    fn render_confirm_banner(&self, c: &PendingConfirm, cx: &mut Context<Self>) -> Div {
        let (fg, bg, border) = tone_colors(Tone::Danger);
        let action = c.action.clone();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .w_full()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(theme::r_item()))
            .bg(bg)
            .border_1()
            .border_color(border)
            .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(fg).child(c.prompt.clone()))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(button_sm("hui-confirm-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm = None;
                        cx.notify();
                    })))
                    .child(
                        button_sm("hui-confirm-yes", ButtonKind::Danger, c.label.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.dispatch(json!({ "action": action }), cx))),
                    ),
            )
    }

    fn render_wizard_stepper(&self, steps: &[WizardStep], current: usize) -> Div {
        let mut row =
            div().flex().flex_wrap().items_center().gap(px(6.)).w_full().pb(px(10.)).border_b_1().border_color(theme::row_separator());
        for (i, step) in steps.iter().enumerate() {
            let active = i == current;
            let done = i < current;
            let (fg, bg) = if active {
                (theme::readable(theme::accent()), theme::accent_tint())
            } else if done {
                (theme::readable(theme::success()), theme::ink_a(0.06))
            } else {
                (theme::text_muted().into(), theme::ink_a(0.04))
            };
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .bg(bg)
                    .text_size(px(12.))
                    .font_weight(if active { theme::W_BOLD } else { theme::W_500 })
                    .text_color(fg)
                    .child(format!("{}. {}", i + 1, step.title)),
            );
        }
        row
    }
}

/// Validates whether a wizard step's required pickers have been filled in
/// before enabling the host Next/Finish button.
fn step_valid(step: &WizardStep) -> bool {
    let mut ok = true;
    for n in &step.body {
        check_step_node(n, &mut ok);
    }
    ok
}

fn check_step_node(node: &HuiNode, ok: &mut bool) {
    match node {
        HuiNode::FolderPicker { handle_id, display, .. } | HuiNode::FilePicker { handle_id, display, .. } => {
            if handle_id.is_none() && display.as_deref().is_none_or(str::is_empty) {
                *ok = false;
            }
        }
        HuiNode::Stack { children, .. }
        | HuiNode::Row { children, .. }
        | HuiNode::Section { children, .. }
        | HuiNode::Card { children, .. } => {
            for c in children {
                check_step_node(c, ok);
            }
        }
        _ => {}
    }
}

impl HuiSurfaceView {
    /// An `overlay`: black over the whole window, its videos filling it and
    /// the rest of its nodes centred above them. A click dismisses it (keys
    /// and controller buttons reach it through the Collection).
    fn render_overlay(
        &self,
        body: &[HuiNode],
        videos: &HashMap<String, AnyView>,
        st: &RenderState<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (layers, rest): (Vec<&HuiNode>, Vec<&HuiNode>) = body.iter().partition(|n| matches!(n, HuiNode::Video { .. }));
        let layers = layers.into_iter().filter_map(|n| match n {
            HuiNode::Video { id, .. } => videos.get(id).cloned().map(|v| div().absolute().inset_0().child(v)),
            _ => None,
        });
        let rest: Vec<HuiNode> = rest.into_iter().cloned().collect();
        div()
            .id(SharedString::from(format!("hui-overlay-{}", self.surface_id.0)))
            .relative()
            .size_full()
            .bg(gpui_kit::black())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dismiss(cx);
                }),
            )
            .children(layers)
            .when(!rest.is_empty(), |d| {
                d.child(div().absolute().inset_0().flex().items_center().justify_center().p(px(32.)).child(render_nodes(
                    &rest,
                    Gap::Normal,
                    st,
                )))
            })
            .into_any_element()
    }
}

impl Render for HuiSurfaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_from_service(window, cx);
        let (busy, error, active_tree) = {
            let read = self.svc.read(cx);
            match read.surface(self.surface_id) {
                Some(s) => (s.busy, s.error.clone(), s.surface.clone()),
                None => (false, None, None),
            }
        };
        let Some(surface) = active_tree.or_else(|| self.last_good.clone()) else {
            return div().into_any_element();
        };
        let frame_pictures = pictures::collect(&self.ext_id, |f| each_surface_node(&surface, f), window, cx);
        let video_views: HashMap<String, AnyView> = self.videos.iter().map(|(id, (_, p))| (id.clone(), p.clone().into())).collect();

        let st = RenderState {
            inputs: &self.inputs,
            tabs: &self.tabs,
            open_selects: &self.open_selects,
            busy,
            cb: Some(self.callbacks(cx)),
            pictures: &frame_pictures,
            videos: &video_views,
        };
        if let HuiSurface::Overlay { body, .. } = &surface {
            return self.render_overlay(body, &video_views, &st, cx);
        }
        let badge_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .pb(px(10.))
            .child(host_badge(&self.ext_name))
            .when(busy, |d| d.child(div().text_size(px(12.)).text_color(theme::text_muted()).child(tr!("Working…"))));
        let err_el = error.as_deref().map(|e| self.render_error_banner(e, cx));
        let confirm_el = self.confirm.as_ref().map(|c| self.render_confirm_banner(c, cx));
        if self.mode == Mode::Inline {
            // The content only: the page frames it as one of its sections.
            let HuiSurface::Widget { body, .. } = &surface else { return div().into_any_element() };
            return div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .w_full()
                .children(err_el)
                .children(confirm_el)
                .child(render_nodes(body, Gap::Normal, &st))
                .into_any_element();
        }
        let weak_close = cx.entity().downgrade();
        let on_close = move |_: &mut Window, cx: &mut App| {
            weak_close.update(cx, |this, cx| this.close(cx)).ok();
        };

        match &surface {
            // Drawn above (`render_overlay`).
            HuiSurface::Overlay { .. } => div().into_any_element(),
            HuiSurface::Dialog { title, width, body, footer } => {
                let px_w = match width {
                    DialogWidth::Narrow => 520.,
                    DialogWidth::Normal => 680.,
                    DialogWidth::Wide => 840.,
                };
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(badge_row)
                    .children(err_el)
                    .children(confirm_el)
                    .child(render_nodes(body, Gap::Normal, &st))
                    .into_any_element();
                let foot = (!footer.is_empty()).then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .children(footer.iter().map(|n| super::render::render_node(n, &st)))
                        .into_any_element()
                });
                dialog_scrolled(
                    DialogProps {
                        id: SharedString::from(format!("hui-dlg-{}", self.surface_id.0)),
                        title: title.clone().into(),
                        width: px_w,
                        height: None,
                    },
                    &self.scroll,
                    content,
                    foot,
                    on_close,
                )
            }
            HuiSurface::Wizard { title, steps, current_step } => {
                let idx = (*current_step).min(steps.len().saturating_sub(1));
                let step = steps.get(idx);
                let stepper = self.render_wizard_stepper(steps, idx);
                let step_body = step.map(|s| render_nodes(&s.body, Gap::Normal, &st)).unwrap_or_else(|| div().into_any_element());
                let valid = step.is_none_or(step_valid) && !busy;
                let is_last = idx + 1 >= steps.len();
                let step_id = step.map(|s| s.id.clone()).unwrap_or_default();
                let custom_footer: Vec<AnyElement> =
                    step.map(|s| s.footer.iter().map(|n| super::render::render_node(n, &st)).collect()).unwrap_or_default();
                let mut foot = div().flex().items_center().justify_between().w_full().gap(px(10.));
                let left = div().flex().items_center().gap(px(8.)).when(idx > 0, |d| {
                    let prev = idx - 1;
                    d.child(action_button(
                        "hui-wiz-back",
                        ButtonKind::Glass,
                        tr!("Back"),
                        !busy,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch(json!({ "action": "wizard:back", "step": prev }), cx);
                        }),
                    ))
                });
                let right = div().flex().items_center().gap(px(8.)).children(custom_footer).child(action_button(
                    "hui-wiz-next",
                    ButtonKind::Primary,
                    if is_last { tr!("Finish") } else { tr!("Next") },
                    valid,
                    cx.listener(move |this, _, _, cx| {
                        let act = if is_last { "wizard:finish" } else { "wizard:next" };
                        this.dispatch(json!({ "action": act, "step": idx, "stepId": step_id }), cx);
                    }),
                ));
                foot = foot.child(left).child(right);
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(badge_row)
                    .child(stepper)
                    .children(err_el)
                    .children(confirm_el)
                    .child(step_body)
                    .into_any_element();
                dialog_scrolled(
                    DialogProps {
                        id: SharedString::from(format!("hui-wiz-{}", self.surface_id.0)),
                        title: title.clone().into(),
                        width: 720.,
                        height: None,
                    },
                    &self.scroll,
                    content,
                    Some(foot.into_any_element()),
                    on_close,
                )
            }
            HuiSurface::Sheet { title, body } => {
                let header = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(20.))
                    .pt(px(18.))
                    .pb(px(12.))
                    .border_b_1()
                    .border_color(theme::glass_border())
                    .child(
                        div().flex().flex_col().gap(px(6.)).min_w_0().child(host_badge(&self.ext_name)).child(dialog_title(title.clone())),
                    )
                    .child(
                        close_button(SharedString::from(format!("hui-sheet-close-{}", self.surface_id.0)))
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    );
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .children(err_el)
                    .children(confirm_el)
                    .child(render_nodes(body, Gap::Normal, &st))
                    .into_any_element();
                drawer(
                    DrawerProps { id: SharedString::from(format!("hui-sheet-{}", self.surface_id.0)), width: 540. },
                    header.into_any_element(),
                    content,
                    None,
                    on_close,
                )
            }
            HuiSurface::Page { title, body } => {
                let close = close_button(SharedString::from(format!("hui-page-close-{}", self.surface_id.0)))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)));
                let content =
                    div().flex().flex_col().gap(px(12.)).child(badge_row).children(err_el).children(confirm_el).child(render_nodes(
                        body,
                        Gap::Normal,
                        &st,
                    ));
                let sheet = crate::pages::sheet(
                    SharedString::from(format!("hui-page-{}", self.surface_id.0)),
                    title.clone(),
                    None,
                    None,
                    920.,
                    window,
                    close,
                    content,
                );
                if self.mode == Mode::Page {
                    return sheet.into_any_element();
                }
                deferred(div().id("hui-page-overlay").absolute().inset_0().occlude().bg(theme::glass_backdrop_veil()).child(sheet))
                    .with_priority(30)
                    .into_any_element()
            }
            HuiSurface::Widget { body, actions } => {
                let title = surface_title(&surface, &self.ext_name).to_owned();
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(badge_row)
                    .children(err_el)
                    .children(confirm_el)
                    .child(render_nodes(body, Gap::Normal, &st))
                    .when(!actions.is_empty(), |d| {
                        d.child(div().flex().flex_wrap().gap(px(8.)).child(render_nodes(actions, Gap::Tight, &st)))
                    })
                    .into_any_element();
                dialog_scrolled(
                    DialogProps {
                        id: SharedString::from(format!("hui-wid-{}", self.surface_id.0)),
                        title: title.into(),
                        width: 640.,
                        height: None,
                    },
                    &self.scroll,
                    content,
                    None,
                    on_close,
                )
            }
        }
    }
}
