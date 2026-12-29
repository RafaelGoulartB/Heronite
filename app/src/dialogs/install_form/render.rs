use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::util::file_size_local;
use heronite_i18n::tr;
use serde_json::Value;

use super::{InstallForm, InstallView};
use crate::dialogs::{text_of, DialogEvent};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button, card, card_box, checkbox, error_box, ButtonKind};
use crate::ui::dialog::{dialog, title_of, DialogProps};
use crate::ui::fields::{choose_path, meta_text, path_field, select_field};
use crate::ui::icon;

fn id<T: InstallView>(part: &str) -> String {
    format!("{}-{part}", T::ID)
}

impl InstallForm {
    fn size_row(&self, sizes: Option<(f64, f64)>) -> Div {
        let cell = |ic: Icon, label: &str, value: String| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(ic, px(16.), theme::text_primary()))
                .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(format!("{label}:")))
                .child(div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(value))
        };
        let mut row = div().flex().flex_wrap().gap_x(px(28.)).gap_y(px(6.));
        if let Some((download, disk)) = sizes {
            row = row.child(cell(Icon::Download, tr!("Download size"), file_size_local(download))).child(cell(
                Icon::FaHardDrive,
                tr!("Install size"),
                file_size_local(disk),
            ));
        } else if let Some(err) = &self.info_error {
            row = row.child(error_box(err.lines().next().unwrap_or("").to_string()));
        } else {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::FaSpinner, px(16.), theme::text_primary()))
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Getting download and install size..."))),
            );
        }
        row
    }

    fn space_line(&self, sizes: Option<(f64, f64)>) -> Option<Div> {
        let space = self.space.as_ref()?;
        let after = self.free_after_queue()? - sizes.map_or(0., |s| s.1);
        let enough = sizes.is_none() || after >= 0.;
        let mut line = div()
            .text_size(px(13.))
            .text_color(theme::text_muted())
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(tr!("Space available: {space}", space = space.message));
        if self.reserved > 0 {
            line = line.child(tr!("({size} for the download queue)", size = file_size_local(self.reserved as f64)));
        }
        if sizes.is_some() && enough {
            line = line.child(tr!(" - After install: {size}", size = file_size_local(after)));
        }
        if !space.writable {
            line = line.child(div().text_color(theme::caution_text()).child(tr!("Warning: path might not be writable.")));
        }
        if !enough {
            line = line.child(div().text_color(theme::caution_text()).child(tr!("(Not enough disk space)")));
        }
        Some(line)
    }
}

/// `choices` are the store's own fields, above the sizes.
pub(in crate::dialogs) fn install_card<T: InstallView>(this: &T, choices: Vec<Div>, cx: &mut Context<T>) -> Div {
    let form = this.form();
    let sizes = this.sizes();
    let place = path_field(
        id::<T>("path-pick"),
        Some(tr!("Select install path")),
        &form.path,
        !text_of(&form.path, cx).is_empty(),
        false,
        cx.listener(move |_, _, window, cx| {
            choose_path(window, cx, true, tr!("Select install path"), |this: &mut T, p, window, cx| {
                this.form().path.update(cx, |s, cx| s.set_value(p, window, cx));
                this.check_space(cx);
                cx.notify();
            });
        }),
    );
    card_box().py(px(16.)).gap(px(14.)).children(choices).child(form.size_row(sizes)).child(place).children(form.space_line(sizes))
}

pub(in crate::dialogs) fn import_card<T: InstallView>(this: &T, cx: &mut Context<T>) -> Div {
    let form = this.form();
    let has = !text_of(&form.import_path, cx).is_empty();
    card_box().py(px(16.)).child(path_field(
        id::<T>("import-pick"),
        Some(tr!("Select game folder")),
        &form.import_path,
        has,
        false,
        cx.listener(move |this: &mut T, _, window, cx| {
            if has {
                this.form().import_path.update(cx, |s, cx| s.set_value("", window, cx));
                cx.notify();
            } else {
                choose_path(window, cx, true, tr!("Choose the game folder to import"), |this: &mut T, p, window, cx| {
                    this.form().import_path.update(cx, |s, cx| s.set_value(p, window, cx));
                    cx.notify();
                });
            }
        }),
    ))
}

pub(in crate::dialogs) fn dlc_list<T: InstallView>(this: &T, cx: &mut Context<T>) -> Option<Stateful<Div>> {
    let dlcs = &this.form().dlcs;
    if dlcs.is_empty() {
        return None;
    }
    let all = dlcs.iter().all(|d| d.on);
    let mut rows: Vec<AnyElement> = vec![checkbox(id::<T>("dlc-all"), all, tr!("Install all DLCs"))
        .on_click(cx.listener(move |this: &mut T, _, _, cx| {
            let dlcs = &mut this.form_mut().dlcs;
            let set = !dlcs.iter().all(|d| d.on);
            dlcs.iter_mut().for_each(|d| d.on = set);
            cx.notify();
        }))
        .into_any_element()];
    for (i, dlc) in dlcs.iter().enumerate() {
        rows.push(
            checkbox(format!("{}-dlc-{i}", T::ID), dlc.on, dlc.title.clone())
                .on_click(cx.listener(move |this: &mut T, _, _, cx| {
                    if let Some(d) = this.form_mut().dlcs.get_mut(i) {
                        d.on = !d.on;
                    }
                    cx.notify();
                }))
                .into_any_element(),
        );
    }
    Some(div().id(id::<T>("dlc-list")).max_h(px(240.)).overflow_y_scroll().child(card(rows)))
}

fn wine_section<T: InstallView>(this: &T, cx: &mut Context<T>) -> Option<Div> {
    if !this.wine_applies() {
        return None;
    }
    let form = this.form();
    let toggle = div()
        .id(id::<T>("wine-toggle"))
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .py(px(8.))
        .text_size(px(14.))
        .text_color(theme::text_primary())
        .on_click(cx.listener(|this: &mut T, _, _, cx| {
            let form = this.form_mut();
            form.wine_details = !form.wine_details;
            cx.notify();
        }))
        .child(icon(if form.wine_details { Icon::ExpandMore } else { Icon::ChevronRight }, px(18.), theme::text_primary()))
        .child(tr!("Show Wine settings"));
    let mut col = card_box().gap(px(10.)).pb(px(14.)).child(toggle);
    let no_wine = form.wine_loaded && form.wine_list.is_empty();
    if !form.wine_details {
        // Closed, the section still says that there is no Wine and what
        // the automatic GE-Proton is doing.
        if no_wine {
            col = col.child(crate::dialogs::no_proton_note(cx));
        }
        return Some(col);
    }
    let shared = form.shared_prefix;
    col = col.child(checkbox(id::<T>("shared-prefix"), shared, tr!("Use shared Wine prefix")).on_click(cx.listener(
        |this: &mut T, _, window, cx| {
            let form = this.form_mut();
            form.shared_prefix = !form.shared_prefix;
            let value = if form.shared_prefix { form.shared_prefix_path.clone() } else { form.suggested_prefix.clone() };
            form.prefix.update(cx, |s, cx| s.set_value(value, window, cx));
            cx.notify();
        },
    )));
    if shared {
        col = col.child(meta_text(tr!("Only use this option if you know what you are doing. Sharing the same prefix for multiple games can create problems if their dependencies are incompatible.")));
    }
    col = col.child(path_field(
        id::<T>("prefix-pick"),
        Some(tr!("WinePrefix")),
        &form.prefix,
        !text_of(&form.prefix, cx).is_empty(),
        shared,
        cx.listener(move |_, _, window, cx| {
            choose_path(window, cx, true, tr!("Select WinePrefix folder"), |this: &mut T, p, window, cx| {
                this.form().prefix.update(cx, |s, cx| s.set_value(p, window, cx));
                cx.notify();
            });
        }),
    ));
    let current = if shared {
        form.default_wine.as_ref().and_then(|w| w.get("name")).and_then(Value::as_str).unwrap_or("").to_string()
    } else {
        form.wine_list.get(form.wine_pick).map(|w| w.name.clone()).unwrap_or_else(|| {
            if form.wine_loaded {
                crate::dialogs::no_wine_text(cx)
            } else {
                tr!("Looking for Wine and Proton...").into()
            }
        })
    };
    let options: Vec<(SharedString, bool)> =
        form.wine_list.iter().enumerate().map(|(i, w)| (w.name.clone().into(), i == form.wine_pick)).collect();
    col = col.child(select_field(
        &id::<T>("wine"),
        Some(tr!("Wine version:")),
        current,
        shared || form.wine_list.is_empty(),
        form.wine_open,
        options,
        cx,
        |this: &mut T, _, cx| {
            let form = this.form_mut();
            form.wine_open = !form.wine_open;
            cx.notify();
        },
        |this: &mut T, i, _, cx| {
            let form = this.form_mut();
            form.wine_pick = i;
            form.wine_open = false;
            cx.notify();
        },
    ));
    if no_wine {
        col = col.child(crate::dialogs::no_proton_note(cx));
    }
    Some(col)
}

pub(in crate::dialogs) fn install_dialog<T: InstallView>(this: &T, body: Div, cx: &mut Context<T>) -> AnyElement {
    let form = this.form();
    let importing = form.importing;
    let body = body.children(wine_section(this, cx));
    let primary = if importing {
        action_button(
            id::<T>("do-import"),
            ButtonKind::Primary,
            tr!("Import"),
            !text_of(&form.import_path, cx).is_empty(),
            cx.listener(|this: &mut T, _, _, cx| this.import(cx)),
        )
    } else {
        action_button(
            id::<T>("do-install"),
            ButtonKind::Primary,
            this.install_label(),
            this.can_install(cx),
            cx.listener(|this: &mut T, _, _, cx| this.install(cx)),
        )
    };
    let switch = this.can_import().then(|| {
        button(id::<T>("switch-mode"), ButtonKind::Glass, if importing { tr!("Install") } else { tr!("Import game") })
            .on_click(cx.listener(|this: &mut T, _, _, cx| this.toggle_mode(cx)))
    });
    let footer = div().flex().gap(px(10.)).children(switch).child(primary).into_any_element();
    let entity = cx.entity().downgrade();
    let what = if importing { tr!("Import game") } else { tr!("Install") };
    dialog(
        DialogProps::new(id::<T>("install"), Icon::Download, title_of(what, &form.title), 600.).lead(if importing {
            crate::dialogs::import_folder_text()
        } else {
            Default::default()
        }),
        body.into_any_element(),
        Some(footer),
        move |_, cx| {
            entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
        },
    )
    .into_any_element()
}
