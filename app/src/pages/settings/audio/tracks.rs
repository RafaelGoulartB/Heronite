//! A track mixes any number of sources. A source can feed several tracks.
use super::*;
use crate::ui::controls::{button_sm, card_box, help_text, ButtonKind};
use crate::ui::fields::{select_menu_field, SelectOption};

pub(super) fn reset_hint() -> &'static str {
    tr!("Remove custom tracks, use game audio and turn off the microphone.")
}

pub(super) fn reset(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    d.audio.menu = None;
    d.audio.edit = None;
    replay::update(d, cx, |p| p.options.reset_audio());
}

pub(super) fn default_title(i: usize) -> String {
    tr!("Track {n}", n = i + 1)
}

pub(super) fn title(t: &Track, i: usize) -> String {
    if t.name.is_empty() {
        default_title(i)
    } else {
        t.name.clone()
    }
}

pub(super) fn sources(d: &SettingsPage) -> Vec<Device> {
    let outputs = devices(d, false).iter().filter(|o| o.monitor.is_some()).map(|o| Device::Output(o.name.clone()));
    let inputs = devices(d, true).iter().map(|m| Device::Input(m.name.clone()));
    outputs.chain(inputs).collect()
}

pub(super) fn source_label(d: &SettingsPage, id: &Device) -> String {
    let Some(device) = d.audio.devices.as_ref().and_then(|state| state.device(id)) else {
        return if d.audio.loading { id.name().into() } else { tr!("Audio device unavailable: {device}", device = id.name()) };
    };
    let text = device_text(device, devices(d, id.is_input()));
    // Pin the actual endpoint. Later changes to mixer aliases must not silently
    // change which sources are being recorded.
    match d.overlay.prefs.mixer.channels.iter().find(|c| c.assigned().as_ref() == Some(id)) {
        Some(channel) => format!("{} · {text}", labels::channel_name(channel)),
        None => text,
    }
}

pub(super) fn set_source(d: &mut SettingsPage, i: usize, source: &Device, on: bool, cx: &mut Context<SettingsPage>) {
    change_tracks(d, cx, |tracks| {
        if let Some(track) = tracks.get_mut(i) {
            if !on {
                track.sources.retain(|s| s != source);
            } else if !track.sources.contains(source) {
                track.sources.push(source.clone());
            }
        }
    });
}

// Ask for a first source before changing the running recorder. Opening or
// cancelling the picker must not discard the existing replay buffer.
pub(super) fn add(d: &mut SettingsPage, source: Device, cx: &mut Context<SettingsPage>) {
    change_tracks(d, cx, |tracks| tracks.push(Track { sources: vec![source], ..Default::default() }));
}

fn picker(d: &SettingsPage, track: Option<&Track>, i: usize, cx: &mut Context<SettingsPage>) -> Div {
    let new_track = track.is_none();
    let available: Vec<_> = sources(d).into_iter().filter(|s| track.is_none_or(|t| !t.sources.contains(s))).collect();
    let options = available
        .iter()
        .map(|s| SelectOption {
            label: source_label(d, s).into(),
            group: Some(if s.is_input() { tr!("Microphone") } else { tr!("Output") }.into()),
            ..Default::default()
        })
        .collect();
    let menu = Menu::Source(i);
    select_menu_field(
        &format!("track-source-{i}"),
        None,
        if new_track { tr!("Add track") } else { tr!("Add source") },
        available.is_empty(),
        d.audio.menu == Some(menu),
        options,
        None,
        cx,
        move |d, _, cx| toggle_menu(d, menu, cx),
        move |d, n, _, cx| {
            if let Some(source) = available.get(n) {
                if new_track {
                    add(d, source.clone(), cx);
                } else {
                    set_source(d, i, source, true, cx);
                }
            }
        },
    )
}

fn track(d: &SettingsPage, o: &Options, t: &Track, i: usize, cx: &mut Context<SettingsPage>) -> Div {
    let item = Item::Track(i);
    let head = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon(Icon::MusicNote, px(18.), theme::accent()))
        .child(item_name(d, item, title(t, i), cx))
        .child(item_actions(item, o.tracks.len(), cx));
    let mut body = card_box().py(px(12.)).gap(px(8.)).child(head);
    if t.sources.is_empty() {
        body = body.child(help_text(tr!("Choose at least one source for each audio track.")));
    }
    for (j, s) in t.sources.iter().enumerate() {
        let remove = icon_button(SharedString::from(format!("remove-source-{i}-{j}")), Icon::Close, 15., true)
            .tooltip(tooltip(tr!("Remove")))
            .on_click(cx.listener({
                let source = s.clone();
                move |d, _, _, cx| set_source(d, i, &source, false, cx)
            }));
        let missing = !d.audio.loading && d.audio.devices.as_ref().and_then(|a| a.device(s)).is_none();
        let color = if missing { theme::danger_text() } else { theme::text_primary() };
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .pl(px(10.))
                .pr(px(4.))
                .py(px(2.))
                .rounded(px(9.))
                .bg(theme::ink_a(0.045))
                .child(icon(if s.is_input() { Icon::Mic } else { Icon::Headphones }, px(15.), color))
                .child(div().text_size(px(13.)).text_color(color).min_w_0().flex_1().whitespace_normal().child(source_label(d, s)))
                .child(remove),
        );
    }
    body.child(picker(d, Some(t), i, cx))
}

pub(in crate::pages::settings) fn render(d: &SettingsPage, o: &Options, cx: &mut Context<SettingsPage>) -> Div {
    let reset_button = button_sm("tracks-reset", ButtonKind::Ghost, tr!("Reset"))
        .tooltip(tooltip(reset_hint()))
        .on_click(cx.listener(|d, _, _, cx| reset(d, cx)));
    let add = picker(d, None, o.tracks.len(), cx);
    let mut list = div().flex().flex_col().gap(px(10.));
    if o.tracks.is_empty() {
        list = list.child(help_text(tr!("Choose at least one source for each audio track.")));
    }
    for (i, t) in o.tracks.iter().enumerate() {
        list = list.child(track(d, o, t, i, cx));
    }
    div()
        .flex()
        .flex_col()
        .child(heading(d, tr!("Audio tracks"), Some(reset_button), cx))
        .child(list)
        .child(div().mt(px(10.)).max_w(px(300.)).child(add))
}
