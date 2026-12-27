use super::names::*;
use super::*;
use crate::console::list::{Outcome, Row, Value};

fn choice(id: impl Into<SharedString>, title: &str, options: Vec<(String, String)>, value: &str) -> Row {
    let index = options.iter().position(|(k, _)| k == value).unwrap_or(0);
    Row::choice(id, title.to_owned(), options.into_iter().map(|(_, label)| label.into()).collect(), index)
}

const BUTTON: &str = "button-";

/// Everything `code` can send, itself first.
fn destinations(s: &State, code: &str) -> Vec<String> {
    let buttons = s.targets().into_iter().filter(|k| *k != code).map(str::to_owned);
    let mouse = input::MOUSE.iter().map(|b| format!("Mouse{b}"));
    let keys = input::KEYS.iter().map(|k| format!("Key{k}"));
    std::iter::once(code.to_owned()).chain(buttons).chain(mouse).chain(keys).collect()
}

fn info(s: &State, id: &str, bluetooth: bool, output: &str) -> String {
    let link = if bluetooth { tr!("Bluetooth") } else { tr!("Wired or dongle") };
    let battery = match s.snapshot.batteries.get(id) {
        Some(b) if b.charging => format!("  ·  {}", tr!("{percent}% · charging", percent = b.percent)),
        Some(b) => format!("  ·  {}%", b.percent),
        None => String::new(),
    };
    let seen = if output.is_empty() { String::new() } else { format!("  →  {}", input::label(output)) };
    format!("{link}{battery}{seen}")
}

fn explain(s: &State, action: &Action) -> String {
    match action {
        Action::Setup(plan) => format!(
            "{} · {}\n{}",
            plan.system,
            plan.source,
            if plan.reboot {
                tr!("Restart your computer, then enable InputPlumber.")
            } else {
                tr!("The system will ask for permission to set up InputPlumber and start it at boot.")
            }
        ),
        Action::Manage(_) => tr!("Affects all apps. Turn off Steam Input if you see duplicate presses.").into(),
        Action::Remove => tr!("Remove this game's profile?").into(),
        Action::Adopt(_, output) => s.keeper_text(&Keeper::Rule(output.clone())),
        _ => String::new(),
    }
}

fn profile_rows(d: &SettingsPage, s: &State, dev: &Device, rows: &mut Vec<Row>) {
    if s.position() > 0 {
        rows.push(Row::action("first", tr!("Player 1")));
    }
    if dev.rumble {
        rows.push(Row::action("rumble", tr!("Test vibration")));
    }
    let keeper = s.keeper(dev);
    if keeper != Keeper::System && !dev.ids.is_empty() && s.snapshot.setup.as_ref().is_some_and(|p| p.can_configure) {
        rows.push(
            Row::toggle("keep", tr!("Always manage this controller"), matches!(keeper, Keeper::Rule(_))).desc(s.keeper_text(&keeper)),
        );
    }
    rows.push(Row::header(tr!("Controller profiles")));
    let games = games(d).into_iter().map(|g| {
        let mark = if g.pending {
            "• "
        } else if g.own {
            "✓ "
        } else {
            ""
        };
        let store = if g.store.is_empty() { String::new() } else { format!(" · {}", g.store) };
        (g.key, format!("{mark}{}{store}", g.title))
    });
    rows.push(choice("game", tr!("Profile"), games.collect(), &s.scope).desc(s.scope_hint()));
    rows.push(choice("target", tr!("Emulate as"), s.output_options(), &s.draft.output));
    if s.dirty() {
        rows.push(Row::action("save", tr!("Save")).desc(tr!("Unsaved changes")));
        rows.push(Row::action("undo", tr!("Undo changes")));
    }
    if !s.scope.is_empty() && s.profile(&s.scope).is_some() {
        rows.push(Row::action("remove", tr!("Remove profile")));
    }
    rows.push(Row::header(tr!("Shortcuts")));
    for shortcut in Shortcut::ALL {
        rows.push(Row::toggle(shortcut.id(), shortcut.label(), shortcut.enabled(&s.draft)));
    }
    rows.push(Row::header(tr!("Buttons")));
    let output = s.output();
    for code in s.sources() {
        let options = destinations(s, code).into_iter().map(|k| (k.clone(), sent_full(&k, &output))).collect();
        rows.push(choice(format!("{BUTTON}{code}"), input::label(code), options, s.draft.buttons.get(code).map_or(code, String::as_str)));
    }
    if s.has_mappings() {
        rows.push(Row::action("clear", tr!("Reset mappings")));
    }
}

pub(crate) fn rows(d: &SettingsPage) -> Vec<Row> {
    let s = &d.controls.devices;
    if s.busy {
        return vec![Row::info("working", "InputPlumber", tr!("Working…"))];
    }
    if let Some(action) = &s.confirm {
        return vec![Row::action("no", tr!("Cancel")), Row::action("yes", tr!("Confirm")).desc(explain(s, action))];
    }
    let mut rows = Vec::new();
    if let Some((msg, _)) = &s.message {
        rows.push(Row::info("msg", "InputPlumber", msg.clone()));
    }
    if let Some(e) = &s.snapshot.problem {
        rows.push(Row::info("problem", "InputPlumber", e.clone()));
    }
    let Some(plan) = &s.snapshot.setup else { return rows };
    let missing = s.snapshot.service.is_none();
    if (!plan.enabled || missing) && plan.automatic() {
        rows.push(
            Row::action("setup", if plan.installed { tr!("Enable InputPlumber") } else { tr!("Install InputPlumber") })
                .desc(format!("{} · {}", plan.system, plan.source)),
        );
    } else if missing {
        rows.push(Row::info("setup-help", "InputPlumber", plan.source).desc(tr!("Set up InputPlumber on the host, then refresh.")));
    }
    if let Some(service) = &s.snapshot.service {
        if !service.silent {
            rows.push(
                Row::action("allow", tr!("Allow without asking"))
                    .desc(tr!("Until you allow it, profiles do not change by themselves when a game starts or a controller connects.")),
            );
        }
        let device = |desc: String| choice("device", tr!("Controller"), s.controllers(), &s.selected).desc(desc);
        if let Some(dev) = s.device() {
            rows.push(device(info(s, &dev.id, dev.bluetooth.is_some(), &dev.output)));
            profile_rows(d, s, dev, &mut rows);
        } else if let Some(pad) = s.loose() {
            rows.push(device(info(s, &pad.id, pad.bluetooth.is_some(), "")));
            if plan.can_configure {
                let options = s.outputs().into_iter().map(|k| (k.to_owned(), input::label(k).to_owned())).collect();
                rows.push(choice("takeover", tr!("Emulate as"), options, &s.takeover));
                rows.push(Row::action("adopt", tr!("Manage this controller")));
            }
        } else {
            rows.push(Row::info("none", tr!("No controller found"), ""));
        }
        rows.push(Row::header(format!("InputPlumber {}", service.version)));
        rows.push(Row::toggle("manage", tr!("Manage all compatible controllers"), service.manage));
        if plan.can_configure && s.joycons() {
            rows.push(
                Row::toggle("joycons", tr!("Join two Joy-Con 2 as one controller"), plan.joycons)
                    .desc(tr!("Experimental: Linux has to see both halves. Games get an Xbox 360 controller.")),
            );
        }
    }
    rows.push(Row::action("refresh", tr!("Refresh")));
    rows
}

pub(crate) fn apply(d: &mut SettingsPage, outcome: Outcome, cx: &mut Context<SettingsPage>) {
    let s = &mut d.controls.devices;
    if s.busy {
        return;
    }
    match outcome {
        Outcome::Activate(id) => match id.as_ref() {
            "yes" => {
                if let Some(action) = s.confirm.take() {
                    run(d, action, cx)
                }
            }
            "no" => s.confirm = None,
            "setup" => s.confirm = s.snapshot.setup.clone().map(Action::Setup),
            "allow" => run(d, Action::Allow, cx),
            "adopt" => s.confirm = s.loose().map(|p| Action::Adopt(p.ids.clone(), s.takeover.clone())),
            "rumble" => run(d, Action::Rumble, cx),
            "first" => run(d, Action::First, cx),
            "refresh" => run(d, Action::Refresh, cx),
            "save" => run(d, Action::Save, cx),
            "remove" => s.confirm = Some(Action::Remove),
            "clear" => s.reset_mappings(),
            "undo" => s.undo_changes(),
            _ => {}
        },
        Outcome::Changed(id, Value::Toggle(on)) => match id.as_ref() {
            "joycons" => run(d, Action::JoyCons(on), cx),
            "manage" => s.confirm = Some(Action::Manage(on)),
            "keep" if !on => run(d, Action::Forget, cx),
            "keep" => s.confirm = s.device().map(|dev| Action::Adopt(dev.ids.clone(), s.kept_output(dev))),
            key => {
                if let Some(shortcut) = Shortcut::ALL.into_iter().find(|shortcut| shortcut.id() == key) {
                    s.shortcut(shortcut, on);
                }
            }
        },
        Outcome::Changed(id, Value::Choice { index, .. }) => match id.as_ref() {
            "device" => {
                if let Some((id, _)) = s.controllers().into_iter().nth(index) {
                    s.select(id);
                }
            }
            "game" => {
                if let Some(game) = games(d).into_iter().nth(index) {
                    d.controls.devices.switch_game(game.key)
                }
            }
            "target" => {
                if let Some((id, _)) = s.output_options().into_iter().nth(index) {
                    s.draft.output = id;
                    s.edited();
                }
            }
            "takeover" => {
                if let Some(id) = s.outputs().get(index) {
                    s.takeover = id.to_string();
                }
            }
            key => {
                let code = key.strip_prefix(BUTTON).and_then(|code| s.sources().into_iter().find(|c| *c == code));
                if let Some(code) = code {
                    if let Some(dst) = destinations(s, code).get(index) {
                        s.bind(code, dst);
                    }
                }
            }
        },
        _ => {}
    }
    cx.notify();
}
