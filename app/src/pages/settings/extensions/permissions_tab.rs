//! Host-owned `Permissions & Access` tab of [`ExtensionSettingsPanel`]:
//! what the extension can access, in plain words and grouped by what it is
//! about, with what deserves a look called out on its own; then every
//! active runtime grant with a working Revoke button. The same rows are the
//! installer's and the store's.
//!
//! Most access is ordinary (a file you pick, its own settings): it is only
//! listed, with no warning. Only sensitive access ([`RiskLevel::High`]) is
//! marked, so the mark keeps its meaning.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::permissions::{merged, Area, GrantEntry, ItemKind, MergedItem, PermissionItem};
use heronite_ext::RiskLevel;
use heronite_i18n::tr;

use super::panel::ExtensionSettingsPanel;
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
        let items = merged(&ext.permissions_summary);
        let perms: Vec<&MergedItem> = items.iter().filter(|i| i.item.kind == ItemKind::Permission).collect();
        let note = ext.manifest.as_deref().and_then(heronite_ext::permissions::combined_note).map(|_| combined_note_text());
        col = col.children(render_attention(&perms, note));
        if perms.is_empty() {
            col = col.child(
                div().flex().flex_col().child(caption(tr!("What it can access"))).child(card([meta_text(tr!(
                    "Nothing beyond its own settings and storage."
                ))
                .py(px(12.))
                .into_any_element()])),
            );
        } else {
            let rows: Vec<AnyElement> = perms.iter().map(|p| self.permission_row(p, &grants_now, cx)).collect();
            col = col.child(div().flex().flex_col().child(caption(tr!("What it can access"))).child(card(rows)));
        }

        // Active runtime grants with per-grant Revoke button.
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
    fn permission_row(&self, p: &MergedItem, grants: &[GrantEntry], cx: &mut Context<Self>) -> AnyElement {
        let row = render_permission_row(p);
        if !p.item.optional {
            return row.into_any_element();
        }
        let allowed = p.keys.iter().all(|k| grants.iter().any(|g| g.id == format!("optional:{k}")));
        let busy = p.keys.iter().any(|k| self.grants_busy.as_deref() == Some(format!("optional:{k}").as_str()));
        let keys = p.keys.clone();
        let control = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(if allowed { status_pill(tr!("Allowed"), theme::success()) } else { tag_pill(tr!("Not allowed")) })
            .child(action_button(
                SharedString::from(format!("ext-opt-{}", p.item.key)),
                if allowed { ButtonKind::Danger } else { ButtonKind::Primary },
                match (allowed, busy) {
                    (true, true) => tr!("Revoking\u{2026}"),
                    (true, false) => tr!("Revoke"),
                    (false, true) => tr!("Allowing\u{2026}"),
                    (false, false) => tr!("Allow"),
                },
                self.grants_busy.is_none(),
                cx.listener(move |this, _, _, cx| this.set_optional(keys.clone(), !allowed, cx)),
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
                            .child(div().text_size(px(13.5)).text_color(theme::text_primary()).child(g.title.clone())),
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

/// The icon of what a permission is about.
pub(crate) fn area_icon(area: Area) -> Icon {
    match area {
        Area::Files => Icon::Folder,
        Area::Internet => Icon::Language,
        Area::Library => Icon::Collections,
        Area::Games => Icon::SportsEsports,
        Area::Accounts => Icon::AccountCircle,
        Area::Background => Icon::AccessTime,
        Area::Interface => Icon::Extension,
        Area::Computer => Icon::Computer,
    }
}

/// The sentence for an extension whose whole is sensitive though no single
/// permission is (`permissions::combined_note`).
pub(crate) fn combined_note_text() -> String {
    tr!("It reads personal data from your library and can reach the internet, so that data could leave this computer.").to_owned()
}

/// "Worth a look": what is sensitive, on its own above the list, in the
/// warning colour (never the danger one: nothing here is an error). `None`
/// when nothing is.
pub(crate) fn render_attention(items: &[&MergedItem], note: Option<String>) -> Option<Div> {
    let sensitive: Vec<&&MergedItem> = items.iter().filter(|i| i.item.level == RiskLevel::High).collect();
    if sensitive.is_empty() && note.is_none() {
        return None;
    }
    let tint = theme::readable(theme::warning());
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .flex_1()
        .min_w_0()
        .child(div().text_size(px(13.5)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(tr!("Worth a look")));
    for i in sensitive {
        body = body.child(
            div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_primary()).child(format!("\u{2022} {}", i.item.title)),
        );
    }
    if let Some(n) = note {
        body = body.child(div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_dim()).child(n));
    }
    Some(
        div()
            .flex()
            .items_start()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(Hsla { a: 0.07, ..theme::warning().into() })
            .border_1()
            .border_color(Hsla { a: 0.3, ..theme::warning().into() })
            .child(div().pt(px(1.)).child(icon(Icon::InfoOutlined, px(16.), tint)))
            .child(body),
    )
}

/// One thing the extension can access (or adds): its area's icon, what it
/// is in plain words, and why the author asks for it. Sensitive access
/// carries a small mark; nothing else does.
pub(crate) fn render_permission_row(m: &MergedItem) -> Div {
    let item = &m.item;
    let sensitive = item.level == RiskLevel::High;
    let tint: Hsla = if sensitive { theme::readable(theme::warning()) } else { theme::text_muted().into() };
    let ic = if item.kind == ItemKind::Contribution { Icon::Extension } else { area_icon(m.area) };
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
                    .when(sensitive, |d| d.child(status_pill(tr!("Sensitive"), theme::warning())))
                    .when(item.optional, |d| d.child(tag_pill(tr!("Asked when used")))),
            )
            .when(!item.detail.is_empty(), |d| {
                d.child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_dim()).child(item.detail.clone()))
            })
            .when(!m.purposes.is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(2.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(theme::text_muted())
                        .child(tr!("For: {purposes}", purposes = m.purposes.join(" \u{b7} "))),
                )
            }),
    )
}

/// `items` merged, as rows for a card.
pub(crate) fn permission_rows(items: &[&MergedItem]) -> Vec<AnyElement> {
    items.iter().map(|m| render_permission_row(m).into_any_element()).collect()
}

/// A plain [`PermissionItem`] list merged (what a list's entry declares).
pub(crate) fn merge_items(items: &[PermissionItem]) -> Vec<MergedItem> {
    merged(items)
}
