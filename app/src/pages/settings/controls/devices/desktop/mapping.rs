//! What games see and what every button sends: the drawing is the editor.
use super::*;
use crate::pages::settings::controls::{styled_glyph, table};
use crate::ui::controls::{icon_button_sm, inline_switch};
use heronite_data::console_theme::Glyphs;

fn shortcuts(s: &State, compact: bool, cx: &mut Context<SettingsPage>) -> Div {
    let hint = tr!("Turn off a shortcut to restore the previous bindings.");
    let row = || line().gap_x(px(if compact { 12. } else { 20. })).gap_y(px(2.));
    let switch = |key: Shortcut| {
        let (label, tip) = match key {
            Shortcut::Wasd => ("L → WASD".to_owned(), key.label()),
            Shortcut::Pointer => (format!("R → {}", tr!("Mouse")), key.label()),
            _ => (key.label(), hint.to_owned()),
        };
        let on = key.enabled(&s.draft);
        inline_switch(key.id(), on, label)
            .py(px(4.))
            .when(on, |row| row.text_color(theme::text_primary()))
            .tooltip(crate::ui::tooltip(tip))
            .on_click(cx.listener(move |d, _, _, cx| {
                let s = &mut d.controls.devices;
                s.shortcut(key, !key.enabled(&s.draft));
                cx.notify();
            }))
    };
    // Wrap the two stick controls together when translated labels need more space.
    row()
        .child(row().child(switch(Shortcut::Swap)).child(switch(Shortcut::Keyboard)))
        .child(row().child(switch(Shortcut::Wasd)).child(switch(Shortcut::Pointer)))
}

fn drawn(code: &str) -> bool {
    !code.contains("Paddle") && !code.ends_with("Top")
}

/// The name games give to `code`, when it is not the one drawn beside it.
fn itself(code: &str, output: &str) -> String {
    Some(sent(code, output)).filter(|name| *name != sent(code, COMMON_OUTPUT)).unwrap_or_default()
}

/// What `code` sends in the draft, and whether that was chosen.
fn sends(s: &State, code: &str, output: &str) -> (String, bool) {
    let bound = s.draft.buttons.get(code);
    let text = bound.map_or_else(|| itself(code, output), |dst| sent(dst, output));
    // A stick moves something besides its click.
    let moves = match code {
        "LeftStick" if s.draft.wasd => Some("WASD"),
        "RightStick" if s.draft.pointer => Some(tr!("Mouse")),
        _ => None,
    };
    match (moves, bound) {
        (Some(moves), Some(_)) => (format!("{moves}  ·  {text}"), true),
        (Some(moves), None) => (moves.to_owned(), true),
        (None, bound) => (text, bound.is_some()),
    }
}

const DPAD: [&str; 4] = ["DPadUp", "DPadDown", "DPadLeft", "DPadRight"];

fn callouts(s: &State, codes: &[&str], output: &str) -> Vec<pad::Callout> {
    let mut lines: Vec<_> = codes
        .iter()
        .filter(|code| drawn(code) && !DPAD.contains(code))
        .map(|code| {
            let (text, changed) = sends(s, code, output);
            pad::callout(part(code), input::label(code), text).editable(changed)
        })
        .collect();
    if codes.iter().any(|c| DPAD.contains(c)) {
        let changed: Vec<_> = DPAD
            .iter()
            .filter(|c| s.draft.buttons.contains_key(**c))
            .map(|c| format!("{} {}", input::label(c), sends(s, c, output).0))
            .collect();
        let text = if changed.is_empty() { String::new() } else { changed.join("  ·  ") };
        lines.push(pad::callout(Part::DPad, tr!("D-pad"), text).editable(!changed.is_empty()));
    }
    lines
}

/// What a game gets from `code` now, and whether it is in use.
fn reads(code: &str, reading: &Reading, output: &str) -> (String, bool) {
    let held = reading.pressed.contains(&code);
    let [lx, ly, rx, ry, lt, rt] = reading.axes;
    match code {
        "LeftStick" => (format!("{lx}, {ly}"), held || lx.abs().max(ly.abs()) > 15),
        "RightStick" => (format!("{rx}, {ry}"), held || rx.abs().max(ry.abs()) > 15),
        "LeftTrigger" => (format!("{lt}%"), held || lt > 5),
        "RightTrigger" => (format!("{rt}%"), held || rt > 5),
        _ => (itself(code, output), held),
    }
}

fn live(codes: &[&str], reading: &Reading, output: &str) -> Vec<pad::Callout> {
    let mut lines: Vec<_> = codes
        .iter()
        .filter(|code| drawn(code) && !DPAD.contains(code))
        .map(|code| {
            let (text, on) = reads(code, reading, output);
            pad::callout(part(code), input::label(code), text).live(on)
        })
        .collect();
    let arrows: Vec<_> = DPAD.iter().filter(|c| reading.pressed.contains(c)).map(|c| input::label(c)).collect();
    lines.push(pad::callout(Part::DPad, tr!("D-pad"), arrows.join(" ")).live(!arrows.is_empty()));
    lines
}

/// A button as a chip that opens its picker: the back ones, and all of them where the drawing does not fit.
fn chip(d: &SettingsPage, code: &'static str, output: &str, cx: &mut Context<SettingsPage>) -> AnyElement {
    let s = &d.controls.devices;
    let open = d.controls.edit == Some(table::Edit::Button(code));
    let testing = s.test.is_some();
    let (held, (text, changed)) = match &s.test {
        Some(reading) => {
            let (text, on) = reads(code, reading, output);
            (on, (text, on))
        }
        None => (false, sends(s, code, output)),
    };
    let chip = div()
        .id(SharedString::from(format!("input-chip-{code}")))
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(34.))
        .px(px(8.))
        .rounded(px(10.))
        .border_1()
        .cursor_pointer()
        .bg(if changed || open || held { theme::accent_tint() } else { theme::ink_a(0.04) })
        .border_color(if open || held { Hsla::from(theme::accent()) } else { theme::ink_a(0.10) })
        .hover(|c| c.border_color(theme::accent_alpha(0.55)))
        .child(styled_glyph(input::label(code), Glyphs::Xbox))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(if changed { theme::text_primary() } else { theme::text_muted() })
                .child(text),
        )
        .when(!testing, |c| c.child(icon(Icon::ExpandMore, px(14.), theme::text_muted())))
        .on_click(cx.listener(move |d, _, window, cx| picker::open(d, code, window, cx)));
    let popover = open.then(|| picker::popover(d, code, cx));
    div().w(px(150.)).flex_grow(1.).max_w(px(230.)).child(table::with_popover(d, chip, popover, cx)).into_any_element()
}

fn game_select(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let s = &d.controls.devices;
    let title = if s.scope.is_empty() {
        tr!("All games").into()
    } else {
        let game = d.storage.library().and_then(|lib| lib.games.iter().find(|g| g.key == s.scope).map(|g| g.title.clone()));
        game.unwrap_or_else(|| s.scope.clone())
    };
    let options = || {
        let option = |g: Game| SelectOption {
            selected: g.key == s.scope,
            note: if g.pending { Some(tr!("Unsaved changes").into()) } else { Some(g.store.into()) },
            dot: g.own.then(theme::accent),
            label: g.title.into(),
            ..Default::default()
        };
        games(d).into_iter().map(option).collect()
    };
    select(d, "input-game", tr!("Profile"), title, options, true, cx, |d, i, _| {
        if let Some(game) = games(d).into_iter().nth(i) {
            d.controls.devices.switch_game(game.key);
        }
    })
}

pub(super) fn card(d: &SettingsPage, window: &Window, cx: &mut Context<SettingsPage>) -> Div {
    let s = &d.controls.devices;
    let output = s.output();
    let testing = s.test.is_some();
    let codes = s.sources();
    let show_pad = crate::pages::settings::room(window) >= pad::MIN_W + 36.;
    let emulated = output_select(d, s.output_options(), &s.draft.output, cx, |s, id| {
        s.draft.output = id;
        s.edited();
    });
    let mut scope = line().child(meta_text(s.scope_hint()).flex_1().min_w(px(194.)));
    if !s.scope.is_empty() && s.profile(&s.scope).is_some() {
        scope = match &s.confirm {
            Some(Action::Remove) => scope
                .child(help_text(tr!("Remove this game's profile?")))
                .child(button_sm("input-keep-profile", Ghost, tr!("Cancel")).on_click(cx.listener(|d, _, _, cx| {
                    d.controls.devices.confirm = None;
                    cx.notify();
                })))
                .child(
                    button_sm("input-remove-yes", Danger, tr!("Remove")).on_click(cx.listener(|d, _, _, cx| run(d, Action::Remove, cx))),
                ),
            _ => scope.child(button_sm("input-remove", Ghost, tr!("Remove profile")).on_click(cx.listener(|d, _, _, cx| {
                d.controls.devices.confirm = Some(Action::Remove);
                cx.notify();
            }))),
        };
    }
    let hint = if testing {
        tr!("Press the controller's buttons: they light up here as games receive them.")
    } else {
        tr!("Click a button to choose what it sends.")
    };
    let head = line()
        .border_t_1()
        .border_color(theme::row_separator())
        .pt(px(12.))
        .child(div().flex_1().min_w(px(200.)).child(title(tr!("Buttons"))).child(meta_text(hint)))
        .when(!testing && s.has_mappings(), |row| {
            row.child(icon_button_sm(
                "input-clear",
                Ghost,
                Icon::Undo,
                tr!("Reset mappings"),
                true,
                cx.listener(|d, _, _, cx| {
                    d.controls.devices.reset_mappings();
                    cx.notify();
                }),
            ))
        })
        .child(
            button_sm("input-test", if testing { Primary } else { Glass }, if testing { tr!("Stop") } else { tr!("Test buttons") })
                .on_click(cx.listener(|d, _, _, cx| {
                    d.controls.edit = None;
                    test(d, cx);
                })),
        );
    let mut card = section().child(line().items_start().gap(px(12.)).child(game_select(d, cx)).child(emulated)).child(scope).child(head);
    if !testing {
        card = card.child(shortcuts(s, !show_pad, cx));
    }
    if show_pad {
        let lines = match &s.test {
            Some(reading) => live(&codes, reading, &output),
            None => callouts(s, &codes, &output),
        };
        let open = match d.controls.edit {
            Some(table::Edit::Button(code)) if drawn(code) => Some((part(code), picker::popover(d, code, cx))),
            _ => None,
        };
        let popover = open.map(|(part, body)| (part, table::popover_layer(d, body, cx)));
        card = card.child(pad::draw(None, lines, popover, Glyphs::Xbox, cx));
    }
    let chips: Vec<_> = codes.iter().copied().filter(|code| !show_pad || !drawn(code)).map(|code| chip(d, code, &output, cx)).collect();
    if chips.is_empty() {
        return card.child(meta_text(tr!("Back buttons appear only when the controller reports them separately.")));
    }
    card.when(show_pad, |c| c.child(help_text(tr!("Back buttons")))).child(line().children(chips))
}
