mod actions;
mod change;
mod fake;
mod fields;
mod found_as;
mod pictures;

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::cover_family::CoverFamily;
use heronite_data::models::{CollectionGameArt, CollectionGameMetadata};
use heronite_i18n::tr;
use heronite_metadata::{MetadataPreview, MetadataService};
use indexmap::IndexMap;

use super::art_images::{chain_for_url, picture, DialogImages};
use super::covers::{CoversDialog, Slot};
use super::metadata_update::hub::{hub, MetadataHub};
use super::{DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button, ButtonKind};
use crate::ui::dialog::{dialog, title_of, DialogProps, PAD};
use crate::ui::fields::select_field;
use crate::ui::icon;

use heronite_metadata::sources::extra_fields::ROM_TITLE;

pub fn field_label(field: &str) -> &'static str {
    match field {
        ROM_TITLE => tr!("Title"),
        "description" => tr!("Description"),
        "releaseDate" => tr!("Release date"),
        "developers" => tr!("Developers"),
        "publishers" => tr!("Publishers"),
        "genres" => tr!("Genres"),
        "themes" => tr!("Themes"),
        "gameModes" => tr!("Game modes"),
        "platforms" => tr!("Platforms"),
        "series" => tr!("Series"),
        "features" => tr!("Features"),
        "criticScore" => tr!("Score"),
        "ageRatings" => tr!("Age ratings"),
        "cover" => tr!("Cover \u{b7} Tall"),
        "coverSquare" => tr!("Cover \u{b7} Square"),
        "coverWide" => tr!("Cover \u{b7} Wide"),
        "hero" => tr!("Background"),
        "logo" => tr!("Logo"),
        heronite_data::settings::STORE_MEDIA => tr!("Store media"),
        _ => "",
    }
}

fn format_value(md: Option<&CollectionGameMetadata>, field: &str) -> String {
    let Some(m) = md else { return String::new() };
    let join = |v: &[String]| v.join(", ");
    match field {
        "description" => m.description.clone().unwrap_or_default(),
        "releaseDate" => m.release_date.clone().unwrap_or_default(),
        "series" => m.series.clone().unwrap_or_default(),
        "criticScore" => m
            .critic_score
            .map(|n| if n.get().fract() == 0.0 { format!("{}", n.get() as i64) } else { n.get().to_string() })
            .unwrap_or_default(),
        "cover" => m.cover_url.clone().unwrap_or_default(),
        "coverSquare" => m.cover_square_url.clone().unwrap_or_default(),
        "coverWide" => m.cover_wide_url.clone().unwrap_or_default(),
        "hero" => m.hero_url.clone().unwrap_or_default(),
        "logo" => m.logo_url.clone().unwrap_or_default(),
        "developers" => join(&m.developers),
        "publishers" => join(&m.publishers),
        "genres" => join(&m.genres),
        "themes" => join(&m.themes),
        "gameModes" => join(&m.game_modes),
        "platforms" => join(&m.platforms),
        "features" => join(&m.features),
        "ageRatings" => {
            m.age_ratings.iter().map(|r| format!("{} {}", r.board().map_or("", |b| b.name()), r.badge())).collect::<Vec<_>>().join(", ")
        }
        _ => String::new(),
    }
}

fn is_picture(field: &str) -> bool {
    matches!(field, "cover" | "coverSquare" | "coverWide" | "hero" | "logo")
}

const KEEP: &str = "keep";
/// The source of what the game's own store keeps about it (its library entry).
const STORE_SOURCE: &str = "store";
const CLEAR: &str = heronite_metadata::merge::CLEAR;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Preview,
    Apply,
}

pub struct MetadataDialog {
    ctx: DialogCtx,
    hub: Entity<MetadataHub>,
    service: Arc<MetadataService>,
    images: Entity<DialogImages>,
    game: Game,
    title: String,
    runner: String,
    origin: String,
    preview: Option<MetadataPreview>,
    busy: Option<Busy>,
    error: Option<String>,
    chosen: IndexMap<String, String>,
    pins: IndexMap<String, Option<String>>,
    unlinks: Vec<String>,
    locks: IndexMap<String, bool>,
    change: Option<change::Change>,
    everything_open: bool,
    hover: Option<(&'static str, String)>,
    applied: Option<CollectionGameMetadata>,
    fake: Option<fake::FakePreview>,
    preview_task: Option<Task<()>>,
    kept: Vec<CoverFamily>,
    covers: Option<(Entity<CoversDialog>, Subscription)>,
    covers_art: Option<CollectionGameArt>,
    fields_scroll: ScrollHandle,
    tile_scrolls: std::collections::HashMap<&'static str, ScrollHandle>,
    sizes: std::collections::HashMap<String, Option<(u32, u32)>>,
}

impl EventEmitter<DialogEvent> for MetadataDialog {}

impl MetadataDialog {
    pub fn new(ctx: DialogCtx, game: Game, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(ctx, game, None, cx);
        this.read_families(cx);
        this.run_preview(cx);
        // `HERONITE_DEBUG_METADATA_CHANGE=<source id>` opens "Change" on that source (the real search).
        if let Some(source) = crate::env::value("HERONITE_DEBUG_METADATA_CHANGE") {
            this.open_change(&source, window, cx);
        }
        this
    }

    /// The dialog over a made-up preview (`HERONITE_DEBUG_DIALOG=metadata:<state>`,
    /// see `fake.rs`): nothing is asked or written. `thumbs`: cover
    /// addresses the made-up sources propose.
    pub fn made_up(ctx: DialogCtx, game: Game, state: &str, thumbs: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(ctx, game, Some(fake::FakePreview::new(state, thumbs)), cx);
        this.read_families(cx);
        this.run_preview(cx);
        this.debug_state(state, window, cx);
        this
    }

    fn build(ctx: DialogCtx, game: Game, fake: Option<fake::FakePreview>, cx: &mut Context<Self>) -> Self {
        let hub = hub(cx);
        let service = hub.read(cx).service.clone();
        let images = cx.new(|cx| DialogImages::new(&ctx, cx));
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        let runner = if game.runner == "zoom" { "sideload".to_string() } else { game.runner.clone() };
        Self {
            ctx,
            hub,
            service,
            images,
            title: game.title.clone(),
            runner,
            origin: origin(&game),
            game,
            preview: None,
            busy: None,
            error: None,
            chosen: IndexMap::new(),
            pins: IndexMap::new(),
            unlinks: Vec::new(),
            locks: IndexMap::new(),
            change: None,
            everything_open: false,
            hover: None,
            applied: None,
            fake,
            preview_task: None,
            kept: vec![CoverFamily::Tall],
            covers: None,
            covers_art: None,
            fields_scroll: ScrollHandle::new(),
            tile_scrolls: Default::default(),
            sizes: Default::default(),
        }
    }

    fn read_families(&mut self, cx: &mut Context<Self>) {
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let kept = cx.background_spawn(async move { service.cover_families().kept() }).await;
            this.update(cx, |this, cx| {
                this.kept = kept;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The pictures set by hand in "More options…", once it changed one
    /// (for a host that shows them).
    pub fn covers_art(&self) -> Option<&CollectionGameArt> {
        self.covers_art.as_ref()
    }

    fn open_covers(&mut self, slot: Slot, window: &mut Window, cx: &mut Context<Self>) {
        let (ctx, game) = (self.ctx.clone(), self.game.clone());
        let view = cx.new(|cx| CoversDialog::new(ctx, game, Some(slot), window, cx));
        let sub = cx.subscribe(&view, |this: &mut Self, view, ev: &DialogEvent, cx| {
            if matches!(ev, DialogEvent::Changed | DialogEvent::ChangedAndClose) {
                this.covers_art = Some(view.read(cx).art().clone());
                cx.emit(DialogEvent::Changed);
            }
            if matches!(ev, DialogEvent::Close | DialogEvent::ChangedAndClose) {
                this.covers = None;
            }
            cx.notify();
        });
        self.covers = Some((view, sub));
        cx.notify();
    }

    /// The metadata Apply saved (set before `ChangedAndClose`).
    pub fn applied(&self) -> Option<&CollectionGameMetadata> {
        self.applied.as_ref()
    }

    /// Esc closes "Change" or the open select first.
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some((view, _)) = &self.covers {
            if !view.update(cx, |v, cx| v.on_escape(cx)) {
                self.covers = None;
            }
        } else if self.everything_open {
            self.everything_open = false;
        } else if self.change.is_some() {
            self.change = None;
        } else {
            return false;
        }
        cx.notify();
        true
    }

    /// What the game has now: the preview's record, else the library's.
    fn current(&self) -> Option<&CollectionGameMetadata> {
        match &self.preview {
            Some(p) => p.current.as_ref(),
            None => self.game.metadata.as_deref(),
        }
    }

    fn thumb(&mut self, url: &str, w: f32, h: f32, cx: &mut Context<Self>) -> Div {
        let chain = chain_for_url(&self.ctx.data_paths, self.ctx.lib.settings.screenshots_folder(), url);
        if chain.is_empty() {
            return div().flex().items_center().justify_center().w(px(w)).h(px(h)).rounded(px(4.)).bg(theme::ink_a(0.05)).child(icon(
                Icon::Image,
                px(14.),
                theme::text_dim(),
            ));
        }
        let src = self.images.update(cx, |im, _| im.get(&format!("md:{url}"), chain, w, h));
        picture(src).w(px(w)).h(px(h)).rounded(px(4.))
    }

    fn logo_thumb(&mut self, url: &str, w: f32, h: f32, cx: &mut Context<Self>) -> Div {
        let chain = chain_for_url(&self.ctx.data_paths, self.ctx.lib.settings.screenshots_folder(), url);
        if chain.is_empty() {
            return self.thumb(url, w, h, cx);
        }
        let src = self.images.update(cx, |im, _| im.get_logo(&format!("md-logo:{url}"), chain, w, h));
        crate::dialogs::art_images::logo_picture(src).w(px(w)).h(px(h)).rounded(px(4.)).p(px(4.))
    }

    /// Where the game is from and when its metadata was last updated.
    fn origin_line(&self) -> String {
        let updated = self.current().and_then(|m| m.fetched_at.as_deref()).and_then(ago);
        [Some(self.origin.clone()).filter(|o| !o.is_empty()), updated.map(|when| tr!("last updated {when}", when))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" \u{b7} ")
    }

    fn render_footer(&mut self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let sources = self.everything_sources();
        let options: Vec<(SharedString, bool)> = sources.iter().map(|(_, name)| (name.clone().into(), false)).collect();
        let everything = select_field(
            "md-everything",
            None,
            tr!("Everything from\u{2026}"),
            sources.is_empty() || self.busy.is_some(),
            self.everything_open,
            options,
            cx,
            |this, _, cx| {
                this.everything_open = !this.everything_open;
                cx.notify();
            },
            move |this, i, _, cx| {
                if let Some((id, _)) = this.everything_sources().get(i).cloned() {
                    this.take_everything_from(&id);
                }
                this.everything_open = false;
                cx.notify();
            },
        );
        let applying = self.busy == Some(Busy::Apply);
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(10.))
            .when(!narrow, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(px(140.))
                        .items_center()
                        .gap(px(6.))
                        .child(icon(Icon::Lock, px(12.), theme::text_dim()))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(theme::text_dim())
                                .child(tr!("A locked field stays as it is in every later update.")),
                        ),
                )
            })
            .child(div().w(px(220.)).flex_none().child(everything))
            .child(button("md-close", ButtonKind::Ghost, tr!("Close")).on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))))
            .child(action_button(
                "md-apply",
                ButtonKind::Primary,
                if applying { tr!("Saving\u{2026}") } else { tr!("Apply") },
                self.can_apply(),
                cx.listener(|this, _, _, cx| this.apply(cx)),
            ))
    }
}

/// Height of the two columns: they scroll inside, so many sources or fields
/// never make the dialog grow.
const COLUMNS_H: f32 = 517.;

impl Render for MetadataDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.update(cx, |im, _| im.frame(window));
        let area = crate::ui::content_size(window);
        let (vw, vh) = (f32::from(area.width), f32::from(area.height));
        let columns_h = COLUMNS_H.min(vh * 0.68).max(260.);
        let width = 1060f32.min(vw * 0.94);
        let narrow = width < 700.;
        let left_w = (width * 0.32).clamp(226., 310.);
        let left = match self.change.is_some() {
            true => self.render_change(cx),
            false => self.render_found_as(left_w < 300., cx),
        };
        let gap = if narrow { 12. } else { 20. };
        let compact = width - 2. * PAD - left_w - gap < fields::TABLE_W;
        let body =
            div().flex().gap(px(gap)).h(px(columns_h)).child(left.w(px(left_w)).flex_none()).child(self.render_fields(compact, window, cx));
        let footer = self.render_footer(narrow, cx);
        let origin = self.origin_line();
        let (title, lead) = if narrow {
            let lead = if origin.is_empty() { self.title.clone().into() } else { title_of(&self.title, &origin) };
            (tr!("Metadata").into(), lead)
        } else {
            (title_of(tr!("Metadata"), &self.title), origin.into())
        };
        let entity = cx.entity().downgrade();
        let main = dialog(
            DialogProps::new("collection-metadata", Icon::TravelExplore, title, width).lead(lead),
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        );
        let covers: Option<AnyView> = self.covers.as_ref().map(|(v, _)| v.clone().into());
        div().absolute().inset_0().child(main).children(covers)
    }
}

/// Where a game comes from, as the Collection words it: an emulated game's
/// platform and emulator, else its library ("Steam", "GOG").
pub(crate) fn origin(g: &heronite_data::CollectionGame) -> String {
    let store = heronite_data::copies::store_label(g).to_string();
    let emulated = g.meta.as_deref().is_some_and(|m| m.launch_kind == "emulator");
    let platform = g.facets[heronite_data::collection::FacetKind::Platform.index()].first().map(|f| f.value.as_ref());
    match platform.filter(|_| emulated) {
        Some(p) if p != store => format!("{p} \u{b7} {store}"),
        _ => store,
    }
}

fn ago(iso: &str) -> Option<String> {
    let at = chrono::DateTime::parse_from_rfc3339(iso).ok()?;
    Some(crate::services::update::ago_text(at.timestamp().max(0) as u64))
}
