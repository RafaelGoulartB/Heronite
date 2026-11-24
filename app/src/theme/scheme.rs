//! Light or dark (Settings → Appearance → Theme). System follows the
//! desktop's style, which GPUI reads from the XDG settings portal
//! (`org.freedesktop.appearance color-scheme`). Console mode, the in-game
//! overlay and Statistics stay dark whatever the setting: their colours are
//! made for a dark room and dark art.
//!
//! Like the appearance, the scheme is a process-wide value every token reads
//! without a `cx`. The root view of each window says at the start of its
//! render whether that window is dark only ([`set_dark_only`]): GPUI draws
//! one window at a time on the UI thread, and the root renders first, so
//! every token read while a window draws sees its own value.
//!
//! A desktop theme ([`super::pack`]) draws over all of this while one is
//! active and the window is not dark only; [`drawn_as_theme`] draws a
//! picture in a theme of its own (a preview).

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui_kit::WindowAppearance;
use heronite_data::appearance::{Palette, Theme};
use heronite_themes::ResolvedTheme;

static SYSTEM_LIGHT: AtomicBool = AtomicBool::new(false);
static DARK_ONLY: AtomicBool = AtomicBool::new(false);

/// What [`drawn_as`] or [`drawn_as_theme`] forces while `f` builds.
struct Forced {
    scheme: Scheme,
    /// `None`: the active desktop theme; `Some(None)`: the app's own look
    /// (no desktop theme); `Some(Some(t))`: `t`.
    theme: Option<Option<Arc<ResolvedTheme>>>,
}

thread_local! {
    /// The innermost forcing last; empty while nothing is forced. Per
    /// thread: the UI thread builds every window's elements.
    static FORCED: RefCell<Vec<Forced>> = const { RefCell::new(Vec::new()) };
    /// Nesting depth of [`FORCED`]: 0 on the hot render path so token reads
    /// never borrow `FORCED`.
    static FORCED_DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Pops the forcing it pushed, even when `f` panics.
struct PopOnDrop;

impl Drop for PopOnDrop {
    fn drop(&mut self) {
        FORCED.with(|f| {
            f.borrow_mut().pop();
        });
        FORCED_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

fn forced<R>(forced: Forced, f: impl FnOnce() -> R) -> R {
    FORCED.with(|s| s.borrow_mut().push(forced));
    FORCED_DEPTH.with(|d| d.set(d.get() + 1));
    let _pop = PopOnDrop;
    f()
}

pub(super) fn has_forced() -> bool {
    FORCED_DEPTH.with(Cell::get) > 0
}

fn forced_scheme() -> Option<Scheme> {
    if !has_forced() {
        return None;
    }
    FORCED.with(|s| s.borrow().last().map(|f| f.scheme))
}

/// The colours a window or a picture is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Dark,
    Light,
    /// The user's own colours (Settings → Appearance → Theme → Custom).
    Custom,
}

/// The desktop's style, as the window reports it. True when it changed.
pub fn set_system_appearance(a: WindowAppearance) -> bool {
    let light = matches!(a, WindowAppearance::Light | WindowAppearance::VibrantLight);
    SYSTEM_LIGHT.swap(light, Ordering::Relaxed) != light
}

/// The window being drawn stays dark (console mode, the overlay, Statistics).
pub fn set_dark_only(on: bool) {
    DARK_ONLY.store(on, Ordering::Relaxed);
}

/// Builds `f`'s elements as `scheme` draws them: a picture of a screen in
/// another theme, or of one that stays dark. The colours are read while
/// building, so the elements keep them; nothing in `f` may read one later
/// (a canvas's paint).
/// The active desktop theme, if any, draws it too. Calls nest.
pub fn drawn_as<R>(scheme: Scheme, f: impl FnOnce() -> R) -> R {
    forced(Forced { scheme, theme: None }, f)
}

/// [`drawn_as`] in the desktop theme `theme` (`None`: the app's own look,
/// whatever theme is active), even in a window that stays dark: a live
/// preview of a theme. The same rule holds: the colours are read while
/// building. Calls nest.
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn drawn_as_theme<R>(theme: Option<Arc<ResolvedTheme>>, scheme: Scheme, f: impl FnOnce() -> R) -> R {
    forced(Forced { scheme, theme: Some(theme) }, f)
}

/// Runs `f` with a reference to the desktop theme the current drawing is in
/// (zero `Arc` clones on the hot render path).
pub(super) fn with_drawn_theme<R>(f: impl FnOnce(Option<&ResolvedTheme>) -> R) -> R {
    if !has_forced() {
        if DARK_ONLY.load(Ordering::Relaxed) {
            return f(None);
        }
        return super::pack::with_active(f);
    }
    let forced = FORCED.with(|s| s.borrow().iter().rev().find_map(|x| x.theme.clone()));
    match forced {
        Some(theme) => f(theme.as_deref()),
        None if DARK_ONLY.load(Ordering::Relaxed) => f(None),
        None => super::pack::with_active(f),
    }
}

/// Whether the window is dark-only (and nothing is forced).
pub(super) fn is_dark_only() -> bool {
    DARK_ONLY.load(Ordering::Relaxed)
}

/// Whether a desktop theme draws the current drawing, without cloning `Arc`.
pub(super) fn drawn_in_theme() -> bool {
    if !has_forced() {
        return !DARK_ONLY.load(Ordering::Relaxed) && super::pack::has_active();
    }
    let forced = FORCED.with(|s| s.borrow().iter().rev().find_map(|f| f.theme.as_ref().map(Option::is_some)));
    match forced {
        Some(on) => on,
        None if DARK_ONLY.load(Ordering::Relaxed) => false,
        None => super::pack::has_active(),
    }
}

/// The desktop's style is light.
pub fn system_is_light() -> bool {
    SYSTEM_LIGHT.load(Ordering::Relaxed)
}

/// `t` resolved: light or not (System: the desktop's style).
pub fn theme_light(t: Theme) -> bool {
    match t {
        Theme::Dark => false,
        Theme::Light => true,
        Theme::System => system_is_light(),
        Theme::Custom => super::appearance().custom.light,
    }
}

/// The theme the user picked, resolved. The window being drawn may still be
/// dark only; tokens read [`is_light`].
pub fn theme_is_light() -> bool {
    theme_light(super::appearance().theme)
}

/// The scheme being drawn.
pub fn scheme() -> Scheme {
    if let Some(s) = forced_scheme() {
        return s;
    }
    if DARK_ONLY.load(Ordering::Relaxed) {
        return Scheme::Dark;
    }
    match super::appearance().theme {
        Theme::Custom => Scheme::Custom,
        Theme::Light => Scheme::Light,
        Theme::Dark => Scheme::Dark,
        Theme::System => {
            if system_is_light() {
                Scheme::Light
            } else {
                Scheme::Dark
            }
        }
    }
}

/// The custom colours while they are what is being drawn; the tokens take
/// them over their own values. A desktop theme drawing replaces them.
pub fn custom_palette() -> Option<Palette> {
    (scheme() == Scheme::Custom && !drawn_in_theme()).then(|| super::appearance().custom)
}

/// Is the interface being drawn light? A desktop theme's scheme says, while
/// one draws.
pub fn is_light() -> bool {
    if let Some(light) = super::pack::active_theme_is_light() {
        return light;
    }
    match scheme() {
        Scheme::Dark => false,
        Scheme::Light => true,
        Scheme::Custom => super::appearance().custom.light,
    }
}
