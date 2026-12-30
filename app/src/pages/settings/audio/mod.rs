//! Device discovery and list editing shared by the overlay and replay settings.

mod console;
mod mixer;
mod tracks;

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::audio_prefs::{Channel, Device, MixerPrefs, Role, Track};
use heronite_data::replay_prefs::{Audio, Options};
use heronite_i18n::tr;
use heronite_overlay::audio::{self, AudioState, Output};

use super::{overlay, replay, SettingsPage};
use crate::icons::Icon;
use crate::overlay::labels;
use crate::theme;
use crate::ui::controls::{caption, icon_button};
use crate::ui::fields::{input_box, new_input, on_commit};
use crate::ui::{icon, tooltip};

pub(super) use console::{apply, mixer_rows, track_rows};
pub(super) use mixer::render as render_mixer;
pub(super) use tracks::render as render_tracks;

#[derive(Default)]
pub(super) struct State {
    devices: Option<AudioState>,
    loading: bool,
    menu: Option<Menu>,
    edit: Option<(Item, Entity<InputState>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Add,
    Device(usize),
    Source(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Channel(usize),
    Track(usize),
}

impl Item {
    fn id(self) -> String {
        match self {
            Self::Channel(i) => format!("mixer-channel-{i}"),
            Self::Track(i) => format!("audio-track-{i}"),
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Channel(i) | Self::Track(i) => i,
        }
    }
}

pub(super) fn refresh(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    d.audio.menu = None;
    if d.audio.loading {
        return;
    }
    d.audio.loading = true;
    cx.spawn(async move |this, cx| {
        let devices = cx.background_spawn(async { audio::read(None, None) }).await;
        this.update(cx, |d, cx| {
            d.audio.devices = devices;
            d.audio.loading = false;
            cx.notify();
        })
        .ok();
    })
    .detach();
    cx.notify();
}

fn toggle_menu(d: &mut SettingsPage, menu: Menu, cx: &mut Context<SettingsPage>) {
    d.audio.menu = (d.audio.menu != Some(menu)).then_some(menu);
    cx.notify();
}

fn change_mixer(d: &mut SettingsPage, cx: &mut Context<SettingsPage>, change: impl FnOnce(&mut MixerPrefs)) {
    d.audio.menu = None;
    overlay::update(d, cx, |p| change(&mut p.mixer));
}

fn change_tracks(d: &mut SettingsPage, cx: &mut Context<SettingsPage>, change: impl FnOnce(&mut Vec<Track>)) {
    d.audio.menu = None;
    replay::update(d, cx, |p| change(&mut p.options.tracks));
}

pub(super) fn choose_audio(o: &mut Options, audio: Audio) {
    o.audio = audio;
    if audio == Audio::Custom && o.tracks.is_empty() {
        o.tracks.push(Track::default());
    }
}

fn rename(d: &mut SettingsPage, item: Item, name: String, cx: &mut Context<SettingsPage>) {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).collect();
    match item {
        Item::Channel(i) => change_mixer(d, cx, |m| {
            if let Some(c) = m.channels.get_mut(i) {
                c.name = if name == labels::audio_role(c.role).0 { String::new() } else { name };
            }
        }),
        Item::Track(i) => change_tracks(d, cx, |tracks| {
            if let Some(t) = tracks.get_mut(i) {
                t.name = if name == tracks::default_title(i) { String::new() } else { name };
            }
        }),
    }
}

/// Move to another place, or remove when no destination is given.
fn edit<T>(list: &mut Vec<T>, i: usize, to: Option<usize>) {
    if i < list.len() {
        let value = list.remove(i);
        if let Some(to) = to {
            list.insert(to.min(list.len()), value);
        }
    }
}

fn move_item(d: &mut SettingsPage, item: Item, to: Option<usize>, cx: &mut Context<SettingsPage>) {
    d.audio.edit = None;
    match item {
        Item::Channel(i) => change_mixer(d, cx, |m| edit(&mut m.channels, i, to)),
        Item::Track(i) => change_tracks(d, cx, |tracks| edit(tracks, i, to)),
    }
}

fn begin_edit(d: &mut SettingsPage, item: Item, name: &str, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let input = new_input(window, cx, name, tr!("Name"));
    let id = input.entity_id();
    on_commit(&input, window, cx, move |d, text, _, cx| {
        if d.audio.edit.as_ref().is_some_and(|(_, e)| e.entity_id() == id) {
            d.audio.edit = None;
            rename(d, item, text, cx);
        }
    });
    input.update(cx, |s, cx| {
        s.select_all(window, cx);
        s.focus(window, cx);
    });
    d.audio.edit = Some((item, input));
    cx.notify();
}

fn item_name(d: &SettingsPage, item: Item, name: String, cx: &mut Context<SettingsPage>) -> Div {
    let area = div().flex().items_center().gap(px(4.)).min_w_0().flex_1();
    if let Some((_, input)) = d.audio.edit.as_ref().filter(|(editing, _)| *editing == item) {
        return area.child(input_box(input, false));
    }
    let edit = icon_button(SharedString::from(format!("{}-name", item.id())), Icon::Edit, 15., true)
        .tooltip(tooltip(tr!("Rename")))
        .on_click(cx.listener({
            let name = name.clone();
            move |d, _, window, cx| begin_edit(d, item, &name, window, cx)
        }));
    area.child(div().min_w_0().truncate().text_size(px(14.)).font_weight(theme::W_500).text_color(theme::text_primary()).child(name))
        .child(edit)
}

fn item_actions(item: Item, count: usize, cx: &mut Context<SettingsPage>) -> Div {
    let i = item.index();
    let action = |id: &str, ic, tip: &'static str, to: Option<usize>, enabled: bool, cx: &mut Context<SettingsPage>| {
        icon_button(SharedString::from(format!("{}-{id}", item.id())), ic, 16., enabled)
            .tooltip(tooltip(tip))
            .when(enabled, |b| b.on_click(cx.listener(move |d, _, _, cx| move_item(d, item, to, cx))))
    };
    div()
        .flex()
        .items_center()
        .flex_none()
        .gap(px(2.))
        .child(action("up", Icon::ArrowUpward, tr!("Move up"), i.checked_sub(1), i > 0, cx))
        .child(action("down", Icon::ArrowDownward, tr!("Move down"), Some(i + 1), i + 1 < count, cx))
        .child(action("remove", Icon::DeleteOutline, tr!("Remove"), None, true, cx))
}

fn heading(d: &SettingsPage, title: &'static str, reset: Option<Stateful<Div>>, cx: &mut Context<SettingsPage>) -> Div {
    let reload = icon_button("audio-refresh", Icon::Refresh, 17., !d.audio.loading)
        .tooltip(tooltip(tr!("Refresh")))
        .on_click(cx.listener(|d, _, _, cx| refresh(d, cx)));
    let actions = div().flex().items_center().mt(px(6.)).gap(px(4.)).children(reset).child(reload);
    div().flex().items_center().justify_between().child(caption(title)).child(actions)
}

fn devices(d: &SettingsPage, input: bool) -> &[Output] {
    let Some(state) = &d.audio.devices else { return &[] };
    if input {
        &state.inputs
    } else {
        &state.outputs
    }
}

fn device_text(device: &Output, list: &[Output]) -> String {
    if list.iter().any(|d| d.name != device.name && d.description == device.description) {
        format!("{} · {}", device.description, device.name)
    } else {
        device.description.clone()
    }
}

fn channel_choices(d: &SettingsPage, c: &Channel) -> (Vec<(Option<String>, String)>, usize) {
    let mut choices = Vec::new();
    if c.role.automatic() {
        let automatic = match c.role {
            Role::Game => format!("{} · {}", tr!("Automatic"), tr!("Game audio")),
            Role::Microphone => tr!("Default microphone").to_owned(),
            _ => tr!("Default output").to_owned(),
        };
        choices.push((None, automatic));
    } else if c.device.is_none() {
        choices.push((None, tr!("Choose output").to_owned()));
    }
    let list = devices(d, c.role == Role::Microphone);
    choices.extend(list.iter().map(|device| (Some(device.name.clone()), device_text(device, list))));
    let selected = choices.iter().position(|(id, _)| *id == c.device).unwrap_or_else(|| {
        let name = c.device.clone().unwrap_or_default();
        let label = if d.audio.loading { name } else { tr!("Audio device unavailable: {device}", device = name) };
        choices.push((c.device.clone(), label));
        choices.len() - 1
    });
    (choices, selected)
}

fn app_names(d: &SettingsPage) -> Vec<String> {
    let mut apps = d.overlay.prefs.mixer.hidden_apps.clone();
    if let Some(a) = &d.audio.devices {
        apps.extend(a.apps.iter().map(|app| app.name.clone()));
    }
    apps.into_iter().collect()
}

fn show_app(mixer: &mut MixerPrefs, name: String, on: bool) {
    if on {
        mixer.hidden_apps.remove(&name);
    } else {
        mixer.hidden_apps.insert(name);
    }
}
