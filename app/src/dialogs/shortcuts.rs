use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::DialogEvent;
use crate::collection::GroupFold;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{caption, card_box, kbd};
use crate::ui::dialog::{dialog_scrolled, DialogProps};

struct Line {
    what: SharedString,
    keys: Vec<SharedString>,
    separator: &'static str,
}

fn line(what: &'static str, keys: &[&'static str]) -> Line {
    Line { what: what.into(), keys: keys.iter().map(|k| SharedString::from(*k)).collect(), separator: "/" }
}

fn sequence(what: &'static str, keys: &[&'static str]) -> Line {
    Line { separator: "›", ..line(what, keys) }
}

fn groups() -> [(&'static str, Vec<Line>); 5] {
    [
        (
            tr!("Anywhere"),
            vec![
                line(tr!("Command palette: pages, actions and games"), &["Ctrl K"]),
                line(tr!("Settings"), &["Ctrl ,"]),
                line(tr!("Add a game"), &["Ctrl N"]),
                if heronite_platform::supported(heronite_platform::Feature::Wine) {
                    line(tr!("Collection, Downloads, Wine Manager, Stores and apps, Emulators, Statistics"), &["Ctrl 1…6"])
                } else {
                    // No Wine Manager (Windows): Ctrl 3 does nothing.
                    line(tr!("Collection, Downloads, Stores and apps, Emulators, Statistics"), &["Ctrl 1", "Ctrl 2", "Ctrl 4…6"])
                },
                line(tr!("Refresh the libraries"), &["F5"]),
                line(tr!("Fullscreen"), &["F11"]),
                line(tr!("Zoom in or out"), &["Ctrl +", "Ctrl −"]),
                line(tr!("Zoom back to the system's"), &["Ctrl 0"]),
                line(tr!("Close a menu or dialog, then the page"), &["Esc"]),
                line(tr!("This list"), &["?"]),
            ],
        ),
        (
            tr!("Collection"),
            vec![
                line(tr!("Search"), &["/", "Ctrl F"]),
                sequence(tr!("Switch view"), &["Ctrl L", "← →", "Enter"]),
                sequence(tr!("List columns"), &["Ctrl L", "Tab", "Enter"]),
                line(tr!("Start a search by typing"), &["A–Z"]),
                line(tr!("Select a list column"), &["Ctrl ← →"]),
                line(tr!("Sort by the selected column"), &["Ctrl Enter"]),
                line(tr!("Resize the selected column"), &["Ctrl Shift ← →"]),
                line(tr!("Reset column width"), &["Ctrl Backspace"]),
                line(tr!("Move between games"), &["↑ ↓ ← →", "Home", "End", "PgUp", "PgDn"]),
                line(GroupFold::CollapseAll.name(), &[GroupFold::CollapseAll.shortcut()]),
                line(GroupFold::ExpandAll.name(), &[GroupFold::ExpandAll.shortcut()]),
                line(tr!("Play or install the game"), &["Enter"]),
                line(tr!("Select or unselect the game"), &["Space"]),
                line(tr!("Select every game up to here"), &["Shift ↑ ↓ ← →"]),
                line(tr!("Select every game shown"), &["Ctrl A"]),
                line(tr!("Edit the game, or the selected games"), &["F3"]),
                line(tr!("Undo the last change to selected games"), &["Ctrl Z"]),
            ],
        ),
        (
            tr!("In a search field"),
            vec![
                line(tr!("To the results"), &["↓"]),
                line(tr!("Back to the search (from the first result)"), &["↑"]),
                line(tr!("Play or install the game"), &["Enter"]),
                line(tr!("Empty it, then leave it"), &["Esc"]),
            ],
        ),
        (
            tr!("Command palette"),
            vec![
                line(tr!("Move"), &["↑ ↓", "PgUp", "PgDn"]),
                line(tr!("Run the selected entry"), &["Enter"]),
                line(tr!("A game's actions"), &["→"]),
                line(tr!("Pages, actions or games only"), &["Tab"]),
            ],
        ),
        (
            tr!("Settings"),
            vec![
                line(tr!("Search the settings"), &["Ctrl F"]),
                line(tr!("Move in the sections and results"), &["↑ ↓", "Home", "End"]),
                line(tr!("Open the section or setting"), &["Enter", "Space"]),
            ],
        ),
    ]
}

pub struct ShortcutsDialog {
    scroll: ScrollHandle,
    /// The running extensions' shortcuts (what, key), listed last.
    ext: Vec<(String, String)>,
}

impl EventEmitter<DialogEvent> for ShortcutsDialog {}

impl ShortcutsDialog {
    /// `ext`: the shortcuts of the running extensions' commands, each as
    /// (the command and its extension, the key).
    pub fn new(ext: Vec<(String, String)>) -> Self {
        Self { scroll: ScrollHandle::new(), ext }
    }
}

fn group(title: &'static str, lines: Vec<Line>) -> Div {
    let mut col = div().flex().flex_col().child(caption(title));
    let mut card = card_box();
    for (i, l) in lines.into_iter().enumerate() {
        let mut keys = div().flex().flex_none().flex_wrap().justify_end().items_center().gap(px(5.)).max_w(px(190.));
        for (j, k) in l.keys.into_iter().enumerate() {
            if j > 0 {
                keys = keys.child(div().text_size(px(11.)).text_color(theme::text_dim()).child(l.separator));
            }
            keys = keys.child(kbd(k));
        }
        card = card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(14.))
                .py(px(8.))
                .when(i > 0, |d| d.border_t_1().border_color(theme::row_separator()))
                .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_primary()).child(l.what))
                .child(keys),
        );
    }
    col = col.child(card);
    col
}

impl Render for ShortcutsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Two columns: Anywhere and the palette on the left, the Collection's,
        // Settings' and the extensions' keys on the right.
        let [anywhere, collection, field, palette, settings] = groups();
        let left =
            div().flex().flex_col().flex_1().min_w_0().gap(px(4.)).child(group(anywhere.0, anywhere.1)).child(group(palette.0, palette.1));
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .child(group(collection.0, collection.1))
            .child(group(field.0, field.1))
            .child(group(settings.0, settings.1))
            .when(!self.ext.is_empty(), |d| {
                let lines = self
                    .ext
                    .iter()
                    .map(|(what, key)| Line { what: what.clone().into(), keys: vec![key.clone().into()], separator: "/" })
                    .collect();
                d.child(group(tr!("Extensions"), lines))
            });
        let body = div().flex().items_start().gap(px(18.)).child(left).child(right);
        // The scroll's size is known after a first layout.
        if self.scroll.bounds().size.height <= px(0.) {
            let view = cx.entity_id();
            cx.defer(move |cx| cx.notify(view));
        }
        let entity = cx.entity().downgrade();
        let height = (f32::from(crate::ui::content_size(window).height) * 0.82).min(720.);
        dialog_scrolled(
            DialogProps::new(
                "shortcuts",
                Icon::Keyboard,
                tr!("Keyboard shortcuts"),
                960f32.min(f32::from(crate::ui::content_size(window).width) * 0.92),
            )
            .height(height),
            &self.scroll,
            body.into_any_element(),
            None,
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use heronite_ext::keybinding::{is_key, reserved, Chord};

    use super::groups;

    /// The shortcuts an extension could ask for that a key of the dialog
    /// stands for: `Ctrl 1…6` is six, `Ctrl ,` and `F5` none.
    fn bindable(key: &str) -> Vec<String> {
        let mut words: Vec<&str> = key.split(' ').collect();
        let Some(last) = words.pop() else { return Vec::new() };
        let mods: Vec<String> = words.iter().map(|w| w.to_ascii_lowercase()).collect();
        if !mods.iter().any(|m| m == "ctrl" || m == "alt") {
            return Vec::new();
        }
        let keys: Vec<String> = match last.split_once('\u{2026}').map(|(a, b)| (a.parse::<u8>(), b.parse::<u8>())) {
            Some((Ok(a), Ok(b))) => (a..=b).map(|n| n.to_string()).collect(),
            _ => vec![last.to_lowercase()],
        };
        keys.into_iter()
            .filter(|k| is_key(k))
            .map(|k| {
                let text = format!("{}+{k}", mods.join("+"));
                Chord::parse(&text).unwrap_or_else(|e| panic!("{key}: {e}")).text()
            })
            .collect()
    }

    #[test]
    fn every_shortcut_the_dialog_lists_with_ctrl_or_alt_is_refused_to_extensions() {
        let mut seen = Vec::new();
        for (_, lines) in groups() {
            for line in lines {
                for key in &line.keys {
                    for chord in bindable(key) {
                        assert!(reserved(&chord).is_some(), "{chord} ({}) is not in heronite_ext::keybinding::RESERVED", line.what);
                        seen.push(chord);
                    }
                }
            }
        }
        for key in ["ctrl+k", "ctrl+l", "ctrl+n", "ctrl+1", "ctrl+6", "ctrl+0", "ctrl+f", "ctrl+a", "ctrl+z"] {
            assert!(seen.iter().any(|s| s == key), "{key} was not read from the dialog");
        }
    }
}
