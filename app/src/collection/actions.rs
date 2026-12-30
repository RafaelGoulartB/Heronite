use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::custom_fields::{self, CustomFields};
use heronite_data::organize::{GroupBy, SMART_SECTION};
use heronite_data::{smart_groups, FacetKind};
use heronite_i18n::tr;
use heronite_launch::LaunchEvent;

use super::grid::Opening;
use super::vm::{self, GroupVm, ListItem};
use super::{data, CollectionView, ToastAction};
use crate::dialogs::custom_fields::{CustomFieldsDialog, OfGame};
use crate::services::launch_blocker::{launch_blocker, Blocker};

impl CollectionView {
    pub(super) fn dialog_ctx(&self) -> Option<crate::dialogs::DialogCtx> {
        Some(crate::dialogs::DialogCtx {
            data_paths: self.data_paths.clone(),
            app: self.app_paths.clone(),
            lib: self.lib.clone()?,
            host_focus: self.focus_handle.clone(),
        })
    }

    pub(crate) fn open_cloud_prompt(&mut self, prompt: crate::services::cloud_saves::Prompt, window: &mut Window, cx: &mut Context<Self>) {
        // A tray launch must never wait for input in an invisible window.
        if !window.is_visible() || self.cloud_prompt().is_some() {
            return;
        }
        let title =
            prompt.title.clone().or_else(|| self.runtime.session_info(&prompt.app).map(|s| s.title)).unwrap_or_else(|| prompt.app.clone());
        let view = cx.new(|_| crate::dialogs::cloud_saves::CloudDialog::new(prompt, title));
        self.open_over(view, window, cx);
        window.focus(&self.focus_handle, cx);
    }

    pub(super) fn cloud_prompt(&self) -> Option<Entity<crate::dialogs::cloud_saves::CloudDialog>> {
        self.dialog.clone()?.downcast().ok()
    }

    pub(crate) fn dismiss_cloud_prompt(&mut self, id: &std::sync::Arc<()>, cx: &mut Context<Self>) {
        if self.cloud_prompt().is_some_and(|d| std::sync::Arc::ptr_eq(id, &d.read(cx).prompt.id)) {
            self.dialog = None;
            self.dialog_sub = None;
            self.dialog_hook = None;
            cx.notify();
        }
    }

    /// Hosts `view` as the open dialog and reacts to its events.
    pub(super) fn open_dialog<V>(&mut self, view: Entity<V>, cx: &mut Context<Self>)
    where
        V: Render + EventEmitter<crate::dialogs::DialogEvent>,
    {
        use crate::dialogs::DialogEvent;
        self.open_menu = None;
        self.context_menu = None;
        self.dialog_sub = Some(cx.subscribe(&view, |this, _, ev: &DialogEvent, cx| {
            match ev {
                DialogEvent::Close => {
                    this.dialog = None;
                    this.dialog_sub = None;
                }
                DialogEvent::Changed => {
                    this.facts.forget();
                    this.reload(cx);
                }
                DialogEvent::ChangedAndClose => {
                    this.dialog = None;
                    this.dialog_sub = None;
                    this.facts.forget();
                    this.reload(cx);
                }
            }
            cx.notify();
        }));
        let view: AnyView = view.into();
        self.dialog_hook = crate::console::registry::hook_for(&view);
        self.dialog = Some(view);
        cx.notify();
    }

    pub(super) fn native_statuses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ctx) = self.dialog_ctx() else { return };
        let view = cx.new(|cx| crate::dialogs::manage_statuses::ManageStatusesDialog::new(ctx, window, cx));
        self.open_dialog(view, cx);
    }

    pub(super) fn debug_manage_statuses(&mut self, spec: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ctx) = self.dialog_ctx() else { return };
        let (mode, status_id) = match spec.split_once(':') {
            Some((m, id)) => (m, (!id.is_empty()).then_some(id)),
            None => (spec, None),
        };
        let custom = mode == "custom";
        let open_picker = matches!(mode, "pick" | "custom");
        let view = cx.new(|cx| {
            let mut dlg = crate::dialogs::manage_statuses::ManageStatusesDialog::new(ctx, window, cx);
            if open_picker {
                dlg.debug_open_picker(status_id, custom, window, cx);
            }
            dlg
        });
        self.open_dialog(view, cx);
    }

    /// The user's own fields; from the page of `game`, with its values.
    pub(super) fn open_custom_fields(&mut self, game: Option<OfGame>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.context_menu = None;
        let Some(ctx) = self.dialog_ctx() else { return };
        let view = cx.new(|cx| CustomFieldsDialog::new(ctx, game, window, cx));
        self.open_dialog(view, cx);
    }

    /// The custom fields removed since the library was loaded last (`before`)
    /// leave the table, filters, saved views, smart categories and hidden rows.
    pub(super) fn forget_removed_fields(&mut self, before: &CustomFields, now: &CustomFields) {
        let removed = now.removed_since(before);
        if removed.is_empty() {
            return;
        }
        let gone = |filter: &str| removed.iter().any(|id| custom_fields::is_filter_of(filter, id));
        let mut changed = self.ui.forget_facet_values(FacetKind::Custom, &gone);
        for id in &removed {
            changed |= self.ui.detail_rows_hidden.remove(&vm::custom_row_key(id));
            changed |= self.ui.forget_column(id);
        }
        if changed {
            self.save_ui();
        }
        let mut groups = self.smart_groups.groups.clone();
        if smart_groups::forget_names(&mut groups, smart_groups::Field::Facet(FacetKind::Custom), &gone) {
            match smart_groups::save(&self.data_paths, &groups) {
                Ok(()) => self.smart_groups = smart_groups::SmartGroups::load(&self.data_paths),
                Err(err) => log::warn!("saving the smart categories: {err:#}"),
            }
        }
    }

    pub(super) fn refresh_groups(&mut self) {
        self.group_members.get_mut().clear();
        self.rebuild_list();
    }

    pub(super) fn refresh_search(&mut self) {
        self.rebuild_list();
    }

    fn rebuild_list(&mut self) {
        let Some(lib) = self.lib.clone() else { return };
        self.group_today.set(Some(chrono::Local::now().date_naive()));
        let playing = &self.playing;
        let keep = |g: &heronite_data::CollectionGame| self.keeps_game(g, &lib.statuses);
        let organize = heronite_data::organize::Organize {
            extras: Some(&self.game_extras),
            ratings: self.facts.ratings(),
            categories: Some(&self.categories),
            statuses: &lib.statuses,
        };
        // A card stands for every copy of its game: it plays while any of them does.
        let is_playing = |key: &str| {
            let copies = if self.ui.group_copies { lib.copies_of(key) } else { lib.get(key).into_iter().collect() };
            copies.iter().any(|g| playing.contains_key(&g.app_name))
        };
        let step = |key: &str| lib.get(key).and_then(|g| self.preparing.get(&g.app_name)).map(|s| s.label());
        let smart = if self.ui.group_by == GroupBy::Category { self.smart_sections() } else { Vec::new() };
        let views = self.ext_views.clone();
        let ext_order = views.order(&self.ui);
        let rank = ext_order.as_ref().map(|o| move |g: &heronite_data::CollectionGame| o.rank(&g.key));
        let order = rank.as_ref().map(|rank| heronite_data::collection::RankedOrder { rank, descending: self.ui.sort_descending });
        let mut groups =
            data::build_groups(&lib, &self.wiki, &self.ui, &self.search, &keep, &is_playing, &step, &organize, &smart, order.as_ref());
        if self.ui.group_by == GroupBy::Category {
            // A manual category's header has its colour's dot, a smart one's the sparkle.
            for g in &mut groups {
                if let Some(id) = g.id.strip_prefix(SMART_SECTION) {
                    g.icon = Some(crate::icons::Icon::AutoAwesome);
                    if let Some(s) = self.smart_groups.get(id) {
                        g.color = super::smart_groups::group_colour(s);
                    }
                } else if g.id.as_ref() != "category:" {
                    g.icon = None;
                    g.color = self.manual_colour(&g.name);
                }
            }
        }
        self.group_today.set(None);
        self.set_groups(groups);
        self.refresh_focus();
        self.prune_selection_to_list();
    }

    pub(super) fn keeps_game(&self, g: &heronite_data::CollectionGame, statuses: &[heronite_data::models::CompletionStatus]) -> bool {
        let ui = &self.ui;
        self.in_picked_categories(g)
            && self.ext_filters_keep(g)
            && (!ui.only.updates || self.update_apps.contains(&g.app_name))
            && (ui.statuses.is_empty()
                || ui.statuses.contains(&heronite_data::status::resolve_status_id(g.status_raw.as_deref(), statuses)))
    }

    fn focus_vm_of(&self, lib: &heronite_data::Library, game: &heronite_data::collection::Game) -> super::vm::FocusVm {
        let target = self.copy_to_play(lib, &game.key).unwrap_or(game);
        let mut vm = data::focus_vm(lib, &self.wiki, game, self.playing.contains_key(&target.app_name));
        vm.installed = target.installed;
        vm.system = self.organize().system(game).map(|s| s.to_owned().into());
        vm.emulator = self.game_extras.emulators.get(&game.key).map(|e| e.clone().into());
        vm
    }

    pub(super) fn refresh_focus(&mut self) {
        let (Some(lib), Some(key)) = (self.lib.clone(), self.selected.clone()) else { return };
        if let Some(game) = lib.get(&key) {
            self.focus = Some(self.focus_vm_of(&lib, game));
        }
    }

    /// Picks the interface scale (`None`: the system's) and says which.
    pub(super) fn set_ui_scale(&mut self, percent: Option<f32>, cx: &mut Context<Self>) {
        crate::system::ui_scale::set(percent, &self.app_paths, cx);
        let now = crate::system::ui_scale::percent_of(&crate::theme::appearance()).round();
        let text = match percent {
            Some(_) => tr!("Zoom: {percent}%", percent = now),
            None => tr!("Zoom: {percent}%, the system's", percent = now),
        };
        self.show_toast(text, false, cx);
    }

    pub(super) fn show_toast(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        self.show_toast_for(text, error, std::time::Duration::from_secs(5), cx);
    }

    /// A toast that stays `shown`.
    pub(super) fn show_toast_for(
        &mut self,
        text: impl Into<SharedString>,
        error: bool,
        shown: std::time::Duration,
        cx: &mut Context<Self>,
    ) {
        self.toast_action = None;
        self.toast = Some((text.into(), error));
        self.toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown).await;
            this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// A toast for a batch change, with Undo (`selection.rs`).
    pub(super) fn show_undo_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show_toast(text, false, cx);
        self.toast_action = Some(ToastAction::Undo);
    }

    pub(super) fn refuse_busy_launch(&mut self, game: &heronite_data::CollectionGame, cx: &mut Context<Self>) -> bool {
        let blocker = launch_blocker(cx, game).filter(Blocker::is_busy);
        let Some(text) = blocker.and_then(|b| b.refusal(&game.title)) else { return false };
        self.show_toast(text, true, cx);
        true
    }

    pub(super) fn on_launch_event(&mut self, ev: LaunchEvent, cx: &mut Context<Self>) {
        // Console mode's launch screen and "Session ended" card.
        self.console_launch_event(&ev, cx);
        match ev {
            LaunchEvent::Launching { app_name } => {
                self.preparing.insert(app_name.clone(), super::launch_progress::LaunchStep::starting());
                self.playing.insert(app_name, false);
            }
            LaunchEvent::Preparing { app_name, message, cancellable } => {
                if self.playing.contains_key(&app_name) {
                    self.set_launch_step(app_name, message, cancellable);
                }
            }
            LaunchEvent::Running { app_name, pid } => {
                log::info!("{app_name} running as pid {pid}");
                self.preparing.remove(&app_name);
                self.playing.insert(app_name, true);
            }
            LaunchEvent::Exited { app_name, elapsed, away, exit, stopped, .. } => {
                log::info!("{app_name} exited after {elapsed:?} of play ({away:?} more in the background)");
                self.preparing.remove(&app_name);
                self.playing.remove(&app_name);
                // Ended at once on its own, badly: maybe it could not start.
                let ran = elapsed + away;
                if heronite_launch::failed_launch(exit, stopped, ran).is_some() {
                    self.diagnose_exit(&app_name, crate::diagnosis::Ended { elapsed: ran, exit }, None, cx);
                }
                // Post-game work is `services::session`'s; the library only
                // reloads what changed on disk (playtime, last played, recent).
                self.reload(cx);
            }
            LaunchEvent::Error { app_name, message } => {
                self.preparing.remove(&app_name);
                self.playing.remove(&app_name);
                self.show_toast(message, true, cx);
            }
            // Problems while preparing, and what happens after the game (cloud saves).
            LaunchEvent::Status { message, warning, .. } => self.show_toast(message, warning, cx),
        }
        self.refresh_groups();
        self.sync_mods_running(cx);
        cx.notify();
    }

    pub(super) fn copy_to_play<'a>(&self, lib: &'a heronite_data::Library, key: &str) -> Option<&'a heronite_data::collection::Game> {
        let game = lib.get(key)?;
        if !self.ui.group_copies || lib.copies.get(key).is_none() {
            return Some(game);
        }
        let busy =
            |g: &&heronite_data::collection::Game| self.playing.contains_key(&g.app_name) || self.preparing.contains_key(&g.app_name);
        if let Some(running) = lib.copies_of(key).into_iter().find(busy) {
            return Some(running);
        }
        if game.installed {
            return Some(game);
        }
        lib.launch_copy(key)
    }

    pub(super) fn acting_copy(&self, key: &str) -> Option<heronite_data::collection::Game> {
        let lib = self.lib.as_ref()?;
        self.copy_to_play(lib, key).cloned()
    }

    /// The key of [`Self::acting_copy`]; `key` itself when the game is gone.
    pub(super) fn acting_key(&self, key: &SharedString) -> SharedString {
        self.acting_copy(key).map_or_else(|| key.clone(), |g| g.key.clone().into())
    }

    /// Whether the main button of the game under `key` is hidden
    /// (`action.play`, `action.install`): its shortcuts do nothing then.
    /// Stop, and cancelling a launch that prepares, stay.
    pub(super) fn primary_hidden(&self, key: &str) -> bool {
        if !crate::ui::hidden_parts::any() {
            return false;
        }
        let Some(game) = self.acting_copy(key) else { return false };
        !self.playing.contains_key(&game.app_name)
            && !self.preparing.contains_key(&game.app_name)
            && crate::ui::hidden_parts::primary_hidden(game.installed)
    }

    /// Card play button / focus primary button.
    pub(super) fn primary_action(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.primary_hidden(key) || self.ask_which_version(key, cx) {
            return;
        }
        self.play_copy_now(key, cx);
    }

    pub(super) fn play_copy_now(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.ask_how_to_play(key, cx) || self.play_main(key, cx) {
            return;
        }
        self.play_now(key, cx);
    }

    /// Starts the game its own way (its store, launcher or program), also when
    /// the Play button starts one of its actions instead.
    pub(super) fn play_now(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(lib) = self.lib.clone() else { return };
        let Some(game) = self.copy_to_play(&lib, key).cloned() else { return };
        self.primary_action_on(&game, cx);
    }

    pub(super) fn primary_action_on(&mut self, game: &heronite_data::collection::Game, cx: &mut Context<Self>) {
        let key = game.key.as_str();
        if self.preparing.contains_key(&game.app_name) {
            return self.cancel_launch(&game.app_name, cx);
        }
        if self.playing.contains_key(&game.app_name) {
            // Console mode: Play on a game that runs is its Now Playing (Stop is there).
            if crate::console::active() && self.playing.get(&game.app_name) == Some(&true) && self.show_now_playing(game) {
                return;
            }
            if !self.runtime.stop(&game.app_name) {
                self.runtime.force_clear(&game.app_name);
            }
            return;
        }
        if self.epic_primary(game, cx) {
            return;
        }
        if game.installed && matches!(launch_blocker(cx, game), Some(Blocker::StorageUnavailable(_))) {
            self.epic.pending = Some(super::epic::Request::StorageUnavailable(game.key.clone()));
            cx.notify();
            return;
        }
        if game.installed && self.start_emulated(game, cx) {
            return;
        }
        // A store client installs its games: it opens, on its page for them.
        if !game.installed && game.client().is_some() {
            return self.open_client_of(key, cx);
        }
        // An Xbox game played on the account: the Store installs it.
        if !game.installed && game.is_xbox() {
            let product = game.meta.as_deref().and_then(|m| m.extra.get(heronite_data::xbox::STORE_ID_KEY)).and_then(|v| v.as_str());
            if let Err(e) = crate::services::xbox_library::open_store_page(product) {
                self.show_toast(tr!("Could not open the Microsoft Store: {error}", error = e.to_string()), true, cx);
            }
            return;
        }
        // A store extension's ROM it offers to download: Heronite downloads it in the queue.
        if !game.installed && crate::services::extensions::has_download_plan(game) {
            // Through the Collection's subscription: its toasts show, and the library is read again when it ends.
            self.epic_service(cx).update(cx, |s, cx| s.queue_store_download(game, cx));
            return;
        }
        let result = if game.installed { self.runtime.play(game) } else { self.runtime.install(game) };
        if let Err(err) = result {
            self.report_launch_error(err, cx);
        }
    }

    pub(super) fn toggle_favourite(&mut self, cx: &mut Context<Self>) {
        let (Some(lib), Some(key)) = (self.lib.clone(), self.selected.clone()) else { return };
        if lib.get(&key).is_some() {
            self.toggle_favourite_of(&key, cx);
        }
    }

    pub(super) fn save_ui(&self) {
        if let Err(err) = self.ui.save(&self.app_paths) {
            log::warn!("saving ui state: {err:#}");
        }
    }

    /// Coalesce selection and layout changes without writing during render.
    pub(super) fn schedule_ui_save(&mut self, cx: &mut Context<Self>) {
        if !self.ui_dirty || self.ui_save.is_some() {
            return;
        }
        self.ui_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            this.update(cx, |this, _| {
                this.ui_save = None;
                if std::mem::take(&mut this.ui_dirty) {
                    this.save_ui();
                }
            })
            .ok();
        }));
    }

    pub(super) fn toggle_facet(&mut self, kind: &str, value: &str) {
        if let Some(kind) = FacetKind::parse(kind) {
            self.ui.toggle_facet(kind, value);
            self.save_ui();
            self.refresh_groups();
        }
    }

    pub(super) fn filter_by_store_of(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(g) = self.lib.as_ref().and_then(|l| l.get(key)) else { return };
        let Some(store) = g.facets[FacetKind::Store.index()].first().map(|i| i.value.to_string()) else { return };
        self.ui.facet_filters.store = vec![store];
        self.save_ui();
        self.refresh_groups();
        cx.notify();
    }

    pub(super) fn filter_by_system_of(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(g) = self.lib.as_ref().and_then(|l| l.get(key)) else { return };
        let Some(system) = self.organize().system(g).map(str::to_owned) else { return };
        self.ui.systems = vec![system];
        self.save_ui();
        self.refresh_groups();
        cx.notify();
    }

    fn set_groups(&mut self, groups: Vec<GroupVm>) {
        // The anchor reads the rows of the groups that are about to go.
        let anchor = self.scroll_anchor();
        self.groups = groups;
        self.rebuild_with(anchor);
    }

    pub(super) fn toggle_group_fold(&mut self, gid: &SharedString, cx: &mut Context<Self>) {
        let Some(g) = self.groups.iter_mut().find(|g| g.id == *gid) else { return };
        g.collapsed = self.ui.toggle_group(gid);
        self.save_ui();
        self.rebuild_items();
        cx.notify();
    }

    pub(super) fn has_group_headers(&self) -> bool {
        self.groups.first().is_some_and(|g| g.show_header)
    }

    pub(super) fn fold_groups(&mut self, action: vm::GroupFold, cx: &mut Context<Self>) {
        if action.apply(&mut self.groups, &mut self.ui) {
            self.save_ui();
            self.rebuild_items();
            cx.notify();
        }
    }

    pub(super) fn rebuild_items(&mut self) {
        let anchor = self.scroll_anchor();
        self.rebuild_with(anchor);
    }

    fn scroll_anchor(&self) -> Option<vm::ScrollAnchor> {
        let top = self.list_state.logical_scroll_top();
        // Stay at the top when a value such as the user's rating arrives
        // asynchronously and the provisional first row moves down the table.
        if self.ui.mode == super::CollectionMode::List && top.item_ix == 0 && top.offset_in_item == px(0.) {
            return None;
        }
        vm::scroll_anchor(&self.items, &self.groups, top.item_ix, top.offset_in_item)
    }

    fn rebuild_with(&mut self, anchor: Option<vm::ScrollAnchor>) {
        self.items = vm::build_items(&self.groups, self.columns);
        self.reset_list();
        let place = anchor.and_then(|a| vm::resolve_anchor(&self.items, &self.groups, self.columns, &a));
        if let Some((item_ix, offset_in_item)) = place {
            self.list_state.scroll_to(ListOffset { item_ix, offset_in_item });
        }
    }

    pub(super) fn scroll_list_to_top(&self) {
        self.list_state.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.) });
    }

    /// The row of the list with the selected game's card.
    fn row_of_selected(&self) -> Option<usize> {
        let sel = self.selected.as_ref()?;
        self.items.iter().position(|it| match *it {
            ListItem::Row { group, start } => {
                let g = &self.groups[group];
                g.cards[start..(start + self.columns).min(g.cards.len())].iter().any(|c| c.key == *sel)
            }
            _ => false,
        })
    }

    /// A step of opening the list at the selected game ([`Opening`]), on each
    /// frame until its row is in place: the columns may be new ones, and how
    /// tall a row is shows once one was drawn.
    pub(super) fn open_at_selected(&mut self, window: &mut Window) {
        match std::mem::take(&mut self.grid.opening) {
            Opening::Done => {}
            Opening::Row => {
                let Some(ix) = self.row_of_selected() else { return };
                self.list_state.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.) });
                self.grid.opening = Opening::Room(8);
                window.request_animation_frame();
            }
            Opening::Room(left) => {
                let Some(ix) = self.row_of_selected() else { return };
                if let Some(at) = self.room_above(ix) {
                    self.list_state.scroll_to(at);
                } else if left > 0 {
                    self.grid.opening = Opening::Room(left - 1);
                    window.request_animation_frame();
                }
            }
        }
    }

    pub(super) fn reveal_selected(&mut self) {
        if let Some(ix) = self.row_of_selected() {
            let h = self.visible_list_height();
            if let Some(row) = self.list_state.bounds_for_item(ix).filter(|_| h > 0.) {
                // A cover can be taller than the strip above the expanded
                // panel. Show the top of that row, including its selection.
                if self.ui.mode.uses_drawer() && self.grid.bar_expanded && row.size.height > px(h) {
                    self.list_state.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.) });
                } else {
                    self.list_state.scroll_to_reveal_item(ix);
                }
            } else {
                // Not laid out yet: put the row (and its group header when it
                // is the group's first row) at the top.
                let top = if ix > 0 && matches!(self.items[ix - 1], ListItem::Header { .. }) { ix - 1 } else { ix };
                self.list_state.scroll_to(ListOffset { item_ix: top, offset_in_item: px(0.) });
            }
        }
    }

    pub(super) fn select(&mut self, key: SharedString, persist: bool) {
        let Some(lib) = self.lib.clone() else { return };
        let Some(game) = lib.get(&key) else { return };
        self.focus = Some(self.focus_vm_of(&lib, game));
        if self.selected.as_ref() != Some(&key) {
            self.focus_scroll.set_offset(point(px(0.), px(0.)));
        }
        crate::services::extensions::selection_changed(&key);
        self.selected = Some(key.clone());
        // Off, the drawer stays as it is: closed until a double click opens it.
        if self.ui.grid_open_on_select && (persist || self.ui.mode != super::CollectionMode::List) {
            self.grid.drawer_closed = false;
        }
        if persist {
            self.table.clear_cursor();
            self.ui.focused_game = Some(key.to_string());
            self.ui_dirty = true;
        }
    }
}
