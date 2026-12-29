//! Exercise the actual D-Bus client on an isolated bus, including target
//! changes, session exit and rejection by the host's permission policy.
#![cfg(target_os = "linux")]
use heronite_data::AppPaths;
use heronite_input::{Game, Profile, Settings};
use std::{
    collections::HashMap,
    process::Command,
    sync::{Arc, Mutex},
};
use zbus::{blocking::connection::Builder, interface};

const PAD: &str = "/org/shadowblip/InputPlumber/CompositeDevice0";
const TARGET: &str = "/org/shadowblip/InputPlumber/devices/target/gamepad0";
const ORIGINAL: &str = "version: 1\nkind: DeviceProfile\nname: Custom\nmapping: []\n";
const SENSORS: &str = "/org/shadowblip/InputPlumber/CompositeDevice1";
const SENSORS_TARGET: &str = "/org/shadowblip/InputPlumber/devices/target/gamepad1";
const SENSORS_MOUSE: &str = "/org/shadowblip/InputPlumber/devices/target/mouse1";
#[derive(Default)]
struct Manager {
    all: bool,
}

/// What InputPlumber makes of the same pad's motion sensors and touchpad when
/// it manages every device: a second controller with the same identifier.
struct Sensors(Arc<Mutex<String>>);
#[interface(name = "org.shadowblip.Input.CompositeDevice")]
impl Sensors {
    #[zbus(property)]
    fn name(&self) -> &str {
        "Sony Interactive Entertainment Wireless Controller"
    }
    #[zbus(property)]
    fn persistent_id(&self) -> &str {
        "fixture"
    }
    #[zbus(property)]
    fn source_device_paths(&self) -> Vec<&str> {
        vec![]
    }
    #[zbus(property)]
    fn profile_name(&self) -> &str {
        "Default"
    }
    #[zbus(property)]
    fn capabilities(&self) -> Vec<&str> {
        vec!["Gamepad:Trigger:LeftTrigger", "Gamepad:Axis:LeftStick", "Mouse:Button:Left"]
    }
    #[zbus(property)]
    fn target_devices(&self) -> Vec<&str> {
        vec![SENSORS_TARGET, SENSORS_MOUSE]
    }
    fn set_target_devices(&self, targets: Vec<String>) {
        *self.0.lock().unwrap() = targets.join(",");
    }
}

#[interface(name = "org.shadowblip.InputManager")]
impl Manager {
    #[zbus(property)]
    fn version(&self) -> &str {
        "0.85.0"
    }
    #[zbus(property)]
    fn manage_all_devices(&self) -> bool {
        self.all
    }
    #[zbus(property)]
    fn set_manage_all_devices(&mut self, on: bool) {
        self.all = on;
    }
    #[zbus(property)]
    fn gamepad_order(&self) -> Vec<&str> {
        if self.all {
            vec![PAD, SENSORS]
        } else {
            vec![PAD]
        }
    }
    #[zbus(property)]
    fn supported_target_device_ids(&self) -> Vec<&str> {
        vec!["ds5", "xb360", "xbox-series"]
    }
}

#[derive(Clone)]
struct Pad {
    yaml: Arc<Mutex<String>>,
    output: Arc<Mutex<String>>,
}
#[interface(name = "org.shadowblip.Input.CompositeDevice")]
impl Pad {
    #[zbus(property)]
    fn name(&self) -> &str {
        "Wireless Controller"
    }
    #[zbus(property)]
    fn persistent_id(&self) -> &str {
        "fixture"
    }
    #[zbus(property)]
    fn source_device_paths(&self) -> Vec<&str> {
        vec![]
    }
    #[zbus(property)]
    fn profile_name(&self) -> String {
        let doc: serde_json::Value = serde_saphyr::from_str(&self.get_profile_yaml()).unwrap();
        doc["name"].as_str().unwrap().to_owned()
    }
    #[zbus(property)]
    fn capabilities(&self) -> Vec<&str> {
        vec!["Gamepad:Button:South"]
    }
    #[zbus(property)]
    fn output_capabilities(&self) -> Vec<&str> {
        vec!["ForceFeedback"]
    }
    #[zbus(property)]
    fn target_devices(&self) -> Vec<&str> {
        vec![TARGET]
    }
    fn get_profile_yaml(&self) -> String {
        self.yaml.lock().unwrap().clone()
    }
    fn load_profile_from_yaml(&self, yaml: String) {
        *self.yaml.lock().unwrap() = yaml;
    }
    fn set_target_devices(&self, targets: Vec<String>) -> zbus::fdo::Result<()> {
        if targets[0] == "xbox-series" {
            return Err(zbus::fdo::Error::AccessDenied("denied".into()));
        }
        *self.output.lock().unwrap() = targets[0].clone();
        Ok(())
    }
}
struct Target(Arc<Mutex<String>>);
#[interface(name = "org.shadowblip.Input.Target")]
impl Target {
    #[zbus(property)]
    fn name(&self) -> &str {
        "Virtual pad"
    }
    #[zbus(property)]
    fn device_type(&self) -> String {
        self.0.lock().unwrap().clone()
    }
}

struct Polkit(Arc<Mutex<bool>>);
#[interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Polkit {
    fn check_authorization(
        &self,
        subject: (String, HashMap<String, zbus::zvariant::OwnedValue>),
        action: String,
        _details: HashMap<String, String>,
        flags: u32,
        _cancellation: String,
    ) -> (bool, bool, HashMap<String, String>) {
        assert_eq!(subject.0, "system-bus-name");
        assert!(subject.1.contains_key("name") && action.ends_with("LoadProfileFromYaml"));
        assert_eq!(flags, 0, "asking must not open the password dialog");
        let allowed = *self.0.lock().unwrap();
        (allowed, !allowed, HashMap::new())
    }
}

#[test]
fn session() {
    if std::env::var_os("HERONITE_TEST_PRIVATE_BUS").is_none() {
        let run = Command::new("dbus-run-session")
            .args([
                "--",
                "sh",
                "-c",
                r#"export HERONITE_TEST_PRIVATE_BUS=1 DBUS_SYSTEM_BUS_ADDRESS="$DBUS_SESSION_BUS_ADDRESS"; exec "$1" --exact session::session"#,
                "sh",
            ])
            .arg(std::env::current_exe().unwrap())
            .status();
        if matches!(&run,Err(e) if e.kind()==std::io::ErrorKind::NotFound) {
            return;
        }
        assert!(run.unwrap().success());
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let app = AppPaths { config: scratch.path().join("config"), cache: scratch.path().join("cache") };
    assert!(heronite_input::inspect().unwrap().is_none());
    let pad = Pad { yaml: Arc::new(Mutex::new(ORIGINAL.into())), output: Arc::new(Mutex::new("ds5".into())) };
    let allowed = Arc::new(Mutex::new(true));
    let _polkit = Builder::system()
        .unwrap()
        .name("org.freedesktop.PolicyKit1")
        .unwrap()
        .serve_at("/org/freedesktop/PolicyKit1/Authority", Polkit(allowed.clone()))
        .unwrap()
        .build()
        .unwrap();
    let left = Arc::new(Mutex::new(String::new()));
    let _server = Builder::system()
        .unwrap()
        .name("org.shadowblip.InputPlumber")
        .unwrap()
        .serve_at("/org/shadowblip/InputPlumber/Manager", Manager::default())
        .unwrap()
        .serve_at(PAD, pad.clone())
        .unwrap()
        .serve_at(SENSORS, Sensors(left.clone()))
        .unwrap()
        .serve_at(SENSORS_TARGET, Target(Arc::new(Mutex::new("ds5".into()))))
        .unwrap()
        .serve_at(SENSORS_MOUSE, Target(Arc::new(Mutex::new("mouse".into()))))
        .unwrap()
        .serve_at(TARGET, Target(pad.output.clone()))
        .unwrap()
        .build()
        .unwrap();
    let dev = heronite_input::inspect().unwrap().unwrap().devices.remove(0);
    assert_eq!(dev.buttons, ["South"]);
    let save = |key: &str, output: &str| {
        heronite_input::save(&app, &dev.id, key.into(), Some(Profile { output: output.into(), ..Default::default() }))
    };
    heronite_input::rename(&app, &dev.id, " Cyclone ").unwrap();
    save("game", "xb360").unwrap();
    assert_eq!(pad.get_profile_yaml(), ORIGINAL);
    {
        let _g = Game::start(app.clone(), "game".into());
        assert_eq!(*pad.output.lock().unwrap(), "xb360");
        heronite_input::pause(&app, &dev.id, "game", true).unwrap();
        assert_eq!(pad.get_profile_yaml(), ORIGINAL);
        save("other", "xbox-series").unwrap();
        assert!(heronite_input::paused(&dev.id, "game"));
        assert_eq!(pad.get_profile_yaml(), ORIGINAL);
        heronite_input::pause(&app, &dev.id, "game", false).unwrap();
        assert_eq!(*pad.output.lock().unwrap(), "xb360");
    }
    assert_eq!(pad.get_profile_yaml(), ORIGINAL);
    assert_eq!(*pad.output.lock().unwrap(), "ds5");
    save("", "xb360").unwrap();
    let global = pad.get_profile_yaml();
    assert!(save("", "xbox-series").is_err());
    assert_eq!(pad.get_profile_yaml(), global);
    let saved = Settings::read(&app).unwrap();
    assert_eq!(saved.devices[&dev.id].profiles[""].output, "xb360");
    assert_eq!(saved.name(&dev), "Cyclone");
    let current = heronite_input::inspect().unwrap().unwrap().devices.remove(0);
    assert_eq!((saved.native_output(&current), current.output.as_str()), ("ds5", "xb360"));
    // Another manager takes over. A subsequent reconnect recreates the original.
    pad.load_profile_from_yaml(ORIGINAL.replace("Custom", "Other"));
    *pad.output.lock().unwrap() = "ds5".into();
    heronite_input::refresh(&app).unwrap();
    assert_eq!(*pad.output.lock().unwrap(), "ds5");
    pad.load_profile_from_yaml(ORIGINAL.to_owned());
    heronite_input::refresh(&app).unwrap();
    assert_eq!(*pad.output.lock().unwrap(), "xb360");
    heronite_input::save(&app, &dev.id, String::new(), Some(Profile::default())).unwrap();
    assert_eq!(pad.get_profile_yaml(), ORIGINAL);
    assert_eq!(*pad.output.lock().unwrap(), "ds5");
    let saved = Settings::read(&app).unwrap();
    assert!(!saved.devices[&dev.id].profiles.contains_key(""));
    assert_eq!(saved.name(&dev), "Cyclone");
    // Managing everything duplicates the pad: it is still the only one, and
    // games stop seeing the copy.
    heronite_input::manage(&app, true).unwrap();
    let service = heronite_input::inspect().unwrap().unwrap();
    assert!(service.manage);
    assert_eq!(service.devices.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), [dev.id.as_str()]);
    assert_eq!(service.strays.len(), 1);
    heronite_input::refresh(&app).unwrap();
    assert_eq!(*left.lock().unwrap(), "mouse");
    heronite_input::manage(&app, false).unwrap();
    // Where profiles need a password nothing changes by itself, as nothing
    // could undo it when the game ends.
    *allowed.lock().unwrap() = false;
    let game = Game::start(app.clone(), "game".into());
    save("game", "xb360").unwrap();
    assert!(heronite_input::pause(&app, &dev.id, "game", true).is_err());
    assert_eq!(pad.get_profile_yaml(), ORIGINAL);
    assert_eq!(Settings::read(&app).unwrap().devices[&dev.id].profiles["game"].output, "xb360");
    drop(game);
    assert_eq!(pad.get_profile_yaml(), ORIGINAL);
}
