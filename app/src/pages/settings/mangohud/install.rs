//! The top of the section (MangoHud is installed and can be tried, or how to install it on this
//! system) and the card of the settings file at its bottom.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::mangohud::install::{Family, Install};

use super::SettingsPage;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button, button_sm, card_box, icon_button_sm, row, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::icon;

const GUIDE: &str = "https://github.com/flightlessmango/MangoHud#installation";

/// An installation started from the section.
#[derive(Default)]
pub(super) struct Progress {
    expanded: bool,
    running: bool,
    /// The last line the package manager printed.
    line: Option<String>,
    result: Option<Result<(), String>>,
}

/// Installs MangoHud with the system's package manager (`pkexec` asks for the password).
/// `HERONITE_DEBUG_MANGOHUD_INSTALL=ok|fail`: pretends, for screenshots.
pub(super) fn start(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    let Some(install) = d.mangohud.found.as_ref().map(|f| f.install.clone()) else { return };
    if d.mangohud.install.running {
        return;
    }
    let fake = crate::env::value("HERONITE_DEBUG_MANGOHUD_INSTALL");
    if install.run.is_none() && fake.is_none() {
        return;
    }
    d.mangohud.install = Progress { expanded: true, running: true, line: None, result: None };
    cx.notify();
    let last: Arc<Mutex<Option<String>>> = Arc::default();
    let task = cx.background_spawn({
        let last = last.clone();
        async move {
            let line = move |l: String| *last.lock().unwrap_or_else(|e| e.into_inner()) = Some(l);
            match fake.as_deref() {
                Some(outcome) => pretend(outcome, &install, &line),
                None => heronite_launch::mangohud::install::run(&install, &line),
            }
        }
    });
    cx.spawn(async move |this, cx| loop {
        cx.background_executor().timer(Duration::from_millis(250)).await;
        let line = last.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let running = this.update(cx, |d, cx| {
            if line.is_some() && d.mangohud.install.line != line {
                d.mangohud.install.line = line;
                cx.notify();
            }
            d.mangohud.install.running
        });
        if !matches!(running, Ok(true)) {
            break;
        }
    })
    .detach();
    cx.spawn(async move |this, cx| {
        let res = task.await;
        this.update(cx, |d, cx| {
            let ok = res.is_ok();
            d.mangohud.install.running = false;
            d.mangohud.install.expanded = true;
            d.mangohud.install.result = Some(res);
            if ok {
                if crate::env::value("HERONITE_DEBUG_MANGOHUD_INSTALL").is_some() {
                    if let Some(f) = d.mangohud.found.as_mut() {
                        f.mangohud = Some("/usr/bin/mangohud".into());
                    }
                } else {
                    super::look_around(d, cx);
                }
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

fn pretend(outcome: &str, install: &Install, line: &(dyn Fn(String) + Sync)) -> Result<(), String> {
    let pause = || std::thread::sleep(Duration::from_millis(1200));
    if install.needs_admin {
        line(tr!("Waiting for the administrator password\u{2026}").into());
        pause();
    }
    line("resolving dependencies...".into());
    pause();
    line("(1/2) installing mangohud".into());
    pause();
    if outcome == "fail" {
        return Err(tr!(
            "The installation failed ({status}): {output}",
            status = "exit status: 1",
            output = "error: target not found: mangohud"
        ));
    }
    line("(2/2) installing lib32-mangohud".into());
    pause();
    Ok(())
}

/// Runs a small 3D program in MangoHud with these settings: they change live while it runs.
fn try_it(d: &SettingsPage) {
    let Some(found) = d.mangohud.found.as_ref() else { return };
    let (Some(mangohud), Some(tester)) = (found.mangohud.clone(), found.tester.clone()) else { return };
    let path = d.mangohud.path.clone();
    std::thread::spawn(move || {
        let mut cmd = std::process::Command::new(mangohud);
        // The settings shown here, even where `/etc/MangoHud.conf` would win.
        cmd.arg(tester).env("MANGOHUD_CONFIGFILE", path).stdin(std::process::Stdio::null());
        match cmd.spawn() {
            Ok(mut child) => {
                let _ = child.wait();
            }
            Err(e) => log::warn!("MangoHud: trying it: {e}"),
        }
    });
}

/// What to do once the command ran, for the systems where Heronite cannot run it.
fn after_note(family: Family) -> Option<&'static str> {
    match family {
        Family::Atomic => Some(tr!("It shows after the computer restarts into the new image.")),
        Family::Nix => Some(tr!("Add it to your system's configuration, then rebuild it (nixos-rebuild switch).")),
        Family::SteamOs => Some(tr!("SteamOS comes with MangoHud: this one is for Steam's Flatpak.")),
        Family::Unknown => Some(tr!("Your distribution's package is usually called mangohud.")),
        _ => None,
    }
}

fn command_box(command: String) -> Div {
    let copy = {
        let command = command.clone();
        icon_button_sm("mh-copy-command", ButtonKind::Glass, Icon::ContentCopy, tr!("Copy"), true, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(command.clone()))
        })
    };
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .pl(px(14.))
        .pr(px(6.))
        .py(px(6.))
        .rounded(px(12.))
        .bg(theme::recess_a(0.3))
        .border_1()
        .border_color(theme::ink_a(0.08))
        .child(div().flex_1().min_w_0().font_family(theme::font_mono()).text_size(px(13.)).text_color(theme::text_primary()).child(command))
        .child(copy)
}

fn missing(d: &SettingsPage, install: &Install, cx: &mut Context<SettingsPage>) -> Div {
    let p = &d.mangohud.install;
    let can_run = install.run.is_some() || crate::env::value("HERONITE_DEBUG_MANGOHUD_INSTALL").is_some();
    let title = div()
        .id("mh-install-details")
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(theme::r_item()))
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.06)))
        .child(icon(Icon::Warning, px(17.), theme::warning()))
        .child(div().flex_1().min_w_0().text_size(px(14.)).child(tr!("MangoHud is not installed")))
        .child(div().text_size(px(13.)).text_color(theme::accent()).child(if p.running {
            tr!("Installing…")
        } else {
            tr!("Installation")
        }))
        .child(icon(if p.expanded { Icon::ExpandLess } else { Icon::ExpandMore }, px(18.), theme::nav_text()))
        .on_click(cx.listener(|d, _, _, cx| {
            d.mangohud.install.expanded = !d.mangohud.install.expanded;
            cx.notify();
        }));
    let card = card_box().p_0().child(title);
    if !p.expanded {
        return card;
    }
    let lead =
        meta_text(tr!("Everything below can be set already: games show the HUD once MangoHud is installed and their settings turn it on."));
    let on = div().text_size(px(13.)).text_color(theme::text_muted()).child(match (&install.system, can_run) {
        (Some(system), true) => tr!("On {system}, the command is:", system),
        (Some(system), false) => tr!("On {system}, run in a terminal:", system),
        (None, true) => tr!("The command is:").to_string(),
        (None, false) => tr!("Run in a terminal:").to_string(),
    });
    let mut body = div().flex().flex_col().px(px(16.)).pb(px(14.)).gap(px(10.)).child(lead);
    match install.command.clone() {
        Some(command) => body = body.child(on).child(command_box(command)),
        None => body = body.child(meta_text(tr!("Heronite does not know this system's package manager."))),
    }
    body = body.children(after_note(install.family).map(meta_text));
    if matches!(p.result, Some(Ok(()))) && install.restart {
        let done = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(theme::success())
            .child(icon(Icon::Check, px(16.), theme::success()))
            .child(tr!("Installed. Restart Heronite so the games it starts can use it."));
        return card.child(body.child(done));
    }
    let mut actions = div().flex().flex_wrap().items_center().gap(px(10.)).pt(px(2.));
    if can_run {
        let label = if p.running { tr!("Installing\u{2026}") } else { tr!("Install MangoHud") };
        actions = actions.child(icon_button_sm(
            "mh-install",
            ButtonKind::Primary,
            Icon::Download,
            label,
            !p.running,
            cx.listener(|d, _, _, cx| start(d, cx)),
        ));
        if install.needs_admin && !p.running {
            actions = actions.child(meta_text(tr!("Your system asks for the administrator password.")));
        }
    }
    actions = actions
        .child(icon_button_sm("mh-guide", ButtonKind::Ghost, Icon::OpenInNew, tr!("Other systems"), true, |_, _, cx| cx.open_url(GUIDE)));
    body = body.child(actions);
    if p.running {
        let line = p.line.clone().unwrap_or_else(|| tr!("Starting\u{2026}").to_string());
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(icon(Icon::FaSpinner, px(13.), theme::accent()))
                .child(div().min_w_0().truncate().font_family(theme::font_mono()).child(line)),
        );
    }
    if let Some(Err(e)) = &p.result {
        body = body.child(div().text_size(px(12.5)).text_color(theme::danger_text()).child(e.clone()));
    }
    card.child(body)
}

fn installed(d: &SettingsPage, path: &str, cx: &mut Context<SettingsPage>) -> Div {
    let found = d.mangohud.found.as_ref();
    let just = matches!(d.mangohud.install.result, Some(Ok(())));
    let lead = if just {
        tr!("Installed. Games started from now on can show it.").to_string()
    } else {
        tr!("Games show it when their settings turn it on: Game settings → Performance → MangoHud. What it shows and how it looks is set here, for every game.").to_string()
    };
    let title = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(icon(Icon::Check, px(18.), theme::success()))
        .child(div().text_size(px(15.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(tr!("MangoHud is installed")))
        .children(found.and_then(|f| f.health.version.clone()).map(|v| div().text_size(px(12.5)).text_color(theme::text_muted()).child(v)))
        .child(div().min_w_0().truncate().text_size(px(12.)).text_color(theme::text_dim()).child(path.to_string()));
    let tester = found.and_then(|f| f.tester.clone());
    let try_button = match tester {
        Some(t) => {
            let name = std::path::Path::new(&t).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(t);
            icon_button_sm("mh-try", ButtonKind::Glass, Icon::PlayArrow, tr!("Try it"), true, cx.listener(|d, _, _, _| try_it(d)))
                .tooltip(crate::ui::tooltip(tr!("Opens {program} with the HUD: changes here show in it at once.", program = name)))
                .into_any_element()
        }
        None => div().into_any_element(),
    };
    let warnings = found.map(|f| warnings(&f.health)).unwrap_or_default();
    card_box()
        .py(px(14.))
        .child(div().flex().items_center().justify_between().gap(px(12.)).child(div().flex_1().min_w_0().child(title)).child(try_button))
        .child(div().pt(px(6.)).child(meta_text(lead)))
        .child(div().pt(px(4.)).child(meta_text(tr!(
            "Steam games start with their launch options in Steam: Game defaults → Performance → MangoHud → Also in Steam games puts it in them."
        ))))
        .children((!warnings.is_empty()).then(|| {
            div().flex().flex_col().gap(px(6.)).pt(px(10.)).children(warnings.into_iter().map(|w| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(theme::text_primary())
                    .child(div().pt(px(1.)).child(icon(Icon::Warning, px(14.), theme::warning())))
                    .child(div().flex_1().min_w_0().child(w))
            }))
        }))
}

/// What keeps MangoHud from showing in some games though it is installed.
fn warnings(h: &heronite_launch::mangohud::check::Health) -> Vec<String> {
    use heronite_launch::mangohud::check::Override;
    let mut out = Vec::new();
    if h.misses_32_bit() {
        out.push(tr!("Only the 64-bit MangoHud is installed: 32-bit games show no HUD. Install its 32-bit package too (lib32-mangohud, mangohud:i386 or mangohud.i686).").to_string());
    }
    if h.misses_mangoapp() {
        out.push(tr!("Games in gamescope show no HUD: gamescope draws it with mangoapp, which is not installed (it comes with MangoHud in most distributions).").to_string());
    }
    for o in &h.overrides {
        out.push(match o {
            Override::Config(v) => tr!("MANGOHUD_CONFIG={value} is set in your session: MangoHud ignores this file.", value = v),
            Override::ConfigFile(v) => {
                tr!("MANGOHUD_CONFIGFILE={value} is set in your session: MangoHud reads that file instead of this one.", value = v)
            }
            Override::Disabled => tr!("DISABLE_MANGOHUD=1 is set in your session: Vulkan games and Windows games show no HUD.").to_string(),
        });
    }
    out
}

pub(super) fn status(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let Some(found) = d.mangohud.found.as_ref() else {
        return card_box().py(px(14.)).child(meta_text(tr!("Looking for MangoHud\u{2026}"))).into_any_element();
    };
    match found.mangohud.clone() {
        Some(path) => installed(d, &path, cx).into_any_element(),
        None => {
            let install = found.install.clone();
            missing(d, &install, cx).into_any_element()
        }
    }
}

/// The settings file: where it is, what reads something else, opening its folder and going back
/// to MangoHud's own settings.
pub(super) fn file_card(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let path = d.mangohud.path.display().to_string();
    let open = button_sm("mh-open-folder", ButtonKind::Glass, tr!("Open folder")).on_click(cx.listener(|d, _, _, _| {
        if let Some(dir) = d.mangohud.path.parent() {
            let _ = std::fs::create_dir_all(dir);
            if let Err(e) = super::super::open_folder(dir) {
                log::warn!("MangoHud: opening {}: {e}", dir.display());
            }
        }
    }));
    let mut notes: Vec<String> = vec![tr!("MangoHud reads this file again when it changes, in games already running.").into()];
    if let Some(backup) = &d.mangohud.backup {
        notes.push(tr!("Your file from before Heronite changed it is kept beside it: {file}", file = backup.display()));
    }
    if let Some(f) = d.mangohud.found.as_ref() {
        if f.system_file {
            notes.push(tr!("/etc/MangoHud.conf exists: MangoHud reads it instead of this file, except in the games Heronite runs itself (not through Steam or a store's app).").into());
        }
        if f.game_files > 0 {
            notes.push(heronite_i18n::trn!(
                f.game_files,
                "{n} game has a file of its own in this folder, which it reads instead.",
                "{n} games have a file of their own in this folder, which they read instead."
            ));
        }
    }
    let reset: AnyElement = if d.mangohud.confirm_reset {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(tr!("Reset MangoHud's settings?")))
            .child(button_sm("mh-reset-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|d, _, _, cx| {
                d.mangohud.confirm_reset = false;
                cx.notify();
            })))
            .child(
                button_sm("mh-reset-yes", ButtonKind::Danger, tr!("Reset"))
                    .on_click(cx.listener(|d, _, window, cx| super::reset(d, window, cx))),
            )
            .into_any_element()
    } else {
        button("mh-reset", ButtonKind::Ghost, tr!("Reset"))
            .on_click(cx.listener(|d, _, _, cx| {
                d.mangohud.confirm_reset = true;
                cx.notify();
            }))
            .into_any_element()
    };
    let path_row = row("MangoHud.conf", Some(&path), open).into_any_element();
    let reset_row = row(
        tr!("Back to MangoHud's own settings"),
        Some(tr!("Its default rows and look. A file of your own is kept beside it first.")),
        reset,
    )
    .into_any_element();
    let mut c = crate::ui::controls::card([path_row, reset_row]);
    c = c.child(div().flex().flex_col().gap(px(4.)).pb(px(12.)).children(notes.into_iter().map(meta_text)));
    c
}
