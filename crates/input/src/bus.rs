use std::{
    collections::HashMap,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Result};
use sha2::{Digest, Sha256};
use zbus::blocking::{connection::Builder, Connection, Proxy};
use zbus::proxy::CacheProperties;
use zbus::zvariant::Value;

use super::pads::{address, attr, ids};
use super::{Device, Original, Service};

const SERVICE: &str = "org.shadowblip.InputPlumber";
const MANAGER: &str = "/org/shadowblip/InputPlumber/Manager";
const PAD: &str = "org.shadowblip.Input.CompositeDevice";
const TARGET: &str = "org.shadowblip.Input.Target";
const FF: &str = "org.shadowblip.Output.ForceFeedback";

pub(crate) struct Bus(Connection);

fn event(path: &str) -> Option<PathBuf> {
    let n = path.strip_prefix("/dev/input/event")?;
    n.parse::<u32>().ok()?;
    Some(PathBuf::from(format!("/sys/class/input/event{n}/device")))
}

pub(crate) fn fingerprint(id: &str) -> String {
    format!("{:x}", Sha256::digest(id))
}

/// How long a call may take: nobody waits for a password behind these.
pub(crate) const AUTOMATIC: Duration = Duration::from_secs(3);
/// The user may be typing their password.
pub(crate) const ASKED: Duration = Duration::from_secs(35);

impl Bus {
    pub fn connect(timeout: Duration) -> Result<Option<Self>> {
        let conn = Builder::system()?.method_timeout(timeout).build()?;
        // Don't activate a service as a side effect of opening Settings.
        let owned: bool = conn
            .call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "NameHasOwner", &SERVICE)?
            .body()
            .deserialize()?;
        Ok(owned.then_some(Self(conn)))
    }

    fn proxy<'a>(&self, path: &'a str, interface: &'static str) -> Result<Proxy<'a>> {
        Ok(zbus::blocking::proxy::Builder::new(&self.0)
            .destination(SERVICE)?
            .path(path)?
            .interface(interface)?
            .cache_properties(CacheProperties::No)
            .build()?)
    }
    fn manager(&self) -> Result<Proxy<'static>> {
        self.proxy(MANAGER, "org.shadowblip.InputManager")
    }
    fn paths(&self) -> Result<Vec<String>> {
        Ok(self.manager()?.get_property("GamepadOrder")?)
    }
    pub fn manage(&self, on: bool) -> Result<()> {
        self.manager()?.set_property("ManageAllDevices", on)?;
        Ok(())
    }
    pub fn first(&self, device: &Device) -> Result<()> {
        let mut paths = self.paths()?;
        self.check(device)?;
        ensure!(paths.contains(&device.path), "{}", heronite_i18n::tr!("Controller disconnected"));
        paths.retain(|p| p != &device.path);
        paths.insert(0, device.path.clone());
        self.manager()?.set_property("GamepadOrder", paths)?;
        Ok(())
    }
    pub fn stop(&self, device: &Device) -> Result<()> {
        self.check(device)?;
        Ok(self.proxy(&device.path, PAD)?.call("Stop", &())?)
    }
    /// Takes away the controller it emulates.
    pub fn unplug(&self, device: &Device) -> Result<()> {
        self.check(device)?;
        let rest: Vec<&String> = device.targets.iter().filter(|t| auxiliary(t)).collect();
        Ok(self.proxy(&device.path, PAD)?.call("SetTargetDevices", &(rest,))?)
    }
    /// Asks polkit about this process without showing its dialog.
    /// Unknown counts as no: it could show one over a game.
    fn silent(&self) -> bool {
        let Some(name) = self.0.unique_name() else { return false };
        let subject = ("system-bus-name", HashMap::from([("name", Value::from(name.as_str()))]));
        let action = "org.shadowblip.Input.CompositeDevice.LoadProfileFromYaml";
        let answer = self.0.call_method(
            Some("org.freedesktop.PolicyKit1"),
            "/org/freedesktop/PolicyKit1/Authority",
            Some("org.freedesktop.PolicyKit1.Authority"),
            "CheckAuthorization",
            &(subject, action, HashMap::<&str, &str>::new(), 0u32, ""),
        );
        answer
            .ok()
            .and_then(|reply| reply.body().deserialize::<(bool, bool, HashMap<String, String>)>().ok())
            .is_some_and(|(authorized, _, _)| authorized)
    }
    pub fn rumble(&self, device: &Device) -> Result<()> {
        self.check(device)?;
        let proxy = self.proxy(&device.path, FF)?;
        proxy.call::<_, _, ()>("Rumble", &(0.55f64,))?;
        thread::sleep(Duration::from_millis(320));
        proxy.call::<_, _, ()>("Stop", &())?;
        Ok(())
    }
    fn targets(&self, proxy: &Proxy) -> Result<Vec<(String, String)>> {
        let paths: Vec<String> = proxy.get_property("TargetDevices")?;
        paths
            .iter()
            .map(|path| {
                let t = self.proxy(path, TARGET)?;
                Ok((t.get_property("DeviceType")?, t.get_property("Name")?))
            })
            .collect()
    }
    /// The device at `path` and where it is plugged, which tells apart those with the same serial number.
    fn device(&self, path: String) -> Result<(Device, String)> {
        let proxy = self.proxy(&path, PAD)?;
        let persistent: String = proxy.get_property("PersistentId")?;
        let sources: Vec<String> = proxy.get_property("SourceDevicePaths")?;
        let source = sources.iter().filter_map(|s| Some((s, event(s)?))).min_by_key(|(_, dir)| {
            let n = attr(dir, "name");
            n.contains("Touchpad") || n.contains("Motion Sensors")
        });
        let mut device = Device {
            path: path.clone(),
            name: proxy.get_property("Name")?,
            profile: proxy.get_property("ProfileName")?,
            sources: sources.iter().filter(|s| event(s).is_some()).map(PathBuf::from).collect(),
            ..Default::default()
        };
        device.config = device.name.clone();
        let mut fallback = device.name.clone();
        let mut serial = true;
        let combined = device.name == "Joy-Con 2 (L + R)";
        if let Some((source, dir)) = source {
            device.source = Some(source.into());
            let name = attr(&dir, "name");
            if !name.is_empty() && !combined {
                device.name = name;
            }
            device.ids = ids(&dir);
            if !combined {
                device.bluetooth = address(&dir);
            }
            serial = !attr(&dir, "uniq").is_empty();
            fallback = format!(
                "{}:{}:{}:{}:{}",
                device.name,
                attr(&dir, "id/vendor"),
                attr(&dir, "id/product"),
                attr(&dir, "uniq"),
                attr(&dir, "phys")
            );
        }
        device.id = if persistent.is_empty() || persistent.starts_with('/') {
            fingerprint(&fallback)
        } else if serial {
            fingerprint(&persistent)
        } else {
            // Only the model: two of them differ in where they are plugged.
            fingerprint(&format!("{persistent}:{fallback}"))
        };
        if combined {
            let mut ids = sources.iter().filter_map(|s| event(s)).map(|dir| attr(&dir, "uniq")).collect::<Vec<_>>();
            ids.sort();
            if ids.len() == 2 {
                device.id = fingerprint(&format!("joycon2-{ids:?}"));
            }
        }
        device.key = device.id.clone();
        let capabilities: Vec<String> = proxy.get_property("Capabilities")?;
        device.buttons = capabilities.iter().filter_map(|c| c.strip_prefix("Gamepad:Button:").map(str::to_owned)).collect();
        for code in ["LeftTrigger", "RightTrigger"] {
            if capabilities.contains(&format!("Gamepad:Trigger:{code}")) {
                device.buttons.push(format!("Axis{code}"));
            }
        }
        device.rumble = proxy.get_property::<Vec<String>>("OutputCapabilities").unwrap_or_default().iter().any(|c| c == "ForceFeedback");
        for (kind, name) in self.targets(&proxy)? {
            if !auxiliary(&kind) {
                device.output = kind.clone();
                device.virtual_name = name;
            }
            device.targets.push(kind);
        }
        Ok((device, fallback))
    }
    pub fn read(&self) -> Result<Service> {
        let manager = self.manager()?;
        let (mut devices, mut places, mut strays) = (Vec::<Device>::new(), Vec::new(), Vec::new());
        for path in self.paths()? {
            // One that leaves meanwhile, or cannot be read, does not hide the others.
            let (d, place) = match self.device(path) {
                Ok(read) => read,
                Err(e) => {
                    log::warn!("InputPlumber device: {e}");
                    continue;
                }
            };
            if !is_controller(&d.buttons) {
                strays.push(d);
                continue;
            }
            devices.push(d);
            places.push(place);
        }
        // Some models give all their pads one serial number. None of the twins
        // keeps the plain identifier: it would follow the players' order.
        for i in 0..devices.len() {
            if devices.iter().filter(|a| a.key == devices[i].key).count() > 1 {
                let id = format!("{}:{}", devices[i].key, places[i]);
                let same = (0..i).filter(|j| places[*j] == places[i]).count();
                devices[i].id = fingerprint(&if same > 0 { format!("{id}:{same}") } else { id });
            }
        }
        Ok(Service {
            version: manager.get_property("Version")?,
            manage: manager.get_property("ManageAllDevices")?,
            silent: self.silent(),
            outputs: manager.get_property("SupportedTargetDeviceIds")?,
            devices,
            strays,
        })
    }
    fn check(&self, d: &Device) -> Result<()> {
        ensure!(self.device(d.path.clone())?.0.key == d.key, "{}", heronite_i18n::tr!("Controller disconnected"));
        Ok(())
    }
    pub fn original(&self, d: &Device) -> Result<Original> {
        let yaml: String = self.proxy(&d.path, PAD)?.call("GetProfileYaml", &())?;
        Ok(Original { yaml, targets: d.targets.clone() })
    }
    pub fn apply(&self, d: &Device, doc: &str, targets: &[String]) -> Result<()> {
        self.check(d)?;
        let proxy = self.proxy(&d.path, PAD)?;
        proxy.call::<_, _, ()>("LoadProfileFromYaml", &(doc,))?;
        if !same(&d.targets, targets) {
            proxy.call::<_, _, ()>("SetTargetDevices", &(targets,))?;
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(2) {
                thread::sleep(Duration::from_millis(50));
                if self.targets(&proxy).is_ok_and(|v| same(&v.into_iter().map(|t| t.0).collect::<Vec<_>>(), targets)) {
                    return Ok(());
                }
            }
            bail!("InputPlumber: {targets:?} timed out");
        }
        Ok(())
    }
    /// Back to `prior` after a change to `doc` failed halfway.
    pub fn undo(&self, d: &Device, doc: &str, prior: &Original) -> Result<()> {
        let (now, _) = self.device(d.path.clone())?;
        ensure!(now.key == d.key, "{}", heronite_i18n::tr!("Controller disconnected"));
        let wanted: serde_json::Value = serde_saphyr::from_str(doc)?;
        if wanted["name"] != now.profile {
            return Ok(());
        }
        self.apply(&now, &prior.yaml, &prior.targets)
    }
}

/// Whether something with these buttons is a controller. InputPlumber also
/// makes one of a pad's motion sensors, or of a keyboard that says it is a
/// joystick: they have no buttons, or only arrows.
fn is_controller(buttons: &[String]) -> bool {
    buttons.iter().any(|b| !b.starts_with("DPad") && !b.starts_with("Axis"))
}

/// Emulated beside the controller, never instead of it.
pub(crate) fn auxiliary(target: &str) -> bool {
    matches!(target, "keyboard" | "mouse" | "touchpad" | "touchscreen" | "dbus")
}
pub(crate) fn same(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sensors_and_keyboards_are_not_controllers() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert!(!is_controller(&[]));
        assert!(!is_controller(&list(&["AxisLeftTrigger", "AxisRightTrigger"])), "a DualShock 4's sensors and touchpad");
        assert!(!is_controller(&list(&["DPadLeft", "DPadUp"])), "a keyboard's system keys");
        assert!(is_controller(&list(&["DPadLeft", "LeftBumper"])), "the left half of a pair");
    }
    #[test]
    #[ignore = "reads the host service, never applies a profile"]
    fn connected_device() {
        let bus = Bus::connect(AUTOMATIC).unwrap().unwrap();
        let s = bus.read().unwrap();
        assert!(!s.devices.is_empty());
        for d in &s.devices {
            let original = bus.original(d).unwrap();
            let (doc, targets) = original.render(&crate::Profile::keyboard(), "Heronite", &s.outputs).unwrap();
            assert!(doc.contains("KeySpace") && targets.contains(&"keyboard".into()));
            println!("{} -> {} ({})", d.name, d.output, d.buttons.len());
        }
    }
}
