use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_emulation::install::InstallOption;
use heronite_emulation::EmulatorDefinition;
use heronite_i18n::tr;

use super::{activity, system_line, EmulatorInstallDialog, State};
use crate::icons::Icon;
use crate::pages::emulators::icon::of_definition;
use crate::pages::{status_pill, tag_pill};
use crate::services::emulator_installs::{Job, JobState};
use crate::theme;
use crate::ui::controls::{button, button_sm, button_sm_enabled, card_box, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::dropdown::{menu_item, menu_panel, menu_separator};
use crate::ui::fields::{meta_text, paragraph, search_box};
use crate::ui::icon;

/// The width of the method menu's button, so the Install buttons line up.
const METHOD_W: f32 = 118.;

/// Its first platforms, for the line under its name.
fn platforms(def: &EmulatorDefinition) -> String {
    let mut names: Vec<&str> = def.profiles.iter().map(|p| p.platform_name.as_str()).filter(|n| !n.is_empty()).collect();
    names.dedup();
    if names.len() <= 4 {
        names.join(" \u{b7} ")
    } else {
        format!("{} \u{b7} {}", names[..4].join(" \u{b7} "), tr!("+{n} more", n = names.len() - 4))
    }
}

fn line(text: impl Into<SharedString>) -> Div {
    div().min_w_0().text_size(px(12.)).text_color(theme::text_muted()).truncate().child(text.into())
}

fn progress_bar(fraction: f32) -> Div {
    div()
        .mt(px(4.))
        .h(px(4.))
        .w_full()
        .rounded_full()
        .bg(theme::ink_a(0.1))
        .child(div().h_full().w(relative(fraction.clamp(0., 1.))).rounded_full().bg(theme::accent()))
}

impl EmulatorInstallDialog {
    pub(super) fn render_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let area = crate::ui::content_size(window);
        // A fixed height: the dialog does not jump while the search narrows the list.
        let width = 760f32.min(f32::from(area.width) * 0.92 - 64.) + 64.;
        // Room for the lines around it: the downloads folder line, an error (three lines at most)
        // and the lead paragraph's second line in a narrower dialog stay in view without
        // scrolling the dialog.
        let above = 310.
            + if self.shows_downloads() { 24. } else { 0. }
            + if self.error.is_some() { 66. } else { 0. }
            + if width < 800. { 22. } else { 0. };
        let list_h = (f32::from(area.height) * 0.95 - above).clamp(200., 640.);
        let shown = self.shown();
        let mut list =
            div().id("emu-install-list").flex().flex_col().gap(px(2.)).h(px(list_h)).overflow_y_scroll().track_scroll(&self.list_scroll);
        for def in &shown {
            list = list.child(self.render_row(def, cx));
        }
        if shown.is_empty() {
            list = list.child(div().px(px(8.)).py(px(14.)).child(meta_text(tr!("No emulator or system matches this search."))));
        }
        let system = {
            let installs = self.installs.read(cx);
            match installs.system() {
                Some(s) => system_line(s),
                None => tr!("Looking at what this computer can install with\u{2026}").to_string(),
            }
        };
        let system = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(Icon::Computer, px(15.), theme::text_muted()))
            .child(div().min_w_0().flex_1().text_size(px(12.5)).text_color(theme::text_muted()).child(system))
            .children(self.detecting.then(|| {
                div().flex_none().text_size(px(12.5)).text_color(theme::text_dim()).child(tr!("Looking for emulators on this PC\u{2026}"))
            }));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(paragraph(tr!("Heronite downloads or installs the emulator for you, then adds it here, ready for its ROM folders.")))
            .child(div().flex().child(search_box(&self.search)))
            .child(div().flex().flex_col().gap(px(6.)).child(system).children(self.render_downloads(cx)))
            .child(card_box().py(px(6.)).child(list))
            .children(
                self.error
                    .clone()
                    .map(|e| div().text_color(theme::danger_text()).text_size(px(13.)).line_clamp(3).text_ellipsis().child(e)),
            );

        let running = self.installs.read(cx).running().count() > 0;
        let footer = div()
            .flex()
            .flex_1()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .children(running.then(|| tr!("Installs go on after you close this window."))),
            )
            .child(button("emu-install-close", ButtonKind::Glass, tr!("Close")).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
            .into_any_element();
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps { id: "emulator-install".into(), title: tr!("Install emulators").into(), width, height: None },
            body.into_any_element(),
            Some(footer),
            move |_, cx| {
                entity.update(cx, |this, cx| this.close(cx)).ok();
            },
        )
    }

    fn render_row(&self, def: &EmulatorDefinition, cx: &mut Context<Self>) -> Div {
        let id = def.id.as_str();
        let state = self.state(id, cx);
        let name = div()
            .min_w_0()
            .truncate()
            .font_weight(theme::W_BOLD)
            .text_size(px(14.))
            .text_color(theme::text_primary())
            .child(def.name.clone());
        let mut title = div().flex().items_center().gap(px(8.)).min_w_0().child(name);
        let mut info = div().flex().flex_col().gap(px(2.)).flex_1().min_w_0();
        let mut right = div().flex().flex_none().items_center().gap(px(6.));
        match &state {
            State::Added => {
                title = title.child(tag_pill(tr!("Added")));
                info = info.child(title).child(line(platforms(def)));
            }
            State::Found => {
                title = title.child(status_pill(tr!("On this PC"), theme::accent()));
                info = info.child(title).child(line(platforms(def)));
                let busy = self.adding.contains(id);
                let label = if busy { tr!("Adding\u{2026}") } else { tr!("Add") };
                let mut add = button_sm_enabled(SharedString::from(format!("emu-install-add-{id}")), ButtonKind::Primary, label, !busy);
                if !busy {
                    let id = id.to_string();
                    add = add.on_click(cx.listener(move |this, _, _, cx| this.add_found(&id, cx)));
                }
                right = right.child(add);
            }
            State::Install => {
                info = info.child(title).child(line(platforms(def)));
                right = right.children(self.render_install(id, false, cx));
            }
            State::Nothing => {
                info = info.child(title).child(line(tr!("No automatic install here")));
                if let Some(url) = def.website.clone() {
                    right = right.child(
                        button_sm(SharedString::from(format!("emu-install-web-{id}")), ButtonKind::Ghost, tr!("Website"))
                            .on_click(move |_, _, _| crate::ui::open_external(&url)),
                    );
                }
            }
            State::Job(job) => {
                info = info.child(title.child(tag_pill(job.label.clone())));
                let (more, actions) = self.render_job(id, job, cx);
                info = info.children(more);
                right = right.children(actions);
            }
        }
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(8.))
            .py(px(8.))
            .rounded(px(theme::R_ITEM))
            .when(matches!(state, State::Added), |d| d.opacity(0.6))
            .child(div().flex_none().child(icon(of_definition(id), px(20.), theme::text_muted())))
            .child(info)
            .child(right)
    }

    /// The lines under an installing (installed, failed) emulator's name, and its buttons.
    fn render_job(&self, id: &str, job: &Job, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        match &job.state {
            JobState::Running { progress, cancel } => {
                let a = activity(progress.as_ref());
                let stopping = cancel.load(std::sync::atomic::Ordering::Relaxed);
                let text = match a.fraction {
                    Some(f) => format!("{}% \u{b7} {}", (f * 100.).round() as u32, a.text),
                    None => a.text,
                };
                let mut what = div().min_w_0().truncate().text_size(px(12.)).text_color(theme::accent()).child(text);
                if a.raw {
                    what = what.font_family(theme::font_mono()).text_color(theme::text_muted());
                }
                let mut lines = vec![what.into_any_element()];
                if let Some(f) = a.fraction {
                    lines.push(progress_bar(f).into_any_element());
                }
                let label = if stopping { tr!("Stopping\u{2026}") } else { tr!("Cancel") };
                let mut b = button_sm_enabled(SharedString::from(format!("emu-install-cancel-{id}")), ButtonKind::Glass, label, !stopping);
                if !stopping {
                    let id = id.to_string();
                    b = b.on_click(cx.listener(move |this, _, _, cx| this.cancel(&id, cx)));
                }
                (lines, vec![b.into_any_element()])
            }
            JobState::Done(installed) => {
                let headline = match (&installed.emulator, installed.already_added) {
                    (Some(_), false) => tr!("Installed and added"),
                    (Some(_), true) => tr!("Installed. It was already added"),
                    (None, _) => tr!("Installed"),
                };
                let ok = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .text_size(px(12.5))
                    .text_color(theme::success())
                    .child(icon(Icon::Check, px(14.), theme::success()))
                    .child(div().min_w_0().truncate().child(headline));
                let mut lines = vec![ok.into_any_element()];
                if let Some(note) = installed.note.clone() {
                    lines.push(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_muted())
                            .line_clamp(3)
                            .text_ellipsis()
                            .child(note)
                            .into_any_element(),
                    );
                }
                let actions = installed
                    .emulator
                    .is_some()
                    .then(|| {
                        let id = id.to_string();
                        button_sm(SharedString::from(format!("emu-install-folder-{id}")), ButtonKind::Primary, tr!("Add ROM folder"))
                            .on_click(cx.listener(move |this, _, _, cx| this.add_rom_folder(&id, cx)))
                            .into_any_element()
                    })
                    .into_iter()
                    .collect();
                (lines, actions)
            }
            JobState::Failed(why) => {
                let error = div().text_size(px(12.5)).text_color(theme::danger_text()).line_clamp(3).text_ellipsis().child(why.clone());
                (vec![error.into_any_element()], self.render_install(id, true, cx))
            }
        }
    }

    /// Install (or Retry) and the menu of the ways to install.
    fn render_install(&self, id: &str, retry: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((_, chosen)) = self.chosen(id, cx) else { return vec![] };
        let can = chosen.available;
        let label = if retry { tr!("Retry") } else { tr!("Install") };
        let mut install = button_sm_enabled(SharedString::from(format!("emu-install-go-{id}")), ButtonKind::Primary, label, can);
        if can {
            let id = id.to_string();
            install = install.on_click(cx.listener(move |this, _, _, cx| this.install(&id, cx)));
        }
        let toggle = {
            let id = id.to_string();
            button_sm(SharedString::from(format!("emu-install-method-{id}")), ButtonKind::Glass, chosen.label.clone())
                .min_w(px(METHOD_W))
                .justify_between()
                .child(icon(Icon::ExpandMore, px(14.), theme::button_text()))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(&id, cx)))
        };
        let menu = (self.menu.as_deref() == Some(id)).then(|| self.render_menu(id, cx));
        vec![install.into_any_element(), div().relative().child(toggle).children(menu).into_any_element()]
    }

    fn render_menu(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let options = self.options.get(id).map(Vec::as_slice).unwrap_or_default();
        let chosen = self.chosen(id, cx).map(|(i, _)| i);
        let mut panel = menu_panel(340.).w(px(380.));
        for (i, o) in options.iter().enumerate() {
            panel = panel.child(self.render_option(id, i, o, chosen == Some(i), cx));
        }
        let command = self.chosen(id, cx).and_then(|(_, o)| o.command.clone());
        let website = Self::definition(id).and_then(|d| d.website.clone());
        if command.is_some() || website.is_some() {
            panel = panel.child(menu_separator());
        }
        if command.is_some() {
            let id = id.to_string();
            panel = panel.child(
                menu_item("emu-install-copy", false)
                    .child(icon(Icon::ContentCopy, px(15.), theme::text_muted()))
                    .child(tr!("Copy command"))
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_command(&id, cx))),
            );
        }
        if website.is_some() {
            let id = id.to_string();
            panel = panel.child(
                menu_item("emu-install-site", false)
                    .child(icon(Icon::OpenInNew, px(15.), theme::text_muted()))
                    .child(tr!("Open website"))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_website(&id, cx))),
            );
        }
        let dialog = cx.entity().downgrade();
        let close = move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
            dialog
                .update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                })
                .ok();
        };
        // Over the dialog (painted at priority 30): a catcher that closes the menu on a click
        // elsewhere, and the menu kept inside the window.
        let catcher = deferred(
            anchored()
                .position(point(px(0.), px(0.)))
                .child(div().id("emu-install-menu-catcher").w(px(20000.)).h(px(20000.)).occlude().on_mouse_down(MouseButton::Left, close)),
        )
        .with_priority(40);
        let menu =
            deferred(anchored().anchor(Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(
                div().id("emu-install-menu").occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(panel),
            ))
            .with_priority(41);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(catcher)
            .child(div().absolute().top(px(34.)).right_0().child(menu))
            .into_any_element()
    }

    fn render_option(&self, id: &str, i: usize, o: &InstallOption, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let hint = if o.needs_admin {
            Some(tr!("Asks for the administrator password"))
        } else if o.in_terminal {
            Some(tr!("Opens your terminal"))
        } else {
            None
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_none().font_weight(theme::W_BOLD).child(o.label.clone()))
            .children(active.then(|| icon(Icon::Check, px(14.), theme::accent())))
            .children(
                hint.filter(|_| o.available).map(|h| div().min_w_0().truncate().text_size(px(11.5)).text_color(theme::text_dim()).child(h)),
            );
        let detail = match (&o.unavailable, o.available) {
            (Some(why), false) => div().text_size(px(12.)).text_color(theme::warning()).child(why.clone()),
            _ => div().text_size(px(12.)).text_color(theme::text_muted()).child(o.detail.clone()),
        };
        let command = o
            .command
            .clone()
            .map(|c| div().min_w_0().truncate().font_family(theme::font_mono()).text_size(px(11.5)).text_color(theme::text_dim()).child(c));
        let content = div().flex().flex_col().gap(px(2.)).flex_1().min_w_0().child(head).child(detail).children(command);
        let row_id = SharedString::from(format!("emu-install-opt-{i}"));
        if !o.available {
            return div()
                .id(row_id)
                .flex()
                .w_full()
                .py(px(7.))
                .px(px(10.))
                .text_size(px(14.))
                .opacity(0.6)
                .child(content)
                .into_any_element();
        }
        let (id, method) = (id.to_string(), o.method);
        menu_item(row_id, active)
            .items_start()
            .child(content)
            .on_click(cx.listener(move |this, _, _, cx| this.pick(&id, method, cx)))
            .into_any_element()
    }
}
