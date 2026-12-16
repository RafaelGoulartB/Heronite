//! Left column of the focus panel: the cover, Play (or the Epic progress),
//! the status selector with favourite / settings, and a facts card
//! (library, save backup, Linux). When the
//! panel is narrow the same pieces sit in a row under the title.

use std::time::SystemTime;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::epic::FocusEpic;
use super::focus::{panel, Layout, MenuEntry, TitleAction, TitleMenu};
use super::game_facts::{Backup, Linux};
use super::review_display::{provider_icon, score_name};
use super::vm::FocusVm;
use super::{whole_cover, CollectionView};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{icon, round_button, tooltip};
use heronite_i18n::tr;

/// Gold of a favourite.
pub(super) const STAR: u32 = 0xf4d35e;
const NARROW_COVER_W: f32 = 120.;
const SCORE_BADGE_W: f32 = 60.;
const SCORE_BADGE_H: f32 = 52.;

impl CollectionView {
    pub(super) fn focus_left(
        &mut self,
        vm: &FocusVm,
        lay: &Layout,
        epic: Option<FocusEpic>,
        scale: f32,
        vh: f32,
        include_reviews: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cover_w = if lay.narrow { NARROW_COVER_W } else { lay.left_w };
        let cover_h = cover_w * self.cover_aspect;
        let whole = whole_cover::on();
        let cover = self.tall_cover(&vm.cover_key, cover_w, cover_h, scale, 200, whole);
        // A whole cover sits on the bottom of its place, over the Play button.
        let (box_w, box_h) = if whole { whole_cover::whole_box(cover.as_ref(), cover_w, cover_h) } else { (cover_w, cover_h) };
        let cover = div()
            .flex_none()
            .w(px(box_w))
            .h(px(box_h))
            .rounded(px(12.))
            .overflow_hidden()
            .bg(theme::ink_a(0.06))
            .shadow(vec![BoxShadow {
                color: theme::shadow_a(0.5),
                offset: point(px(0.), px(12.)),
                blur_radius: px(36.),
                spread_radius: px(0.),
                inset: false,
            }])
            .children(cover.map(|src| img(src).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover)));
        let cover = div().flex_none().flex().items_end().justify_center().w(px(cover_w)).h(px(cover_h)).child(cover);
        let reviews = if include_reviews {
            let on_title = self.on_title(cx);
            self.reviews_card(vm, &on_title, cx)
        } else {
            None
        };

        let sections = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .mt(px(14.))
            .children(reviews)
            .child(self.facts_card(vm, cx))
            .children(self.copies_card(&vm.key, cx))
            .children(self.left_off_card(&vm.key, cx));

        let controls = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .min_w_0()
            .child(self.play_area(vm, epic, cx))
            .children(self.install_health_card(&vm.key, cx))
            .child(self.focus_status_row(vm, vh, cx))
            .child(self.activity_numbers(vm))
            .child(sections);

        if lay.narrow {
            return div().flex().items_start().gap(px(20.)).child(cover).child(controls.flex_1().max_w(px(380.))).into_any_element();
        }
        div().flex().flex_col().gap(px(16.)).w(px(lay.left_w)).child(cover).child(controls).into_any_element()
    }

    /// Played, last played and sessions, shared by the focus sidebar and drawer.
    pub(super) fn activity_numbers(&mut self, vm: &FocusVm) -> Div {
        let sessions = self.timeline_days(&vm.key).map(|days| days.iter().map(|d| d.sessions).sum::<usize>().to_string());
        let last = vm.last_played.clone().unwrap_or_else(|| tr!("Never").into());
        div()
            .flex()
            .gap(px(8.))
            .child(activity_number_tile(tr!("Played"), vm.playtime.clone()))
            .child(activity_number_tile(tr!("Last played"), last))
            .child(activity_number_tile(tr!("Sessions"), sessions.unwrap_or_else(|| "—".into()).into()))
    }

    /// Play / Stop / Install, or the Epic install progress that replaces it.
    pub(super) fn play_area(&mut self, vm: &FocusVm, epic: Option<FocusEpic>, cx: &mut Context<Self>) -> AnyElement {
        // While the launch prepares, its progress takes the button's place.
        if let Some(progress) = self.launch_progress(&vm.key, cx) {
            return progress;
        }
        let (epic_el, hide_play) = match epic {
            Some(e) => (Some(e.element), e.replaces_play),
            None => (None, false),
        };
        let (label, ic) = if vm.playing {
            (tr!("Stop"), Icon::Stop)
        } else if vm.installed {
            (tr!("Play"), Icon::PlayArrow)
        } else {
            (tr!("Install"), Icon::Download)
        };
        let key = vm.key.clone();
        // The way to start Play uses, when it is not the default.
        let option = (vm.installed && !vm.playing).then(|| self.facts.launch_current.as_ref().map(|o| o.label().to_string())).flatten();
        let play = (!hide_play).then(|| {
            div()
                .id("focus-play")
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .w_full()
                .h(px(46.))
                .rounded_full()
                .bg(theme::play_fill())
                .hover(|s| s.bg(theme::play_fill_hover()))
                .text_color(theme::play_text())
                .font_family(theme::font_heading())
                .font_weight(theme::W_BOLD)
                .text_size(px(16.))
                .cursor_pointer()
                .shadow(vec![BoxShadow {
                    color: theme::shadow_a(0.28),
                    offset: point(px(0.), px(8.)),
                    blur_radius: px(24.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.install_or_play(&key, window, cx);
                    cx.notify();
                }))
                .child(icon(ic, px(20.), theme::play_text()))
                .child(label)
                .children(option.map(|o| {
                    div().min_w_0().truncate().font_weight(theme::W_REGULAR).text_size(px(13.)).text_color(theme::play_note()).child(o)
                }))
        });
        // Installed, with other ways to start or actions: an arrow with them.
        // Playing: an arrow back to the game's window.
        let more = match (vm.installed, vm.playing) {
            (_, true) => self.back_to_game_button(&vm.key, cx),
            (true, false) => self.launch_more_button(&vm.key, cx),
            (false, false) => None,
        };
        let play = match (play, more) {
            (Some(play), Some(more)) => {
                let row = div()
                    .relative()
                    .flex()
                    .gap(px(8.))
                    .w_full()
                    .child(play.flex_1().w_auto())
                    .child(more)
                    .children((!vm.playing).then(|| self.launch_menu(&vm.key, cx)).flatten())
                    .into_any_element();
                return div().flex().flex_col().gap(px(8.)).child(row).children(epic_el).into_any_element();
            }
            (play, _) => play,
        };
        // Not installed: an arrow with the other ways to install next to it.
        let game = self.lib.as_ref().and_then(|l| l.get(&vm.key)).cloned().filter(|_| !vm.playing && !vm.installed);
        let play = match (play, game) {
            (Some(play), Some(game)) => match self.install_more_button(&game, cx) {
                Some(more) => Some(
                    div()
                        .relative()
                        .flex()
                        .gap(px(8.))
                        .w_full()
                        .child(play.flex_1().w_auto())
                        .child(more)
                        .children(self.install_menu(&game, cx))
                        .into_any_element(),
                ),
                None => Some(play.into_any_element()),
            },
            (play, _) => play.map(IntoElement::into_any_element),
        };
        div().flex().flex_col().gap(px(8.)).children(play).children(epic_el).into_any_element()
    }

    /// Notice card shown below Play when the acting copy's install folder is
    /// missing, incomplete, or sitting on a disconnected drive.
    pub(super) fn install_health_card(&self, key: &SharedString, cx: &mut Context<Self>) -> Option<AnyElement> {
        use heronite_data::install_health::{InstallPresence, MissingReason};

        let game = self.acting_copy(key)?;
        if !game.installed {
            return None;
        }
        let is_store = super::epic::is_store_runner(&game.runner) && game.store_installed();
        let downloads = is_store.then(|| crate::services::try_downloads(cx)).flatten();
        if let Some(svc) = downloads.as_ref().map(|s| s.read(cx)) {
            if svc.busy_of(&game.app_name).is_some() || svc.queued(&game.app_name).is_some() {
                return None;
            }
        }
        let presence = crate::services::launch_blocker::game_presence(cx, &game);
        if presence.is_present() {
            return None;
        }
        let target_key = game.key.clone();
        let third_party = downloads.as_ref().is_some_and(|s| s.read(cx).game_flags(&game.app_name).third_party);
        let editable_sideload = game.runner == "sideload"
            && !matches!(
                game.launch_kind.as_deref(),
                Some(
                    "steam-uri"
                        | "emulator"
                        | heronite_data::launchers::LAUNCH_KIND
                        | heronite_data::clients::LAUNCH_KIND
                        | heronite_data::xbox::LAUNCH_KIND
                )
            );

        let (ic, ic_color, title, body, border_tint): (Icon, Hsla, &'static str, String, Hsla) = match &presence {
            InstallPresence::StorageUnavailable { mount_hint } => {
                let body = match mount_hint {
                    Some(p) => tr!("Reconnect {path} to play this game.", path = p.display().to_string()),
                    None => tr!("Reconnect the drive where this game is installed.").to_string(),
                };
                (Icon::FaHardDrive, theme::accent().into(), tr!("Drive unavailable"), body, theme::accent_alpha(0.32).into())
            }
            InstallPresence::Missing(MissingReason::FolderGone) if is_store && game.runner == "itch" => (
                Icon::Warning,
                theme::readable(theme::warning()),
                tr!("Folder not found"),
                tr!("Remove it from installed games, then install it again.").to_string(),
                Rgba { a: 0.36, ..theme::warning() }.into(),
            ),
            InstallPresence::Missing(MissingReason::FolderGone) if is_store => (
                Icon::Warning,
                theme::readable(theme::warning()),
                tr!("Folder not found"),
                tr!("Locate the moved folder or remove it from installed games.").to_string(),
                Rgba { a: 0.36, ..theme::warning() }.into(),
            ),
            InstallPresence::Missing(MissingReason::Incomplete) if is_store => (
                Icon::Warning,
                theme::readable(theme::warning()),
                tr!("Game files missing"),
                tr!("The folder exists, but the game's files were not found.").to_string(),
                Rgba { a: 0.36, ..theme::warning() }.into(),
            ),
            InstallPresence::Missing(reason) => {
                let (t, b) = match reason {
                    MissingReason::RomGone => (tr!("ROM file not found"), tr!("The ROM file for this game could not be found.")),
                    MissingReason::ExecutableGone => (tr!("Executable not found"), tr!("The game files could not be found on disk.")),
                    _ => (tr!("Folder not found"), tr!("The game files could not be found on disk.")),
                };
                (Icon::Warning, theme::readable(theme::warning()), t, b.to_string(), Rgba { a: 0.36, ..theme::warning() }.into())
            }
            InstallPresence::Present => return None,
        };

        let pill = |id: &'static str, label: &'static str, accent: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(10.))
                .rounded_full()
                .cursor_pointer()
                .text_size(px(12.))
                .font_weight(theme::W_500)
                .when(accent, |d| {
                    d.bg(theme::accent_tint())
                        .border_1()
                        .border_color(theme::accent_tint_border())
                        .text_color(theme::readable(theme::accent()))
                        .hover(|s| s.bg(theme::accent_alpha(0.24)))
                })
                .when(!accent, |d| {
                    d.bg(theme::ink_a(0.08))
                        .text_color(theme::ink_a(0.86))
                        .hover(|s| s.bg(theme::ink_a(0.15)).text_color(theme::text_bright()))
                })
                .child(label)
        };

        let mut actions = div().flex().flex_wrap().items_center().gap(px(6.)).mt(px(4.));
        match presence {
            InstallPresence::StorageUnavailable { .. } => {
                actions = actions.child(pill("health-recheck", tr!("Check again"), true).on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_all(cx);
                })));
            }
            InstallPresence::Missing(MissingReason::FolderGone) if is_store => {
                let k1 = target_key.clone();
                let k2 = target_key.clone();
                // butler keeps its installs where it put them: no locating an itch.io game.
                if game.runner != "itch" {
                    actions =
                        actions.child(pill("health-locate", tr!("Locate\u{2026}"), true).on_click(cx.listener(move |this, _, _, cx| {
                            this.epic.pending = Some(super::epic::Request::FolderMissing(k1.clone()));
                            cx.notify();
                        })));
                }
                actions = actions.child(pill("health-forget", tr!("Remove"), game.runner == "itch").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.epic.pending = Some(super::epic::Request::Forget(k2.clone()));
                        cx.notify();
                    },
                )));
            }
            InstallPresence::Missing(MissingReason::Incomplete) if is_store => {
                if !third_party {
                    let kv = target_key.clone();
                    actions = actions.child(pill("health-verify", tr!("Verify"), true).on_click(cx.listener(move |this, _, _, cx| {
                        this.epic.pending = Some(super::epic::Request::Verify(kv.clone()));
                        cx.notify();
                    })));
                }
                let k1 = target_key.clone();
                let k2 = target_key.clone();
                actions = actions
                    .child(pill("health-locate", tr!("Locate\u{2026}"), third_party).on_click(cx.listener(move |this, _, _, cx| {
                        this.epic.pending = Some(super::epic::Request::Relocate(k1.clone()));
                        cx.notify();
                    })))
                    .child(pill("health-forget", tr!("Remove"), false).on_click(cx.listener(move |this, _, _, cx| {
                        this.epic.pending = Some(super::epic::Request::Forget(k2.clone()));
                        cx.notify();
                    })));
            }
            InstallPresence::Missing(_) => {
                actions = actions.child(pill("health-recheck", tr!("Check again"), true).on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_all(cx);
                })));
                if editable_sideload {
                    let ke = target_key.clone();
                    actions =
                        actions.child(pill("health-edit", tr!("Edit game"), false).on_click(cx.listener(move |this, _, window, cx| {
                            this.open_edit_game(&ke, window, cx);
                        })));
                }
            }
            InstallPresence::Present => return None,
        }

        Some(
            panel(true)
                .border_1()
                .border_color(border_tint)
                .gap(px(5.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .text_size(px(13.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::text_bright())
                        .child(icon(ic, px(14.), ic_color))
                        .child(div().flex_1().min_w_0().truncate().child(title)),
                )
                .child(div().text_size(px(12.)).line_height(px(17.)).text_color(theme::ink_a(0.74)).child(body))
                .child(actions)
                .into_any_element(),
        )
    }

    /// Status selector, favourite and game settings.
    pub(super) fn focus_status_row(&mut self, vm: &FocusVm, vh: f32, cx: &mut Context<Self>) -> Div {
        div().flex().items_center().gap(px(6.)).child(self.status_picker(vm, vh, cx)).child(self.action_buttons(vm, cx))
    }

    /// The status pill and, while open, its menu; it takes the room left
    /// in its row (give it a width where nothing grows).
    pub(super) fn status_picker(&mut self, vm: &FocusVm, vh: f32, cx: &mut Context<Self>) -> Div {
        let open = self.facts.status_open;
        let (name, color) = match &vm.status {
            Some(s) => (s.name.clone(), s.color),
            None => (tr!("No status").into(), theme::status_color("not-played")),
        };
        let pill = div()
            .id("focus-status")
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .pl(px(14.))
            .pr(px(10.))
            .rounded_full()
            .cursor_pointer()
            .bg(theme::round_fill(if open { 0.9 } else { 0.72 }))
            .hover(|s| s.bg(theme::round_fill_hover()))
            .text_size(px(13.5))
            .child(div().size(px(8.)).flex_none().rounded_full().bg(color))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(icon(Icon::ExpandMore, px(18.), theme::ink_a(0.6)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.facts.status_open = true;
                cx.notify();
            }));
        let mut wrap = div().relative().flex_1().min_w_0().child(pill);
        if open {
            wrap = wrap.child(self.focus_status_menu(vm, vh, cx));
        }
        wrap
    }

    /// The favourite and game settings round buttons.
    pub(super) fn action_buttons(&self, vm: &FocusVm, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(
                round_button("focus-fav", if vm.favourite { Icon::Star } else { Icon::StarBorder }, 36., 0.72)
                    .tooltip(tooltip(if vm.favourite { tr!("Remove from favourites") } else { tr!("Add to favourites") }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_favourite(cx))),
            )
            .child(
                round_button("focus-settings", Icon::Settings, 36., 0.72)
                    .tooltip(tooltip(tr!("Game settings")))
                    .on_click(cx.listener(|this, _, window, cx| this.open_game_settings(window, cx))),
            )
    }

    /// The statuses under the pill, over a window-wide catcher that closes it.
    fn focus_status_menu(&self, vm: &FocusVm, vh: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(lib) = self.lib.clone() else { return div().into_any_element() };
        let current = vm.status.as_ref().map(|s| s.id.clone());
        let mut menu = crate::ui::dropdown::menu_panel(220.).max_h(px((vh - 120.).max(200.)));
        for st in lib.statuses.iter() {
            let (id, key) = (st.id.clone(), vm.key.clone());
            let active = current.as_deref() == Some(st.id.as_str());
            menu = menu.child(
                crate::ui::dropdown::menu_item(SharedString::from(format!("focus-st-{}", st.id)), active)
                    .child(div().size(px(10.)).flex_none().rounded_full().bg(theme::status_color(&st.slug)))
                    .child(heronite_data::status::status_label(&st.name).to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.facts.status_open = false;
                        this.set_status(&key, id.clone(), cx);
                    })),
            );
        }
        let close = cx.listener(|this, _, _, cx| {
            this.facts.status_open = false;
            cx.notify();
        });
        // Out of the flow: its children are placed from the pill's top-left.
        div()
            .absolute()
            .top_0()
            .left_0()
            .child(
                deferred(
                    anchored().position(point(px(0.), px(0.))).child(
                        div().id("focus-status-catcher").w(px(20000.)).h(px(20000.)).occlude().on_mouse_down(MouseButton::Left, close),
                    ),
                )
                .with_priority(20),
            )
            .child(
                div().absolute().top(px(40.)).left_0().child(
                    deferred(
                        anchored()
                            .snap_to_window_with_margin(px(8.))
                            .child(div().occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu)),
                    )
                    .with_priority(21),
                ),
            )
            .into_any_element()
    }

    /// The journal's "Where I left off", only once the player wrote it;
    /// clicking it shows the Journal.
    pub(super) fn left_off_card(&self, key: &SharedString, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.journal.is_for(key) {
            return None;
        }
        let left_off = self.journal.data.as_ref()?.left_off.clone()?;
        let when = super::data::days_since(&left_off.at).map(super::data::days_ago);
        let caption = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .font_weight(theme::W_BOLD)
            .text_color(theme::accent())
            .child(icon(Icon::Bookmark, px(13.), theme::accent()))
            .child(div().flex_1().min_w_0().truncate().child(tr!("Where I left off").to_uppercase()))
            .children(when.map(|w| div().flex_none().font_weight(theme::W_REGULAR).text_color(theme::ink_a(0.45)).child(w)));
        Some(
            div()
                .id("focus-left-off")
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(theme::accent_wash())
                .border_1()
                .border_color(theme::accent_wash_border())
                .cursor_pointer()
                .hover(|s| s.bg(theme::accent_tint()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.focus_tab_for_widget("game.timeline");
                    this.set_journal_view(true, cx);
                }))
                .child(caption)
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(theme::ink_a(0.92))
                        .line_clamp(4)
                        .text_ellipsis()
                        .child(left_off.text),
                )
                .into_any_element(),
        )
    }

    /// Personal score for custom focus themes that expose `game.rating`.
    pub(super) fn rating_row(&self, key: &SharedString, cx: &mut Context<Self>) -> Div {
        self.my_score_component(key, cx)
    }

    /// Critic scores, player reviews, and the personal score in one card.
    pub(super) fn reviews_card(&self, vm: &FocusVm, on_title: &super::focus::OnTitle, cx: &mut Context<Self>) -> Option<Div> {
        let is_critic = |rating: &&super::vm::CommunityRatingVm| {
            match rating.kind {
                Some(heronite_data::reviews::RatingKind::CriticScore) => true,
                Some(_) => false,
                None => !rating.percentage && rating.score_scale.is_none(),
            }
        };
        let mut critics: Vec<_> = vm.community_ratings.iter().filter(|rating| is_critic(rating)).collect();
        let mut players: Vec<_> = vm.community_ratings.iter().filter(|rating| !is_critic(rating)).collect();

        critics.sort_by_key(|rating| {
            let source = review_source_key(rating.id.as_ref());
            (heronite_data::reviews::review_provider_order(&source, true, None), rating.id.to_string())
        });
        players.sort_by_key(|rating| {
            let source = review_source_key(rating.id.as_ref());
            (
                vm.review_priority.as_deref() != Some(source.as_str()),
                heronite_data::reviews::review_provider_order(&source, false, vm.review_priority.as_deref()),
                rating.id.ends_with(".recent"),
            )
        });

        let mut card = panel(true);
        let mut has_group = false;
        if !critics.is_empty() {
            let mut sources = Vec::new();
            for rating in &critics {
                push_review_source(&mut sources, review_source_key(rating.id.as_ref()));
            }
            sources.sort_by_key(|source| (heronite_data::reviews::review_provider_order(&source.id, true, None), source.id.clone()));
            let default = sources.first().map(|source| source.id.as_str());
            let active = chosen_source(self.facts.critic_review_source.as_deref(), default, &sources).unwrap_or_default();
            let selector = self.review_source_selector("critic", &sources, &active, cx);
            let mut group = div().flex().flex_col().child(review_group_header(tr!("Critic reviews"), selector));
            let mut rows = 0;
            for rating in critics.into_iter().filter(|rating| review_source_key(rating.id.as_ref()) == active) {
                if rows > 0 {
                    group = group.child(review_row_gap());
                }
                group = group.child(self.review_rating_row(rating, cx));
                rows += 1;
            }
            card = card.child(group);
            has_group = true;
        }

        if !players.is_empty() {
            let mut sources = Vec::new();
            for rating in &players {
                push_review_source(&mut sources, review_source_key(rating.id.as_ref()));
            }
            sources.sort_by_key(|source| (heronite_data::reviews::review_provider_order(&source.id, false, vm.review_priority.as_deref()), source.id.clone()));
            let preferred = vm
                .review_priority
                .as_deref()
                .and_then(|provider| sources.iter().find(|source| source.id == provider).map(|source| source.id.as_str()));
            let default = preferred.or_else(|| sources.first().map(|source| source.id.as_str()));
            let active = chosen_source(self.facts.player_review_source.as_deref(), default, &sources).unwrap_or_default();
            let selector = self.review_source_selector("player", &sources, &active, cx);
            let mut group = div().flex().flex_col().child(review_group_header(tr!("Player reviews"), selector));
            let mut rows = 0;
            for rating in players.into_iter().filter(|rating| review_source_key(rating.id.as_ref()) == active) {
                if rows > 0 {
                    group = group.child(review_row_gap());
                }
                group = group.child(self.review_rating_row(rating, cx));
                rows += 1;
            }
            card = card.child(div().when(has_group, |d| d.mt(px(16.)).pt(px(12.)).border_t_1().border_color(theme::ink_a(0.16))).child(group));
            has_group = true;
        }

        let group = self.my_score_component(&vm.key, cx);
        card = card.child(div().when(has_group, |d| d.mt(px(16.)).pt(px(12.)).border_t_1().border_color(theme::ink_a(0.16))).child(group));

        let entries = vec![
            MenuEntry {
                id: "refresh-reviews",
                icon: Icon::Refresh,
                label: tr!("Refresh reviews & scores").into(),
                run: Rc::new({
                    let on_title = on_title.clone();
                    move |window: &mut Window, cx: &mut App| on_title(TitleAction::RefreshReviews, window, cx)
                }),
                separated: false,
            },
            MenuEntry {
                id: "edit-metadata-matches",
                icon: Icon::Tune,
                label: tr!("Choose metadata matches…").into(),
                run: Rc::new({
                    let on_title = on_title.clone();
                    move |window: &mut Window, cx: &mut App| on_title(TitleAction::EditMetadataMatches, window, cx)
                }),
                separated: true,
            },
            MenuEntry {
                id: "update-metadata",
                icon: Icon::Update,
                label: tr!("Update metadata…").into(),
                run: Rc::new({
                    let on_title = on_title.clone();
                    move |window: &mut Window, cx: &mut App| on_title(TitleAction::UpdateMetadata, window, cx)
                }),
                separated: false,
            },
        ];
        let title = super::focus::section_title(TitleMenu::Reviews, tr!("Reviews & scores"), self.facts.titles, entries, on_title);
        Some(
            div()
                .flex()
                .flex_col()
                .child(super::focus::hover_section("focus-reviews", TitleMenu::Reviews, on_title).child(title).child(card)),
        )
    }

    fn review_source_selector(&self, group: &'static str, sources: &[ReviewSource], active: &str, cx: &mut Context<Self>) -> Div {
        let mut selector = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(12.))
            .max_w_full()
            .bg(theme::seg_track());
        for source in sources {
            let selected = source.id == active;
            let id = source.id.clone();
            let is_critic = group == "critic";
            selector = selector.child(
                div()
                    .id(SharedString::from(format!("review-{group}-{}", source.id)))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(2.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme::seg_active()).text_color(theme::text_bright()))
                    .when(!selected, |d| d.text_color(Hsla::from(theme::seg_text())).hover(|s| s.text_color(theme::text_bright())))
                    .text_size(px(12.))
                    .font_weight(theme::W_REGULAR)
                    .child(icon(source.icon, px(14.), theme::ink_a(if selected { 0.86 } else { 0.58 })))
                    .child(source.label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_critic {
                            this.facts.critic_review_source = Some(id.clone());
                        } else {
                            this.facts.player_review_source = Some(id.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        selector
    }

    fn review_rating_row(&self, rating: &super::vm::CommunityRatingVm, cx: &mut Context<Self>) -> Div {
        let title = score_name(&rating.id, rating.score, rating.score_label.as_ref().map(|label| label.as_ref()));
        // The sidebar can show both Steam periods together.
        let title: SharedString = if rating.id.as_ref() == heronite_data::reviews::STEAM_REVIEWS_ALL_TIME {
            format!("{} - {title}", tr!("All time")).into()
        } else {
            title
        };
        let mut secondary = div().flex().flex_wrap().items_center().gap(px(6.));
        let mut has_secondary = false;
        if let Some(detail) = &rating.detail {
            secondary = secondary.child(div().text_size(px(12.)).text_color(theme::ink_a(0.62)).child(detail.clone()));
            has_secondary = true;
        }
        if let Some(target) = &rating.review_target {
            if has_secondary {
                secondary = secondary.child(div().text_size(px(12.)).text_color(theme::ink_a(0.45)).child("·"));
            }
            secondary = secondary.child(review_link(tr!("View reviews"), target.clone(), format!("reviews-{}", rating.id), cx));
        }
        let info = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(provider_icon(&rating.id), px(15.), theme::ink_a(0.72)))
                    .child(div().min_w_0().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::ink_a(0.94)).child(title)),
            )
            .child(secondary);
        let row = div().flex().items_center().gap(px(12.)).child(info);
        if rating.score.is_some() {
            row.child(score_badge(rating.score, rating.percentage, rating.score_scale))
        } else {
            row
        }
    }

    fn my_score_component(&self, key: &SharedString, cx: &mut Context<Self>) -> Div {
        let record = self.facts.my_score(key);
        let score = record.map(|record| record.score).or_else(|| self.facts.rating(key).map(|stars| stars * 2));
        let shown = self.facts.rating_hover.or(score);
        let note = match (record, score) {
            (Some(record), _) => tr!("Rated on {date}", date = score_date_label(record.scored_at)).to_string(),
            (None, Some(_)) => tr!("Date not recorded").to_string(),
            (None, None) => tr!("Hover and click to give a rating").to_string(),
        };
        let badge = match shown {
            Some(value) => {
                let color = score_color(f64::from(value) * 10.);
                let background = score_color_background(f64::from(value) * 10.);
                div()
                    .flex_none()
                    .w(px(SCORE_BADGE_W))
                    .h(px(SCORE_BADGE_H))
                    .rounded(px(7.))
                    .bg(background)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(theme::W_BOLD)
                    .text_size(px(20.))
                    .text_color(color)
                    .child(value.to_string())
            }
            None => div()
                .flex_none()
                .w(px(SCORE_BADGE_W))
                .h(px(SCORE_BADGE_H))
                .rounded(px(7.))
                .bg(theme::ink_a(0.055))
                .border_1()
                .border_color(theme::ink_a(0.18))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::StarBorder, px(22.), theme::ink_a(0.50))),
        };
        let mut segments = div().flex().items_center().gap(px(3.)).w_full().mt(px(10.));
        for n in 1..=10u8 {
            let active = shown.is_some_and(|score| n <= score);
            let color = score_color(f64::from(n) * 10.);
            let key = key.clone();
            segments = segments.child(
                div()
                    .id(SharedString::from(format!("my-score-{key}-{n}")))
                    .flex_1()
                    .h(px(12.))
                    .rounded(px(4.))
                    .bg(if active { color } else { Rgba { a: 0.38, ..color } })
                    .cursor_pointer()
                    .hover(|style| style.bg(color))
                    .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                        if *hovering {
                            this.facts.rating_hover = Some(n);
                        } else if this.facts.rating_hover == Some(n) {
                            this.facts.rating_hover = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_my_score(&key, n, cx))),
            );
        }
        let title: SharedString = match score {
            Some(value) => format!(
                "{} · {}",
                tr!("My score"),
                heronite_data::reviews::ScoreBand::from_score(f64::from(value) * 10.).label()
            )
            .into(),
            None => tr!("My score").into(),
        };
        let info = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(Icon::Star, px(15.), theme::ink_a(0.72)))
                    .child(div().min_w_0().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::ink_a(0.94)).child(title)),
            )
            .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::ink_a(0.62)).child(note));
        div()
            .flex()
            .flex_col()
            .child(div().flex().items_center().gap(px(12.)).child(info).child(badge))
            .child(segments)
    }

    /// Library, last save backup and Linux compatibility.
    pub(super) fn facts_card(&self, vm: &FocusVm, cx: &mut Context<Self>) -> Div {
        let mut rows: Vec<AnyElement> = Vec::new();
        if vm.age_shown {
            rows.push(self.age_row(vm.age.as_ref(), cx));
        }
        // Filters the collection by the store the game comes from.
        let key = vm.key.clone();
        rows.push(
            clickable(fact_row(tr!("Library"), div().child(vm.library.clone())), "focus-library")
                .on_click(cx.listener(move |this, _, _, cx| this.filter_by_store_of(&key, cx)))
                .into_any_element(),
        );
        if let Some(text) = self.mods_counts_text(&vm.key, cx).filter(|_| !crate::console::active()) {
            let key = vm.key.clone();
            rows.push(
                clickable(fact_row(tr!("Mods"), div().child(text)), "focus-mods")
                    .on_click(cx.listener(move |this, _, window, cx| this.open_mods(&key, window, cx)))
                    .into_any_element(),
            );
        }
        match &self.facts.backup {
            Some(Backup::At(at)) => {
                let (text, color) = backup_age(*at);
                rows.push(self.backup_row(&vm.key, div().text_color(theme::readable(color)).child(text), cx));
            }
            Some(Backup::Never) => {
                rows.push(self.backup_row(&vm.key, div().text_color(theme::ink_a(0.66)).child(tr!("Never")), cx));
            }
            Some(Backup::Off) | None => {}
        }
        if let Some(linux) = self.facts.linux.as_ref().filter(|l| !l.is_empty()) {
            let mut value = linux_value(linux);
            if linux.steam_app_id.is_some() {
                value = value.child(icon(Icon::OpenInNew, px(13.), theme::ink_a(0.4)));
            }
            let row = fact_row(tr!("On Linux"), value);
            rows.push(match linux.steam_app_id.clone() {
                // ProtonDB page of the game.
                Some(id) => clickable(row, "focus-linux")
                    .on_click(cx.listener(move |this, _, _, cx| this.open_protondb(&id, cx)))
                    .into_any_element(),
                None => row.into_any_element(),
            });
        }
        let mut card = panel(true).when(!super::focus::bare_panels(), |d| d.pt(px(6.)).pb(px(6.)));
        let n = rows.len();
        for (i, r) in rows.into_iter().enumerate() {
            card = card.child(div().when(i + 1 < n, |d| d.border_b_1().border_color(theme::ink_a(0.08))).child(r));
        }
        card
    }

    /// "Save backup": clicking it backs the saves up now.
    fn backup_row(&self, key: &SharedString, value: Div, cx: &mut Context<Self>) -> AnyElement {
        let key = key.clone();
        clickable(fact_row(tr!("Save backup"), value), "focus-backup")
            .on_click(cx.listener(move |this, _, _, cx| this.open_ludusavi_backup(&key, cx)))
            .into_any_element()
    }
}

fn activity_number_tile(label: &'static str, value: SharedString) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(3.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(12.))
        .bg(theme::ink_a(0.05))
        .border_1()
        .border_color(theme::ink_a(0.08))
        .child(div().truncate().text_size(px(11.5)).text_color(theme::ink_a(0.66)).child(label))
        .child(
            div()
                .truncate()
                .font_family(theme::font_heading())
                .font_weight(theme::W_BOLD)
                .text_size(px(15.))
                .text_color(theme::text_bright())
                .child(value),
        )
}

pub(super) fn fact_row(label: impl Into<SharedString>, value: Div) -> Div {
    let label = label.into();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .py(px(7.))
        .text_size(px(13.))
        .child(div().flex_none().text_color(theme::ink_a(0.66)).child(label))
        .child(value.min_w_0().truncate().text_color(theme::ink_a(0.94)))
}

#[derive(Clone)]
struct ReviewSource {
    id: String,
    label: SharedString,
    icon: Icon,
}

fn push_review_source(sources: &mut Vec<ReviewSource>, id: String) {
    if sources.iter().any(|source| source.id == id) {
        return;
    }
    sources.push(ReviewSource { label: review_source_name(&id).into(), icon: provider_icon(&id), id });
}

fn chosen_source(current: Option<&str>, default: Option<&str>, sources: &[ReviewSource]) -> Option<String> {
    current
        .filter(|id| sources.iter().any(|source| source.id == *id))
        .or_else(|| default.filter(|id| sources.iter().any(|source| source.id == *id)))
        .or_else(|| sources.first().map(|source| source.id.as_str()))
        .map(str::to_owned)
}

fn review_source_key(id: &str) -> String {
    id.split('.').next().unwrap_or(id).to_ascii_lowercase()
}

fn review_source_name(source: &str) -> String {
    match source {
        "metacritic" => tr!("Metacritic").to_string(),
        "igdb" => "IGDB".into(),
        "steam" => tr!("Steam").to_string(),
        "gog" => "GOG".into(),
        "epic" => tr!("Epic").to_string(),
        "gamedb" => "GameDB".into(),
        "playnite" => "Playnite".into(),
        "launchbox" => "LaunchBox".into(),
        other => other
            .split(['.', '_', '-', ' '])
            .filter(|word| !word.is_empty())
            .map(|word| {
                let mut chars = word.chars();
                chars.next().map(|first| first.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn score_badge(score: Option<f64>, percentage: bool, scale: Option<f64>) -> Div {
    let mut badge = div()
        .flex_none()
        .w(px(SCORE_BADGE_W))
        .h(px(SCORE_BADGE_H))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .font_weight(theme::W_BOLD)
        .text_size(px(20.));
    match score {
        Some(score) => {
            let color = score_color(score);
            let background = score_color_background(score);
            badge = badge.bg(background).text_color(color);
            let label = heronite_data::reviews::score_text(score, percentage, scale);
            badge = badge.when(label.len() >= 4, |d| d.text_size(px(16.))).child(label);
        }
        None => {
            badge = badge.border_1().border_color(theme::ink_a(0.35)).text_color(theme::ink_a(0.65)).child(tr!("TBD"));
        }
    }
    badge
}

fn score_date_label(date: chrono::NaiveDate) -> String {
    let day = date.format("%-d %B").to_string();
    let year = date.format("%Y").to_string();
    if year == chrono::Local::now().format("%Y").to_string() { day } else { format!("{day} {year}") }
}

fn review_group_header(title: impl Into<SharedString>, selector: Div) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .mb(px(16.))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(theme::W_BOLD)
                .text_color(theme::ink_a(0.94))
                .child(title.into()),
        )
        .child(selector)
}

/// Even spacing between variants from the same review source.
fn review_row_gap() -> Div {
    div().h(px(16.))
}

fn review_link(
    label: impl Into<SharedString>,
    target: super::vm::ReviewTarget,
    id: String,
    cx: &mut Context<CollectionView>,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(theme::accent())
        .hover(|style| style.text_color(theme::accent_overlay()))
        .child(label.into())
        .child(icon(Icon::OpenInNew, px(12.), theme::accent()))
        .on_click(cx.listener(move |this, _, _, cx| match &target {
            super::vm::ReviewTarget::Url(url) => this.open_url(url.to_string(), cx),
            super::vm::ReviewTarget::GogProduct(id) => this.open_gog_reviews(id.to_string(), cx),
        }))
}

/// A facts row that does something on click: pointer and a faint highlight
/// that reaches a little past the text.
fn clickable(row: Div, id: &'static str) -> Stateful<Div> {
    row.id(id).mx(px(-8.)).px(px(8.)).rounded(px(7.)).cursor_pointer().hover(|s| s.bg(theme::ink_a(0.06)))
}

/// Critic score colour: green from 75, amber from 50, red below.
pub(super) fn score_color(score: f64) -> Rgba {
    match score {
        s if s >= 75. => rgb(0x3ecf8e),
        s if s >= 50. => rgb(0xf0a202),
        _ => rgb(0xe5534b),
    }
}

pub(super) fn score_color_background(score: f64) -> Rgba {
    match score {
        s if s >= 75. => rgb(0x17392f),
        s if s >= 50. => rgb(0x3d321a),
        _ => rgb(0x402423),
    }
}

/// "Today", "Yesterday", "3 days ago"...; green within a week, amber after a month.
fn backup_age(at: SystemTime) -> (String, Hsla) {
    let at: chrono::DateTime<chrono::Local> = at.into();
    let days = (chrono::Local::now().date_naive() - at.date_naive()).num_days().max(0);
    let text = super::data::days_ago(days);
    let color = match days {
        0..=7 => rgb(0x3ecf8e).into(),
        8..=30 => theme::ink_a(0.94),
        _ => rgb(0xf0a202).into(),
    };
    (text, color)
}

/// ProtonDB tier (or "Native") with its colour dot, then the anti-cheat state.
fn linux_value(l: &Linux) -> Div {
    let mut d = div().flex().items_center().justify_end().gap(px(6.));
    let tier = if l.native { Some("native") } else { l.tier.as_deref() };
    if let Some(t) = tier {
        let color = match t {
            "native" => rgb(0x3ecf8e),
            "platinum" => rgb(0xb4c7dc),
            "gold" => rgb(0xcfb53b),
            "silver" => rgb(0xa6a6a6),
            "bronze" => rgb(0xcd7f32),
            "borked" => rgb(0xe5534b),
            _ => rgb(0x9aa0a6),
        };
        let mut name = t.to_string();
        if t == "native" {
            name = tr!("Native").to_string();
        } else if let Some(first) = name.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        d = d.child(div().size(px(7.)).flex_none().rounded_full().bg(color)).child(name);
    }
    if let Some(ac) = &l.anticheat {
        let names: Vec<String> = ac.anticheats.iter().map(|a| heronite_data::anticheat::short_name(a)).collect();
        let names = if names.is_empty() { tr!("Anti-cheat").to_string() } else { names.join("/") };
        let (state, color): (String, Hsla) = match ac.status.as_str() {
            "Supported" | "Running" => (tr!("{names} ok", names), rgb(0x3ecf8e).into()),
            "Broken" | "Denied" => (tr!("{names} broken", names), rgb(0xe5534b).into()),
            "Planned" => (tr!("{names} planned", names), theme::ink_a(0.7)),
            other => (format!("{names} {}", other.to_lowercase()), theme::ink_a(0.7)),
        };
        if tier.is_some() {
            d = d.child(div().text_color(theme::ink_a(0.4)).child("·"));
        }
        d = d.child(div().text_color(theme::readable(color)).child(state));
    }
    d
}
