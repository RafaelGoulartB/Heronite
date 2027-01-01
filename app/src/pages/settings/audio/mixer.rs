//! Desktop mixer assignments. Channel edits never change OS routing.

use super::*;
use crate::ui::controls::{button_sm, card, help_text, icon_badge, toggle_row, with_sub_rows, ButtonKind};
use crate::ui::fields::select_field;
use heronite_data::audio_prefs::MAX_CHANNELS;

pub(super) fn add(d: &mut SettingsPage, role: Role, cx: &mut Context<SettingsPage>) {
    change_mixer(d, cx, |m| {
        if m.channels.len() < MAX_CHANNELS {
            m.channels.push(Channel::new(role));
        }
    });
}

pub(super) fn assign(d: &mut SettingsPage, i: usize, device: Option<String>, cx: &mut Context<SettingsPage>) {
    change_mixer(d, cx, |m| {
        if let Some(channel) = m.channels.get_mut(i) {
            channel.device = device;
        }
    });
}

fn channel(d: &SettingsPage, i: usize, channel: &Channel, narrow: bool, cx: &mut Context<SettingsPage>) -> Div {
    let (choices, selected) = channel_choices(d, channel);
    let menu = Menu::Device(i);
    let options = choices.iter().enumerate().map(|(n, (_, name))| (name.clone().into(), n == selected)).collect();
    let field = select_field(
        &format!("mixer-device-{i}"),
        None,
        choices[selected].1.clone(),
        choices.len() <= 1,
        d.audio.menu == Some(menu),
        options,
        cx,
        move |d, _, cx| toggle_menu(d, menu, cx),
        move |d, n, _, cx| {
            if let Some((name, _)) = choices.get(n) {
                assign(d, i, name.clone(), cx);
            }
        },
    );
    let item = Item::Channel(i);
    let name = item_name(d, item, labels::channel_name(channel).to_owned(), cx);
    let actions = item_actions(item, d.overlay.prefs.mixer.channels.len(), cx);
    let label =
        div().flex().items_center().gap(px(10.)).min_w_0().flex_1().child(icon_badge(labels::audio_role(channel.role).1)).child(name);
    let row = div().flex().py(px(10.)).gap(px(10.));
    if narrow {
        row.flex_col().child(label.child(actions)).child(field)
    } else {
        row.items_center().child(label).child(div().w(relative(0.45)).min_w_0().child(field)).child(actions)
    }
}

fn add_and_reset(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let options = Role::ALL.iter().map(|role| (labels::audio_role(*role).0.into(), false)).collect();
    let add = select_field(
        "mixer-add",
        None,
        tr!("Add channel"),
        d.overlay.prefs.mixer.channels.len() >= MAX_CHANNELS,
        d.audio.menu == Some(Menu::Add),
        options,
        cx,
        |d, _, cx| toggle_menu(d, Menu::Add, cx),
        |d, i, _, cx| {
            if let Some(role) = Role::ALL.get(i) {
                add(d, *role, cx);
            }
        },
    );
    let reset = button_sm("mixer-reset", ButtonKind::Ghost, tr!("Reset"))
        .on_click(cx.listener(|d, _, _, cx| change_mixer(d, cx, |m| *m = MixerPrefs::default())));
    div()
        .flex()
        .py(px(10.))
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(div().min_w_0().flex_1().max_w(px(252.)).child(add))
        .child(reset)
}

pub(in crate::pages::settings) fn render(d: &SettingsPage, window: &Window, cx: &mut Context<SettingsPage>) -> Div {
    let mixer = &d.overlay.prefs.mixer;
    let narrow = super::super::column_w(window) < 600.;
    let mut rows: Vec<_> = mixer.channels.iter().enumerate().map(|(i, c)| channel(d, i, c, narrow, cx).into_any_element()).collect();
    rows.push(add_and_reset(d, cx).into_any_element());
    let apps = toggle_row("mixer-apps", tr!("Show playing apps"), Some(tr!("Show individual apps below your channels.")), mixer.show_apps)
        .on_click(cx.listener(|d, _, _, cx| change_mixer(d, cx, |m| m.show_apps = !m.show_apps)));
    let mut toggles = Vec::new();
    if mixer.show_apps {
        for (i, name) in app_names(d).into_iter().enumerate() {
            let show = !mixer.hidden_apps.contains(&name);
            toggles.push(
                toggle_row(("mixer-app", i), name.clone(), None, show)
                    .on_click(cx.listener(move |d, _, _, cx| change_mixer(d, cx, |m| show_app(m, name.clone(), !show))))
                    .into_any_element(),
            );
        }
    }
    div()
        .flex()
        .flex_col()
        .child(heading(d, tr!("Audio mixer"), None, cx))
        .child(help_text(tr!("Control existing devices without changing where apps play.")).mx(px(4.)).mb(px(12.)))
        .child(card(rows))
        .child(div().mt(px(12.)).child(card([with_sub_rows(apps.into_any_element(), toggles)])))
}
