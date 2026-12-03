//! Console mode: a controller-first TV interface. It is an extra mode: the
//! desktop UI does not change. While it is on, the Collection draws the
//! console shell (`collection/console/`) and every
//! page / dialog renders its console layout (`render_console`) and takes
//! [`Pad`] presses through [`PadTarget`].
//!
//! Building blocks: [`kit`] (look), [`list`] (focusable rows with values
//! changed by ◀ ▶), [`osk`] (on-screen keyboard), [`browser`] (folder /
//! file picker), [`input`] (controller thread + keyboard mapping),
//! [`pointer`] (the mouse, as presses).

pub mod browser;
pub mod ext_settings;
pub mod ext_surface;
pub mod input;
pub mod kit;
pub mod layers;
pub mod list;
pub mod look;
pub mod motion;
pub mod number;
pub mod osk;
pub mod picker;
pub mod pointer;
pub mod registry;
pub mod sheet;
pub mod sound;
pub mod spatial;
pub mod startup;
pub mod summon;
pub mod theme_rows;
pub mod themes;

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether console mode is on (process-wide, like the appearance).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::Relaxed);
}

/// One controller press (or its keyboard equivalent).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Pad {
    Up,
    Down,
    Left,
    Right,
    /// Confirm (south button).
    A,
    /// Back (east button).
    B,
    X,
    Y,
    LB,
    RB,
    LT,
    RT,
    /// Menu (opens the sidebar).
    Start,
    Select,
    /// Right stick: scroll long text.
    ScrollUp,
    ScrollDown,
    /// Right stick ← →: the overlay's media row goes to another player.
    ScrollLeft,
    ScrollRight,
}

impl Pad {
    /// Which way the press goes along a list: 1 for → ↓ RB RT and the stick
    /// down, -1 for ← ↑ LB LT and the stick up, 0 for any other.
    pub fn dir(self) -> isize {
        match self {
            Pad::Right | Pad::Down | Pad::RB | Pad::RT | Pad::ScrollDown => 1,
            Pad::Left | Pad::Up | Pad::LB | Pad::LT | Pad::ScrollUp => -1,
            _ => 0,
        }
    }
}

/// Button glyph in the hint bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    A,
    B,
    X,
    Y,
    LB,
    RB,
    /// "LB RB" pair.
    Bumpers,
    LT,
    Start,
    /// "◀ ▶".
    LeftRight,
    /// "◀" alone.
    Left,
    /// "▶" alone.
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub btn: Btn,
    pub label: SharedString,
    /// A small muted second line under the label (what else the button
    /// leads to), when a screen wants one.
    pub sub: Option<SharedString>,
}

pub fn hint(btn: Btn, label: impl Into<SharedString>) -> Hint {
    Hint { btn, label: label.into(), sub: None }
}

impl Hint {
    /// With `text` as a small second line under the label.
    pub fn sub(mut self, text: impl Into<SharedString>) -> Self {
        self.sub = Some(text.into());
        self
    }
}

/// A view that takes controller presses in console mode.
pub trait PadTarget: Sized + 'static {
    /// Handles `pad`; `false` lets the shell use it (B on a top screen
    /// opens the menu, ...).
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool;
    /// Button hints for the footer.
    fn hints(&self, cx: &App) -> Vec<Hint>;
}

type PadFn = Rc<dyn Fn(Pad, &mut Window, &mut App) -> bool>;
type HintsFn = Rc<dyn Fn(&App) -> Vec<Hint>>;

/// Type-erased handle on a [`PadTarget`] entity, for hosts that keep views
/// as `AnyView` (pages, dialogs, overlays).
#[derive(Clone)]
pub struct PadHook {
    pad: PadFn,
    hints: HintsFn,
}

impl PadHook {
    pub fn new<V: PadTarget>(view: &Entity<V>) -> Self {
        let (a, b) = (view.downgrade(), view.downgrade());
        Self {
            pad: Rc::new(move |pad, window, cx| a.update(cx, |v, cx| v.on_pad(pad, window, cx)).unwrap_or(false)),
            hints: Rc::new(move |cx| b.upgrade().map(|v| v.read(cx).hints(cx)).unwrap_or_default()),
        }
    }

    pub fn pad(&self, pad: Pad, window: &mut Window, cx: &mut App) -> bool {
        (self.pad)(pad, window, cx)
    }

    pub fn hints(&self, cx: &App) -> Vec<Hint> {
        (self.hints)(cx)
    }
}

/// An overlay entity (keyboard, picker, confirm sheet) with its pad hook.
#[derive(Clone)]
pub struct Overlay {
    pub view: AnyView,
    pub hook: PadHook,
}

impl Overlay {
    pub fn new<V: PadTarget + Render>(view: &Entity<V>) -> Self {
        Self { view: view.clone().into(), hook: PadHook::new(view) }
    }
}

/// An overlay owned by a page or dialog (its own sheets, keyboard,
/// picker): drawn on top of the owner's console layout, gets the presses
/// first.
#[derive(Default)]
pub struct Layer {
    overlay: Option<Overlay>,
    sub: Option<Subscription>,
}

impl Layer {
    pub fn open<V: PadTarget + Render>(&mut self, view: &Entity<V>, sub: Subscription) {
        self.overlay = Some(Overlay::new(view));
        self.sub = Some(sub);
    }

    pub fn close(&mut self) {
        self.overlay = None;
        self.sub = None;
    }

    pub fn is_open(&self) -> bool {
        self.overlay.is_some()
    }

    /// `true` when the layer took `pad` (B on an overlay that ignores it
    /// closes the layer).
    pub fn pad(&mut self, pad: Pad, window: &mut Window, cx: &mut App) -> bool {
        let Some(o) = self.overlay.clone() else { return false };
        if !o.hook.pad(pad, window, cx) && pad == Pad::B {
            self.close();
        }
        true
    }

    pub fn hints(&self, cx: &App) -> Option<Vec<Hint>> {
        self.overlay.as_ref().map(|o| o.hook.hints(cx))
    }

    /// The overlay to draw over the owner (nothing under it takes clicks).
    pub fn view(&self) -> Option<AnyElement> {
        self.overlay.as_ref().map(|o| div().absolute().inset_0().occlude().child(o.view.clone()).into_any_element())
    }
}
