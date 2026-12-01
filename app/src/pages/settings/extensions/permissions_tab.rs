//! Host-owned `Permissions & Access` tab of [`ExtensionSettingsPanel`]:
//! declared permissions grouped by [`RiskLevel`], plus every active runtime
//! grant (`extensions_service(cx).grants(id)`) with a working Revoke button.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::permissions::{GrantEntry, ItemKind, PermissionItem};
use heronite_ext::RiskLevel;
use heronite_i18n::tr;

use super::panel::{risk_pill, ExtensionSettingsPanel};
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::services::extensions::InstalledExtSummary;
use crate::theme;
use crate::ui::controls::{action_button, caption, card, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::icon;

impl ExtensionSettingsPanel {
    pub(super) fn render_permissions_tab(&self, ext: &InstalledExtSummary, cx: &mut Context<Self>) -> Div {
        let mut col = div().flex().flex_col().gap(px(14.));

        let grants_now = self.service.read(cx).grants(&ext.id);
        // 1. Declared permissions grouped by RiskLevel.
        let perms: Vec<&PermissionItem> = ext.permissions_summary.iter().filter(|i| i.kind == ItemKind::Permission).collect();
        if perms.is_empty() {
            col = col.child(
                div().flex().flex_col().child(caption(tr!("Declared permissions"))).child(card([meta_text(tr!(
                    "This extension requests no special permissions."
                ))
                .py(px(12.))
                .into_any_element()])),
            );
        } else {
            for level in [RiskLevel::High, RiskLevel::Medium, RiskLevel::Low] {
                let items: Vec<&PermissionItem> = perms.iter().copied().filter(|p| p.level == level).collect();
                if items.is_empty() {
                    continue;
                }
                let heading = match level {
                    RiskLevel::High => tr!("High-risk permissions"),
                    RiskLevel::Medium => tr!("Medium-risk permissions"),
                    RiskLevel::Low => tr!("Low-risk permissions"),
                };
                let rows: Vec<AnyElement> = items.into_iter().map(|p| self.permission_row(p, &grants_now, cx)).collect();
                col = col.child(div().flex().flex_col().child(caption(heading)).child(card(rows)));
            }
        }

        // 2. Active runtime grants with per-grant Revoke button.
        let grants = self.service.read(cx).grants(&ext.id);
        let grants_block = if grants.is_empty() {
            card([meta_text(tr!("No folders, files, local addresses, or hosts have been granted to this extension yet."))
                .py(px(12.))
                .into_any_element()])
        } else {
            let rows: Vec<AnyElement> = grants.iter().map(|g| self.render_grant_row(g, cx).into_any_element()).collect();
            card(rows)
        };
        col = col.child(div().flex().flex_col().child(caption(tr!("Active runtime grants"))).child(grants_block));

        col
    }

    /// A declared permission; an optional one also says whether it is allowed
    /// and has the button that allows or takes it back.
    fn permission_row(&self, p: &PermissionItem, grants: &[GrantEntry], cx: &mut Context<Self>) -> AnyElement {
        let row = render_permission_row(p);
        if !p.optional {
            return row.into_any_element();
        }
        let grant_id = format!("optional:{}", p.key);
        let allowed = grants.iter().any(|g| g.id == grant_id);
        let busy = self.grants_busy.as_deref() == Some(grant_id.as_str());
        let key = p.key.clone();
        let control = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(if allowed { status_pill(tr!("Allowed"), theme::success()) } else { tag_pill(tr!("Not allowed")) })
            .child(action_button(
                SharedString::from(format!("ext-opt-{}", p.key)),
                if allowed { ButtonKind::Danger } else { ButtonKind::Primary },
                match (allowed, busy) {
                    (true, true) => tr!("Revoking\u{2026}"),
                    (true, false) => tr!("Revoke"),
                    (false, true) => tr!("Allowing\u{2026}"),
                    (false, false) => tr!("Allow"),
                },
                self.grants_busy.is_none(),
                cx.listener(move |this, _, _, cx| this.set_optional(key.clone(), !allowed, cx)),
            ));
        div().flex().items_center().gap(px(12.)).child(div().flex_1().min_w_0().child(row)).child(control).into_any_element()
    }

    fn render_grant_row(&self, g: &GrantEntry, cx: &mut Context<Self>) -> Div {
        let busy = self.grants_busy.as_deref() == Some(g.id.as_str());
        let grant_id = g.id.clone();
        let ic = if g.id.starts_with("handle:") {
            Icon::Folder
        } else if g.id.starts_with("origin:") || g.id.starts_with("host:") {
            Icon::Link
        } else {
            Icon::Lock
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(11.))
            .child(icon(ic, px(16.), theme::text_muted()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(div().text_size(px(13.5)).text_color(theme::text_primary()).child(g.title.clone()))
                            .child(risk_pill(g.level)),
                    )
                    .when(!g.detail.is_empty(), |d| {
                        d.child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_dim()).child(g.detail.clone()))
                    }),
            )
            .child(action_button(
                SharedString::from(format!("ext-revoke-{}", g.id)),
                ButtonKind::Danger,
                if busy { tr!("Revoking\u{2026}") } else { tr!("Revoke") },
                self.grants_busy.is_none(),
                cx.listener(move |this, _, _, cx| this.revoke_grant(grant_id.clone(), cx)),
            ))
    }
}

pub(crate) fn render_permission_row(item: &PermissionItem) -> Div {
    let (ic, tint): (Icon, Hsla) = match item.level {
        RiskLevel::High => (Icon::Warning, theme::danger_text().into()),
        RiskLevel::Medium => (Icon::InfoOutlined, theme::readable(theme::warning())),
        RiskLevel::Low => (Icon::Check, theme::text_muted().into()),
    };
    div().flex().items_start().gap(px(10.)).py(px(10.)).child(div().pt(px(2.)).child(icon(ic, px(15.), tint))).child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_size(px(13.5)).text_color(theme::text_primary()).child(item.title.clone()))
                    .when(item.optional, |d| d.child(tag_pill(tr!("Optional")))),
            )
            .when(!item.detail.is_empty(), |d| {
                d.child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_dim()).child(item.detail.clone()))
            })
            .when_some(item.purpose.as_ref(), |d, purpose| {
                d.child(
                    div()
                        .mt(px(2.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(theme::text_muted())
                        .child(tr!("Author's reason: {purpose}", purpose = purpose.clone())),
                )
            }),
    )
}
