//! GameSir Tarantula Pro and NovaPro (sold as Super Nova, `T4NPro`), which
//! XInput sees as wired Xbox 360 pads, read with the "device info" frame of
//! GameSir's SAPJoy library (BatteryHub's `gamesir_sapjoy.cpp` and
//! `gamesir_sapjoy_protocol.cpp`, `docs/gamesir_sapjoy.md`).

use std::io;
use std::time::{Duration, Instant};

use super::gamesir::VENDOR;
use super::{Driver, Reading};
use crate::hid::{Collection, Device};

pub(super) const DRIVERS: &[Driver] = &[Driver { model, read }];

const DEVICE_INFO: [u8; 4] = [0x07, 0x03, 0x0A, 0x01];

const WAIT: Duration = Duration::from_millis(900);
const WRITE_WAIT: Duration = Duration::from_millis(500);

fn model(vendor: u16, product: u16) -> Option<&'static str> {
    if vendor != VENDOR {
        return None;
    }
    match product {
        // On the cable.
        0x100E => Some("GameSir NovaPro"),
        // The receiver of both, which tell the same frame.
        0x103E => Some("GameSir NovaPro / Tarantula Pro"),
        0x1050 => Some("GameSir Tarantula Pro"),
        _ => None,
    }
}

fn is_sapjoy(c: &Collection, vendor: u16, product: u16) -> bool {
    c.vendor == vendor && c.product == product && c.usage_page == 0xFFA0 && c.output_len == 32 && c.input_len == 64 && c.feature_len == 0
}

fn read(vendor: u16, product: u16, collections: &[Collection]) -> io::Result<Option<Reading>> {
    let Some(collection) = collections.iter().find(|c| is_sapjoy(c, vendor, product)) else { return Ok(None) };
    let device = Device::open(collection)?;
    device.flush();
    if !device.write(&DEVICE_INFO, WRITE_WAIT)? {
        return Ok(None);
    }
    let deadline = Instant::now() + WAIT;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Some(report) = device.read(left)? else { break };
        match parse_device_info(&report) {
            Some(Reply::Battery(reading)) => return Ok(Some(reading)),
            Some(Reply::NoPercentage) => return Ok(None),
            None => {}
        }
    }
    Ok(None)
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Battery(Reading),
    NoPercentage,
}

fn parse_device_info(report: &[u8]) -> Option<Reply> {
    // Byte 14 (the type) is the last field: a shorter report is no reply.
    if report.len() < 15 || report[0] != 0x06 || report[2] != 0x0A || report[3] != 0x01 {
        return None;
    }
    // The length counts itself and leaves the report id out.
    let len = usize::from(report[1]);
    if len < 14 || len + 1 > report.len() {
        return None;
    }
    Some(match report[13] {
        0xFF => Reply::NoPercentage,
        percent => Reply::Battery(Reading { percent: percent.min(100), charging: false }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(battery: u8) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[..7].copy_from_slice(&[0x06, 0x0E, 0x0A, 0x01, 0x03, 0x01, 0x16]);
        r[7..13].copy_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);
        r[13] = battery;
        r
    }

    fn battery(percent: u8) -> Option<Reply> {
        Some(Reply::Battery(Reading { percent, charging: false }))
    }

    #[test]
    fn the_device_info_tells_the_battery() {
        assert_eq!(parse_device_info(&reply(0x60)), battery(96));
        assert_eq!(parse_device_info(&reply(0)), battery(0));
        assert_eq!(parse_device_info(&reply(100)), battery(100));
        assert_eq!(parse_device_info(&reply(0xD0)), battery(100), "above 100 is clamped, not rejected");
        assert_eq!(parse_device_info(&reply(0xFF)), Some(Reply::NoPercentage), "charging");
    }

    #[test]
    fn only_the_reply_among_the_noise_is_taken() {
        let mut other_command = reply(96);
        other_command[2] = 0x03;
        let mut too_long = reply(96);
        too_long[1] = 64;
        let frames = [vec![0u8; 5], other_command, too_long, reply(96)];
        let first = frames.iter().find_map(|f| parse_device_info(f));
        assert_eq!(first, battery(96));
    }
}
