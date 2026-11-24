//! Settings → Appearance → Desktop themes: the themes installed, each as a
//! small window drawn in it (Heronite's own look first), a click to use
//! one; under the theme in use, its variant, its options, its recommended
//! look and where it came from (Update, Reload, Remove); then "Get more
//! themes · N more" (the gallery), "Install from a file…" and "Link
//! folder…" (a theme folder being worked on, drawn again on each save).
//!
//! The installed themes are read and resolved off the UI thread for their
//! pictures; the theme in use is the service's own. The section follows
//! the theme service, so it shows what is installed and in use as soon as
//! that changes. A theme that made the app close last time, or a linked
//! folder that does not read, is said at the top.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_themes::lists::origin_among;
use heronite_themes::manifest::{LookPreset, OptionSpec};
use heronite_themes::{store, InstalledTheme, ResolvedTheme, ThemePackage};
use serde_json::Value as Json;

use super::look::set_look;
use super::scheme::window_picture;
use super::SettingsPage;
use crate::dialogs::themes::words;
use crate::icons::Icon;
use crate::services::themes::{ThemeOfferState, ThemeService, ThemesRequest};
use crate::theme::{self, Scheme};
use crate::ui::controls::{button_sm, icon_action_button, icon_button_sm, row, tabs, toggle_row, ButtonKind};
use crate::ui::fields::{choose_path, meta_text};
use crate::ui::icon;

/// An installed theme, read and resolved for its picture.
struct Preview {
    /// What it was read for (its version and package): read again when
    /// that changes.
    key: String,
    resolved: Arc<ResolvedTheme>,
    author: String,
}

/// The section's state, kept by the Appearance section.
pub(super) struct Community {
    /// The lists' copies were read once for "· N more".
    asked: bool,
    previews: HashMap<String, Preview>,
    loading: HashSet<String>,
    /// `id@key` of the themes that could not be read (not tried again).
    failed: HashSet<String>,
    /// The theme whose Remove asks to be confirmed.
    confirm_remove: Option<String>,
    /// Follows the theme service: installed, in use, its options.
    _watch: Subscription,
}

impl Community {
    pub(super) fn new(cx: &mut Context<SettingsPage>) -> Self {
        let service = crate::services::themes(cx);
        let watch = cx.observe(&service, |_, _, cx| cx.notify());
        Self {
            asked: false,
            previews: HashMap::new(),
            loading: HashSet::new(),
            failed: HashSet::new(),
            confirm_remove: None,
            _watch: watch,
        }
    }
}

fn service(cx: &mut App) -> Entity<ThemeService> {
    crate::services::themes(cx)
}

/// What [`Preview::key`] is for `t`.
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

/// Reads and resolves the installed themes not read yet, off the UI thread.
fn load_previews(d: &mut SettingsPage, installed: &[InstalledTheme], cx: &mut Context<SettingsPage>) {
    let (data, prefs) = {
        let s = service(cx);
        let s = s.read(cx);
        (s.data_paths().clone(), s.prefs().clone())
    };
    let c = &mut d.appearance.community;
    for t in installed.iter().filter(|t| t.error.is_none()) {
        let key = preview_key(t);
        let tried = format!("{}@{key}", t.id);
        if c.previews.get(&t.id).is_some_and(|p| p.key == key) || c.loading.contains(&t.id) || c.failed.contains(&tried) {
            continue;
        }
        c.loading.insert(t.id.clone());
        let (id, data, options) = (t.id.clone(), data.clone(), prefs.options_of(&t.id));
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn({
                    let id = id.clone();
                    async move {
                        let pkg: ThemePackage = store::load_installed(&data, &id).ok()?;
                        let author = pkg.manifest.author.clone();
                        let resolved = heronite_themes::resolve(&pkg, &options, Some(store::root(&data).join(&id)));
                        Some((Arc::new(resolved), author))
                    }
                })
                .await;
            this.update(cx, |d, cx| {
                let c = &mut d.appearance.community;
                c.loading.remove(&id);
                match read {
                    Some((resolved, author)) => {
                        // Its icons, for a picture drawn in it.
                        crate::assets::set_theme_icons(&resolved.sha256, &resolved.icons);
                        c.previews.insert(id, Preview { key, resolved, author });
                    }
                    None => {
                        c.failed.insert(tried);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// A theme's card: its small window, its name and a line under it.
#[allow(clippy::too_many_arguments, reason = "one card, drawn for the built-in look and each theme")]
fn card(
    id: SharedString,
    picture: Option<Div>,
    name: String,
    note: String,
    on: bool,
    enabled: bool,
    tooltip: Option<String>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let picture = picture.unwrap_or_else(|| {
        div().size_full().flex().items_center().justify_center().bg(theme::ink_a(0.05)).child(icon(
            Icon::Palette,
            px(20.),
            theme::ink_a(0.25),
        ))
    });
    div()
        .id(id)
        .flex()
        .flex_col()
        .w(px(156.))
        .p(px(6.))
        .rounded(px(theme::R_ITEM + 2.))
        .border_2()
        .border_color(if on { theme::accent().into() } else { theme::card_border() })
        .bg(if on { theme::accent_alpha(0.06).into() } else { theme::ink_a(0.03) })
        .when(enabled, |c| c.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.06))).on_click(on_click))
        .when(!enabled, |c| c.opacity(0.6))
        .when_some(tooltip, |c, t| c.tooltip(crate::ui::tooltip(t)))
        .child(
            div().relative().h(px(78.)).rounded(px(7.)).overflow_hidden().border_1().border_color(theme::ink_a(0.08)).child(picture).when(
                on,
                |p| {
                    p.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(5.))
                            .size(px(18.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(theme::accent())
                            .child(icon(Icon::Check, px(12.), theme::on_accent())),
                    )
                },
            ),
        )
        .child(div().mt(px(7.)).px(px(2.)).text_size(px(13.)).text_color(theme::text_primary()).truncate().child(name))
        .child(div().px(px(2.)).h(px(15.)).text_size(px(11.)).text_color(theme::text_dim()).truncate().child(note))
}

/// A warning or an error over the cards, with its buttons.
fn banner(text: String, detail: Option<String>, danger: bool, buttons: Vec<Stateful<Div>>) -> Div {
    let c = if danger { theme::danger_text().into() } else { theme::readable(theme::warning()) };
    let fill: Hsla = if danger { Hsla { a: 0.08, ..theme::danger().into() } } else { Hsla { a: 0.08, ..theme::warning().into() } };
    div()
        .my(px(12.))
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

/// The service's crash notice in the user's language (its text is
/// English, with the theme's name between quotes).
fn crash_text(notice: &str) -> String {
    let name = notice.split_once('\u{201c}').and_then(|(_, rest)| rest.split_once('\u{201d}')).map(|(n, _)| n.to_owned());
    match name {
        Some(name) => tr!("The theme \u{201c}{name}\u{201d} made Heronite close last time, so it was turned off.", name),
        None => tr!("The theme in use made Heronite close last time, so it was turned off.").into(),
    }
}

/// "· 3 more", "· Nothing new on your lists", or nothing before a list was read.
fn count_line(s: &ThemeService) -> Option<String> {
    let snap = s.snapshot();
    if !snap.copies.iter().any(|c| c.index.is_some()) {
        return None;
    }
    let mut seen = HashSet::new();
    let n = snap.offers.iter().filter(|o| o.state == ThemeOfferState::New && seen.insert(o.entry.id.clone())).count();
    Some(if n == 0 { tr!("Nothing new on your lists").into() } else { trn!(n, "{n} more", "{n} more") })
}

/// The look a theme recommends applied: what it sets, the rest stays.
pub(super) fn apply_look(look: LookPreset, a: &mut heronite_data::appearance::Appearance) {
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

/// The rows of the theme in use: variant, options, recommended look, and
/// where it came from with what can be done with it.
fn active_rows(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Vec<AnyElement> {
    let svc = service(cx);
    let s = svc.read(cx);
    let (Some(pkg), Some(resolved)) = (s.active_package().cloned(), s.active_resolved().cloned()) else { return Vec::new() };
    let m = &pkg.manifest;
    let id = resolved.id.clone();
    let saved = s.prefs().options_of(&id);
    let dev = s.dev_dir().map(|p| p.to_path_buf());
    // Where it came from.
    let installed = s.snapshot().installed(&id).cloned();
    let origin_text = match (&dev, &installed) {
        (Some(dir), _) => tr!("Linked folder: {path}", path = dir.display().to_string()),
        (None, Some(t)) => {
            let in_use: Vec<(String, bool)> = s.snapshot().copies.iter().map(|c| (c.url.clone(), c.builtin)).collect();
            let checkout = t.list().is_some_and(|l| s.is_checkout(l));
            words::origin(&origin_among(s.lists(), &in_use, t.list()), checkout)
        }
        (None, None) => String::new(),
    };
    let update = s.snapshot().updates.iter().find(|u| u.id == id).map(|u| u.offered.to_string());
    let mut rows: Vec<AnyElement> = Vec::new();

    if !m.variants.is_empty() {
        let mut items: Vec<(usize, String)> = vec![(0, tr!("Default").into())];
        items.extend(m.variants.iter().enumerate().map(|(i, v)| (i + 1, v.name.clone())));
        let current = resolved.variant.as_deref().and_then(|v| m.variants.iter().position(|x| x.id == v)).map_or(0, |i| i + 1);
        let variants: Vec<String> = m.variants.iter().map(|v| v.id.clone()).collect();
        let theme_id = id.clone();
        rows.push(
            row(
                tr!("Variant"),
                Some(tr!("Another set of colours of the same theme.")),
                tabs("theme-variant", &items, current, move |i, _, cx| {
                    let variant = i.checked_sub(1).and_then(|i| variants.get(i).cloned());
                    let theme_id = theme_id.clone();
                    service(cx).update(cx, |s, cx| s.set_variant(&theme_id, variant, cx));
                }),
            )
            .into_any_element(),
        );
    }

    for (k, opt) in m.options.iter().enumerate() {
        let value = opt.value_of(saved.options.get(opt.id()));
        let (theme_id, key) = (id.clone(), opt.id().to_owned());
        match opt {
            OptionSpec::Switch { label, .. } => {
                let on = value.as_bool().unwrap_or(false);
                rows.push(
                    toggle_row(SharedString::from(format!("theme-opt-{k}")), label.clone(), None, on)
                        .on_click(move |_, _, cx| {
                            let (theme_id, key) = (theme_id.clone(), key.clone());
                            service(cx).update(cx, |s, cx| s.set_option(&theme_id, &key, Json::Bool(!on), cx));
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
                            service(cx).update(cx, |s, cx| s.set_option(&theme_id, &key, Json::String(choice), cx));
                        }),
                    )
                    .into_any_element(),
                );
            }
        }
    }

    if m.look != LookPreset::default() {
        let look = m.look;
        let ui = d.appearance.ui;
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
                    cx.listener(move |d, _, _, cx| {
                        set_look(d, cx, |a| apply_look(look, a));
                    }),
                ),
            )
            .into_any_element(),
        );
    }

    // What can be done with it.
    let name = resolved.name.clone();
    let mut buttons: Vec<Stateful<Div>> = Vec::new();
    if let Some(version) = update.filter(|_| dev.is_none()) {
        let pick = id.clone();
        buttons.push(button_sm("theme-update", ButtonKind::Primary, tr!("Update to {version}", version)).on_click(move |_, _, cx| {
            let pick = pick.clone();
            service(cx).update(cx, |s, cx| s.request_dialog(ThemesRequest::Gallery { pick: Some(pick) }, cx));
        }));
    }
    if dev.is_some() {
        buttons.push(
            button_sm("theme-dev-reload", ButtonKind::Glass, tr!("Reload"))
                .on_click(|_, _, cx| service(cx).update(cx, |s, cx| s.reload_dev(cx))),
        );
        buttons.push(
            button_sm("theme-dev-unlink", ButtonKind::Ghost, tr!("Unlink folder"))
                .on_click(|_, _, cx| service(cx).update(cx, |s, cx| s.link_dev_folder(None, cx))),
        );
    } else if installed.is_some() {
        if d.appearance.community.confirm_remove.as_deref() == Some(id.as_str()) {
            buttons.push(button_sm("theme-remove-keep", ButtonKind::Ghost, tr!("Keep")).on_click(cx.listener(|d, _, _, cx| {
                d.appearance.community.confirm_remove = None;
                cx.notify();
            })));
            let remove = id.clone();
            buttons.push(button_sm("theme-remove-yes", ButtonKind::Danger, tr!("Remove")).on_click(cx.listener(move |d, _, _, cx| {
                d.appearance.community.confirm_remove = None;
                let remove = remove.clone();
                service(cx).update(cx, |s, cx| s.remove_installed(&remove, cx));
                cx.emit(crate::pages::PageEvent::AppearanceChanged);
            })));
        } else {
            let ask = id.clone();
            buttons.push(button_sm("theme-remove", ButtonKind::Ghost, tr!("Remove\u{2026}")).on_click(cx.listener(move |d, _, _, cx| {
                d.appearance.community.confirm_remove = Some(ask.clone());
                cx.notify();
            })));
        }
    }
    let asking = d.appearance.community.confirm_remove.as_deref() == Some(id.as_str()) && dev.is_none();
    let line = if asking { tr!("Remove {name}? Heronite's own look is used again.", name) } else { origin_text };
    rows.push(
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .py(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(if asking { theme::text_primary() } else { theme::text_dim() })
                    .child(line),
            )
            .child(div().flex().flex_none().items_center().gap(px(6.)).children(buttons))
            .into_any_element(),
    );
    rows
}

/// The section: the cards (and what is wrong, over them), the rows of the
/// theme in use, then the row that gets more.
pub(super) fn group(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let svc = service(cx);
    if !d.appearance.community.asked {
        d.appearance.community.asked = true;
        svc.update(cx, |s, cx| s.refresh_lists(false, cx));
    }
    let installed = svc.read(cx).snapshot().installed.clone();
    load_previews(d, &installed, cx);
    let s = svc.read(cx);
    let active = s.active_resolved().cloned();
    let dev = s.dev_dir().map(|p| p.to_path_buf());
    let scheme = card_scheme();

    let mut banners: Vec<Div> = Vec::new();
    if let Some(notice) = s.crash_notice() {
        banners.push(banner(
            crash_text(notice),
            None,
            false,
            vec![button_sm("theme-crash-dismiss", ButtonKind::Glass, tr!("Dismiss"))
                .on_click(|_, _, cx| service(cx).update(cx, |s, cx| s.dismiss_crash_notice(cx)))],
        ));
    }
    if let Some(err) = s.dev_error() {
        banners.push(banner(
            tr!("The linked theme folder does not read now; its last good state is drawn.").into(),
            Some(err.to_owned()),
            true,
            vec![button_sm("theme-dev-error-reload", ButtonKind::Glass, tr!("Reload"))
                .on_click(|_, _, cx| service(cx).update(cx, |s, cx| s.reload_dev(cx)))],
        ));
    }
    if s.safe_mode() {
        banners.push(banner(tr!("Safe mode: desktop themes are off until Heronite starts normally.").into(), None, false, Vec::new()));
    }

    let mut cards = div().flex().flex_wrap().gap(px(10.)).py(px(14.));
    cards = cards.child(card(
        "theme-card-heronite".into(),
        Some(theme::drawn_as_theme(None, scheme, || window_picture(scheme))),
        "Heronite".into(),
        tr!("Built in").into(),
        active.is_none(),
        true,
        None,
        |_, _, cx| service(cx).update(cx, |s, cx| s.activate_theme(None, cx)),
    ));
    for t in &installed {
        let on = dev.is_none() && active.as_ref().is_some_and(|a| a.id == t.id);
        // The theme in use is drawn as it is now (its variant and options).
        let resolved = if on { active.clone() } else { d.appearance.community.previews.get(&t.id).map(|p| p.resolved.clone()) };
        let picture = resolved.map(|r| theme::drawn_as_theme(Some(r), scheme, || window_picture(scheme)));
        let author = d.appearance.community.previews.get(&t.id).map(|p| p.author.clone());
        let note = match &author {
            Some(a) => format!("{a} \u{b7} {}", t.version),
            None => t.version.clone(),
        };
        let id = t.id.clone();
        let broken = t.error.clone().map(|e| tr!("This theme does not read: {why}", why = e));
        cards = cards.child(card(
            SharedString::from(format!("theme-card-{}", t.id)),
            picture,
            t.name.clone(),
            if broken.is_some() { tr!("Does not read").into() } else { note },
            on,
            broken.is_none(),
            broken,
            move |_, _, cx| {
                let id = id.clone();
                service(cx).update(cx, |s, cx| s.activate_theme(Some(id), cx));
            },
        ));
    }
    if let (Some(dir), Some(t)) = (&dev, &active) {
        let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        cards = cards.child(card(
            "theme-card-dev".into(),
            Some(theme::drawn_as_theme(Some(t.clone()), scheme, || window_picture(scheme))),
            t.name.clone(),
            tr!("Linked folder {folder}", folder),
            true,
            true,
            Some(dir.display().to_string()),
            |_, _, _| {},
        ));
    }
    let more = count_line(s);

    let mut rows: Vec<AnyElement> = banners.into_iter().map(IntoElement::into_any_element).collect();
    rows.push(
        div()
            .flex()
            .flex_col()
            .child(cards)
            .when(installed.is_empty() && dev.is_none(), |c| {
                c.child(div().pb(px(12.)).child(meta_text(tr!(
                    "Themes change Heronite's colours, fonts, icons and even its layouts. Get one from the gallery, or install a .heronite-theme file."
                ))))
            })
            .into_any_element(),
    );
    let active_rows = active_rows(d, cx);
    let body = crate::ui::controls::card(rows.into_iter().chain(active_rows));
    div().flex().flex_col().child(body).child(more_row(more, cx))
}

/// The dashed row under the themes, as Settings → Metadata's "Get more
/// sources": the gallery, a file, or a theme folder to work on.
fn more_row(line: Option<String>, cx: &mut Context<SettingsPage>) -> Div {
    let title = tr!("Get more themes");
    let label = div()
        .relative()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w_0()
        .children(crate::ui::find::flash(title, 8.))
        .child(div().flex_none().text_size(px(14.)).text_color(theme::text_primary()).child(title))
        .children(line.map(|l| div().min_w_0().truncate().text_size(px(12.5)).text_color(theme::text_dim()).child(format!("\u{b7} {l}"))));
    let open = div()
        .id("theme-more")
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(12.))
        .cursor_pointer()
        .on_click(|_, _, cx| service(cx).update(cx, |s, cx| s.request_dialog(ThemesRequest::Gallery { pick: None }, cx)))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(32.))
                .rounded(px(9.))
                .bg(theme::accent_alpha(0.12))
                .child(icon(Icon::Add, px(18.), theme::readable(theme::accent()))),
        )
        .child(label);
    div()
        .mt(px(14.))
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(theme::R_CARD))
        .border_1()
        .border_dashed()
        .border_color(theme::ink_a(0.18))
        .hover(|s| s.bg(theme::ink_a(0.03)))
        .child(open)
        .child(icon_action_button(
            "theme-more-file",
            ButtonKind::Ghost,
            Icon::FolderOpen,
            tr!("Install from a file\u{2026}"),
            cx.listener(|_, _, window, cx| pick_file(window, cx)),
        ))
        .child(
            icon_action_button(
                "theme-more-link",
                ButtonKind::Ghost,
                Icon::Link,
                tr!("Link folder\u{2026}"),
                cx.listener(|_, _, window, cx| link_folder(window, cx)),
            )
            .tooltip(crate::ui::tooltip(tr!("Work on a theme folder: Heronite draws it and draws it again each time you save."))),
        )
}

/// "Install from a file…": the file chooser, then the installer.
fn pick_file(window: &mut Window, cx: &mut Context<SettingsPage>) {
    choose_path(window, cx, false, tr!("Choose a theme: its .heronite-theme file, or the theme.toml in its folder"), |_, p, _, cx| {
        let path = crate::dialogs::themes::package_path(&PathBuf::from(p));
        service(cx).update(cx, |s, cx| s.request_dialog(ThemesRequest::File(path), cx));
    });
}

/// "Link folder…": a theme folder to work on, drawn at once.
fn link_folder(window: &mut Window, cx: &mut Context<SettingsPage>) {
    choose_path(window, cx, true, tr!("Choose a theme folder (the one with its theme.toml)"), |_, p, _, cx| {
        service(cx).update(cx, |s, cx| s.link_dev_folder(Some(PathBuf::from(p)), cx));
    });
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
