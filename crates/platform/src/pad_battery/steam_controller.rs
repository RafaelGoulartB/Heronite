//! Valve's Steam Controllers (BatteryHub's `steam_controller.cpp`), read on
//! their vendor collection (page `FF00`), which sends battery reports among
//! its others. The driver only listens.

use std::io;
use std::time::{Duration, Instant};

use super::{Driver, Reading};
use crate::hid::{Collection, Device};

const VENDOR: u16 = 0x28DE;
const RECEIVER_2015: u16 = 0x1142;
const PUCK: u16 = 0x1304;

pub(super) const DRIVERS: &[Driver] = &[Driver { model, read }];

const BUDGET: Duration = Duration::from_millis(2000);
const SLOT_WAIT: Duration = Duration::from_millis(250);

fn model(vendor: u16, product: u16) -> Option<&'static str> {
    (vendor == VENDOR && matches!(product, RECEIVER_2015 | 0x1302 | 0x1303 | PUCK | 0x1305)).then_some("Steam Controller")
}

fn read(vendor: u16, product: u16, collections: &[Collection]) -> io::Result<Option<Reading>> {
    let deadline = Instant::now() + BUDGET;
    let parse = if product == RECEIVER_2015 { parse_2015 } else { parse_2026 };
    let puck = product == PUCK;
    let slots: Vec<&Collection> = collections
        .iter()
        .filter(|c| c.vendor == vendor && c.product == product && c.usage_page == 0xFF00 && c.input_len >= 15 && (!puck || c.usage == 0x01))
        .collect();
    let (mut failed, mut listened) = (None, false);
    for (i, slot) in slots.iter().enumerate() {
        // An empty slot keeps no more than its share of what is left.
        let Some(left) = deadline.checked_duration_since(Instant::now()) else { break };
        let end = Instant::now() + left / (slots.len() - i) as u32;
        match listen(slot, puck, parse, end) {
            Ok(Some(reading)) => return Ok(Some(reading)),
            Ok(None) => listened = true,
            Err(e) => {
                failed.get_or_insert(e);
            }
        }
    }
    // An error only when no slot could be listened to.
    match failed {
        Some(e) if !listened => Err(e),
        _ => Ok(None),
    }
}

fn listen(slot: &Collection, puck: bool, parse: fn(&[u8]) -> Option<Reading>, end: Instant) -> io::Result<Option<Reading>> {
    let device = Device::open_read_only(slot)?;
    let mut first = true;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let wait = if puck && first { left.min(SLOT_WAIT) } else { left };
        let Some(report) = device.read(wait)? else {
            if puck && first {
                return Ok(None);
            }
            continue;
        };
        first = false;
        if let Some(reading) = parse(&report) {
            return Ok(Some(reading));
        }
    }
    Ok(None)
}

/// A report of the 2015 controller's receiver (`[0]` its id, `01`); only the
/// battery event tells.
fn parse_2015(report: &[u8]) -> Option<Reading> {
    match report {
        [0x01, 0x00, 0x04, 11, rest @ ..] if rest.len() >= 11 && rest[10] <= 100 => Some(Reading { percent: rest[10], charging: false }),
        _ => None,
    }
}

/// A report of the 2026 controller (`[0]` its id); only report `43` tells.
fn parse_2026(report: &[u8]) -> Option<Reading> {
    match report {
        [0x43, state, percent, ..] if report.len() >= 15 && *percent <= 100 => Some(Reading { percent: *percent, charging: *state == 2 }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    fn padded(start: &[u8]) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[..start.len()].copy_from_slice(start);
        r
    }

    fn event_2015(percent: u8) -> Vec<u8> {
        let mut r = padded(&[0x01, 0x00, 0x04, 11]);
        r[14] = percent;
        r
    }

    fn reading(percent: u8, charging: bool) -> Option<Reading> {
        Some(Reading { percent, charging })
    }

    #[test]
    fn the_2015_controller_tells_it_in_its_battery_event() {
        assert_eq!(parse_2015(&event_2015(87)), reading(87, false));
        assert_eq!(parse_2015(&event_2015(100)), reading(100, false));
        assert_eq!(parse_2015(&event_2015(101)), None);
        assert_eq!(parse_2015(&event_2015(87)[..14]), None, "too short");
        assert_eq!(parse_2015(&padded(&[0x01, 0x00, 0x01, 0x3C])), None);
        assert_eq!(parse_2015(&padded(&[0x01, 0x00, 0x03, 0x01])), None);
        let mut length = event_2015(87);
        length[3] = 12;
        assert_eq!(parse_2015(&length), None, "another payload length");
    }

    #[test]
    fn the_2026_controller_tells_it_in_report_43() {
        assert_eq!(parse_2026(&padded(&[0x43, 0x01, 64])), reading(64, false));
        assert_eq!(parse_2026(&padded(&[0x43, 0x02, 64])), reading(64, true));
        assert_eq!(parse_2026(&padded(&[0x43, 0x00, 100])), reading(100, false));
        assert_eq!(parse_2026(&padded(&[0x43, 0x02, 0xFF])), None);
        assert_eq!(parse_2026(&padded(&[0x42, 0x02, 64])), None, "another report");
        assert_eq!(parse_2026(&padded(&[0x43, 0x02, 64])[..14]), None, "too short");
    }
}
