//! Reading the controllers and everything that talks to InputPlumber, off
//! the UI thread.
use super::*;
use heronite_input::{pads, tester::Tester};
use heronite_launch::input_setup;
use heronite_overlay::{controller, input::ControllerId};
use std::time::Duration;

#[derive(Clone)]
pub(super) enum Action {
    Setup(Plan),
    /// Profiles change without a password.
    Allow,
    /// The rule of this controller model, emulating this.
    Adopt(String, String),
    Forget,
    JoyCons(bool),
    Manage(bool),
    Save,
    /// Removes the profile of the game shown.
    Remove,
    Rename(String),
    Rumble,
    First,
    Disconnect,
    Refresh,
}

fn debug() -> Option<String> {
    crate::env::value("HERONITE_DEBUG_INPUT").filter(|v| cfg!(debug_assertions) && !v.is_empty() && v != "0")
}

/// HERONITE_DEBUG_INPUT draws controllers that are not there, for captures:
/// `1` one with a rule of the system, `rule` with ours, `loose` one nobody
/// manages, `joycon` a joined pair of Joy-Con 2, `many` several and every notice, `none` without InputPlumber.
fn example(kind: &str, settings: Settings) -> Snapshot {
    let mut setup = input_setup::detect();
    setup.joycons = matches!(kind, "many" | "joycon");
    let demo = |id: &str, name: &str, buttons: usize| Device {
        id: id.into(),
        name: name.into(),
        ids: "054c:05c4".into(),
        bluetooth: Some(String::new()),
        output: "xb360".into(),
        rumble: true,
        buttons: input::BUTTONS.iter().take(buttons).map(|(k, _)| k.to_string()).collect(),
        ..Default::default()
    };
    let loose = Loose {
        id: "loose".into(),
        name: "8BitDo Pro 3".into(),
        ids: "2dc8:6009".into(),
        node: "/dev/input/event99".into(),
        bluetooth: Some(String::new()),
    };
    let devices = match kind {
        "loose" => vec![],
        "joycon" => vec![demo("demo", "Joy-Con 2 (L + R)", 17)],
        "many" => vec![demo("demo", "Wireless Controller", 21), demo("demo2", "Xbox Wireless Controller", 17)],
        _ => vec![demo("demo", "Wireless Controller", 17)],
    };
    setup.pads = if kind == "rule" { vec![input_setup::PadRule { ids: "054c:05c4".into(), output: "xb360".into() }] } else { vec![] };
    setup.enabled = kind != "none";
    setup.installed = kind != "none";
    let service = Service {
        version: "0.85.0".into(),
        manage: false,
        silent: kind != "many",
        outputs: input::OUTPUTS.iter().map(|(k, _)| k.to_string()).collect(),
        devices,
        strays: vec![],
    };
    Snapshot {
        service: (kind != "none").then_some(service),
        setup: Some(setup),
        settings,
        loose: if matches!(kind, "loose" | "many") { vec![loose] } else { vec![] },
        batteries: HashMap::from([("demo".into(), Battery { percent: 72, charging: false })]),
        problem: None,
    }
}

fn scan(app: &heronite_data::AppPaths, setup: Option<Plan>) -> anyhow::Result<Snapshot> {
    let settings = Settings::read(app)?;
    if let Some(kind) = debug() {
        return Ok(example(&kind, settings));
    }
    let service = input::inspect()?;
    let setup = setup.filter(|plan| plan.installed == service.is_some()).unwrap_or_else(input_setup::detect);
    let loose = service.as_ref().map(|s| pads::loose(&s.devices)).unwrap_or_default();
    let managed = service.iter().flat_map(|s| &s.devices).filter_map(|d| Some((d.id.clone(), d.source.clone()?)));
    let batteries = managed
        .chain(loose.iter().map(|p| (p.id.clone(), p.node.clone())))
        .filter_map(|(id, node)| Some((id, controller::battery(&ControllerId::Evdev(node))?)))
        .collect();
    Ok(Snapshot { service, settings, loose, batteries, setup: Some(setup), problem: None })
}

pub(in super::super) fn refresh(d: &mut SettingsPage, cx: &mut Context<SettingsPage>, full: bool) {
    let s = &mut d.controls.devices;
    if s.busy {
        return;
    }
    s.scan += 1;
    let scan_id = s.scan;
    let app = d.ctx.app.clone();
    let setup = if full { None } else { s.snapshot.setup.clone() };
    cx.spawn(async move |this, cx| {
        let snapshot = cx
            .background_spawn(async move {
                scan(&app, setup).unwrap_or_else(|e| Snapshot { problem: Some(format!("{e:#}")), ..Default::default() })
            })
            .await;
        this.update(cx, |d, cx| {
            let s = &mut d.controls.devices;
            if s.scan != scan_id || s.busy || snapshot == s.snapshot {
                return;
            }
            s.snapshot = snapshot;
            s.reselect();
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// What `action` did, when there is something left to do about it.
fn perform(
    app: &heronite_data::AppPaths,
    action: Action,
    device: Option<Device>,
    scope: String,
    draft: Profile,
) -> anyhow::Result<Option<&'static str>> {
    let settle = || std::thread::sleep(Duration::from_millis(900));
    let device = || device.ok_or_else(|| anyhow::anyhow!(tr!("No controller found")));
    match action {
        Action::Setup(plan) => {
            plan.install()?;
            if plan.reboot {
                return Ok(Some(tr!("Restart your computer, then enable InputPlumber.")));
            }
        }
        Action::Allow => {
            input_setup::allow()?;
            // Polkit notices its new file by itself.
            settle();
            input::refresh(app)?;
        }
        Action::Adopt(ids, output) => {
            input_setup::adopt(&ids, &output)?;
            // It leaves Linux and InputPlumber lists it about five seconds later.
            for _ in 0..8 {
                settle();
                let taken = input::inspect()?.is_some_and(|s| s.devices.iter().any(|d| d.ids == ids));
                if taken {
                    return Ok(None);
                }
            }
            return Ok(Some(tr!("Reconnect the controller to apply this change.")));
        }
        Action::Forget => {
            let device = device()?;
            input_setup::forget(&device.ids)?;
            if !input::inspect()?.is_some_and(|s| s.manage) {
                input::release(&device)?;
                settle();
            }
        }
        Action::JoyCons(on) => {
            JoyConPair.configure(on)?;
            return Ok(Some(tr!("Reconnect the controller to apply this change.")));
        }
        Action::Manage(on) => {
            input::manage(app, on)?;
            settle();
        }
        Action::Save => input::save(app, &device()?.id, scope, Some(draft))?,
        Action::Remove => input::save(app, &device()?.id, scope, None)?,
        Action::Rename(name) => input::rename(app, &device()?.id, &name)?,
        Action::Rumble => input::rumble(&device()?)?,
        Action::First => input::first(&device()?)?,
        Action::Disconnect => {
            if let Some(address) = device()?.bluetooth {
                controller::disconnect(&address).map_err(anyhow::Error::msg)?;
                settle();
            }
        }
        Action::Refresh => {}
    }
    Ok(None)
}

pub(super) fn run(d: &mut SettingsPage, action: Action, cx: &mut Context<SettingsPage>) {
    let app = d.ctx.app.clone();
    let s = &mut d.controls.devices;
    if s.busy || debug().is_some() {
        return;
    }
    s.confirm = None;
    s.menu = "";
    s.stop();
    s.edited();
    s.busy = true;
    s.scan += 1;
    let device = s.device().cloned();
    let (scope, draft) = (s.scope.clone(), s.draft.clone());
    let wrote = matches!(action, Action::Save | Action::Remove);
    // The controller gets another identity as InputPlumber takes it or lets it go.
    let ids = match &action {
        Action::Adopt(ids, _) => Some(ids.clone()),
        Action::Forget => device.as_ref().map(|d| d.ids.clone()),
        _ => None,
    };
    cx.notify();
    cx.spawn(async move |this, cx| {
        let (result, snapshot) = cx
            .background_spawn(async move {
                let result = perform(&app, action, device, scope, draft);
                (result, scan(&app, None))
            })
            .await;
        this.update(cx, |d, cx| {
            let s = &mut d.controls.devices;
            s.busy = false;
            if let Ok(snapshot) = snapshot {
                s.snapshot = snapshot;
            }
            if let Some(ids) = ids {
                let managed = s.snapshot.service.iter().flat_map(|v| &v.devices).find(|d| d.ids == ids).map(|d| d.id.clone());
                let found = managed.or_else(|| s.snapshot.loose.iter().find(|p| p.ids == ids).map(|p| p.id.clone()));
                if let Some(id) = found.filter(|id| *id != s.selected) {
                    s.select(id);
                }
            }
            s.reselect();
            if wrote && result.is_ok() {
                s.load();
            }
            match result {
                Ok(note) => {
                    s.done = note.is_none();
                    s.message = note.map(|n| (n.into(), false));
                }
                Err(e) => s.message = Some((format!("{e:#}"), true)),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Starts or stops lighting the drawing with what the emulated controller sends.
pub(super) fn test(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    let s = &mut d.controls.devices;
    s.edited();
    if s.test.is_some() {
        s.stop();
        cx.notify();
        return;
    }
    if debug().is_some() {
        s.test = Some(Reading { pressed: vec!["South", "DPadUp"], axes: [12, -40, 0, 0, 64, 0] });
        cx.notify();
        return;
    }
    let Some(dev) = s.device().cloned() else { return };
    let nodes: Vec<_> = overlay::controllers(d)
        .unwrap_or_default()
        .iter()
        .filter(|c| dev.matches_output(&c.name))
        .filter_map(|c| match &c.id {
            ControllerId::Evdev(p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    let s = &mut d.controls.devices;
    let [path] = nodes.as_slice() else {
        s.message = Some((tr!("Cannot identify a unique virtual controller.").into(), true));
        cx.notify();
        return;
    };
    let path = path.clone();
    s.test = Some(Reading::default());
    crate::overlay::set_recording(true);
    let generation = s.generation;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let mut tester = cx.background_spawn(async move { Tester::open(&path) }).await;
        loop {
            let (next, result) = cx
                .background_spawn(async move {
                    let result = tester.as_ref().map_err(|e| e.to_string()).and_then(|t| t.read().map_err(|e| e.to_string()));
                    (tester, result)
                })
                .await;
            tester = next;
            let keep = this
                .update(cx, |d, cx| {
                    let s = &mut d.controls.devices;
                    if s.generation != generation {
                        return false;
                    }
                    if d.section != Section::Controls {
                        s.stop();
                        return false;
                    }
                    match result {
                        Ok(reading) => {
                            if Some(&reading) != s.test.as_ref() {
                                s.test = Some(reading);
                                cx.notify();
                            }
                        }
                        Err(e) => {
                            s.message = Some((e, true));
                            s.stop();
                            cx.notify();
                            return false;
                        }
                    }
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(35)).await;
        }
    })
    .detach();
}
