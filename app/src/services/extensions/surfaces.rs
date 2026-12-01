//! Commands and HUI surfaces. A command runs the extension's `onCommand`;
//! a surface runs its `onSurface`, whose frame (validated off the UI thread)
//! is what the HUI renderers draw. The host keeps each surface's state
//! (at most `MAX_HUI_STATE_BYTES`), so a process that ends or is stopped
//! loses nothing the user filled in: the last good frame stays.
//!
//! Effects the host carries out at once (a toast, closing, opening a page,
//! a game's dialogs, another surface) become [`ExtAppAction`]s; those that
//! need the interface (pickers, a sign-in, a request, a job, a timer) wait
//! in [`ActiveSurface::pending`] for its renderer.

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
    /// [`ExtAppAction::OpenSurface`] once its first frame reads.
    pub fn open_surface(
        &mut self,
        ext_id: &str,
        surface_id: &str,
        props: Value,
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
            },
        );
        let payload = json!({ "surface": surface_id, "phase": "open", "props": props });
        self.run_surface(id, payload, true, cx);
        Ok(id)
    }

    /// Sends `msg` (what the user did, by the node's action name and value)
    /// to the surface `id`, with its state.
    pub fn send_surface_msg(&mut self, id: ActiveSurfaceId, msg: Value, cx: &mut Context<Self>) -> Result<(), String> {
        let s = self.surfaces.get_mut(&id).ok_or_else(|| "this surface is closed".to_owned())?;
        if s.busy {
            return Err("the surface is busy".into());
        }
        s.busy = true;
        let payload = json!({ "surface": s.surface_id, "phase": "update", "state": s.state, "msg": msg });
        self.run_surface(id, payload, false, cx);
        cx.notify();
        Ok(())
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

    /// One `onSurface` turn of `id` (a user's action carries a gesture).
    fn run_surface(&mut self, id: ActiveSurfaceId, payload: Value, first: bool, cx: &mut Context<Self>) {
        let Some(manager) = self.manager.clone() else { return };
        let Some(s) = self.surfaces.get(&id) else { return };
        let (ext_id, surface_id) = (s.ext_id.clone(), s.surface_id.clone());
        cx.spawn(async move |this, cx| {
            let frame = cx
                .background_spawn(async move {
                    let value = manager
                        .invoke_with_gesture(&ext_id, SURFACE_HANDLER, payload, InvokeOptions::interactive())
                        .map_err(|e| e.to_string())?;
                    hui::parse_hui_frame(&ext_id, &surface_id, value).map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |svc, cx| {
                let Some(s) = svc.surfaces.get_mut(&id) else { return };
                s.busy = false;
                let effects = match frame {
                    Ok(frame) => {
                        s.state = frame.state;
                        s.surface = Some(frame.surface);
                        s.error = None;
                        frame.effects
                    }
                    Err(e) => {
                        log::info!("extension {}: surface {}: {e}", s.ext_id, s.surface_id);
                        s.error = Some(e);
                        Vec::new()
                    }
                };
                let opened = s.surface.is_some();
                let ext_id = s.ext_id.clone();
                if first && opened {
                    cx.emit(ExtensionsEvent::Action(ExtAppAction::OpenSurface(id)));
                } else if first {
                    // Nothing to show: the surface never opened.
                    svc.surfaces.remove(&id);
                }
                svc.apply_effects(id, &ext_id, effects, cx);
                cx.emit(ExtensionsEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_effects(&mut self, id: ActiveSurfaceId, ext_id: &str, effects: Vec<HuiEffect>, cx: &mut Context<Self>) {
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
                    if let Err(e) = self.open_surface(ext_id, &surface, args, cx) {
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
    use super::{declares_command, valid_surface_id};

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
