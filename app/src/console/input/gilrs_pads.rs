use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};

use super::{PadButton, PadMsg, RawEvent, StickAxis, Translator};

/// The running thread; dropping it asks the thread to stop.
pub(super) struct Source {
    stop: Arc<AtomicBool>,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// `None` when the thread cannot start.
pub(super) fn start(tr: Translator) -> Option<(Source, UnboundedReceiver<PadMsg>)> {
    let (tx, rx) = unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("gamepad".into())
        .spawn(move || run(tx, flag, tr))
        .map_err(|e| log::warn!("gamepad thread: {e}"))
        .ok()?;
    Some((Source { stop }, rx))
}

/// Devices that only look like gamepads (the "joystick" interface of some wireless keyboards) have no south (A) button.
fn is_gamepad(pad: &gilrs::Gamepad<'_>) -> bool {
    has_south(pad) || is_numbered(pad)
}

fn has_south(pad: &gilrs::Gamepad<'_>) -> bool {
    pad.button_code(gilrs::Button::South).is_some()
}

/// What a numbered pad is called, whatever name it gives itself: the buttons shown follow the name.
const PRO_CONTROLLER: &str = "Nintendo Switch Pro Controller";

/// A Switch Pro Controller, in practice a clone, whose buttons only have numbers (`BTN_TRIGGER` onwards). gilrs names them
/// for the versions of the controller in its list, and drops the names for any other version; SDL, which games use, looks
/// again without the version.
fn is_numbered(pad: &gilrs::Gamepad<'_>) -> bool {
    is_numbered_pro(pad.uuid(), has_south(pad))
}

/// Over Bluetooth only: by cable the same numbers cover the timer and the battery of another report, not the buttons.
fn is_numbered_pro(uuid: [u8; 16], has_south: bool) -> bool {
    /// The bus (Bluetooth), the vendor and the product, as gilrs lays them out; the version follows.
    const ID: [u8; 12] = [0x05, 0, 0, 0, 0x7e, 0x05, 0, 0, 0x09, 0x20, 0, 0];
    uuid.starts_with(&ID) && !has_south
}

fn name(pad: &gilrs::Gamepad<'_>) -> String {
    if is_numbered(pad) { PRO_CONTROLLER } else { pad.name() }.to_string()
}

/// The button of an [`is_numbered`] pad, from gilrs' code for it: in the order of the controller's simple Bluetooth report
/// (0x3f), as gilrs has it for the version it knows.
fn numbered_button(code: u32) -> Option<PadButton> {
    use PadButton as B;
    /// `EV_KEY` and `BTN_TRIGGER`, the first button.
    const FIRST: u32 = 0x0001_0120;
    const ORDER: [Option<PadButton>; 13] = [
        // B, A, Y, X.
        Some(B::South),
        Some(B::East),
        Some(B::West),
        Some(B::North),
        Some(B::LB),
        Some(B::RB),
        Some(B::LT),
        Some(B::RT),
        Some(B::Select),
        Some(B::Start),
        // The sticks pressed in.
        None,
        None,
        Some(B::Guide),
    ];
    *ORDER.get(code.checked_sub(FIRST)? as usize)?
}

/// The button of an event: gilrs' name for it, or the number's on an [`is_numbered`] pad.
fn pressed(b: gilrs::Button, code: u32, numbered: bool) -> Option<PadButton> {
    button(b).or_else(|| if numbered { numbered_button(code) } else { None })
}

fn button(b: gilrs::Button) -> Option<PadButton> {
    use gilrs::Button as B;
    Some(match b {
        B::South => PadButton::South,
        B::East => PadButton::East,
        B::West => PadButton::West,
        B::North => PadButton::North,
        B::LeftTrigger => PadButton::LB,
        B::RightTrigger => PadButton::RB,
        B::LeftTrigger2 => PadButton::LT,
        B::RightTrigger2 => PadButton::RT,
        B::Start => PadButton::Start,
        B::Mode => PadButton::Guide,
        B::Select => PadButton::Select,
        B::DPadUp => PadButton::Up,
        B::DPadDown => PadButton::Down,
        B::DPadLeft => PadButton::Left,
        B::DPadRight => PadButton::Right,
        _ => return None,
    })
}

/// Kernel drivers that report the Xbox X and Y buttons by their letters, as `BTN_X` and `BTN_Y`, which the kernel also names `BTN_NORTH` and `BTN_WEST`.
const LETTER_DRIVERS: [&str; 1] = ["xpad"];

/// The pad's top and left buttons arrive swapped (see [`LETTER_DRIVERS`]).
fn swaps_north_west(pad: &gilrs::Gamepad<'_>) -> bool {
    pad.mapping_source() == gilrs::MappingSource::Driver
        && pad
            .vendor_id()
            .zip(pad.product_id())
            .and_then(|(v, p)| driver_of(Path::new("/sys/class/input"), v, p))
            .is_some_and(|d| LETTER_DRIVERS.contains(&d.as_str()))
}

/// The kernel driver of the input device with this USB vendor and product id, from sysfs (`<root>/<entry>/device/id/{vendor,product}` and the `device/device/driver` link).
fn driver_of(root: &Path, vendor: u16, product: u16) -> Option<String> {
    std::fs::read_dir(root).ok()?.flatten().find_map(|entry| {
        let dev = entry.path().join("device");
        let id = |f: &str| std::fs::read_to_string(dev.join("id").join(f)).ok().and_then(|s| u16::from_str_radix(s.trim(), 16).ok());
        if id("vendor") != Some(vendor) || id("product") != Some(product) {
            return None;
        }
        let driver = std::fs::read_link(dev.join("device").join("driver")).ok()?;
        Some(driver.file_name()?.to_string_lossy().into_owned())
    })
}

/// A button of a pad whose top and left buttons arrive swapped, put back.
fn face(b: PadButton, swapped: bool) -> PadButton {
    match (b, swapped) {
        (PadButton::North, true) => PadButton::West,
        (PadButton::West, true) => PadButton::North,
        _ => b,
    }
}

fn axis(a: gilrs::Axis) -> Option<StickAxis> {
    use gilrs::Axis as A;
    Some(match a {
        A::LeftStickX => StickAxis::LeftX,
        A::LeftStickY => StickAxis::LeftY,
        A::RightStickX => StickAxis::RightX,
        A::RightStickY => StickAxis::RightY,
        // Hat d-pads that are not mapped to buttons.
        A::DPadX => StickAxis::DPadX,
        A::DPadY => StickAxis::DPadY,
        _ => return None,
    })
}

fn run(tx: UnboundedSender<PadMsg>, stop: Arc<AtomicBool>, mut tr: Translator) {
    // No force feedback (nothing here rumbles): gilrs runs it on a thread that never ends.
    let mut gilrs = match gilrs::GilrsBuilder::new().with_force_feedback(false).build() {
        Ok(g) => g,
        Err(err) => {
            log::warn!("controllers unavailable: {err}");
            return;
        }
    };
    let send = |m: PadMsg| tx.unbounded_send(m).is_ok();
    // The pads whose top and left buttons arrive swapped.
    let mut swapped: HashSet<gilrs::GamepadId> = HashSet::new();
    for (id, pad) in gilrs.gamepads().filter(|(_, p)| is_gamepad(p)) {
        log::info!("controller: {}", name(&pad));
        if swaps_north_west(&pad) {
            log::info!("controller {}: X and Y read as the kernel names them, swapped back", pad.name());
            swapped.insert(id);
        }
        send(PadMsg::Connected(name(&pad), false));
    }
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        // Wake for the next repeat, or at least once a second to see `stop`.
        let timeout = tr.wait(now).unwrap_or(Duration::from_secs(1)).min(Duration::from_secs(1));
        let Some(ev) = gilrs.next_event_blocking(Some(timeout)) else {
            if let Some(m) = tr.tick(Instant::now()) {
                if !send(m) {
                    break;
                }
            }
            continue;
        };
        if !matches!(ev.event, gilrs::EventType::Disconnected) && !is_gamepad(&gilrs.gamepad(ev.id)) {
            continue;
        }
        use gilrs::EventType as E;
        let fixed = swapped.contains(&ev.id);
        let numbered = is_numbered(&gilrs.gamepad(ev.id));
        let raw = match ev.event {
            E::ButtonPressed(b, code) => pressed(b, code.into_u32(), numbered).map(|b| RawEvent::Button(face(b, fixed), true)),
            E::ButtonReleased(b, code) => pressed(b, code.into_u32(), numbered).map(|b| RawEvent::Button(face(b, fixed), false)),
            E::AxisChanged(a, v, _) => axis(a).map(|a| RawEvent::Axis(a, v)),
            E::Connected => {
                let pad = gilrs.gamepad(ev.id);
                let name = name(&pad);
                log::info!("controller connected: {name}");
                if swaps_north_west(&pad) {
                    log::info!("controller {name}: X and Y read as the kernel names them, swapped back");
                    swapped.insert(ev.id);
                }
                Some(RawEvent::Connected { name, plugged: true })
            }
            E::Disconnected => {
                swapped.remove(&ev.id);
                let remaining = gilrs.gamepads().find(|(_, p)| p.is_connected() && is_gamepad(p)).map(|(_, p)| name(&p));
                log::info!("controller disconnected; left: {remaining:?}");
                Some(RawEvent::Disconnected { remaining })
            }
            _ => None,
        };
        let Some(raw) = raw else { continue };
        let connection = matches!(raw, RawEvent::Connected { .. } | RawEvent::Disconnected { .. });
        // The theme is read per press, so a change applies at once.
        let swap = matches!(raw, RawEvent::Button(..)) && super::swap_ab();
        if let Some(m) = tr.event(raw, Instant::now(), swap) {
            // A listener that went away ends the thread; connection news are not worth stopping for (the next press finds out).
            if !send(m) && !connection {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gilrs_buttons_keep_their_presses() {
        use gilrs::Button as B;
        assert_eq!(button(B::South), Some(PadButton::South));
        assert_eq!(button(B::LeftTrigger), Some(PadButton::LB));
        assert_eq!(button(B::LeftTrigger2), Some(PadButton::LT));
        assert_eq!(button(B::Mode), Some(PadButton::Guide));
        assert_eq!(button(B::DPadLeft), Some(PadButton::Left));
        assert_eq!(button(B::C), None);
        assert_eq!(axis(gilrs::Axis::DPadY), Some(StickAxis::DPadY));
        assert_eq!(axis(gilrs::Axis::LeftZ), None);
    }

    #[test]
    fn only_a_bluetooth_pro_controller_without_named_buttons_is_numbered() {
        let uuid = |bus, vendor: u16, product: u16, version: u16| {
            let ([v0, v1], [p0, p1], [n0, n1]) = (vendor.to_le_bytes(), product.to_le_bytes(), version.to_le_bytes());
            [bus, 0, 0, 0, v0, v1, 0, 0, p0, p1, 0, 0, n0, n1, 0, 0]
        };
        assert!(is_numbered_pro(uuid(5, 0x057e, 0x2009, 0x0100), false));
        assert!(is_numbered_pro(uuid(5, 0x057e, 0x2009, 0x8001), false), "whatever the version");
        assert!(!is_numbered_pro(uuid(3, 0x057e, 0x2009, 0x0111), false), "by cable");
        assert!(!is_numbered_pro(uuid(5, 0x057e, 0x2009, 0x0100), true), "its buttons have names");
        assert!(!is_numbered_pro(uuid(5, 0x057e, 0x2006, 0x0100), false), "a Joy-Con");
        assert!(!is_numbered_pro(uuid(5, 0x1234, 0x2009, 0x0100), false));
    }

    #[test]
    fn numbered_buttons_are_read_on_numbered_pads_only() {
        let unknown = |n: u32, numbered| pressed(gilrs::Button::Unknown, 0x1_0120 + n, numbered);
        let read: Vec<_> = (0..14).map(|n| unknown(n, true)).collect();
        use PadButton as B;
        let named = [B::South, B::East, B::West, B::North, B::LB, B::RB, B::LT, B::RT, B::Select, B::Start].map(Some);
        assert_eq!(read[..10], named);
        assert_eq!(read[10..], [None, None, Some(B::Guide), None], "the sticks pressed in, Home, Capture");
        assert_eq!(unknown(0, false), None);
        assert_eq!(pressed(gilrs::Button::DPadUp, 0x1_0220, true), Some(B::Up));
        assert_eq!(pressed(gilrs::Button::Unknown, 0x3_0120, true), None, "an axis");
    }

    #[test]
    fn a_numbered_pad_confirms_with_its_a_as_nintendo_s_own_does() {
        use crate::console::{look::glyphs_for_controller, Pad};
        use heronite_data::console_theme::Glyphs;
        assert_eq!(glyphs_for_controller(PRO_CONTROLLER), Glyphs::Nintendo);
        let press = |n: u32| super::super::button_pad(numbered_button(0x1_0120 + n).unwrap(), true);
        assert_eq!([0, 1, 2, 3].map(press), [Pad::B, Pad::A, Pad::X, Pad::Y].map(Some), "B, A, Y, X as printed");
    }

    #[test]
    fn swapped_pads_get_their_top_and_left_buttons_back() {
        assert_eq!(face(PadButton::North, true), PadButton::West);
        assert_eq!(face(PadButton::West, true), PadButton::North);
        assert_eq!(face(PadButton::South, true), PadButton::South);
        assert_eq!(face(PadButton::North, false), PadButton::North);
    }
}
