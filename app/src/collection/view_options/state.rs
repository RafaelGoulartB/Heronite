//! Everything the menu changes, as one value: what "Hold to compare" shows
//! again, and what a reset and its Undo put in place.

use std::sync::Arc;

use gpui_kit::*;
use heronite_data::appearance::{Appearance, ExtSections, Sections};
use heronite_data::models::BackgroundSettings;
use heronite_data::settings::{self, CoverAspect, EffectiveSettings, PartialBackground, StoreMediaKinds};
use heronite_data::ui_state::{CollectionMode, DrawerMode, FocusCoverSize, GridAlign, GridArt, GridGap, GridLabel, UiState};
use heronite_i18n::tr;

use super::{Held, LookTab};
use crate::collection::stage::Scrim;
use crate::collection::{CollectionView, ToastAction};
use crate::theme;

#[derive(Clone, PartialEq)]
pub(in crate::collection) struct LookState {
    look: Appearance,
    ext: Arc<ExtSections>,
    stage: bool,
    blur: f32,
    saturation: f32,
    scrim: Scrim,
    shape: CoverAspect,
    grey: bool,
    media: (StoreMediaKinds, bool),
    group_copies: bool,
    list_icons: bool,
    focus_list: bool,
    focus_cover_size: FocusCoverSize,
    grid_cover_w: f32,
    grid_label: GridLabel,
    grid_columns: Option<u8>,
    grid_gap: GridGap,
    grid_align: GridAlign,
    grid_art: GridArt,
    grid_drawer_mode: Option<DrawerMode>,
    grid_open_on_select: bool,
}

impl LookState {
    /// `tab`'s choices back to their defaults; "Layout" only for the view on
    /// screen.
    fn reset(&mut self, tab: LookTab, mode: CollectionMode) {
        let (a, d, ui) = (&mut self.look, Appearance::DEFAULT, UiState::default());
        match tab {
            LookTab::Layout => {
                if mode == CollectionMode::Grid {
                    self.grid_cover_w = ui.grid_cover_w;
                    self.grid_label = ui.grid_label;
                    self.grid_columns = ui.grid_columns;
                    self.grid_gap = ui.grid_gap;
                    self.grid_align = ui.grid_align;
                }
                if mode.uses_drawer() {
                    self.grid_art = ui.grid_art;
                    self.grid_drawer_mode = ui.grid_drawer_mode;
                    self.grid_open_on_select = ui.grid_open_on_select;
                } else {
                    self.focus_list = ui.focus_list;
                    self.focus_cover_size = ui.focus_cover_size;
                }
                self.group_copies = ui.group_copies;
                a.density = d.density;
                if mode == CollectionMode::List {
                    self.list_icons = ui.list_icons;
                    a.list_row_height = d.list_row_height;
                } else {
                    a.cover_label = d.cover_label;
                }
            }
            LookTab::Sections => {
                (a.sections, a.dlc_view) = (Sections::DEFAULT, d.dlc_view);
                self.ext = Arc::new(self.ext.reset());
                self.media = Default::default();
            }
            LookTab::Background => {
                let bg = BackgroundSettings::default();
                self.stage = bg.enabled;
                self.blur = bg.blur.get() as f32;
                self.saturation = bg.saturation.get() as f32 / 100.;
                self.scrim = Scrim { dim: bg.dimming.get() as f32 / 100., scrim: bg.scrim.get() as f32 / 100. };
                (a.background, a.collection_opacity) = (d.background, d.collection_opacity);
                a.background_slideshow = d.background_slideshow;
            }
            LookTab::Covers => {
                self.shape = CoverAspect::default();
                self.grey = false;
                (a.cover_corners, a.cover_fit, a.cover_hover) = (d.cover_corners, d.cover_fit, d.cover_hover);
                (a.cover_badges, a.cover_stores) = (d.cover_badges, d.cover_stores);
                (a.cover_categories, a.category_style) = (d.cover_categories, d.category_style);
            }
            LookTab::Colour => {
                (a.theme, a.accent, a.accent_own) = (d.theme, d.accent, d.accent_own);
                (a.interface_mode, a.interface_opacity, a.interface_blur) = (d.interface_mode, d.interface_opacity, d.interface_blur);
                (a.solid_tint, a.solid_tint_light, a.solid_desktop) = (d.solid_tint, d.solid_tint_light, d.solid_desktop);
                (a.solid_own, a.solid_own_light) = (d.solid_own, d.solid_own_light);
            }
        }
    }
}

/// The settings saved since the library was loaded.
#[derive(Default)]
pub(super) struct Saved {
    last: Option<Box<EffectiveSettings>>,
    /// A save failed, or showed more than another look of the background: the
    /// screen may no longer match what the library was loaded with.
    beyond_background: bool,
}

impl Saved {
    fn note(&mut self, saved: anyhow::Result<EffectiveSettings>, loaded: Option<&EffectiveSettings>) {
        match saved {
            Ok(s) => {
                self.beyond_background |= !loaded.is_some_and(|l| l.same_but_background(&s));
                self.last = Some(Box::new(s));
            }
            Err(err) => {
                self.beyond_background = true;
                log::warn!("saving the Collection's settings: {err:#}");
            }
        }
    }
}

impl CollectionView {
    pub(super) fn look_state(&self) -> LookState {
        LookState {
            look: theme::appearance(),
            ext: theme::ext_sections(),
            stage: self.stage_enabled,
            blur: self.blur_px,
            saturation: self.saturation,
            scrim: self.scrim,
            shape: self.card_shape,
            grey: self.settings_now().is_some_and(|s| s.grey_uninstalled_games),
            media: self.store_media_look(),
            group_copies: self.ui.group_copies,
            list_icons: self.ui.list_icons,
            focus_list: self.ui.focus_list,
            focus_cover_size: self.ui.focus_cover_size,
            grid_cover_w: self.ui.grid_cover_w,
            grid_label: self.ui.grid_label,
            grid_columns: self.ui.grid_columns,
            grid_gap: self.ui.grid_gap,
            grid_align: self.ui.grid_align,
            grid_art: self.ui.grid_art,
            grid_drawer_mode: self.ui.grid_drawer_mode,
            grid_open_on_select: self.ui.grid_open_on_select,
        }
    }

    /// Puts `s` on screen, and in the files when `save`. Without it the store
    /// media stay as they are: they are picked when the library loads.
    pub(super) fn put_look_state(&mut self, s: &LookState, save: bool, cx: &mut Context<Self>) {
        let before = self.look_state();
        if before.look.sections != s.look.sections || before.ext != s.ext {
            self.view_look.epoch += 1;
            theme::set_ext_sections((*s.ext).clone());
            if save {
                self.save_ext_sections(cx);
            }
        }
        // The zoom has its own keys, which work while the menu is open.
        let look = Appearance { interface_scale: before.look.interface_scale, ..s.look };
        self.apply_look(|a| *a = look, save, cx);
        self.stage_enabled = s.stage;
        (self.blur_px, self.saturation, self.scrim) = (s.blur, s.saturation, s.scrim);
        self.rolloff = heronite_images::backdrop_rolloff(self.scrim.dim);
        if before.shape != s.shape {
            if save {
                self.save_card_shape(s.shape, cx);
            } else {
                self.set_card_shape(s.shape);
            }
        }
        let ui = &mut self.ui;
        (ui.group_copies, ui.focus_list, ui.focus_cover_size) = (s.group_copies, s.focus_list, s.focus_cover_size);
        (ui.grid_cover_w, ui.grid_label, ui.grid_columns) = (s.grid_cover_w, s.grid_label, s.grid_columns);
        (ui.grid_gap, ui.grid_align, ui.grid_drawer_mode) = (s.grid_gap, s.grid_align, s.grid_drawer_mode);
        ui.list_icons = s.list_icons;
        ui.grid_art = s.grid_art;
        if before.grid_open_on_select != s.grid_open_on_select {
            self.set_open_on_select(s.grid_open_on_select);
        }
        if before.group_copies != s.group_copies {
            self.refresh_groups();
        }
        if save {
            self.save_ui();
            self.save_background(cx);
            if before.grey != s.grey {
                self.save_grey(s.grey);
            }
            if before.media != s.media {
                self.save_store_media(s.media.0, s.media.1, cx);
            }
        } else {
            self.show_grey(s.grey);
        }
        self.relayout_cards(cx);
    }

    /// The menu changed something since it was opened.
    pub(super) fn can_compare(&self) -> bool {
        self.view_look.comparing.is_some() || self.view_look.base.as_ref().is_some_and(|b| *b != self.look_state())
    }

    /// Shows the look the menu was opened with, until [`Self::end_compare`].
    pub(super) fn compare(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.view_look.base.clone().filter(|_| self.view_look.comparing.is_none()) else { return };
        self.view_look.comparing = Some(self.look_state());
        self.view_look.held = Some(Held::Compare);
        self.put_look_state(&base, false, cx);
    }

    pub(super) fn end_compare(&mut self, cx: &mut Context<Self>) {
        if let Some(mine) = self.view_look.comparing.take() {
            self.view_look.held = None;
            self.put_look_state(&mine, false, cx);
        }
    }

    /// The look with `tabs` at their defaults.
    pub(super) fn reset_state(&self, tabs: &[LookTab]) -> LookState {
        let mut s = self.look_state();
        for tab in tabs {
            s.reset(*tab, self.ui.mode);
        }
        s
    }

    pub(super) fn reset_look(&mut self, tabs: &[LookTab], cx: &mut Context<Self>) {
        let before = self.look_state();
        self.put_look_state(&self.reset_state(tabs), true, cx);
        let text = match tabs {
            [tab] => tr!("{tab}: back to the defaults", tab = tab.name()),
            _ => tr!("View options: back to the defaults").to_owned(),
        };
        self.show_toast(text, false, cx);
        self.toast_action = Some(ToastAction::UndoLook(Box::new(before)));
    }

    pub(in crate::collection) fn undo_look(&mut self, before: &LookState, cx: &mut Context<Self>) {
        self.put_look_state(before, true, cx);
    }

    /// The settings as saved last: the library keeps the ones it was loaded with.
    pub(in crate::collection) fn settings_now(&self) -> Option<&EffectiveSettings> {
        self.view_look.saved.last.as_deref().or_else(|| self.lib.as_ref().map(|l| &l.settings))
    }

    pub(in crate::collection) fn settings_saved(&mut self, saved: anyhow::Result<EffectiveSettings>) {
        self.view_look.saved.note(saved, self.lib.as_ref().map(|l| &l.settings));
    }

    /// The library was loaded again, with the settings of now.
    pub(in crate::collection) fn settings_loaded(&mut self) {
        self.view_look.saved = Saved::default();
    }

    /// See [`Saved::beyond_background`].
    pub(in crate::collection) fn saved_beyond_background(&self) -> bool {
        self.view_look.saved.beyond_background
    }

    fn save_background(&self, cx: &mut Context<Self>) {
        let all = PartialBackground {
            enabled: Some(self.stage_enabled),
            blur: Some(self.blur_px as f64),
            dimming: Some((self.scrim.dim * 100.) as f64),
            saturation: Some((self.saturation * 100.) as f64),
            scrim: Some((self.scrim.scrim * 100.) as f64),
        };
        self.save_background_patch(all, cx);
    }

    /// Shows the picture behind the Collection or not, and saves only that.
    pub(super) fn enable_background(&mut self, on: bool, cx: &mut Context<Self>) {
        self.stage_enabled = on;
        self.save_background_patch(PartialBackground { enabled: Some(on), ..Default::default() }, cx);
    }

    pub(super) fn save_background_patch(&self, patch: PartialBackground, cx: &mut Context<Self>) {
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { settings::save_ui(&paths, None, Some(&patch)) }).await;
            this.update(cx, |this, _| this.settings_saved(saved)).ok();
        })
        .detach();
    }

    pub(in crate::collection) fn set_look(&mut self, edit: impl FnOnce(&mut Appearance), cx: &mut Context<Self>) {
        self.apply_look(edit, true, cx);
    }

    /// [`Self::set_look`], saved only when `save` (a slider saves when let go).
    pub(super) fn apply_look(&mut self, edit: impl FnOnce(&mut Appearance), save: bool, cx: &mut Context<Self>) {
        let mut look = theme::appearance();
        edit(&mut look);
        theme::set_appearance(look);
        // Achievements may have been switched: running games' live checks follow.
        crate::services::achievements::get(cx).update(cx, |s, cx| s.sync_live(cx));
        if save {
            let look = theme::appearance();
            let app = self.app_paths.clone();
            cx.background_spawn(async move {
                if let Err(err) = look.save(&app) {
                    log::warn!("saving appearance.json: {err:#}");
                }
            })
            .detach();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use heronite_data::appearance::{Accent, Appearance, BackgroundSource, Corners, InterfaceMode, Section, Sections};
    use heronite_data::models::BackgroundSettings;
    use heronite_data::settings::CoverAspect;
    use heronite_data::ui_state::{CollectionMode, DrawerMode, GridAlign, UiState};

    use super::super::sliders::LookField;
    use super::{LookState, LookTab, Saved, Scrim};

    /// Grey covers switched on here, then off again by another process that
    /// also changes the background: the files say "only the background".
    #[test]
    fn a_setting_changed_here_and_back_outside_is_not_only_the_background() {
        use heronite_data::settings::{save_grey_uninstalled, save_ui, PartialBackground};
        let dir = tempfile::tempdir().unwrap();
        let paths = heronite_data::DataPaths::at(dir.path());
        let lib = heronite_data::Library::load(&paths).unwrap();
        let dim = |v| PartialBackground { dimming: Some(v), ..Default::default() };

        let mut saved = Saved::default();
        saved.note(save_ui(&paths, None, Some(&dim(30.))), Some(&lib.settings));
        assert!(!saved.beyond_background);

        saved.note(save_grey_uninstalled(&paths, true), Some(&lib.settings));
        save_ui(&paths, Some(false), Some(&dim(55.))).unwrap();
        assert!(lib.background_change().is_some());
        assert!(saved.beyond_background);
        // A slider let go next saves settings that look right again.
        saved.note(save_ui(&paths, None, Some(&dim(33.))), Some(&lib.settings));
        assert!(saved.beyond_background);
    }

    #[test]
    fn a_slider_let_go_keeps_what_another_process_changed() {
        use heronite_data::settings::{load, save_ui, PartialBackground};
        let dir = tempfile::tempdir().unwrap();
        let paths = heronite_data::DataPaths::at(dir.path());
        save_ui(&paths, None, Some(&PartialBackground { saturation: Some(30.), ..Default::default() })).unwrap();
        save_ui(&paths, None, LookField::Dimming.background_patch(40.).as_ref()).unwrap();
        let bg = load(&paths).unwrap().background;
        assert_eq!((bg.saturation.get(), bg.dimming.get()), (30., 40.));
    }

    fn defaults() -> LookState {
        let (bg, ui) = (BackgroundSettings::default(), UiState::default());
        LookState {
            look: Appearance::DEFAULT,
            ext: Arc::default(),
            stage: bg.enabled,
            blur: bg.blur.get() as f32,
            saturation: bg.saturation.get() as f32 / 100.,
            scrim: Scrim { dim: bg.dimming.get() as f32 / 100., scrim: bg.scrim.get() as f32 / 100. },
            shape: CoverAspect::default(),
            grey: false,
            media: Default::default(),
            group_copies: ui.group_copies,
            list_icons: ui.list_icons,
            focus_list: ui.focus_list,
            focus_cover_size: ui.focus_cover_size,
            grid_cover_w: ui.grid_cover_w,
            grid_label: ui.grid_label,
            grid_columns: ui.grid_columns,
            grid_gap: ui.grid_gap,
            grid_align: ui.grid_align,
            grid_art: ui.grid_art,
            grid_drawer_mode: ui.grid_drawer_mode,
            grid_open_on_select: ui.grid_open_on_select,
        }
    }

    #[test]
    fn list_icons_reset_only_with_the_list_layout() {
        let mut s = defaults();
        s.list_icons = true;
        s.reset(LookTab::Layout, CollectionMode::Grid);
        assert!(s.list_icons);
        s.reset(LookTab::Layout, CollectionMode::List);
        assert!(!s.list_icons);
    }

    #[test]
    fn a_reset_touches_its_tab_only() {
        let mut s = defaults();
        (s.focus_list, s.grid_columns, s.grid_align) = (true, Some(6), GridAlign::Centre);
        s.grid_drawer_mode = Some(DrawerMode::Reflow);
        s.look.list_row_height = Some(58.);
        s.look.sections = Sections::DEFAULT.moved(Section::Related, -5).toggled(Section::Links);
        (s.blur, s.look.background) = (31., BackgroundSource::Cover);
        (s.grey, s.look.cover_corners) = (true, Corners::Round);
        (s.look.accent, s.look.interface_mode) = (Accent::Mint, InterfaceMode::Solid);
        let changed = s.clone();

        s.reset(LookTab::Sections, CollectionMode::Focus);
        assert!(s == LookState { look: Appearance { sections: Sections::DEFAULT, ..changed.look }, ..changed.clone() });

        // The layout of the view that is not on screen stays.
        s.reset(LookTab::Layout, CollectionMode::Focus);
        assert_eq!((s.focus_list, s.grid_columns, s.grid_align), (false, Some(6), GridAlign::Centre));
        assert_eq!(s.grid_drawer_mode, Some(DrawerMode::Reflow));
        assert_eq!(s.look.list_row_height, Some(58.));
        s.reset(LookTab::Layout, CollectionMode::List);
        assert_eq!(s.look.list_row_height, None);
        assert_eq!(s.grid_columns, Some(6));
        assert_eq!(s.grid_drawer_mode, None);
        s.reset(LookTab::Layout, CollectionMode::Grid);
        assert_eq!(s.grid_drawer_mode, None);

        for tab in [LookTab::Background, LookTab::Covers, LookTab::Colour] {
            assert!(s != defaults(), "{tab:?} was changed too");
            s.reset(tab, CollectionMode::Focus);
        }
        assert!(s == defaults());
    }
}
