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
use heronite_ext::hui::{DialogWidth, Gap, HuiNode, HuiSurface, Tone, WizardStep};
use heronite_i18n::tr;
use serde_json::{json, Value};

use super::effects::{drain_pending_effects, trigger_path_pick};
use super::render::{render_nodes, HuiCallbacks, RenderState};
use super::{ext_display_name, host_badge, surface_title, tone_colors};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::extensions::{self, ActiveSurfaceId, ExtensionsEvent, ExtensionsService};
use crate::theme;
use crate::ui::controls::{action_button, button_sm, close_button, dialog_title, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, drawer, DialogProps, DrawerProps};
use crate::ui::icon;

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
}

impl EventEmitter<DialogEvent> for HuiSurfaceView {}

impl HuiSurfaceView {
    pub fn new(surface_id: ActiveSurfaceId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc = extensions::extensions_service(cx);
        let (ext_id, initial) = {
            let read = svc.read(cx);
            let s = read.surface(surface_id);
            (s.map(|a| a.ext_id.clone()).unwrap_or_default(), s.and_then(|a| a.surface.clone()))
        };
        let ext_name = ext_display_name(&ext_id);
        cx.subscribe_in(&svc, window, |this, svc, ev: &ExtensionsEvent, window, cx| match ev {
            ExtensionsEvent::Action(extensions::ExtAppAction::CloseSurface(id)) if *id == this.surface_id => {
                cx.emit(DialogEvent::Close);
            }
            ExtensionsEvent::Changed => {
                this.sync_from_service(window, cx);
                drain_pending_effects(this.surface_id, svc, cx);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let mut this = Self {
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
        };
        this.sync_from_service(window, cx);
        drain_pending_effects(surface_id, &svc, cx);
        this
    }

    pub fn surface_id(&self) -> ActiveSurfaceId {
        self.surface_id
    }

    fn sync_from_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let surface = self.svc.read(cx).surface(self.surface_id).and_then(|a| a.surface.clone());
        if let Some(tree) = surface {
            self.ensure_retained_inputs(&tree, window, cx);
            self.last_good = Some(tree);
        }
    }

    /// Creates retained `InputState` entities for every `TextInput` / `Search`
    /// node in `tree` (keyed by namespaced node ID) so caret & IME never reset.
    fn ensure_retained_inputs(&mut self, surface: &HuiSurface, window: &mut Window, cx: &mut Context<Self>) {
        let mut live = HashSet::new();
        for_each_surface_node(surface, &mut |node| match node {
            HuiNode::TextInput { id, name, value, placeholder, on_change, .. } => {
                live.insert(id.clone());
                self.ensure_input(id, name, value, placeholder.as_deref(), on_change.as_deref(), None, window, cx);
            }
            HuiNode::Search { id, name, value, placeholder, on_change, on_submit } => {
                live.insert(id.clone());
                self.ensure_input(id, name, value, placeholder.as_deref(), on_change.as_deref(), on_submit.as_deref(), window, cx);
            }
            _ => {}
        });
        self.inputs.retain(|k, _| live.contains(k));
        self.input_subs.retain(|k, _| live.contains(k));
        self.debounce.retain(|k, _| live.contains(k));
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.inputs.contains_key(id) {
            return;
        }
        let ph = placeholder.unwrap_or("").to_owned();
        let initial = value.to_owned();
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
            match ev {
                InputEvent::PressEnter { .. } => {
                    this.debounce.remove(&node_id);
                    let act = submit_act.as_deref().unwrap_or(&change_act);
                    this.dispatch(json!({ "action": act, "name": field_name, "value": current }), cx);
                }
                InputEvent::Blur => {
                    this.debounce.remove(&node_id);
                    this.dispatch(json!({ "action": change_act, "name": field_name, "value": current }), cx);
                }
                InputEvent::Change => {
                    let act = change_act.clone();
                    let fname = field_name.clone();
                    let nid = node_id.clone();
                    let task = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(INPUT_DEBOUNCE).await;
                        this.update(cx, |this, cx| {
                            this.debounce.remove(&nid);
                            this.dispatch(json!({ "action": act, "name": fname, "value": current }), cx);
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

    fn dispatch(&mut self, msg: Value, cx: &mut Context<Self>) {
        self.confirm = None;
        self.last_msg = Some(msg.clone());
        let id = self.surface_id;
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
            pick_path: Rc::new(move |pick_id, dir, on_pick, _, cx| {
                weak_pick
                    .update(cx, |this, cx| {
                        trigger_path_pick(this.surface_id, this.ext_id.clone(), pick_id, dir, on_pick, this.svc.clone(), cx);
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

fn for_each_surface_node(surface: &HuiSurface, f: &mut impl FnMut(&HuiNode)) {
    fn walk(nodes: &[HuiNode], f: &mut impl FnMut(&HuiNode)) {
        for n in nodes {
            f(n);
            match n {
                HuiNode::Stack { children, .. }
                | HuiNode::Row { children, .. }
                | HuiNode::Section { children, .. }
                | HuiNode::Card { children, .. } => walk(children, f),
                HuiNode::Tabs { tabs, .. } => {
                    for t in tabs {
                        walk(&t.body, f);
                    }
                }
                _ => {}
            }
        }
    }
    match surface {
        HuiSurface::Dialog { body, footer, .. } => {
            walk(body, f);
            walk(footer, f);
        }
        HuiSurface::Wizard { steps, current_step, .. } => {
            if let Some(step) = steps.get(*current_step).or_else(|| steps.first()) {
                walk(&step.body, f);
                walk(&step.footer, f);
            }
        }
        HuiSurface::Page { body, .. } | HuiSurface::Sheet { body, .. } | HuiSurface::Widget { body } => walk(body, f),
    }
}

impl Render for HuiSurfaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let st =
            RenderState { inputs: &self.inputs, tabs: &self.tabs, open_selects: &self.open_selects, busy, cb: Some(self.callbacks(cx)) };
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
        let weak_close = cx.entity().downgrade();
        let on_close = move |_: &mut Window, cx: &mut App| {
            weak_close.update(cx, |this, cx| this.close(cx)).ok();
        };

        match &surface {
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
                deferred(div().id("hui-page-overlay").absolute().inset_0().occlude().bg(theme::glass_backdrop_veil()).child(sheet))
                    .with_priority(30)
                    .into_any_element()
            }
            HuiSurface::Widget { body } => {
                let title = surface_title(&surface, &self.ext_name).to_owned();
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(badge_row)
                    .children(err_el)
                    .children(confirm_el)
                    .child(render_nodes(body, Gap::Normal, &st))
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
