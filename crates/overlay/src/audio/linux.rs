//! System audio for the overlay through `pactl` (PulseAudio, or PipeWire's
//! pulse server, which every PipeWire desktop runs): the output volume, its
//! mute, the default output, the default microphone and its mute, the volume of the game's
//! own streams and of the other apps playing (a browser tab, a music
//! player). Every call is blocking (it runs `pactl`).

use std::collections::HashMap;
use std::process::Command;
use std::time::Duration;

use heronite_data::proc::Run;

use crate::procs::{belongs_to, ProcCache};
use serde_json::Value;

use super::{AppAudio, AudioState, Output};

fn pactl(args: &[&str]) -> Option<String> {
    let out = Run::new().timeout(Duration::from_secs(3)).run(Command::new("pactl").args(args)).ok()?;
    if !out.success() {
        log::debug!("pactl {}: {}", args.join(" "), out.stderr_text().trim());
        return None;
    }
    Some(out.stdout_text())
}

/// The current state; `None` when `pactl` is missing or no server answers.
pub fn read(game_pid: Option<u32>) -> Option<AudioState> {
    let sinks = parse_sinks(&pactl(&["-f", "json", "list", "sinks"])?);
    let default = pactl(&["get-default-sink"]).map(|s| s.trim().to_string()).unwrap_or_default();
    let default_output = sinks.iter().position(|s| s.output.name == default);
    let (volume, muted) = default_output.map(|i| (sinks[i].volume, sinks[i].muted)).unwrap_or_default();
    let mic_muted = pactl(&["get-source-mute", "@DEFAULT_SOURCE@"]).and_then(|s| parse_mute(&s));
    let inputs = pactl(&["-f", "json", "list", "sources"]).map(|t| parse_sources(&t)).unwrap_or_default();
    let default_source = pactl(&["get-default-source"]).map(|s| s.trim().to_string()).unwrap_or_default();
    let default_input = inputs.iter().position(|s| s.name == default_source);
    let streams = sink_inputs();
    let is_game = |s: &SinkInput| game_pid.is_some_and(|game| s.pids.iter().any(|pid| belongs_to(*pid, game)));
    let game = streams.iter().find(|s| is_game(s));
    let apps = group_apps(streams.iter().filter(|s| !is_game(s)));
    Some(AudioState {
        volume,
        muted,
        outputs: sinks.into_iter().map(|s| s.output).collect(),
        default_output,
        mic_muted,
        inputs,
        default_input,
        game_volume: game.as_ref().map(|s| s.volume),
        game_muted: game.is_some_and(|s| s.muted),
        apps,
    })
}

fn group_apps<'a>(inputs: impl Iterator<Item = &'a SinkInput>) -> Vec<AppAudio> {
    let mut apps: Vec<AppAudio> = Vec::new();
    for s in inputs.filter(|s| !s.corked && s.role != "event") {
        match apps.iter_mut().find(|a| a.name == s.name) {
            Some(a) => {
                a.streams.push(s.index);
                a.muted &= s.muted;
            }
            None => apps.push(AppAudio {
                name: s.name.clone(),
                binary: s.binary.clone(),
                volume: s.volume,
                muted: s.muted,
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

/// Sets the default output's volume (percent) and unmutes it.
pub fn set_volume(percent: u16) {
    pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("{percent}%")]);
    pactl(&["set-sink-mute", "@DEFAULT_SINK@", "0"]);
}

/// Moves the default output's volume by `delta` percent, between 0 and 100
/// (a volume boosted above 100 is not raised further). Returns the new one.
pub fn step_volume(delta: i32) -> Option<u16> {
    let sinks = parse_sinks(&pactl(&["-f", "json", "list", "sinks"])?);
    let default = pactl(&["get-default-sink"])?.trim().to_string();
    let current = sinks.iter().find(|s| s.output.name == default)?.volume;
    let next = stepped(current, delta);
    set_volume(next);
    Some(next)
}

fn stepped(current: u16, delta: i32) -> u16 {
    let top = i32::from(current).max(100);
    (i32::from(current) + delta).clamp(0, top) as u16
}

pub fn set_muted(muted: bool) {
    pactl(&["set-sink-mute", "@DEFAULT_SINK@", if muted { "1" } else { "0" }]);
}

pub fn set_default_output(name: &str) {
    pactl(&["set-default-sink", name]);
}

/// Makes `name` (a source of [`AudioState::inputs`]) the microphone.
pub fn set_default_input(name: &str) {
    pactl(&["set-default-source", name]);
}

pub fn set_mic_muted(muted: bool) {
    pactl(&["set-source-mute", "@DEFAULT_SOURCE@", if muted { "1" } else { "0" }]);
}

/// Sets the volume of every stream the game plays (and unmutes them).
pub fn set_game_volume(game_pid: u32, percent: u16) {
    for s in game_streams(game_pid) {
        let index = s.index.to_string();
        pactl(&["set-sink-input-volume", &index, &format!("{percent}%")]);
        pactl(&["set-sink-input-mute", &index, "0"]);
    }
}

pub fn set_game_muted(game_pid: u32, muted: bool) {
    for s in game_streams(game_pid) {
        pactl(&["set-sink-input-mute", &s.index.to_string(), if muted { "1" } else { "0" }]);
    }
}

/// The names gpu-screen-recorder's `app:` finds the game's playing streams
/// by (`application.name`, else `node.name`), without repeats.
pub fn game_stream_names(game_pid: u32, steam_app_id: Option<&str>) -> Vec<String> {
    let streams = sink_inputs();
    if streams.is_empty() {
        return Vec::new();
    }
    let mut cache = ProcCache::default();
    let mut names: Vec<String> = Vec::new();
    for s in &streams {
        if s.pids.iter().any(|pid| cache.belongs_to_game(*pid, game_pid, steam_app_id)) {
            if let Some(app) = s.app.as_ref().filter(|a| !names.iter().any(|n| n.eq_ignore_ascii_case(a))) {
                names.push(app.clone());
            }
        }
    }
    names
}

fn game_streams(game_pid: u32) -> Vec<SinkInput> {
    let mut cache = ProcCache::default();
    sink_inputs().into_iter().filter(|s| s.pids.iter().any(|pid| cache.belongs_to(*pid, game_pid))).collect()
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

struct Sink {
    output: Output,
    volume: u16,
    muted: bool,
}

fn parse_sinks(json: &str) -> Vec<Sink> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    items
        .iter()
        .filter_map(|s| {
            let name = s.get("name")?.as_str()?.to_string();
            let description = s.get("description").and_then(Value::as_str).unwrap_or(&name).to_string();
            Some(Sink {
                output: Output { name, description },
                volume: average_percent(s.get("volume")),
                muted: s.get("mute").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect()
}

fn parse_sources(json: &str) -> Vec<Output> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    items
        .iter()
        .filter_map(|s| {
            let name = s.get("name")?.as_str()?.to_string();
            let class = s.get("properties").and_then(|p| p.get("device.class")).and_then(Value::as_str);
            if class == Some("monitor") || name.ends_with(".monitor") {
                return None;
            }
            let description = s.get("description").and_then(Value::as_str).unwrap_or(&name).to_string();
            Some(Output { name, description })
        })
        .collect()
}

struct SinkInput {
    index: u32,
    pids: Vec<u32>,
    name: String,
    app: Option<String>,
    binary: String,
    role: String,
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
                role: prop("media.role").unwrap_or_default().to_string(),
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

fn parse_mute(text: &str) -> Option<bool> {
    match text.trim().strip_prefix("Mute:")?.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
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
        let s = parse_sinks(SINKS);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].output.description, "Arctis 7 Game");
        assert_eq!(s[0].volume, 71, "channels are averaged and rounded");
        assert!(!s[0].muted);
        assert_eq!(s[1].output.description, s[1].output.name, "no description: the name");
        assert!(s[1].muted);
        assert!(parse_sinks("not json").is_empty());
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
        assert_eq!(parse_mute("Mute: yes\n"), Some(true));
        assert_eq!(parse_mute("Mute: no"), Some(false));
        assert_eq!(parse_mute("Failure"), None);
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
