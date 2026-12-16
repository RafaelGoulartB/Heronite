//! Game settings in console mode: full screen, the game's art
//! on top with its cover and title, tabs on LB / RB, one focused row at a
//! time. The Heroic tabs are the settings panel's console rows; Launch,
//! Details and Images have their own rows here.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{n_, tr};
use heronite_launch::native::{ExecutableKind, Platform};
use heronite_metadata::ArtKind;

use super::details::TAG_FIELDS;
use super::{GameSettingsDialog, Tab};
use crate::console::browser::{Browser, BrowserEvent, PickKind};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row, RowStyle, Value};
use crate::console::osk::{Osk, OskEvent};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::dialogs::covers::CoversDialog;
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::theme;

const RUN_AS: [(&str, &str); 3] =
    [("auto", n_!("Automatic (from the file)")), ("linux", n_!("Linux native")), ("windows", n_!("Windows (Wine / Proton)"))];

/// Which text field a keyboard edit goes to.
#[derive(Clone, Copy)]
enum Field {
    Name,
    SortName,
    Release,
    ManualScore,
    Websites,
    Description,
    Notes,
    Tag(usize),
}

impl GameSettingsDialog {
    fn console_set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.console_list.reset();
        if let (Some(section), Some((panel, _))) = (tab.section(), self.panel.as_ref()) {
            panel.update(cx, |p, cx| {
                p.set_section(section, window, cx);
                p.console_reset();
            });
        }
        if tab == Tab::Saves {
            if let Some(view) = &self.backups {
                view.update(cx, |v, cx| {
                    v.console_reset();
                    v.shown(cx);
                });
            }
        }
        cx.notify();
    }

    fn console_rows(&self, cx: &App) -> Vec<Row> {
        match self.tab {
            Tab::Actions => {
                // The action editor takes the whole tab.
                let mut rows = Vec::new();
                if self.actions.editor.is_none() {
                    rows.push(Row::header(tr!("Play")));
                    rows.extend(if self.launch.is_some() { self.console_local_play_rows(cx) } else { vec![self.console_play_row()] });
                }
                rows.extend(self.console_action_rows(cx));
                rows
            }
            _ => self.console_info_rows(cx),
        }
    }

    /// How a local game starts: an executable and "run as", or a command.
    fn console_local_play_rows(&self, cx: &App) -> Vec<Row> {
        {
            {
                let Some(l) = self.launch.as_ref() else { return Vec::new() };
                let exe = l.executable.read(cx).value().to_string();
                let dirty = l.dirty(cx);
                let start = Row::choice(
                    "start",
                    tr!("Start with"),
                    vec![tr!("An executable").into(), tr!("A command").into()],
                    usize::from(l.by_command),
                );
                let save = Row::action("save-launch", if l.saved && !dirty { tr!("Saved") } else { tr!("Save") })
                    .icon(Icon::Save)
                    .enabled(dirty && l.can_save(cx) && self.busy.is_none());
                if l.by_command {
                    use super::launch::LaunchState;
                    let mut command = Row::text("command", tr!("Command"), LaunchState::text(&l.command, cx)).icon(Icon::Edit);
                    command = match l.command_problem(cx) {
                        Some(p) => command.desc(p),
                        None => {
                            command.desc(tr!("Runs inside the game folder, like a terminal opened there. Example: ./start.sh --fullscreen"))
                        }
                    };
                    return vec![
                        start,
                        Row::text("folder", tr!("Game folder"), LaunchState::text(&l.folder, cx)).icon(Icon::FolderOpen),
                        command,
                        save,
                    ];
                }
                let detected = match l.detected {
                    ExecutableKind::Linux => tr!("Linux program"),
                    ExecutableKind::Windows => tr!("Windows program"),
                    ExecutableKind::Unknown => tr!("Unknown file type"),
                };
                use heronite_launch::host::{run_mode, unavailable_reason, RunMode};
                // Windows runs a Windows program as it is: nothing to add.
                let desc = match (l.exists, l.effective, run_mode(l.effective.into())) {
                    (false, ..) => tr!("File not found").into(),
                    (_, Platform::Linux, RunMode::Native) => {
                        let effective = tr!("runs natively on Linux");
                        tr!("{detected}, {effective}", detected, effective)
                    }
                    (_, _, RunMode::Wine) => {
                        let effective = tr!("runs through Wine / Proton");
                        tr!("{detected}, {effective}", detected, effective)
                    }
                    (_, _, RunMode::Native) => detected.to_string(),
                    (_, platform, RunMode::Unavailable) => unavailable_reason(platform.into()),
                };
                let index = RUN_AS.iter().position(|(v, _)| *v == l.run_as).unwrap_or(0);
                // A command and "Run as" are Linux's (see `launch::linux_options`).
                let linux = super::launch::linux_options();
                let mut rows: Vec<Row> = linux.then_some(start).into_iter().collect();
                rows.push(Row::text("exe", tr!("Executable"), exe.clone()).icon(Icon::Description).desc(desc));
                if linux {
                    rows.push(Row::choice("run-as", tr!("Run as"), RUN_AS.iter().map(|(_, t)| SharedString::from(tr(t))).collect(), index));
                }
                rows.push(save);
                rows
            }
        }
    }

    fn console_info_rows(&self, cx: &App) -> Vec<Row> {
        match self.tab {
            Tab::Game => {
                let d = &self.details;
                let form = self.read_form(cx);
                let dirty = form != self.initial;
                let mut rows = vec![
                    // One way in: the Covers dialog shows every picture and
                    // has its own Reset (Start › Options).
                    Row::header(tr!("Images")),
                    Row::action("img-find", tr!("Change pictures\u{2026}"))
                        .icon(Icon::Image)
                        .enabled(self.busy.is_none())
                        .desc(tr!("Covers, backgrounds and logos, from the web or a file")),
                    Row::header(tr!("Details")),
                    Row::text("f:name", tr!("Name"), d.name.read(cx).value().to_string()),
                    Row::text("f:sort-name", tr!("Sorting name"), d.sort_name.read(cx).value().to_string())
                        .desc(tr!("Only orders the games A–Z: the name shown stays the same.")),
                    Row::text("f:release", tr!("Release date"), d.release.read(cx).value().to_string()),
                    Row::text("f:manual-score", tr!("Manual score"), d.manual_score.read(cx).value().to_string()),
                    Row::text("f:websites", tr!("Websites"), d.websites.read(cx).value().to_string()),
                    Row::text("f:description", tr!("Description"), d.description.read(cx).value().to_string()),
                    Row::text("f:notes", tr!("Notes"), d.notes.read(cx).value().to_string()),
                    Row::header(tr!("Tags (comma separated)")),
                ];
                for (i, (_, label, _)) in TAG_FIELDS.iter().enumerate() {
                    let values = d.tags[i].read(cx).values().join(", ");
                    rows.push(Row::text(SharedString::from(format!("f:tag{i}")), tr(label), values));
                }
                rows.push(Row::header(""));
                rows.push(
                    Row::action("save-details", if self.busy.is_some() { tr!("Saving…") } else { tr!("Save") })
                        .icon(Icon::Save)
                        .enabled(dirty && self.busy.is_none()),
                );
                rows
            }
            _ => Vec::new(),
        }
    }

    fn field_text(&self, f: Field, cx: &App) -> String {
        let d = &self.details;
        match f {
            Field::Name => d.name.read(cx).value().to_string(),
            Field::SortName => d.sort_name.read(cx).value().to_string(),
            Field::Release => d.release.read(cx).value().to_string(),
            Field::ManualScore => d.manual_score.read(cx).value().to_string(),
            Field::Websites => d.websites.read(cx).value().to_string(),
            Field::Description => d.description.read(cx).value().to_string(),
            Field::Notes => d.notes.read(cx).value().to_string(),
            Field::Tag(i) => d.tags[i].read(cx).values().join(", "),
        }
    }

    fn edit_field(&mut self, f: Field, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.field_text(f, cx);
        let osk = cx.new(|_| Osk::new(title.to_string(), &current));
        let sub = cx.subscribe_in(&osk, window, move |this, _, ev: &OskEvent, window, cx| {
            this.layer.close();
            if let OskEvent::Done(text) = ev {
                let d = &this.details;
                let t = text.clone();
                match f {
                    Field::Name => d.name.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::SortName => d.sort_name.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Release => d.release.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::ManualScore => d.manual_score.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Websites => d.websites.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Description => d.description.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Notes => d.notes.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Tag(i) => {
                        let values = t.split([',', ';']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                        d.tags[i].update(cx, |tf, cx| tf.set_values(values, cx));
                    }
                }
            }
            cx.notify();
        });
        self.layer.open(&osk, sub);
    }

    /// "Change pictures…": the Covers dialog over this page. What it saves
    /// shows in the rows at once and reaches the Collection.
    fn console_find_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ctx, game) = (self.ctx.clone(), self.game.clone());
        let view = cx.new(|cx| CoversDialog::new(ctx, game, None, window, cx));
        let sub = cx.subscribe(&view, |this: &mut Self, view, ev: &DialogEvent, cx| {
            if !matches!(ev, DialogEvent::Close) {
                this.art = view.read(cx).art().clone();
                cx.emit(DialogEvent::Changed);
            }
            if !matches!(ev, DialogEvent::Changed) {
                this.layer.close();
            }
            cx.notify();
        });
        self.layer.open(&view, sub);
    }

    fn pick_launch_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.launch.as_ref().map(|l| std::path::PathBuf::from(l.folder.read(cx).value().to_string()));
        let browser = cx.new(|cx| Browser::new(tr!("Game folder"), PickKind::Folder, start.as_deref(), cx));
        let sub = cx.subscribe_in(&browser, window, |this, _, ev: &BrowserEvent, window, cx| {
            this.layer.close();
            if let BrowserEvent::Picked(p) = ev {
                if let Some(l) = this.launch.as_mut() {
                    l.folder.update(cx, |s, cx| s.set_value(p.display().to_string(), window, cx));
                    l.saved = false;
                }
            }
            cx.notify();
        });
        self.layer.open(&browser, sub);
    }

    fn edit_launch_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.launch.as_ref().map(|l| l.command.read(cx).value().to_string()).unwrap_or_default();
        let osk = cx.new(|_| Osk::new(tr!("Command").to_string(), &current));
        let sub = cx.subscribe_in(&osk, window, |this, _, ev: &OskEvent, window, cx| {
            this.layer.close();
            if let OskEvent::Done(text) = ev {
                if let Some(l) = this.launch.as_mut() {
                    l.command.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                    l.saved = false;
                }
            }
            cx.notify();
        });
        self.layer.open(&osk, sub);
    }

    fn pick_executable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.launch.as_ref().map(|l| std::path::PathBuf::from(l.executable.read(cx).value().to_string()));
        let browser = cx.new(|cx| Browser::new(tr!("Executable"), PickKind::File(Vec::new()), start.as_deref(), cx));
        let sub = cx.subscribe_in(&browser, window, |this, _, ev: &BrowserEvent, window, cx| {
            this.layer.close();
            if let BrowserEvent::Picked(p) = ev {
                let text = p.display().to_string();
                if let Some(l) = this.launch.as_mut() {
                    l.executable.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                    l.saved = false;
                }
                this.refresh_launch(&text);
            }
            cx.notify();
        });
        self.layer.open(&browser, sub);
    }

    pub(super) fn render_console(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.images.update(cx, |im, _| im.frame(window));
        let s = kit::scale();
        let vw = f32::from(crate::ui::content_size(window).width);
        let (hero_chain, _) = self.art_chain(ArtKind::Hero);
        let hero = if hero_chain.is_empty() {
            None
        } else {
            // Logical px: `get` scales them to the screen's.
            self.images.update(cx, |im, _| im.get("gs-console-hero", hero_chain, vw, 340. * s))
        };
        let (cover_chain, _) = self.art_chain(ArtKind::Cover);
        let cover = if cover_chain.is_empty() {
            None
        } else {
            self.images.update(cx, |im, _| im.get("gs-console-cover", cover_chain, 110. * s, 150. * s))
        };

        let tabs = self.tab_list();
        let active = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        let labels: Vec<SharedString> = tabs.iter().map(|t| SharedString::from(t.label())).collect();
        let mut meta = vec![
            self.game.source_label.to_string(),
            if self.game.installed { tr!("Installed").into() } else { tr!("Not installed").into() },
        ];
        if self.game.playtime_minutes > 0 {
            meta.push(tr!("{time} played", time = heronite_data::collection::format_playtime_minutes(self.game.playtime_minutes)));
        }

        let header = div()
            .relative()
            .flex_none()
            .h(u(330.))
            .overflow_hidden()
            .children(hero.map(|h| img(h).absolute().inset_0().size_full().object_fit(ObjectFit::Cover)))
            .child(div().absolute().inset_0().bg(linear_gradient(
                0.,
                linear_color_stop(theme::console_bg(), 0.),
                linear_color_stop(theme::rgb_a(11, 14, 19, 0.15), 1.),
            )))
            .child(
                div()
                    .absolute()
                    .left(u(46.))
                    .right(u(46.))
                    .bottom(u(16.))
                    .flex()
                    .items_end()
                    .gap(u(24.))
                    .child(
                        div()
                            .flex_none()
                            .w(u(110.))
                            .h(u(150.))
                            .rounded(u(12.))
                            .overflow_hidden()
                            .bg(theme::white_a(0.08))
                            .shadow(kit::shadow(0.6, 10., 30.))
                            .children(cover.map(|c| img(c).size_full().object_fit(ObjectFit::Cover))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .min_w_0()
                            .child(kit::kicker(tr!("Game settings")))
                            .child(kit::title(self.title.clone(), 48.))
                            .child(div().text_size(u(16.)).text_color(theme::text_muted()).child(meta.join(" \u{b7} "))),
                    ),
            );

        // The rows are settings cards, as in Settings.
        let body: AnyElement = match (self.tab.section(), &self.panel) {
            (Some(_), Some((panel, _))) => {
                panel.update(cx, |p, _| p.set_console_style(RowStyle::Card));
                div().flex().flex_col().size_full().child(panel.clone()).into_any_element()
            }
            _ if self.tab == Tab::Saves && self.backups.is_some() => {
                div().flex().flex_col().size_full().children(self.backups.clone()).into_any_element()
            }
            _ => {
                let rows = self.console_rows(cx);
                self.console_list.set_style(RowStyle::Card);
                self.console_list.render("console-gs", &rows, !self.layer.is_open()).size_full().into_any_element()
            }
        };
        let error = (!self.error.is_empty()).then(|| kit::body_text(self.error.clone()).text_color(theme::danger_text()));
        div()
            .absolute()
            .inset_0()
            .bg(theme::console_bg())
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_none().px(u(46.)).py(u(12.)).child(kit::tabs(&labels, active)))
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(70.)).child(kit::settings_column(body)).children(error))
            .children(self.layer.view())
            .into_any_element()
    }
}

impl PadTarget for GameSettingsDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        // The Saves tab's keyboard and backup menu keep B and the bumpers.
        if let (Tab::Saves, Some(view)) = (self.tab, self.backups.clone()) {
            if view.read(cx).captures(pad) {
                return view.update(cx, |v, cx| v.on_pad(pad, window, cx));
            }
        }
        let tabs = self.tab_list();
        let i = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        match pad {
            Pad::LB | Pad::RB => {
                let n = tabs.len();
                let next = if pad == Pad::RB { (i + 1) % n } else { (i + n - 1) % n };
                self.console_set_tab(tabs[next], window, cx);
                return true;
            }
            Pad::B if self.tab == Tab::Actions && self.close_action_editor(cx) => return true,
            Pad::B if self.cancel_reset_question(cx) => return true,
            Pad::B => {
                // What the Details tab has pending is saved first.
                self.close(cx);
                return true;
            }
            _ => {}
        }
        if self.tab.section().is_some() {
            if let Some((panel, _)) = self.panel.clone() {
                return panel.update(cx, |p, cx| p.on_pad(pad, window, cx));
            }
            return false;
        }
        if self.tab == Tab::Saves {
            if let Some(view) = self.backups.clone() {
                return view.update(cx, |v, cx| v.on_pad(pad, window, cx));
            }
            return false;
        }
        let rows = self.console_rows(cx);
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) if self.console_action_activate(&id, window, cx) => {}
            Outcome::Changed(id, value) if self.console_action_changed(&id, &value, cx) => {}
            Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "run-as" => {
                let exe = self.launch.as_ref().map(|l| l.executable.read(cx).value().to_string()).unwrap_or_default();
                if let Some(l) = self.launch.as_mut() {
                    l.run_as = RUN_AS[index].0.to_string();
                    l.saved = false;
                }
                self.refresh_launch(&exe);
            }
            Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "start" => self.set_launch_by_command(index == 1, cx),
            Outcome::Activate(id) => match id.as_ref() {
                "exe" => self.pick_executable(window, cx),
                "folder" => self.pick_launch_folder(window, cx),
                "command" => self.edit_launch_command(window, cx),
                "save-launch" => self.save_launch(cx),
                "save-details" => self.save_details(cx),
                "img-find" => self.console_find_pictures(window, cx),
                "f:name" => self.edit_field(Field::Name, tr!("Name"), window, cx),
                "f:sort-name" => self.edit_field(Field::SortName, tr!("Sorting name"), window, cx),
                "f:release" => self.edit_field(Field::Release, tr!("Release date"), window, cx),
                "f:manual-score" => self.edit_field(Field::ManualScore, tr!("Manual score"), window, cx),
                "f:websites" => self.edit_field(Field::Websites, tr!("Websites"), window, cx),
                "f:description" => self.edit_field(Field::Description, tr!("Description"), window, cx),
                "f:notes" => self.edit_field(Field::Notes, tr!("Notes"), window, cx),
                id => {
                    if let Some(i) = id.strip_prefix("f:tag").and_then(|n| n.parse::<usize>().ok()) {
                        self.edit_field(Field::Tag(i), tr(TAG_FIELDS[i].1), window, cx);
                    }
                }
            },
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        if let (Tab::Saves, Some(view)) = (self.tab, &self.backups) {
            let mut h = view.read(cx).hints(cx);
            h.push(hint(Btn::Bumpers, tr!("Tabs")));
            h.push(hint(Btn::B, tr!("Done")));
            return h;
        }
        if self.tab.section().is_some() {
            if let Some((panel, _)) = &self.panel {
                let mut h = panel.read(cx).hints(cx);
                h.push(hint(Btn::Bumpers, tr!("Tabs")));
                h.push(hint(Btn::B, tr!("Done")));
                return h;
            }
        }
        vec![hint(Btn::A, tr!("Select")), hint(Btn::LeftRight, tr!("Change")), hint(Btn::Bumpers, tr!("Tabs")), hint(Btn::B, tr!("Done"))]
    }
}
