//! 8BitDo controllers (vendor `2DC8`), read two ways (BatteryHub's
//! `eightbitdo.cpp`).

use std::io;
use std::time::{Duration, Instant};

use super::{Driver, Reading};
use crate::hid::{Collection, Device};

pub(super) const VENDOR: u16 = 0x2DC8;

pub(super) const DRIVERS: &[Driver] = &[Driver { model, read }];

const BUDGET: Duration = Duration::from_millis(1800);
const QUERY_WAIT: Duration = Duration::from_millis(300);
const LISTEN_WAIT: Duration = Duration::from_millis(600);

const RECEIVER_IDS: [u16; 2] = [0x6013, 0x3109];

const INFO: ([u8; 4], [u8; 2]) = ([0x81, 0x04, 0x00, 0x01], [0x00, 0x01]);
const LINK: ([u8; 4], [u8; 2]) = ([0x81, 0x04, 0x20, 0x01], [0x20, 0x01]);
const BATTERY: ([u8; 7], [u8; 2]) = ([0x81, 0x04, 0x21, 0x01, 0x00, 0x00, 0x06], [0x21, 0x01]);

fn model(vendor: u16, product: u16) -> Option<&'static str> {
    if vendor != VENDOR {
        return None;
    }
    Some(match product {
        // On its receiver (XInput), on the cable or Bluetooth (D-input), its
        // receiver idle (on the dock).
        0x310B | 0x6012 | 0x6013 => "8BitDo Ultimate 2 Wireless",
        0x202F | 0x202E => "8BitDo Ultimate 3-mode",
        0x301B | 0x301A | 0x310A => "8BitDo Ultimate 2C Wireless",
        0x3012 | 0x3013 | 0x3109 => "8BitDo Ultimate 2.4G",
        0x6007 => "8BitDo Ultimate Bluetooth",
        0x6009 => "8BitDo Pro 3",
        0x6003 | 0x6006 => "8BitDo Pro 2",
        0x6001 | 0x6101 => "8BitDo SN30 Pro",
        0x6000 | 0x6100 => "8BitDo SF30 Pro",
        _ => return None,
    })
}

fn read(vendor: u16, product: u16, collections: &[Collection]) -> io::Result<Option<Reading>> {
    let deadline = Instant::now() + BUDGET;
    let ours = |c: &&Collection| c.vendor == vendor && c.product == product;
    // An error is returned only when nothing could be asked at all.
    let mut failure = None;
    let mut asked = false;

    let vendor_channel = collections
        .iter()
        .filter(ours)
        .filter(|c| matches!(c.usage_page, 0xFF7A | 0xFFA0) && c.usage == 0x0001 && c.input_len >= 64 && c.output_len >= 64);
    for collection in vendor_channel {
        match Device::open(collection).and_then(|device| ask(&device, product, deadline)) {
            Ok(Answer::Battery(reading)) => return Ok(Some(reading)),
            Ok(Answer::Nothing) => return Ok(None),
            Ok(Answer::NotAnswered) => asked = true,
            Err(e) => {
                failure.get_or_insert(e);
            }
        }
    }

    let gamepad =
        collections.iter().filter(ours).filter(|c| c.usage_page == 0x0001 && matches!(c.usage, 0x0005 | 0x0004) && c.input_len >= 15);
    for collection in gamepad {
        match Device::open_read_only(collection).and_then(|device| listen(&device, product, deadline)) {
            Ok(Some(reading)) => return Ok(Some(reading)),
            Ok(None) => asked = true,
            Err(e) => {
                failure.get_or_insert(e);
            }
        }
    }

    match failure {
        Some(e) if !asked => Err(e),
        _ => Ok(None),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Battery(Reading),
    Nothing,
    NotAnswered,
}

fn ask(device: &Device, product: u16, deadline: Instant) -> io::Result<Answer> {
    let on_receiver = query(device, &INFO.0, INFO.1, deadline)?.as_deref().and_then(internal_id).map(|id| RECEIVER_IDS.contains(&id));
    if on_receiver == Some(false) {
        // On its cable, charging.
        let battery = query(device, &BATTERY.0, BATTERY.1, deadline)?.as_deref().and_then(parse_battery);
        return Ok(match battery {
            Some((percent, _)) => Answer::Battery(Reading { percent, charging: true }),
            None => Answer::Nothing,
        });
    }
    let linked = query(device, &LINK.0, LINK.1, deadline)?.as_deref().map(parse_linked);
    if linked != Some(false) {
        if let Some((percent, charging)) = query(device, &BATTERY.0, BATTERY.1, deadline)?.as_deref().and_then(parse_battery) {
            return Ok(Answer::Battery(Reading { percent, charging: charging && percent < 100 }));
        }
    }
    let receiver = on_receiver == Some(true) || RECEIVER_IDS.contains(&product);
    Ok(if receiver { Answer::Nothing } else { Answer::NotAnswered })
}

fn query(device: &Device, request: &[u8], cmd: [u8; 2], deadline: Instant) -> io::Result<Option<Vec<u8>>> {
    let end = deadline.min(Instant::now() + QUERY_WAIT);
    let Some(left) = left_until(end) else { return Ok(None) };
    device.flush();
    if !device.write(request, left)? {
        return Ok(None);
    }
    while let Some(left) = left_until(end) {
        let Some(report) = device.read(left)? else { break };
        if report.len() < 19 {
            // As BatteryHub: not this channel's 64-byte reports.
            break;
        }
        if reply_to(&report, cmd).is_some() {
            return Ok(Some(report));
        }
    }
    Ok(None)
}

fn listen(device: &Device, product: u16, deadline: Instant) -> io::Result<Option<Reading>> {
    let end = deadline.min(Instant::now() + LISTEN_WAIT);
    while let Some(left) = left_until(end) {
        let Some(report) = device.read(left)? else { break };
        if let Some(reading) = parse_gamepad(&report, product) {
            return Ok(Some(reading));
        }
    }
    Ok(None)
}

fn left_until(end: Instant) -> Option<Duration> {
    end.checked_duration_since(Instant::now()).filter(|left| !left.is_zero())
}

fn reply_to(report: &[u8], cmd: [u8; 2]) -> Option<&[u8]> {
    (report.len() >= 19 && report[0] == 0x02 && report[1] == 0x04 && report[4..6] == cmd).then_some(report)
}

fn internal_id(reply: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes([*reply.get(22)?, *reply.get(23)?]))
}

fn parse_linked(reply: &[u8]) -> bool {
    reply.get(18).is_some_and(|&b| b != 0)
}

fn parse_battery(reply: &[u8]) -> Option<(u8, bool)> {
    let byte = *reply.get(18)?;
    let percent = byte & 0x7F;
    (1..=100).contains(&percent).then_some((percent, byte & 0x80 != 0))
}

fn parse_gamepad(report: &[u8], product: u16) -> Option<Reading> {
    // The Ultimate 2 Wireless sends short reports without it on older firmware.
    let min_len = if product == 0x6012 { 34 } else { 15 };
    if report.len() < min_len || !matches!(report[0], 0x01 | 0x04) {
        return None;
    }
    let percent = report[14] & 0x7F;
    (percent <= 100).then_some(Reading { percent, charging: report[14] & 0x80 != 0 && percent < 100 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(cmd: [u8; 2], value: u8) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[..6].copy_from_slice(&[0x02, 0x04, 0x04, 0x00, cmd[0], cmd[1]]);
        r[18] = value;
        r
    }

    #[test]
    fn the_battery_reply_tells_percent_and_charging() {
        let mut r = reply(BATTERY.1, 57);
        r[6] = 0x06;
        assert_eq!(parse_battery(&r), Some((57, false)));
        r[18] = 0x80 | 42;
        assert_eq!(parse_battery(&r), Some((42, true)));
        r[18] = 0;
        assert_eq!(parse_battery(&r), None, "0 % is no reading on this channel");
        r[18] = 101;
        assert_eq!(parse_battery(&r), None);
    }
}
