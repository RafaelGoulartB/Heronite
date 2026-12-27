//! The same desktop controls are available to XML buttons and to an
//! approved extension handling a real user gesture. Never dispatch a raw
//! command string from a package.
use gpui_kit::*;
use heronite_ext::desktop::{DesktopView, List, Mode, ViewPatch};
use heronite_i18n::tr;
use heronite_package::desktop_action::DesktopAction as Action;

use super::view_filters::Only;
use super::view_menu::organize::{group_label, sort_label};
use super::CollectionView;
use crate::pages::{settings::Section, Page};
use crate::services::extensions::{self, DesktopRequest};

/// A label supplied by the app follows the interface language.
pub(crate) fn label(action: Action) -> Option<&'static str> {
    Some(match action {
        Action::Navigate(route) => {
            let page = Page::of_route(route);
            if !page.available() || crate::ui::hidden_parts::page_hidden(page) {
                return None;
            }
            page.title()
        }
        Action::Settings(id) => Section::parse(id).filter(|s| s.available())?.label(),
        Action::Sort(sort) => sort_label(sort),
        Action::Group(group) => group_label(group),
        Action::InstallFilter(filter) => super::header::install_label(filter),
        Action::Palette => tr!("Command palette"),
        Action::Shortcuts => tr!("Keyboard shortcuts"),
        Action::Themes => tr!("Themes"),
        Action::Extensions => tr!("Extensions"),
        Action::AddGame => tr!("Add game"),
        Action::ScanFolder => tr!("Add from folder"),
        Action::Categories => tr!("Categories"),
        Action::Statuses => tr!("Status"),
        Action::Fields => tr!("Library fields…"),
        Action::Search => tr!("Search games"),
        Action::ClearSearch => tr!("Clear"),
        Action::Grid => tr!("Grid"),
        Action::List => tr!("List"),
        Action::Focus => tr!("Focus"),
        Action::Rows => tr!("Rows"),
        Action::Covers | Action::GameCovers => tr!("Covers"),
        Action::ToggleDetails => tr!("Details"),
        Action::Reverse => tr!("Sort"),
        Action::Favourites => Only::Favourites.label(),
        Action::Updates => Only::Updates.label(),
        Action::Offline => Only::Offline.label(),
        Action::Reset => tr!("Clear filters"),
        Action::GameActions => tr!("Actions"),
        Action::GameSettings => tr!("Game settings"),
        Action::GameMetadata => tr!("Metadata"),
    })
}

impl CollectionView {
    pub(super) fn sync_desktop_view(&mut self, cx: &mut App) {
        let view = DesktopView::from(&self.ui);
        if self.last_desktop_view != Some(view) {
            self.last_desktop_view = Some(view);
            extensions::view_changed(cx, view);
        }
    }

    pub(super) fn desktop_request(
        &mut self,
        owner: Option<&str>,
        request: DesktopRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if crate::console::active() || self.shots.is_open() || self.page_modal(cx) || self.palette_open() || self.ext_overlay.is_some() {
            return Err("the desktop is busy".into());
        }
        if let DesktopRequest::Run(action) = &request {
            self.check_desktop_action(*action)?;
        }
        if self.dialog.is_some() && !owner.is_some_and(|id| self.release_desktop_dialog(id, cx)) {
            return Err("the desktop is busy".into());
        }
        self.open_menu = None;
        self.context_menu = None;
        match request {
            DesktopRequest::Run(action) => self.dispatch_desktop_action(action, window, cx)?,
            DesktopRequest::SetView(patch) => self.change_view(patch, window, cx),
        }
        self.sync_desktop_view(cx);
        Ok(())
    }

    fn change_view(&mut self, patch: ViewPatch, window: &mut Window, cx: &mut Context<Self>) {
        patch.apply_filters(&mut self.ui);
        if let Some(mode) = patch.mode {
            self.show_mode(mode, cx);
        }
        if let Some(list) = patch.list {
            self.ui.focus_list = list == List::Rows;
        }
        if let Some(text) = patch.search {
            self.search_input.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
            self.search = text;
        }
        if self.ui.only.updates {
            self.update_apps = crate::services::downloads(cx).read(cx).update_apps();
        }
        self.save_ui();
        self.refresh_groups();
        self.grid.reveal = true;
        if self.page != Page::Collection {
            self.navigate(Page::Collection, window, cx);
        }
        cx.notify();
    }

    fn check_desktop_action(&self, action: Action) -> Result<(), String> {
        if action == Action::ToggleDetails && (!self.ui.mode.uses_drawer() || self.focus.is_none() || self.sel.active()) {
            return Err("details need a selected game in grid or list view".into());
        }
        if label(action).is_none() {
            return Err("action unavailable on this desktop".into());
        }
        if action.needs_game() && (self.page != Page::Collection || self.focus.is_none() || self.sel.active()) {
            return Err("no game in focus".into());
        }
        Ok(())
    }

    fn dispatch_desktop_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        match action {
            Action::Navigate(route) => self.navigate(Page::of_route(route), window, cx),
            Action::Settings(id) => {
                if let Some(section) = Section::parse(id) {
                    self.open_settings_section(section, window, cx);
                }
            }
            Action::Palette => self.open_palette(window, cx),
            Action::Shortcuts => self.open_shortcuts(cx),
            Action::Themes => self.open_themes(crate::services::themes::ThemesRequest::Manage, window, cx),
            Action::Extensions => {
                self.open_extensions_manager(crate::dialogs::extensions_manager::ExtensionsModalTab::Installed, window, cx)
            }
            Action::AddGame => {
                self.native_add_game(window, cx);
            }
            Action::ScanFolder => {
                self.native_scan_folder(window, cx);
            }
            Action::Categories => self.native_categories(window, cx),
            Action::Statuses => self.native_statuses(window, cx),
            Action::Fields => self.native_fields(None, window, cx),
            Action::GameActions | Action::GameSettings | Action::GameMetadata | Action::GameCovers => {
                let key = self.focus.as_ref().ok_or("no game in focus")?.key.clone();
                match action {
                    Action::GameActions => self.open_palette_on_game(&key, window, cx),
                    Action::GameSettings => self.open_game_settings(window, cx),
                    Action::GameMetadata => self.open_metadata_for(&key, window, cx),
                    Action::GameCovers => self.open_covers_for(&key, window, cx),
                    _ => unreachable!(),
                }
            }
            _ => {
                if self.page != Page::Collection {
                    self.navigate(Page::Collection, window, cx);
                }
                match action {
                    Action::Search => self.focus_search(None, window, cx),
                    Action::ClearSearch => self.focus_search(Some(""), window, cx),
                    Action::Grid => self.set_mode(Mode::Grid, cx),
                    Action::List => self.set_mode(Mode::List, cx),
                    Action::Focus => self.set_mode(Mode::Focus, cx),
                    Action::Rows | Action::Covers => {
                        self.set_mode(Mode::Focus, cx);
                        self.set_focus_list(action == Action::Rows, cx);
                    }
                    Action::ToggleDetails => {
                        if self.drawer_is_bar() {
                            self.grid.bar_expanded = self.grid.drawer_closed || !self.grid.bar_expanded;
                            self.grid.drawer_closed = false;
                        } else {
                            self.grid.drawer_closed = !self.grid.drawer_closed;
                        }
                        cx.notify();
                    }
                    Action::Reverse => self.toggle_sort_direction(cx),
                    Action::Sort(sort) => self.set_sort(sort, cx),
                    Action::Group(group) => self.set_group_by(group, cx),
                    Action::InstallFilter(filter) => self.set_install_filter(filter, cx),
                    Action::Favourites | Action::Updates | Action::Offline => {
                        let only = match action {
                            Action::Favourites => Only::Favourites,
                            Action::Updates => Only::Updates,
                            _ => Only::Offline,
                        };
                        self.set_only(only, !self.only_on(only), cx);
                    }
                    Action::Reset => self.reset_view_filters(cx),
                    _ => unreachable!(),
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Section;

    #[test]
    fn the_settings_actions_match_the_apps_pages() {
        let sections = heronite_package::desktop_action::SETTINGS
            .iter()
            .map(|id| Section::parse(id).unwrap())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(sections, Section::ALL.into_iter().collect());
    }
}
