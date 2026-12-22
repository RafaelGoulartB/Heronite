mod action_editor;
mod actions;
mod console;
mod console_actions;
mod console_details;
mod details;
mod images;
mod launch;
mod menu;
mod own_play;
mod sessions;
mod width;

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::cover_family::CoverFamilies;
use heronite_data::models::{CollectionGameArt, CollectionGameMetadata};
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_metadata::{ArtKind, MetadataService};

use super::art_images::{picture, DialogImages};
use super::covers::CoversDialog;
use super::metadata::MetadataDialog;
use super::metadata_wizard::hub;
use super::save_backups::{self, SaveBackupsView};
use super::screenshot_art::ScreenshotArtDialog;
use super::settings_panel::{GameFacts, PanelEvent, Section, SettingsPanel, Target, View};
use super::web_image::WebImageDialog;
use super::{DialogCtx, DialogEvent};
use crate::console::motion::{Axis as GlideAxis, Glide};
use crate::theme;
use crate::ui::controls::{action_button, button, close_button, dialog_title, kicker, ButtonKind};
use crate::ui::dialog::{drawer_to_top, drawer_with_menu, DrawerProps};
use actions::ActionsState;
use details::{form_from, Details, Form};
use launch::LaunchState;
use sessions::SessionsState;

/// What the drawer shows: the game's details, or a category of its settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Details,
    Category(Section),
}

impl Tab {
    pub const START: Tab = Tab::Category(Section::Start);

    fn category(self) -> Option<Section> {
        match self {
            Tab::Details => None,
            Tab::Category(s) => Some(s),
        }
    }

    /// The category the settings open on: Compatibility for games run through
    /// Wine or Proton, Performance for Linux games, Start otherwise.
    pub fn settings_start(game: &Game) -> Tab {
        Tab::Category(GameFacts::of(game).start_section().unwrap_or(Section::Start))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Art(ArtKind),
    Details,
    Launch,
}

enum Nested {
    Web(Entity<WebImageDialog>, #[allow(dead_code)] Subscription),
    Screenshot(Entity<ScreenshotArtDialog>, #[allow(dead_code)] Subscription),
    Metadata(Entity<MetadataDialog>, #[allow(dead_code)] Subscription),
    Covers(Entity<CoversDialog>, #[allow(dead_code)] Subscription),
}

pub struct GameSettingsDialog {
    ctx: DialogCtx,
    service: Arc<MetadataService>,
    images: Entity<DialogImages>,
    game: Game,
    metadata: Option<Arc<CollectionGameMetadata>>,
    title: String,
    tab: Tab,
    /// The menu's search.
    search: Entity<InputState>,
    art: CollectionGameArt,
    hero_moves: crate::dialogs::animated_art::Moves,
    default_cover: Vec<ImageRef>,
    default_hero: Vec<ImageRef>,
    fetched_family: Vec<ImageRef>,
    families: Option<CoverFamilies>,
    busy: Option<Busy>,
    error: String,
    nested: Option<Nested>,
    details: Details,
    initial: Form,
    initial_playtime: u64,
    opened: (Form, u64),
    save_timer: Option<Task<()>>,
    saved: bool,
    close_after_save: bool,
    sessions: SessionsState,
    launch: Option<LaunchState>,
    actions: ActionsState,
    /// The drawer's width as dragged (`None`: the default), and while it is
    /// dragged, where the border was taken.
    width: Option<f32>,
    resizing: Option<f32>,
    /// What the last render left beside the menu.
    content_w: f32,
    /// The search field still holds a search that was left.
    search_stale: bool,
    panel: Option<Entity<SettingsPanel>>,
    backups: Option<Entity<SaveBackupsView>>,
    /// Console mode: the stop of the column (`None`: the one of `tab`), and
    /// whether the rows beside it have the focus.
    console_nav: Option<console::Stop>,
    console_content: bool,
    console_list: crate::console::list::ListNav,
    /// The column's scroll, and that it has to follow the stop shown.
    console_side: Glide,
    console_side_reveal: bool,
    layer: crate::console::Layer,
}

impl EventEmitter<DialogEvent> for GameSettingsDialog {}

impl GameSettingsDialog {
    fn cancel_reset_question(&mut self, cx: &mut Context<Self>) -> bool {
        self.panel.as_ref().is_some_and(|p| p.update(cx, |p, cx| p.cancel_reset(cx)))
    }

    /// Esc, offered by the host before it closes the drawer: answers the
    /// question about resetting the category, leaves the search or "Changed",
    /// else closes once the details saved what they have pending.
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(Nested::Covers(view, _)) = &self.nested {
            if !view.update(cx, |v, cx| v.on_escape(cx)) {
                self.nested = None;
            }
            cx.notify();
            return true;
        }
        if self.cancel_reset_question(cx) {
            return true;
        }
        if let Some(panel) = self.panel.clone().filter(|p| *p.read(cx).view() != View::Section) {
            self.search_stale = true;
            panel.update(cx, |p, cx| p.set_view(View::Section, cx));
            drawer_to_top(DRAWER_ID);
            return true;
        }
        self.close(cx);
        true
    }

    pub fn new(ctx: DialogCtx, game: Game, tab: Tab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = hub(cx).read(cx).service.clone();
        let images = cx.new(|cx| DialogImages::new(&ctx, cx));
        cx.observe(&images, |_, _, cx| cx.notify()).detach();

        let (default_cover, default_hero) = Self::default_art(&ctx, &game);
        let fetched_family = Self::fetched_of(&ctx, game.metadata.as_deref(), ctx.lib.settings.cover_aspect.family());
        let initial = form_from(&game.title, game.metadata.as_deref(), game.meta.as_deref());
        let details = Self::build_details(&ctx, &initial, game.playtime_minutes, window, cx);
        let launch = Self::build_launch(&game, window, cx);
        let actions = Self::build_actions(&game, &ctx.data_paths, window, cx);
        let facts = GameFacts::of(&game);
        let mut sections = facts.sections();
        // The sandbox only for a game put in it (when it was added or
        // installed), where there is one (not in the Flatpak). Decided once:
        // turning it off here keeps the category.
        if !heronite_platform::supported(heronite_platform::Feature::Sandbox) || !sandboxed(&ctx, &game.app_name) {
            sections.retain(|s| *s != Section::Sandbox);
        }
        let panel = (!sections.is_empty()).then(|| {
            let start = tab.category().filter(|s| sections.contains(s)).unwrap_or(sections[0]);
            let panel = cx.new(|cx| {
                let mut p = SettingsPanel::new(ctx.data_paths.clone(), Target::Game(facts), start, window, cx);
                p.set_sections(sections);
                p
            });
            cx.observe(&panel, |_, _, cx| cx.notify()).detach();
            cx.subscribe_in(&panel, window, |this, _, PanelEvent::Open(section), window, cx| {
                this.show(Tab::Category(*section), window, cx)
            })
            .detach();
            panel
        });
        let search = crate::ui::fields::new_input(window, cx, "", tr!("Search"));
        cx.subscribe(&search, |this, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let text = input.read(cx).value().trim().to_string();
                this.search_changed(text, cx);
            }
        })
        .detach();
        let backups = save_backups::has_tab(&game).then(|| {
            let view = cx.new(|_| SaveBackupsView::new(ctx.data_paths.clone(), &game));
            cx.observe(&view, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&view, |_, _, &(), cx| cx.emit(DialogEvent::Changed)).detach();
            view
        });
        let mut this = Self {
            service,
            images,
            title: game.title.clone(),
            metadata: game.metadata.clone(),
            tab,
            search,
            search_stale: false,
            width: heronite_data::ui_state::game_settings_width(&ctx.app),
            resizing: None,
            content_w: 0.,
            art: game.art.as_deref().cloned().unwrap_or_default(),
            hero_moves: Default::default(),
            default_cover,
            default_hero,
            fetched_family,
            families: None,
            busy: None,
            error: String::new(),
            nested: None,
            details,
            opened: (initial.clone(), game.playtime_minutes),
            save_timer: None,
            saved: false,
            close_after_save: false,
            initial,
            initial_playtime: game.playtime_minutes,
            sessions: SessionsState::new(game.sessions.as_deref().map_or(&[], Vec::as_slice)),
            launch,
            actions,
            panel,
            backups,
            game,
            ctx,
            console_nav: None,
            console_content: false,
            console_list: Default::default(),
            console_side: Glide::new(GlideAxis::Y),
            console_side_reveal: true,
            layer: Default::default(),
        };
        if let Some(text) = this.launch.as_ref().map(|l| l.initial_exe.clone()) {
            this.refresh_launch(&text);
        }
        // What the game does not have opens on its first category.
        if let Some(s) = this.tab.category().filter(|s| !this.categories(cx).contains(s)) {
            log::debug!("no {s:?} settings for this game");
            this.tab = Tab::START;
        }
        this.shown(cx);
        this.debug_view(window, cx);
        this.debug_set_art(cx);
        this.read_families(cx);
        // `HERONITE_DEBUG_ACTION_EDIT=new|<id>`: the action editor starts open.
        if let Some(which) = crate::env::value("HERONITE_DEBUG_ACTION_EDIT") {
            this.edit_action((which != "new").then_some(which), window, cx);
        }
        this.debug_sessions(window, cx);
        // `HERONITE_DEBUG_DETAILS_EDIT=<name>[@undo|@close]`: that name typed in the details,
        // which then saves by itself; `undo` presses Undo once saved, `close` closes at once
        // (use a copy of the data folder).
        if let Some(spec) = crate::env::value("HERONITE_DEBUG_DETAILS_EDIT") {
            let (name, then) = spec.split_once('@').unwrap_or((spec.as_str(), ""));
            this.details.name.update(cx, |s, cx| s.set_value(name.to_string(), window, cx));
            this.schedule_save(cx);
            match then {
                "close" => this.close(cx),
                "undo" => {
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(2500)).await;
                        this.update_in(cx, |this, window, cx| this.undo_details(window, cx)).ok();
                    })
                    .detach();
                }
                _ => {}
            }
        }
        this
    }

    fn runner(&self) -> String {
        if self.game.runner == "zoom" {
            "sideload".into()
        } else {
            self.game.runner.clone()
        }
    }

    fn drawer_header(&mut self, on_close: impl Fn(&mut Window, &mut App) + 'static, cx: &mut Context<Self>) -> Div {
        let (chain, _) = self.art_chain(ArtKind::Cover);
        let key = chain.first().map(|r| format!("{r:?}")).unwrap_or_default();
        let src =
            if chain.is_empty() { None } else { self.images.update(cx, |im, _| im.get(&format!("gs-head:{key}"), chain, 104., 140.)) };
        let cover = picture(src).w(px(52.)).h(px(70.)).flex_none().rounded(px(10.)).border_1().border_color(theme::ink_a(0.10));
        let mut meta = vec![self.game.source_label.to_string()];
        meta.push(if self.game.installed { tr!("Installed").into() } else { tr!("Not installed").into() });
        if let Some(size) = self.game.game.install.install_size.as_deref().filter(|s| !s.is_empty() && self.game.installed) {
            meta.push(size.to_string());
        }
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(20.))
            .pt(px(20.))
            .child(cover)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(kicker(tr!("Game settings")))
                    .child(dialog_title(self.title.clone()).truncate())
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).truncate().child(meta.join(" \u{b7} "))),
            )
            .child(div().self_start().child(close_button("gs-close-x").on_click(move |_, w, cx| on_close(w, cx))))
    }
}

impl GameSettingsDialog {
    fn save_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = |text: &'static str| div().text_size(px(12.)).text_color(theme::text_muted()).child(text);
        if self.busy == Some(Busy::Details) {
            return Some(note(tr!("Saving…")).into_any_element());
        }
        if !self.saved {
            return None;
        }
        let undo = self.changed_since_open(cx).then(|| {
            div()
                .id("gs-undo")
                .text_size(px(12.))
                .text_color(theme::accent())
                .cursor_pointer()
                .hover(|s| s.text_color(theme::accent_overlay()))
                .child(tr!("Undo"))
                .on_click(cx.listener(|this, _, window, cx| this.undo_details(window, cx)))
        });
        Some(div().flex().items_center().gap(px(8.)).mr(px(6.)).child(note(tr!("Saved"))).children(undo).into_any_element())
    }
}

fn block(el: impl IntoElement) -> AnyElement {
    div().py(px(12.)).child(el).into_any_element()
}

impl Render for GameSettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.leave_missing(window, cx);
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        self.images.update(cx, |im, _| im.frame(window));
        if std::mem::take(&mut self.search_stale) {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let width = self.drawer_width(window);
        // Too narrow for a column: the menu goes above the settings.
        let column = width >= MENU_MIN_W;
        self.content_w = if column { width - menu::W } else { width };
        let details = self.shows_details(cx);
        let content = if details {
            div().flex().flex_col().gap(px(6.)).child(self.images_tab(cx)).child(self.details_tab(cx))
        } else {
            self.category_content(cx)
        };
        let mut body = div().flex().flex_col().gap(px(10.)).child(content);
        if !self.error.is_empty() {
            body = body.child(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(theme::R_INPUT))
                    .bg(theme::danger_fill())
                    .text_size(px(13.))
                    .text_color(theme::danger_text())
                    .child(self.error.clone()),
            );
        }

        // "Use defaults" only where a reset exists: the custom images.
        let can_reset = details && self.busy.is_none() && ArtKind::ALL.iter().any(|k| k.of_art(&self.art).is_some());
        let left = div().child(if details {
            action_button(
                "gs-defaults",
                ButtonKind::Ghost,
                tr!("Use defaults"),
                can_reset,
                cx.listener(|this, _, _, cx| this.reset_all_images(cx)),
            )
            .into_any_element()
        } else {
            div().into_any_element()
        });
        let mut right = div().flex().items_center().gap(px(8.));
        if details {
            right = right.children(self.save_status(cx));
        }
        // The category's changed settings back to the game defaults.
        let changed_panel = self.panel.clone().filter(|p| {
            let p = p.read(cx);
            let own = self.tab.category().is_some_and(|s| p.offers(s));
            own && *p.view() == View::Section && p.tab_changed()
        });
        // While "Reset this category" is asked, its question takes the buttons' place.
        let asking = changed_panel.as_ref().is_some_and(|p| p.read(cx).asking_reset());
        if let (Some(panel), true) = (changed_panel.clone(), asking) {
            right = SettingsPanel::reset_question(&panel, "gs-reset");
        } else {
            if let Some(panel) = changed_panel {
                right = right.child(action_button(
                    "gs-reset-tab",
                    ButtonKind::Ghost,
                    tr!("Reset this category"),
                    true,
                    cx.listener(move |_, _, _, cx| panel.update(cx, |p, cx| p.ask_reset(cx))),
                ));
            }
            right =
                right.child(button("gs-close", ButtonKind::Primary, tr!("Done")).on_click(cx.listener(|this, _, _, cx| this.close(cx))));
        }
        let footer = div().flex().w_full().items_center().justify_between().child(left).child(right);

        let entity = cx.entity().downgrade();
        let header_close = {
            let entity = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                entity.update(cx, |this, cx| this.close(cx)).ok();
            }
        };
        let menu = self.menu(column, cx);
        let (side, above) = if column { (Some(menu), None) } else { (None, Some(menu)) };
        let header = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pb(px(if column { 16. } else { 10. }))
            .child(self.drawer_header(header_close, cx))
            .children(above.map(|m| div().px(px(20.)).child(m)));
        let main = drawer_with_menu(
            DrawerProps { id: DRAWER_ID.into(), width },
            header.into_any_element(),
            side,
            Some(self.width_handle(cx)),
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |this, cx| this.close(cx)).ok();
            },
        );
        let nested: Option<AnyView> = match &self.nested {
            Some(Nested::Web(v, _)) => Some(v.clone().into()),
            Some(Nested::Screenshot(v, _)) => Some(v.clone().into()),
            Some(Nested::Metadata(v, _)) => Some(v.clone().into()),
            Some(Nested::Covers(v, _)) => Some(v.clone().into()),
            None => None,
        };
        div().absolute().inset_0().child(main).children(nested).into_any_element()
    }
}

const DRAWER_ID: &str = "collection-game-settings";
/// The least width the menu keeps a column of its own in.
const MENU_MIN_W: f32 = 640.;

fn sandboxed(ctx: &DialogCtx, app_name: &str) -> bool {
    let home = crate::env::home().unwrap_or_else(|| "/".into());
    let settings = heronite_data::game_config::load_game(&ctx.data_paths, app_name, &home);
    heronite_launch::sandbox::Sandbox::from_map(&settings).enabled
}
