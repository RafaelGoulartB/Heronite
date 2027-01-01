//! System audio for the overlay through `pactl` (PulseAudio, or PipeWire's
//! pulse server, which every PipeWire desktop runs): the output volume, its
//! mute, the default output, the default microphone and its mute, the volume of the game's
//! own streams and of the other apps playing (a browser tab, a music
//! player). Every call is blocking (it runs `pactl`).

use std::collections::HashMap;
use std::process::Command;
use std::time::Duration;

use heronite_data::audio_prefs::Device;
use heronite_data::proc::Run;

use crate::procs::ProcCache;
use serde_json::Value;

use super::{AppAudio, AudioState, Level, Output};

fn pactl(args: &[&str]) -> Option<String> {
    let out = Run::new().timeout(Duration::from_secs(3)).run(Command::new("pactl").args(args)).ok()?;
    if !out.success() {
        log::debug!("pactl {}: {}", args.join(" "), out.stderr_text().trim());
        return None;
    }
    Some(out.stdout_text())
}

/// Playback devices and the default sink name, without querying microphones or apps.
pub fn read_outputs() -> Option<(Vec<Output>, Option<String>)> {
    let outputs = parse_devices(&pactl(&["-f", "json", "list", "sinks"])?, false);
    let default = pactl(&["get-default-sink"]).map(|s| s.trim().to_owned());
    Some((outputs, default))
}

/// The current state; `None` when `pactl` is missing or no server answers.
pub fn read(game_pid: Option<u32>, steam_app_id: Option<&str>) -> Option<AudioState> {
    let (outputs, default) = read_outputs()?;
    let default_output = outputs.iter().position(|s| Some(&s.name) == default.as_ref());
    let inputs = pactl(&["-f", "json", "list", "sources"]).map(|t| parse_devices(&t, true)).unwrap_or_default();
    let default_source = pactl(&["get-default-source"]).unwrap_or_default();
    let default_input = inputs.iter().position(|s| s.name == default_source.trim());
    let mut is_game = game_matcher(game_pid, steam_app_id);
    let streams = sink_inputs();
    let (game, others): (Vec<_>, Vec<_>) = streams.iter().partition(|s| is_game(s));
    let game = game.iter().find(|s| !s.corked).or(game.first()).map(|s| Level { volume: s.volume, muted: game.iter().all(|s| s.muted) });
    let apps = group_apps(others.into_iter());
    Some(AudioState { outputs, default_output, inputs, default_input, game, apps })
}

fn group_apps<'a>(inputs: impl Iterator<Item = &'a SinkInput>) -> Vec<AppAudio> {
    let mut apps: Vec<AppAudio> = Vec::new();
    for s in inputs.filter(|s| !s.corked && !s.internal) {
        match apps.iter_mut().find(|a| a.name == s.name) {
            Some(a) => {
                a.streams.push(s.index);
                a.level.muted &= s.muted;
            }
            None => apps.push(AppAudio {
                name: s.name.clone(),
                binary: s.binary.clone(),
                level: Level { volume: s.volume, muted: s.muted },
                streams: vec![s.index],
            }),
        }
    }
    apps
}

/// Sets the volume of an app's streams (and unmutes them).
pub fn set_streams_volume(streams: &[u32], percent: u16) {
    for index in streams {
        let index = index.to_string();
        pactl(&["set-sink-input-volume", &index, &format!("{percent}%")]);
        pactl(&["set-sink-input-mute", &index, "0"]);
    }
}

pub fn set_streams_muted(streams: &[u32], muted: bool) {
    for index in streams {
        pactl(&["set-sink-input-mute", &index.to_string(), if muted { "1" } else { "0" }]);
    }
}

pub fn set_device_volume(device: &Device, percent: u16) {
    let command = if device.is_input() { "set-source-volume" } else { "set-sink-volume" };
    pactl(&[command, device.name(), &format!("{percent}%")]);
    // Changing gain must never open a muted microphone.
    if !device.is_input() {
        set_device_muted(device, false);
    }
}

pub fn set_device_muted(device: &Device, muted: bool) {
    let command = if device.is_input() { "set-source-mute" } else { "set-sink-mute" };
    pactl(&[command, device.name(), if muted { "1" } else { "0" }]);
}

/// Moves the default output's volume by `delta` percent, between 0 and 100
/// (a volume boosted above 100 is not raised further). Returns the new one.
pub fn step_volume(delta: i32) -> Option<u16> {
    let (sinks, default) = read_outputs()?;
    let default = default?;
    let current = sinks.iter().find(|s| s.name == default)?.level?.volume;
    let next = stepped(current, delta);
    set_device_volume(&Device::Output(default), next);
    Some(next)
}

fn stepped(current: u16, delta: i32) -> u16 {
    let top = i32::from(current).max(100);
    (i32::from(current) + delta).clamp(0, top) as u16
}

pub fn set_default_output(name: &str) -> bool {
    pactl(&["set-default-sink", name]).is_some()
}

/// Makes `name` (a source of [`AudioState::inputs`]) the microphone.
pub fn set_default_input(name: &str) {
    pactl(&["set-default-source", name]);
}

pub fn set_game_volume(game_pid: Option<u32>, steam_app_id: Option<&str>, percent: u16) {
    set_streams_volume(&game_streams(game_pid, steam_app_id), percent);
}

pub fn set_game_muted(game_pid: Option<u32>, steam_app_id: Option<&str>, muted: bool) {
    set_streams_muted(&game_streams(game_pid, steam_app_id), muted);
}

fn game_streams(game_pid: Option<u32>, steam_app_id: Option<&str>) -> Vec<u32> {
    sink_inputs().into_iter().filter(game_matcher(game_pid, steam_app_id)).map(|s| s.index).collect()
}

/// Steam often launches the game outside the launch client's process tree.
/// Reading the panel, changing a level and recording all use the same test.
fn game_matcher(game_pid: Option<u32>, steam_app_id: Option<&str>) -> impl FnMut(&SinkInput) -> bool + '_ {
    let mut cache = ProcCache::default();
    move |s| s.pids.iter().any(|pid| cache.belongs_to_game(*pid, game_pid, steam_app_id))
}

/// The names gpu-screen-recorder's `app:` finds the game's playing streams
/// by (`application.name`, else `node.name`), without repeats.
pub fn game_stream_names(game_pid: u32, steam_app_id: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for s in sink_inputs().into_iter().filter(game_matcher(Some(game_pid), steam_app_id)) {
        if let Some(app) = s.app.filter(|a| !names.iter().any(|n| n.eq_ignore_ascii_case(a))) {
            names.push(app);
        }
    }
    names
}

fn sink_inputs() -> Vec<SinkInput> {
    let Some(text) = pactl(&["-f", "json", "list", "sink-inputs"]) else { return Vec::new() };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&text) else { return Vec::new() };
    if items.is_empty() {
        return Vec::new();
    }
    let clients = if items.iter().any(|s| s.get("client").and_then(as_u32).is_some()) {
        pactl(&["-f", "json", "list", "clients"]).map(|t| parse_clients(&t)).unwrap_or_default()
    } else {
        HashMap::new()
    };
    parse_sink_inputs_items(&items, &clients)
}

fn parse_clients(json: &str) -> HashMap<u32, Vec<u32>> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return HashMap::new() };
    items
        .iter()
        .filter_map(|c| {
            let index = as_u32(c.get("index")?)?;
            let props = c.get("properties")?;
            let pids = ["application.process.id", "pipewire.sec.pid"].iter().filter_map(|k| as_u32(props.get(*k)?)).collect();
            Some((index, pids))
        })
        .collect()
}

fn as_u32(v: &Value) -> Option<u32> {
    match v {
        Value::Number(n) => u32::try_from(n.as_u64()?).ok(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn parse_devices(json: &str, input: bool) -> Vec<Output> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    items
        .iter()
        .filter_map(|s| {
            let name = s.get("name")?.as_str()?.to_string();
            let class = s.get("properties").and_then(|p| p.get("device.class")).and_then(Value::as_str);
            if input && (class == Some("monitor") || name.ends_with(".monitor")) {
                return None;
            }
            let description = s.get("description").and_then(Value::as_str).unwrap_or(&name).to_string();
            let level = s.get("mute").and_then(Value::as_bool).map(|muted| Level { volume: average_percent(s.get("volume")), muted });
            let monitor = s.get("monitor_source").and_then(Value::as_str).map(str::to_owned);
            Some(Output { name, description, level, monitor })
        })
        .collect()
}

struct SinkInput {
    index: u32,
    pids: Vec<u32>,
    name: String,
    app: Option<String>,
    binary: String,
    internal: bool,
    corked: bool,
    volume: u16,
    muted: bool,
}

#[cfg(test)]
fn parse_sink_inputs(json: &str, clients: &HashMap<u32, Vec<u32>>) -> Vec<SinkInput> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    parse_sink_inputs_items(&items, clients)
}

fn parse_sink_inputs_items(items: &[Value], clients: &HashMap<u32, Vec<u32>>) -> Vec<SinkInput> {
    items
        .iter()
        .filter_map(|s| {
            let index = u32::try_from(s.get("index")?.as_u64()?).ok()?;
            let props = s.get("properties")?;
            let prop = |key: &str| props.get(key).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
            let binary = prop("application.process.binary").unwrap_or_default().to_lowercase();
            let name = prop("application.name")
                .or(prop("application.process.binary"))
                .or(prop("node.name"))
                .or(prop("media.name"))
                .unwrap_or("?")
                .to_string();
            Some(SinkInput {
                index,
                pids: {
                    let own = prop("application.process.id").and_then(|p| p.parse().ok());
                    let client = s.get("client").and_then(as_u32).and_then(|c| clients.get(&c)).into_iter().flatten().copied();
                    let mut pids: Vec<u32> = own.into_iter().chain(client).collect();
                    pids.dedup();
                    pids
                },
                name,
                app: prop("application.name").or(prop("node.name")).map(str::to_string),
                binary,
                // PipeWire filter chains and loopbacks also expose sink inputs.
                // These are infrastructure, not the programs playing into them.
                internal: prop("media.role")
                    .is_some_and(|role| ["event", "filter", "abstract", "dsp"].iter().any(|r| role.eq_ignore_ascii_case(r)))
                    || prop("node.name").is_some_and(|n| n.starts_with("effect_output.") || n.starts_with("effect_output_"))
                    || (prop("application.name").is_none()
                        && (prop("node.link-group").is_some()
                            || prop("node.virtual") == Some("true")
                            || prop("stream.capture.sink") == Some("true"))),
                corked: s.get("corked").and_then(Value::as_bool).unwrap_or(false),
                volume: average_percent(s.get("volume")),
                muted: s.get("mute").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect()
}

fn average_percent(volume: Option<&Value>) -> u16 {
    let Some(Value::Object(channels)) = volume else { return 0 };
    let values: Vec<u32> =
        channels.values().filter_map(|c| c.get("value_percent")?.as_str()?.trim().trim_end_matches('%').trim().parse().ok()).collect();
    if values.is_empty() {
        return 0;
    }
    let sum: u32 = values.iter().sum();
    (sum as f32 / values.len() as f32).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINKS: &str = r#"[
      {"index":55,"name":"alsa_output.usb-SteelSeries_Arctis_7-00.analog-stereo","description":"Arctis 7 Game","mute":false,
       "volume":{"front-left":{"value":45875,"value_percent":"70%","db":"-9.29 dB"},"front-right":{"value":45875,"value_percent":"71%","db":"-9.29 dB"}}},
      {"index":56,"name":"alsa_output.pci-0000_01_00.1.hdmi-stereo","mute":true,"volume":{"mono":{"value_percent":"100%"}}}
    ]"#;

    #[test]
    fn parses_sinks() {
        let s = parse_devices(SINKS, false);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].description, "Arctis 7 Game");
        assert_eq!(s[0].level.unwrap().volume, 71, "channels are averaged and rounded");
        assert!(!s[0].level.unwrap().muted);
        assert_eq!(s[1].description, s[1].name, "no description: the name");
        assert!(s[1].level.unwrap().muted);
        assert!(parse_devices("not json", false).is_empty());
    }

    #[test]
    fn parses_sink_inputs_and_mute() {
        let json = r#"[{"index":7,"mute":true,"properties":{"application.process.id":"4242","application.name":"wine"},
                       "volume":{"front-left":{"value_percent":"85%"},"front-right":{"value_percent":"85%"}}},
                      {"index":8,"properties":{"node.name":"pw-play"}},
                      {"properties":{}}]"#;
        let s = parse_sink_inputs(json, &HashMap::new());
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].index, s[0].pids.as_slice(), s[0].volume, s[0].muted), (7, [4242].as_slice(), 85, true));
        assert_eq!((s[1].pids.as_slice(), s[1].name.as_str()), ([].as_slice(), "pw-play"), "no pid and no client");
    }

    #[test]
    fn virtual_outputs_have_controls_but_their_monitors_are_not_microphones() {
        let outputs = parse_devices(r#"[{"name":"Game","mute":false,"monitor_source":"game-monitor"}]"#, false);
        assert_eq!(outputs[0].monitor.as_deref(), Some("game-monitor"));
        let inputs = parse_devices(
            r#"[{"name":"Game.monitor","mute":false},
          {"name":"game-monitor","properties":{"device.class":"monitor"},"mute":false},
          {"name":"processed_mic","mute":true,"volume":{"mono":{"value_percent":"80%"}}}]"#,
            true,
        );
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].level, Some(Level { volume: 80, muted: true }));
    }

    #[test]
    fn filters_and_loopbacks_do_not_take_an_app_slot() {
        let inputs = parse_sink_inputs(
            r#"[
          {"index":1,"properties":{"node.name":"effect_output.eq","application.name":"filter"}},
          {"index":2,"properties":{"node.name":"Chat_sink","node.link-group":"loopback"}},
          {"index":3,"properties":{"media.role":"Filter"}},
          {"index":4,"properties":{"application.name":"Browser","node.link-group":"player"}},
          {"index":5,"properties":{"application.name":"Browser"}},
          {"index":6,"properties":{"application.name":"Chat"}},
          {"index":7,"properties":{"application.name":"fx","media.role":"filter"}},
          {"index":8,"properties":{"application.name":"Loopback","media.role":"abstract"}}
        ]"#,
            &HashMap::new(),
        );
        let apps = group_apps(inputs.iter());
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].streams, [4, 5]);
        assert_eq!(apps[1].name, "Chat");
    }

    #[test]
    fn a_native_pipewire_stream_takes_its_clients_pid() {
        let clients = parse_clients(
            r#"[{"index":2408,"properties":{"application.name":"pw-cat","application.process.id":"773010","pipewire.sec.pid":"773010"}},
                {"index":51,"properties":{"application.process.id":"2","pipewire.sec.pid":"720250"}},
                {"index":"x","properties":{}}]"#,
        );
        assert_eq!(clients.len(), 2);
        let json = r#"[{"index":2409,"client":"2408","properties":{"application.name":"witcher3.exe","node.name":"witcher3.exe"}},
                      {"index":2410,"client":"51","properties":{"node.name":"flatpak-game"}},
                      {"index":2411,"client":"9","properties":{"application.name":"wine","application.process.id":"4242"}}]"#;
        let s = parse_sink_inputs(json, &clients);
        assert_eq!(s[0].pids, [773010]);
        assert_eq!(s[1].pids, [2, 720250], "a sandbox's own pid, then the host's");
        assert_eq!(s[2].pids, [4242], "an unknown client adds nothing");
    }
}
