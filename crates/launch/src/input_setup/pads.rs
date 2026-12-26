//! A rule per controller model: InputPlumber takes it over by itself whenever
//! it connects, with Heronite closed and without managing every other
//! controller. What the model needs (its button layout, the raw interface to
//! hide) comes from the configurations InputPlumber ships.
use super::{authorize, host};
use anyhow::{ensure, Result};
use serde_json::{json, Value};

const DIR: &str = "/etc/inputplumber/devices.d";
const MARK: &str = "# Managed by Heronite.";
/// After InputPlumber's handheld rules (50) and the user's own of that number.
const PREFIX: &str = "55-heronite-";
const SEPARATOR: &str = "#heronite-next";

/// A controller model with a rule of ours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PadRule {
    /// "054c:05c4".
    pub ids: String,
    pub output: String,
}

fn split(ids: &str) -> Result<(&str, &str)> {
    let valid = |s: &str| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let parts = ids.split_once(':').filter(|(v, p)| valid(v) && valid(p));
    parts.ok_or_else(|| anyhow::anyhow!("Unknown controller {ids}"))
}

fn path(ids: &str) -> Result<String> {
    let (vendor, product) = split(ids)?;
    Ok(format!("{DIR}/{PREFIX}{vendor}-{product}.yaml"))
}

pub(super) fn installed() -> Vec<PadRule> {
    let files = host(&["sh", "-c", &format!("for f in {DIR}/{PREFIX}*.yaml; do cat \"$f\" 2>/dev/null && echo '{SEPARATOR}'; done")]);
    files.split(SEPARATOR).filter_map(read).collect()
}

/// The names of the rules somebody else wrote that keep a controller managed.
pub(super) fn others() -> Vec<String> {
    let list = format!(
        "for f in {DIR}/*.yaml; do case \"$f\" in */{PREFIX}*) ;; *) cat \"$f\" 2>/dev/null; printf '\\n%s\\n' '{SEPARATOR}';; esac; done"
    );
    host(&["sh", "-c", &list]).split(SEPARATOR).filter_map(keeps).collect()
}

fn keeps(text: &str) -> Option<String> {
    let doc: Value = serde_saphyr::from_str(text).ok()?;
    (doc["options"]["auto_manage"] == true).then(|| doc["name"].as_str().map(str::to_owned))?
}

fn read(text: &str) -> Option<PadRule> {
    let ids = text.trim().strip_prefix(MARK)?.split_whitespace().next()?.to_owned();
    split(&ids).ok()?;
    let doc: Value = serde_json::from_str(text.lines().rev().find(|l| l.starts_with('{'))?).ok()?;
    Some(PadRule { ids, output: doc["target_devices"][0].as_str()?.to_owned() })
}

/// The configurations of controllers (60 on), without the handhelds' (50).
fn shipped() -> Vec<Value> {
    let list = "for f in /usr/share/inputplumber/devices/6*.yaml; do cat \"$f\"; printf '\\n%s\\n' '#heronite-next'; done";
    host(&["sh", "-c", list]).split(SEPARATOR).filter_map(|text| serde_saphyr::from_str(text).ok()).collect()
}

/// `{05c4,09cc}`, `05c4` or a number, as the shipped files write them.
fn matches(pattern: &Value, id: &str) -> bool {
    match pattern {
        Value::Number(n) => n.as_u64() == u64::from_str_radix(id, 16).ok() || n.to_string() == id,
        Value::String(s) => s.trim_matches(['{', '}']).split(',').any(|p| p.trim().trim_start_matches("0x").eq_ignore_ascii_case(id)),
        _ => false,
    }
}

/// Whether an entry of `source_devices` names this model, and not any controller.
fn names(source: &Value, vendor: &str, product: &str) -> bool {
    let attribute = |keys: [&str; 2]| {
        let list = source["udev"]["attributes"].as_array()?;
        Some(list.iter().find(|a| a["name"] == keys[0] || a["name"] == keys[1])?["value"].clone())
    };
    let direct = |key: &str| ["evdev", "hidraw"].iter().find_map(|kind| source[*kind].get(key).cloned());
    let v = attribute(["id/vendor", "idVendor"]).or_else(|| direct("vendor_id"));
    let p = attribute(["id/product", "idProduct"]).or_else(|| direct("product_id"));
    v.is_some_and(|v| matches(&v, vendor)) && p.is_some_and(|p| matches(&p, product))
}

/// `source` for this product only: the shipped files list several together.
fn narrow(mut source: Value, vendor: &str, product: &str) -> Value {
    let set = |value: &mut Value, id: &str| {
        *value = if value.is_number() { json!(u16::from_str_radix(id, 16).unwrap_or_default()) } else { json!(id) };
    };
    // Indexing would add the matcher where there is none, and an empty one
    // takes every device.
    let attributes = source.get_mut("udev").and_then(|m| m.get_mut("attributes")).and_then(Value::as_array_mut);
    for a in attributes.into_iter().flatten().filter(|a| a["value"].is_string()) {
        match a["name"].as_str() {
            Some("id/vendor" | "idVendor") => set(&mut a["value"], vendor),
            Some("id/product" | "idProduct") => set(&mut a["value"], product),
            _ => {}
        }
    }
    for kind in ["evdev", "hidraw"] {
        for (key, id) in [("vendor_id", vendor), ("product_id", product)] {
            if let Some(value) = source.get_mut(kind).and_then(|m| m.get_mut(key)) {
                set(value, id);
            }
        }
    }
    source
}

fn document(ids: &str, output: &str, shipped: &[Value]) -> Result<Value> {
    let (vendor, product) = split(ids)?;
    let usable = |c: &&Value| c["kind"] == "CompositeDevice" && c["matches"].as_array().is_none_or(Vec::is_empty);
    let found = shipped.iter().filter(usable).find_map(|config| {
        let sources = config["source_devices"].as_array()?;
        let own: Vec<Value> = sources
            .iter()
            .filter(|s| s["ignore"] != true && names(s, vendor, product))
            .cloned()
            .map(|s| narrow(s, vendor, product))
            .collect();
        (!own.is_empty()).then_some((config, own))
    });
    let mut doc = json!({"version": 1, "kind": "CompositeDevice", "name": format!("Controller {ids}"), "matches": []});
    let mut sources = match found {
        Some((config, own)) => {
            for key in ["name", "capability_map_id"] {
                if !config[key].is_null() {
                    doc[key] = config[key].clone();
                }
            }
            own
        }
        None => {
            let mut source = json!({"group": "gamepad", "udev": {
                "subsystem": "input",
                "sys_name": "event*",
                "properties": [{"name": "ID_INPUT_JOYSTICK", "value": "1"}],
                "attributes": [{"name": "id/vendor", "value": vendor}, {"name": "id/product", "value": product}],
            }});
            // The 8BitDo Pro 3 in D-input mode, unknown to InputPlumber so far.
            if ids == "2dc8:6009" {
                source["capability_map_id"] = json!("dinput_generic");
            }
            vec![source]
        }
    };
    // SDL and Steam also open a controller's raw interface: hidden, unless
    // InputPlumber is the one that reads it.
    if !sources.iter().any(|s| !s["hidraw"].is_null()) {
        let number = |s| u16::from_str_radix(s, 16);
        sources
            .push(json!({"group": "gamepad", "blocked": true, "hidraw": {"vendor_id": number(vendor)?, "product_id": number(product)?}}));
    }
    doc["maximum_sources"] = json!(sources.len());
    doc["source_devices"] = json!(sources);
    doc["options"] = json!({"auto_manage": true});
    doc["target_devices"] = json!([output]);
    Ok(doc)
}

/// Writes the file and shows the controller to InputPlumber again: it reads
/// its rules when a device is added.
fn script(ids: &str, doc: &Value) -> Result<String> {
    let path = path(ids)?;
    let (vendor, product) = split(ids)?;
    let hid = format!("0000{}:0000{}", vendor.to_uppercase(), product.to_uppercase());
    Ok(format!(
        r#"export PATH=/usr/sbin:/usr/bin:/sbin:/bin
dst={path}
mkdir -p {DIR}
test ! -L "$dst"
if test -e "$dst"; then grep -q '^{MARK}' "$dst"; fi
tmp=$(mktemp {DIR}/.heronite-XXXXXXXX)
trap 'rm -f -- "$tmp"' EXIT
cat >"$tmp" <<'HERONITE_RULE'
{MARK} {ids}
{doc}
HERONITE_RULE
chmod 644 "$tmp"
mv -f -T -- "$tmp" "$dst"
for dev in /sys/class/hidraw/hidraw*; do
    if grep -q 'HID_ID=.*{hid}' "$dev/device/uevent" 2>/dev/null; then udevadm trigger --action=add "$dev" || true; fi
done
for dev in /sys/class/input/event*; do
    if test "$(cat "$dev/device/id/vendor" 2>/dev/null):$(cat "$dev/device/id/product" 2>/dev/null)" = {ids}; then
        udevadm trigger --action=add "$dev" || true
    fi
done
"#
    ))
}

pub(super) fn adopt(ids: &str, output: &str) -> Result<()> {
    ensure!(heronite_input::OUTPUTS.iter().any(|(id, _)| *id == output), "Unknown output {output}");
    authorize(&script(ids, &document(ids, output, &shipped())?)?)
}

pub(super) fn forget(ids: &str) -> Result<()> {
    let path = path(ids)?;
    authorize(&format!("export PATH=/usr/bin:/bin\ntest ! -L {path}\ngrep -q '^{MARK}' {path}\nrm -- {path}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    const PS4: &str = r#"
version: 1
kind: CompositeDevice
name: Sony
maximum_sources: 4
matches: []
source_devices:
  - group: gamepad
    udev:
      attributes: [{name: name, value: "*Wireless Controller"}, {name: id/vendor, value: "054c"}, {name: id/product, value: "{09cc,05c4}"}]
      sys_name: "event*"
      subsystem: input
    capability_map_id: swap_west_north
target_devices: [ds5, mouse, keyboard]
"#;
    const DUALSENSE: &str = r#"
version: 1
kind: CompositeDevice
name: DualSense
matches: []
source_devices:
  - {group: gamepad, hidraw: {vendor_id: 0x054c, product_id: 0x0ce6}}
  - {group: gamepad, blocked: true, evdev: {vendor_id: 054c, product_id: 0ce6, handler: event*}}
  - {group: gamepad, evdev: {vendor_id: "0000", product_id: "0000"}}
"#;
    fn configs() -> Vec<Value> {
        let generic = "kind: CompositeDevice\nmatches: []\nsource_devices:\n  - {group: gamepad, udev: {subsystem: input}}\n";
        [generic, PS4, DUALSENSE].iter().map(|t| serde_saphyr::from_str(t).unwrap()).collect()
    }

    #[test]
    fn takes_over_one_model_as_inputplumber_knows_it() {
        let ps4 = document("054c:05c4", "xb360", &configs()).unwrap();
        assert_eq!(ps4["options"]["auto_manage"], true);
        assert_eq!(ps4["target_devices"], json!(["xb360"]));
        assert_eq!(ps4["source_devices"][0]["capability_map_id"], "swap_west_north");
        assert!(names(&ps4["source_devices"][0], "054c", "05c4"));
        assert!(!names(&ps4["source_devices"][0], "054c", "09cc"), "the other model of the shipped file");
        assert_eq!(
            ps4["source_devices"][1],
            json!({"group": "gamepad", "blocked": true, "hidraw": {"vendor_id": 0x54c, "product_id": 0x5c4}})
        );
        assert_eq!(ps4["maximum_sources"], 2);
        // It reads this one's raw interface: it stays open, and other models out.
        let dualsense = document("054c:0ce6", "ds5", &configs()).unwrap();
        assert_eq!(dualsense["source_devices"].as_array().unwrap().len(), 2);
        assert!(dualsense["source_devices"][0]["blocked"].is_null());
        let raw = json!({"group": "gamepad", "hidraw": {"vendor_id": 0x54c, "product_id": 0xce6}});
        assert_eq!(dualsense["source_devices"][0], raw, "no other matcher");
        // Unknown models are matched by their numbers, never every controller.
        let other = document("2dc8:6009", "xbox-elite", &configs()).unwrap();
        assert_eq!(other["source_devices"][0]["udev"]["attributes"][1]["value"], "6009");
        assert_eq!(other["source_devices"][0]["capability_map_id"], "dinput_generic");
    }

    #[test]
    #[ignore = "reads the configurations of the InputPlumber installed here"]
    fn installed_configurations() {
        for ids in ["054c:05c4", "054c:0ce6", "045e:028e", "045e:0b13", "057e:2009", "2dc8:6012", "2dc8:6009"] {
            println!("{MARK} {ids}\n{}", document(ids, "xb360", &shipped()).unwrap());
        }
    }

    #[test]
    fn a_rule_of_the_user_keeps_its_controller() {
        assert_eq!(keeps("name: Mine\noptions:\n  auto_manage: true\n").as_deref(), Some("Mine"));
        assert_eq!(keeps("name: Mine\noptions: {auto_manage: false}\n"), None);
        assert_eq!(keeps("name: Mine\n"), None);
        assert_eq!(keeps(""), None);
    }

    #[test]
    fn only_plain_hardware_numbers_reach_the_script() {
        for bad in ["", "054c", "054c:05c4;id", "054C:05C4", "../..:0000"] {
            assert!(path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn writes_reads_and_removes_its_own_file_only() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_str().unwrap();
        // No device is announced again from a test.
        let run = |script: &str| {
            let script = script.replace(DIR, dir).replace("/sys/class/", "/nonexistent/");
            Command::new("/bin/sh").args(["-ec", &script]).output().unwrap().status.success()
        };
        let ids = "054c:05c4";
        let file = temp.path().join("55-heronite-054c-05c4.yaml");
        for output in ["xb360", "ds5"] {
            assert!(run(&script(ids, &document(ids, output, &configs()).unwrap()).unwrap()));
            let text = fs::read_to_string(&file).unwrap();
            assert_eq!(read(&text), Some(PadRule { ids: ids.into(), output: output.into() }));
            let parsed: Value = serde_saphyr::from_str(&text).unwrap();
            assert_eq!(parsed["target_devices"][0], output);
        }
        fs::write(&file, "kind: CompositeDevice").unwrap();
        assert!(!run(&script(ids, &json!({})).unwrap()));
        assert_eq!(fs::read_to_string(&file).unwrap(), "kind: CompositeDevice");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}
