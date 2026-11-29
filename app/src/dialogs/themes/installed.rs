//! The "Installed" tab of the Themes modal: the themes installed on this PC
//! (Heronite's own look first), each showing its real preview picture when
//! available, a click to switch live, and a "⋯" menu (Update, Open folder,
//! Open repository, Remove, which the card asks to confirm); under the theme
//! in use, its variant, its options, its recommended look and where it came
//! from (Update, Reload, Unlink folder); and footer actions to install from
//! a file or a repository, or link a local theme folder being worked on.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::Appearance;
use heronite_i18n::tr;
use heronite_themes::lists::origin_among;
use heronite_themes::manifest::{LookPreset, OptionSpec};
use heronite_themes::{store, InstalledTheme, ResolvedTheme, ThemePackage};
use serde_json::Value as Json;

use super::{decode_preview, render_image, words, Face, Tab, ThemesDialog};
use crate::icons::Icon;
use crate::pages::settings::appearance::scheme::window_picture;
use crate::theme::{self, Scheme};
use crate::ui::controls::{button, button_sm, card, icon_action_button, icon_button_sm, row, tabs, toggle_row, ButtonKind};
use crate::ui::dropdown::{menu_item, menu_panel, menu_separator};
use crate::ui::fields::{choose_path, meta_text};
use crate::ui::icon;

/// An installed theme, read and resolved off the UI thread for its card preview.
pub(super) struct InstalledPreview {
    /// What it was read for (its version and package): read again when that changes.
    pub key: String,
    pub resolved: Arc<ResolvedTheme>,
    pub author: String,
    pub image_dark: Option<Arc<RenderImage>>,
    pub image_light: Option<Arc<RenderImage>>,
}

/// What [`InstalledPreview::key`] is for `t`.
fn preview_key(t: &InstalledTheme) -> String {
    format!("{}@{}", t.version, t.record.as_ref().map(|r| r.sha256.as_str()).unwrap_or(""))
}

/// The scheme the cards are drawn in: the side the user's choice shows.
fn card_scheme() -> Scheme {
    if theme::theme_is_light() {
        Scheme::Light
    } else {
        Scheme::Dark
    }
}

/// The service's crash notice in the user's language (its text is English,
/// with the theme's name between quotes).
fn crash_text(notice: &str) -> String {
    let name = notice.split_once('\u{201c}').and_then(|(_, rest)| rest.split_once('\u{201d}')).map(|(n, _)| n.to_owned());
    match name {
        Some(name) => tr!("The theme \u{201c}{name}\u{201d} made Heronite close last time, so it was turned off.", name),
        None => tr!("The theme in use made Heronite close last time, so it was turned off.").into(),
    }
}

/// The look a theme recommends applied: what it sets, the rest stays.
pub(super) fn apply_look(look: LookPreset, a: &mut Appearance) {
    if let Some(v) = look.cover_corners {
        a.cover_corners = v;
    }
    if let Some(v) = look.density {
        a.density = v;
    }
    if let Some(v) = look.cover_hover {
        a.cover_hover = v;
    }
    if let Some(v) = look.cover_label {
        a.cover_label = v;
    }
    if let Some(v) = look.cover_stores {
        a.cover_stores = v;
    }
    if let Some(v) = look.cover_badges {
        a.cover_badges = v;
    }
}

/// A warning or an error over the cards, with its buttons.
fn banner(text: String, detail: Option<String>, danger: bool, buttons: Vec<Stateful<Div>>) -> Div {
    let c = if danger { theme::danger_text().into() } else { theme::readable(theme::warning()) };
    let fill: Hsla = if danger { Hsla { a: 0.08, ..theme::danger().into() } } else { Hsla { a: 0.08, ..theme::warning().into() } };
    div()
        .mb(px(12.))
        .flex()
        .items_start()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(12.))
        .bg(fill)
        .child(div().pt(px(1.)).child(icon(Icon::Warning, px(16.), c)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_primary()).child(text))
                .children(detail.map(|d| div().text_size(px(11.5)).line_height(px(15.)).text_color(theme::text_dim()).child(d))),
        )
        .child(div().flex().flex_none().items_center().gap(px(6.)).children(buttons))
}

/// A small label over a card's picture ("In use", "Update").
fn card_pill(text: String, fill: Hsla, ink: Hsla) -> Div {
    div().px(px(8.)).py(px(2.)).rounded_full().bg(fill).text_size(px(11.)).font_weight(theme::W_500).text_color(ink).child(text)
}

/// Width of a theme's card (and of the "Get more themes" tile).
const CARD_W: f32 = 196.;
/// Width of a card's "⋯" menu.
const MENU_W: f32 = 210.;
/// Height of a card's picture.
const CARD_PICTURE_H: f32 = 112.;

/// A theme's card: its real preview (or miniature window), name and subtitle;
/// "In use" on the theme drawn now, "Update" when a newer version is listed.
#[allow(clippy::too_many_arguments, reason = "one card, drawn for the built-in look and each installed theme")]
fn theme_card(
    id: SharedString,
    picture: Option<AnyElement>,
    name: String,
    note: String,
    on: bool,
    update: bool,
    enabled: bool,
    clickable: bool,
    tooltip: Option<String>,
    more: Option<Stateful<Div>>,
    overlay: Option<Stateful<Div>>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let picture = picture.unwrap_or_else(|| {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::ink_a(0.05))
            .child(icon(Icon::Palette, px(22.), theme::ink_a(0.25)))
            .into_any_element()
    });
    let pills = div()
        .absolute()
        .top(px(6.))
        .left(px(6.))
        .right(px(6.))
        .flex()
        .justify_between()
        .child(div().when(on, |d| d.child(card_pill(tr!("In use").into(), theme::accent().into(), theme::on_accent().into()))))
        .child(div().when(update, |d| d.child(card_pill(tr!("Update").into(), theme::warning().into(), theme::black_a(0.85)))));
    div()
        .id(id)
        .relative()
        .flex()
        .flex_col()
        .w(px(CARD_W))
        .p(px(7.))
        .rounded(px(theme::R_ITEM + 3.))
        .border_2()
        .border_color(if on { theme::accent().into() } else { theme::card_border() })
        .bg(if on { theme::accent_alpha(0.07).into() } else { theme::ink_a(0.03) })
        .when(enabled && clickable, |c| c.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.06))).on_click(on_click))
        .when(!enabled, |c| c.opacity(0.6))
        .when_some(tooltip, |c, t| c.tooltip(crate::ui::tooltip(t)))
        .child(
            div()
                .relative()
                .h(px(CARD_PICTURE_H))
                .rounded(px(8.))
                .overflow_hidden()
                .border_1()
                .border_color(theme::ink_a(0.1))
                .child(picture)
                .when(on || update, |p| p.child(pills)),
        )
        .child(
            div()
                .mt(px(8.))
                .pl(px(3.))
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.5))
                        .font_weight(theme::W_500)
                        .text_color(theme::text_primary())
                        .truncate()
                        .child(name),
                )
                .children(more),
        )
        .child(div().px(px(3.)).h(px(16.)).text_size(px(11.5)).text_color(theme::text_dim()).truncate().child(note))
        .children(overlay)
}

/// A card's "⋯": opens its menu where it was clicked (not the card's click).
fn more_button(id: SharedString, open: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded_full()
        .cursor_pointer()
        .when(open, |d| d.bg(theme::ink_a(0.1)))
        .hover(|s| s.bg(theme::ink_a(0.1)))
        .child(icon(Icon::MoreHoriz, px(16.), theme::text_muted()))
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
}

/// Over a card whose Remove was picked: what removing does, Keep and Remove.
fn remove_overlay(id: &str, text: String, keep: Stateful<Div>, remove: Stateful<Div>) -> Stateful<Div> {
    let solid: Hsla = theme::background().into();
    div()
        .id(SharedString::from(format!("theme-card-remove-{id}")))
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(theme::R_ITEM + 3.))
        .bg(Hsla { a: 0.94, ..solid })
        .border_2()
        .border_color(Hsla { a: 0.6, ..theme::danger().into() })
        // A click beside the buttons is not the card's.
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(icon(Icon::DeleteOutline, px(20.), theme::danger_text()))
        .child(div().text_size(px(12.5)).line_height(px(17.)).text_center().text_color(theme::text_primary()).child(text))
        .child(div().flex().gap(px(6.)).child(keep).child(remove))
}

/// The last card: more themes from the gallery.
fn more_tile(on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    div()
        .id("theme-card-more")
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .w(px(CARD_W))
        .h(px(CARD_PICTURE_H + 14. + 8. + 34.))
        .rounded(px(theme::R_ITEM + 3.))
        .border_2()
        .border_dashed()
        .border_color(theme::ink_a(0.14))
        .text_color(theme::text_muted())
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.04)).border_color(theme::accent_alpha(0.5)).text_color(theme::text_primary()))
        .on_click(on_click)
        .child(div().size(px(34.)).rounded_full().flex().items_center().justify_center().bg(theme::ink_a(0.06)).child(icon(
            Icon::Add,
            px(18.),
            theme::text_muted(),
        )))
        .child(div().text_size(px(13.)).font_weight(theme::W_500).child(tr!("Get more themes")))
}

impl ThemesDialog {
    /// Reads and resolves installed themes not yet cached, decoding their real
    /// WebP previews off the UI thread.
    fn load_installed_previews(&mut self, installed: &[InstalledTheme], cx: &mut Context<Self>) {
        let (data, prefs) = {
            let s = self.service.read(cx);
            (s.data_paths().clone(), s.prefs().clone())
        };
        for t in installed.iter().filter(|t| t.error.is_none()) {
            let key = preview_key(t);
            let tried = format!("{}@{key}", t.id);
            if self.installed_previews.get(&t.id).is_some_and(|p| p.key == key)
                || self.installed_loading.contains(&t.id)
                || self.installed_failed.contains(&tried)
            {
                continue;
            }
            self.installed_loading.insert(t.id.clone());
            let (id, data, options) = (t.id.clone(), data.clone(), prefs.options_of(&t.id));
            cx.spawn(async move |this, cx| {
                let read = cx
                    .background_spawn({
                        let id = id.clone();
                        async move {
                            let pkg: ThemePackage = store::load_installed(&data, &id).ok()?;
                            let author = pkg.manifest.author.clone();
                            let dark = pkg.preview.as_deref().and_then(decode_preview);
                            let light = pkg.preview_light.as_deref().and_then(decode_preview);
                            let resolved = heronite_themes::resolve(&pkg, &options, Some(store::root(&data).join(&id)));
                            Some((Arc::new(resolved), author, dark, light))
                        }
                    })
                    .await;
                this.update(cx, |d, cx| {
                    d.installed_loading.remove(&id);
                    match read {
                        Some((resolved, author, dark, light)) => {
                            crate::assets::set_theme_icons(&resolved.sha256, &resolved.icons);
                            d.installed_previews.insert(
                                id,
                                InstalledPreview {
                                    key,
                                    resolved,
                                    author,
                                    image_dark: dark.map(render_image),
                                    image_light: light.map(render_image),
                                },
                            );
                        }
                        None => {
                            d.installed_failed.insert(tried);
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Applies `look` to `appearance.json` and the live running app.
    fn apply_recommended_look(&mut self, look: LookPreset, cx: &mut Context<Self>) {
        let mut ui = theme::appearance();
        apply_look(look, &mut ui);
        let ui = ui.normalized();
        theme::set_appearance(ui);
        let app = self.service.read(cx).app_paths().clone();
        cx.background_spawn(async move {
            if let Err(err) = ui.save(&app) {
                log::warn!("saving appearance.json: {err:#}");
            }
        })
        .detach();
        self.service.update(cx, |s, cx| s.notify_changed(cx));
        cx.notify();
    }

    /// "Link folder…": picks a local theme folder to develop and live-reload.
    pub(super) fn pick_dev_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        choose_path(window, cx, true, tr!("Choose a theme folder (the one with its theme.toml)"), |d: &mut Self, p, _, cx| {
            d.service.update(cx, |s, cx| s.link_dev_folder(Some(PathBuf::from(p)), cx));
        });
    }

    /// The rows for the active theme: variant, options, recommended look,
    /// origin and actions (Update / Reload / Unlink / Remove).
    fn render_active_controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let s = self.service.read(cx);
        let (Some(pkg), Some(resolved)) = (s.active_package().cloned(), s.active_resolved().cloned()) else {
            return None;
        };
        let m = &pkg.manifest;
        let id = resolved.id.clone();
        let saved = s.prefs().options_of(&id);
        let dev = s.dev_dir().map(|p| p.to_path_buf());
        let installed = s.snapshot().installed(&id).cloned();
        let origin_text = match (&dev, &installed) {
            (Some(dir), _) => tr!("Linked folder: {path}", path = dir.display().to_string()),
            (None, Some(t)) => {
                let in_use: Vec<(String, bool)> = s.snapshot().copies.iter().map(|c| (c.url.clone(), c.builtin)).collect();
                let checkout = t.list().is_some_and(|l| s.is_checkout(l));
                let repo = t.list().is_none().then(|| t.record.as_ref().and_then(|r| words::repo_origin(&r.from))).flatten();
                repo.unwrap_or_else(|| words::origin(&origin_among(s.lists(), &in_use, t.list()), checkout))
            }
            (None, None) => String::new(),
        };
        let update = s.snapshot().updates.iter().find(|u| u.id == id).cloned();
        let svc = self.service.clone();
        let mut rows: Vec<AnyElement> = Vec::new();

        if !m.variants.is_empty() {
            let mut items: Vec<(usize, String)> = vec![(0, tr!("Default").into())];
            items.extend(m.variants.iter().enumerate().map(|(i, v)| (i + 1, v.name.clone())));
            let current = resolved.variant.as_deref().and_then(|v| m.variants.iter().position(|x| x.id == v)).map_or(0, |i| i + 1);
            let variants: Vec<String> = m.variants.iter().map(|v| v.id.clone()).collect();
            let theme_id = id.clone();
            let svc = svc.clone();
            rows.push(
                row(
                    tr!("Variant"),
                    Some(tr!("Another set of colours of the same theme.")),
                    tabs("theme-variant", &items, current, move |i, _, cx| {
                        let variant = i.checked_sub(1).and_then(|i| variants.get(i).cloned());
                        let theme_id = theme_id.clone();
                        svc.update(cx, |s, cx| s.set_variant(&theme_id, variant, cx));
                    }),
                )
                .into_any_element(),
            );
        }

        for (k, opt) in m.options.iter().enumerate() {
            let value = opt.value_of(saved.options.get(opt.id()));
            let (theme_id, key) = (id.clone(), opt.id().to_owned());
            let svc = svc.clone();
            match opt {
                OptionSpec::Switch { label, .. } => {
                    let on = value.as_bool().unwrap_or(false);
                    rows.push(
                        toggle_row(SharedString::from(format!("theme-opt-{k}")), label.clone(), None, on)
                            .on_click(move |_, _, cx| {
                                let (theme_id, key) = (theme_id.clone(), key.clone());
                                svc.update(cx, |s, cx| s.set_option(&theme_id, &key, Json::Bool(!on), cx));
                            })
                            .into_any_element(),
                    );
                }
                OptionSpec::Select { label, choices, .. } => {
                    let items: Vec<(usize, String)> = choices.iter().enumerate().map(|(i, c)| (i, c.label.clone())).collect();
                    let current = choices.iter().position(|c| Some(c.id.as_str()) == value.as_str()).unwrap_or(0);
                    let ids: Vec<String> = choices.iter().map(|c| c.id.clone()).collect();
                    rows.push(
                        row(
                            label.clone(),
                            None,
                            tabs(&format!("theme-opt-{k}"), &items, current, move |i, _, cx| {
                                let Some(choice) = ids.get(i).cloned() else { return };
                                let (theme_id, key) = (theme_id.clone(), key.clone());
                                svc.update(cx, |s, cx| s.set_option(&theme_id, &key, Json::String(choice), cx));
                            }),
                        )
                        .into_any_element(),
                    );
                }
            }
        }

        if m.look != LookPreset::default() {
            let look = m.look;
            let ui = theme::appearance();
            let mut after = ui;
            apply_look(look, &mut after);
            let set = after == ui;
            rows.push(
                row(
                    tr!("Recommended look"),
                    Some(tr!("The corners, density and covers the theme's author picked to go with it.")),
                    icon_button_sm(
                        "theme-look",
                        ButtonKind::Glass,
                        Icon::AutoAwesome,
                        if set { tr!("In use") } else { tr!("Apply theme's recommended look") },
                        !set,
                        cx.listener(move |this, _, _, cx| this.apply_recommended_look(look, cx)),
                    ),
                )
                .into_any_element(),
            );
        }

        let name = resolved.name.clone();
        let mut buttons: Vec<Stateful<Div>> = Vec::new();
        if let Some(u) = update.filter(|_| dev.is_none()) {
            let version = u.offered.to_string();
            let pick = id.clone();
            // The update's installer opens at once (from the gallery, which
            // shows it downloading, or why it could not).
            let offer = s
                .snapshot()
                .offers
                .iter()
                .find(|o| o.entry.id == id && o.list == u.list && matches!(o.state, crate::services::themes::ThemeOfferState::Update(_)))
                .cloned();
            buttons.push(button_sm("theme-update", ButtonKind::Primary, tr!("Update to {version}", version)).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.picked = Some(pick.clone());
                    this.open_community(cx);
                    if let Some(offer) = &offer {
                        this.prepare(offer, cx);
                    }
                },
            )));
        }
        if dev.is_some() {
            let svc_reload = svc.clone();
            let svc_unlink = svc.clone();
            buttons.push(
                button_sm("theme-dev-reload", ButtonKind::Glass, tr!("Reload"))
                    .on_click(move |_, _, cx| svc_reload.update(cx, |s, cx| s.reload_dev(cx))),
            );
            buttons.push(
                button_sm("theme-dev-unlink", ButtonKind::Ghost, tr!("Unlink folder"))
                    .on_click(move |_, _, cx| svc_unlink.update(cx, |s, cx| s.link_dev_folder(None, cx))),
            );
        }
        // The card above shows the version and has Remove in its menu; this
        // line says where it came from.
        let line = if origin_text.is_empty() { tr!("Version {version}", version = resolved.version.to_string()) } else { origin_text };
        // The theme's name, where it came from and what can be done with it
        // (update, reload, remove) head its options.
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(theme::W_BOLD)
                            .text_color(theme::text_primary())
                            .truncate()
                            .child(tr!("Customize {name}", name)),
                    )
                    .child(div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(line)),
            )
            .child(div().flex().flex_none().items_center().gap(px(6.)).children(buttons));
        rows.insert(0, header.into_any_element());
        if rows.len() == 1 {
            rows.push(meta_text(tr!("This theme has no options of its own.")).py(px(12.)).into_any_element());
        }
        Some(card(rows))
    }

    pub(super) fn render_installed(&mut self, height: f32, cx: &mut Context<Self>) -> Div {
        let installed = self.service.read(cx).snapshot().installed.clone();
        self.load_installed_previews(&installed, cx);

        // Decode the linked dev folder's preview off the UI thread, keyed by sha256.
        let dev_pkg = {
            let s = self.service.read(cx);
            s.dev_dir().and_then(|_| s.active_package().cloned())
        };
        if let Some(pkg) = dev_pkg {
            let sha = pkg.sha256.clone();
            let have = self.dev_preview.as_ref().map(|(s, _, _)| s.as_str()) == Some(sha.as_str());
            let loading = self.dev_preview_loading.as_deref() == Some(sha.as_str());
            if !have && !loading {
                self.dev_preview_loading = Some(sha.clone());
                let dark_bytes = pkg.preview.clone();
                let light_bytes = pkg.preview_light.clone();
                cx.spawn(async move |this, cx| {
                    let decoded = cx
                        .background_spawn(async move {
                            let dark = dark_bytes.as_deref().and_then(decode_preview);
                            let light = light_bytes.as_deref().and_then(decode_preview);
                            (dark, light)
                        })
                        .await;
                    this.update(cx, |d, cx| {
                        if d.dev_preview_loading.as_deref() == Some(sha.as_str()) {
                            d.dev_preview_loading = None;
                            d.dev_preview = Some((sha, decoded.0.map(render_image), decoded.1.map(render_image)));
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
        } else {
            self.dev_preview = None;
            self.dev_preview_loading = None;
        }

        let s = self.service.read(cx);
        let active = s.active_resolved().cloned();
        let dev = s.dev_dir().map(|p| p.to_path_buf());
        let scheme = card_scheme();
        let svc = self.service.clone();

        let mut banners: Vec<Div> = Vec::new();
        if let Some(notice) = s.crash_notice() {
            let svc = svc.clone();
            banners.push(banner(
                crash_text(notice),
                None,
                false,
                vec![button_sm("theme-crash-dismiss", ButtonKind::Glass, tr!("Dismiss"))
                    .on_click(move |_, _, cx| svc.update(cx, |s, cx| s.dismiss_crash_notice(cx)))],
            ));
        }
        if let Some(err) = s.dev_error() {
            let svc_reload = svc.clone();
            let svc_unlink = svc.clone();
            banners.push(banner(
                tr!("The linked theme folder does not read now; its last good state is drawn.").into(),
                Some(err.to_owned()),
                true,
                vec![
                    button_sm("theme-dev-error-reload", ButtonKind::Glass, tr!("Reload"))
                        .on_click(move |_, _, cx| svc_reload.update(cx, |s, cx| s.reload_dev(cx))),
                    button_sm("theme-dev-error-unlink", ButtonKind::Ghost, tr!("Unlink folder"))
                        .on_click(move |_, _, cx| svc_unlink.update(cx, |s, cx| s.link_dev_folder(None, cx))),
                ],
            ));
        }
        if s.safe_mode() {
            banners.push(banner(tr!("Safe mode: desktop themes are off until Heronite starts normally.").into(), None, false, Vec::new()));
        }

        let mut cards = div().flex().flex_wrap().gap(px(12.));
        cards = cards.child(theme_card(
            "theme-card-heronite".into(),
            Some(theme::drawn_as_theme(None, scheme, || window_picture(scheme)).into_any_element()),
            "Heronite".into(),
            tr!("Built in").into(),
            active.is_none() && dev.is_none(),
            false,
            true,
            true,
            None,
            None,
            None,
            cx.listener(|d, _, _, cx| {
                d.confirm_remove = None;
                d.card_remove = None;
                d.service.update(cx, |s, cx| s.activate_theme(None, cx));
            }),
        ));
        let updates: Vec<String> = s.snapshot().updates.iter().map(|u| u.id.clone()).collect();
        for t in &installed {
            let on = dev.is_none() && active.as_ref().is_some_and(|a| a.id == t.id);
            let update = updates.contains(&t.id);
            let cached = self.installed_previews.get(&t.id);
            let img_src = cached.and_then(|p| match scheme {
                Scheme::Light => p.image_light.as_ref().or(p.image_dark.as_ref()),
                _ => p.image_dark.as_ref().or(p.image_light.as_ref()),
            });
            let picture: Option<AnyElement> = if let Some(img) = img_src {
                Some(
                    gpui_kit::img(ImageSource::Render(img.clone()))
                        .size_full()
                        .rounded(px(8.))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                )
            } else {
                let resolved = if on { active.clone() } else { cached.map(|p| p.resolved.clone()) };
                resolved.map(|r| theme::drawn_as_theme(Some(r), scheme, || window_picture(scheme)).into_any_element())
            };
            let author = cached.map(|p| p.author.clone());
            let note = match &author {
                Some(a) => format!("{a} \u{b7} {}", t.version),
                None => t.version.clone(),
            };
            let id = t.id.clone();
            let broken = t.error.clone().map(|e| tr!("This theme does not read: {why}", why = e));
            let hint = broken.clone().or_else(|| update.then(|| tr!("A newer version is in Get more themes.").into()));
            let more = {
                let id = t.id.clone();
                let open = self.card_menu.as_ref().is_some_and(|(m, _)| *m == id);
                more_button(
                    SharedString::from(format!("theme-card-more-{id}")),
                    open,
                    cx.listener(move |d, ev: &ClickEvent, _, cx| {
                        d.card_remove = None;
                        d.card_menu = (!open).then(|| (id.clone(), ev.position()));
                        cx.notify();
                    }),
                )
            };
            let overlay = (self.card_remove.as_deref() == Some(t.id.as_str())).then(|| {
                let text = if on {
                    tr!("Remove {name}? Heronite's own look is used again.", name = t.name.clone())
                } else {
                    tr!("Remove {name}?", name = t.name.clone())
                };
                let keep = button_sm(SharedString::from(format!("theme-card-keep-{}", t.id)), ButtonKind::Glass, tr!("Keep")).on_click(
                    cx.listener(|d, _, _, cx| {
                        cx.stop_propagation();
                        d.card_remove = None;
                        cx.notify();
                    }),
                );
                let remove_id = t.id.clone();
                let remove = button_sm(SharedString::from(format!("theme-card-remove-yes-{}", t.id)), ButtonKind::Danger, tr!("Remove"))
                    .on_click(cx.listener(move |d, _, _, cx| {
                        cx.stop_propagation();
                        d.card_remove = None;
                        let remove_id = remove_id.clone();
                        d.service.update(cx, |s, cx| s.remove_installed(&remove_id, cx));
                    }));
                remove_overlay(&t.id, text, keep, remove)
            });
            cards = cards.child(theme_card(
                SharedString::from(format!("theme-card-{}", t.id)),
                picture,
                t.name.clone(),
                if broken.is_some() { tr!("Does not read").into() } else { note },
                on,
                update,
                broken.is_none(),
                broken.is_none(),
                hint,
                Some(more),
                overlay,
                cx.listener(move |d, _, _, cx| {
                    d.confirm_remove = None;
                    d.card_remove = None;
                    let id = id.clone();
                    d.service.update(cx, |s, cx| s.activate_theme(Some(id), cx));
                }),
            ));
        }
        if let (Some(dir), Some(t)) = (&dev, &active) {
            let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let dev_img = self.dev_preview.as_ref().and_then(|(_, dark, light)| match scheme {
                Scheme::Light => light.as_ref().or(dark.as_ref()),
                _ => dark.as_ref().or(light.as_ref()),
            });
            let picture = if let Some(img) = dev_img {
                gpui_kit::img(ImageSource::Render(img.clone())).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover).into_any_element()
            } else {
                theme::drawn_as_theme(Some(t.clone()), scheme, || window_picture(scheme)).into_any_element()
            };
            cards = cards.child(theme_card(
                "theme-card-dev".into(),
                Some(picture),
                t.name.clone(),
                tr!("Linked folder {folder}", folder),
                true,
                false,
                true,
                false,
                Some(dir.display().to_string()),
                None,
                None,
                |_, _, _| {},
            ));
        }

        // Broken installed themes cannot be activated, so give each one a
        // confirmed Remove flow here instead of stranding it on disk.
        let broken_rows: Vec<Div> = installed
            .iter()
            .filter_map(|t| {
                let err = t.error.as_ref()?;
                let asking = self.confirm_remove.as_deref() == Some(t.id.as_str());
                let buttons = if asking {
                    let remove_id = t.id.clone();
                    vec![
                        button_sm(SharedString::from(format!("theme-broken-keep-{}", t.id)), ButtonKind::Ghost, tr!("Keep")).on_click(
                            cx.listener(|d, _, _, cx| {
                                d.confirm_remove = None;
                                cx.notify();
                            }),
                        ),
                        button_sm(SharedString::from(format!("theme-remove-broken-{}", t.id)), ButtonKind::Danger, tr!("Remove")).on_click(
                            cx.listener(move |d, _, _, cx| {
                                d.confirm_remove = None;
                                let remove_id = remove_id.clone();
                                d.service.update(cx, |s, cx| s.remove_installed(&remove_id, cx));
                            }),
                        ),
                    ]
                } else {
                    let ask_id = t.id.clone();
                    vec![button_sm(SharedString::from(format!("theme-ask-broken-{}", t.id)), ButtonKind::Ghost, tr!("Remove\u{2026}"))
                        .on_click(cx.listener(move |d, _, _, cx| {
                            d.confirm_remove = Some(ask_id.clone());
                            cx.notify();
                        }))]
                };
                Some(banner(tr!("This theme does not read: {why}", why = format!("{} — {err}", t.name)), None, true, buttons))
            })
            .collect();

        cards = cards.child(more_tile(cx.listener(|this, _, _, cx| this.open_community(cx))));

        // Under the cards: the options of the theme in use, or what to do
        // with Heronite's own look.
        let active_controls = self.render_active_controls(cx).map(IntoElement::into_any_element).or_else(|| {
            active.is_none().then(|| {
                meta_text(tr!("Heronite's own look is in use. Pick a theme above; its options will show here."))
                    .px(px(2.))
                    .into_any_element()
            })
        });
        let scroll = self.installed_scroll.clone();
        let weak = cx.entity().downgrade();
        let scrollbar = crate::ui::scrollbar_draggable(
            "themes-installed-scrollbar",
            scroll.offset().y,
            scroll.max_offset().y,
            scroll.bounds().size.height,
            {
                let (scroll, weak) = (scroll.clone(), weak.clone());
                move |distance, _, cx| {
                    scroll.set_offset(point(px(0.), px(-distance)));
                    weak.update(cx, |_, cx| cx.notify()).ok();
                }
            },
            None,
        );
        div()
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .id("themes-installed-scroll")
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .max_h(px(height))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .on_scroll_wheel(move |_, _, cx| {
                        weak.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .pr(px(12.))
                    .children(banners)
                    .child(cards)
                    .children(broken_rows)
                    .children(active_controls),
            )
            .children(scrollbar)
    }

    pub(super) fn render_installed_footer(&mut self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap(px(8.))
            .child(icon_action_button(
                "theme-installed-file",
                ButtonKind::Ghost,
                Icon::FolderOpen,
                tr!("Install from a file\u{2026}"),
                cx.listener(|this, _, window, cx| this.pick_file(Some(Tab::Installed), window, cx)),
            ))
            .child(
                icon_action_button(
                    "theme-installed-repo",
                    ButtonKind::Ghost,
                    Icon::CloudDownload,
                    tr!("From a repository\u{2026}"),
                    cx.listener(|this, _, window, cx| this.open_repo(window, cx)),
                )
                .tooltip(crate::ui::tooltip(tr!("Install a theme from its Git repository on GitHub, GitLab, Codeberg or Bitbucket."))),
            )
            .child(
                icon_action_button(
                    "theme-installed-link",
                    ButtonKind::Ghost,
                    Icon::Link,
                    tr!("Link folder\u{2026}"),
                    cx.listener(|this, _, window, cx| this.pick_dev_folder(window, cx)),
                )
                .tooltip(crate::ui::tooltip(tr!("Work on a theme folder: Heronite draws it and draws it again each time you save."))),
            )
            .child(div().flex_1())
            .child(button("theme-installed-done", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
    }

    /// The "⋯" menu of the card it was opened on, where it was clicked:
    /// Update (when its list has a newer version), Open folder, Open
    /// repository (where its code is) and Remove.
    pub(super) fn render_card_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, at) = self.card_menu.clone()?;
        let s = self.service.read(cx);
        let t = s.snapshot().installed(&id)?.clone();
        let update = s.snapshot().updates.iter().find(|u| u.id == id).cloned();
        let offer = update.as_ref().and_then(|u| {
            s.snapshot()
                .offers
                .iter()
                .find(|o| o.entry.id == id && o.list == u.list && matches!(o.state, crate::services::themes::ThemeOfferState::Update(_)))
                .cloned()
        });
        // Where its code is: the repository it was installed from, else the
        // one its list names.
        let page = t
            .record
            .as_ref()
            .map(|r| r.from.clone())
            .filter(|f| words::repo_origin(f).is_some())
            .or_else(|| s.snapshot().offers.iter().find(|o| o.entry.id == id).and_then(|o| o.entry.repo.clone()));
        let item = |key: &str, ic: Icon, label: SharedString| {
            menu_item(SharedString::from(format!("theme-menu-{key}")), false)
                .child(icon(ic, px(17.), theme::text_muted()))
                .child(div().flex_1().min_w_0().truncate().child(label))
        };
        let mut panel = menu_panel(MENU_W);
        if let (Some(u), Some(offer)) = (update, offer) {
            let version = u.offered.to_string();
            panel = panel.child(item("update", Icon::Update, tr!("Update to {version}", version).into()).on_click(cx.listener(
                move |d, _, _, cx| {
                    d.card_menu = None;
                    d.picked = Some(offer.entry.id.clone());
                    d.open_community(cx);
                    d.prepare(&offer, cx);
                },
            )));
        }
        let dir = t.dir.clone();
        panel = panel.child(item("folder", Icon::FolderOpen, tr!("Open folder").into()).on_click(cx.listener(move |d, _, _, cx| {
            d.card_menu = None;
            if let Err(e) = heronite_platform::shell::open(&dir) {
                log::warn!("opening {}: {e}", dir.display());
            }
            cx.notify();
        })));
        if let Some(page) = page {
            panel = panel.child(item("repo", Icon::OpenInNew, tr!("Open repository").into()).on_click(cx.listener(move |d, _, _, cx| {
                d.card_menu = None;
                crate::ui::open_external(&page);
                cx.notify();
            })));
        }
        panel = panel.child(menu_separator()).child(
            menu_item("theme-menu-remove", false)
                .text_color(theme::danger_text())
                .child(icon(Icon::DeleteOutline, px(17.), theme::danger_text()))
                .child(div().flex_1().child(tr!("Remove\u{2026}")))
                .on_click(cx.listener(move |d, _, _, cx| {
                    d.card_menu = None;
                    d.card_remove = Some(id.clone());
                    cx.notify();
                })),
        );
        let at = point(at.x - px(MENU_W - 24.), at.y + px(8.));
        Some(
            deferred(
                div()
                    .id("theme-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|d, _, _, cx| {
                            d.card_menu = None;
                            cx.notify();
                        }),
                    )
                    .child(anchored().position(at).snap_to_window_with_margin(px(8.)).child(
                        div().id("theme-menu").occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(panel),
                    )),
            )
            .with_priority(40)
            .into_any_element(),
        )
    }

    /// Switches to the Community tab and ensures the lists have been read.
    pub(super) fn open_community(&mut self, cx: &mut Context<Self>) {
        self.confirm_remove = None;
        self.card_menu = None;
        self.card_remove = None;
        self.face = Face::Main(Tab::Community);
        self.lists_open = false;
        if self.service.read(cx).snapshot().read_at.is_some() {
            self.service.update(cx, |s, cx| s.refresh_lists(true, cx));
        } else {
            self.network_pending = true;
            self.service.update(cx, |s, cx| s.refresh_lists(false, cx));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use heronite_data::appearance::{Appearance, Corners, Density};
    use heronite_themes::manifest::LookPreset;

    use super::{apply_look, crash_text};

    #[test]
    fn the_crash_notice_keeps_the_theme_name() {
        assert_eq!(
            crash_text("The theme \u{201c}Neon\u{201d} made Heronite close last time, so it was turned off."),
            "The theme \u{201c}Neon\u{201d} made Heronite close last time, so it was turned off."
        );
        assert_eq!(
            crash_text("The theme in use made Heronite close last time, so it was turned off."),
            "The theme in use made Heronite close last time, so it was turned off."
        );
    }

    #[test]
    fn the_recommended_look_sets_only_what_it_names() {
        let mut a = Appearance::default();
        let before = a;
        apply_look(LookPreset { cover_corners: Some(Corners::Square), density: Some(Density::Compact), ..LookPreset::default() }, &mut a);
        assert_eq!(a.cover_corners, Corners::Square);
        assert_eq!(a.density, Density::Compact);
        assert_eq!(a.cover_hover, before.cover_hover);
        assert_eq!(a.cover_badges, before.cover_badges);
    }
}
