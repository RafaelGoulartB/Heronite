//! Optional Linux controller management. All operations here are blocking.
#![cfg(target_os = "linux")]
mod bus;
pub mod pads;
mod profile;
mod sessions;
pub mod tester;
use anyhow::{anyhow, Result};
use heronite_data::{json_store, AppPaths};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

use bus::{fingerprint, Bus};
use profile::Original;
pub use profile::{label, Profile, BUTTONS, KEYS, MOUSE, OUTPUTS};
pub use sessions::{manage, pause, paused, refresh, save, shutdown, Game};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    /// Its D-Bus object.
    pub path: String,
    pub name: String,
    /// The InputPlumber configuration that manages it.
    pub config: String,
    /// What the hardware says it is. `id` differs from it only among twins.
    pub key: String,
    pub source: Option<PathBuf>,
    /// Every input node it reads, `source` included.
    pub sources: Vec<PathBuf>,
    /// The hardware's "vendor:product".
    pub ids: String,
    pub bluetooth: Option<String>,
    pub buttons: Vec<String>,
    pub output: String,
    pub virtual_name: String,
    pub targets: Vec<String>,
    pub profile: String,
    pub rumble: bool,
}
impl Device {
    /// The Elite virtual pad reports different names over D-Bus and evdev.
    pub fn matches_output(&self, name: &str) -> bool {
        self.virtual_name == name || (self.output == "xbox-elite" && name == "Microsoft X-Box One Elite 2 pad")
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Service {
    pub version: String,
    pub manage: bool,
    /// Profiles load without asking for the administrator's password.
    pub silent: bool,
    pub outputs: Vec<String>,
    pub devices: Vec<Device>,
    /// Taken for controllers without being one.
    pub strays: Vec<Device>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Preferences {
    pub alias: String,
    pub profiles: BTreeMap<String, Profile>,
    original: Option<Original>,
    applied: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub devices: BTreeMap<String, Preferences>,
    pub manage: bool,
}
impl Settings {
    fn path(app: &AppPaths) -> PathBuf {
        app.config.join("controllers.json")
    }
    pub fn read(app: &AppPaths) -> Result<Self> {
        json_store::read(&Self::path(app))
    }
    fn save(&self, app: &AppPaths) -> Result<()> {
        json_store::write(&Self::path(app), self)
    }
    pub fn name<'a>(&'a self, d: &'a Device) -> &'a str {
        self.devices.get(&d.id).map(|p| p.alias.as_str()).filter(|s| !s.is_empty()).unwrap_or(&d.name)
    }
    /// What the system emulates for this controller without a profile of ours.
    pub fn native_output<'a>(&'a self, d: &'a Device) -> &'a str {
        self.devices
            .get(&d.id)
            .filter(|p| p.owns(d))
            .and_then(|p| p.original.as_ref()?.targets.iter().find(|t| !bus::auxiliary(t)))
            .unwrap_or(&d.output)
    }
}

pub fn inspect() -> Result<Option<Service>> {
    Bus::connect(bus::AUTOMATIC)?.map(|b| b.read()).transpose()
}
/// For what the user asked, which may wait for a password.
fn connect() -> Result<Bus> {
    Bus::connect(bus::ASKED)?.ok_or_else(|| anyhow!("InputPlumber offline"))
}
pub fn rumble(d: &Device) -> Result<()> {
    connect()?.rumble(d)
}
pub fn first(d: &Device) -> Result<()> {
    connect()?.first(d)
}
/// Gives the controller back to Linux until it connects again.
pub fn release(d: &Device) -> Result<()> {
    connect()?.stop(d)
}
/// An empty name goes back to the device's own.
pub fn rename(app: &AppPaths, id: &str, alias: &str) -> Result<()> {
    let _lock = sessions::applying();
    let mut settings = Settings::read(app)?;
    settings.devices.entry(id.into()).or_default().alias = alias.trim().chars().take(64).collect();
    settings.save(app)
}

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_input;
#[cfg(test)]
#[path = "../tests/session.rs"]
mod session;
