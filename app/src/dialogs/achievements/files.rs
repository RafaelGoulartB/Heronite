use std::path::PathBuf;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_achievements::{LocalPin, Source};
use heronite_i18n::tr;

use super::{results, AchievementsDialog, Filter, Pick, Tab};
use crate::icons::Icon;
use crate::services::achievements::{self as service, GameEntry, LocalAction};
use crate::ui::achievements::source_name;
use crate::ui::controls::{action_button, button, card_box, error_box, help_text, icon_tabs, row_lead, ButtonKind};
use crate::ui::fields::{choose_path, input_box, labeled, new_input, path_field};
use crate::ui::heading::empty_state;

pub(super) struct Fields {
    folder: Entity<InputState>,
    app_id: Entity<InputState>,
    confirm: bool,
    expanded: bool,
}

impl Fields {
    fn new(pin: &LocalPin, window: &mut Window, cx: &mut Context<AchievementsDialog>) -> Self {
        let path = pin.folder.as_deref().and_then(|p| p.to_str()).unwrap_or_default();
        let folder = new_input(window, cx, path, tr!("Automatic"));
        let app_id = new_input(window, cx, pin.app_id.as_deref().unwrap_or_default(), tr!("Automatic"));
        for input in [&folder, &app_id] {
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.scan(cx),
                _ => {}
            })
            .detach();
        }
        Self { folder, app_id, confirm: false, expanded: false }
    }

    fn pin(&self, cx: &App) -> Result<LocalPin, &'static str> {
        let path = self.folder.read(cx).value();
        let path = path.trim();
        let folder = (!path.is_empty()).then(|| PathBuf::from(path));
        if folder.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err(tr!("Choose a folder or enter its full path."));
        }
        let id = self.app_id.read(cx).value();
        let app_id = if id.trim().is_empty() {
            None
        } else {
            Some(heronite_achievements::sources::local::locate::app_id(&id).ok_or(tr!("Enter a positive numeric Steam App ID."))?)
        };
        Ok(LocalPin { folder, app_id, off: false })
    }

    fn can_forget(&self, entry: &GameEntry, cx: &App) -> bool {
        let Ok(draft) = self.pin(cx) else { return false };
        entry.game.set(Source::Local).is_some()
            && (draft == entry.game.local.clone().unwrap_or_default()
                || entry.local.report.as_ref().and_then(|r| r.unsaved.as_ref()) == Some(&draft))
    }
}

impl AchievementsDialog {
    pub(super) fn available_tabs(&self, entry: Option<&GameEntry>) -> Vec<Tab> {
        let mut tabs = Vec::new();
        if let Some(e) = entry {
            for &source in &e.order {
                if e.game.set(source).is_some_and(|s| !s.achievements.is_empty()) {
                    tabs.push(Tab::List(source));
                }
            }
        }
        if self.can_scan && (self.tab == Some(Tab::Files) || entry.is_some_and(|e| e.loaded)) {
            tabs.push(Tab::Files);
        }
        tabs
    }

    pub(super) fn source_tabs(&self, tabs: &[Tab], cx: &mut Context<Self>) -> Div {
        let mut items = Vec::new();
        for &tab in tabs {
            let (label, icon) = match tab {
                Tab::List(_) if tabs.len() == 2 && tabs.contains(&Tab::Files) => (tr!("Progress").into(), Icon::Trophy),
                Tab::List(source) => (source_name(source), Icon::Trophy),
                Tab::Files => (tr!("Find files").into(), Icon::FolderOpen),
            };
            items.push((tab, label, icon));
        }
        let weak = cx.entity().downgrade();
        icon_tabs("achievement-source", &items, self.tab.unwrap_or(tabs[0]), move |tab, window, cx| {
            weak.update(cx, |this, cx| this.switch_to(tab, window, cx)).ok();
        })
    }

    pub(super) fn switch_to(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == Some(tab) {
            return;
        }
        // Moving off a focused input removes it from the event path.
        // Give the Collection back the keys before drawing the new tab.
        window.focus(&self.host_focus, cx);
        self.tab = Some(tab);
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.pick = Pick::All;
        self.filter = Filter::All;
        self.revealed.clear();
        self.confirm_remove = false;
        if let Some(fields) = &mut self.files {
            fields.confirm = false;
        }
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    fn enable_files(&self, cx: &mut Context<Self>) {
        service::get(cx).update(cx, |s, cx| {
            let mut prefs = s.prefs();
            prefs.game_files = true;
            s.set_prefs(prefs, cx);
            s.want(&self.game, cx);
        });
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.files else { return };
        let input = fields.folder.clone();
        if !input.read(cx).value().is_empty() {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        } else {
            choose_path(window, cx, true, tr!("Choose the folder…"), move |_, path, window, cx| {
                input.update(cx, |s, cx| s.set_value(path, window, cx));
            });
        }
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = &mut self.files else { return };
        if fields.confirm || self.tab != Some(Tab::Files) {
            return;
        }
        let Ok(pin) = fields.pin(cx) else { return };
        fields.expanded = false;
        self.scroll.set_offset(point(px(0.), px(0.)));
        service::get(cx).update(cx, |s, cx| s.local_action(&self.key, LocalAction::Scan(pin), cx));
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.files else { return };
        for input in [&fields.folder, &fields.app_id] {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.scan(cx);
    }

    fn forget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &mut self.files else { return };
        if fields.confirm {
            fields.confirm = false;
            fields.expanded = false;
            // A failed reset or profile change kept the old pin. Keep
            // those values visible so the next scan can restore the copy.
            let service = service::get(cx);
            let pin = service.read(cx).entry(&self.key).and_then(|e| e.game.local.clone()).unwrap_or_default();
            let folder = pin.folder.as_deref().and_then(|p| p.to_str()).unwrap_or_default();
            fields.folder.update(cx, |s, cx| s.set_value(folder.to_owned(), window, cx));
            fields.app_id.update(cx, |s, cx| s.set_value(pin.app_id.unwrap_or_default(), window, cx));
            service::get(cx).update(cx, |s, cx| s.local_action(&self.key, LocalAction::Forget, cx));
        } else {
            window.focus(&self.host_focus, cx);
            fields.confirm = true;
        }
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.files.as_mut().filter(|f| f.confirm) {
            f.confirm = false;
            cx.notify();
        } else {
            self.close(window, cx);
        }
    }

    pub fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        if ev.is_held || m.alt || m.platform {
            return false;
        }
        if !m.control && !m.shift && matches!(ks.key.as_str(), "pageup" | "pagedown") {
            let step = self.scroll.bounds().size.height * 0.85;
            let y = self.scroll.offset().y + if ks.key == "pageup" { step } else { -step };
            self.scroll.set_offset(point(px(0.), y.clamp(-self.scroll.max_offset().y, px(0.))));
            cx.notify();
            return true;
        }
        let svc = service::get(cx);
        let entry = svc.read(cx).entry(&self.key);
        if m.control && ks.key == "tab" {
            let tabs = self.available_tabs(entry);
            let Some(i) = tabs.iter().position(|&t| Some(t) == self.tab) else { return false };
            let step = if m.shift { tabs.len() - 1 } else { 1 };
            self.switch_to(tabs[(i + step) % tabs.len()], window, cx);
            return true;
        }
        if self.tab != Some(Tab::Files) {
            return false;
        }
        if !svc.read(cx).prefs().game_files {
            if ks.key == "enter" && m.control && !m.shift {
                self.enable_files(cx);
                return true;
            }
            return false;
        }
        let Some(fields) = &mut self.files else { return false };
        let Some(entry) = entry.filter(|e| e.loaded && !e.local.busy()) else { return false };
        if fields.confirm {
            if ks.key == "enter" && !m.control {
                self.forget(window, cx);
            }
            return true;
        }
        match (m.control, ks.key.as_str()) {
            (false, "f5") => self.scan(cx),
            (true, "l") => fields.folder.update(cx, |s, cx| s.focus(window, cx)),
            (false, "tab") => {
                let input = if fields.folder.focus_handle(cx).is_focused(window) { &fields.app_id } else { &fields.folder };
                input.update(cx, |s, cx| s.focus(window, cx));
            }
            (true, "d") if fields.can_forget(entry, cx) => self.forget(window, cx),
            (true, "r") if m.shift => self.reset(window, cx),
            (true, "i") => {
                fields.expanded = !fields.expanded;
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    pub(super) fn file_setup(
        &mut self,
        entry: Option<&GameEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Option<AnyElement>) {
        let mut body = div().flex().flex_col().gap(px(14.));
        if !service::get(cx).read(cx).prefs().game_files {
            let info = row_lead(
                crate::ui::controls::icon_badge(Icon::FolderOpen),
                tr!("Read achievements from game files"),
                Some(tr!("Read achievements.json (GSE/Goldberg) or achievements.ini (CODEX/RUNE) without changing the files. Heronite may send the App ID to Steam for names, icons and rarity.")),
                div(),
            );
            let enable = button("ach-enable-files", ButtonKind::Primary, tr!("Enable for all games"))
                .tooltip(crate::ui::tooltip("Ctrl+Enter"))
                .on_click(cx.listener(|this, _, _, cx| this.enable_files(cx)));
            return (body.child(card_box().child(info)), Some(enable.into_any_element()));
        }
        let Some(entry) = entry.filter(|e| e.loaded) else {
            return (body.child(empty_state(Icon::Trophy, "", tr!("Reading the achievements…"))), None);
        };
        let pin = entry.game.local.clone().unwrap_or_default();
        let fields = self.files.get_or_insert_with(|| Fields::new(&pin, window, cx));
        let busy = entry.local.busy();
        let disabled = busy || fields.confirm;
        let draft = fields.pin(cx);
        let dirty = draft.as_ref() != Ok(&pin);
        let have_folder = !fields.folder.read(cx).value().is_empty();
        let have_id = !fields.app_id.read(cx).value().is_empty();
        let folder = path_field(
            "ach-folder",
            Some(tr!("Save folder")),
            &fields.folder,
            have_folder,
            disabled,
            cx.listener(|this, _, w, cx| this.choose_folder(w, cx)),
        );
        let id = labeled(tr!("Steam App ID"), input_box(&fields.app_id, disabled));
        let edit = div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap(px(12.))
            .child(folder.flex_grow(1.).flex_basis(px(285.)).min_w_0())
            .child(id.flex_basis(px(166.)).flex_grow(0.2).min_w_0());
        let instructions = tr!("Choose the folder with your achievements.json or achievements.ini, or the parent of the App ID folder. The file in steam_settings lists achievements only. Leave both fields blank to search automatically.");
        body = body.child(card_box().py(px(14.)).gap(px(10.)).child(edit).child(help_text(instructions)));
        let can_forget = fields.can_forget(entry, cx);
        if fields.confirm {
            body = body.child(help_text(tr!(
                "Remove only Heronite’s copy? Your files, folder and App ID stay in place. The next refresh can restore the achievements."
            )));
        } else if busy {
            body = body.child(help_text(tr!("Scanning…")));
        } else if let Err(error) = draft {
            body = body.child(error_box(error));
        } else if entry.local.report.as_ref().and_then(|r| r.unsaved.as_ref()).map_or(!dirty, |p| draft.as_ref() == Ok(p)) {
            body = body.child(results::view(entry, fields.expanded, cx));
        } else if !dirty {
            body = body.child(help_text(tr!("Scan to check the Steam App ID, achievement list and unlock file.")));
        }
        let mut footer = div().w_full().flex().flex_wrap().justify_end().items_center().gap(px(8.));
        if fields.confirm {
            footer = footer
                .child(
                    button("ach-keep", ButtonKind::Ghost, tr!("Cancel"))
                        .on_click(cx.listener(|this, _, window, cx| this.on_escape(window, cx))),
                )
                .child(
                    button("ach-confirm-forget", ButtonKind::Danger, tr!("Forget"))
                        .on_click(cx.listener(|this, _, window, cx| this.forget(window, cx))),
                );
        } else {
            if can_forget {
                footer = footer.child(action_button(
                    "ach-forget",
                    ButtonKind::Ghost,
                    tr!("Forget these achievements"),
                    !busy,
                    cx.listener(|this, _, window, cx| this.forget(window, cx)),
                ));
            }
            footer = footer.child(div().flex_1());
            if have_folder || have_id {
                footer = footer.child(
                    action_button("ach-reset", ButtonKind::Glass, tr!("Reset"), !busy, cx.listener(|this, _, w, cx| this.reset(w, cx)))
                        .tooltip(crate::ui::tooltip(tr!("Clear the folder and App ID and scan automatically."))),
                );
            }
            footer = footer
                .child(
                    button("ach-done", ButtonKind::Ghost, tr!("Close")).on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                )
                .child(
                    action_button(
                        "ach-scan",
                        ButtonKind::Primary,
                        if busy {
                            tr!("Scanning…")
                        } else if dirty {
                            tr!("Save and scan")
                        } else {
                            tr!("Scan now")
                        },
                        !busy && draft.is_ok(),
                        cx.listener(|this, _, _, cx| this.scan(cx)),
                    )
                    .tooltip(crate::ui::tooltip("F5")),
                );
        }
        (body, Some(footer.into_any_element()))
    }

    pub(super) fn show_paths(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.files {
            f.expanded = !f.expanded;
            cx.notify();
        }
    }
}
