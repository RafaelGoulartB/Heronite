//! Commands and HUI surfaces. A command runs the extension's `onCommand`;
//! a surface runs its `onSurface`, whose frame (validated off the UI thread)
//! is what the HUI renderers draw. The host keeps each surface's state
//! (at most `MAX_HUI_STATE_BYTES`), so a process that ends or is stopped
//! loses nothing the user filled in: the last good frame stays.
//!
//! Effects the host carries out at once (a toast, closing, opening a page,
//! a game's dialogs, another surface) become [`ExtAppAction`]s; those that
//! need the interface (pickers, a sign-in, a request, a job, a timer, a
//! move) wait in [`ActiveSurface::pending`] for its renderer. A move is
//! kept only from a turn the user caused ([`gesture_gate`]).

use std::collections::VecDeque;

use gpui_kit::*;
use heronite_ext::hui::{self, HuiEffect, HuiSurface, Tone};
use heronite_ext::manifest::{Manifest, MenuItem};
use heronite_ext::supervisor::InvokeOptions;
use serde_json::{json, Value};

use super::{disabled_error, ExtAppAction, ExtensionsEvent, ExtensionsService};

/// The exported function a command runs.
const COMMAND_HANDLER: &str = "onCommand";
/// The exported function a surface runs.
const SURFACE_HANDLER: &str = "onSurface";

/// An open surface, unique for the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActiveSurfaceId(pub u64);

/// A surface as the host keeps it.
#[derive(Clone, Debug)]
pub struct ActiveSurface {
    pub id: ActiveSurfaceId,
    pub ext_id: String,
    pub surface_id: String,
    /// The state its last frame gave (host-owned, `null` before the first).
    pub state: Value,
    /// The last frame that read; `None` until the first arrives.
    pub surface: Option<HuiSurface>,
    /// Effects waiting for the renderer (see the module).
    pub pending: Vec<HuiEffect>,
    /// Why the last turn gave no frame (the last good one stays).
    pub error: Option<String>,
    /// A turn is on its way.
    pub busy: bool,
    /// What came while a turn was on its way, oldest first (see [`enqueue`]).
    pub queue: VecDeque<QueuedTurn>,
    /// A view that hosts it exists already (a widget, a page): its first
    /// frame does not ask the Collection to open it as a dialog.
    pub hosted: bool,
}

/// The most turns a surface keeps waiting for the one in flight.
pub const MAX_QUEUED_TURNS: usize = 64;

/// A turn that waits for the surface to be free.
#[derive(Clone, Debug, PartialEq)]
pub struct QueuedTurn {
    pub kind: TurnKind,
    /// The user just did it (click, submit, choice): the script may ask for a
    /// folder or add a game. Never for timers, jobs and answers of requests.
    pub gesture: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TurnKind {
    /// What the user (or an effect's answer) said, by the node's action name.
    Msg(Value),
    /// Starts the surface again for other `props` (a widget that follows the
    /// focused game): its state starts over, the last frame stays up.
    Open(Value),
}

/// Whether two messages set the same field (same action and name, both with a
/// value): only the last one matters, so typing does not pile up turns.
fn same_field(a: &Value, b: &Value) -> bool {
    let key = |v: &Value| Some((v.get("action")?.as_str()?.to_owned(), v.get("name")?.as_str()?.to_owned(), v.get("value")?.clone()));
    match (key(a), key(b)) {
        (Some((a_action, a_name, _)), Some((b_action, b_name, _))) => a_action == b_action && a_name == b_name,
        _ => false,
    }
}

/// Adds `turn` to the end of `queue`: a message that sets the field the last
/// one set takes its place, a new `Open` drops what waited for the old
/// target, and past [`MAX_QUEUED_TURNS`] the oldest goes.
pub fn enqueue(queue: &mut VecDeque<QueuedTurn>, turn: QueuedTurn) {
    match &turn.kind {
        TurnKind::Open(_) => queue.clear(),
        TurnKind::Msg(msg) => {
            if let Some(last) = queue.back_mut() {
                if let TurnKind::Msg(prev) = &last.kind {
                    if same_field(prev, msg) {
                        let gesture = last.gesture || turn.gesture;
                        *last = QueuedTurn { gesture, ..turn };
                        return;
                    }
                }
            }
        }
    }
    queue.push_back(turn);
    while queue.len() > MAX_QUEUED_TURNS {
        queue.pop_front();
    }
}

/// Whether `m` contributes the command `command` anywhere (its palette
/// entries, menus and buttons). `name:arg` names the command `name`.
fn declares_command(m: &Manifest, command: &str) -> bool {
    let base = command.split_once(':').map_or(command, |(b, _)| b);
    let is = |c: &str| c == command || c == base || c.split_once(':').is_some_and(|(b, _)| b == base);
    fn in_menu(items: &[MenuItem], is: &dyn Fn(&str) -> bool) -> bool {
        items.iter().any(|i| i.command.as_deref().is_some_and(is) || in_menu(&i.items, is))
    }
    let c = &m.contributes;
    c.commands.iter().any(|x| is(&x.id))
        || c.sidebar.iter().chain(&c.library_add_menu).chain(&c.header_actions).any(|a| is(&a.command))
        || in_menu(&c.game_menu, &is)
}

/// Drops from `effects` those only a turn the user caused may ask for
/// ([`HuiEffect::needs_gesture`]) when this turn had no `gesture` (a
/// timer's, a job's, a request's answer); gives what was dropped.
fn gesture_gate(effects: &mut Vec<HuiEffect>, gesture: bool) -> Vec<HuiEffect> {
    if gesture {
        return Vec::new();
    }
    let (refused, kept) = std::mem::take(effects).into_iter().partition(HuiEffect::needs_gesture);
    *effects = kept;
    refused
}

fn valid_surface_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

impl ExtensionsService {
    /// Runs the command `command_id` of `ext_id` with `args`. `with_gesture`:
    /// the user clicked or pressed something for it (a menu entry, a button),
    /// which lets it ask for a folder or add a game; never for an address
    /// or an event.
    pub fn invoke_command(
        &mut self,
        ext_id: &str,
        command_id: &str,
        args: Value,
        with_gesture: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<Value, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let Some(m) = self.installed_ext(ext_id).and_then(|e| e.manifest.clone()) else {
            return Task::ready(Err(format!("{ext_id} is not installed")));
        };
        if !declares_command(&m, command_id) {
            return Task::ready(Err(format!("{ext_id} has no command {command_id}")));
        }
        let (ext_id, payload) = (ext_id.to_owned(), json!({ "command": command_id, "args": args }));
        cx.background_spawn(async move {
            let opts = InvokeOptions::command();
            let result = if with_gesture {
                manager.invoke_with_gesture(&ext_id, COMMAND_HANDLER, payload, opts)
            } else {
                manager.invoke(&ext_id, COMMAND_HANDLER, payload, opts)
            };
            result.map_err(|e| e.to_string())
        })
    }

    pub fn surfaces(&self) -> impl Iterator<Item = &ActiveSurface> {
        self.surfaces.values()
    }

    pub fn surface(&self, id: ActiveSurfaceId) -> Option<&ActiveSurface> {
        self.surfaces.get(&id)
    }

    /// Opens the surface `surface_id` of `ext_id` with `props`; announces
    /// [`ExtAppAction::OpenSurface`] once its first frame reads. The user
    /// asked for it (a click): the script may ask for a folder.
    pub fn open_surface(
        &mut self,
        ext_id: &str,
        surface_id: &str,
        props: Value,
        cx: &mut Context<Self>,
    ) -> Result<ActiveSurfaceId, String> {
        self.open_surface_with(ext_id, surface_id, props, true, false, cx)
    }

    /// [`Self::open_surface`] with `gesture` saying whether the user caused
    /// it (a widget that follows the focused game opens with none), and
    /// `hosted` that a view of its own draws it (a widget, a page).
    pub fn open_surface_with(
        &mut self,
        ext_id: &str,
        surface_id: &str,
        props: Value,
        gesture: bool,
        hosted: bool,
        cx: &mut Context<Self>,
    ) -> Result<ActiveSurfaceId, String> {
        if self.manager.is_none() {
            return Err(disabled_error());
        }
        if !self.installed.iter().any(|e| e.id == ext_id && e.enabled()) {
            return Err(format!("{ext_id} is not enabled"));
        }
        if !valid_surface_id(surface_id) {
            return Err(format!("{surface_id:?} is not a surface name"));
        }
        let id = ActiveSurfaceId(self.next_surface);
        self.next_surface += 1;
        self.surfaces.insert(
            id,
            ActiveSurface {
                id,
                ext_id: ext_id.to_owned(),
                surface_id: surface_id.to_owned(),
                state: Value::Null,
                surface: None,
                pending: Vec::new(),
                error: None,
                busy: true,
                queue: VecDeque::new(),
                hosted,
            },
        );
        let payload = json!({ "surface": surface_id, "phase": "open", "props": props });
        self.run_surface(id, payload, true, gesture, cx);
        Ok(id)
    }

    /// Starts the open surface `id` again for `props` (its state starts over;
    /// the last frame stays up until the new one reads). No gesture: the
    /// user did not ask for it.
    pub fn retarget_surface(&mut self, id: ActiveSurfaceId, props: Value, cx: &mut Context<Self>) {
        self.submit_turn(id, QueuedTurn { kind: TurnKind::Open(props), gesture: false }, cx);
    }

    /// Sends `msg` (what the user did, by the node's action name and value)
    /// to the surface `id`, with its state. The user did it: it carries a
    /// gesture. While a turn is on its way the message waits its turn (in
    /// order), it is never dropped for it.
    pub fn send_surface_msg(&mut self, id: ActiveSurfaceId, msg: Value, cx: &mut Context<Self>) -> Result<(), String> {
        self.send_surface_event(id, msg, true, cx)
    }

    /// [`Self::send_surface_msg`] for what the user did not do herself right
    /// now (a timer, a job's or a request's result): `gesture` is `false`.
    pub fn send_surface_event(&mut self, id: ActiveSurfaceId, msg: Value, gesture: bool, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.surfaces.contains_key(&id) {
            return Err("this surface is closed".to_owned());
        }
        self.submit_turn(id, QueuedTurn { kind: TurnKind::Msg(msg), gesture }, cx);
        Ok(())
    }

    /// Runs `turn` now when the surface is free, else queues it.
    fn submit_turn(&mut self, id: ActiveSurfaceId, turn: QueuedTurn, cx: &mut Context<Self>) {
        let Some(s) = self.surfaces.get_mut(&id) else { return };
        if s.busy {
            if s.queue.len() >= MAX_QUEUED_TURNS {
                log::debug!("extension {}: surface {}: turns queue is full", s.ext_id, s.surface_id);
            }
            enqueue(&mut s.queue, turn);
        } else {
            self.start_turn(id, turn, cx);
        }
        cx.notify();
    }

    /// Starts `turn` on the free surface `id`.
    fn start_turn(&mut self, id: ActiveSurfaceId, turn: QueuedTurn, cx: &mut Context<Self>) {
        let Some(s) = self.surfaces.get_mut(&id) else { return };
        s.busy = true;
        let payload = match turn.kind {
            TurnKind::Msg(msg) => json!({ "surface": s.surface_id, "phase": "update", "state": s.state, "msg": msg }),
            TurnKind::Open(props) => {
                s.state = Value::Null;
                json!({ "surface": s.surface_id, "phase": "open", "props": props })
            }
        };
        self.run_surface(id, payload, false, turn.gesture, cx);
    }

    /// Takes the effects of `id` the renderer carries out.
    pub fn take_pending_effects(&mut self, id: ActiveSurfaceId) -> Vec<HuiEffect> {
        self.surfaces.get_mut(&id).map(|s| std::mem::take(&mut s.pending)).unwrap_or_default()
    }

    pub fn close_surface(&mut self, id: ActiveSurfaceId, cx: &mut Context<Self>) {
        if self.surfaces.remove(&id).is_some() {
            cx.emit(ExtensionsEvent::Action(ExtAppAction::CloseSurface(id)));
            cx.notify();
        }
    }

    /// One `onSurface` turn of `id`. Only what the user caused directly
    /// (`gesture`) mints a gesture; timers, jobs and answers run plain.
    fn run_surface(&mut self, id: ActiveSurfaceId, payload: Value, first: bool, gesture: bool, cx: &mut Context<Self>) {
        let Some(manager) = self.manager.clone() else { return };
        let Some(s) = self.surfaces.get(&id) else { return };
        let (ext_id, surface_id) = (s.ext_id.clone(), s.surface_id.clone());
        cx.spawn(async move |this, cx| {
            let frame = cx
                .background_spawn(async move {
                    let opts = InvokeOptions::interactive();
                    let value = if gesture {
                        manager.invoke_with_gesture(&ext_id, SURFACE_HANDLER, payload, opts)
                    } else {
                        manager.invoke(&ext_id, SURFACE_HANDLER, payload, opts)
                    }
                    .map_err(|e| e.to_string())?;
                    hui::parse_hui_update(&ext_id, &surface_id, value).map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |svc, cx| {
                let Some(s) = svc.surfaces.get_mut(&id) else { return };
                s.busy = false;
                let effects = match frame {
                    // An answer with no surface keeps the one on screen (only
                    // its effects, and its state when it gives one).
                    Ok(mut update) => {
                        if let Some(state) = update.state {
                            s.state = state;
                        }
                        if let Some(surface) = update.surface {
                            s.surface = Some(surface);
                        }
                        s.error = None;
                        let refused = gesture_gate(&mut update.effects, gesture);
                        if !refused.is_empty() {
                            // Not answered to the script: an answer would be a turn
                            // without a gesture, which could only ask again.
                            let e = "this action is carried out only for something the user did (a click), not for a timer, job or answer";
                            log::warn!("extension {}: surface {}: {e}; {} refused", s.ext_id, s.surface_id, refused.len());
                            s.error = Some(e.to_owned());
                        }
                        update.effects
                    }
                    Err(e) => {
                        log::info!("extension {}: surface {}: {e}", s.ext_id, s.surface_id);
                        s.error = Some(e);
                        Vec::new()
                    }
                };
                let opened = s.surface.is_some();
                let (ext_id, hosted) = (s.ext_id.clone(), s.hosted);
                if first && opened {
                    if !hosted {
                        cx.emit(ExtensionsEvent::Action(ExtAppAction::OpenSurface(id)));
                    }
                } else if first {
                    // Nothing to show: the surface never opened.
                    svc.surfaces.remove(&id);
                    if svc.boot_surface == Some(id) {
                        cx.emit(ExtensionsEvent::Action(ExtAppAction::BootMomentEnded));
                    }
                }
                svc.apply_effects(id, &ext_id, effects, gesture, cx);
                // What waited for this turn goes on, in order.
                let next = svc.surfaces.get_mut(&id).and_then(|s| s.queue.pop_front());
                if let Some(turn) = next {
                    svc.start_turn(id, turn, cx);
                }
                cx.emit(ExtensionsEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_effects(&mut self, id: ActiveSurfaceId, ext_id: &str, effects: Vec<HuiEffect>, gesture: bool, cx: &mut Context<Self>) {
        for effect in effects {
            let action = match effect {
                HuiEffect::Toast { message, tone } => Some(ExtAppAction::Notify {
                    ext_id: ext_id.to_owned(),
                    title: None,
                    body: heronite_package::id::one_line(&message),
                    error: matches!(tone, Tone::Danger | Tone::Warning),
                }),
                HuiEffect::Close => {
                    self.close_surface(id, cx);
                    None
                }
                HuiEffect::Navigate { route } => Some(ExtAppAction::Navigate(route)),
                HuiEffect::OpenMetadataEditor { game_key } => Some(ExtAppAction::OpenMetadataEditor(game_key)),
                HuiEffect::OpenCovers { game_key } => Some(ExtAppAction::OpenCovers(game_key)),
                HuiEffect::OpenGameSettings { game_key } => Some(ExtAppAction::OpenGameSettings { key: game_key, tab: None }),
                HuiEffect::OpenSurface { surface, args } => {
                    // Inherit the turn's gesture: a timer, job or request answer must not mint one by opening another surface.
                    if let Err(e) = self.open_surface_with(ext_id, &surface, args, gesture, false, cx) {
                        log::info!("extension {ext_id}: surface {surface}: {e}");
                    }
                    None
                }
                other => {
                    if let Some(s) = self.surfaces.get_mut(&id) {
                        s.pending.push(other);
                    }
                    None
                }
            };
            if let Some(action) = action {
                cx.emit(ExtensionsEvent::Action(action));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob brings its own `test` attribute.
    use std::collections::VecDeque;

    use serde_json::json;

    use heronite_ext::hui::HuiEffect;

    use super::{declares_command, enqueue, gesture_gate, valid_surface_id, QueuedTurn, TurnKind, MAX_QUEUED_TURNS};

    #[test]
    fn a_move_is_kept_only_from_a_turn_the_user_caused() {
        let mv = HuiEffect::MoveDir {
            move_id: "m".into(),
            src_handle: "h1".into(),
            src_rel: "Game".into(),
            dest_handle: "h2".into(),
            dest_name: "Game".into(),
            on_progress: None,
            on_done: "moved".into(),
        };
        let open = HuiEffect::OpenSurface { surface: "other".into(), args: json!({}) };
        let mut effects = vec![HuiEffect::Close, mv.clone(), open.clone(), HuiEffect::Schedule { delay_ms: 100, action: "t".into() }];
        let refused = gesture_gate(&mut effects, false);
        assert_eq!(refused, vec![mv.clone(), open.clone()]);
        assert_eq!(effects, vec![HuiEffect::Close, HuiEffect::Schedule { delay_ms: 100, action: "t".into() }], "the rest stay, in order");

        let mut effects = vec![mv.clone(), open.clone(), HuiEffect::Close];
        assert!(gesture_gate(&mut effects, true).is_empty());
        assert_eq!(effects, vec![mv, open, HuiEffect::Close]);
    }

    fn msg(v: serde_json::Value, gesture: bool) -> QueuedTurn {
        QueuedTurn { kind: TurnKind::Msg(v), gesture }
    }

    #[test]
    fn typing_in_the_same_field_keeps_only_the_last_value() {
        let mut q = VecDeque::new();
        enqueue(&mut q, msg(json!({ "action": "q", "name": "search", "value": "a" }), true));
        enqueue(&mut q, msg(json!({ "action": "q", "name": "search", "value": "ab" }), true));
        enqueue(&mut q, msg(json!({ "action": "q", "name": "search", "value": "abc" }), true));
        assert_eq!(q.len(), 1);
        assert_eq!(q[0], msg(json!({ "action": "q", "name": "search", "value": "abc" }), true));
    }

    #[test]
    fn other_messages_keep_their_order_and_clicks_are_never_merged() {
        let mut q = VecDeque::new();
        enqueue(&mut q, msg(json!({ "action": "q", "name": "search", "value": "a" }), true));
        enqueue(&mut q, msg(json!({ "action": "go" }), true));
        enqueue(&mut q, msg(json!({ "action": "go" }), true));
        enqueue(&mut q, msg(json!({ "action": "q", "name": "other", "value": "b" }), true));
        assert_eq!(q.len(), 4);
        // A value change after a click is a different turn than the one before it.
        enqueue(&mut q, msg(json!({ "action": "q", "name": "search", "value": "c" }), true));
        assert_eq!(q.len(), 5);
    }

    #[test]
    fn a_merged_turn_keeps_the_gesture_of_either() {
        let mut q = VecDeque::new();
        enqueue(&mut q, msg(json!({ "action": "q", "name": "n", "value": 1 }), true));
        enqueue(&mut q, msg(json!({ "action": "q", "name": "n", "value": 2 }), false));
        assert!(q[0].gesture);
    }

    #[test]
    fn the_queue_is_capped_and_drops_the_oldest() {
        let mut q = VecDeque::new();
        for i in 0..MAX_QUEUED_TURNS + 10 {
            enqueue(&mut q, msg(json!({ "action": "go", "id": i }), true));
        }
        assert_eq!(q.len(), MAX_QUEUED_TURNS);
        assert_eq!(q.front().unwrap().kind, TurnKind::Msg(json!({ "action": "go", "id": 10 })));
    }

    #[test]
    fn a_new_target_drops_what_waited_for_the_old_one() {
        let mut q = VecDeque::new();
        enqueue(&mut q, msg(json!({ "action": "go" }), true));
        enqueue(&mut q, QueuedTurn { kind: TurnKind::Open(json!({ "gameKey": "a" })), gesture: false });
        enqueue(&mut q, QueuedTurn { kind: TurnKind::Open(json!({ "gameKey": "b" })), gesture: false });
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].kind, TurnKind::Open(json!({ "gameKey": "b" })));
    }

    #[test]
    fn commands_are_found_wherever_the_manifest_contributes_them() {
        let m = heronite_ext::manifest::parse(
            r#"
api = 1
id = "menus"
name = "Menus"
version = "1.0.0"
author = "Tests"
main = "main.js"

[activation]
on = ["command:link"]

[contributes]
commands = [{ id = "link", label = "Link" }]
game_menu = [{ id = "sub", label = "More", items = [{ id = "p", label = "Played", command = "setPlayed:completed" }] }]
"#,
        )
        .unwrap();
        assert!(declares_command(&m, "link"));
        assert!(declares_command(&m, "setPlayed:completed"));
        assert!(declares_command(&m, "setPlayed:shelved"), "the same command with another argument");
        assert!(!declares_command(&m, "wipe"));
        assert!(valid_surface_id("importWizard"));
        assert!(!valid_surface_id("../x") && !valid_surface_id(""));
    }
}
