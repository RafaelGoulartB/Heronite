//! Choosing a version is separate from approving a replacement. Both screens open on a safe action.

use chrono::{DateTime, Datelike, Local};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::maintenance::human_size;
use heronite_i18n::{month_short, tr, trn};
use heronite_launch::cloud::{Choice, Mode, Reason, Source, Version};

use super::DialogEvent;
use crate::console::kit::{self, u};
use crate::console::list::{ListNav, Outcome, Row, RowStyle};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::services::cloud_saves::Prompt;
use crate::theme;
use crate::ui::controls::{button, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::icon;

pub struct CloudDialog {
    pub prompt: Prompt,
    title: String,
    confirming: Option<Choice>,
    nav: ListNav,
    scroll: ScrollHandle,
}

impl EventEmitter<DialogEvent> for CloudDialog {}

fn version_title(v: &Version) -> (&'static str, Icon) {
    match v.source {
        Source::Pc if v.choice == Some(Choice::CopyPcFolders) => (tr!("Upload missing folders"), Icon::Computer),
        Source::Cloud if v.choice == Some(Choice::CopyCloudFolders) => (tr!("Download missing folders"), Icon::CloudDownload),
        Source::Pc => (if v.choice.is_some() { tr!("Use PC saves") } else { tr!("This PC") }, Icon::Computer),
        Source::Cloud => (if v.choice.is_some() { tr!("Use cloud saves") } else { tr!("Cloud") }, Icon::CloudDownload),
        Source::BackupPc => (tr!("Protected PC copy"), Icon::History),
        Source::BackupCloud => (tr!("Protected cloud copy"), Icon::CloudDownload),
        Source::Recovery => (tr!("Protected recovery copy"), Icon::History),
        Source::LastSync => (tr!("Last verified sync"), Icon::Check),
        Source::BeforeRestore => (tr!("Before the last restore"), Icon::Undo),
        Source::BeforeInterruption => (tr!("PC before the interruption"), Icon::Undo),
    }
}

fn facts(v: &Version) -> String {
    let mut facts = vec![trn!(v.files, "{n} file", "{n} files"), human_size(v.bytes)];
    if let Some(date) = v.modified.and_then(|t| DateTime::from_timestamp(t, 0)) {
        let dt = date.with_timezone(&Local);
        let (month, day, year) = (month_short(dt.month()), dt.day(), dt.year());
        let time = dt.format(heronite_i18n::time_pattern()).to_string();
        facts.push(tr!("{month} {day}, {year}, {time}", month, day, year, time));
    }
    facts.join(" · ")
}

impl CloudDialog {
    pub fn new(prompt: Prompt, title: String) -> Self {
        Self { prompt, title, confirming: None, nav: ListNav::default(), scroll: ScrollHandle::new() }
    }

    fn heading(&self) -> &'static str {
        match self.confirming {
            Some(Choice::UsePc) => tr!("Replace cloud saves?"),
            Some(Choice::UseCloud) => tr!("Replace saves on this PC?"),
            Some(Choice::CopyPcFolders | Choice::CopyCloudFolders) => tr!("Copy missing folders?"),
            Some(Choice::Restore(_)) => tr!("Restore this copy?"),
            _ if self.prompt.question.mode == Mode::Restore => tr!("Restore protected saves"),
            _ => tr!("Choose which saves to keep"),
        }
    }

    fn lead(&self) -> &'static str {
        match self.confirming {
            Some(Choice::UsePc) => tr!("The PC copy will replace your cloud saves. Files only in the cloud will be removed."),
            Some(Choice::UseCloud) => tr!("The cloud copy will replace your PC saves. Files only on this PC will be removed."),
            Some(Choice::CopyPcFolders | Choice::CopyCloudFolders) => {
                tr!("Only folders without saves at the destination will be copied. Existing saves will stay in place.")
            }
            Some(Choice::Restore(_))
                if self.prompt.question.versions.iter().any(|v| v.source == Source::BeforeInterruption && v.choice == self.confirming) =>
            {
                tr!("Restore the PC copy and remove files added by the interrupted transfer. The cloud will stay unchanged.")
            }
            Some(Choice::Restore(_)) => {
                tr!("Your current saves will be backed up before this copy replaces them. The cloud will stay unchanged.")
            }
            _ if self.prompt.question.mode == Mode::Restore => {
                tr!("Restoring affects only this PC. Heronite backs up your current saves first.")
            }
            _ if self.prompt.question.reason == Reason::InterruptedUpload => {
                tr!("The last upload was interrupted. The cloud copy may be incomplete. You can restore a protected copy in Cloud saves.")
            }
            _ if self.prompt.question.versions.iter().all(|v| v.choice.is_none()) => {
                tr!("Some save folders are empty or missing. Check their locations before syncing.")
            }
            _ if self.prompt.question.reason == Reason::BothChanged => {
                tr!("Both copies changed since the last verified sync. Restore protected copies in Game settings → Cloud saves.")
            }
            _ if self.prompt.question.reason == Reason::PcChanged => {
                tr!("Only this PC changed since the last verified sync. Restore protected copies in Game settings → Cloud saves.")
            }
            _ if self.prompt.question.reason == Reason::CloudChanged => {
                tr!("Only the cloud changed since the last verified sync. Restore protected copies in Game settings → Cloud saves.")
            }
            _ => tr!("No verified sync to compare against. Restore protected copies in Game settings → Cloud saves."),
        }
    }

    fn back_label(&self) -> &'static str {
        if self.confirming.is_some() {
            tr!("Back")
        } else if self.prompt.question.mode == Mode::BeforePlay {
            tr!("Cancel launch")
        } else {
            tr!("Later")
        }
    }

    /// The first item is always safe, even when the only other choice is a forced transfer.
    fn options(&self) -> Vec<(Option<Choice>, Row)> {
        let back = self.back_label();
        let mut rows = vec![(Some(Choice::Later), Row::action("later", back))];
        for (i, version) in self.prompt.question.versions.iter().enumerate() {
            if self.confirming.is_some() && self.confirming != version.choice {
                continue;
            }
            let (label, icon) = version_title(version);
            let mut detail = facts(version);
            if let Some(example) = &version.example {
                detail.push_str(" · ");
                detail.push_str(example);
            }
            let id = format!("version-{i}");
            let row = if version.choice.is_none() {
                Row::info(id, label, "")
            } else {
                let row = Row::action(id, label).action_icon(icon);
                if self.confirming.is_some() {
                    row.danger()
                } else {
                    row
                }
            };
            rows.push((version.choice, row.icon(icon).desc(detail)));
        }
        if self.confirming.is_none() && self.prompt.question.mode == Mode::BeforePlay {
            rows.push((Some(Choice::PlayOffline), Row::action("offline", tr!("Play without syncing"))));
        }
        rows
    }

    /// Return a reply only for an explicit second selection or a non-writing action.
    fn select(&mut self, choice: Choice) -> Option<Choice> {
        if choice == Choice::Later && self.confirming.is_some() {
            self.confirming = None;
        } else if matches!(choice, Choice::Later | Choice::PlayOffline) || self.confirming == Some(choice) {
            return Some(choice);
        } else {
            self.confirming = Some(choice);
        }
        self.nav.reset();
        self.scroll.set_offset(point(px(0.), px(0.)));
        None
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if let Some(reply) = self.select(choice) {
            let _ = self.prompt.reply.send(reply);
            cx.emit(DialogEvent::Close);
        } else {
            cx.notify();
        }
    }

    pub fn on_escape(&mut self, cx: &mut Context<Self>) {
        self.choose(Choice::Later, cx);
    }

    fn move_focus(&mut self, previous: bool) {
        let choices = self.options();
        let n = choices.len();
        let step = if previous { n - 1 } else { 1 };
        loop {
            self.nav.focus = (self.nav.at() + step) % n;
            if choices[self.nav.at()].0.is_some() {
                break;
            }
        }
        if !matches!(choices[self.nav.at()].0, Some(Choice::Later | Choice::PlayOffline)) {
            self.scroll.scroll_to_item(self.nav.at() - 1);
        }
    }

    pub fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let ks = &ev.keystroke;
        if ks.modifiers.control || ks.modifiers.platform || ks.modifiers.alt {
            return false;
        }
        match ks.key.as_str() {
            "enter" | "space" if ev.is_held => return true,
            "enter" | "space" => {
                if let Some((Some(choice), _)) = self.options().get(self.nav.at()) {
                    self.choose(*choice, cx);
                }
            }
            "tab" | "up" | "down" | "left" | "right" => {
                let prev = matches!(ks.key.as_str(), "up" | "left") || (ks.key == "tab" && ks.modifiers.shift);
                self.move_focus(prev);
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    fn card(&self, i: usize, row: &Row, choice: Option<Choice>, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = i == self.nav.at();
        let accent = if active { theme::accent() } else { theme::text_muted() };
        div()
            .id(row.id.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .py(px(12.))
            .rounded(px(theme::R_TILE))
            .border_1()
            .border_color(if active { theme::accent_tint_border() } else { theme::card_border() })
            .bg(if active { theme::accent_tint() } else { theme::card_fill() })
            .when_some(choice, |d, choice| {
                d.cursor_pointer()
                    .hover(|s| s.bg(theme::accent_tint()))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(choice, cx)))
            })
            .child(icon(row.icon.unwrap_or(Icon::Save), px(23.), accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(15.)).font_weight(theme::W_BOLD).child(row.label.clone()))
                    .child(div().truncate().text_size(px(13.)).text_color(theme::text_muted()).child(row.desc.clone().unwrap_or_default())),
            )
            .when(choice.is_some(), |d| d.child(icon(Icon::ChevronRight, px(18.), accent)))
    }
}

impl Render for CloudDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = self.options();
        if crate::console::active() {
            // Both sets of file details must be readable while focus is on the safe action.
            self.nav.set_style(RowStyle::Card);
            let rows: Vec<_> = choices.into_iter().map(|(_, row)| row).collect();
            let body = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(u(12.))
                .child(kit::title(self.title.clone(), 18.).truncate().flex_none())
                .child(kit::body_text(self.lead()))
                .child(self.nav.render("console-cloud-saves", &rows, true).flex_1().min_h_0());
            return kit::modal(self.heading(), 820., body).into_any_element();
        }
        let height = (f32::from(crate::ui::content_size(window).height) - 256.).max(104.);
        let mut body =
            div().id("save-copies").flex().flex_col().gap(px(8.)).max_h(px(height)).track_scroll(&self.scroll).overflow_y_scroll();
        let mut footer = div().flex().flex_wrap().gap(px(10.)).items_center().justify_end();
        for (i, (choice, row)) in choices.iter().enumerate() {
            if let Some(action @ (Choice::Later | Choice::PlayOffline)) = *choice {
                let kind = if action == Choice::Later { ButtonKind::Ghost } else { ButtonKind::Glass };
                footer = footer.child(
                    button(row.id.clone(), kind, row.label.clone())
                        .when(i == self.nav.at(), |d| d.border_1().border_color(theme::accent()).bg(theme::accent_tint()))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose(action, cx))),
                );
            } else if let Some(action) = self.confirming {
                // A fast second click or tap on the original card must not confirm a replacement.
                body = body.child(self.card(i, row, None, cx));
                let label = if matches!(action, Choice::Restore(_)) { tr!("Restore") } else { row.label.as_ref() };
                footer = footer.child(
                    button("confirm-save-copy", ButtonKind::Danger, label.to_owned())
                        .when(i == self.nav.at(), |d| d.border_1().border_color(theme::accent()))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            if ev.click_count() == 1 {
                                this.choose(action, cx);
                            }
                        })),
                );
            } else {
                body = body.child(self.card(i, row, *choice, cx));
            }
        }
        let entity = cx.entity().downgrade();
        // The game name can be arbitrarily long. Keep it clear of the question and close button.
        let game = div().truncate().text_size(px(15.)).font_weight(theme::W_BOLD).child(self.title.clone());
        dialog(
            DialogProps::new("cloud-saves", Icon::Shield, self.heading(), 620.).lead(self.lead()).bar(game),
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}

impl PadTarget for CloudDialog {
    fn on_pad(&mut self, pad: Pad, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let choices = self.options();
        let rows: Vec<_> = choices.iter().map(|(_, r)| r.clone()).collect();
        if pad == Pad::B {
            self.on_escape(cx);
        } else if let Outcome::Activate(_) = self.nav.on_pad(pad, &rows) {
            if let Some(choice) = choices[self.nav.at()].0 {
                self.choose(choice, cx);
            }
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<Hint> {
        vec![hint(Btn::A, tr!("Select")), hint(Btn::B, self.back_label())]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{mpsc, Arc};

    use super::{Choice, CloudDialog, Mode, Pad, Prompt, Source, Version};
    use heronite_launch::cloud::Question;

    fn dialog(mode: Mode, choice: Choice) -> CloudDialog {
        let version = Version { source: Source::Pc, files: 1, bytes: 3, modified: None, example: None, choice: Some(choice) };
        let prompt = Prompt {
            app: "example".into(),
            title: None,
            question: Question { mode, reason: super::Reason::NoBaseline, versions: vec![version] },
            reply: mpsc::channel().0,
            id: Arc::new(()),
        };
        CloudDialog::new(prompt, "Fixture".into())
    }

    #[test]
    fn only_reverting_an_interrupted_transfer_warns_about_removing_its_added_files() {
        let mut d = dialog(Mode::Restore, Choice::Restore(0));
        d.prompt.question.versions[0].source = Source::BeforeInterruption;
        let mut cloud = d.prompt.question.versions[0].clone();
        cloud.source = Source::BackupCloud;
        cloud.choice = Some(Choice::Restore(1));
        d.prompt.question.versions.push(cloud);
        assert_eq!(d.select(Choice::Restore(0)), None);
        let warning = d.lead();
        assert_eq!(d.options()[d.nav.at()].0, Some(Choice::Later));
        assert_eq!(d.select(Choice::Later), None);
        assert_eq!(d.select(Choice::Restore(1)), None);
        assert_ne!(d.lead(), warning);
    }

    #[test]
    fn desktop_focus_skips_unavailable_copies_and_resets_on_confirmation_and_back() {
        let mut d = dialog(Mode::ForceDownload, Choice::UseCloud);
        let mut disabled = d.prompt.question.versions[0].clone();
        disabled.choice = None;
        d.prompt.question.versions.insert(0, disabled);
        let current = |d: &CloudDialog| d.options()[d.nav.at()].0.unwrap();
        assert_eq!(current(&d), Choice::Later);
        d.move_focus(false);
        assert_eq!(current(&d), Choice::UseCloud);
        assert_eq!(d.select(current(&d)), None);
        assert_eq!(current(&d), Choice::Later);
        assert_eq!(d.select(Choice::Later), None);
        assert_eq!(current(&d), Choice::Later);
        d.move_focus(true);
        assert_eq!(current(&d), Choice::UseCloud);
        d.move_focus(false);
        assert_eq!(current(&d), Choice::Later);
    }

    #[test]
    fn controller_confirm_starts_on_back_and_repeated_accept_cannot_overwrite() {
        for (mode, choice) in [
            (Mode::BeforePlay, Choice::UseCloud),
            (Mode::AfterPlay, Choice::UsePc),
            (Mode::ForceDownload, Choice::UseCloud),
            (Mode::ForceUpload, Choice::UsePc),
            (Mode::Both, Choice::CopyPcFolders),
            (Mode::Both, Choice::CopyCloudFolders),
            (Mode::Restore, Choice::Restore(0)),
        ] {
            let mut d = dialog(mode, choice);
            let actions = d.options();
            assert_eq!(actions[d.nav.at()].0, Some(Choice::Later));
            assert_eq!(actions.iter().any(|(c, _)| *c == Some(Choice::PlayOffline)), mode == Mode::BeforePlay);
            let rows: Vec<_> = actions.into_iter().map(|(_, row)| row).collect();
            d.nav.on_pad(Pad::Down, &rows);
            assert_eq!(d.options()[d.nav.at()].0, Some(choice));
            assert_eq!(d.select(choice), None);
            assert_eq!(d.options()[d.nav.at()].0, Some(Choice::Later));
            assert_eq!(d.select(Choice::Later), None);
            assert!(d.confirming.is_none());
            assert_eq!(d.select(Choice::Later), Some(Choice::Later));
            assert_eq!(d.select(choice), None);
            assert_eq!(d.select(choice), Some(choice));
        }
    }
}
