//! Widgets: a `Widget` surface per widget id that follows the focused game.
//! It opens the first time the widget is on screen, with the props
//! `{ target, gameKey }`; when the focus moves it is started again for the new
//! game (once the focus rests, so scrolling a grid does not run the script for
//! every card it passes) and the last frame stays up meanwhile. The surface is
//! drawn by an inline [`HuiSurfaceView`], whose callbacks go to the surface.
//! A frame with an empty body says the widget has nothing for this game: it
//! takes no room ([`WidgetShown::Empty`]).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::HuiSurface;
use heronite_ext::manifest::WidgetTarget;
use serde_json::{json, Value};

use super::HuiSurfaceView;
use crate::services::extensions::{extensions_started, ActiveSurfaceId};

/// How long the focus rests on a game before its widgets follow.
const FOCUS_REST: Duration = Duration::from_millis(200);
/// How long a widget whose surface did not open waits to try again.
const RETRY_AFTER: Duration = Duration::from_secs(5);

enum Entry {
    Open {
        surface: ActiveSurfaceId,
        view: Entity<HuiSurfaceView>,
        /// The game the surface was started for.
        game: Option<String>,
        /// The game it will be started for when the focus rests.
        wanted: Option<String>,
        follow: Option<Task<()>>,
        /// It has had a frame (a surface that closes before its first one
        /// is not opened again at once: see [`widget_view`]).
        shown: bool,
    },
    /// The surface did not open (the extension is not enabled, no such
    /// surface): tried again after [`RETRY_AFTER`], not every frame.
    Failed(Instant),
}

#[derive(Default)]
struct HuiWidgets {
    entries: HashMap<String, Entry>,
}

struct WidgetsGlobal(Entity<HuiWidgets>);
impl Global for WidgetsGlobal {}

fn store(cx: &mut App) -> Entity<HuiWidgets> {
    if let Some(g) = cx.try_global::<WidgetsGlobal>() {
        return g.0.clone();
    }
    let e = cx.new(|_| HuiWidgets::default());
    cx.set_global(WidgetsGlobal(e.clone()));
    e
}

/// The `target` prop a surface is told.
pub fn target_name(t: WidgetTarget) -> &'static str {
    match t {
        WidgetTarget::Focus => "focus",
        WidgetTarget::Drawer => "drawer",
        WidgetTarget::Shell => "shell",
        WidgetTarget::Console => "console",
    }
}

/// The props a widget surface opens (and is started again) with.
pub fn widget_props(target: WidgetTarget, game_key: Option<&str>) -> Value {
    json!({ "target": target_name(target), "gameKey": game_key })
}

/// What a widget has to draw (see [`widget_view`]).
pub enum WidgetShown {
    /// Its surface's frame, live, and the icon buttons of its title (none:
    /// empty).
    Live { body: AnyElement, actions: Vec<AnyElement> },
    /// Its frame has an empty body: nothing for this game, no room taken.
    Empty,
    /// No frame yet (the caller may draw the published data meanwhile).
    Pending,
}

/// The widget `widget_id` of `ext_id`, live: its surface `surface_name` for
/// `game_key`.
#[allow(clippy::too_many_arguments)]
pub fn widget_view(
    ext_id: &str,
    widget_id: &str,
    surface_name: &str,
    target: WidgetTarget,
    game_key: Option<&str>,
    cx: &mut App,
) -> WidgetShown {
    let Some(service) = extensions_started(cx) else { return WidgetShown::Pending };
    let key = format!("{ext_id}|{widget_id}|{}", target_name(target));
    let widgets = store(cx);

    // A failed open is tried again after a while.
    let retry = matches!(widgets.read(cx).entries.get(&key), Some(Entry::Failed(at)) if at.elapsed() > RETRY_AFTER);
    if retry {
        widgets.update(cx, |w, _| {
            w.entries.remove(&key);
        });
    }
    // The surface may have been closed (its extension went away, or it
    // answered no frame at all): opened again at once when it had shown one,
    // else after a while (not on every draw).
    let alive = |cx: &App, id: ActiveSurfaceId| service.read(cx).surface(id).is_some();
    let stale = match widgets.read(cx).entries.get(&key) {
        Some(Entry::Open { surface, shown, .. }) if !alive(cx, *surface) => Some(*shown),
        _ => None,
    };
    if let Some(shown) = stale {
        widgets.update(cx, |w, _| {
            if shown {
                w.entries.remove(&key);
            } else {
                w.entries.insert(key.clone(), Entry::Failed(Instant::now()));
            }
        });
    }

    let known = widgets.read(cx).entries.get(&key).map(|e| match e {
        Entry::Open { surface, view, wanted, shown, .. } => Some((*surface, view.clone(), wanted.clone(), *shown)),
        Entry::Failed(_) => None,
    });
    match known {
        None => {
            let props = widget_props(target, game_key);
            let opened = service.update(cx, |s, cx| s.open_surface_with(ext_id, surface_name, props, false, true, cx));
            match opened {
                Ok(surface) => {
                    let view = cx.new(|cx| HuiSurfaceView::new_inline(surface, cx));
                    let game = game_key.map(str::to_owned);
                    widgets.update(cx, |w, _| {
                        w.entries.insert(key, Entry::Open { surface, view, game: game.clone(), wanted: game, follow: None, shown: false });
                    });
                }
                Err(e) => {
                    log::debug!("extension {ext_id}: widget {widget_id}: {e}");
                    widgets.update(cx, |w, _| {
                        w.entries.insert(key, Entry::Failed(Instant::now()));
                    });
                }
            }
            WidgetShown::Pending
        }
        Some(None) => WidgetShown::Pending,
        Some(Some((surface, view, wanted, shown))) => {
            if wanted.as_deref() != game_key {
                // The focus moved: follow once it rests.
                let (widgets_for_task, key_for_task) = (widgets.clone(), key.clone());
                let (service, new_game) = (service.clone(), game_key.map(str::to_owned));
                let task = cx.spawn(async move |cx| {
                    cx.background_executor().timer(FOCUS_REST).await;
                    let props = widget_props(target, new_game.as_deref());
                    service.update(cx, |s, cx| s.retarget_surface(surface, props, cx));
                    widgets_for_task.update(cx, |w, _| {
                        if let Some(Entry::Open { game, .. }) = w.entries.get_mut(&key_for_task) {
                            *game = new_game;
                        }
                    });
                });
                let new_wanted = game_key.map(str::to_owned);
                widgets.update(cx, |w, _| {
                    if let Some(Entry::Open { wanted, follow, .. }) = w.entries.get_mut(&key) {
                        *wanted = new_wanted;
                        *follow = Some(task);
                    }
                });
            }
            // `Some((empty, its title's actions))` once it has a frame.
            let frame = service.read(cx).surface(surface).and_then(|s| {
                s.surface.as_ref().map(|f| match f {
                    HuiSurface::Widget { body, actions } => (body.is_empty(), actions.clone()),
                    // Not a widget's frame: the inline view draws nothing of it.
                    _ => (true, Vec::new()),
                })
            });
            if frame.is_some() && !shown {
                widgets.update(cx, |w, _| {
                    if let Some(Entry::Open { shown, .. }) = w.entries.get_mut(&key) {
                        *shown = true;
                    }
                });
            }
            let busy = service.read(cx).surface(surface).is_some_and(|s| s.busy);
            match frame {
                None => WidgetShown::Pending,
                Some((true, _)) => WidgetShown::Empty,
                Some((false, actions)) => WidgetShown::Live {
                    body: view.into_any_element(),
                    actions: actions.iter().filter_map(|a| title_action(a, surface, busy, &service)).collect(),
                },
            }
        }
    }
}

/// A widget's title action: its icon, small, with its label as tooltip;
/// a click sends `{ action }` to the surface, as a button does (not while a
/// turn of it runs).
fn title_action(
    node: &heronite_ext::hui::HuiNode,
    surface: ActiveSurfaceId,
    busy: bool,
    service: &Entity<crate::services::extensions::ExtensionsService>,
) -> Option<AnyElement> {
    let heronite_ext::hui::HuiNode::Button { id, label, icon: Some(name), disabled, action, .. } = node else { return None };
    let enabled = !disabled && !busy;
    let (action, service) = (action.clone(), service.clone());
    Some(
        crate::ui::controls::icon_button(SharedString::from(id.clone()), super::ext_icon(name), 16., enabled)
            .tooltip(crate::ui::tooltip(label.clone()))
            .when(enabled, |d| {
                d.on_click(move |_, _, cx| {
                    service.update(cx, |s, cx| {
                        let _ = s.send_surface_msg(surface, json!({ "action": action }), cx);
                    });
                })
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use heronite_ext::manifest::WidgetTarget;
    use serde_json::json;

    use super::widget_props;

    #[test]
    fn props_name_the_place_and_the_game() {
        assert_eq!(widget_props(WidgetTarget::Focus, Some("g1")), json!({ "target": "focus", "gameKey": "g1" }));
        assert_eq!(widget_props(WidgetTarget::Shell, None), json!({ "target": "shell", "gameKey": null }));
    }
}
