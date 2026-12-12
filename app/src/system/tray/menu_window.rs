//! The tray's menu on Windows, drawn by Heronite instead of Windows: a
//! borderless pop-up in the app's colours and font, next to the pointer as
//! Windows' own tray menus open, with the games' pictures. The favourites
//! open in a second pop-up beside it. A click on a row, Esc, or a click
//! anywhere else closes it; the arrows, Enter and Esc work as in a Windows
//! menu.
//!
//! The tray's thread (`windows.rs`) gathers the rows and their pictures and
//! sends them as a [`TrayMenu`]; [`open`] shows them. When it cannot, or
//! when Windows keeps the keyboard from it (it could then never close on a
//! click elsewhere), the Windows menu opens instead.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::placement::{self, Rect};
use super::TrayCmd;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// Side of a game's picture, logical px.
pub const PICTURE: f32 = 20.;
const WIDTH: f32 = 264.;
const ROW: f32 = 32.;
const SEPARATOR: f32 = 9.;
const PAD: f32 = 5.;
const BORDER: f32 = 1.;
/// Between the menu and its submenu.
const GAP: f32 = 4.;
/// How long the pointer may cross other rows on its way to an open submenu
/// before the submenu closes.
const SUBMENU_GRACE: Duration = Duration::from_millis(300);
/// After a window lost the keyboard, how long to wait for the other one to
/// get it (a click from the menu on its submenu) before closing both.
const DEACTIVATION_GRACE: Duration = Duration::from_millis(60);
/// How long the menu may go without the keyboard after it opened before it
/// gives way to the Windows menu.
const FOREGROUND_WAIT: Duration = Duration::from_millis(500);

/// One menu, as the tray's thread gathered it: where it was asked for
/// (physical screen pixels) and its rows.
#[derive(Clone, PartialEq, Eq)]
pub struct TrayMenu {
    pub x: i32,
    pub y: i32,
    pub entries: Vec<Entry>,
}

impl std::fmt::Debug for TrayMenu {
    /// No pixels in the log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TrayMenu at ({}, {}), {} rows", self.x, self.y, self.entries.len())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Entry {
    /// A game: its picture (`None`: it has none on disk) before the title.
    Game {
        title: String,
        picture: Option<Picture>,
        cmd: TrayCmd,
    },
    Command {
        label: String,
        cmd: TrayCmd,
    },
    /// Opens `entries` beside the menu. Left out when it has none.
    Submenu {
        label: String,
        entries: Vec<Entry>,
    },
    Separator,
}

/// A picture as GPUI draws it: BGRA pixels.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture(pub image::RgbaImage);

/// A row as the menu draws it.
#[derive(Clone)]
enum Row {
    Item { label: SharedString, picture: Option<Arc<RenderImage>>, game: bool, cmd: TrayCmd },
    Submenu { label: SharedString, rows: Vec<Row> },
    Separator,
}

impl Row {
    fn height(&self) -> f32 {
        if matches!(self, Row::Separator) {
            SEPARATOR
        } else {
            ROW
        }
    }

    fn selectable(&self) -> bool {
        !matches!(self, Row::Separator)
    }
}

fn rows(entries: &[Entry]) -> Vec<Row> {
    let picture = |p: &Picture| Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(p.0.clone())]));
    entries
        .iter()
        .filter_map(|e| match e {
            Entry::Game { title, picture: p, cmd } => {
                Some(Row::Item { label: title.clone().into(), picture: p.as_ref().map(picture), game: true, cmd: cmd.clone() })
            }
            Entry::Command { label, cmd } => Some(Row::Item { label: label.clone().into(), picture: None, game: false, cmd: cmd.clone() }),
            Entry::Submenu { label, entries } => {
                let rows = rows(entries);
                (!rows.is_empty()).then(|| Row::Submenu { label: label.clone().into(), rows })
            }
            Entry::Separator => Some(Row::Separator),
        })
        .collect()
}

/// The menu's height for `rows`, logical px.
fn height(rows: &[Row]) -> f32 {
    2. * (BORDER + PAD) + rows.iter().map(Row::height).sum::<f32>()
}

/// Where row `i` starts, from the top of its menu, logical px.
fn row_top(rows: &[Row], i: usize) -> f32 {
    BORDER + PAD + rows[..i].iter().map(Row::height).sum::<f32>()
}

/// The next selectable row from `from`, `down` or up, wrapping around;
/// the first (or last) one without `from`.
fn step(rows: &[Row], from: Option<usize>, down: bool) -> Option<usize> {
    let n = rows.len();
    let start = match (from, down) {
        (Some(i), true) => i + 1,
        (Some(i), false) => i + n - 1,
        (None, true) => 0,
        (None, false) => n.checked_sub(1)?,
    };
    (0..n).map(|k| if down { (start + k) % n } else { (start + n - k) % n }).find(|&i| rows[i].selectable())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    Main,
    Sub,
}

/// The menu while it is open, shared by its two windows.
struct Menu {
    rows: Vec<Row>,
    /// The submenu shown, by its row in `rows`.
    open_sub: Option<usize>,
    /// The highlighted row of the menu and of the submenu.
    hot: Option<usize>,
    sub_hot: Option<usize>,
    /// The arrows move in the submenu.
    keys_in_sub: bool,
    /// Counts the submenu's openings and closings, so a late one is dropped.
    sub_gen: u64,
    work: Rect,
    scale: f32,
    display: Option<DisplayId>,
    /// The menu's window, physical px.
    rect: Rect,
    main: Option<AnyWindowHandle>,
    sub: Option<AnyWindowHandle>,
    /// One of its windows had the keyboard once.
    ever_active: bool,
    closed: bool,
}

/// The open menu, if any: a new one replaces it.
#[derive(Default)]
struct OpenMenu(Option<WeakEntity<Menu>>);

impl Global for OpenMenu {}

/// Shows `menu`. Fails when the screen cannot be read or the window cannot
/// open: the caller shows the Windows menu then. `native` shows it too when
/// the menu never gets the keyboard.
pub fn open(cx: &mut App, menu: &TrayMenu, native: Rc<dyn Fn(&mut App)>) -> anyhow::Result<()> {
    close_open_menu(cx);
    let rows = rows(&menu.entries);
    let area = heronite_platform::overlay_window::work_area_at(menu.x, menu.y)?;
    let work = Rect { left: area.left, top: area.top, right: area.right, bottom: area.bottom };
    let scale = area.scale.max(0.5);
    let (width, height) = (physical(WIDTH, scale), physical(height(&rows), scale).min(work.height()));
    let rect = placement::menu_at(menu.x, menu.y, width, height, work);
    let display = display_at(cx, rect, scale);
    let model = cx.new(|_| Menu {
        rows,
        open_sub: None,
        hot: None,
        sub_hot: None,
        keys_in_sub: false,
        sub_gen: 0,
        work,
        scale,
        display,
        rect,
        main: None,
        sub: None,
        ever_active: false,
        closed: false,
    });
    let handle = open_window(cx, model.clone(), Level::Main, rect, true)?;
    model.update(cx, |m, _| m.main = Some(handle));
    cx.set_global(OpenMenu(Some(model.downgrade())));
    let weak = model.downgrade();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FOREGROUND_WAIT).await;
        cx.update(|cx| {
            let Some(menu) = weak.upgrade() else { return };
            let m = menu.read(cx);
            if m.closed || m.ever_active {
                return;
            }
            log::warn!("tray menu: Windows did not give it the keyboard; the Windows menu instead");
            menu.update(cx, |m, cx| m.close(cx));
            native(cx);
        });
    })
    .detach();
    Ok(())
}

fn close_open_menu(cx: &mut App) {
    let open = cx.try_global::<OpenMenu>().and_then(|o| o.0.as_ref()).and_then(WeakEntity::upgrade);
    if let Some(menu) = open {
        menu.update(cx, |m, cx| m.close(cx));
    }
}

fn physical(logical: f32, scale: f32) -> i32 {
    (logical * scale).round() as i32
}

/// The screen `rect` (physical px, on a screen of `scale`) is on, as GPUI
/// names it: GPUI's coordinates are each screen's physical ones divided by
/// its scale.
fn display_at(cx: &App, rect: Rect, scale: f32) -> Option<DisplayId> {
    let x = (rect.left + rect.right) as f32 / 2. / scale;
    let y = (rect.top + rect.bottom) as f32 / 2. / scale;
    let centre = point(px(x), px(y));
    let displays = cx.displays();
    if let Some(d) = displays.iter().find(|d| d.bounds().contains(&centre)) {
        return Some(d.id());
    }
    let distance = |b: Bounds<Pixels>| {
        let c = b.center();
        (f32::from(c.x) - x).powi(2) + (f32::from(c.y) - y).powi(2)
    };
    displays.iter().min_by(|a, b| distance(a.bounds()).total_cmp(&distance(b.bounds()))).map(|d| d.id())
}

fn open_window(cx: &mut App, menu: Entity<Menu>, level: Level, rect: Rect, focus: bool) -> anyhow::Result<AnyWindowHandle> {
    let (scale, display) = {
        let m = menu.read(cx);
        (m.scale, m.display)
    };
    let logical = |v: i32| px(v as f32 / scale);
    let bounds = Bounds { origin: point(logical(rect.left), logical(rect.top)), size: size(logical(rect.width()), logical(rect.height())) };
    let options = WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("app.heronite.Heronite".into()),
        // The corners are the menu's own, rounded.
        window_background: WindowBackgroundAppearance::Transparent,
        // Over the others and out of the taskbar.
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        focus,
        ..Default::default()
    };
    let handle = cx.open_window(options, |window, cx| {
        window.set_window_title("Heronite - Tray menu");
        cx.new(|cx| Pane::new(menu, level, window, cx))
    })?;
    finish(cx, handle.into(), focus);
    Ok(handle.into())
}

/// No frame around the menu, and the keyboard for the menu (not the
/// submenu, which leaves it with the menu); once the borrows unwind, as both
/// send GPUI synchronous messages. See the quick launcher's `finish`.
fn finish(cx: &mut App, handle: AnyWindowHandle, focus: bool) {
    let Some(hwnd) = hwnd(cx, handle) else {
        log::warn!("tray menu: no Windows window handle, its frame stays");
        return;
    };
    cx.foreground_executor()
        .spawn(async move {
            if let Err(e) = heronite_platform::overlay_window::drop_frame(hwnd) {
                log::warn!("tray menu: could not take the frame off: {e}");
            }
            if focus {
                match heronite_platform::overlay_window::take_foreground(hwnd) {
                    Ok(true) => {}
                    Ok(false) => log::info!("tray menu: Windows kept the foreground elsewhere"),
                    Err(e) => log::warn!("tray menu: could not take the foreground: {e}"),
                }
            }
        })
        .detach();
}

/// The Windows handle of one of the menu's windows.
fn hwnd(cx: &mut App, handle: AnyWindowHandle) -> Option<std::num::NonZeroIsize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let hwnd = handle.update(cx, |_, window, _| match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(raw)) => Some(raw.hwnd),
        _ => None,
    });
    hwnd.ok().flatten()
}

fn remove(cx: &mut App, handle: AnyWindowHandle) {
    handle.update(cx, |_, window, _| window.remove_window()).ok();
}

/// Takes the submenu's window away. When it had the keyboard (a click on
/// it), Windows gives the keyboard to some window as it goes, not
/// necessarily the menu's: the menu takes it back, or closes, since without
/// it no click elsewhere could ever close it.
fn remove_submenu(cx: &mut App, menu: Entity<Menu>, handle: AnyWindowHandle) {
    let had_keyboard = is_active(cx, Some(handle));
    remove(cx, handle);
    if !had_keyboard {
        return;
    }
    let main = {
        let m = menu.read(cx);
        if m.closed {
            return;
        }
        m.main
    };
    let Some(hwnd) = main.and_then(|h| hwnd(cx, h)) else {
        menu.update(cx, |m, cx| m.close(cx));
        return;
    };
    // Once the borrows unwind: activating sends GPUI synchronous messages.
    cx.spawn(async move |cx| {
        let back = heronite_platform::overlay_window::take_foreground(hwnd)
            .inspect_err(|e| log::warn!("tray menu: could not take the keyboard back from the submenu: {e}"))
            .unwrap_or(false);
        if !back {
            log::info!("tray menu: the keyboard went elsewhere with the submenu; closing");
            cx.update(|cx| menu.update(cx, |m, cx| m.close(cx)));
        }
    })
    .detach();
}

fn is_active(cx: &mut App, handle: Option<AnyWindowHandle>) -> bool {
    handle.is_some_and(|h| h.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false))
}

impl Menu {
    fn level_rows(&self, level: Level) -> &[Row] {
        match (level, self.open_sub.map(|i| &self.rows[i])) {
            (Level::Main, _) => &self.rows,
            (Level::Sub, Some(Row::Submenu { rows, .. })) => rows,
            (Level::Sub, _) => &[],
        }
    }

    fn hot(&self, level: Level) -> Option<usize> {
        match level {
            Level::Main => self.hot,
            Level::Sub => self.sub_hot,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.sub_gen += 1;
        let windows = [self.sub.take(), self.main.take()];
        cx.defer(move |cx| {
            for handle in windows.into_iter().flatten() {
                remove(cx, handle);
            }
        });
    }

    /// The pointer is on row `i`.
    fn hover(&mut self, level: Level, i: usize, cx: &mut Context<Self>) {
        match level {
            Level::Main => {
                if self.hot == Some(i) && !self.keys_in_sub {
                    return;
                }
                self.hot = Some(i);
                self.keys_in_sub = false;
                if matches!(self.rows.get(i), Some(Row::Submenu { .. })) {
                    self.open_submenu(i, cx);
                } else if self.open_sub.is_some() {
                    // On its way to the submenu the pointer may cross a row.
                    let gen = self.sub_gen;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SUBMENU_GRACE).await;
                        this.update(cx, |m, cx| {
                            if m.sub_gen == gen && m.hot == Some(i) && !m.keys_in_sub {
                                m.close_submenu(cx);
                            }
                        })
                        .ok();
                    })
                    .detach();
                }
            }
            Level::Sub => {
                self.sub_hot = Some(i);
                self.keys_in_sub = true;
                if let Some(row) = self.open_sub {
                    self.hot = Some(row);
                }
            }
        }
        cx.notify();
    }

    fn open_submenu(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.open_sub == Some(i) {
            return;
        }
        self.close_submenu(cx);
        let Some(Row::Submenu { rows, .. }) = self.rows.get(i) else { return };
        let (width, height) = (physical(WIDTH, self.scale), physical(height(rows), self.scale).min(self.work.height()));
        let top = self.rect.top + physical(row_top(&self.rows, i), self.scale);
        let rect = placement::submenu_beside(
            self.rect,
            top,
            physical(BORDER + PAD, self.scale),
            physical(GAP, self.scale),
            width,
            height,
            self.work,
        );
        self.open_sub = Some(i);
        self.sub_gen += 1;
        let gen = self.sub_gen;
        let menu = cx.entity();
        cx.defer(move |cx| {
            if menu.read(cx).sub_gen != gen {
                return;
            }
            match open_window(cx, menu.clone(), Level::Sub, rect, false) {
                Ok(handle) if menu.read(cx).sub_gen == gen => menu.update(cx, |m, _| m.sub = Some(handle)),
                // Closed (or replaced) while it opened: it goes at once.
                Ok(handle) => remove(cx, handle),
                Err(e) => log::warn!("tray menu: the submenu did not open: {e:#}"),
            }
        });
        cx.notify();
    }

    fn close_submenu(&mut self, cx: &mut Context<Self>) {
        if self.open_sub.take().is_none() {
            return;
        }
        self.sub_gen += 1;
        self.sub_hot = None;
        self.keys_in_sub = false;
        if let Some(handle) = self.sub.take() {
            let menu = cx.entity();
            cx.defer(move |cx| remove_submenu(cx, menu, handle));
        }
        cx.notify();
    }

    /// A click (or Enter) on row `i`.
    fn pick(&mut self, level: Level, i: usize, cx: &mut Context<Self>) {
        match self.level_rows(level).get(i).cloned() {
            Some(Row::Item { cmd, .. }) => {
                self.close(cx);
                cx.defer(move |cx| crate::system::run_tray_cmd(cx, cmd));
            }
            Some(Row::Submenu { rows, .. }) if level == Level::Main => {
                self.hot = Some(i);
                self.open_submenu(i, cx);
                self.keys_in_sub = true;
                self.sub_hot = step(&rows, None, true);
                cx.notify();
            }
            _ => {}
        }
    }

    /// A key on either window (`from`); whether the menu took it. The
    /// submenu's window has the keyboard only after a click on it: its keys
    /// are the submenu's, as in a Windows menu.
    fn key(&mut self, from: Level, key: &str, cx: &mut Context<Self>) -> bool {
        if from == Level::Sub && self.open_sub.is_some() {
            self.keys_in_sub = true;
        }
        let level = if self.keys_in_sub && self.open_sub.is_some() { Level::Sub } else { Level::Main };
        match key {
            "escape" if level == Level::Sub => self.close_submenu(cx),
            "escape" => self.close(cx),
            "left" if level == Level::Sub => self.close_submenu(cx),
            "up" | "down" => {
                let next = step(self.level_rows(level), self.hot(level), key == "down");
                match level {
                    Level::Main => {
                        self.hot = next;
                        if next != self.open_sub {
                            self.close_submenu(cx);
                        }
                    }
                    Level::Sub => self.sub_hot = next,
                }
                cx.notify();
            }
            "right" if level == Level::Main => {
                if let Some(i) = self.hot.filter(|&i| matches!(self.rows.get(i), Some(Row::Submenu { .. }))) {
                    self.pick(Level::Main, i, cx);
                }
            }
            "enter" | "space" => {
                if let Some(i) = self.hot(level) {
                    self.pick(level, i, cx);
                }
            }
            _ => return false,
        }
        true
    }
}

/// The menu's own colour, fully opaque: nothing of the desktop shows
/// through a menu.
fn opaque(mut fill: Hsla) -> Hsla {
    fill.a = 1.;
    fill
}

/// Closes the menu when neither of its windows has the keyboard any more:
/// a click elsewhere.
fn close_if_left(menu: Entity<Menu>, cx: &mut App) {
    let (main, sub) = {
        let m = menu.read(cx);
        (m.main, m.sub)
    };
    if !is_active(cx, main) && !is_active(cx, sub) {
        menu.update(cx, |m, cx| m.close(cx));
    }
}

/// One of the menu's windows: the menu or its submenu.
struct Pane {
    menu: Entity<Menu>,
    level: Level,
    focus: FocusHandle,
    was_active: bool,
    _subs: Vec<Subscription>,
}

impl Pane {
    fn new(menu: Entity<Menu>, level: Level, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let subs = vec![
            cx.observe(&menu, |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.was_active = true;
                    this.menu.update(cx, |m, _| m.ever_active = true);
                } else if this.was_active {
                    let menu = this.menu.clone();
                    cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(DEACTIVATION_GRACE).await;
                        cx.update(|cx| close_if_left(menu, cx));
                    })
                    .detach();
                }
            }),
        ];
        Self { menu, level, focus, was_active: false, _subs: subs }
    }

    fn row(&self, i: usize, row: &Row, hot: bool, pictures: bool) -> AnyElement {
        let (label, picture, game, submenu) = match row {
            Row::Separator => {
                return div()
                    .h(px(SEPARATOR))
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .child(div().h(px(1.)).w_full().bg(theme::glass_border()))
                    .into_any_element();
            }
            Row::Item { label, picture, game, .. } => (label.clone(), picture.clone(), *game, false),
            Row::Submenu { label, .. } => (label.clone(), None, false, true),
        };
        let slot = div().flex_none().size(px(PICTURE)).rounded(px(4.)).overflow_hidden();
        let slot = match picture {
            Some(p) => slot.child(img(ImageSource::Render(p)).size_full().object_fit(ObjectFit::Cover)),
            // A game without a picture keeps its place, faintly.
            None if game => slot.bg(theme::card_fill()),
            None => slot,
        };
        let (menu, level) = (self.menu.clone(), self.level);
        let on_hover = {
            let menu = menu.clone();
            move |hovered: &bool, _: &mut Window, cx: &mut App| {
                if *hovered {
                    menu.update(cx, |m, cx| m.hover(level, i, cx));
                }
            }
        };
        div()
            .id(("tray-menu-row", i))
            .h(px(ROW))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(8.))
            .rounded(px(theme::radius(theme::R_ITEM)))
            .text_color(if hot { theme::text_bright() } else { theme::text_primary().into() })
            .when(hot, |d| d.bg(theme::menu_item_hover()))
            .cursor_pointer()
            .on_hover(on_hover)
            .on_click(move |_, _, cx| menu.update(cx, |m, cx| m.pick(level, i, cx)))
            .when(pictures, |d| d.child(slot))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(submenu, |d| d.child(icon(Icon::ChevronRight, px(18.), theme::text_muted())))
            .into_any_element()
    }
}

impl Render for Pane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = self.menu.read(cx);
        let rows = menu.level_rows(self.level).to_vec();
        let hot = menu.hot(self.level);
        // Labels line up when any row has a picture.
        let pictures = rows.iter().any(|r| matches!(r, Row::Item { game: true, .. }));
        let children: Vec<AnyElement> = rows.iter().enumerate().map(|(i, r)| self.row(i, r, hot == Some(i), pictures)).collect();
        div()
            .id("tray-menu")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let (key, level) = (ev.keystroke.key.clone(), this.level);
                if this.menu.update(cx, |m, cx| m.key(level, &key, cx)) {
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .font_family(theme::font_body())
            .text_size(px(14.))
            .bg(opaque(theme::glass_fill_solid()))
            .border_1()
            .border_color(theme::glass_border())
            .rounded(px(theme::radius(theme::R_MENU)))
            .p(px(PAD))
            .child(div().id("tray-menu-rows").size_full().flex().flex_col().overflow_y_scroll().children(children))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: `gpui_kit::*` would bring GPUI's own `test` attribute.
    use super::{height, row_top, rows, step, Entry, TrayCmd, BORDER, PAD, ROW, SEPARATOR};

    fn item(label: &str) -> Entry {
        Entry::Command { label: label.into(), cmd: TrayCmd::Show }
    }

    #[test]
    fn rows_leave_out_empty_submenus() {
        let entries = vec![item("a"), Entry::Separator, Entry::Submenu { label: "Favourites".into(), entries: Vec::new() }, item("b")];
        assert_eq!(rows(&entries).len(), 3);
    }

    #[test]
    fn heights_and_row_places() {
        let r = rows(&[item("a"), Entry::Separator, item("b")]);
        assert_eq!(height(&r), 2. * (BORDER + PAD) + 2. * ROW + SEPARATOR);
        assert_eq!(row_top(&r, 2), BORDER + PAD + ROW + SEPARATOR);
    }

    #[test]
    fn the_arrows_skip_separators_and_wrap() {
        let r = rows(&[item("a"), Entry::Separator, item("b")]);
        assert_eq!(step(&r, None, true), Some(0));
        assert_eq!(step(&r, None, false), Some(2));
        assert_eq!(step(&r, Some(0), true), Some(2));
        assert_eq!(step(&r, Some(2), true), Some(0));
        assert_eq!(step(&r, Some(0), false), Some(2));
        assert_eq!(step(&[], None, true), None);
    }
}
