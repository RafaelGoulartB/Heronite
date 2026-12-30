use crate::overlay::labels;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::audio_prefs::{Device, MixerPrefs, Role, MAX_CHANNELS};
use heronite_i18n::tr;
use heronite_overlay::audio::{self, AudioState, Level};

use super::OverlayPanel;
use crate::console::kit::{self, u};
use crate::console::list::Row;
use crate::console::pointer::{self, Clickable};
use crate::console::Pad;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// The first visible line anchors the whole mixer, even without a system row.
pub const FIRST: &str = "mix-0";

const OUTPUT_CHARS: usize = 28;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Device(Device),
    Game,
    App(usize),
    Missing,
}

struct Line {
    label: SharedString,
    icon: Icon,
    target: Target,
    level: Option<Level>,
}

impl Line {
    fn unavailable(&self) -> &'static str {
        if self.target == Target::Game {
            tr!("No sound yet")
        } else {
            tr!("Unavailable")
        }
    }
}

/// The rows, their hit targets and controller navigation must have one order.
fn lines(prefs: &MixerPrefs, a: &AudioState, game: bool, home: bool) -> Vec<Line> {
    let mut lines = Vec::new();
    for channel in &prefs.channels {
        let (target, level) = if let Some(id) = a.assigned(channel) {
            let level = a.device(&id).and_then(|d| d.level);
            (Target::Device(id), level)
        } else if channel.role == Role::Game {
            if !game {
                continue;
            }
            (Target::Game, a.game)
        } else {
            (Target::Missing, None)
        };
        lines.push(Line {
            label: labels::channel_name(channel).to_owned().into(),
            icon: labels::audio_role(channel.role).1,
            target,
            level,
        });
    }
    let limit = if home { 4 } else { MAX_CHANNELS };
    if prefs.show_apps {
        let apps = a.apps.iter().enumerate().filter(|(_, app)| !prefs.hidden_apps.contains(&app.name));
        lines.extend(apps.take(limit.saturating_sub(lines.len())).map(|(i, app)| Line {
            label: app.name.clone().into(),
            icon: app_icon(app),
            target: Target::App(i),
            level: Some(app.level),
        }));
    }
    lines.truncate(limit);
    lines
}

fn row_id(i: usize) -> SharedString {
    format!("mix-{i}").into()
}

pub fn is_mixer(id: &str) -> bool {
    id.starts_with("mix-")
}

/// A globe for browsers, a play arrow for the rest.
fn app_icon(app: &audio::AppAudio) -> Icon {
    const BROWSERS: [&str; 10] = ["chrome", "chromium", "firefox", "zen", "brave", "vivaldi", "edge", "librewolf", "opera", "floorp"];
    let name = format!("{} {}", app.name.to_lowercase(), app.binary);
    if BROWSERS.iter().any(|b| name.contains(b)) {
        Icon::Language
    } else {
        Icon::PlayArrow
    }
}

pub fn short(name: &str) -> String {
    short_to(name, OUTPUT_CHARS)
}

/// A device name in a row's value: shorter, so the row's label keeps room.
pub fn short_row(name: &str) -> String {
    short_to(name, 20)
}

fn short_to(name: &str, chars: usize) -> String {
    if name.chars().count() <= chars {
        return name.to_string();
    }
    let cut: String = name.chars().take(chars - 1).collect();
    format!("{}…", cut.trim_end())
}

impl OverlayPanel {
    fn mixer_lines(&self, a: &AudioState) -> Vec<Line> {
        lines(&self.mixer, a, self.game.is_some(), self.tab() == super::Tab::Home)
    }

    fn mixer_line(&self, id: &str, a: &AudioState) -> Option<Line> {
        let index = id.strip_prefix("mix-")?.parse::<usize>().ok()?;
        self.mixer_lines(a).into_iter().nth(index)
    }

    pub(super) fn mixer_mute_action(&self, id: &str) -> Option<&'static str> {
        let state = self.data.audio.as_ref()?.as_ref()?;
        let level = self.mixer_line(id, state)?.level?;
        Some(if level.muted { tr!("Unmute") } else { tr!("Mute") })
    }

    pub(super) fn mixer_rows(&self, a: &AudioState) -> Vec<Row> {
        self.mixer_lines(a)
            .into_iter()
            .enumerate()
            .map(|(i, line)| match line.level {
                Some(v) => Row::number(row_id(i), line.label, i64::from(v.volume), 0, i64::from(v.volume.max(100)), self.volume_step, "%"),
                None => Row::info(row_id(i), line.label.clone(), line.unavailable()),
            })
            .collect()
    }

    pub(super) fn mixer_pad(&mut self, id: &str, pad: Pad, cx: &mut Context<Self>) -> bool {
        match pad {
            Pad::A => self.change_mix(id, None, cx),
            Pad::Y => self.next_output(cx),
            _ => return false,
        }
        true
    }

    /// A new volume, or a mute toggle. Resolve a fixed channel by name on
    /// this snapshot and pass that name, never a default or list position.
    pub(super) fn change_mix(&mut self, id: &str, volume: Option<u16>, cx: &mut Context<Self>) {
        let Some(Some(a)) = &self.data.audio else { return };
        let Some(line) = self.mixer_line(id, a) else { return };
        let Some(mut level) = line.level else { return };
        if let Some(volume) = volume {
            level.volume = volume;
            if !matches!(&line.target, Target::Device(d) if d.is_input()) {
                level.muted = false;
            }
        } else {
            level.muted = !level.muted;
        }
        if Some(level) == line.level {
            return;
        }
        match line.target {
            Target::Device(device) => self.change_device(device, level, volume.is_some(), cx),
            Target::Game => {
                let pid = self.game.as_ref().and_then(|g| g.game.pid);
                let steam = self.steam_app_id();
                self.set_audio(|a| a.game = Some(level));
                self.run_audio(
                    volume.map(|_| Target::Game),
                    move || match volume {
                        Some(v) => audio::set_game_volume(pid, steam.as_deref(), v),
                        None => audio::set_game_muted(pid, steam.as_deref(), level.muted),
                    },
                    cx,
                );
            }
            Target::App(i) => {
                let streams = a.apps[i].streams.clone();
                self.set_audio(|a| a.apps[i].level = level);
                self.run_audio(
                    volume.map(|_| Target::App(i)),
                    move || match volume {
                        Some(v) => audio::set_streams_volume(&streams, v),
                        None => audio::set_streams_muted(&streams, level.muted),
                    },
                    cx,
                );
            }
            Target::Missing => {}
        }
    }

    fn change_device(&mut self, device: Device, level: Level, set_volume: bool, cx: &mut Context<Self>) {
        self.set_audio(|a| {
            let devices = if device.is_input() { &mut a.inputs } else { &mut a.outputs };
            if let Some(output) = devices.iter_mut().find(|d| d.name == device.name()) {
                output.level = Some(level);
            }
        });
        self.run_audio(
            set_volume.then(|| Target::Device(device.clone())),
            move || {
                if set_volume {
                    audio::set_device_volume(&device, level.volume);
                } else {
                    audio::set_device_muted(&device, level.muted);
                }
            },
            cx,
        );
    }

    pub(super) fn mute_microphone(&mut self, muted: bool, cx: &mut Context<Self>) {
        let Some(mic) = self.data.audio.as_ref().and_then(Option::as_ref).and_then(AudioState::microphone) else { return };
        if let Some(level) = mic.level {
            self.change_device(Device::Input(mic.name.clone()), Level { muted, ..level }, false, cx);
        }
    }

    fn next_output(&mut self, cx: &mut Context<Self>) {
        let Some(Some(a)) = &self.data.audio else { return };
        let n = a.outputs.len();
        if n >= 2 {
            self.choose_output(a.default_output.map_or(0, |i| (i + 1) % n), cx);
        }
    }

    pub(super) fn choose_output(&mut self, index: usize, cx: &mut Context<Self>) {
        let name = self.set_audio(|a| {
            let output = a.outputs.get(index)?;
            a.default_output = Some(index);
            Some(output.name.clone())
        });
        if let Some(Some(name)) = name {
            self.run_audio(
                None,
                move || {
                    audio::set_default_output(&name);
                },
                cx,
            );
        }
    }

    fn mixer_click(&mut self, id: &str, k: f32, cx: &mut Context<Self>) {
        let rows = self.rows();
        let Some(i) = rows.iter().position(|r| r.id.as_ref() == id) else { return };
        self.nav.focus = i;
        self.grid = None;
        self.error = None;
        let to = (k * 100.).round().clamp(0., 100.) as u16;
        self.change_mix(id, Some(to), cx);
    }

    pub(super) fn render_mixer(
        &self,
        a: &AudioState,
        focus: Option<&str>,
        loading: bool,
        routes: &std::collections::HashMap<String, Vec<Pad>>,
    ) -> Div {
        let focused = focus.is_some();
        let line = |id: &str, item: Line| {
            let unavailable = item.unavailable();
            let (ic, label) = (item.icon, item.label);
            let level = item.level.map(|v| v.volume);
            let muted = item.level.is_some_and(|v| v.muted);
            let on = focus == Some(id);
            let route = routes.get(id).cloned();
            let mute: Vec<Pad> = route.clone().map(|r| r.into_iter().chain([Pad::A]).collect()).unwrap_or_default();
            let fg: Hsla = if focused { theme::console_on_focus().into() } else { theme::text_primary().into() };
            let fill = match (muted, focused) {
                (true, _) => theme::overlay_bar_muted(),
                (false, true) => theme::overlay_bar_focus(),
                (false, false) => theme::console_btn_x(),
            };
            let value = match level {
                _ if loading => "\u{2026}".to_string(),
                None => unavailable.to_string(),
                Some(_) if muted => tr!("Muted").to_string(),
                Some(v) => format!("{v}%"),
            };
            let frac = if loading { 0. } else { level.map_or(0., |v| (f32::from(v.min(100)) / 100.).clamp(0., 1.)) };
            let bar = div()
                .h(u(8.))
                .rounded_full()
                .bg(if focused { theme::black_a(0.14) } else { theme::white_a(0.14) })
                .child(div().h_full().w(relative(frac)).rounded_full().bg(fill));
            // Taller than the bar, so it is easy to hit; the level follows the click.
            let bar = div().relative().flex_1().py(u(8.)).my(u(-8.)).child(bar);
            let bar = match (&route, level) {
                (Some(_), Some(_)) if !loading => {
                    let (id, me) = (id.to_string(), self.me.clone());
                    pointer::on_click_at(bar, move |k, window, cx| {
                        let (me, id) = (me.clone(), id.clone());
                        window.defer(cx, move |_, cx| {
                            me.update(cx, |p, cx| {
                                crate::console::motion::press();
                                p.mixer_click(&id, k, cx);
                                cx.notify();
                            })
                            .ok();
                        });
                    })
                }
                _ => bar,
            };
            div()
                .flex()
                .items_center()
                .gap(u(12.))
                .px(u(12.))
                .py(u(10.))
                .rounded(u(12.))
                .when(on, |d| d.bg(theme::black_a(0.08)))
                .on_hover_pads(route.clone().unwrap_or_default())
                .on_pads(route.unwrap_or_default())
                .child(
                    div()
                        .child(icon(
                            if muted && ic == Icon::Mic {
                                Icon::MicOff
                            } else if muted {
                                Icon::VolumeOff
                            } else {
                                ic
                            },
                            u(20.),
                            fg,
                        ))
                        .on_pads(mute),
                )
                .child(div().w(u(108.)).flex_none().min_w_0().truncate().text_size(u(16.)).text_color(fg).child(label))
                .child(bar)
                .child(
                    div()
                        .w(u(if level.is_none() { 122. } else { 68. }))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .text_size(u(14.))
                        .font_weight(theme::W_BOLD)
                        .text_color(fg)
                        .truncate()
                        .child(value),
                )
        };
        // While loading, a placeholder keeps the line (and the block's height).
        let output = if loading {
            Some("\u{2026}".to_string())
        } else {
            a.default_output.and_then(|i| a.outputs.get(i)).map(|o| short(&o.description))
        };
        let muted_color: Hsla = if focused { theme::console_on_focus().into() } else { theme::text_muted().into() };
        let mut block = div()
            .relative()
            .flex()
            .flex_col()
            .gap(u(2.))
            .p(u(6.))
            .rounded(u(16.))
            .border_2()
            .children(self.mixer_lines(a).into_iter().enumerate().map(|(i, item)| line(&row_id(i), item)))
            .children(output.map(|o| {
                // A click switches to the next output (Y on the mixer); hover focuses the first row.
                let system = routes.get(FIRST).cloned();
                let switch = system
                    .clone()
                    .filter(|_| a.outputs.len() > 1 && !loading)
                    .map(|r| r.into_iter().chain([Pad::Y]).collect::<Vec<_>>())
                    .unwrap_or_default();
                div()
                    .on_hover_pads(system.unwrap_or_default())
                    .on_pads(switch)
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .px(u(12.))
                    .pt(u(4.))
                    .pb(u(6.))
                    .text_size(u(13.))
                    .text_color(muted_color)
                    .child(icon(Icon::Headphones, u(15.), muted_color))
                    .child(div().truncate().child(o))
                    .when(focused && a.outputs.len() > 1, |d| {
                        d.child(
                            div()
                                .ml_auto()
                                .rounded(u(6.))
                                .when(self.keyboard, |d| d.bg(theme::black_a(0.7)))
                                .child(self.glyph(crate::console::Btn::Y)),
                        )
                    })
            }));
        block = if focused {
            block.bg(theme::console_focus()).border_color(theme::white_a(0.55)).shadow(kit::shadow(0.45, 8., 24.))
        } else {
            block.bg(theme::white_a(0.05)).border_color(theme::white_a(0.06))
        };
        block
    }
}

#[cfg(test)]
mod tests {
    use super::{lines, AudioState, Device, Level, MixerPrefs, Role, Target};
    use heronite_data::audio_prefs::Channel;
    use heronite_overlay::audio::{AppAudio, Output};

    #[test]
    fn pinned_channels_win_over_detection_and_hidden_apps_keep_their_original_indices() {
        let prefs = MixerPrefs {
            channels: vec![
                Channel { role: Role::Game, name: "My game".into(), device: Some("game".into()) },
                Channel { role: Role::Chat, name: "Call".into(), device: Some("offline".into()) },
            ],
            hidden_apps: ["Player".to_owned()].into(),
            ..Default::default()
        };
        let app = |name: &str| AppAudio { name: name.into(), binary: String::new(), level: Level::default(), streams: vec![] };
        let device =
            Output { name: "game".into(), description: "Headset".into(), level: Some(Level { volume: 72, muted: false }), monitor: None };
        let state = AudioState { outputs: vec![device], apps: vec![app("Player"), app("Browser")], ..Default::default() };
        let rows = lines(&prefs, &state, false, false);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].label.as_ref(), "My game");
        assert_eq!(rows[0].target, Target::Device(Device::Output("game".into())));
        assert_eq!(rows[0].level.unwrap().volume, 72);
        assert_eq!(rows[1].level, None);
        assert_eq!(rows[2].target, Target::App(1));
        assert_eq!(lines(&MixerPrefs { show_apps: false, ..prefs }, &state, true, true).len(), 2);
    }
}
