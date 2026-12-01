//! Face 2 of [`ExtensionsManagerDialog`]: Risk-Tiered Confirm Install & Update
//! Permission Diff.
//!
//! Shows icon, name, version, author, origin, SHA-256, permissions grouped by
//! `RiskLevel` (`High`, `Medium`, `Low`), and on updates with
//! `PermissionDiff::needs_approval()` renders explicit `+ Added`, `- Removed`,
//! `! Author changed`, and the "Keep existing settings and secrets" checkbox
//! (UNCHECKED by default when author or hosts changed).

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::permissions::{ItemKind, PermissionDiff, PermissionItem};
use heronite_ext::store::InstallOrigin;
use heronite_ext::RiskLevel;
use heronite_i18n::tr;

use super::{ConfirmState, ExtensionsManagerDialog, Face};
use crate::icons::Icon;
use crate::pages::settings::extensions::{origin_badge_text, render_permission_row, risk_pill};
use crate::pages::tag_pill;
use crate::theme;
use crate::ui::controls::{action_button, button, card, checkbox, ButtonKind};
use crate::ui::fields::{field_label, meta_text};
use crate::ui::icon;

fn trust_guarantee(origin: &InstallOrigin) -> (&'static str, bool) {
    match origin {
        InstallOrigin::Heronite => (tr!("Checked against the Heronite extension list (SHA-256) before install."), false),
        InstallOrigin::List(_) => (
            tr!("Checked against this external list (SHA-256), but Heronite does not review external lists. Install only what you trust."),
            true,
        ),
        InstallOrigin::Local(_) => (tr!("Read from a local list on this computer. Install only extensions you trust."), true),
        InstallOrigin::File => {
            (tr!("Installed from a local file: nobody reviewed this extension. Install only if you trust its source."), true)
        }
    }
}

impl ExtensionsManagerDialog {
    pub(super) fn confirm_title(&self) -> String {
        let Face::Confirm(c) = &self.face else { return String::new() };
        match (&c.inspected, &c.error) {
            (Some(insp), _) => {
                let name = insp.package.manifest.name.clone();
                let to = insp.package.manifest.version.to_string();
                match &insp.replaces {
                    Some(from) => tr!("Update {name} {from} \u{2192} {to}", name, from = from.clone(), to),
                    None => tr!("Install {name}", name),
                }
            }
            (None, Some(_)) => tr!("This extension cannot be installed").into(),
            (None, None) => tr!("Inspecting extension\u{2026}").into(),
        }
    }

    pub(super) fn render_confirm(&self, cx: &mut Context<Self>) -> Div {
        let Face::Confirm(c) = &self.face else { return div() };
        let mut col = div().flex().flex_col().gap(px(16.)).pb(px(6.));

        let Some(insp) = &c.inspected else {
            if let Some(err) = &c.error {
                return col
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(10.))
                            .p(px(12.))
                            .rounded(px(12.))
                            .bg(Hsla { a: 0.1, ..theme::danger().into() })
                            .child(icon(Icon::Warning, px(18.), theme::danger_text()))
                            .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(theme::danger_text()).child(err.clone())),
                    )
                    .child(meta_text(tr!("Nothing was installed. Check the package or choose another file.")));
            }
            return col.child(meta_text(tr!("Reading and checking the package\u{2026}")));
        };

        let m = &insp.package.manifest;
        let icon_el: AnyElement = match &c.icon_image {
            Some(img) => gpui_kit::img(ImageSource::Render(img.clone()))
                .size(px(48.))
                .rounded(px(12.))
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => div()
                .size(px(48.))
                .rounded(px(12.))
                .bg(theme::accent_tint())
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::Extension, px(24.), theme::accent()))
                .into_any_element(),
        };

        // Header card: icon, name, version, author, license, description.
        let header = div().flex().items_start().gap(px(14.)).child(icon_el).child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(div().text_size(px(17.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(m.name.clone()))
                        .child(risk_pill(insp.risk_level)),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_dim())
                        .child(format!("{} \u{b7} v{} \u{b7} {}", m.author, m.version, m.id)),
                )
                .when_some(m.license.as_ref(), |d, lic| d.child(div().mt(px(2.)).child(tag_pill(lic.clone()))))
                .when_some(m.description.as_ref(), |d, desc| {
                    d.child(div().mt(px(4.)).text_size(px(13.)).line_height(px(18.)).text_color(theme::text_primary()).child(desc.clone()))
                }),
        );
        col = col.child(header);

        // Origin & trust notice.
        let (guarantee, cautious) = trust_guarantee(&insp.origin);
        let trust_color = if cautious { theme::readable(theme::warning()) } else { theme::text_muted().into() };
        col = col.child(
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .p(px(12.))
                .rounded(px(12.))
                .bg(if cautious { Hsla { a: 0.08, ..theme::warning().into() } } else { theme::ink_a(0.04) })
                .child(div().pt(px(1.)).child(icon(if cautious { Icon::Warning } else { Icon::Check }, px(16.), trust_color)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(origin_badge_text(&insp.origin)))
                        .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(guarantee)),
                ),
        );

        // Explicit Update Permission Diff when updating or restoring kept settings.
        if let Some(diff) = &insp.diff {
            if !diff.is_empty() || diff.needs_approval() {
                col = col.child(self.render_permission_diff(diff, c, insp.replaces.is_some() || insp.has_kept_settings, cx));
            }
        }
        if (insp.replaces.is_some() || insp.has_kept_settings) && insp.diff.as_ref().is_none_or(|d| d.is_empty() && !d.needs_approval()) {
            col = col.child(self.render_keep_settings_box(c.keep_settings, false, cx));
        }

        // Risk-tiered permissions summary.
        let perms: Vec<&PermissionItem> = insp.permissions_summary.iter().filter(|i| i.kind == ItemKind::Permission).collect();
        let contribs: Vec<&PermissionItem> = insp.permissions_summary.iter().filter(|i| i.kind == ItemKind::Contribution).collect();

        if perms.is_empty() {
            col = col.child(
                div().flex().flex_col().gap(px(6.)).child(field_label(tr!("Permissions"))).child(card([meta_text(tr!(
                    "This extension requests no special permissions."
                ))
                .py(px(10.))
                .into_any_element()])),
            );
        } else {
            for level in [RiskLevel::High, RiskLevel::Medium, RiskLevel::Low] {
                let items: Vec<&PermissionItem> = perms.iter().copied().filter(|p| p.level == level).collect();
                if items.is_empty() {
                    continue;
                }
                let (title, border, bg): (&str, Hsla, Hsla) = match level {
                    RiskLevel::High => (
                        tr!("High-risk permissions"),
                        Hsla { a: 0.4, ..theme::danger().into() },
                        Hsla { a: 0.06, ..theme::danger().into() },
                    ),
                    RiskLevel::Medium => (
                        tr!("Medium-risk permissions"),
                        Hsla { a: 0.35, ..theme::warning().into() },
                        Hsla { a: 0.05, ..theme::warning().into() },
                    ),
                    RiskLevel::Low => (tr!("Low-risk permissions"), theme::card_border(), theme::card_fill()),
                };
                let mut group = div().flex().flex_col().px(px(14.)).py(px(4.)).rounded(px(12.)).bg(bg).border_1().border_color(border);
                for (i, item) in items.into_iter().enumerate() {
                    if i > 0 {
                        group = group.child(div().h(px(1.)).w_full().bg(theme::row_separator()));
                    }
                    group = group.child(render_permission_row(item));
                }
                col = col.child(div().flex().flex_col().gap(px(6.)).child(field_label(title)).child(group));
            }
        }

        if !contribs.is_empty() {
            let rows: Vec<AnyElement> = contribs.into_iter().map(|i| render_permission_row(i).into_any_element()).collect();
            col = col.child(div().flex().flex_col().gap(px(6.)).child(field_label(tr!("Interface additions"))).child(card(rows)));
        }

        // Package SHA-256 digest.
        col = col.child(
            div()
                .font_family(theme::FONT_MONO)
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .child(tr!("SHA-256 {sha}", sha = insp.package.sha256.clone())),
        );

        if let Some(err) = &c.error {
            col = col.child(div().text_size(px(12.5)).text_color(theme::danger_text()).child(err.clone()));
        }

        col
    }

    fn render_permission_diff(&self, diff: &PermissionDiff, c: &ConfirmState, show_keep_box: bool, cx: &mut Context<Self>) -> Div {
        let hosts_added = diff.added.iter().any(|i| i.key.starts_with("network.hosts."));
        let risky_change = diff.author_changed || hosts_added;
        let mut box_div = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(14.))
            .rounded(px(14.))
            .bg(Hsla { a: 0.08, ..theme::warning().into() })
            .border_1()
            .border_color(Hsla { a: 0.4, ..theme::warning().into() })
            .child(
                div().flex().items_center().gap(px(8.)).child(icon(Icon::Warning, px(16.), theme::readable(theme::warning()))).child(
                    div()
                        .text_size(px(14.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::text_primary())
                        .child(tr!("Update permission changes")),
                ),
            );

        if diff.author_changed {
            box_div = box_div.child(
                div()
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(Hsla { a: 0.14, ..theme::danger().into() })
                    .text_size(px(12.5))
                    .font_weight(theme::W_500)
                    .text_color(theme::danger_text())
                    .child(tr!("! Author changed: this package was published by a different author than the previous install.")),
            );
        }

        if !diff.added.is_empty() {
            let mut added_col = div().flex().flex_col().gap(px(4.)).child(
                div().text_size(px(12.)).font_weight(theme::W_500).text_color(theme::danger_text()).child(tr!("+ Added permissions")),
            );
            for item in &diff.added {
                added_col = added_col
                    .child(div().pl(px(8.)).text_size(px(12.5)).text_color(theme::text_primary()).child(format!("+ {}", item.title)));
            }
            box_div = box_div.child(added_col);
        }

        if !diff.removed.is_empty() {
            let mut rem_col = div().flex().flex_col().gap(px(4.)).child(
                div()
                    .text_size(px(12.))
                    .font_weight(theme::W_500)
                    .text_color(theme::readable(theme::success()))
                    .child(tr!("- Removed permissions")),
            );
            for item in &diff.removed {
                rem_col =
                    rem_col.child(div().pl(px(8.)).text_size(px(12.5)).text_color(theme::text_muted()).child(format!("- {}", item.title)));
            }
            box_div = box_div.child(rem_col);
        }

        if show_keep_box {
            box_div = box_div.child(self.render_keep_settings_box(c.keep_settings, risky_change, cx));
        }
        box_div
    }

    fn render_keep_settings_box(&self, keep: bool, risky_change: bool, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pt(px(4.))
            .child(checkbox("ext-confirm-keep-settings", keep, tr!("Keep existing settings and secrets")).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Face::Confirm(c) = &mut this.face {
                        c.keep_settings = !c.keep_settings;
                    }
                    cx.notify();
                },
            )))
            .when(risky_change, |d| d.child(meta_text(tr!("Unchecked by default because the author or allowed network hosts changed."))))
    }

    pub(super) fn render_confirm_footer(&self, cx: &mut Context<Self>) -> Div {
        let Face::Confirm(c) = &self.face else { return div() };
        let cancel = button("ext-confirm-cancel", ButtonKind::Glass, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
            this.on_escape(cx);
        }));
        let mut row = div().flex().flex_1().items_center().justify_end().gap(px(8.)).child(cancel);
        if let Some(insp) = &c.inspected {
            let label = if c.installing {
                tr!("Installing\u{2026}")
            } else if insp.replaces.is_some() {
                tr!("Approve & update")
            } else {
                tr!("Install")
            };
            row = row.child(action_button(
                "ext-confirm-install",
                ButtonKind::Primary,
                label,
                !c.installing,
                cx.listener(|this, _, _, cx| this.install_confirmed(cx)),
            ));
        }
        row
    }
}
