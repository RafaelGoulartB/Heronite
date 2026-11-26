//! `HERONITE_DEBUG_DESKTOP=theme:classic-client,focus,next,move:0.3:0.4,wheel:-3,...`:
//! a scripted run of the desktop Collection, so the cost of its views and
//! desktop themes can be measured (the Wayland window logs its frame times,
//! `HERONITE_FRAME_STATS_SECS`) on a hidden workspace, without a mouse.
//!
//! Steps, each 400 ms after the last (`wait:<ms>` adds to the next one):
//! `theme:<id>` / `theme:none`, `grid`, `focus`, `next` (the next game in
//! the list), `move:<x>:<y>`, `click:<x>:<y>` (fractions of the window),
//! `wheel:<lines>` (positive = up), `press:<x>:<y>`, `dragto:<x>:<y>` and
//! `release:<x>:<y>` (the left button held: a drag), `mark:<text>` (a line
//! in the log) and `quit`.

use std::time::Duration;

use gpui_kit::*;

use super::CollectionView;
use crate::console::pointer;

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Theme(Option<String>),
    Grid(bool),
    Next,
    Pointer(pointer::Step),
    /// The left button: pressed (`Some(true)`), moved while held (`None`) or
    /// let go (`Some(false)`) at a point.
    Button(Option<bool>, f32, f32),
    Mark(String),
    Quit,
}

fn parse(text: &str) -> Vec<(Duration, Step)> {
    let mut out = Vec::new();
    let mut extra = Duration::ZERO;
    for raw in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let parts: Vec<&str> = raw.split(':').collect();
        let num = |i: usize| parts.get(i).and_then(|n| n.parse::<f32>().ok());
        let step = match (parts[0], parts.len()) {
            ("wait", _) => {
                extra += Duration::from_millis(num(1).unwrap_or(0.) as u64);
                continue;
            }
            ("theme", 2) => Step::Theme(Some(parts[1].to_owned()).filter(|id| id != "none")),
            ("grid", _) => Step::Grid(true),
            ("focus", _) => Step::Grid(false),
            ("next", _) => Step::Next,
            ("mark", _) => Step::Mark(raw.trim_start_matches("mark:").to_owned()),
            ("quit", _) => Step::Quit,
            ("press" | "dragto" | "release", 3) => match (num(1), num(2)) {
                (Some(x), Some(y)) => Step::Button(
                    match parts[0] {
                        "press" => Some(true),
                        "release" => Some(false),
                        _ => None,
                    },
                    x,
                    y,
                ),
                _ => continue,
            },
            ("move" | "click" | "wheel", _) => match pointer::parse_script(raw).first() {
                Some((_, p)) => Step::Pointer(*p),
                None => continue,
            },
            _ => {
                log::warn!("HERONITE_DEBUG_DESKTOP: unknown step {raw:?}");
                continue;
            }
        };
        out.push((Duration::from_millis(400) + extra, step));
        extra = Duration::ZERO;
    }
    out
}

impl CollectionView {
    /// Starts `HERONITE_DEBUG_DESKTOP` once the library is on screen.
    pub(super) fn desktop_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.desktop_script_started || self.lib.is_none() {
            return;
        }
        self.desktop_script_started = true;
        let Some(text) = crate::env::value("HERONITE_DEBUG_DESKTOP") else { return };
        let steps = parse(&text);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            for (wait, step) in steps {
                cx.background_executor().timer(wait).await;
                // The mouse goes to the window as the system sends it: its
                // listeners update this view, which must not be held then.
                let played = match step {
                    Step::Pointer(p) => {
                        log::info!("desktop script: {p:?}");
                        cx.update(|window, cx| pointer::play(p, window, cx))
                    }
                    Step::Button(state, x, y) => {
                        log::info!("desktop script: button {state:?} at {x}, {y}");
                        cx.update(|window, cx| button(state, x, y, window, cx))
                    }
                    step => this.update_in(cx, |this, window, cx| this.play_desktop_step(step, window, cx)),
                };
                if played.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn play_desktop_step(&mut self, step: Step, _window: &mut Window, cx: &mut Context<Self>) {
        log::info!("desktop script: {step:?}");
        match step {
            Step::Theme(id) => crate::services::themes(cx).update(cx, |s, cx| s.activate_theme(id, cx)),
            Step::Grid(on) => self.set_grid_view(on, cx),
            Step::Next => {
                let keys: Vec<SharedString> = self.groups.iter().flat_map(|g| g.cards.iter().map(|c| c.key.clone())).collect();
                let at = self.selected.as_ref().and_then(|s| keys.iter().position(|k| k == s));
                if let Some(key) = at.map_or(keys.first(), |i| keys.get((i + 1) % keys.len().max(1))).cloned() {
                    self.select(key, false);
                }
            }
            Step::Pointer(_) | Step::Button(..) | Step::Mark(_) => {}
            Step::Quit => cx.quit(),
        }
        cx.notify();
    }
}

/// The left button pressed, moved while held, or let go at `x`, `y`
/// (fractions of the window), as the system would send it.
fn button(state: Option<bool>, x: f32, y: f32, window: &mut Window, cx: &mut App) {
    let area = crate::ui::content_bounds(window);
    let position = area.origin + point(area.size.width * x, area.size.height * y);
    let (modifiers, button) = (Modifiers::default(), MouseButton::Left);
    let ev = match state {
        Some(true) => PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }),
        Some(false) => PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }),
        None => PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: Some(button), modifiers }),
    };
    window.dispatch_event(ev, cx);
}

#[cfg(test)]
mod tests {
    use super::{parse, Step};
    use std::time::Duration;

    #[test]
    fn a_script_reads_its_steps_and_waits() {
        let steps = parse("theme:classic-client,wait:1000,focus,next,theme:none,move:0.5:0.25,wheel:-2,mark:focus page,bogus,quit");
        let kinds: Vec<&Step> = steps.iter().map(|(_, s)| s).collect();
        assert_eq!(kinds[0], &Step::Theme(Some("classic-client".into())));
        assert_eq!(kinds[1], &Step::Grid(false));
        assert_eq!(steps[1].0, Duration::from_millis(1400), "the wait goes to the next step");
        assert_eq!(kinds[3], &Step::Theme(None));
        assert!(matches!(kinds[4], Step::Pointer(_)));
        assert_eq!(kinds[6], &Step::Mark("focus page".into()));
        assert_eq!(kinds.last(), Some(&&Step::Quit));
        assert_eq!(steps.len(), 8, "an unknown step is skipped");
    }
}
