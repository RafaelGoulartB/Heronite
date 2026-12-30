use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::base::FocusTrapElement;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::{methods, SteamPage, SteamState, Tone};
use crate::icons::Icon;
use crate::services::steam_library::{SourceChange, WebPreview};
use crate::theme;
use crate::ui::controls::{
    action_button, button_sm, button_sm_enabled, caption, card, error_box, help_text, icon_badge, icon_button_sm, row_with, ButtonKind,
};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{field_label, input_box, new_input};
use crate::ui::icon;

pub(super) struct WebSetup {
    id: Entity<InputState>,
    key: Entity<InputState>,
    trap: FocusHandle,
    apply: FocusHandle,
    preview: Option<WebPreview>,
    _subs: [Subscription; 2],
}

fn source_row(icon: Icon, name: &'static str, badge: Option<(&'static str, Tone)>, description: &str, controls: Div) -> Div {
    let title = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(9.))
        .child(div().font_weight(theme::W_BOLD).text_size(px(15.)).child(name))
        .when_some(badge, |row, (label, tone)| row.child(methods::pill(label, tone)));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(14.))
        .py(px(16.))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(230.))
                .gap(px(12.))
                .items_center()
                .child(icon_badge(icon))
                .child(div().flex().flex_col().flex_1().min_w_0().gap(px(5.)).child(title).child(help_text(description.to_owned()))),
        )
        .child(controls)
}

fn actions() -> Div {
    div().flex().flex_wrap().items_center().justify_end().gap(px(8.))
}

fn optional_web_row(description: &'static str, controls: Div) -> Div {
    let badge = methods::pill(tr!("Optional"), Tone::Neutral).px(px(8.)).py(px(1.)).font_weight(theme::W_REGULAR);
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(icon(Icon::CloudSync, px(17.), theme::text_muted()).flex_none())
        .child(row_with(tr!("Steam Web API").into(), Some(description), Some(badge.into_any_element()), controls).flex_1().min_w_0())
}

fn field(name: &'static str, input: &Entity<InputState>, busy: bool, label: &'static str, url: &'static str) -> AnyElement {
    let link = icon_button_sm(name, ButtonKind::Ghost, Icon::OpenInNew, label, !busy, move |_, _, cx| cx.open_url(url))
        .tab_index(0)
        .focus_visible(|s| s.bg(theme::accent_tint()));
    div()
        .flex()
        .flex_col()
        .pt(px(6.))
        .pb(px(12.))
        .gap(px(5.))
        .child(div().flex().flex_wrap().items_center().justify_between().child(field_label(name).mb_0()).child(link))
        .child(input_box(input, busy))
        .into_any_element()
}

impl SteamPage {
    pub(super) fn render_sources(&self, cx: &mut Context<Self>) -> Div {
        let svc = self.svc.read(cx);
        let web = svc.web_active();
        let enabled = svc.enabled();
        let can_change = svc.can_change_source();
        let (status, tone) = self.status(cx);
        let (action, label, ready) = self.main_action(cx);

        let local_actions = if web {
            actions().child(
                action_button(
                    "steam-use-pc",
                    ButtonKind::Glass,
                    tr!("Use this PC"),
                    can_change,
                    cx.listener(move |this, _, window, cx| {
                        // The Web API button takes this button's place after the switch.
                        if enabled {
                            window.focus(&this.web_button, cx);
                        }
                        this.svc.update(cx, |s, cx| s.change_source(SourceChange::UseClient, cx));
                    }),
                )
                .when(can_change, |b| b.tab_index(0).focus_visible(|s| s.border_color(theme::accent()))),
            )
        } else {
            actions().child(methods::pill(status, tone)).when(action != "read", |a| {
                a.child(
                    action_button(
                        SharedString::from(format!("steam-{action}")),
                        ButtonKind::Primary,
                        label,
                        ready && can_change,
                        cx.listener(move |this, _, _, cx| this.run_action(action, cx)),
                    )
                    .when(ready && can_change, |b| b.tab_index(0).focus_visible(|s| s.border_1().border_color(theme::text_primary()))),
                )
            })
        };
        let mut pc = div().child(source_row(
            Icon::Computer,
            tr!("From Steam on this PC"),
            (!web && enabled).then_some(if svc.state() == SteamState::Connected {
                (tr!("In use"), Tone::Good)
            } else {
                (tr!("Default"), Tone::Neutral)
            }),
            tr!("Includes Steam Families and keeps hidden games hidden. No API key needed."),
            local_actions,
        ));
        if !web
            && enabled
            && svc.state() != SteamState::NotInstalled
            && (svc.state() != SteamState::Closed || svc.flag == Some(heronite_steam::ClientApiFlag::Blocked))
        {
            if let Some(why) = self.explanation(cx) {
                let tone = if svc.client_stuck() { Tone::Warning } else { Tone::Neutral };
                pc = pc.child(div().pb(px(12.)).child(methods::notice(why, tone)));
            }
        }
        let pc = vec![pc.into_any_element()];
        let mut online = vec![self.web_row(cx).into_any_element()];
        if self.setup.is_none() {
            if let Some(message) = &svc.source_error {
                online.push(div().py(px(10.)).child(error_box(message.clone())).into_any_element());
            }
        }
        let (mut selected, other) = if web { (online, pc) } else { (pc, online) };
        if !enabled {
            selected.push(
                div().py(px(12.)).child(help_text(tr!("Turn on reading in Library settings to sync your games."))).into_any_element(),
            );
        }
        let heading = caption(tr!("Other methods"))
            .when(!web, |h| h.mt(px(22.)).mb(px(6.)).text_size(px(13.)).text_color(theme::text_muted()).font_weight(theme::W_REGULAR));
        div()
            .child(caption(tr!("Library source")))
            .child(card(selected))
            .child(heading)
            .child(card(other).when(!web, |c| c.bg(theme::ink_a(0.01)).py(px(0.))))
            .child(
                methods::footnote(tr!(
                    "With either source, Heronite detects installed games on this PC. Steam handles installs and launches."
                ))
                .mt(px(10.)),
            )
    }

    fn web_row(&self, cx: &Context<Self>) -> Div {
        let svc = self.svc.read(cx);
        let web = svc.web_active();
        let saved = svc.web_id().is_some();
        let enabled = svc.enabled();
        let can_change = svc.can_change_source();
        if self.confirm_forget && saved && !web {
            let cancel = action_button(
                "steam-forget-no",
                ButtonKind::Glass,
                tr!("Cancel"),
                !svc.changing_source,
                cx.listener(|this, _, _, cx| {
                    this.confirm_forget = false;
                    cx.notify();
                }),
            )
            .track_focus(&self.web_button)
            .focus_visible(|s| s.border_1().border_color(theme::accent()));
            let forget = action_button(
                "steam-forget-yes",
                ButtonKind::Danger,
                tr!("Forget key"),
                can_change,
                cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.change_source(SourceChange::ForgetKey, cx))),
            )
            .when(can_change, |b| b.tab_index(0).focus_visible(|s| s.border_1().border_color(theme::danger_text())));
            return optional_web_row(
                tr!("Forget the saved key for both the library and achievements? Your games will stay in the Collection."),
                actions().child(cancel).child(forget),
            );
        }
        let label = if svc.changing_source {
            tr!("Checking…")
        } else if web {
            tr!("Edit")
        } else if saved {
            tr!("Use Web API")
        } else {
            tr!("Set up")
        };
        let available = enabled && can_change;
        let open = cx.listener(|this, _, window, cx| this.open_web_setup(window, cx));
        let setup = if web {
            action_button("steam-web-setup", ButtonKind::Glass, label, available, open)
        } else {
            button_sm_enabled("steam-web-setup", ButtonKind::Ghost, label, available)
                .border_1()
                .border_color(theme::button_border())
                .when(available, |b| b.on_click(open))
        }
        .when(available, |b| b.track_focus(&self.web_button).focus_visible(|s| s.border_1().border_color(theme::accent())));
        let mut controls = actions();
        if saved && !web {
            controls = controls.child(
                button_sm("steam-forget", ButtonKind::Ghost, tr!("Forget key"))
                    .when(!can_change, |b| b.opacity(0.45).cursor_default())
                    .when(can_change, |b| {
                        b.tab_index(0).focus_visible(|s| s.bg(theme::accent_tint())).on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_forget = true;
                            window.focus(&this.web_button, cx);
                            cx.notify();
                        }))
                    }),
            );
        }
        let description = tr!("Sync your own games and playtime, even without Steam installed.");
        let controls = controls.child(setup);
        if !web {
            return optional_web_row(description, controls);
        }
        let badge = enabled.then_some(match svc.state() {
            SteamState::WebError => (tr!("Could not connect"), Tone::Warning),
            SteamState::Reading => (tr!("Reading…"), Tone::Accent),
            _ => (tr!("In use"), Tone::Good),
        });
        source_row(Icon::CloudSync, tr!("Steam Web API"), badge, description, controls)
    }

    pub(super) fn open_web_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let svc = self.svc.read(cx);
        if !svc.enabled() || !svc.can_change_source() || self.reading.is_open() {
            return;
        }
        let steam_id = svc.web_id().unwrap_or_default().to_string();
        let saved = !steam_id.is_empty() || crate::services::achievements::get(cx).read(cx).accounts().steam_web_api_key.is_some();
        let id = new_input(window, cx, &steam_id, tr!("17-digit Steam ID"));
        let key = cx.new(|cx| {
            let mut input = InputState::new(window, cx).masked(true);
            input.set_placeholder(if saved { tr!("Leave blank to use the saved key") } else { tr!("Paste your API key") }, window, cx);
            input
        });
        let next = key.clone();
        let id_sub = cx.subscribe_in(&id, window, move |_, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                next.update(cx, |s, cx| s.focus(window, cx));
            }
        });
        let key_sub = cx.subscribe_in(&key, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.submit_web(window, cx);
            }
        });
        self.svc.update(cx, |s, _| s.source_error = None);
        self.confirm_forget = false;
        id.update(cx, |s, cx| s.focus(window, cx));
        self.setup = Some(WebSetup {
            id,
            key,
            trap: cx.focus_handle(),
            apply: cx.focus_handle().tab_stop(true),
            preview: None,
            _subs: [id_sub, key_sub],
        });
        cx.notify();
    }

    fn submit_web(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.setup else { return };
        if !self.svc.read(cx).can_change_source() {
            return;
        }
        if let Some(verified) = setup.preview.take() {
            self.svc.update(cx, |s, cx| s.change_source(SourceChange::UseWeb(verified), cx));
            return;
        }
        let steam_id = setup.id.read(cx).value().trim().to_owned();
        let key = setup.key.read(cx).value().trim().to_owned();
        let Some(check) = self.svc.update(cx, |s, cx| s.preview(steam_id, key, cx)) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let preview = check.await;
            this.update_in(cx, |this, window, cx| {
                let Some(setup) = &mut this.setup else { return };
                if preview.is_some() {
                    setup.preview = preview;
                    window.focus(&setup.apply, cx);
                } else if heronite_steam::account::owned::valid_id(setup.id.read(cx).value().trim()) {
                    setup.key.update(cx, |s, cx| s.focus(window, cx));
                } else {
                    setup.id.update(cx, |s, cx| s.focus(window, cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn back_web(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(setup) = &mut self.setup {
            if setup.preview.take().is_some() {
                setup.id.update(cx, |s, cx| s.focus(window, cx));
                cx.notify();
                return;
            }
        }
        self.close_web_setup(window, cx);
    }

    pub(super) fn close_web_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.svc.read(cx).changing_source {
            return;
        }
        self.setup = None;
        self.svc.update(cx, |s, _| s.source_error = None);
        window.focus(&self.web_button, cx);
        cx.notify();
    }

    pub(super) fn web_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let setup = self.setup.as_ref()?;
        let svc = self.svc.read(cx);
        let busy = svc.changing_source;
        let reviewing = setup.preview.is_some();
        let fields = if let Some(verified) = &setup.preview {
            let count = verified.count();
            let titles = verified.titles();
            let account = div()
                .py(px(14.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .when_some(verified.name.clone(), |d, name| d.child(div().font_weight(theme::W_BOLD).child(name)))
                .child(help_text(format!("SteamID64 · {}", verified.steam_id)));
            let library = div()
                .py(px(14.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(trn!(count, "{n} game in your library", "{n} games in your library"))
                .when(!titles.is_empty(), |d| d.child(help_text(titles)));
            card([account.into_any_element(), library.into_any_element()])
        } else {
            card([
                field("SteamID64", &setup.id, busy, tr!("Find my Steam ID"), "https://store.steampowered.com/account/"),
                field(tr!("Web API key"), &setup.key, busy, tr!("Get an API key"), "https://steamcommunity.com/dev/apikey"),
            ])
        };
        let body = div().flex().flex_col().gap(px(12.)).child(fields).child(help_text(if reviewing {
            tr!("Heronite adds these games to your Collection and keeps the higher playtime for each game, even if you switch back.")
        } else {
            tr!("Heronite saves the key in your system keyring and uses it for your library and achievements. It goes directly to Steam.")
        }));
        let label = if busy {
            tr!("Checking…")
        } else if !reviewing {
            tr!("Verify")
        } else if svc.web_active() {
            tr!("Save")
        } else {
            tr!("Use Web API")
        };
        let cancel = action_button(
            "steam-web-cancel",
            ButtonKind::Ghost,
            if reviewing { tr!("Back") } else { tr!("Cancel") },
            !busy,
            cx.listener(|this, _, window, cx| this.back_web(window, cx)),
        )
        .tab_index(0)
        .focus_visible(|s| s.bg(theme::accent_tint()));
        let apply = action_button(
            "steam-web-apply",
            ButtonKind::Primary,
            label,
            svc.can_change_source(),
            cx.listener(|this, _, window, cx| this.submit_web(window, cx)),
        )
        .track_focus(&setup.apply)
        .focus_visible(|s| s.border_1().border_color(theme::text_primary()));
        let page = cx.entity().downgrade();
        let props = DialogProps::new("steam-web-dialog", Icon::CloudSync, tr!("Steam Web API"), 560.);
        // Keep failures in view even when the fields need to scroll.
        let props = if let Some(message) = &svc.source_error {
            props.bar(error_box(message.clone()))
        } else {
            props.lead(if reviewing {
                tr!("Check that this is your Steam account before importing.")
            } else {
                tr!("Use the Steam ID and API key from the same account. Steam Families requires the PC source.")
            })
        };
        let content =
            dialog(props, body.into_any_element(), Some(actions().child(cancel).child(apply).into_any_element()), move |window, cx| {
                page.update(cx, |this, cx| this.close_web_setup(window, cx)).ok();
            });
        Some(div().absolute().inset_0().child(content).focus_trap("steam-web-focus", &setup.trap).into_any_element())
    }
}
