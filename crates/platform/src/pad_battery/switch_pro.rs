//! Nintendo Switch Pro controllers and those that pass for one (`057E:2009`),
//! the GameSir Tarantula Pro on its 2.4 GHz receiver in Switch mode too
//! (BatteryHub's `switch_pro.cpp`).

use std::io;
use std::time::{Duration, Instant};

use super::{Driver, Reading};
use crate::hid::{Collection, Device};

const VENDOR: u16 = 0x057E;
const PRODUCT: u16 = 0x2009;

pub(super) const DRIVERS: &[Driver] = &[Driver { model, read }];

const LISTEN: Duration = Duration::from_millis(350);
const BUDGET: Duration = Duration::from_millis(2000);

fn model(vendor: u16, product: u16) -> Option<&'static str> {
    (vendor == VENDOR && product == PRODUCT).then_some("Nintendo Switch Pro Controller")
}

fn read(vendor: u16, product: u16, collections: &[Collection]) -> io::Result<Option<Reading>> {
    let deadline = Instant::now() + BUDGET;
    // The joystick or gamepad collection of each controller.
    let gamepads = collections.iter().filter(|c| {
        c.vendor == vendor && c.product == product && c.usage_page == 0x01 && matches!(c.usage, 0x04 | 0x05) && c.input_len >= 13
    });
    let (mut failed, mut listened) = (None, false);
    for collection in gamepads {
        match listen(collection, deadline) {
            Ok(Some(reading)) => return Ok(Some(reading)),
            Ok(None) => listened = true,
            Err(e) => {
                failed.get_or_insert(e);
            }
        }
    }
    // An error only when no controller could be listened to.
    match failed {
        Some(e) if !listened => Err(e),
        _ => Ok(None),
    }
}

fn listen(collection: &Collection, deadline: Instant) -> io::Result<Option<Reading>> {
    let device = Device::open_read_only(collection)?;
    let end = deadline.min(Instant::now() + LISTEN);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let Some(report) = device.read(left)? else { break };
        if let Some(reading) = parse_full_report(&report) {
            return Ok(Some(reading));
        }
    }
    Ok(None)
}

fn parse_full_report(report: &[u8]) -> Option<Reading> {
    if report.len() < 13 || report[0] != 0x30 {
        return None;
    }
    let level = (report[2] & 0xE0) >> 5;
    if level > 4 {
        return None;
    }
    // Charging stops counting once full.
    Some(Reading { percent: 25 * level, charging: report[2] & 0x10 != 0 && level < 4 })
}

#[cfg(test)]
mod tests {

    use super::*;

    fn report(id: u8, battery: u8) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        (r[0], r[1], r[2]) = (id, 0x5A, battery);
        r
    }

    fn reading(percent: u8, charging: bool) -> Option<Reading> {
        Some(Reading { percent, charging })
    }

    #[test]
    fn the_full_report_tells_the_level() {
        assert_eq!(parse_full_report(&report(0x30, 0x0E)), reading(0, false));
        assert_eq!(parse_full_report(&report(0x30, 0x20)), reading(25, false));
        assert_eq!(parse_full_report(&report(0x30, 0x4E)), reading(50, false));
        assert_eq!(parse_full_report(&report(0x30, 0x60)), reading(75, false));
        assert_eq!(parse_full_report(&report(0x30, 0x8E)), reading(100, false));
    }

    #[test]
    fn charging_is_bit_4_until_full() {
        assert_eq!(parse_full_report(&report(0x30, 0x51)), reading(50, true));
        assert_eq!(parse_full_report(&report(0x30, 0x91)), reading(100, false));
    }
}
