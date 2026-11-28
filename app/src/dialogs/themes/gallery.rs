//! The gallery's face: a search field and the filters, the themes the lists
//! offer on the left (each with its preview), the picked one on the right
//! (a large preview with its dark and light sides, what it customizes,
//! where it comes from, Install / Update / Apply), and a footer that says
//! which lists were read and when. With nothing to show it says why: the
//! lists are being read, none could be read, a list is empty, or nothing
//! matches.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_themes::lists::{host_of, Origin};
use heronite_themes::{BaseScheme, ThemeListCopy};

use super::{words, Filter, ThemesDialog};
use crate::dialogs::extensions::words::read_ago;
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::services::themes::{ThemeOffer, ThemeOfferState};
use crate::theme;
use crate::ui::controls::{action_button, button, icon_action_button, tabs, ButtonKind};
use crate::ui::fields::{field_label, meta_text, search_box};
use crate::ui::icon;

/// Width of the picked theme's panel.
const PANEL_W: f32 = 360.;
/// A list entry's preview.
const THUMB_W: f32 = 136.;
const THUMB_H: f32 = 85.;

/// The cache key of `offer`'s preview for `scheme`.
pub(super) fn preview_key(offer: &ThemeOffer, scheme: BaseScheme) -> String {
    let e = &offer.entry;
    format!("{}|{}@{}:{}", offer.list, e.id, e.version, e.preview_for(scheme).sha256)
}

/// Whether `o` matches every word of `query` (name, author, id, tags or
/// description) and `filter`.
pub(super) fn matches(o: &ThemeOffer, query: &str, filter: Filter) -> bool {
    let e = &o.entry;
    let by_filter = match filter {
        Filter::All => true,
        Filter::Dark => e.schemes.contains(&BaseScheme::Dark),
        Filter::Light => e.schemes.contains(&BaseScheme::Light),
        Filter::Layouts => !e.layouts.is_empty(),
        Filter::Updates => matches!(o.state, ThemeOfferState::Update(_)),
    };
    let hay = format!("{} {} {} {} {}", e.name, e.author, e.id, e.tags.join(" "), e.description).to_lowercase();
    by_filter && query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

/// Each theme once: the first list that offers it wins (the app's own
/// list is first).
pub(super) fn unique(offers: &[ThemeOffer]) -> Vec<ThemeOffer> {
    let mut seen = HashSet::new();
    offers.iter().filter(|o| seen.insert(o.entry.id.clone())).cloned().collect()
}

/// What an entry's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Install,
    /// To the version offered.
    Update(String),
    /// Installed, not in use.
    Apply,
    /// The theme in use.
    Active,
    Unsupported,
}

pub(super) fn act_of(o: &ThemeOffer, in_use: Option<&str>) -> Act {
    match &o.state {
        ThemeOfferState::New => Act::Install,
        ThemeOfferState::Update(_) => Act::Update(o.entry.version.to_string()),
        ThemeOfferState::Installed if in_use == Some(o.entry.id.as_str()) => Act::Active,
        ThemeOfferState::Installed => Act::Apply,
        ThemeOfferState::Unsupported => Act::Unsupported,
    }
}

/// The label of an entry's button, and whether it can be pressed.
pub(super) fn act_label(act: &Act) -> (String, bool) {
    match act {
        Act::Install => (tr!("Install").into(), true),
        Act::Update(version) => (tr!("Update to {version}", version = version.clone()), true),
        Act::Apply => (tr!("Apply").into(), true),
        Act::Active => (tr!("Active").into(), false),
        Act::Unsupported => (tr!("Needs a newer Heronite").into(), false),
    }
}

/// Where the entries of one list come from, for the footer.
fn list_from(url: &str, builtin: bool, checkout: bool) -> String {
    words::origin(&words::list_origin(url, builtin), checkout)
}

/// "From the Heronite list · read today" (and "could not be read now" when
/// the copy shown is an older one).
pub(super) fn source_line(copies: &[ThemeListCopy], now: SystemTime, checkout: Option<&str>) -> Option<String> {
    let read: Vec<&ThemeListCopy> = copies.iter().filter(|c| c.index.is_some()).collect();
    let oldest = read.iter().filter_map(|c| c.read_at).min()?;
    let from = match read.as_slice() {
        [one] => list_from(&one.url, one.builtin, checkout == Some(one.url.as_str())),
        many => tr!("From {n} lists", n = many.len()),
    };
    let mut parts = vec![from, read_ago(oldest, now)];
    if read.iter().any(|c| c.error.is_some()) {
        parts.push(tr!("could not be read now").into());
    }
    Some(parts.join(" \u{b7} "))
}

/// A preview picture, or a calm placeholder while it loads (or when it
/// could not be).
fn picture(img: Option<Arc<RenderImage>>, w: f32, h: f32, radius: f32, loading: bool) -> Div {
    let frame = div()
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(px(radius))
        .overflow_hidden()
        .border_1()
        .border_color(theme::ink_a(0.1))
        .bg(theme::ink_a(0.05));
    match img {
        Some(img) => frame.child(
            gpui_kit::img(ImageSource::Render(img)).absolute().inset_0().size_full().rounded(px(radius)).object_fit(ObjectFit::Cover),
        ),
        None => frame.flex().items_center().justify_center().child(icon(
            Icon::Palette,
            px((h * 0.3).clamp(16., 36.)),
            theme::ink_a(if loading { 0.16 } else { 0.28 }),
        )),
    }
}

/// The badges of an entry: its schemes (`schemes`: where nothing else says
/// them; the list's filters and the preview's Dark / Light do), a custom
/// layout and an update.
fn badges(o: &ThemeOffer, schemes: bool) -> Vec<Div> {
    let e = &o.entry;
    let mut out: Vec<Div> = if schemes { e.schemes.iter().map(|s| tag_pill(words::scheme(*s))).collect() } else { Vec::new() };
    if !e.layouts.is_empty() {
        out.push(status_pill(tr!("Custom layout"), theme::accent()));
    }
    if let ThemeOfferState::Update(have) = &o.state {
        out.push(status_pill(tr!("{have} installed", have = have.clone()), theme::warning()));
    }
    out
}

impl ThemesDialog {
    fn render_filters(&self, offers: &[ThemeOffer], cx: &mut Context<Self>) -> Div {
        let updates = offers.iter().filter(|o| matches!(o.state, ThemeOfferState::Update(_))).count();
        let mut pills: Vec<(Filter, String)> = vec![
            (Filter::All, tr!("All {n}", n = offers.len())),
            (Filter::Dark, tr!("Dark").into()),
            (Filter::Light, tr!("Light").into()),
            (Filter::Layouts, tr!("Custom layout").into()),
        ];
        if updates > 0 {
            pills.push((Filter::Updates, tr!("Updates {n}", n = updates)));
        }
        let mut row = div().flex().flex_wrap().items_center().gap(px(4.));
        for (i, (filter, label)) in pills.into_iter().enumerate() {
            let on = self.filter == filter;
            let update = filter == Filter::Updates;
            row = row.child(
                div()
                    .id(("theme-filter", i))
                    .px(px(11.))
                    .py(px(5.))
                    .rounded_full()
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme::seg_active()).text_color(theme::text_bright()))
                    .when(!on && update, |d| d.bg(theme::accent_alpha(0.12)).text_color(theme::readable(theme::accent())))
                    .when(!on && !update, |d| {
                        d.text_color(theme::text_muted()).hover(|s| s.bg(theme::ink_a(0.06)).text_color(theme::text_primary()))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = filter;
                        cx.notify();
                    })),
            );
        }
        div().flex().items_center().gap(px(12.)).child(div().w(px(260.)).flex_none().child(search_box(&self.query))).child(row)
    }

    fn entry_button(&self, o: &ThemeOffer, act: &Act, small: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let busy = self.preparing.as_deref() == Some(o.entry.id.as_str());
        let (label, enabled) = act_label(act);
        let label = if busy { tr!("Downloading\u{2026}").to_string() } else { label };
        let enabled = enabled && self.preparing.is_none();
        let kind = match (small, act) {
            (_, Act::Active) => ButtonKind::Ghost,
            (true, _) => ButtonKind::Glass,
            (false, _) => ButtonKind::Primary,
        };
        let offer = o.clone();
        let act2 = act.clone();
        let id = SharedString::from(format!("theme-{}-{}", if small { "row" } else { "go" }, o.entry.id));
        let go = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            if !enabled {
                return;
            }
            this.picked = Some(offer.entry.id.clone());
            match act2 {
                Act::Install | Act::Update(_) => this.prepare(&offer, cx),
                Act::Apply => this.apply(Some(offer.entry.id.clone()), cx),
                Act::Active | Act::Unsupported => {}
            }
        });
        if small {
            action_button(id, kind, label, enabled, go)
        } else {
            let ic = match act {
                Act::Update(_) => Icon::Update,
                Act::Apply | Act::Active => Icon::Check,
                _ => Icon::Download,
            };
            icon_action_button(id, kind, ic, label, go).when(!enabled, |b| b.opacity(0.45).cursor_not_allowed())
        }
    }

    fn render_entry(&self, o: &ThemeOffer, picked: bool, in_use: Option<&str>, cx: &mut Context<Self>) -> Stateful<Div> {
        let e = &o.entry;
        let mut meta = format!("{} \u{b7} {}", e.author, e.version);
        // The list's host, unless it is the Heronite list or one on this computer.
        if matches!(words::list_origin(&o.list, o.builtin), Origin::List(_)) {
            meta = format!("{meta} \u{b7} {}", host_of(&o.list));
        }
        let key = preview_key(o, e.base);
        let thumb = picture(self.previews.get(&key).cloned(), THUMB_W, THUMB_H, 10., self.previews_loading.contains(&key));
        let act = act_of(o, in_use);
        let id = e.id.clone();
        div()
            .id(SharedString::from(format!("theme-entry-{}", e.id)))
            .flex()
            .items_center()
            .gap(px(14.))
            .p(px(12.))
            .rounded(px(14.))
            .border_1()
            .cursor_pointer()
            .when(picked, |d| d.bg(theme::accent_alpha(0.07)).border_color(theme::accent_alpha(0.45)))
            .when(!picked, |d| d.bg(theme::ink_a(0.03)).border_color(theme::ink_a(0.08)).hover(|s| s.bg(theme::ink_a(0.05))))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picked = Some(id.clone());
                cx.notify();
            }))
            .child(thumb)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(div().min_w_0().text_size(px(15.)).text_color(theme::text_primary()).truncate().child(e.name.clone()))
                            .when(act == Act::Active, |d| d.child(icon(Icon::Check, px(14.), theme::readable(theme::accent())))),
                    )
                    .child(div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(meta))
                    .child(
                        div()
                            .mt(px(2.))
                            .text_size(px(12.5))
                            .line_height(px(17.))
                            .text_color(theme::text_muted())
                            .line_clamp(2)
                            .child(e.description.clone()),
                    )
                    .children({
                        let b = badges(o, false);
                        (!b.is_empty()).then(|| div().mt(px(5.)).flex().flex_wrap().items_center().gap(px(6.)).children(b))
                    }),
            )
            .child(div().flex_none().child(self.entry_button(o, &act, true, cx)))
    }

    /// "Customizes": its schemes, the layouts it replaces, its variants and options.
    fn customizes(o: &ThemeOffer) -> Div {
        let e = &o.entry;
        let mut pills = div().flex().flex_wrap().gap(px(6.));
        let colours = match e.schemes.as_slice() {
            [one] => tr!("{scheme} colours", scheme = words::scheme(*one)),
            _ => tr!("Dark and light colours").into(),
        };
        pills = pills.child(tag_pill(colours));
        for l in &e.layouts {
            pills = pills.child(tag_pill(words::layout(*l)));
        }
        if !e.variants.is_empty() {
            pills = pills.child(tag_pill(trn!(e.variants.len(), "{n} variant", "{n} variants")));
        }
        if !e.options.is_empty() {
            pills = pills.child(tag_pill(trn!(e.options.len(), "{n} option", "{n} options")));
        }
        div().flex().flex_col().gap(px(6.)).child(field_label(tr!("Customizes"))).child(pills)
    }

    fn render_panel(&self, o: &ThemeOffer, in_use: Option<&str>, checkout: bool, cx: &mut Context<Self>) -> Div {
        let e = &o.entry;
        let origin = words::list_origin(&o.list, o.builtin);
        let has_light = e.preview_light.is_some();
        let scheme = if has_light && self.light_preview {
            BaseScheme::Light
        } else if has_light {
            BaseScheme::Dark
        } else {
            e.base
        };
        let key = preview_key(o, scheme);
        let w = PANEL_W - 36.;
        let big = picture(self.previews.get(&key).cloned(), w, w * 10. / 16., 12., self.previews_loading.contains(&key));
        let toggle = has_light.then(|| {
            let this = cx.entity().downgrade();
            tabs("theme-preview-scheme", &[(false, tr!("Dark")), (true, tr!("Light"))], self.light_preview, move |on, _, cx| {
                this.update(cx, |d, cx| {
                    d.light_preview = on;
                    cx.notify();
                })
                .ok();
            })
        });
        let mut about = div().flex().flex_wrap().gap(px(6.));
        if let Some(l) = &e.license {
            about = about.child(tag_pill(l.clone()));
        }
        for t in &e.tags {
            about = about.child(tag_pill(t.clone()));
        }
        let trust_c = if words::cautious(&origin) { theme::readable(theme::warning()) } else { theme::text_muted().into() };
        let trust = div()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(div().pt(px(1.)).child(icon(if words::cautious(&origin) { Icon::Warning } else { Icon::Check }, px(14.), trust_c)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(div().text_size(px(12.5)).text_color(theme::text_primary()).child(words::origin(&origin, checkout)))
                    .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_dim()).child(words::guarantee(&origin)))
                    // Where its code is, at the version listed.
                    .children(e.repo.as_deref().map(|repo| crate::ui::source_link("theme-source", repo).mt(px(4.)))),
            );
        let homepage = e.homepage.clone().map(|link| {
            let shown = link.clone();
            div()
                .id("theme-homepage")
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.5))
                .text_color(theme::readable(theme::accent()))
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .on_click(move |_, _, _| crate::ui::open_external(&link))
                .child(tr!("Homepage"))
                .child(icon(Icon::OpenInNew, px(13.), theme::readable(theme::accent())))
                .tooltip(crate::ui::tooltip(shown))
        });
        let error = self.entry_error.as_ref().filter(|(id, _)| *id == e.id).map(|(_, err)| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::danger_text()).child(words::error(err)))
                .children(words::detail(err).map(|d| div().text_size(px(11.5)).text_color(theme::text_dim()).child(d)))
        });
        let act = act_of(o, in_use);
        let use_default = (act == Act::Active).then(|| {
            button("theme-use-default", ButtonKind::Glass, tr!("Use default theme"))
                .on_click(cx.listener(|this, _, _, cx| this.apply(None, cx)))
        });
        let content = div()
            .id("theme-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(14.))
            .p(px(18.))
            .pb(px(10.))
            .overflow_y_scroll()
            .child(div().flex().flex_col().gap(px(8.)).child(big).children(toggle))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(theme::W_BOLD)
                            .text_color(theme::text_primary())
                            .truncate()
                            .child(e.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_dim())
                            .truncate()
                            .child(format!("{} \u{b7} {}", e.author, e.version)),
                    ),
            )
            .child(div().flex().flex_wrap().gap(px(6.)).children(badges(o, !has_light)))
            .child(div().text_size(px(13.)).line_height(px(19.)).text_color(theme::text_primary()).child(e.description.clone()))
            .child(Self::customizes(o))
            .when(e.license.is_some() || !e.tags.is_empty(), |d| d.child(about));
        // The button stays in view however long the panel is.
        let foot = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(12.))
            .px(px(18.))
            .py(px(14.))
            .border_t_1()
            .border_color(theme::ink_a(0.08))
            .child(trust)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(div().flex().items_center().gap(px(8.)).child(self.entry_button(o, &act, false, cx)).children(use_default))
                    .children(homepage),
            )
            .children(error);
        div()
            .flex()
            .flex_col()
            .rounded(px(16.))
            .bg(theme::ink_a(0.03))
            .border_1()
            .border_color(theme::ink_a(0.08))
            .overflow_hidden()
            .child(content)
            .child(foot)
    }

    /// Why there is nothing to list, with what can be done.
    fn render_empty(&self, copies: &[ThemeListCopy], reading: bool, cx: &mut Context<Self>) -> Div {
        let col = div().flex().flex_col().items_center().justify_center().gap(px(10.)).size_full().px(px(40.));
        let title = |t: String| div().text_size(px(16.)).text_color(theme::text_primary()).child(t);
        let none_read = copies.iter().all(|c| c.index.is_none());
        if (reading && none_read) || copies.is_empty() {
            return col.child(meta_text(tr!("Reading the lists\u{2026}")));
        }
        if none_read {
            let error = copies.iter().find_map(|c| c.error.as_ref());
            let detail = error.and_then(words::list_detail);
            return col
                .child(icon(Icon::WifiOff, px(28.), theme::text_dim()))
                .child(title(tr!("Could not read the list").into()))
                .children(error.map(|e| meta_text(words::list_error(e))))
                .children(detail.map(|d| div().text_size(px(11.5)).text_color(theme::text_dim()).child(d)))
                .child(meta_text(tr!("You can still install a theme from a file.")))
                .child(div().flex().gap(px(8.)).mt(px(6.)).child(
                    button("theme-retry", ButtonKind::Glass, tr!("Try again")).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ));
        }
        col.child(icon(Icon::Inbox, px(28.), theme::text_dim()))
            .child(title(tr!("No themes here yet").into()))
            .child(meta_text(tr!("The lists in use offer no theme. Themes show here once someone adds them to a list.")))
    }

    pub(super) fn render_gallery(&mut self, height: f32, cx: &mut Context<Self>) -> Div {
        let (snapshot, reading) = {
            let s = self.service.read(cx);
            (s.snapshot().clone(), s.reading())
        };
        let service = self.service.clone();
        let checkout_of = move |url: &str, cx: &App| service.read(cx).is_checkout(url);
        let in_use = self.in_use(cx);
        let offers = unique(&snapshot.offers);
        let query = self.query.read(cx).value().to_string();
        let visible: Vec<ThemeOffer> = offers.iter().filter(|o| matches(o, &query, self.filter)).cloned().collect();
        let picked = self.picked.as_deref().and_then(|id| visible.iter().find(|o| o.entry.id == id)).or(visible.first()).cloned();
        // The previews shown, fetched once each.
        for o in &visible {
            self.want_preview(o, o.entry.base, cx);
        }
        if let Some(o) = &picked {
            if o.entry.preview_light.is_some() {
                self.want_preview(o, if self.light_preview { BaseScheme::Light } else { BaseScheme::Dark }, cx);
            }
        }
        // Only a list that could not be read again has something to say here.
        let head = div().flex().flex_col().gap(px(4.)).children(
            snapshot.copies.iter().filter(|c| c.index.is_some() && c.error.is_some()).map(|c| {
                let e = c.error.as_ref().map(words::list_error).unwrap_or_default();
                let list = words::list_name(&c.url, c.builtin, checkout_of(&c.url, cx));
                div().text_size(px(12.)).text_color(theme::readable(theme::warning())).child(tr!(
                    "{list}: {why} Showing the copy read before.",
                    list,
                    why = e
                ))
            }),
        );
        let mut body = div().flex().flex_col().gap(px(14.)).child(head);
        if self.lists_open {
            return body.child(div().h(px(height)).child(self.render_lists(&snapshot, cx)));
        }
        let columns = div().flex().gap(px(18.)).h(px(height));
        if offers.is_empty() {
            return body.child(columns.child(self.render_empty(&snapshot.copies, reading, cx)));
        }
        body = body.child(self.render_filters(&offers, cx));
        let mut list = div().id("theme-list").flex().flex_col().gap(px(10.)).flex_1().min_w_0().overflow_y_scroll().pr(px(4.));
        if visible.is_empty() {
            list = list.child(meta_text(tr!("No theme matches.")).p(px(14.)));
        }
        for o in &visible {
            let on = picked.as_ref().is_some_and(|p| p.entry.id == o.entry.id);
            list = list.child(self.render_entry(o, on, in_use.as_deref(), cx));
        }
        let panel = picked.as_ref().map(|o| {
            let checkout = checkout_of(&o.list, cx);
            self.render_panel(o, in_use.as_deref(), checkout, cx).w(px(PANEL_W)).flex_none()
        });
        body.child(columns.child(list).children(panel))
    }

    pub(super) fn render_gallery_footer(&mut self, cx: &mut Context<Self>) -> Div {
        let (copies, reading, checkout) = {
            let s = self.service.read(cx);
            let checkout = s.snapshot().copies.iter().find(|c| s.is_checkout(&c.url)).map(|c| c.url.clone());
            (s.snapshot().copies.clone(), s.reading(), checkout)
        };
        let line = if reading {
            Some(tr!("Reading the lists\u{2026}").to_string())
        } else {
            source_line(&copies, SystemTime::now(), checkout.as_deref())
        };
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(theme::text_dim()).children(line))
            .child(
                icon_action_button(
                    "theme-refresh",
                    ButtonKind::Ghost,
                    Icon::Refresh,
                    tr!("Refresh"),
                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                )
                .when(reading, |b| b.opacity(0.45)),
            )
            .child(icon_action_button(
                "theme-file",
                ButtonKind::Ghost,
                Icon::FolderOpen,
                tr!("Install from a file\u{2026}"),
                cx.listener(|this, _, window, cx| this.pick_file(Some(super::Tab::Community), window, cx)),
            ))
            .child(icon_action_button(
                "theme-lists",
                ButtonKind::Ghost,
                Icon::Link,
                tr!("Lists\u{2026}"),
                cx.listener(|this, _, _, cx| {
                    this.lists_open = !this.lists_open;
                    cx.notify();
                }),
            ))
            .child(button("theme-done", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use heronite_themes::lists::ListError;
    use heronite_themes::{index, ThemeListCopy, HERONITE_THEMES_LIST};

    use super::{act_label, act_of, matches, source_line, unique, Act, Filter};
    use crate::services::themes::{ThemeOffer, ThemeOfferState};

    fn offers() -> Vec<ThemeOffer> {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/themes/tests/fixtures/showcase/index.json")).unwrap();
        index::parse(&bytes)
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| {
                let state = match entry.id.as_str() {
                    "bento-grid" => ThemeOfferState::Update("0.0.1".into()),
                    "classic-client" => ThemeOfferState::Installed,
                    _ => ThemeOfferState::New,
                };
                ThemeOffer { list: HERONITE_THEMES_LIST.into(), builtin: true, entry, state }
            })
            .collect()
    }

    fn ids(query: &str, filter: Filter) -> Vec<String> {
        offers().iter().filter(|o| matches(o, query, filter)).map(|o| o.entry.id.clone()).collect()
    }

    #[test]
    fn the_filters_and_the_search_narrow_the_themes() {
        assert_eq!(ids("", Filter::All).len(), 3);
        assert_eq!(ids("", Filter::Updates), ["bento-grid"]);
        assert_eq!(ids("", Filter::Light), ["bento-grid", "frosted-glass"], "Classic Client is dark only");
        assert!(ids("", Filter::Layouts).contains(&"bento-grid".to_owned()));
        assert_eq!(ids("BENT", Filter::All), ["bento-grid"], "the name, any case");
        assert!(ids("bento nothing-like-this", Filter::All).is_empty(), "every word must match");
    }

    #[test]
    fn a_theme_listed_twice_shows_once() {
        let mut all = offers();
        let mut again = all[0].clone();
        again.list = "https://example.org/themes.json".into();
        all.push(again);
        assert_eq!(unique(&all).len(), 3);
        assert_eq!(unique(&all)[0].list, HERONITE_THEMES_LIST);
    }

    #[test]
    fn the_button_says_what_it_does() {
        let all = offers();
        let classic = all.iter().find(|o| o.entry.id == "classic-client").unwrap();
        assert_eq!(act_of(classic, None), Act::Apply);
        assert_eq!(act_of(classic, Some("classic-client")), Act::Active);
        assert!(!act_label(&Act::Active).1);
        assert!(!act_label(&Act::Unsupported).1);
        assert_eq!(act_label(&Act::Install), ("Install".into(), true));
        assert_eq!(act_label(&Act::Update("1.1.0".into())), ("Update to 1.1.0".into(), true));
    }

    #[test]
    fn the_footer_says_where_the_list_came_from_and_when() {
        let now = SystemTime::now();
        let index = Some(index::parse(br#"{"index": 1, "type": "themes", "themes": []}"#).unwrap());
        let own = ThemeListCopy { url: HERONITE_THEMES_LIST.into(), builtin: true, index: index.clone(), read_at: Some(now), error: None };
        assert_eq!(source_line(std::slice::from_ref(&own), now, None).as_deref(), Some("From the Heronite list \u{b7} read today"));
        let old = ThemeListCopy {
            read_at: Some(now - Duration::from_secs(3 * 86_400)),
            error: Some(ListError::Unreachable("x".into())),
            ..own.clone()
        };
        assert_eq!(
            source_line(std::slice::from_ref(&old), now, None).as_deref(),
            Some("From the Heronite list \u{b7} read 3 days ago \u{b7} could not be read now")
        );
        let path = "/src/heronite/extensions/themes/index.json";
        let checkout = ThemeListCopy { url: path.into(), ..own.clone() };
        assert_eq!(
            source_line(std::slice::from_ref(&checkout), now, Some(path)).as_deref(),
            Some("From this copy of the repository \u{b7} read today")
        );
        let none = ThemeListCopy { index: None, read_at: None, error: Some(ListError::Status(404)), ..own };
        assert_eq!(source_line(&[none], now, None), None);
    }
}
