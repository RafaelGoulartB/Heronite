//! GameSir controllers in XInput mode on their 2.4 GHz receiver or a cable,
//! read on GameSir's own HID channel (BatteryHub's `gamesir.cpp`).

use std::io;
use std::time::{Duration, Instant};

use super::{Driver, Reading};
use crate::hid::{Collection, Device};

pub(super) const VENDOR: u16 = 0x3537;

pub(super) const DRIVERS: &[Driver] = &[Driver { model: cyclone_model, read: read_cyclone }, Driver { model: nova_model, read: read_nova }];

const WAIT: Duration = Duration::from_millis(1500);
const WRITE_WAIT: Duration = Duration::from_millis(500);

fn cyclone_model(vendor: u16, product: u16) -> Option<&'static str> {
    if vendor != VENDOR {
        return None;
    }
    match product {
        // On its receiver, on the cable.
        0x10C6 | 0x10C5 => Some("GameSir G7 Pro 8K"),
        // Linked to its receiver, or on the cable.
        0x100B => Some("GameSir Cyclone 2"),
        _ => None,
    }
}

fn nova_model(vendor: u16, product: u16) -> Option<&'static str> {
    // 1098: receiver with a pad linked; 100F: Nova 2 Lite on a cable;
    // 1040: Nova Lite 2 receiver (BatteryHub issue #47, untested there).
    (vendor == VENDOR && matches!(product, 0x1098 | 0x100F | 0x1040)).then_some("GameSir Nova")
}

fn read_cyclone(vendor: u16, product: u16, collections: &[Collection]) -> io::Result<Option<Reading>> {
    let found = collections.iter().find(|c| {
        c.vendor == vendor && c.product == product && c.usage_page == 0xFFF0 && c.usage == 0x0040 && c.output_len >= 3 && c.input_len >= 37
    });
    let Some(collection) = found else { return Ok(None) };
    let device = Device::open(collection)?;
    device.flush();
    if !device.write(&[0x0F, 0x03], WRITE_WAIT)? {
        return Ok(None);
    }
    first_reply(&device, WAIT, parse_cyclone)
}

fn read_nova(vendor: u16, product: u16, collections: &[Collection]) -> io::Result<Option<Reading>> {
    let found = collections.iter().find(|c| c.vendor == vendor && c.product == product && c.usage_page == 0xFF7A && c.output_len >= 3);
    let Some(collection) = found else { return Ok(None) };
    let device = Device::open(collection)?;
    device.flush();
    // Report id 0: the collection does not number its reports.
    if !device.write(&[0x00, 0x01, 0x01], WRITE_WAIT)? {
        return Ok(None);
    }
    first_reply(&device, WAIT, parse_nova)
}

pub(super) fn first_reply(device: &Device, wait: Duration, parse: fn(&[u8]) -> Option<Reply>) -> io::Result<Option<Reading>> {
    let deadline = Instant::now() + wait;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Some(report) = device.read(left)? else { break };
        match parse(&report) {
            Some(Reply::Battery(reading)) => return Ok(Some(reading)),
            Some(Reply::NoPercentage) => return Ok(None),
            None => {}
        }
    }
    Ok(None)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reply {
    Battery(Reading),
    NoPercentage,
}

fn parse_cyclone(report: &[u8]) -> Option<Reply> {
    if report.first() != Some(&0x12) {
        return None;
    }
    let (&charging, &percent) = (report.get(35)?, report.get(36)?);
    (percent <= 100).then_some(Reply::Battery(Reading { percent, charging: charging == 1 }))
}

fn parse_nova(report: &[u8]) -> Option<Reply> {
    if report.first() != Some(&0x01) {
        return None;
    }
    match *report.get(18)? {
        0xFF => Some(Reply::NoPercentage),
        percent if percent <= 100 => Some(Reply::Battery(Reading { percent, charging: false })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECEIVER: &str = "12-80-80-80-80-0F-00-00-00-00-CE-CA-00-FF-FF-FE-FF-03-00-F3-FF-4D-20-2E-FF-00-BB-1F-CE-D7-0A-00-00-00-00-00-64-00-00-00-00-00-00-00-00-00-00-00-00-00-00-00-00-00-7C-7F-85-7E-0F-0C-00-06-03-00";
    const CABLE: &str = "12-80-80-80-80-0F-00-00-00-00-7F-B1-00-FE-FF-03-00-FE-FF-E6-02-F6-1B-11-0B-00-DD-5B-E9-BA-1B-00-00-00-00-00-64-00-00-00-00-00-00-00-00-00-00-00-00-00-00-00-00-00-7C-7F-85-7E-0F-00-00-00-00-00";

    fn bytes(hex: &str) -> Vec<u8> {
        hex.split('-').map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    fn battery(percent: u8, charging: bool) -> Option<Reply> {
        Some(Reply::Battery(Reading { percent, charging }))
    }

    #[test]
    fn the_cyclone_family_tells_it_in_report_12() {
        assert_eq!(parse_cyclone(&bytes(RECEIVER)), battery(100, false));
        assert_eq!(parse_cyclone(&bytes(CABLE)), battery(100, false));
        let mut low = bytes(RECEIVER);
        (low[35], low[36]) = (1, 42);
        assert_eq!(parse_cyclone(&low), battery(42, true));
        let mut other = bytes(RECEIVER);
        other[0] = 0x10;
        assert_eq!(parse_cyclone(&other), None, "the event reports carry no battery");
        let mut odd = bytes(RECEIVER);
        odd[36] = 0xFF;
        assert_eq!(parse_cyclone(&odd), None);
        assert_eq!(parse_cyclone(&bytes(RECEIVER)[..36]), None, "too short");
    }

    #[test]
    fn a_nova_tells_it_in_its_device_info() {
        let mut info = vec![0u8; 64];
        info[0] = 0x01;
        info[18] = 57;
        assert_eq!(parse_nova(&info), battery(57, false));
        info[18] = 0xFF;
        assert_eq!(parse_nova(&info), Some(Reply::NoPercentage));
        info[18] = 101;
        assert_eq!(parse_nova(&info), None);
        assert_eq!(parse_nova(&[0xF4, 0x00, 0x01]), None, "a state frame");
    }
}
