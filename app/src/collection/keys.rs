use gpui_kit::base::input::{Enter, Escape, MoveDown};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::vm::{GroupFold, ListItem};
use super::CollectionView;

/// Rows a Page Up / Down moves when the list has not been laid out yet.
const PAGE_ROWS: i32 = 4;

/// A move of the list's keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Nav {
    /// Cards across (wrapping to the next row) and rows down.
    Step(i32, i32),
    First,
    Last,
    PageUp,
    PageDown,
}

fn nav_of(key: &str) -> Option<Nav> {
    Some(match key {
        "left" => Nav::Step(-1, 0),
        "right" => Nav::Step(1, 0),
        "up" => Nav::Step(0, -1),
        "down" => Nav::Step(0, 1),
        "home" => Nav::First,
        "end" => Nav::Last,
        "pageup" => Nav::PageUp,
        "pagedown" => Nav::PageDown,
        _ => return None,
    })
}

fn group_shortcut(ks: &Keystroke) -> Option<GroupFold> {
    if ks.modifiers != Modifiers::control() {
        return None;
    }
    match ks.key.as_str() {
        "up" => Some(GroupFold::CollapseAll),
        "down" => Some(GroupFold::ExpandAll),
        _ => None,
    }
}

fn search_char(ks: &Keystroke) -> Option<&str> {
    let m = &ks.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let text = ks.key_char.as_deref()?;
    let mut chars = text.chars();
    let c = chars.next()?;
    (chars.next().is_none() && c.is_alphanumeric()).then_some(text)
}

impl CollectionView {
    pub(super) fn list_free(&self) -> bool {
        self.page == crate::pages::Page::Collection
            && !crate::console::active()
            && self.dialog.is_none()
            && self.context_menu.is_none()
            && self.open_menu.is_none()
            && !self.palette_open()
            && !self.shots.is_open()
    }

    pub(super) fn search_focused(&self, window: &Window, cx: &App) -> bool {
        self.search_input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(super) fn focus_search(&mut self, text: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.table.clear_cursor();
        self.facts.titles.open = None;
        self.search_input.update(cx, |s, cx| {
            match text {
                Some(text) => s.set_value(text.to_string(), window, cx),
                None => s.select_all(window, cx),
            }
            s.focus(window, cx);
        });
        if let Some(text) = text {
            self.set_search(text.to_string());
        }
    }

    /// `set_value` sends no change event: the list follows by hand.
    fn set_search(&mut self, text: String) {
        if self.search != text {
            self.search = text;
            self.refresh_groups();
            self.scroll_list_to_top();
        }
    }

    pub(super) fn shortcuts_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        if ks.key_char.as_deref() != Some("?") || m.control || m.alt || m.platform {
            return false;
        }
        if self.keys_taken() || self.typing(window, cx) {
            return false;
        }
        cx.stop_propagation();
        self.open_shortcuts(cx);
        true
    }

    /// Console mode is on, or a dialog, a menu, the palette or the
    /// screenshot viewer is up: the keys are theirs.
    pub(super) fn keys_taken(&self) -> bool {
        crate::console::active()
            || self.dialog.is_some()
            || self.context_menu.is_some()
            || self.open_menu.is_some()
            || self.palette_open()
            || self.shots.is_open()
    }

    /// A field (the search, a page's or a dialog's) has the keyboard;
    /// Settings' list of sections does not count.
    pub(super) fn typing(&self, window: &Window, cx: &App) -> bool {
        !self.focus_handle.is_focused(window) && window.focused(cx).is_some() && !self.settings_nav_focused(window, cx)
    }

    /// The keyboard shortcuts dialog (`?`, the palette), with the running
    /// extensions' shortcuts last.
    pub(super) fn open_shortcuts(&mut self, cx: &mut Context<Self>) {
        let ext: Vec<(String, String)> =
            super::ext_keys::current().iter().map(|b| (format!("{} \u{b7} {}", b.label, b.ext_name), b.key_label())).collect();
        self.open_dialog(cx.new(|_| crate::dialogs::shortcuts::ShortcutsDialog::new(ext)), cx);
        cx.notify();
    }

    pub(super) fn search_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let ctrl_f = ks.key == "f" && (m.control || m.platform) && !m.alt && !m.shift;
        let free = !crate::console::active() && self.dialog.is_none() && !self.palette_open() && !self.shots.is_open();
        if ctrl_f && free && !self.page_modal(cx) && self.settings_search(window, cx) {
            return true;
        }
        if !(free && self.page == crate::pages::Page::Collection) {
            return false;
        }
        if ctrl_f {
            self.context_menu = None;
            self.open_menu = None;
            self.focus_search(None, window, cx);
            return true;
        }
        // The other keys are the list's: a field elsewhere keeps its typing.
        if !self.list_free() || !self.focus_handle.is_focused(window) {
            return false;
        }
        if ks.key_char.as_deref() == Some("/") && !m.control && !m.alt && !m.platform {
            self.focus_search(None, window, cx);
            return true;
        }
        let Some(text) = search_char(ks) else { return false };
        let text = text.to_string();
        self.focus_search(Some(&text), window, cx);
        true
    }

    pub(super) fn search_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        let page_field = self.page != crate::pages::Page::Collection
            && self.dialog.is_none()
            && !self.palette_open()
            && !self.page_modal(cx)
            && !self.focus_handle.is_focused(window);
        if page_field {
            cx.stop_propagation();
            // The Settings search empties first; any field is then left.
            if !self.settings_search_escape(window, cx) {
                window.focus(&self.focus_handle, cx);
            }
            cx.notify();
            return;
        }
        if !self.search_focused(window, cx) {
            cx.propagate();
            return;
        }
        cx.stop_propagation();
        if self.search.is_empty() {
            window.focus(&self.focus_handle, cx);
        } else {
            self.search_input.update(cx, |s, cx| s.set_value("", window, cx));
            self.set_search(String::new());
            self.reveal_selected();
        }
        cx.notify();
    }

    /// ↓ in the search field: the first result, with the keyboard on the list.
    pub(super) fn search_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_focused(window, cx) {
            cx.propagate();
            return;
        }
        cx.stop_propagation();
        if let Some(first) = self.shown_keys().into_iter().next() {
            self.select(first, true);
            self.reveal_selected();
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn search_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_focused(window, cx) {
            cx.propagate();
            return;
        }
        cx.stop_propagation();
        let shown = self.shown_keys();
        let target = self.selected.clone().filter(|k| shown.contains(k)).or_else(|| shown.into_iter().next());
        let Some(key) = target else { return };
        self.select(key.clone(), true);
        self.reveal_selected();
        window.focus(&self.focus_handle, cx);
        self.enter_primary(&key, window, cx);
        cx.notify();
    }

    pub(super) fn list_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.list_free() || !self.focus_handle.is_focused(window) {
            return false;
        }
        if let Some(action) = group_shortcut(&ev.keystroke) {
            if !self.has_group_headers() || self.sel.pop.is_some() {
                return false;
            }
            self.fold_groups(action, cx);
            return true;
        }
        let m = &ev.keystroke.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return false;
        }
        let key = ev.keystroke.key.as_str();
        if key == "space" && !m.shift {
            let Some(sel) = self.selected.clone().filter(|k| self.shown_keys().contains(k)) else { return false };
            self.toggle_selected(sel);
            return true;
        }
        let Some(nav) = nav_of(key) else { return false };
        let from = self.selected.clone();
        let Some(to) = self.nav_target(nav) else {
            // ↑ on the first row: back to the search, as ↓ came from it.
            let on_list = from.as_ref().is_some_and(|k| self.shown_keys().contains(k));
            if nav == Nav::Step(0, -1) && !m.shift && on_list {
                self.focus_search(None, window, cx);
            }
            return true;
        };
        if m.shift {
            self.extend_selection(from, to.clone());
        }
        self.select(to, true);
        self.reveal_selected();
        true
    }

    fn nav_target(&self, nav: Nav) -> Option<SharedString> {
        match nav {
            Nav::Step(dx, dy) => self.grid_neighbour(dx, dy),
            Nav::First => self.shown_keys().into_iter().next(),
            Nav::Last => self.shown_keys().pop(),
            Nav::PageUp => self.grid_neighbour(0, -self.page_rows()),
            Nav::PageDown => self.grid_neighbour(0, self.page_rows()),
        }
    }

    /// Card rows that fit in the list's viewport (at least one).
    fn page_rows(&self) -> i32 {
        let viewport = self.visible_list_height();
        let row = self.items.iter().enumerate().find_map(|(ix, it)| match it {
            ListItem::Row { .. } => self.list_state.bounds_for_item(ix).map(|b| f32::from(b.size.height)),
            _ => None,
        });
        match row {
            Some(row) if row > 0. && viewport > 0. => ((viewport / row).floor() as i32).max(1),
            _ => PAGE_ROWS,
        }
    }

    fn extend_selection(&mut self, from: Option<SharedString>, to: SharedString) {
        let order = self.shown_keys();
        let anchor = self.sel.anchor.clone().filter(|a| order.contains(a)).or(from).unwrap_or_else(|| to.clone());
        let at = |k: &SharedString| order.iter().position(|o| o == k);
        let (Some(a), Some(b)) = (at(&anchor), at(&to)) else { return };
        let range: Vec<SharedString> = order[a.min(b)..=a.max(b)].to_vec();
        let previous = std::mem::take(&mut self.sel.shift_range);
        let mut keys: Vec<SharedString> = self.sel.keys.iter().filter(|k| !previous.contains(k)).cloned().collect();
        keys.extend(range.iter().cloned());
        self.set_selection(keys);
        self.sel.anchor = Some(anchor);
        self.sel.shift_range = range;
    }
}

#[cfg(test)]
mod tests {
    use super::{group_shortcut, nav_of, search_char, GroupFold, Nav};
    use gpui_kit::{Keystroke, Modifiers};

    fn ks(key: &str, ch: Option<&str>, modifiers: Modifiers) -> Keystroke {
        Keystroke { key: key.into(), key_char: ch.map(Into::into), modifiers }
    }

    #[test]
    fn only_ctrl_and_a_vertical_arrow_fold_groups() {
        let ctrl = Modifiers::control();
        assert_eq!(group_shortcut(&ks("up", None, ctrl)), Some(GroupFold::CollapseAll));
        assert_eq!(group_shortcut(&ks("down", None, ctrl)), Some(GroupFold::ExpandAll));
        assert_eq!(group_shortcut(&ks("right", None, ctrl)), None);
        for m in [Modifiers::default(), Modifiers::shift(), Modifiers { shift: true, ..ctrl }, Modifiers { alt: true, ..ctrl }] {
            for arrow in ["up", "down"] {
                assert_eq!(group_shortcut(&ks(arrow, None, m)), None);
            }
        }
    }

    #[test]
    fn letters_and_digits_start_a_search_shortcuts_space_and_punctuation_do_not() {
        let plain = Modifiers::default();
        for (key, ch, modifiers, want) in [
            ("a", Some("a"), plain, Some("a")),
            ("a", Some("A"), Modifiers::shift(), Some("A")),
            ("7", Some("7"), plain, Some("7")),
            ("c", Some("ç"), plain, Some("ç")),
            ("a", Some("a"), Modifiers::control(), None),
            ("space", Some(" "), plain, None),
            ("/", Some("/"), plain, None),
            ("f5", None, plain, None),
        ] {
            assert_eq!(search_char(&ks(key, ch, modifiers)), want, "{key}");
        }
    }

    #[test]
    fn list_moves() {
        assert_eq!(nav_of("down"), Some(Nav::Step(0, 1)));
        assert_eq!(nav_of("home"), Some(Nav::First));
        assert_eq!(nav_of("pagedown"), Some(Nav::PageDown));
        assert_eq!(nav_of("enter"), None);
    }
}
