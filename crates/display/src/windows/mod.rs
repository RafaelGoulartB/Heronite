#[cfg(windows)]
pub(crate) mod api;

use crate::edid::{self, EdidInfo};
use crate::model::{tidy_modes, Feature, Mode, Monitor, MonitorId, Refresh};

pub(crate) const TECH_INDIRECT_VIRTUAL: i32 = 17;
pub(crate) const TECH_INTERNAL: i32 = i32::MIN;
const TECH_EMBEDDED: [i32; 2] = [11, 13];

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RawTarget {
    /// `monitorFriendlyDeviceName` (empty for some virtual displays).
    pub friendly_name: String,
    /// `edidManufactureId`, in Windows' byte order; `None` when the
    /// `edidIdsValid` flag is off.
    pub edid_ids: Option<(u16, u16)>,
    /// `monitorDevicePath`: `\\?\DISPLAY#DELA1D0#5&209d169f&0&UID4353#{e6f07b5f-…}`.
    pub device_path: String,
    /// The EDID block from the registry, when it could be read.
    pub edid: Option<EdidInfo>,
    pub output_technology: i32,
    pub position: (i32, i32),
    pub width: u32,
    pub height: u32,
    pub refresh: Refresh,
    pub preferred: Option<Mode>,
    pub modes: Vec<Mode>,
    pub hdr: Option<Feature>,
}

pub(crate) fn device_instance(path: &str) -> Option<(String, String)> {
    let trimmed = path.strip_prefix(r"\\?\").unwrap_or(path);
    let parts: Vec<&str> = trimmed.split('#').collect();
    match parts.as_slice() {
        [class, hardware, instance, ..] if !hardware.is_empty() && !instance.is_empty() => {
            Some((format!(r"{class}\{hardware}\{instance}"), instance.to_string()))
        }
        _ => None,
    }
}

pub(crate) fn hdr_from_info2(value: u32) -> Feature {
    // highDynamicRangeSupported, highDynamicRangeUserEnabled.
    Feature { supported: value & (1 << 4) != 0, enabled: value & (1 << 5) != 0 }
}

pub(crate) fn hdr_from_info(value: u32) -> Feature {
    let supported = value & 1 != 0;
    let force_disabled = value & (1 << 3) != 0;
    Feature { supported: supported && !force_disabled, enabled: value & (1 << 1) != 0 }
}

pub(crate) fn listed_rate(rate: Refresh) -> Refresh {
    let hz = rate.hz();
    // The rate with the 1000/1001 pulldown undone: 59.94 → 60.
    let base = hz * 1.001;
    let tv = (hz - hz.round()).abs() > 0.005 && (base - base.round()).abs() < 0.005;
    let listed = if tv { (base.round() - 1.).max(0.) } else { hz.round() };
    Refresh { num: listed as u32, den: 1 }
}

pub(crate) fn monitors(targets: Vec<RawTarget>) -> Vec<Monitor> {
    targets.into_iter().map(monitor).collect()
}

fn monitor(t: RawTarget) -> Monitor {
    let (registry_vendor, registry_product) = match &t.edid {
        Some(e) => (Some(e.vendor.clone()), Some(e.product.clone())),
        None => (None, None),
    };
    // A Remote Desktop or generic display says its ids are valid and reports
    // zeros; a vendor that does not decode to letters is no vendor either.
    let ids = t.edid_ids.filter(|&(v, p)| v != 0 || p != 0);
    let vendor = ids.map(|(v, _)| edid::pnp_vendor_from_windows(v)).or(registry_vendor).filter(|v| !v.contains('?'));
    let product = ids.map(|(_, p)| format!("{p:04X}")).or(registry_product);
    let (vendor, product) = match vendor {
        Some(vendor) => (vendor, product.unwrap_or_default()),
        None => (String::new(), String::new()),
    };
    let connector = device_instance(&t.device_path).map(|(_, instance)| instance).unwrap_or_else(|| t.device_path.clone());
    let id = MonitorId { vendor, product, serial: t.edid.as_ref().and_then(|e| e.serial.clone()), connector };
    let name = [Some(t.friendly_name.trim().to_string()), t.edid.as_ref().and_then(|e| e.name.clone())]
        .into_iter()
        .flatten()
        .find(|n| !n.is_empty())
        .unwrap_or_else(|| id.connector.clone());
    let current = Mode { width: t.width, height: t.height, refresh: t.refresh };
    let mut modes = t.modes;
    // The current mode, with its exact rate, stands in for the whole-hertz
    // one EnumDisplaySettings lists, and only for that one: at 59.94 Hz the
    // list's 60 is another mode.
    let listed = listed_rate(current.refresh);
    modes.retain(|m| !(m.width == current.width && m.height == current.height && m.refresh == listed));
    modes.push(current);
    tidy_modes(&mut modes);
    Monitor {
        key: id.key(),
        id,
        name,
        enabled: true,
        // The primary monitor is the one at the desktop's origin.
        primary: t.position == (0, 0),
        priority: None,
        position: t.position,
        current: Some(current),
        preferred: t.preferred,
        modes,
        hdr: t.hdr,
        vrr: None,
        builtin: t.output_technology == TECH_INTERNAL || TECH_EMBEDDED.contains(&t.output_technology),
        virtual_display: t.output_technology == TECH_INDIRECT_VIRTUAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edid::tests::edid;
    use crate::model::{Backend, Snapshot};

    fn mode(w: u32, h: u32, hz: u32) -> Mode {
        Mode { width: w, height: h, refresh: Refresh { num: hz, den: 1 } }
    }

    fn fixture() -> Vec<RawTarget> {
        vec![
            RawTarget {
                friendly_name: "M27U".into(),
                edid_ids: Some((0x541c, 0x273e)),
                device_path: r"\\?\DISPLAY#GBT273E#5&209d169f&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".into(),
                edid: crate::edid::parse(&edid("GBT", 0x273e, 0, None, Some("M27U"))),
                output_technology: 10, // DisplayPort
                position: (0, 0),
                width: 3840,
                height: 2160,
                refresh: Refresh { num: 159_975, den: 1000 },
                preferred: Some(mode(3840, 2160, 160)),
                modes: vec![mode(3840, 2160, 160), mode(3840, 2160, 60), mode(2560, 1440, 144)],
                hdr: Some(hdr_from_info2(0b0011_0011)),
            },
            RawTarget {
                friendly_name: "DELL U2723QE".into(),
                edid_ids: Some((0xac10, 0xa1d0)),
                device_path: r"\\?\DISPLAY#DELA1D0#5&209d169f&0&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".into(),
                edid: crate::edid::parse(&edid("DEL", 0xa1d0, 0, Some("5CD2140XYZ"), Some("DELL U2723QE"))),
                output_technology: 5, // HDMI
                position: (-3840, 0),
                width: 3840,
                height: 2160,
                refresh: Refresh { num: 60000, den: 1001 },
                modes: vec![mode(3840, 2160, 60), mode(3840, 2160, 59), mode(1920, 1080, 60)],
                hdr: Some(hdr_from_info2(0b0000_0001)),
                ..Default::default()
            },
            RawTarget {
                friendly_name: String::new(),
                edid_ids: None,
                device_path: r"\\?\DISPLAY#VDD1234#1&2b3c4d5e&0&UID256#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".into(),
                output_technology: TECH_INDIRECT_VIRTUAL,
                position: (3840, 0),
                width: 1920,
                height: 1080,
                refresh: Refresh { num: 60, den: 1 },
                ..Default::default()
            },
        ]
    }

    #[test]
    fn keeps_the_exact_current_rate_and_the_mode_list() {
        let snap = Snapshot::new(Backend::Windows, monitors(fixture()));
        let dell = &snap.monitors[0];
        assert_eq!(dell.current.unwrap().refresh, Refresh { num: 60000, den: 1001 });
        assert_eq!(
            dell.modes,
            vec![
                mode(3840, 2160, 60),
                Mode { width: 3840, height: 2160, refresh: Refresh { num: 60000, den: 1001 } },
                mode(1920, 1080, 60)
            ]
        );
        let gigabyte = &snap.monitors[1];
        assert_eq!(gigabyte.modes.len(), 3);
        assert_eq!(gigabyte.modes[0].refresh, Refresh { num: 159_975, den: 1000 });
        assert_eq!(gigabyte.preferred, Some(mode(3840, 2160, 160)));
    }
}
