//! The Steam DLC of the game on screen: a row of Details or a section of its own (Settings → Game sections), and the drawer with all of them.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{DlcView, Section};
use heronite_data::steam_dlc::SteamDlc;
use heronite_i18n::tr;
use heronite_images::Variant;

use super::focus::{h3, panel};
use super::vm::{DetailField, DetailRow, DetailValue};
use super::CollectionView;
use crate::dialogs::steam_dlc::SteamDlcDialog;
use crate::services::steam_library::dlc::cached;
use crate::services::steam_library::SteamLibraryEvent;
use crate::theme;
use crate::ui::dlc::{count_label, picture_chain, row, PICTURE};

/// Rows of the card: all of them up to `CARD_ALL`, else `CARD_ROWS` and "View all".
const CARD_ALL: usize = 5;
const CARD_ROWS: usize = 4;
/// How long a game stays on screen before the client is asked about it: not each one the arrows pass.
const SETTLE: Duration = Duration::from_millis(400);

/// The DLC of the game on screen.
#[derive(Clone)]
pub(super) struct Dlc {
    app_id: String,
    game: SharedString,
    /// The game itself is installed: only then does a DLC say whether it is.
    installed: bool,
    items: Arc<Vec<SteamDlc>>,
}

impl CollectionView {
    /// The Steam copy of the game `key`: its app id, name and whether it is installed.
    fn steam_copy(&self, key: &str) -> Option<(String, SharedString, bool)> {
        let own = self.lib.as_ref()?.get(key).cloned();
        own.into_iter().chain(self.with_copies(key)).find_map(|g| {
            let id = g.steam_installed_id().or(g.steam_launch_id.as_deref())?;
            Some((id.to_string(), g.title.clone().into(), g.steam_installed_id().is_some()))
        })
    }

    /// Loads what is kept of the game's DLC, then (`refresh`) asks the client for news.
    pub(super) fn load_dlc(&mut self, key: SharedString, refresh: bool, cx: &mut Context<Self>) {
        let Some((app_id, game, installed)) = self.steam_copy(&key) else { return };
        let paths = self.data_paths.clone();
        let current = move |this: &Self| this.facts.is_for(&key);
        cx.spawn(async move |this, cx| {
            let (id, title) = (app_id.clone(), game.clone());
            let items = cx.background_spawn(async move { cached(&paths, &id, &title, installed) }).await;
            let shown = this.update(cx, |this, cx| {
                if !current(this) {
                    return false;
                }
                this.facts.dlc = (!items.is_empty()).then(|| Dlc { app_id: app_id.clone(), game, installed, items: Arc::new(items) });
                cx.notify();
                true
            });
            if !refresh || !shown.unwrap_or(false) {
                return;
            }
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                let steam = crate::services::steam_library_started(cx).filter(|_| current(this));
                if let Some(steam) = steam {
                    steam.update(cx, |s, cx| s.refresh_dlc(&app_id, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn on_steam_dlc(&mut self, ev: &SteamLibraryEvent, cx: &mut Context<Self>) {
        if let (SteamLibraryEvent::Dlc, Some(key)) = (ev, self.selected.clone()) {
            self.load_dlc(key, false, cx);
        }
    }

    /// The game's DLC when they show as `view`. `has_card`: the page has a place for the section; without one the row stands in for it.
    fn dlc_as(&self, view: DlcView, has_card: bool) -> Option<Dlc> {
        let look = theme::appearance();
        if !crate::ui::hidden_parts::sections(look.sections).shown(Section::Dlc) {
            return None;
        }
        let shown = if has_card { look.dlc_view } else { DlcView::Line };
        self.facts.dlc.clone().filter(|_| shown == view)
    }

    pub(super) fn has_dlc_card(&self) -> bool {
        self.dlc_as(DlcView::Card, true).is_some()
    }

    pub(super) fn dlc_row(&self, has_card: bool) -> Option<DetailRow> {
        let dlc = self.dlc_as(DlcView::Line, has_card)?;
        let names = dlc.items.iter().map(|d| d.short_name(&dlc.game).to_owned().into()).collect();
        Some(DetailRow { field: DetailField::Dlc, label: tr!("DLC").into(), value: DetailValue::Dlc(names), split: true })
    }

    /// The section of its own.
    pub(super) fn dlc_section(&mut self, scale: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dlc = self.dlc_as(DlcView::Card, true)?;
        let total = dlc.items.len();
        let shown = if total > CARD_ALL { CARD_ROWS } else { total };
        let mut body = panel(false);
        for d in &dlc.items[..shown] {
            let picture = self.dlc_picture(d, scale);
            body = body.child(row(d, &dlc.game, dlc.installed, picture).py(px(6.)));
        }
        if total > shown {
            body = body.child(
                div().mt(px(8.)).pt(px(10.)).border_t_1().border_color(theme::ink_a(0.06)).flex().text_size(px(12.)).child(
                    div()
                        .id("dlc-view-all")
                        .cursor_pointer()
                        .text_color(theme::accent())
                        .hover(|s| s.underline())
                        .child(tr!("View all {n} →", n = total))
                        .on_click(cx.listener(|this, _, window, cx| this.open_dlc(window, cx))),
                ),
            );
        }
        let count = div()
            .text_size(px(13.6))
            .font_weight(theme::W_500)
            .text_color(theme::ink_a(0.62))
            .child(count_label(&dlc.items, dlc.installed));
        let title = h3(tr!("DLC")).flex().justify_between().items_center().gap(px(12.8)).child(count);
        Some(div().flex().flex_col().child(title).child(body).into_any_element())
    }

    fn dlc_picture(&mut self, dlc: &SteamDlc, scale: f32) -> Option<ImageSource> {
        let (w, h) = ((PICTURE.0 * scale).round() as u32, (PICTURE.1 * scale).round() as u32);
        let id: SharedString = format!("dlc:{}:{w}", dlc.app_id).into();
        let chain = picture_chain(dlc);
        if chain.is_empty() {
            return None;
        }
        self.images.get_or_request(&id, || chain, w, h, Variant::Cover, 30).map(ImageSource::Render)
    }

    /// The drawer with every DLC of the game on screen.
    pub(super) fn open_dlc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(ctx), Some(key), Some(dlc)) = (self.dialog_ctx(), self.selected.clone(), self.facts.dlc.clone()) else { return };
        let cover = self.art.cover(&key);
        let weak = cx.entity().downgrade();
        let app_id = dlc.app_id.clone();
        let open_steam = Rc::new(move |cx: &mut App| {
            weak.update(cx, |this, cx| this.open_steam_properties(&app_id, cx)).ok();
        });
        let view = cx.new(|cx| SteamDlcDialog::new(ctx, dlc.app_id, dlc.game, dlc.installed, dlc.items, cover, open_steam, window, cx));
        self.open_dialog(view, cx);
    }

    fn open_steam_properties(&mut self, app_id: &str, cx: &mut Context<Self>) {
        use heronite_launch::steam::{open_steam_client_uri, SteamAction};
        use heronite_launch::{SystemProbe, SystemSpawner};
        let steam = crate::services::game_folders::steam_locator(&self.data_paths);
        if let Err(err) = open_steam_client_uri(&SystemSpawner::default(), &SystemProbe, &steam, SteamAction::Properties, app_id) {
            self.report_launch_error(err, cx);
        }
    }
}
