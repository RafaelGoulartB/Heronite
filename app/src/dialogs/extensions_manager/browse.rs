//! Face 1 (Browse / Gallery tab) of [`ExtensionsManagerDialog`]:
//! searchable, filterable list of extensions offered by `extensions/index.json`
//! lists, split with a detail pane showing description, author, OS
//! compatibility, risk level, hosts, and Install / Update / Installed action.

use std::collections::HashSet;
use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::index::IndexEntry;
use heronite_ext::manifest::Os;
use heronite_ext::RiskLevel;
use heronite_i18n::tr;

use super::{BrowseFilter, ExtensionsManagerDialog, ExtensionsModalTab, Face};
use crate::dialogs::extensions::words::read_ago;
use crate::icons::Icon;
use crate::pages::settings::extensions::risk_pill;
use crate::pages::{status_pill, tag_pill};
use crate::theme;
use crate::ui::controls::{action_button, button, icon_action_button, ButtonKind};
use crate::ui::fields::{field_label, meta_text, search_box};
use crate::ui::icon;

const DETAIL_W: f32 = 360.;

#[derive(Clone)]
struct BrowseOffer {
    list_key: String,
    list_name: String,
    is_official: bool,
    entry: IndexEntry,
    installed_version: Option<String>,
    has_update: bool,
    runs_here: bool,
    /// Why the list revokes this version, one line: it is not offered.
    revoked: Option<String>,
    /// The list is a file on this computer: an installed version can be
    /// installed again (the author's own iteration).
    local: bool,
}

impl BrowseOffer {
    fn risk(&self) -> RiskLevel {
        self.entry.risk_summary.level.unwrap_or(RiskLevel::Low)
    }
}

fn matches_filter(o: &BrowseOffer, query: &str, filter: BrowseFilter) -> bool {
    let by_filter = match filter {
        BrowseFilter::All => true,
        BrowseFilter::Updates => o.has_update,
        BrowseFilter::Installed => o.installed_version.is_some(),
    };
    if !by_filter {
        return false;
    }
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let hay = format!("{} {} {} {}", o.entry.name, o.entry.author, o.entry.id, o.entry.description).to_lowercase();
    q.split_whitespace().all(|w| hay.contains(w))
}

fn os_label(os: Os) -> &'static str {
    match os {
        Os::Linux => "Linux",
        Os::Windows => "Windows",
    }
}

impl ExtensionsManagerDialog {
    fn collect_offers(&self, cx: &App) -> Vec<BrowseOffer> {
        let s = self.service.read(cx);
        let own_key = s.lists().own_key();
        let installed = s.installed();
        let updates = s.updates();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for copy in &s.lists().copies {
            let Some(index) = &copy.index else { continue };
            let is_official = copy.key == own_key;
            let list_name =
                index.name.clone().unwrap_or_else(|| if is_official { tr!("The Heronite list").into() } else { copy.key.clone() });
            for entry in &index.entries {
                if !seen.insert(entry.id.clone()) {
                    continue;
                }
                let installed_version = installed.iter().find(|i| i.id == entry.id).and_then(|i| {
                    i.manifest.as_ref().map(|m| m.version.to_string()).or_else(|| i.record.as_ref().map(|r| r.version.clone()))
                });
                let has_update = updates.iter().any(|u| u.id == entry.id);
                let runs_here = entry.runs_here();
                let revoked = index.revocation(&entry.id, &entry.version.to_string()).map(|r| {
                    let reason = heronite_package::id::one_line(&r.reason);
                    if reason.is_empty() {
                        tr!("withdrawn by its list").to_owned()
                    } else {
                        reason
                    }
                });
                out.push(BrowseOffer {
                    list_key: copy.key.clone(),
                    list_name: list_name.clone(),
                    is_official,
                    entry: entry.clone(),
                    installed_version,
                    has_update,
                    runs_here,
                    revoked,
                    local: heronite_package::lists::is_local(&copy.key),
                });
            }
        }
        out
    }

    pub(super) fn render_browse(&self, height: f32, cx: &mut Context<Self>) -> Div {
        let (reading, copies_empty, all_failed, first_err) = {
            let s = self.service.read(cx);
            let copies = &s.lists().copies;
            (
                s.lists().reading,
                copies.is_empty(),
                !copies.is_empty() && copies.iter().all(|c| c.index.is_none()),
                copies.iter().find_map(|c| c.error.clone()),
            )
        };
        let offers = self.collect_offers(cx);

        if offers.is_empty() {
            return self.render_browse_empty(height, reading, copies_empty, all_failed, first_err, cx);
        }

        let query = self.query.read(cx).value().to_string();
        let visible: Vec<BrowseOffer> = offers.iter().filter(|o| matches_filter(o, &query, self.filter)).cloned().collect();
        let picked = self
            .picked
            .as_ref()
            .and_then(|(lk, id)| visible.iter().find(|o| o.list_key == *lk && o.entry.id == *id))
            .or_else(|| visible.first())
            .cloned();

        let filter_bar = self.render_browse_filters(&offers, cx);
        let mut list = div().id("ext-browse-list").flex().flex_col().gap(px(10.)).flex_1().min_w_0().overflow_y_scroll().pr(px(4.));

        if visible.is_empty() {
            list = list.child(meta_text(tr!("No extensions match your filter.")).p(px(14.)));
        }
        for o in &visible {
            let selected = picked.as_ref().is_some_and(|p| p.list_key == o.list_key && p.entry.id == o.entry.id);
            list = list.child(self.render_browse_row(o, selected, cx));
        }
        list = list.children(self.render_list_warnings(cx));

        let detail = picked.as_ref().map(|o| self.render_browse_detail(o, cx).w(px(DETAIL_W)).flex_none());

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(filter_bar)
            .child(div().flex().gap(px(16.)).h(px(height - 52.)).child(list).children(detail))
    }

    fn render_browse_empty(
        &self,
        height: f32,
        reading: bool,
        copies_empty: bool,
        all_failed: bool,
        first_err: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let col = div().h(px(height)).flex().flex_col().items_center().justify_center().gap(px(10.)).px(px(40.));

        if reading || (copies_empty && !all_failed) {
            return col.child(meta_text(tr!("Reading the extension lists\u{2026}")));
        }
        if all_failed {
            return col
                .child(icon(Icon::WifiOff, px(28.), theme::text_dim()))
                .child(div().text_size(px(15.)).text_color(theme::text_primary()).child(tr!("Could not read the extension list")))
                .children(first_err.map(|e| div().text_size(px(12.)).text_color(theme::text_dim()).child(e)))
                .child(meta_text(tr!("You can still install an extension from a local .heronite-ext file.")))
                .child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .gap(px(8.))
                        .child(button("ext-browse-retry", ButtonKind::Glass, tr!("Try again")).on_click(cx.listener(|this, _, _, cx| {
                            this.service.update(cx, |s, cx| s.fetch_lists(cx));
                        })))
                        .child(
                            button("ext-browse-file-fallback", ButtonKind::Glass, tr!("Install from file\u{2026}"))
                                .on_click(cx.listener(|this, _, window, cx| this.pick_file(ExtensionsModalTab::Browse, window, cx))),
                        ),
                );
        }
        col.child(icon(Icon::Inbox, px(28.), theme::text_dim()))
            .child(div().text_size(px(15.)).text_color(theme::text_primary()).child(tr!("No extensions listed yet")))
            .child(meta_text(tr!("The extension lists currently in use contain no entries. Add another list or install from a file.")))
            .children(self.render_list_warnings(cx))
    }

    /// What the lists left out of themselves (entries that did not check),
    /// so a missing extension is not a mystery.
    fn render_list_warnings(&self, cx: &App) -> Option<Div> {
        let s = self.service.read(cx);
        let own_key = s.lists().own_key();
        let mut out = div().flex().flex_col().gap(px(8.)).p(px(14.)).rounded(px(12.)).bg(Hsla { a: 0.08, ..theme::warning().into() });
        let mut any = false;
        for copy in &s.lists().copies {
            let Some(index) = copy.index.as_ref().filter(|i| !i.warnings.is_empty()) else { continue };
            let name =
                index.name.clone().unwrap_or_else(|| if copy.key == own_key { tr!("The Heronite list").into() } else { copy.key.clone() });
            any = true;
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.5))
                            .font_weight(theme::W_500)
                            .text_color(theme::readable(theme::warning()))
                            .child(icon(Icon::Warning, px(14.), theme::readable(theme::warning())))
                            .child(tr!("Left out of {list}", list = name)),
                    )
                    .children(index.warnings.iter().map(|w| meta_text(w.clone()))),
            );
        }
        any.then_some(out)
    }

    fn render_browse_filters(&self, offers: &[BrowseOffer], cx: &mut Context<Self>) -> Div {
        let updates = offers.iter().filter(|o| o.has_update).count();
        let installed = offers.iter().filter(|o| o.installed_version.is_some()).count();
        let mut pills: Vec<(BrowseFilter, String)> = vec![(BrowseFilter::All, tr!("All {n}", n = offers.len()))];
        if updates > 0 {
            pills.push((BrowseFilter::Updates, tr!("Updates {n}", n = updates)));
        }
        if installed > 0 {
            pills.push((BrowseFilter::Installed, tr!("Installed {n}", n = installed)));
        }
        let mut row = div().flex().flex_wrap().items_center().gap(px(4.));
        for (i, (f, label)) in pills.into_iter().enumerate() {
            let on = self.filter == f;
            row = row.child(
                div()
                    .id(("ext-browse-filter", i))
                    .px(px(11.))
                    .py(px(5.))
                    .rounded_full()
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme::seg_active()).text_color(theme::text_bright()))
                    .when(!on, |d| d.text_color(theme::text_muted()).hover(|s| s.bg(theme::ink_a(0.06)).text_color(theme::text_primary())))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = f;
                        cx.notify();
                    })),
            );
        }
        div().flex().items_center().gap(px(12.)).child(div().w(px(260.)).flex_none().child(search_box(&self.query))).child(row)
    }

    fn render_browse_row(&self, o: &BrowseOffer, selected: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let e = &o.entry;
        let busy = self.downloading.as_deref() == Some(e.id.as_str());
        let (lk_pick, id_pick) = (o.list_key.clone(), e.id.clone());
        let (lk_dl, id_dl) = (o.list_key.clone(), e.id.clone());

        let (btn_label, btn_enabled, btn_kind): (String, bool, ButtonKind) = if busy {
            (tr!("Downloading\u{2026}").into(), false, ButtonKind::Glass)
        } else if o.revoked.is_some() {
            (tr!("Revoked").into(), false, ButtonKind::Ghost)
        } else if !o.runs_here {
            (tr!("Incompatible").into(), false, ButtonKind::Ghost)
        } else if o.has_update {
            (tr!("Update").into(), self.downloading.is_none(), ButtonKind::Primary)
        } else if o.installed_version.is_some() && o.local {
            (tr!("Reinstall").into(), self.downloading.is_none(), ButtonKind::Glass)
        } else if o.installed_version.is_some() {
            (tr!("Installed").into(), false, ButtonKind::Ghost)
        } else {
            (tr!("Install").into(), self.downloading.is_none(), ButtonKind::Glass)
        };

        let mut badges = div().mt(px(4.)).flex().flex_wrap().items_center().gap(px(6.)).children(risk_pill(o.risk()));
        if let Some(ver) = &o.installed_version {
            badges = badges.child(if o.has_update {
                status_pill(tr!("v{ver} installed", ver = ver.clone()), theme::warning())
            } else {
                status_pill(tr!("Installed"), theme::success())
            });
        }
        if o.revoked.is_some() {
            badges = badges.child(status_pill(tr!("Revoked"), theme::danger()));
        }
        if !o.runs_here {
            badges = badges.child(status_pill(tr!("Unsupported OS or API"), theme::danger()));
        }

        div()
            .id(SharedString::from(format!("ext-offer-{}", e.id)))
            .flex()
            .items_center()
            .gap(px(14.))
            .p(px(12.))
            .rounded(px(14.))
            .border_1()
            .cursor_pointer()
            .when(selected, |d| d.bg(theme::accent_alpha(0.07)).border_color(theme::accent_alpha(0.45)))
            .when(!selected, |d| d.bg(theme::ink_a(0.03)).border_color(theme::ink_a(0.08)).hover(|s| s.bg(theme::ink_a(0.05))))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picked = Some((lk_pick.clone(), id_pick.clone()));
                cx.notify();
            }))
            .child(
                div().flex_none().size(px(38.)).rounded(px(10.)).bg(theme::ink_a(0.06)).flex().items_center().justify_center().child(icon(
                    Icon::Extension,
                    px(19.),
                    theme::text_muted(),
                )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(theme::W_500)
                            .text_color(theme::text_primary())
                            .truncate()
                            .child(e.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_dim())
                            .truncate()
                            .child(format!("{} \u{b7} v{}", e.author, e.version)),
                    )
                    .when(!e.description.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(12.5))
                                .line_height(px(17.))
                                .text_color(theme::text_muted())
                                .line_clamp(2)
                                .child(e.description.clone()),
                        )
                    })
                    .child(badges),
            )
            .child(action_button(
                SharedString::from(format!("ext-offer-act-{}", e.id)),
                btn_kind,
                btn_label,
                btn_enabled,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.picked = Some((lk_dl.clone(), id_dl.clone()));
                    this.download_entry(lk_dl.clone(), id_dl.clone(), ExtensionsModalTab::Browse, cx);
                }),
            ))
            // Installed: Remove beside it, asking in the detail panel first.
            .when(o.installed_version.is_some(), |d| {
                let (lk_rm, id_rm) = (o.list_key.clone(), e.id.clone());
                d.child(action_button(
                    SharedString::from(format!("ext-offer-rm-{}", e.id)),
                    ButtonKind::Ghost,
                    tr!("Remove"),
                    !self.remove_busy,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.picked = Some((lk_rm.clone(), id_rm.clone()));
                        this.remove_target = Some(id_rm.clone());
                        this.remove_keep_settings = true;
                        cx.notify();
                    }),
                ))
            })
    }

    fn render_browse_detail(&self, o: &BrowseOffer, cx: &mut Context<Self>) -> Div {
        let e = &o.entry;
        let busy = self.downloading.as_deref() == Some(e.id.as_str());
        let (lk_dl, id_dl) = (o.list_key.clone(), e.id.clone());

        let os_pills = if e.os.is_empty() {
            div().flex().flex_wrap().gap(px(6.)).child(tag_pill(tr!("All platforms")))
        } else {
            let mut p = div().flex().flex_wrap().gap(px(6.));
            for os in &e.os {
                p = p.child(tag_pill(os_label(*os)));
            }
            p
        };

        // What the list says it can access: the same line once, sensitive
        // access marked (the installer shows the package's own, in full).
        let risk_items = (!e.risk_summary.items.is_empty()).then(|| {
            let mut seen = std::collections::HashSet::new();
            let mut box_div = div().flex().flex_col().gap(px(6.)).child(field_label(tr!("What it can access")));
            for item in e.risk_summary.items.iter().filter(|i| seen.insert(i.title.clone())) {
                let sensitive = item.level == RiskLevel::High;
                box_div = box_div.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.5))
                        .text_color(theme::text_primary())
                        .child(icon(
                            Icon::Check,
                            px(13.),
                            if sensitive { theme::readable(theme::warning()) } else { theme::text_muted().into() },
                        ))
                        .child(div().flex_1().min_w_0().child(item.title.clone()))
                        .when(sensitive, |d| d.child(status_pill(tr!("Sensitive"), theme::warning()))),
                );
            }
            box_div
        });

        let hosts = (!e.hosts.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(field_label(tr!("Network hosts")))
                .child(div().flex().flex_wrap().gap(px(6.)).children(e.hosts.iter().map(|h| tag_pill(h.clone()))))
        });

        let (btn_label, btn_enabled) = if busy {
            (tr!("Downloading\u{2026}").into(), false)
        } else if o.revoked.is_some() {
            (tr!("Revoked").into(), false)
        } else if !o.runs_here {
            (tr!("Incompatible").into(), false)
        } else if o.has_update {
            (tr!("Update to {version}", version = e.version.to_string()), self.downloading.is_none())
        } else if o.installed_version.is_some() {
            (tr!("Reinstall"), self.downloading.is_none()).map_tuple_str()
        } else {
            (tr!("Install").into(), self.downloading.is_none())
        };

        let homepage = e.homepage.clone().map(|url| {
            let tip = url.clone();
            div()
                .id("ext-detail-homepage")
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.5))
                .text_color(theme::readable(theme::accent()))
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .tooltip(crate::ui::tooltip(tip))
                .on_click(move |_, _, _| crate::ui::open_external(&url))
                .child(tr!("Homepage"))
                .child(icon(Icon::OpenInNew, px(13.), theme::readable(theme::accent())))
        });

        let content = div()
            .id("ext-browse-detail")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(12.))
            .p(px(18.))
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(17.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(e.name.clone()))
                    .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(format!("{} \u{b7} v{}", e.author, e.version))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(risk_pill(o.risk()))
                    .children(e.license.as_ref().map(|l| tag_pill(l.clone()))),
            )
            .when(!e.description.is_empty(), |d| {
                d.child(div().text_size(px(13.)).line_height(px(19.)).text_color(theme::text_primary()).child(e.description.clone()))
            })
            .children(o.revoked.as_ref().map(|reason| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(Hsla { a: 0.1, ..theme::danger().into() })
                    .child(icon(Icon::Warning, px(16.), theme::danger_text()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .text_color(theme::danger_text())
                            .child(tr!("Its list revoked this version: {reason}", reason = reason.clone())),
                    )
            }))
            .child(div().flex().flex_col().gap(px(4.)).child(field_label(tr!("Compatibility"))).child(os_pills))
            .children(risk_items)
            .children(hosts);

        let foot = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(10.))
            .px(px(18.))
            .py(px(14.))
            .border_t_1()
            .border_color(theme::ink_a(0.08))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(if o.is_official { theme::text_muted().into() } else { theme::readable(theme::warning()) })
                    .child(icon(
                        if o.is_official { Icon::Check } else { Icon::Warning },
                        px(14.),
                        if o.is_official { theme::text_muted().into() } else { theme::readable(theme::warning()) },
                    ))
                    .child(o.list_name.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(action_button(
                                "ext-detail-install",
                                ButtonKind::Primary,
                                btn_label,
                                btn_enabled,
                                cx.listener(move |this, _, _, cx| {
                                    this.download_entry(lk_dl.clone(), id_dl.clone(), ExtensionsModalTab::Browse, cx);
                                }),
                            ))
                            // Installed: it can be removed from here too.
                            .when(o.installed_version.is_some(), |d| {
                                let id_rm = e.id.clone();
                                d.child(action_button(
                                    "ext-detail-remove",
                                    ButtonKind::Ghost,
                                    tr!("Remove"),
                                    !self.remove_busy,
                                    cx.listener(move |this, _, _, cx| {
                                        if this.remove_target.as_deref() == Some(id_rm.as_str()) {
                                            this.remove_target = None;
                                        } else {
                                            this.remove_target = Some(id_rm.clone());
                                            this.remove_keep_settings = true;
                                        }
                                        cx.notify();
                                    }),
                                ))
                            }),
                    )
                    .children(homepage),
            )
            .children(
                (o.installed_version.is_some() && self.remove_target.as_deref() == Some(e.id.as_str()))
                    .then(|| self.render_remove_confirm(&e.id, cx)),
            )
            .children(self.browse_error.as_ref().map(|err| div().text_size(px(12.)).text_color(theme::danger_text()).child(err.clone())));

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

    pub(super) fn render_browse_footer(&self, cx: &mut Context<Self>) -> Div {
        let (reading, read_at) = {
            let s = self.service.read(cx);
            (s.lists().reading, s.lists().read_at)
        };
        let status = if reading {
            tr!("Reading the extension lists\u{2026}").into()
        } else if let Some(at) = read_at {
            read_ago(at, SystemTime::now())
        } else {
            String::new()
        };

        div()
            .flex()
            .flex_1()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .child(div().flex_none().text_size(px(12.)).text_color(theme::text_dim()).child(status))
            .child(div().flex_none().w(px(10.)))
            .child(super::stability_note())
            .child(
                icon_action_button(
                    "ext-browse-refresh",
                    ButtonKind::Ghost,
                    Icon::Refresh,
                    tr!("Refresh"),
                    cx.listener(|this, _, _, cx| {
                        this.service.update(cx, |s, cx| s.fetch_lists(cx));
                    }),
                )
                .when(reading, |b| b.opacity(0.45)),
            )
            .child(icon_action_button(
                "ext-browse-file",
                ButtonKind::Ghost,
                Icon::FolderOpen,
                tr!("Install from file\u{2026}"),
                cx.listener(|this, _, window, cx| this.pick_file(ExtensionsModalTab::Browse, window, cx)),
            ))
            .child(icon_action_button(
                "ext-browse-lists",
                ButtonKind::Ghost,
                Icon::Link,
                tr!("Lists\u{2026}"),
                cx.listener(|this, _, _, cx| {
                    this.face = Face::Lists { return_to: ExtensionsModalTab::Browse };
                    cx.notify();
                }),
            ))
            .child(button("ext-browse-done", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
    }
}

trait MapTupleStr {
    fn map_tuple_str(self) -> (String, bool);
}

impl MapTupleStr for (&str, bool) {
    fn map_tuple_str(self) -> (String, bool) {
        (self.0.to_owned(), self.1)
    }
}
