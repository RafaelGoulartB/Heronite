//! The battery of game controllers that XInput cannot tell, read the way
//! each maker's own software reads it.

mod beitong;
mod eightbitdo;
mod flydigi;
mod gamesir;
mod generic;
mod playstation;
mod sapjoy;
mod steam_controller;
mod switch_pro;
mod xbox;

pub use self::xbox::xbox;

use std::io;

use crate::hid::{self, Collection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pad {
    pub vendor: u16,
    pub product: u16,
    pub model: &'static str,
    pub xinput: bool,
    /// A receiver or adapter, which is there with no controller linked: it
    /// stands for one only while its driver reads a battery ([`RECEIVERS`]).
    pub receiver: bool,
}

const RECEIVERS: &[(u16, u16)] = &[(0x054C, 0x0BA0), (0x28DE, 0x1142), (0x28DE, 0x1304), (0x2DC8, 0x6013), (0x2DC8, 0x3109)];

pub(crate) struct Driver {
    pub model: fn(vendor: u16, product: u16) -> Option<&'static str>,
    pub read: fn(vendor: u16, product: u16, collections: &[Collection]) -> io::Result<Option<Reading>>,
}

fn drivers() -> impl Iterator<Item = &'static Driver> {
    [
        gamesir::DRIVERS,
        sapjoy::DRIVERS,
        playstation::DRIVERS,
        switch_pro::DRIVERS,
        steam_controller::DRIVERS,
        eightbitdo::DRIVERS,
        flydigi::DRIVERS,
        beitong::DRIVERS,
    ]
    .into_iter()
    .flatten()
}

pub fn model(vendor: u16, product: u16) -> Option<&'static str> {
    drivers().find_map(|d| (d.model)(vendor, product))
}

pub fn knows(vendor: u16, product: u16) -> bool {
    model(vendor, product).is_some()
}

/// Reads the battery of the controller `vendor:product`: by its driver, or,
/// for a controller no driver knows, by the battery usages of the HID
/// standard when it has them. `Ok(None)` when it tells none.
pub fn read(vendor: u16, product: u16) -> io::Result<Option<Reading>> {
    let collections = hid::collections()?;
    match drivers().find(|d| (d.model)(vendor, product).is_some()) {
        Some(driver) => (driver.read)(vendor, product, &collections),
        None => generic::read(vendor, product, &collections),
    }
}

/// The controllers a driver knows that are connected now, each once.
pub fn pads() -> io::Result<Vec<Pad>> {
    Ok(pads_in(&hid::collections()?))
}

fn pads_in(collections: &[Collection]) -> Vec<Pad> {
    let mut pads: Vec<Pad> = Vec::new();
    for c in collections {
        let Some(model) = model(c.vendor, c.product) else { continue };
        match pads.iter_mut().find(|p| p.vendor == c.vendor && p.product == c.product) {
            Some(pad) => pad.xinput |= c.is_xinput(),
            None => pads.push(Pad {
                vendor: c.vendor,
                product: c.product,
                model,
                xinput: c.is_xinput(),
                receiver: RECEIVERS.contains(&(c.vendor, c.product)),
            }),
        }
    }
    pads
}

/// The first battery `ask` reads from the collections `found`; an error only when none of them
/// could be asked at all.
fn first_reading<'a>(
    found: impl Iterator<Item = &'a Collection>,
    mut ask: impl FnMut(&Collection) -> io::Result<Option<Reading>>,
) -> io::Result<Option<Reading>> {
    let mut failure = None;
    let mut asked = false;
    for collection in found {
        match ask(collection) {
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

pub(crate) fn map_to_100(value: i32, lo: i32, hi: i32) -> u8 {
    if hi <= lo {
        return 0;
    }
    ((value - lo) * 100 / (hi - lo)).clamp(0, 100) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receivers_are_told_apart() {
        let pads = pads_in(&[Collection::new(0x054C, 0x0BA0, 0x0001, 0x0005, (64, 0, 0))]);
        assert!(pads[0].receiver, "{pads:?}");
        assert!(RECEIVERS.iter().all(|&(v, p)| knows(v, p)), "every receiver has a driver");
    }

    #[test]
    fn ranges_map_to_percentages() {
        assert_eq!(map_to_100(5, 0, 10), 50);
        assert_eq!(map_to_100(-3, 0, 10), 0);
        assert_eq!(map_to_100(12, 0, 10), 100);
        assert_eq!(map_to_100(1, 3, 3), 0);
    }
}
