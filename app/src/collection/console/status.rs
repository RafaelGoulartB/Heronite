//! The status icons of the top bar: the controller with its battery,
//! Bluetooth, the network and the computer's battery.

use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_overlay::controller::{self, Battery as PadBattery};
use heronite_platform::system_status::{self, Battery, Bluetooth, Network, SystemStatus};

use super::super::CollectionView;
use super::audio_output;
use crate::console::kit::{self, u};
use crate::console::look;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

const SYSTEM_EVERY: Duration = Duration::from_secs(10);
/// Asking a controller for its battery can take it a couple of seconds.
const PAD_EVERY: Duration = Duration::from_secs(60);

/// At this charge or under it, a battery that is not charging is drawn as a warning.
const LOW: u8 = 15;

// Design px.
const ICON: f32 = 20.;
const ITEM_GAP: f32 = 16.;
const PERCENT_GAP: f32 = 5.;
const PERCENT_SIZE: f32 = 14.;
/// See [`CollectionView::top_bar_crowded`].
const CROWDED: f32 = 60.;

#[derive(Default)]
pub(super) struct StatusUi {
    system: SystemStatus,
    pad: Option<PadBattery>,
    /// Reads them while console mode is on.
    task: Option<Task<()>>,
}

/// `HERONITE_DEBUG_STATUS=battery:34,charging,wifi:60,bluetooth:connected,pad:70`
/// shows these instead of what the computer has (`wired`, `offline`,
/// `bluetooth:on`).
fn debug_status() -> Option<(SystemStatus, Option<PadBattery>)> {
    Some(parse_debug(&crate::env::value("HERONITE_DEBUG_STATUS")?))
}

fn parse_debug(text: &str) -> (SystemStatus, Option<PadBattery>) {
    let (mut system, mut pad) = (SystemStatus::default(), None);
    let charging = text.split(',').any(|part| part.trim() == "charging");
    for part in text.split(',') {
        let (what, value) = part.trim().split_once(':').unwrap_or((part.trim(), ""));
        let percent = value.parse::<u8>().ok().map(|p| p.min(100));
        match what {
            "battery" => system.battery = percent.map(|percent| Battery { percent, charging }),
            "wifi" => system.network = Some(Network::Wifi(percent)),
            "wired" => system.network = Some(Network::Wired),
            "offline" => system.network = Some(Network::Offline),
            "bluetooth" => system.bluetooth = Some(if value == "connected" { Bluetooth::Connected } else { Bluetooth::On }),
            "pad" => pad = percent.map(|percent| PadBattery { percent, charging: false }),
            _ => {}
        }
    }
    (system, pad)
}

fn network_icon(network: Network) -> Icon {
    match network {
        Network::Offline => Icon::WifiOff,
        Network::Wired => Icon::Lan,
        Network::Wifi(Some(0..=33)) => Icon::Wifi1Bar,
        Network::Wifi(Some(34..=66)) => Icon::Wifi2Bar,
        Network::Wifi(_) => Icon::Wifi,
    }
}

fn battery_icon(percent: u8, charging: bool) -> Icon {
    match percent {
        _ if charging => Icon::BatteryChargingFull,
        0..=20 => Icon::Battery1Bar,
        21..=55 => Icon::Battery3Bar,
        56..=90 => Icon::Battery5Bar,
        _ => Icon::BatteryFull,
    }
}

/// Read over any game's art, like the tabs beside them.
fn plain_colour() -> Hsla {
    kit::ink(0.72)
}

fn battery_colour(percent: u8, charging: bool) -> Hsla {
    if percent <= LOW && !charging {
        theme::warning().into()
    } else {
        plain_colour()
    }
}

/// An icon, with a battery's charge after it.
struct Item {
    icon: Icon,
    /// Drawn faint behind it: what a weak signal lacks.
    behind: Option<Icon>,
    percent: Option<u8>,
    colour: Hsla,
}

impl CollectionView {
    /// Reads the status now, then every now and then. Called again when a
    /// controller comes or goes, for its battery.
    pub(super) fn start_console_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.console.status.pad = None;
        if let Some((system, pad)) = debug_status() {
            (self.console.status.system, self.console.status.pad) = (system, pad);
            return;
        }
        self.console.status.task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut pad_read: Option<Instant> = None;
            let mut first = true;
            loop {
                // Nothing is read while a game (or anything else) is in front.
                let wanted = this.update_in(cx, |this, window, _| {
                    let shown = first || (window.is_window_active() && look::theme().interface.status_icons);
                    shown.then(|| this.console.controller.is_some())
                });
                let Ok(wanted) = wanted else { break };
                if let Some(has_pad) = wanted {
                    first = false;
                    let system = cx.background_spawn(async { system_status::read() }).await;
                    let shown = this.update(cx, |this, cx| {
                        if this.console.status.system != system {
                            this.console.status.system = system;
                            cx.notify();
                        }
                    });
                    if shown.is_err() {
                        break;
                    }
                    if has_pad && pad_read.is_none_or(|at| at.elapsed() >= PAD_EVERY) {
                        pad_read = Some(Instant::now());
                        let pad = cx.background_spawn(async { read_pad() }).await;
                        this.update(cx, |this, cx| {
                            if this.console.status.pad != pad {
                                this.console.status.pad = pad;
                                cx.notify();
                            }
                        })
                        .ok();
                    }
                }
                cx.background_executor().timer(SYSTEM_EVERY).await;
            }
        }));
    }

    /// What the theme shows, in order.
    fn status_items(&self) -> Vec<Item> {
        if !look::theme().interface.status_icons {
            return Vec::new();
        }
        let StatusUi { system, pad, .. } = &self.console.status;
        let has_pad = self.console.controller.is_some() || pad.is_some();
        let pad = has_pad.then(|| Item {
            icon: Icon::SportsEsports,
            behind: None,
            percent: pad.map(|b| b.percent),
            colour: pad.map_or_else(plain_colour, |b| battery_colour(b.percent, b.charging)),
        });
        let bluetooth = system.bluetooth.map(|b| match b {
            Bluetooth::On => Icon::Bluetooth,
            Bluetooth::Connected => Icon::BluetoothConnected,
        });
        let plain = |icon| Item { icon, behind: None, percent: None, colour: plain_colour() };
        let network = system.network.map(|n| {
            let icon = network_icon(n);
            Item { behind: matches!(icon, Icon::Wifi1Bar | Icon::Wifi2Bar).then_some(Icon::Wifi), ..plain(icon) }
        });
        let battery = system.battery.map(|Battery { percent, charging }| Item {
            icon: battery_icon(percent, charging),
            behind: None,
            percent: Some(percent),
            colour: battery_colour(percent, charging),
        });
        [pad, bluetooth.map(plain), network, battery].into_iter().flatten().collect()
    }

    /// The icons, left of the clock; `None` when there is nothing to show.
    pub(super) fn console_status_icons(&self) -> Option<Div> {
        let items = self.status_items();
        let draw = |i: Item| {
            let percent =
                i.percent.map(|p| div().text_size(u(PERCENT_SIZE)).text_color(i.colour).whitespace_nowrap().child(format!("{p}%")));
            let faint = i.behind.map(|b| div().absolute().inset_0().opacity(0.35).child(icon(b, u(ICON), i.colour)));
            let picture = div().relative().children(faint).child(icon(i.icon, u(ICON), i.colour));
            div().flex().flex_none().items_center().gap(u(PERCENT_GAP)).child(picture).children(percent)
        };
        // They leave with the clock when the page of a Spotlight tab rises.
        let shown = 1. - self.spotlight_lift().unwrap_or(0.).clamp(0., 1.);
        let audio = self.show_audio_output_button() && shown > 0.05;
        (audio || !items.is_empty()).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(u(ITEM_GAP))
                .opacity(shown)
                .children(items.into_iter().map(draw))
                .when(audio, |d| d.child(audio_output::button(self.audio_outputs_open())))
        })
    }

    /// About how wide the icons are, design px.
    pub(super) fn console_status_width(&self) -> f32 {
        let items = self.status_items();
        let width = |i: &Item| ICON + i.percent.map_or(0., |p| PERCENT_GAP + kit::text_w(format!("{p}%").len(), PERCENT_SIZE));
        let audio = self.show_audio_output_button();
        let count = items.len() + usize::from(audio);
        let button = if audio { audio_output::button_width() } else { 0. };
        items.iter().map(width).sum::<f32>() + button + ITEM_GAP * count.saturating_sub(1) as f32
    }

    /// Below the design width, the activity pill can overlap centred tabs
    /// even without status icons. In either case put it below the bar.
    pub(super) fn top_bar_crowded(&self) -> bool {
        self.tabs_centred() && (kit::vw() < 1280. || self.console_status_width() > CROWDED)
    }
}

/// The battery of the first controller that tells one, as the overlay shows it.
fn read_pad() -> Option<PadBattery> {
    heronite_overlay::input::list_controllers().iter().find_map(|c| controller::battery(&c.id))
}

#[cfg(test)]
mod tests {
    use super::{battery_icon, network_icon, parse_debug, Battery, Bluetooth, Icon, Network, SystemStatus};

    #[test]
    fn icons_follow_the_signal_and_the_charge() {
        assert_eq!(network_icon(Network::Wifi(Some(20))), Icon::Wifi1Bar);
        assert_eq!(network_icon(Network::Wifi(Some(60))), Icon::Wifi2Bar);
        assert_eq!(network_icon(Network::Wifi(Some(100))), Icon::Wifi);
        assert_eq!(network_icon(Network::Wifi(None)), Icon::Wifi, "a signal nobody told is not a weak one");
        assert_eq!(battery_icon(5, false), Icon::Battery1Bar);
        assert_eq!(battery_icon(5, true), Icon::BatteryChargingFull);
        assert_eq!(battery_icon(100, false), Icon::BatteryFull);
    }

    #[test]
    fn a_debug_status_is_read() {
        let (system, pad) = parse_debug("battery:34, wifi:60,bluetooth:connected,pad:70");
        assert_eq!(system.battery, Some(Battery { percent: 34, charging: false }));
        assert_eq!(system.network, Some(Network::Wifi(Some(60))));
        assert_eq!(system.bluetooth, Some(Bluetooth::Connected));
        assert_eq!(pad.map(|p| p.percent), Some(70));
        assert_eq!(parse_debug("charging,battery:9").0.battery, Some(Battery { percent: 9, charging: true }));
        assert_eq!(parse_debug("offline").0, SystemStatus { network: Some(Network::Offline), ..Default::default() });
    }
}
