use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{file_note, language_name, platform_name, StoreInstallDialog};
use crate::dialogs::install_form::{console, render};
use crate::services::downloads::Store;
use crate::theme;
use crate::ui::controls::caption;
use crate::ui::fields::{meta_text, select_field, select_menu_field, SelectOption};

impl StoreInstallDialog {
    fn choice_row(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.store != Store::Gog {
            return None;
        }
        let platforms: Vec<(SharedString, bool)> = self.platforms.iter().map(|p| (platform_name(p).into(), *p == self.platform)).collect();
        let platform = select_field(
            "store-platform",
            Some(tr!("Platform:")),
            platform_name(&self.platform),
            self.platforms.len() < 2,
            self.platform_open,
            platforms,
            cx,
            |this: &mut Self, _, cx| {
                this.platform_open = !this.platform_open;
                this.language_open = false;
                this.build_open = false;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| {
                this.platform_open = false;
                this.set_platform(i, cx);
                cx.notify();
            },
        );
        let languages = self.languages().to_vec();
        let current: SharedString = if self.info.is_some() {
            language_name(&self.language).into()
        } else if self.form.info_error.is_some() {
            "".into()
        } else {
            tr!("Loading…").into()
        };
        let options: Vec<(SharedString, bool)> = languages.iter().map(|l| (language_name(l).into(), *l == self.language)).collect();
        let language = select_field(
            "store-language",
            Some(tr!("Language:")),
            current,
            languages.len() < 2,
            self.language_open,
            options,
            cx,
            |this: &mut Self, _, cx| {
                this.language_open = !this.language_open;
                this.platform_open = false;
                this.build_open = false;
                cx.notify();
            },
            move |this: &mut Self, i, _, cx| {
                if let Some(l) = languages.get(i) {
                    this.language = l.clone();
                }
                this.language_open = false;
                cx.notify();
            },
        );
        Some(div().flex().gap(px(12.)).child(platform.flex_1().min_w_0()).child(language.flex_1().min_w_0()))
    }

    fn version_row(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.store != Store::Gog || self.builds.is_empty() {
            return None;
        }
        let picked = self.build_index();
        let options: Vec<SelectOption> = self
            .builds
            .iter()
            .enumerate()
            .map(|(i, b)| SelectOption {
                label: b.label().into(),
                selected: i == picked,
                note: if i == 0 {
                    Some(tr!("Latest").into())
                } else {
                    (!b.date.is_empty())
                        .then(|| heronite_data::text::format_timestamp(&b.date, heronite_data::text::DateLocale::current()).into())
                },
                ..Default::default()
            })
            .collect();
        let current = self.builds.get(picked).map(|b| b.label()).unwrap_or_default();
        let current = if picked == 0 { tr!("{version} (latest)", version = current) } else { current };
        let select = select_menu_field(
            "store-build",
            Some(tr!("Version:")),
            current,
            self.builds.len() < 2,
            self.build_open,
            options,
            None,
            cx,
            |this: &mut Self, _, cx| {
                this.build_open = !this.build_open;
                this.platform_open = false;
                this.language_open = false;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| {
                this.build_open = false;
                this.set_build(i, cx);
                cx.notify();
            },
        );
        let mut col = div().flex().flex_col().gap(px(6.)).child(select);
        if self.build.is_some() {
            col = col.child(meta_text(tr!(
                "An older version is not updated automatically. To get the newest one later, choose \"Update to the latest version\" in the game's menu."
            )));
        }
        Some(col)
    }

    fn file_row(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.files.len() < 2 {
            return None;
        }
        let picked = self.file_index();
        let options: Vec<SelectOption> = self
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| SelectOption {
                label: f.name.clone().into(),
                selected: i == picked,
                note: Some(file_note(f).into()),
                ..Default::default()
            })
            .collect();
        let current = self.files.get(picked).map(|f| f.name.clone()).unwrap_or_default();
        let select = select_menu_field(
            "store-file",
            Some(tr!("File:")),
            current,
            false,
            self.file_open,
            options,
            None,
            cx,
            |this: &mut Self, _, cx| {
                this.file_open = !this.file_open;
                this.form.wine_open = false;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| {
                this.file_open = false;
                this.set_file(i, cx);
                cx.notify();
            },
        );
        let mut col = div().flex().flex_col().gap(px(6.)).child(select);
        if self.file_is_foreign() {
            col = col.child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::caution_text())
                    .child(tr!("This file is for ARM processors: it does not run on this PC.")),
            );
        }
        Some(col)
    }

    fn install_body(&mut self, cx: &mut Context<Self>) -> Div {
        let choices = [self.choice_row(cx), self.version_row(cx), self.file_row(cx)].into_iter().flatten().collect();
        let form = render::install_card(self, choices, cx);
        let dlcs = render::dlc_list(self, cx)
            .map(|list| div().flex().flex_col().gap(px(8.)).child(caption(tr!("Components to install"))).child(list));
        div().flex().flex_col().gap(px(14.)).child(form).children(dlcs)
    }
}

impl Render for StoreInstallDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return console::render(self, cx);
        }
        let body = if self.form.importing {
            div().flex().flex_col().gap(px(14.)).child(render::import_card(self, cx))
        } else {
            self.install_body(cx)
        };
        render::install_dialog(self, body, cx)
    }
}
