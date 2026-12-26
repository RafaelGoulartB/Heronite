//! Controllers Linux handles by itself, which InputPlumber can take over.
use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{fingerprint, Device};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loose {
    pub id: String,
    pub name: String,
    /// "054c:05c4".
    pub ids: String,
    pub node: PathBuf,
    pub bluetooth: Option<String>,
}

pub(crate) fn attr(dir: &Path, key: &str) -> String {
    fs::read_to_string(dir.join(key)).unwrap_or_default().trim().into()
}

/// The `vendor:product` of an input device's sysfs folder.
pub(crate) fn ids(dir: &Path) -> String {
    let id = |key| Some(attr(dir, key)).filter(|v| v.len() == 4 && v.bytes().all(|b| b.is_ascii_hexdigit()));
    match (id("id/vendor"), id("id/product")) {
        (Some(vendor), Some(product)) => format!("{vendor}:{product}"),
        _ => String::new(),
    }
}

/// The address of a Bluetooth controller.
pub(crate) fn address(dir: &Path) -> Option<String> {
    let uniq = attr(dir, "uniq");
    let mac = uniq.split(':').count() == 6 && uniq.split(':').all(|part| part.len() == 2 && u8::from_str_radix(part, 16).is_ok());
    (attr(dir, "id/bustype") == "0005" && mac).then(|| uniq.to_uppercase())
}

/// Whether the kernel's bitmap of keys (hexadecimal words, the highest first) has `code`.
fn has_key(bitmap: &str, code: usize) -> bool {
    bitmap
        .split_whitespace()
        .rev()
        .nth(code / usize::BITS as usize)
        .and_then(|word| usize::from_str_radix(word, 16).ok())
        .is_some_and(|word| word >> (code % usize::BITS as usize) & 1 == 1)
}

const BTN_SOUTH: usize = 0x130;

/// Physical controllers InputPlumber does not manage. Blocking.
pub fn loose(managed: &[Device]) -> Vec<Loose> {
    loose_in(Path::new("/sys/class/input"), managed)
}

fn loose_in(sys: &Path, managed: &[Device]) -> Vec<Loose> {
    let Ok(entries) = fs::read_dir(sys) else { return vec![] };
    let mut found: Vec<(u32, Loose)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number: u32 = name.strip_prefix("event")?.parse().ok()?;
            let node = PathBuf::from("/dev/input").join(&name);
            let real = fs::canonicalize(entry.path()).ok()?;
            let dir = real.join("device");
            // A virtual pad (InputPlumber's own, Steam's) has no hardware
            // behind it. Bluetooth ones are under uhid, which is virtual too.
            let name = attr(&dir, "name");
            let emulated = real.to_string_lossy().contains("/devices/virtual/")
                && (attr(&dir, "id/bustype") != "0005" || managed.iter().any(|d| d.virtual_name == name));
            let taken = managed.iter().any(|d| d.sources.contains(&node));
            if emulated || taken || !has_key(&attr(&dir, "capabilities/key"), BTN_SOUTH) {
                return None;
            }
            let ids = ids(&dir);
            let bluetooth = address(&dir);
            let key = bluetooth.clone().unwrap_or_else(|| attr(&dir, "phys"));
            let id = fingerprint(&format!("loose:{ids}:{key}"));
            (!ids.is_empty()).then_some((number, Loose { id, name, ids, node, bluetooth }))
        })
        .collect();
    found.sort_by_key(|(number, _)| *number);
    found.into_iter().map(|(_, pad)| pad).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_hardware_that_nothing_manages() {
        let temp = tempfile::tempdir().unwrap();
        let sys = temp.path().join("class");
        fs::create_dir_all(&sys).unwrap();
        let add = |event: &str, parent: &str, name: &str, bus: &str, keys: &str| {
            let real = temp.path().join("devices").join(parent).join(event);
            fs::create_dir_all(real.join("device/id")).unwrap();
            fs::create_dir_all(real.join("device/capabilities")).unwrap();
            for (key, value) in [
                ("name", name),
                ("id/bustype", bus),
                ("id/vendor", "054c"),
                ("id/product", "05c4"),
                ("uniq", "d0:56:80:a4:ba:51"),
                ("capabilities/key", keys),
            ] {
                fs::write(real.join("device").join(key), format!("{value}\n")).unwrap();
            }
            std::os::unix::fs::symlink(&real, sys.join(event)).unwrap();
        };
        let pad = "7fdb000000000000 0 0 0 0";
        add("event30", "virtual/misc/uhid/a", "Wireless Controller", "0005", pad);
        add("event31", "virtual/misc/uhid/b", "Wireless Controller Touchpad", "0005", "2420 10000 0 0 0 0");
        add("event4", "virtual/input/a", "Microsoft X-Box 360 pad", "0003", pad);
        add("event5", "pci/usb1", "Cable pad", "0003", pad);
        add("event6", "pci/usb2", "Managed pad", "0003", pad);
        let managed = Device { sources: vec!["/dev/input/event6".into()], ..Default::default() };
        let found = loose_in(&sys, &[managed]);
        assert_eq!(found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Cable pad", "Wireless Controller"]);
        assert_eq!(found[1].ids, "054c:05c4");
        assert_eq!(found[1].bluetooth.as_deref(), Some("D0:56:80:A4:BA:51"));
        assert_eq!(found[0].bluetooth, None);
    }
}
