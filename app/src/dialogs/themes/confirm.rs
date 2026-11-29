//! The installer's face: the theme's preview, what it is (name, version,
//! author, licence, description), what it changes (its colours, the
//! layouts it replaces, its variants and options, fonts, icons, a
//! background), anything worth knowing (colours adjusted for contrast,
//! keys this build does not know), where it comes from and what that
//! guarantees, its SHA-256, then Cancel · Install only · Install and
//! apply. The same or an older version than the one installed says so. A
//! package that does not read says why in plain words, with the engine's
//! words under it for its author.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_themes::lists::Origin;
use heronite_themes::store::InstallAction;
use heronite_themes::ThemeInfo;

use super::{words, Confirm, Extras, Face, Package, ThemesDialog};
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::theme;
use crate::ui::controls::{action_button, button, ButtonKind};
use crate::ui::fields::{field_label, meta_text};
use crate::ui::icon;

/// The title for a package read.
pub(super) fn title_of(info: &ThemeInfo) -> String {
    let name = info.name.clone();
    match (info.action, info.installed.clone()) {
        (InstallAction::Upgrade, Some(from)) => tr!("Update {name} {from} \u{2192} {to}", name, from, to = info.version.clone()),
        (InstallAction::Reinstall, _) => tr!("Install {name} {version} again", name, version = info.version.clone()),
        (InstallAction::Downgrade, _) => tr!("Go back to {name} {version}", name, version = info.version.clone()),
        _ => tr!("Install {name}", name),
    }
}

/// What replacing the installed version does, for anything but a new install.
pub(super) fn replacing(info: &ThemeInfo) -> Option<String> {
    let installed = info.installed.clone().unwrap_or_default();
    Some(match info.action {
        InstallAction::New => return None,
        InstallAction::Upgrade => tr!("It replaces version {installed}. Its variant and options stay as you set them.", installed),
        InstallAction::Reinstall => tr!("Version {installed} is installed already: this puts its files back.", installed),
        InstallAction::Downgrade => tr!("Version {installed} is installed: this replaces it with an older one.", installed),
    })
}

/// The buttons: "Install only" and "Install and apply", worded for what
/// installing does.
pub(super) fn install_labels(action: InstallAction) -> (&'static str, &'static str) {
    match action {
        InstallAction::Upgrade => (tr!("Update only"), tr!("Update and apply")),
        InstallAction::Reinstall => (tr!("Install again only"), tr!("Install again and apply")),
        InstallAction::Downgrade => (tr!("Install the older version only"), tr!("Install the older version and apply")),
        InstallAction::New => (tr!("Install only"), tr!("Install and apply")),
    }
}

/// Where the package comes from, what that guarantees, and whether it
/// deserves the caution colour.
fn origin_of(c: &Confirm, checkout: bool) -> (String, String, bool) {
    let of = |o: Origin| (words::origin(&o, checkout), words::guarantee(&o), words::cautious(&o));
    match &c.from {
        Package::File(_) => of(Origin::File),
        Package::List { origin, .. } => of(origin.clone()),
        Package::Repo { address, .. } => (
            tr!("From {host}", host = address.display()),
            tr!("Nobody checked this repository. A theme only changes how Heronite looks: nothing in it runs.").into(),
            true,
        ),
    }
}

fn trust((origin, guarantee, cautious): (String, String, bool)) -> Div {
    let c = if cautious { theme::readable(theme::warning()) } else { theme::text_muted().into() };
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(12.))
        .bg(if cautious { Hsla { a: 0.08, ..theme::warning().into() } } else { theme::ink_a(0.04) })
        .child(div().pt(px(1.)).child(icon(if cautious { Icon::Warning } else { Icon::Check }, px(16.), c)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(origin))
                .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(guarantee)),
        )
}

fn error_block(e: &heronite_themes::ThemeError) -> Div {
    div().flex().items_start().gap(px(10.)).child(div().pt(px(1.)).child(icon(Icon::Warning, px(16.), theme::danger_text()))).child(
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .min_w_0()
            .child(div().text_size(px(13.5)).line_height(px(19.)).text_color(theme::danger_text()).child(words::error(e)))
            .children(words::detail(e).map(|d| div().text_size(px(11.5)).line_height(px(15.)).text_color(theme::text_dim()).child(d))),
    )
}

/// One line of "What it changes".
fn change(ic: Icon, title: String, detail: Option<String>) -> Div {
    div().flex().items_start().gap(px(10.)).py(px(4.)).child(div().pt(px(1.)).child(icon(ic, px(15.), theme::text_muted()))).child(
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(1.))
            .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(title))
            .children(detail.map(|d| div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_dim()).child(d))),
    )
}

/// What installing the theme changes, line by line.
pub(super) fn changes(info: &ThemeInfo, extras: &Extras) -> Vec<Div> {
    let mut out = Vec::new();
    let colours = match info.schemes.as_slice() {
        [one] => tr!("{scheme} colours", scheme = words::scheme(*one)),
        _ => tr!("Dark and light colours").into(),
    };
    out.push(change(Icon::Palette, colours, None));
    if !info.layouts.is_empty() {
        let names: Vec<&str> = info.layouts.iter().map(|l| words::layout(*l)).collect();
        out.push(change(Icon::ViewAgenda, tr!("Replaces layouts").into(), Some(names.join(", "))));
    }
    if !info.variants.is_empty() {
        let names: Vec<String> = info.variants.iter().map(|(_, n)| n.clone()).collect();
        out.push(change(Icon::AutoAwesome, trn!(info.variants.len(), "{n} variant", "{n} variants"), Some(names.join(", "))));
    }
    if !info.options.is_empty() {
        let names: Vec<String> = info.options.iter().map(|(_, n)| n.clone()).collect();
        out.push(change(Icon::Tune, trn!(info.options.len(), "{n} option", "{n} options"), Some(names.join(", "))));
    }
    if !info.fonts.is_empty() {
        out.push(change(Icon::Description, tr!("Fonts").into(), Some(info.fonts.join(", "))));
    }
    if extras.icons > 0 {
        out.push(change(Icon::Star, trn!(extras.icons, "{n} icon of its own", "{n} icons of its own"), None));
    }
    if extras.background {
        out.push(change(Icon::Image, tr!("A background picture").into(), None));
    } else if info.has_images {
        out.push(change(Icon::Image, tr!("Pictures in its layouts").into(), None));
    }
    out
}

fn package(c: &Confirm, info: &ThemeInfo) -> Div {
    let mut pills = div().flex().flex_wrap().gap(px(6.));
    for s in &info.schemes {
        pills = pills.child(tag_pill(words::scheme(*s)));
    }
    if !info.layouts.is_empty() {
        pills = pills.child(status_pill(tr!("Custom layout"), theme::accent()));
    }
    if let Some(l) = &info.license {
        pills = pills.child(tag_pill(l.clone()));
    }
    for t in &info.tags {
        pills = pills.child(tag_pill(t.clone()));
    }
    let preview = c.preview.clone().map(|img| {
        div()
            .relative()
            .w_full()
            .h(px(300.))
            .rounded(px(14.))
            .overflow_hidden()
            .border_1()
            .border_color(theme::ink_a(0.1))
            .bg(theme::ink_a(0.05))
            .child(gpui_kit::img(ImageSource::Render(img)).absolute().inset_0().size_full().rounded(px(14.)).object_fit(ObjectFit::Cover))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .children(preview)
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
                        .child(info.name.clone()),
                )
                .child(div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(tr!(
                    "{author} \u{b7} version {version}",
                    author = info.author.clone(),
                    version = info.version.clone()
                ))),
        )
        .children(
            replacing(info).map(|t| div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::readable(theme::accent())).child(t)),
        )
        .child(pills)
        .child(div().text_size(px(13.)).line_height(px(19.)).text_color(theme::text_primary()).child(info.description.clone()))
        .child(div().flex().flex_col().gap(px(4.)).child(field_label(tr!("What it changes"))).children(changes(info, &c.extras)))
}

impl ThemesDialog {
    pub(super) fn confirm_title(&self) -> String {
        let Face::Confirm(c) = &self.face else { return String::new() };
        match (&c.info, &c.error) {
            (Some(info), _) => title_of(info),
            (None, Some(_)) => tr!("This theme cannot be installed").into(),
            (None, None) => tr!("Install a theme").into(),
        }
    }

    pub(super) fn render_confirm(&self, cx: &mut Context<Self>) -> Div {
        let Face::Confirm(c) = &self.face else { return div() };
        let mut col = div().flex().flex_col().gap(px(16.)).pb(px(4.));
        match &c.info {
            None if c.error.is_none() => return col.child(meta_text(tr!("Reading the package\u{2026}"))),
            None => {
                let help = if matches!(c.from, Package::Repo { .. }) {
                    tr!("Nothing was installed. Try another address, or ask the theme's author for one that works.")
                } else {
                    tr!("Nothing was installed. Choose another file, or ask the theme's author for one that works.")
                };
                return col.children(c.error.as_ref().map(error_block)).child(meta_text(help));
            }
            Some(info) => {
                let checkout = match &c.from {
                    Package::List { prepared, .. } => self.service.read(cx).is_checkout(&prepared.list),
                    Package::File(_) | Package::Repo { .. } => false,
                };
                col = col.child(package(c, info));
                let mut notes = Vec::new();
                if c.extras.contrast_adjusted {
                    notes.push(tr!("Some of its colours are adjusted so text stays readable."));
                }
                if !info.warnings.is_empty() {
                    notes.push(tr!("Its theme.toml has keys this Heronite does not know; they are left out."));
                }
                col = col.children(notes.into_iter().map(|n| {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(div().pt(px(1.)).child(icon(Icon::InfoOutlined, px(14.), theme::text_dim())))
                        .child(div().flex_1().min_w_0().child(meta_text(n)))
                }));
                col = col
                    .child(trust(origin_of(c, checkout)))
                    .child(div().text_size(px(11.)).text_color(theme::text_dim()).child(tr!("SHA-256 {sha}", sha = info.sha256.clone())));
            }
        }
        col.children(c.error.as_ref().map(error_block))
    }

    pub(super) fn render_confirm_footer(&self, cx: &mut Context<Self>) -> Div {
        let Face::Confirm(c) = &self.face else { return div() };
        let return_to = c.return_to;
        let back = return_to.is_some();
        let cancel = button("theme-cancel", ButtonKind::Glass, if c.info.is_some() { tr!("Cancel") } else { tr!("Close") }).on_click(
            cx.listener(move |this, _, _, cx| {
                if back {
                    this.on_escape(cx);
                } else {
                    this.close(cx);
                }
            }),
        );
        let row = div().flex().flex_1().items_center().justify_end().gap(px(8.));
        match &c.info {
            Some(info) => {
                let (only, and_apply) = install_labels(info.action);
                // The theme in use is drawn again with what was installed: one button.
                let in_use = self.in_use(cx).is_some_and(|id| id == info.id);
                let idle = c.installing.is_none();
                let busy = tr!("Installing\u{2026}");
                let primary = if c.installing == Some(true) || (in_use && !idle) { busy } else { and_apply };
                let primary = if in_use && idle { install_labels(info.action).0 } else { primary };
                row.child(cancel)
                    .when(!in_use, |r| {
                        r.child(action_button(
                            "theme-install-only",
                            ButtonKind::Glass,
                            if c.installing == Some(false) { busy } else { only },
                            idle,
                            cx.listener(|this, _, _, cx| this.install(false, cx)),
                        ))
                    })
                    .child(action_button(
                        "theme-install",
                        ButtonKind::Primary,
                        primary,
                        idle,
                        cx.listener(|this, _, _, cx| this.install(true, cx)),
                    ))
            }
            None => {
                let again = matches!(c.from, Package::File(_)) && c.error.is_some();
                let other_repo = matches!(c.from, Package::Repo { .. }) && c.error.is_some();
                row.when(again, |r| {
                    r.child(
                        button("theme-other-file", ButtonKind::Ghost, tr!("Choose another file\u{2026}"))
                            .on_click(cx.listener(move |this, _, window, cx| this.pick_file(return_to, window, cx))),
                    )
                })
                .when(other_repo, |r| {
                    r.child(
                        button("theme-other-repo", ButtonKind::Ghost, tr!("Try another address\u{2026}"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_repo(window, cx))),
                    )
                })
                .child(cancel)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use heronite_themes::store::InstallAction;
    use heronite_themes::{BaseScheme, LayoutTarget, ThemeInfo};

    use super::{changes, install_labels, replacing, title_of, Extras};

    fn info(action: InstallAction, installed: Option<&str>) -> ThemeInfo {
        ThemeInfo {
            id: "nord".into(),
            name: "Nord".into(),
            version: "1.2.0".into(),
            author: "Me".into(),
            description: "Cold.".into(),
            license: Some("MIT".into()),
            homepage: None,
            tags: vec![],
            base: BaseScheme::Dark,
            schemes: vec![BaseScheme::Dark, BaseScheme::Light],
            variants: vec![("frost".into(), "Frost".into())],
            options: vec![],
            layouts: vec![LayoutTarget::Card],
            fonts: vec![],
            has_images: false,
            sha256: "a".repeat(64),
            warnings: vec![],
            installed: installed.map(Into::into),
            action,
        }
    }

    #[test]
    fn replacing_one_says_from_which_version() {
        assert_eq!(title_of(&info(InstallAction::New, None)), "Install Nord");
        assert!(replacing(&info(InstallAction::New, None)).is_none());
        let up = info(InstallAction::Upgrade, Some("1.0.0"));
        assert_eq!(title_of(&up), "Update Nord 1.0.0 \u{2192} 1.2.0");
        assert!(replacing(&up).unwrap().contains("1.0.0"));
        assert_eq!(title_of(&info(InstallAction::Reinstall, Some("1.2.0"))), "Install Nord 1.2.0 again");
        assert_eq!(title_of(&info(InstallAction::Downgrade, Some("2.0.0"))), "Go back to Nord 1.2.0");
        assert_eq!(install_labels(InstallAction::New), ("Install only", "Install and apply"));
        assert_eq!(install_labels(InstallAction::Upgrade).1, "Update and apply");
    }

    #[test]
    fn what_it_changes_is_listed() {
        let i = info(InstallAction::New, None);
        // Colours, a layout, a variant.
        assert_eq!(changes(&i, &Extras::default()).len(), 3);
        let more = Extras { icons: 2, background: true, contrast_adjusted: true };
        assert_eq!(changes(&i, &more).len(), 5);
    }
}
