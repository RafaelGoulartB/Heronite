//! The page of a controller: what it is, what games see, what its buttons send.
mod mapping;
mod picker;
use super::super::pad;
use super::names::*;
use super::work::{test, Action};
use super::*;
use crate::{
    icons::Icon,
    theme,
    ui::{
        controls::{
            button_sm, button_sm_enabled, card_box, error_box, help_text, icon_badge, icon_button, row, section_title, tabs, toggle_row,
            ButtonKind::*,
        },
        fields::{self, meta_text, new_input, select_menu_field, SelectOption},
        icon,
    },
};
use gpui_kit::component::input::InputEvent;
use gpui_kit::prelude::*;
pub(in crate::pages::settings::controls::devices) use picker::Kind;
pub(in crate::pages::settings::controls) use picker::{pick, typed};

fn line() -> Div {
    div().flex().flex_wrap().items_center().gap(px(8.))
}

fn title(name: impl Into<SharedString>) -> Div {
    div().text_size(px(15.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(name.into())
}

fn section() -> Div {
    card_box().py(px(14.)).gap(px(12.))
}

fn act(id: &'static str, text: impl Into<SharedString>, action: Action, primary: bool, cx: &mut Context<SettingsPage>) -> Stateful<Div> {
    button_sm(id, if primary { Primary } else { Glass }, text).on_click(cx.listener(move |d, _, _, cx| run(d, action.clone(), cx)))
}

/// The way in, on the Controller page.
pub(crate) fn card(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let s = &d.controls.devices;
    let desc = if let Some(dev) = s.device() {
        format!("{}  →  {}", s.name(dev), input::label(&dev.output))
    } else {
        tr!("Emulate a controller and remap buttons for each game.").to_owned()
    };
    section().child(
        line()
            .gap(px(12.))
            .child(icon_badge(Icon::SportsEsports))
            .child(div().flex_1().min_w(px(136.)).child(title(tr!("Controller profiles"))).child(meta_text(desc)))
            .child(button_sm("input-open", Primary, tr!("Manage")).on_click(cx.listener(|d, _, _, cx| {
                d.controls.devices.open = true;
                d.controls.edit = None;
                d.content_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }))),
    )
}

/// A field whose menu may be searched. `on_pick` gets the option's index.
fn select(
    d: &SettingsPage,
    id: &'static str,
    label: &str,
    value: String,
    options: impl FnOnce() -> Vec<SelectOption>,
    searched: bool,
    cx: &mut Context<SettingsPage>,
    on_pick: impl Fn(&mut SettingsPage, usize, &mut Context<SettingsPage>) + 'static,
) -> Div {
    let s = &d.controls.devices;
    let open = s.menu == id;
    let options = if open { options() } else { vec![] };
    let filter = s.filter.as_ref().filter(|_| searched);
    div().flex_1().min_w(px(200.)).child(select_menu_field(
        id,
        Some(label),
        value,
        false,
        open,
        options,
        filter,
        cx,
        move |d, window, cx| {
            let s = &mut d.controls.devices;
            s.menu = if s.menu == id { "" } else { id };
            match &s.filter {
                Some(filter) => filter.update(cx, |f, cx| f.set_value("", window, cx)),
                None => {
                    let filter = new_input(window, cx, "", tr!("Search"));
                    cx.subscribe_in(&filter, window, |_, _, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify()
                        }
                    })
                    .detach();
                    s.filter = Some(filter);
                }
            }
            cx.notify();
        },
        move |d, i, _, cx| {
            d.controls.devices.menu = "";
            on_pick(d, i, cx);
            cx.notify();
        },
    ))
}

fn output_select(
    d: &SettingsPage,
    options: Vec<(String, String)>,
    value: &str,
    cx: &mut Context<SettingsPage>,
    on_pick: impl Fn(&mut State, String) + 'static,
) -> Div {
    let label = options.iter().find(|(id, _)| id == value).map(|(_, l)| l.clone()).unwrap_or_default();
    let list = options.iter().map(|(id, label)| (SharedString::from(label.clone()), id == value).into()).collect();
    select(
        d,
        "input-target",
        tr!("Emulate as"),
        label,
        || list,
        false,
        cx,
        move |d, i, _| {
            if let Some((id, _)) = options.get(i) {
                on_pick(&mut d.controls.devices, id.clone());
            }
        },
    )
}

/// This replaces the section heading so Save and Undo stay accessible while scrolling.
pub(in crate::pages::settings) fn header(d: &SettingsPage, window: &Window, cx: &mut Context<SettingsPage>) -> Option<Div> {
    let s = &d.controls.devices;
    if !s.open {
        return None;
    }
    let wide = crate::pages::settings::room(window) >= 560.;
    let dirty = s.device().is_some() && s.dirty();
    let say = |ic, text: &'static str, tint: Rgba| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(icon(ic, px(15.), tint))
            .when(wide, |r| r.child(help_text(text).text_color(tint)))
    };
    let bar = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .pr(px(44.))
        .min_h(px(32.))
        .child(icon_button("input-back", Icon::ChevronLeft, 22., true).tooltip(crate::ui::tooltip(tr!("Back"))).on_click(cx.listener(
            |d, _, _, cx| {
                let s = &mut d.controls.devices;
                s.stop();
                s.open = false;
                s.menu = "";
                s.confirm = None;
                s.alias = None;
                d.controls.edit = None;
                d.content_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            },
        )))
        .child(section_title(tr!("Controller profiles")).flex_1().min_w_0().truncate());
    Some(if s.busy {
        bar.child(say(Icon::FaSpinner, tr!("Working…"), theme::text_muted()))
    } else if dirty {
        bar.child(help_text(tr!("Unsaved changes")).when(!wide, |t| t.invisible().w(px(0.))))
            .child(button_sm("input-undo", Ghost, tr!("Undo")).on_click(cx.listener(|d, _, _, cx| {
                d.controls.devices.undo_changes();
                cx.notify();
            })))
            .child(
                button_sm_enabled("input-save", Primary, tr!("Save"), true).on_click(cx.listener(|d, _, _, cx| run(d, Action::Save, cx))),
            )
    } else if s.done {
        bar.child(say(Icon::Check, tr!("Done"), theme::success()))
    } else {
        bar
    })
}

pub(crate) fn editor(d: &SettingsPage, window: &Window, cx: &mut Context<SettingsPage>) -> Div {
    let s = &d.controls.devices;
    let snap = &s.snapshot;
    let mut root = div().relative().flex().flex_col().gap(px(12.));
    if let Some((msg, error)) = &s.message {
        let close = icon_button("input-dismiss", Icon::Close, 15., true).tooltip(crate::ui::tooltip(tr!("Close"))).on_click(cx.listener(
            |d, _, _, cx| {
                d.controls.devices.message = None;
                cx.notify();
            },
        ));
        let text = if *error {
            error_box(msg.clone())
        } else {
            notice(Icon::InfoOutlined, theme::accent()).child(help_text(msg.clone()).flex_1().min_w_0().text_color(theme::text_primary()))
        };
        root = root.child(div().flex().items_center().gap(px(8.)).child(text.flex_1().min_w_0()).child(close));
    }
    if let Some(error) = &snap.problem {
        let again = act("input-refresh", tr!("Refresh"), Action::Refresh, false, cx);
        return waiting(root.child(error_box(error.clone())).child(line().child(again)), s.busy);
    }
    let Some(plan) = &snap.setup else { return root.child(help_text(tr!("Loading…"))) };
    let Some(service) = &snap.service else { return waiting(root.child(install(plan, cx)), s.busy) };
    if !service.silent {
        root = root.child(
            notice(Icon::Lock, theme::warning())
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.))
                        .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(tr!("InputPlumber asks for your password")))
                        .child(help_text(tr!(
                            "Until you allow it, profiles do not change by themselves when a game starts or a controller connects."
                        ))),
                )
                .child(act("input-allow", tr!("Allow without asking"), Action::Allow, true, cx)),
        );
    }
    if !plan.enabled && plan.automatic() {
        root = root.child(
            notice(Icon::InfoOutlined, theme::accent())
                .child(
                    help_text(tr!("InputPlumber does not start with the system."))
                        .flex_1()
                        .min_w(px(220.))
                        .text_color(theme::text_primary()),
                )
                .child(act("input-enable", tr!("Enable InputPlumber"), Action::Setup(plan.clone()), false, cx)),
        );
    }
    let controllers = s.controllers();
    if controllers.len() > 1 {
        let items: Vec<(usize, String)> = controllers.iter().map(|(_, name)| name.clone()).enumerate().collect();
        let active = controllers.iter().position(|(id, _)| *id == s.selected).unwrap_or(0);
        let view = cx.entity();
        root = root.child(tabs("input-device", &items, active, move |i, _, cx| {
            let Some((id, _)) = controllers.get(i).cloned() else { return };
            view.update(cx, |d, cx| {
                d.controls.devices.select(id);
                cx.notify();
            });
        }));
    }
    root = if let Some(dev) = s.device() {
        root.child(identity(s, dev, cx)).child(mapping::card(d, window, cx))
    } else if let Some(pad) = s.loose() {
        root.child(takeover(d, pad, cx))
    } else {
        root.child(section().child(crate::ui::heading::empty_state(
            Icon::SportsEsports,
            tr!("No controller found"),
            tr!("Connect one by cable or Bluetooth: it shows here once found."),
        )))
    };
    waiting(root.child(advanced(s, service, plan, cx)), s.busy)
}

/// While something runs the page stays as it is, out of reach.
fn waiting(root: Div, busy: bool) -> Div {
    root.when(busy, |r| r.opacity(0.55).child(div().id("input-busy").absolute().inset_0().occlude()))
}

fn notice(ic: Icon, tint: Rgba) -> Div {
    card_box().flex_row().flex_wrap().items_center().gap(px(12.)).py(px(12.)).child(icon(ic, px(20.), tint))
}

fn install(plan: &Plan, cx: &mut Context<SettingsPage>) -> Div {
    let refresh = act("input-refresh", tr!("Refresh"), Action::Refresh, false, cx);
    let setup = section().child(
        div()
            .flex()
            .gap(px(12.))
            .child(icon_badge(Icon::SportsEsports))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(title(tr!("Make any controller work in every game")))
                    .child(help_text(tr!(
                        "InputPlumber, a free system service, shows your controller to games as an Xbox or PlayStation one and changes what its buttons send."
                    )))
                    .child(meta_text(format!("{}  ·  {}", plan.system, plan.source))),
            ),
    );
    if plan.automatic() {
        let label = if plan.installed { tr!("Enable InputPlumber") } else { tr!("Install InputPlumber") };
        setup
            .child(help_text(tr!("The system will ask for permission to set up InputPlumber and start it at boot.")))
            .child(line().justify_end().child(documentation()).child(act("input-install", label, Action::Setup(plan.clone()), true, cx)))
    } else {
        setup
            .child(help_text(tr!("Set up InputPlumber on the host, then refresh.")))
            .child(line().justify_end().child(documentation()).child(refresh))
    }
}

/// Bluetooth or cable, and the battery.
fn link(s: &State, id: &str, bluetooth: bool) -> Div {
    let mut row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .child(icon(if bluetooth { Icon::BluetoothConnected } else { Icon::Link }, px(14.), theme::text_muted()))
        .child(meta_text(if bluetooth { tr!("Bluetooth") } else { tr!("Wired or dongle") }));
    if let Some(b) = s.snapshot.batteries.get(id) {
        let (ic, tint) = match (b.charging, b.percent) {
            (true, _) => (Icon::BatteryChargingFull, theme::success()),
            (_, 0..=15) => (Icon::Battery1Bar, theme::warning()),
            (_, 16..=45) => (Icon::Battery3Bar, theme::text_muted()),
            (_, 46..=75) => (Icon::Battery5Bar, theme::text_muted()),
            _ => (Icon::BatteryFull, theme::text_muted()),
        };
        row = row.child(
            div()
                .flex()
                .items_center()
                .ml(px(6.))
                .gap(px(1.))
                .child(icon(ic, px(15.), tint))
                .child(meta_text(format!("{}%", b.percent)).text_color(tint)),
        );
    }
    row
}

fn identity(s: &State, dev: &Device, cx: &mut Context<SettingsPage>) -> Div {
    let position = s.position();
    let name = s.name(dev);
    let heading = match &s.alias {
        Some(field) => div().max_w(px(320.)).child(fields::input_box_with(
            field,
            icon_button("input-rename-save", Icon::Check, 17., true)
                .tooltip(crate::ui::tooltip(tr!("Save")))
                .on_click(cx.listener(|d, _, _, cx| commit_name(d, cx)))
                .into_any_element(),
        )),
        None => div().flex().items_center().gap(px(4.)).child(title(name.clone()).min_w_0().truncate()).child(
            icon_button("input-rename", Icon::Edit, 14., true).tooltip(crate::ui::tooltip(tr!("Rename"))).on_click(cx.listener(rename)),
        ),
    };
    let mut facts = link(s, &dev.id, dev.bluetooth.is_some());
    if name != dev.name {
        facts = facts.child(meta_text(format!("·  {}", dev.name)));
    }
    if !dev.output.is_empty() {
        facts = facts.child(icon(Icon::ArrowForward, px(14.), theme::text_muted())).child(
            div()
                .id("input-seen")
                .rounded_full()
                .px(px(9.))
                .py(px(2.))
                .bg(theme::accent_tint())
                .text_size(px(12.5))
                .font_weight(theme::W_BOLD)
                .text_color(theme::readable(theme::accent()))
                .tooltip(crate::ui::tooltip(tr!("What games see now")))
                .child(input::label(&dev.output).to_owned()),
        );
    }
    let mut tools = line().flex_none();
    if position > 0 {
        tools = tools.child(act("input-first", tr!("Player 1"), Action::First, false, cx));
    }
    if dev.rumble {
        tools = tools.child(act("input-rumble", tr!("Test vibration"), Action::Rumble, false, cx));
    }
    if dev.bluetooth.is_some() {
        tools = tools.child(
            icon_button("input-disconnect", Icon::PowerSettingsNew, 18., true)
                .tooltip(crate::ui::tooltip(tr!("Turn off controller")))
                .on_click(cx.listener(|d, _, _, cx| run(d, Action::Disconnect, cx))),
        );
    }
    section()
        .child(
            line()
                .gap(px(12.))
                .child(icon_badge(Icon::SportsEsports))
                .child(div().flex_1().min_w(px(200.)).flex().flex_col().gap(px(3.)).child(heading).child(facts))
                .child(tools),
        )
        .child(div().border_t_1().border_color(theme::row_separator()).child(keeper_row(s, dev, cx)).mb(px(-10.)))
}

/// Whether the controller stays managed without Heronite, which is up to a rule file.
fn keeper_row(s: &State, dev: &Device, cx: &mut Context<SettingsPage>) -> AnyElement {
    let keeper = s.keeper(dev);
    let label = tr!("Always manage this controller");
    let text = s.keeper_text(&keeper);
    let changeable = s.snapshot.setup.as_ref().is_some_and(|p| p.can_configure) && !dev.ids.is_empty();
    if keeper == Keeper::System || !changeable {
        return row(label, Some(&text), icon(Icon::Check, px(20.), theme::success())).into_any_element();
    }
    let on = matches!(keeper, Keeper::Rule(_));
    let wanted = s.kept_output(dev);
    let update = match &keeper {
        Keeper::Rule(current) if *current != wanted => Some(act(
            "input-keep-update",
            tr!("Change to {controller}", controller = input::label(&wanted)),
            Action::Adopt(dev.ids.clone(), wanted.clone()),
            false,
            cx,
        )),
        _ => None,
    };
    let next = if on { Action::Forget } else { Action::Adopt(dev.ids.clone(), wanted) };
    toggle_row("input-keep", label, Some(&text), on)
        .on_click(cx.listener(move |d, _, _, cx| run(d, next.clone(), cx)))
        .map(|row| div().child(row).children(update.map(|u| div().flex().pb(px(12.)).child(u))))
        .into_any_element()
}

fn rename(d: &mut SettingsPage, _: &ClickEvent, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let s = &mut d.controls.devices;
    let field = new_input(window, cx, &s.device().map(|d| s.name(d)).unwrap_or_default(), tr!("Name"));
    field.update(cx, |input, cx| {
        input.select_all(window, cx);
        input.focus(window, cx);
    });
    fields::on_commit(&field, window, cx, |d, _, _, cx| commit_name(d, cx));
    s.alias = Some(field);
    cx.notify();
}

/// The device's own name (or none) clears the one given to it.
fn commit_name(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    let s = &mut d.controls.devices;
    let Some(field) = s.alias.take() else { return };
    let typed = field.read(cx).value().trim().to_string();
    let Some(dev) = s.device() else { return };
    let changed = typed != s.name(dev);
    let name = if typed == dev.name { String::new() } else { typed };
    if changed {
        run(d, Action::Rename(name), cx);
    }
    cx.notify();
}

/// A controller InputPlumber leaves alone: nothing can be mapped until it takes it over.
fn takeover(d: &SettingsPage, pad: &Loose, cx: &mut Context<SettingsPage>) -> Div {
    let s = &d.controls.devices;
    let options = s.outputs().into_iter().map(|k| (k.to_owned(), input::label(k).to_owned())).collect();
    let can = s.snapshot.setup.as_ref().is_some_and(|p| p.can_configure);
    let action = Action::Adopt(pad.ids.clone(), s.takeover.clone());
    let card = section()
        .child(
            line().gap(px(12.)).child(icon_badge(Icon::SportsEsports)).child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(title(pad.name.clone()))
                    .child(link(s, &pad.id, pad.bluetooth.is_some())),
            ),
        )
        .child(help_text(tr!(
            "Games see this controller as it is. Manage it to choose what they see and what each button sends. The system asks for permission once, and other controllers stay as they are."
        )));
    if can {
        card.child(
            line()
                .items_end()
                .child(output_select(d, options, &s.takeover, cx, |s, id| s.takeover = id).max_w(px(320.)))
                .child(div().flex_1())
                .child(act("input-adopt", tr!("Manage this controller"), action, true, cx).mb(px(5.))),
        )
    } else {
        card.child(help_text(tr!("Set up InputPlumber on the host, then refresh.")))
    }
}

/// What concerns InputPlumber as a whole, folded: few need it.
fn advanced(s: &State, service: &Service, plan: &Plan, cx: &mut Context<SettingsPage>) -> Div {
    let head = div()
        .id("input-advanced")
        .flex()
        .items_center()
        .gap(px(8.))
        .py(px(10.))
        .cursor_pointer()
        .child(icon(Icon::Tune, px(17.), theme::text_muted()))
        .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(tr!("Advanced")))
        .child(meta_text(format!("InputPlumber {}  ·  {}", service.version, plan.system)).flex_1().min_w_0().truncate())
        .child(icon(if s.advanced { Icon::ExpandLess } else { Icon::ExpandMore }, px(18.), theme::text_muted()))
        .on_click(cx.listener(|d, _, _, cx| {
            d.controls.devices.advanced = !d.controls.devices.advanced;
            cx.notify();
        }));
    let mut card = card_box().child(head);
    if !s.advanced {
        return card;
    }
    let part = || div().border_t_1().border_color(theme::row_separator());
    let manage = service.manage;
    card = card.child(
        part().child(
            toggle_row(
                "input-manage",
                tr!("Manage all compatible controllers"),
                Some(tr!("Affects all apps. Turn off Steam Input if you see duplicate presses.")),
                manage,
            )
            .on_click(cx.listener(move |d, _, _, cx| run(d, Action::Manage(!manage), cx))),
        ),
    );
    if plan.can_configure && s.joycons() {
        let on = plan.joycons;
        card = card.child(
            part().child(
                toggle_row(
                    "input-joycons",
                    tr!("Join two Joy-Con 2 as one controller"),
                    Some(tr!("Experimental: Linux has to see both halves. Games get an Xbox 360 controller.")),
                    on,
                )
                .on_click(cx.listener(move |d, _, _, cx| run(d, Action::JoyCons(!on), cx))),
            ),
        );
    }
    card.child(
        part().child(line().py(px(10.)).child(act("input-refresh", tr!("Refresh"), Action::Refresh, false, cx)).child(documentation())),
    )
}

fn documentation() -> Stateful<Div> {
    button_sm("input-docs", Ghost, tr!("Documentation")).on_click(|_, _, cx| cx.open_url("https://github.com/ShadowBlip/InputPlumber"))
}
