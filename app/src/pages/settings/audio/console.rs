//! The same assignments, as foldable groups for the controller.
use super::*;
use crate::console::list::{Outcome, Row, Value};
use heronite_data::audio_prefs::MAX_CHANNELS;

fn edit_rows(rows: &mut Vec<Row>, item: Item, name: &str, count: usize) {
    let id = item.id();
    rows.push(Row::text(format!("{id}:name"), tr!("Rename"), name.to_owned()).child_of(id.clone()));
    if count > 1 {
        let places = (1..=count).map(|n| n.to_string().into()).collect();
        rows.push(Row::choice(format!("{id}:place"), tr!("Place"), places, item.index()).child_of(id.clone()));
    }
    rows.push(Row::action(format!("{id}:remove"), tr!("Remove")).danger().child_of(id));
}

fn refresh_row(d: &SettingsPage) -> Row {
    Row::action("audio-refresh", tr!("Refresh")).icon(Icon::Refresh).enabled(!d.audio.loading)
}

pub(in crate::pages::settings) fn mixer_rows(d: &SettingsPage) -> Vec<Row> {
    let mixer = &d.overlay.prefs.mixer;
    let mut rows = vec![Row::header(tr!("Audio mixer"))];
    for (i, channel) in mixer.channels.iter().enumerate() {
        let item = Item::Channel(i);
        let id = item.id();
        let name = labels::channel_name(channel);
        let (choices, selected) = channel_choices(d, channel);
        let (role, ic) = labels::audio_role(channel.role);
        rows.push(Row::action(id.clone(), name.to_owned()).icon(ic).summary(choices[selected].1.clone()));
        let options = choices.into_iter().map(|(_, name)| name.into()).collect();
        let label = if channel.role == Role::Microphone { role } else { tr!("Output") };
        rows.push(Row::choice(format!("{id}:device"), label, options, selected).child_of(id));
        edit_rows(&mut rows, item, name, mixer.channels.len());
    }
    if mixer.channels.len() < MAX_CHANNELS {
        rows.push(Row::action("mixer-add", tr!("Add channel")).icon(Icon::Add));
        for (i, role) in Role::ALL.into_iter().enumerate() {
            let (name, ic) = labels::audio_role(role);
            rows.push(Row::action(format!("mixer-add-{i}"), name).icon(ic).child_of("mixer-add"));
        }
    }
    rows.push(Row::toggle("mixer-apps", tr!("Show playing apps"), mixer.show_apps).always_folds());
    if mixer.show_apps {
        for name in app_names(d) {
            let show = !mixer.hidden_apps.contains(&name);
            rows.push(Row::toggle(format!("mixer-app:{name}"), name, show).child_of("mixer-apps"));
        }
    }
    rows.push(refresh_row(d));
    rows
}

pub(in crate::pages::settings) fn track_rows(d: &SettingsPage, o: &Options) -> Vec<Row> {
    let mut rows = vec![Row::header(tr!("Audio tracks"))];
    let available = tracks::sources(d);
    for (i, track) in o.tracks.iter().enumerate() {
        let item = Item::Track(i);
        let id = item.id();
        let name = tracks::title(track, i);
        let summary = if track.sources.is_empty() {
            tr!("Choose at least one source for each audio track.").to_owned()
        } else {
            track.sources.iter().map(|s| tracks::source_label(d, s)).collect::<Vec<_>>().join(" + ")
        };
        rows.push(Row::action(id.clone(), name.clone()).icon(Icon::MusicNote).summary(summary));
        for source in available.iter().chain(track.sources.iter().filter(|s| !available.contains(s))) {
            let (kind, ic) = if source.is_input() { ("input", Icon::Mic) } else { ("output", Icon::Headphones) };
            let key = format!("{id}:{kind}:{}", source.name());
            rows.push(Row::toggle(key, tracks::source_label(d, source), track.sources.contains(source)).icon(ic).child_of(id.clone()));
        }
        edit_rows(&mut rows, item, &name, o.tracks.len());
    }
    let mut add = Row::action("track-add", tr!("Add track")).icon(Icon::Add).enabled(!available.is_empty());
    if o.tracks.is_empty() {
        add = add.desc(tr!("Choose at least one source for each audio track."));
    }
    rows.push(add);
    for (i, source) in available.iter().enumerate() {
        let ic = if source.is_input() { Icon::Mic } else { Icon::Headphones };
        rows.push(Row::action(format!("track-add-{i}"), tracks::source_label(d, source)).icon(ic).child_of("track-add"));
    }
    rows.push(Row::action("tracks-reset", tr!("Reset")).icon(Icon::Undo).desc(tracks::reset_hint()));
    rows.push(refresh_row(d));
    rows
}

fn focus(d: &mut SettingsPage, item: Item, id: &str, cx: &App) {
    let rows = match item {
        Item::Channel(_) => overlay::console_rows(d, cx),
        Item::Track(_) => replay::console_rows(d, cx),
    };
    d.console.list.focus_id(&rows, id);
}

// Row ids use positions. Keep the expanded groups and focus on the same
// channels/tracks when moving one, including on repeated D-pad presses.
fn reorder(d: &mut SettingsPage, item: Item, to: Option<usize>, cx: &mut Context<SettingsPage>) {
    let (count, at, add): (_, fn(usize) -> Item, _) = match item {
        Item::Channel(_) => (d.overlay.prefs.mixer.channels.len(), Item::Channel, "mixer-add"),
        Item::Track(_) => (replay::prefs(d, cx).options.tracks.len(), Item::Track, "track-add"),
    };
    let mut open = d.console.list.open_groups();
    let mut expanded: Vec<_> = (0..count).map(|i| open.remove(at(i).id().as_str())).collect();
    edit(&mut expanded, item.index(), to);
    for (i, shown) in expanded.iter().enumerate() {
        if *shown {
            open.insert(at(i).id().into());
        }
    }
    d.console.list.set_open_groups(open);
    move_item(d, item, to, cx);
    let id = match to {
        Some(i) => format!("{}:place", at(i).id()),
        None if expanded.is_empty() => add.to_owned(),
        None => at(item.index().min(expanded.len() - 1)).id(),
    };
    focus(d, item, &id, cx);
}

pub(in crate::pages::settings) fn apply(
    d: &mut SettingsPage,
    outcome: &Outcome,
    window: &mut Window,
    cx: &mut Context<SettingsPage>,
) -> bool {
    let (id, value) = match outcome {
        Outcome::Activate(id) => (id.as_ref(), &Value::Action),
        Outcome::Changed(id, value) => (id.as_ref(), value),
        _ => return false,
    };
    match (id, value) {
        ("audio-refresh", Value::Action) => refresh(d, cx),
        ("tracks-reset", Value::Action) => {
            tracks::reset(d, cx);
            d.console.list.focus_id(&replay::console_rows(d, cx), "audio");
        }
        ("mixer-apps", Value::Toggle(on)) => change_mixer(d, cx, |m| m.show_apps = *on),
        _ => {
            if let Some(source) = index(id, "track-add-").and_then(|i| tracks::sources(d).get(i).cloned()) {
                let item = Item::Track(replay::prefs(d, cx).options.tracks.len());
                let kind = if source.is_input() { "input" } else { "output" };
                let key = format!("{}:{kind}:{}", item.id(), source.name());
                tracks::add(d, source, cx);
                focus(d, item, &key, cx);
                return true;
            }
            if let Some(role) = index(id, "mixer-add-").and_then(|i| Role::ALL.get(i)) {
                let item = Item::Channel(d.overlay.prefs.mixer.channels.len());
                mixer::add(d, *role, cx);
                focus(d, item, &format!("{}:device", item.id()), cx);
                return true;
            }
            if let (Some(name), Value::Toggle(on)) = (id.strip_prefix("mixer-app:"), value) {
                change_mixer(d, cx, |m| show_app(m, name.to_owned(), *on));
                return true;
            }
            let Some((key, action)) = id.split_once(':') else { return false };
            let item = index(key, "mixer-channel-").map(Item::Channel).or_else(|| index(key, "audio-track-").map(Item::Track));
            let Some(item) = item else { return false };
            match (item, action, value) {
                (Item::Channel(i), "device", Value::Choice { index, .. }) => {
                    let Some(channel) = d.overlay.prefs.mixer.channels.get(i) else { return false };
                    let (choices, _) = channel_choices(d, channel);
                    if let Some((name, _)) = choices.get(*index) {
                        mixer::assign(d, i, name.clone(), cx);
                    }
                }
                (Item::Track(i), key, Value::Toggle(on)) => {
                    let source = if let Some(name) = key.strip_prefix("input:") {
                        Device::Input(name.into())
                    } else if let Some(name) = key.strip_prefix("output:") {
                        Device::Output(name.into())
                    } else {
                        return false;
                    };
                    tracks::set_source(d, i, &source, *on, cx);
                }
                (_, "name", Value::Action) => {
                    let name = match item {
                        Item::Channel(i) => d.overlay.prefs.mixer.channels.get(i).map(|c| labels::channel_name(c).to_owned()),
                        Item::Track(i) => replay::prefs(d, cx).options.tracks.get(i).map(|t| tracks::title(t, i)),
                    };
                    if let Some(name) = name {
                        d.console_osk(tr!("Rename"), &name, window, cx, move |d, name, _, cx| rename(d, item, name, cx));
                    }
                }
                (_, "remove", Value::Action) => reorder(d, item, None, cx),
                (_, "place", Value::Choice { index, .. }) => reorder(d, item, Some(*index), cx),
                _ => return false,
            }
        }
    }
    true
}

fn index(key: &str, prefix: &str) -> Option<usize> {
    key.strip_prefix(prefix)?.parse().ok()
}
