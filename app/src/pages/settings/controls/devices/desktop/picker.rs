//! What a button sends, chosen among the emulated controller's buttons, the
//! keyboard's keys and the mouse's.
use super::*;
use crate::pages::settings::controls::{styled_glyph, table};
use heronite_data::console_theme::Glyphs;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::pages::settings::controls::devices) enum Kind {
    #[default]
    Controller,
    Keyboard,
    Mouse,
}

const POP_W: f32 = 460.;

/// As they are on a keyboard.
const KEYBOARD: &[&[&str]] = &[
    &["Esc", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"],
    &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "Backspace"],
    &["Tab", "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
    &["A", "S", "D", "F", "G", "H", "J", "K", "L", "Enter"],
    &["LeftShift", "Z", "X", "C", "V", "B", "N", "M", "Up"],
    &["LeftCtrl", "LeftAlt", "Space", "Left", "Down", "Right"],
];

/// A click on the drawing.
pub(in crate::pages::settings::controls) fn pick(
    d: &mut SettingsPage,
    selected: Part,
    window: &mut Window,
    cx: &mut Context<SettingsPage>,
) {
    let s = &d.controls.devices;
    if s.test.is_some() {
        return;
    }
    if let Some(code) = s.sources().into_iter().find(|code| part(code) == selected) {
        open(d, code, window, cx);
    }
}

pub(super) fn open(d: &mut SettingsPage, code: &'static str, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let s = &mut d.controls.devices;
    if s.test.is_some() {
        return;
    }
    s.menu = "";
    show(s, code);
    table::open_edit(d, table::Edit::Button(code), window, cx);
}

/// The tab with what `code` sends now.
fn show(s: &mut State, code: &str) {
    s.page = match s.draft.buttons.get(code) {
        Some(dst) if dst.starts_with("Key") => Kind::Keyboard,
        Some(dst) if dst.starts_with("Mouse") => Kind::Mouse,
        _ => Kind::Controller,
    };
}

fn choose(d: &mut SettingsPage, code: &'static str, dst: &str, cx: &mut Context<SettingsPage>) {
    d.controls.devices.bind(code, dst);
    table::close_edit(d, cx);
}

/// A key pressed while the keyboard's keys are shown is the one chosen.
pub(in crate::pages::settings::controls) fn typed(d: &mut SettingsPage, key: &str, cx: &mut Context<SettingsPage>) -> bool {
    let Some(table::Edit::Button(code)) = d.controls.edit else { return false };
    if d.controls.devices.page != Kind::Keyboard {
        return false;
    }
    let Some(key) = input::KEYS.iter().find(|k| k.eq_ignore_ascii_case(key)) else { return false };
    choose(d, code, &format!("Key{key}"), cx);
    true
}

fn choice(id: String, on: bool) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .justify_center()
        .h(px(32.))
        .min_w(px(33.))
        .px(px(7.))
        .rounded(px(8.))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(theme::text_primary())
        .whitespace_nowrap()
        .when(on, |c| c.bg(theme::accent_tint()).border_color(theme::accent()))
        .when(!on, |c| c.bg(theme::ink_a(0.05)).border_color(theme::ink_a(0.10)).hover(|c| c.border_color(theme::accent_alpha(0.6))))
}

pub(super) fn popover(d: &SettingsPage, code: &'static str, cx: &mut Context<SettingsPage>) -> Div {
    let s = &d.controls.devices;
    let bound = s.draft.buttons.get(code).cloned();
    let now = bound.clone().unwrap_or_else(|| code.to_owned());
    let output = s.output();
    let kind = s.page;
    let option = |dst: String, content: AnyElement, cx: &mut Context<SettingsPage>| {
        choice(format!("input-to-{dst}"), now == dst).child(content).on_click(cx.listener(move |d, _, _, cx| choose(d, code, &dst, cx)))
    };
    let wrap = || div().flex().flex_wrap().gap(px(5.));
    let body = match kind {
        Kind::Controller => {
            let style = family(&output);
            wrap().children(s.targets().into_iter().map(|k| option(k.into(), styled_glyph(input::label(k), style).into_any_element(), cx)))
        }
        Kind::Keyboard => div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .children(KEYBOARD.iter().map(|keys| {
                div().flex().gap(px(4.)).children(keys.iter().map(|k| {
                    let cap = option(format!("Key{k}"), key(k).to_owned().into_any_element(), cx).px(px(4.)).min_w(px(27.));
                    cap.flex_grow(if *k == "Space" { 6. } else { 1. })
                }))
            }))
            .child(meta_text(tr!("Click a key or press it."))),
        Kind::Mouse => {
            wrap().children(input::MOUSE.iter().map(|b| option(format!("Mouse{b}"), mouse(b).into_any_element(), cx).px(px(12.))))
        }
    };
    let view = cx.entity();
    let kinds = [(Kind::Controller, tr!("Controller")), (Kind::Keyboard, tr!("Keyboard")), (Kind::Mouse, tr!("Mouse"))];
    let head = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(styled_glyph(input::label(code), Glyphs::Xbox))
        .child(crate::ui::heading::popover_title(tr!("Sends")).flex_1())
        .when(bound.is_some(), |row| {
            row.child(button_sm("input-to-itself", Ghost, tr!("Reset")).on_click(cx.listener(move |d, _, _, cx| choose(d, code, "", cx))))
        });
    let mut panel = crate::ui::dropdown::menu_panel(POP_W).w(px(POP_W)).p(px(14.)).gap(px(12.)).child(head);
    if code.starts_with("DPad") {
        let arrows = ["DPadUp", "DPadDown", "DPadLeft", "DPadRight"].map(|c| (c, input::label(c)));
        let view = view.clone();
        panel = panel.child(tabs("input-arrow", &arrows, code, move |code, _, cx| {
            view.update(cx, |d, cx| {
                show(&mut d.controls.devices, code);
                d.controls.edit = Some(table::Edit::Button(code));
                cx.notify();
            });
        }));
    }
    panel
        .child(tabs("input-kind", &kinds, kind, move |kind, _, cx| {
            view.update(cx, |d, cx| {
                d.controls.devices.page = kind;
                cx.notify();
            });
        }))
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::{input, KEYBOARD};

    #[test]
    fn every_key_has_a_place() {
        let mut shown: Vec<_> = KEYBOARD.concat();
        let mut keys = input::KEYS.to_vec();
        shown.sort();
        keys.sort();
        assert_eq!(shown, keys);
    }
}
