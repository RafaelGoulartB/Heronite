use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{n_, tr};
use heronite_launch::native::{ExecutableKind, Platform};
use heronite_metadata::ArtKind;

use super::{GameSettingsDialog, Tab};
use crate::console::browser::{Browser, BrowserEvent, PickKind};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row, RowStyle, Value};
use crate::console::motion::Goal;
use crate::console::nav_column;
use crate::console::osk::{Osk, OskEvent};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::dialogs::settings_panel::{Section, View};
use crate::icons::Icon;
use crate::theme;

const RUN_AS: [(&str, &str); 3] =
    [("auto", n_!("Automatic (from the file)")), ("linux", n_!("Linux native")), ("windows", n_!("Windows (Wine / Proton)"))];

/// A stop of the column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stop {
    Details,
    Category(Section),
    Backups,
    Changed,
}

impl Stop {
    fn label(self) -> &'static str {
        match self {
            Stop::Details => tr!("Details"),
            // Beside the backups, which are saves too.
            Stop::Category(Section::Saves) => tr!("Cloud saves"),
            Stop::Category(s) => s.label(),
            Stop::Backups => tr!("Save backups"),
            Stop::Changed => tr!("Changed"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Stop::Details => Icon::Edit,
            Stop::Category(Section::Saves) => Icon::CloudSync,
            Stop::Category(s) => s.icon(),
            Stop::Backups => Icon::Save,
            Stop::Changed => Icon::History,
        }
    }
}

impl GameSettingsDialog {
    /// Goes to Start from a category the game no longer has (a Steam line
    /// written by hand hides its fields once it is read).
    pub(super) fn leave_missing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::console::active() {
            if self.console_nav.is_some_and(|s| !self.console_stops(cx).contains(&s)) {
                self.console_go(Stop::Category(Section::Start), window, cx);
            }
        } else if self.tab.category().is_some_and(|s| !self.categories(cx).contains(&s)) {
            self.show(Tab::START, window, cx);
        }
    }

    /// The stops of the column: the details, the categories (the backups and the cloud saves
    /// each on its own), then "Changed".
    fn console_stops(&self, cx: &App) -> Vec<Stop> {
        let mut v = vec![Stop::Details];
        for s in self.categories(cx) {
            match (s, &self.backups) {
                (Section::Saves, Some(_)) => {
                    v.push(Stop::Backups);
                    if self.panel_offers(Section::Saves, cx) {
                        v.push(Stop::Category(Section::Saves));
                    }
                }
                _ if s == Section::Start || self.panel_offers(s, cx) => v.push(Stop::Category(s)),
                _ => {}
            }
        }
        v.extend(self.panel.is_some().then_some(Stop::Changed));
        v
    }

    fn panel_offers(&self, section: Section, cx: &App) -> bool {
        self.panel.as_ref().is_some_and(|p| p.read(cx).console_offers(section))
    }

    /// Where the column is (its first stop when what it was on is gone).
    fn console_stop(&self, cx: &App) -> Stop {
        let stops = self.console_stops(cx);
        let at = self.console_nav.unwrap_or(match self.tab {
            Tab::Details | Tab::Mods => Stop::Details,
            Tab::Category(Section::Saves) if self.backups.is_some() => Stop::Backups,
            Tab::Category(s) => Stop::Category(s),
        });
        if stops.contains(&at) {
            at
        } else {
            Stop::Category(Section::Start)
        }
    }

    /// Shows stop `to`.
    fn console_go(&mut self, to: Stop, window: &mut Window, cx: &mut Context<Self>) {
        self.console_nav = Some(to);
        self.console_list.reset();
        self.console_side_reveal = true;
        if let Some(panel) = self.panel.clone() {
            panel.update(cx, |p, cx| {
                match to {
                    Stop::Category(s) => p.set_section(s, window, cx),
                    Stop::Changed => p.set_view(View::Changed, cx),
                    Stop::Details | Stop::Backups => {
                        p.set_view(View::Section, cx);
                        p.cancel_reset(cx);
                    }
                }
                p.console_reset();
            });
        }
        if let (Stop::Backups, Some(view)) = (to, &self.backups) {
            view.update(cx, |v, cx| {
                v.console_reset();
                v.shown(cx);
            });
        }
        cx.notify();
    }

    fn console_rows(&self, stop: Stop, cx: &App) -> Vec<Row> {
        if stop == Stop::Details {
            return self.console_info_rows(cx);
        }
        // The action editor takes the whole list.
        let mut rows = Vec::new();
        if self.actions.editor.is_none() {
            // A game with only its own way to start has a row that says "Play".
            rows.extend(self.launch.is_some().then(|| Row::header(tr!("Play"))));
            rows.extend(if self.launch.is_some() { self.console_local_play_rows(cx) } else { vec![self.console_play_row()] });
            rows.extend(self.console_own_rows(cx));
        }
        rows.extend(self.console_action_rows(cx));
        if self.actions.editor.is_none() && self.has_tracking() {
            rows.extend(self.console_tracking_rows(cx));
        }
        rows
    }

    /// The panel's list for the stop shown, with Play and the actions before
    /// what Start sets.
    fn console_sync_panel(&self, stop: Stop, cx: &mut Context<Self>) {
        let Some(panel) = &self.panel else { return };
        let rows = if stop == Stop::Category(Section::Start) { self.console_rows(stop, cx) } else { Vec::new() };
        let alone = !rows.is_empty() && self.actions.editor.is_some();
        panel.update(cx, |p, _| p.set_host_rows(rows, alone));
    }

    fn console_local_play_rows(&self, cx: &App) -> Vec<Row> {
        let Some(l) = self.launch.as_ref() else { return Vec::new() };
        let exe = l.executable.read(cx).value().to_string();
        let dirty = l.dirty(cx);
        let start =
            Row::choice("start", tr!("Start with"), vec![tr!("An executable").into(), tr!("A command").into()], usize::from(l.by_command));
        // Only with something to save, or just saved.
        let save = (dirty || l.saved).then(|| {
            Row::action("save-launch", if dirty { tr!("Save") } else { tr!("Saved") })
                .icon(Icon::Save)
                .enabled(dirty && l.can_save(cx) && self.busy.is_none())
        });
        if l.by_command {
            use super::launch::LaunchState;
            let mut command = Row::text("command", tr!("Command"), LaunchState::text(&l.command, cx)).icon(Icon::Edit);
            command = match l.command_problem(cx) {
                Some(p) => command.desc(p),
                None => command.desc(tr!("Runs inside the game folder, like a terminal opened there. Example: ./start.sh --fullscreen")),
            };
            let mut rows =
                vec![start, Row::text("folder", tr!("Game folder"), LaunchState::text(&l.folder, cx)).icon(Icon::FolderOpen), command];
            rows.extend(save);
            return rows;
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
        rows.extend(save);
        rows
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
        let screen = self.console_settings(hero, cover, cx);
        div().absolute().inset_0().bg(theme::console_bg()).child(screen).children(self.layer.view()).into_any_element()
    }

    /// The game's cover in a rounded box `w` wide.
    fn console_cover(cover: Option<ImageSource>, w: f32) -> Div {
        div()
            .flex_none()
            .w(u(w))
            .h(u(w * 150. / 110.))
            .rounded(u(12.))
            .overflow_hidden()
            .bg(theme::white_a(0.08))
            .shadow(kit::shadow(0.6, 10., 30.))
            .children(cover.map(|c| img(c).size_full().object_fit(ObjectFit::Cover)))
    }

    fn console_meta(&self) -> String {
        let mut meta = vec![
            self.game.source_label.to_string(),
            if self.game.installed { tr!("Installed").into() } else { tr!("Not installed").into() },
        ];
        if self.game.playtime_minutes > 0 {
            meta.push(tr!("{time} played", time = heronite_data::collection::format_playtime_minutes(self.game.playtime_minutes)));
        }
        meta.join(" \u{b7} ")
    }

    fn console_error(&self) -> Option<Div> {
        (!self.error.is_empty()).then(|| kit::body_text(self.error.clone()).text_color(theme::danger_text()))
    }

    /// The settings: the game and its categories in a column, the rows of the
    /// one shown beside it.
    fn console_settings(&mut self, hero: Option<ImageSource>, cover: Option<ImageSource>, cx: &mut Context<Self>) -> Div {
        let stop = self.console_stop(cx);
        let stops = self.console_stops(cx);
        let layer_open = self.layer.is_open();
        let content = self.console_content;
        let focus = nav_column::Focus { at: stops.iter().position(|s| *s == stop).unwrap_or(0), content, layer_open };
        let panel = self.panel.as_ref().map(|p| p.read(cx));
        let mut column = div()
            .id("console-gs-stops")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(u(2.))
            .overflow_y_scroll()
            .track_scroll(self.console_side.handle());
        // "Changed" comes after its line, a child too.
        let shown = focus.at + usize::from(stop == Stop::Changed);
        if std::mem::take(&mut self.console_side_reveal) {
            self.console_side.go(Goal::Reveal { ix: shown, margin: 24. });
        }
        let mut total = 0;
        for (i, s) in stops.iter().enumerate() {
            let count = match s {
                Stop::Category(c) => panel.map_or(0, |p| p.changed_count(*c)),
                Stop::Changed => std::mem::take(&mut total),
                Stop::Details | Stop::Backups => 0,
            };
            total += count;
            if *s == Stop::Changed {
                column = column.child(div().flex_none().h(px(1.)).mx(u(16.)).my(u(8.)).bg(kit::ink(0.1)));
            }
            column = column.child(nav_column::stop(format!("gs-stop-{s:?}"), s.icon(), s.label().into(), count, i, focus));
        }
        let game = div().flex().flex_none().items_center().gap(u(16.)).pl(u(10.)).pb(u(20.)).child(Self::console_cover(cover, 66.)).child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(u(3.))
                .child(kit::kicker(tr!("Game settings")))
                .child(kit::title(self.title.clone(), 22.).line_clamp(2).text_ellipsis())
                .child(div().text_size(u(13.)).text_color(theme::text_muted()).truncate().child(self.console_meta())),
        );
        let side = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(u(nav_column::WIDTH))
            .h_full()
            .child(game)
            .child(column.child(self.console_side.driver()));

        self.console_sync_panel(stop, cx);
        // A click on the rows from the column enters them first.
        let enter = (!layer_open).then_some(&[Pad::Right][..]);
        let active = content && !layer_open;
        let body: AnyElement = match (stop, &self.panel) {
            (Stop::Backups, _) => {
                if let Some(view) = &self.backups {
                    view.update(cx, |v, _| v.set_console_active(active));
                }
                div().flex().flex_col().size_full().children(self.backups.clone()).into_any_element()
            }
            (Stop::Category(_) | Stop::Changed, Some(panel)) => {
                panel.update(cx, |p, _| {
                    p.set_console_active(active);
                    p.set_console_style(RowStyle::Card);
                });
                div().flex().flex_col().size_full().child(panel.clone()).into_any_element()
            }
            _ => {
                let rows = self.console_rows(stop, cx);
                self.console_list.set_style(RowStyle::Card);
                let list = self.console_list.render_entered("console-gs", &rows, active, enter);
                kit::ring_room(list).flex_1().min_h_0().into_any_element()
            }
        };
        let (scrolled, more) = match (stop, &self.panel) {
            (Stop::Backups, _) => self.backups.as_ref().map_or((false, false), |b| b.read(cx).console_more()),
            (Stop::Category(_) | Stop::Changed, Some(panel)) => panel.read(cx).console_more(),
            _ => self.console_list.more(),
        };
        let content = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(div().pl(u(4.)).pb(u(12.)).child(kit::title(stop.label(), 28.)))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .when(scrolled, |d| d.child(kit::top_edge()))
                    .child(kit::fade_bottom())
                    .when(more, |d| d.child(kit::more_below())),
            )
            .children(self.console_error());
        // The game's picture behind the top, faded into the page.
        let art = hero.map(|h| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(u(420.))
                .child(img(h).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).opacity(0.35))
                .child(div().absolute().inset_0().bg(linear_gradient(
                    0.,
                    linear_color_stop(theme::console_bg(), 0.),
                    linear_color_stop(theme::rgb_a(11, 14, 19, 0.35), 1.),
                )))
        });
        div().relative().size_full().flex().justify_center().children(art).child(
            div()
                .relative()
                .flex()
                .w_full()
                .max_w(u(1320.))
                .h_full()
                .gap(u(30.))
                .px(u(56.))
                .pt(u(44.))
                .pb(u(70.))
                .child(side)
                .child(content),
        )
    }

    /// Runs what a press did on a row of the dialog's own (not the panel's).
    fn console_outcome(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match outcome {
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
            Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == "track:ignore-outside" => self.ignore_outside(on, cx),
            Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "track" => self.set_tracking_way(index, cx),
            Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "start" => self.set_launch_by_command(index == 1, cx),
            Outcome::Activate(id) => match id.as_ref() {
                "exe" => self.pick_executable(window, cx),
                "folder" => self.pick_launch_folder(window, cx),
                "command" => self.edit_launch_command(window, cx),
                "track:program" => self.console_pick_tracking(false, window, cx),
                "track:folder" => self.console_pick_tracking(true, window, cx),
                "save-launch" => self.save_launch(cx),
                "save-details" => self.save_details(cx),
                id => self.activate_detail(id, window, cx),
            },
            Outcome::Ignored | Outcome::Edge(_) => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    /// The presses of the column: ↑ ↓ along the stops, A or ▶ into the rows.
    fn console_column_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let stops = self.console_stops(cx);
        let stop = self.console_stop(cx);
        let at = stops.iter().position(|s| *s == stop).unwrap_or(0);
        match pad {
            Pad::Up if at > 0 => self.console_go(stops[at - 1], window, cx),
            Pad::Down if at + 1 < stops.len() => self.console_go(stops[at + 1], window, cx),
            Pad::Up | Pad::Down => {}
            Pad::A | Pad::Right => {
                self.console_content = true;
                self.console_list.reveal_focus();
            }
            // What the details have pending is saved first.
            Pad::B => self.close(cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// The presses of the rows beside the column.
    fn console_content_pad(&mut self, stop: Stop, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if pad == Pad::B && stop == Stop::Category(Section::Start) && self.close_action_editor(cx) {
            return true;
        }
        match (stop, self.panel.clone(), self.backups.clone()) {
            (Stop::Backups, _, Some(view)) => view.update(cx, |v, cx| v.on_pad(pad, window, cx)),
            (Stop::Category(_) | Stop::Changed, Some(panel), _) => {
                self.console_sync_panel(stop, cx);
                let used = panel.update(cx, |p, cx| p.on_pad(pad, window, cx));
                if let Some(outcome) = panel.update(cx, |p, _| p.take_host_outcome()) {
                    self.console_outcome(outcome, window, cx);
                }
                used
            }
            _ => {
                let rows = self.console_rows(stop, cx);
                let outcome = self.console_list.on_pad(pad, &rows);
                self.console_outcome(outcome, window, cx)
            }
        }
    }
}

impl PadTarget for GameSettingsDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let stop = self.console_stop(cx);
        // The backups' keyboard and menu keep B and the bumpers.
        if let (Stop::Backups, Some(view)) = (stop, self.backups.clone()) {
            if view.read(cx).captures(pad) {
                return view.update(cx, |v, cx| v.on_pad(pad, window, cx));
            }
        }
        if matches!(pad, Pad::LB | Pad::RB) {
            // An open keyboard or picker of the panel keeps them.
            if self.panel.clone().is_some_and(|p| p.read(cx).console_busy()) {
                return self.console_content_pad(stop, pad, window, cx);
            }
            let stops = self.console_stops(cx);
            let (at, n) = (stops.iter().position(|s| *s == stop).unwrap_or(0), stops.len());
            self.console_go(stops[if pad == Pad::RB { (at + 1) % n } else { (at + n - 1) % n }], window, cx);
            return true;
        }
        if !self.console_content {
            return self.console_column_pad(pad, window, cx);
        }
        let used = self.console_content_pad(stop, pad, window, cx);
        if !used && matches!(pad, Pad::Left | Pad::B) {
            self.console_content = false;
            cx.notify();
            return true;
        }
        used
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        let stop = self.console_stop(cx);
        if !self.console_content {
            return vec![hint(Btn::Bumpers, tr!("Categories")), hint(Btn::B, tr!("Done")), hint(Btn::A, tr!("Open"))];
        }
        let mut h = match (stop, &self.panel, &self.backups) {
            (Stop::Backups, _, Some(view)) => view.read(cx).hints(cx),
            (Stop::Category(_) | Stop::Changed, Some(panel), _) => panel.read(cx).hints(cx),
            _ => vec![hint(Btn::A, tr!("Select")), hint(Btn::LeftRight, tr!("Change"))],
        };
        h.push(hint(Btn::Bumpers, tr!("Categories")));
        h.push(hint(Btn::B, tr!("Back")));
        h
    }
}
