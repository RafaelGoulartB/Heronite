use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::search::{self, Pick};
use super::{Section, SettingsPage};
use crate::dialogs::settings_panel::logic::default_sections;

pub(super) type ItemBounds = Rc<RefCell<Vec<Option<Bounds<Pixels>>>>>;

const MARGIN: f32 = 12.;

impl SettingsPage {
    /// The list's items in drawing order: every section (under Game defaults,
    /// while it is shown, its categories), or the results
    /// (each section, then the settings found in it).
    pub(super) fn nav_items(&self) -> Vec<Pick> {
        if self.nav_query.is_empty() {
            let categories = |s: Section| {
                let open = s == Section::GameDefaults && self.defaults_listed();
                open.then(default_sections).into_iter().flatten().copied().map(Pick::Defaults)
            };
            let sections = Section::listed().flat_map(|(_, items)| items);
            return sections.flat_map(|s| std::iter::once(Pick::Section(s)).chain(categories(s))).collect();
        }
        search::search(&self.nav_query)
            .into_iter()
            .flat_map(|h| std::iter::once(Pick::Section(h.section)).chain(h.settings.into_iter().map(move |s| Pick::Setting(h.section, s))))
            .collect()
    }

    /// The section list has the keyboard (not the search field).
    pub fn nav_has_keyboard(&self, window: &Window) -> bool {
        self.nav_focus.is_focused(window)
    }

    /// The item the cursor is on while the list has the keyboard, and it is
    /// what is used: a click needs no ring around what it picked.
    pub(super) fn nav_cursor_shown(&self, window: &Window) -> Option<usize> {
        let keyboard = self.nav_focus.is_focused(window) && window.last_input_was_keyboard();
        self.nav_cursor.filter(|_| keyboard).and_then(|c| row_of(&self.nav_items(), c))
    }

    /// ↓ in the search: the keyboard on the list, on the current section (or
    /// the first result).
    pub(super) fn nav_enter_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.nav_items();
        if items.is_empty() {
            return;
        }
        let ix = if self.nav_query.is_empty() { items.iter().position(|p| *p == self.shown_pick()).unwrap_or(0) } else { 0 };
        self.nav_cursor = Some(items[ix]);
        window.focus(&self.nav_focus, cx);
        self.nav_reveal(ix);
        cx.notify();
    }

    /// A click on an item: the cursor (and the keyboard) on it.
    pub(super) fn nav_clicked(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_cursor = Some(pick);
        window.focus(&self.nav_focus, cx);
        self.pick(pick, window, cx);
    }

    /// The search field with the keyboard again; `typed` is added to its text.
    fn nav_back_to_search(&mut self, typed: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_cursor = None;
        self.nav_scroll.set_offset(point(px(0.), px(0.)));
        match typed {
            Some(typed) => {
                let text = format!("{}{typed}", self.nav_search.read(cx).value());
                self.nav_search.update(cx, |s, cx| {
                    s.set_value(text.clone(), window, cx);
                    s.focus(window, cx);
                });
                self.nav_query = text.trim().to_string();
            }
            None => self.focus_search(window, cx),
        }
        cx.notify();
    }

    /// The list's keys while it has the keyboard (the search field has its own).
    pub(super) fn nav_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.nav_focus.is_focused(window) {
            return;
        }
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return;
        }
        let items = self.nav_items();
        let last = items.len().saturating_sub(1);
        let cursor = self.nav_cursor.and_then(|c| row_of(&items, c));
        let to = match ks.key.as_str() {
            "left" | "right" if self.nav_query.is_empty() && self.nav_cursor == Some(self.shown_pick()) => {
                if self.step_topic(ks.key == "right", window, cx) {
                    cx.stop_propagation();
                }
                return;
            }
            "down" => Some(cursor.map_or(0, |c| (c + 1).min(last))),
            "up" => match cursor {
                None | Some(0) => {
                    cx.stop_propagation();
                    self.nav_back_to_search(None, window, cx);
                    return;
                }
                Some(c) => Some(c - 1),
            },
            "home" => Some(0),
            "end" => Some(last),
            "enter" | "space" => {
                if let Some(&pick) = cursor.and_then(|c| items.get(c)) {
                    cx.stop_propagation();
                    self.pick(pick, window, cx);
                }
                return;
            }
            _ => {
                // A letter or `/`: back to the search, as on the Collection's list.
                let Some(text) = ks.key_char.as_deref().filter(|t| t.chars().count() == 1) else { return };
                let c = text.chars().next().unwrap_or(' ');
                if c == '/' {
                    cx.stop_propagation();
                    self.nav_back_to_search(None, window, cx);
                } else if c.is_alphanumeric() {
                    cx.stop_propagation();
                    self.nav_back_to_search(Some(text), window, cx);
                }
                return;
            }
        };
        let Some(to) = to.filter(|_| !items.is_empty()) else { return };
        cx.stop_propagation();
        self.nav_cursor = Some(items[to]);
        self.nav_reveal(to);
        cx.notify();
    }

    /// Scrolls the list so item `ix` is in view (its bounds from the last frame).
    pub(super) fn nav_reveal(&self, ix: usize) {
        let Some(item) = self.nav_bounds.borrow().get(ix).copied().flatten() else { return };
        let scroll = if self.compact && !self.nav_open { &self.rail_scroll } else { &self.nav_scroll };
        let view = scroll.bounds();
        let offset = f32::from(scroll.offset().y);
        let max = f32::from(scroll.max_offset().y).max(0.);
        let above = f32::from(view.top() - item.top()) + MARGIN;
        let below = f32::from(item.bottom() - view.bottom()) + MARGIN;
        let y = if above > 0. {
            offset + above
        } else if below > 0. {
            offset - below
        } else {
            return;
        };
        scroll.set_offset(point(px(0.), px(y.clamp(-max, 0.))));
    }
}

/// The row `cursor` is in now; a category of Game defaults folded away, and a
/// section without an item of its own, have the one they are under.
fn row_of(items: &[Pick], cursor: Pick) -> Option<usize> {
    let row = |pick: Pick| items.iter().position(|p| *p == pick);
    row(cursor).or_else(|| match cursor {
        Pick::Defaults(_) => row(Pick::Section(Section::GameDefaults)),
        // One of the sections that share an item of the list.
        Pick::Section(s) => row(Pick::Section(s.home())),
        _ => None,
    })
}

/// An invisible layer over item `ix` that records where it is drawn, with
/// the keyboard cursor's ring when it is on it.
pub(super) fn item_layer(bounds: &ItemBounds, ix: usize, cursor: bool, radius: Pixels) -> AnyElement {
    let bounds = bounds.clone();
    div()
        .absolute()
        .inset_0()
        .rounded(radius)
        .when(cursor, |d| d.border_1().border_color(crate::theme::accent_alpha(0.6)))
        .child(
            canvas(
                move |b, _, _| {
                    let mut all = bounds.borrow_mut();
                    if all.len() <= ix {
                        all.resize(ix + 1, None);
                    }
                    all[ix] = Some(b);
                },
                |_, _, _, _| {},
            )
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{default_sections, row_of, Pick, Section};

    #[test]
    fn the_cursor_stays_on_its_row_when_the_categories_above_it_fold() {
        let categories = default_sections().iter().copied().map(Pick::Defaults).collect::<Vec<_>>();
        let sections = [Section::Launchers, Section::GameDefaults, Section::Storage, Section::Achievements].map(Pick::Section);
        let folded = sections.to_vec();
        let mut open = folded.clone();
        open.splice(2..2, categories.iter().copied());

        let clicked = Pick::Section(Section::Storage);
        assert_eq!(row_of(&open, clicked), Some(2 + categories.len()));
        assert_eq!(row_of(&folded, clicked), Some(2));
        // On a category: its own row, then the section it folded into.
        assert_eq!(row_of(&open, categories[1]), Some(3));
        assert_eq!(row_of(&folded, categories[1]), Some(1));
        assert_eq!(row_of(&folded, Pick::Section(Section::General)), None);
        assert_eq!(row_of(&folded, Pick::Section(Section::Integrations)), Some(0));
    }
}
