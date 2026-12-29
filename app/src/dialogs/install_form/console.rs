use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::util::file_size_local;
use heronite_i18n::tr;

use super::{InstallForm, InstallView};
use crate::console::browser::{Browser, BrowserEvent, PickKind};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row, Value};
use crate::console::{hint, Btn, Hint, Pad};
use crate::dialogs::{text_of, DialogEvent};
use crate::icons::Icon;
use crate::theme;

impl InstallForm {
    pub(in crate::dialogs) fn sizes_row(&self, sizes: Option<(f64, f64)>) -> Row {
        let text = match (sizes, &self.info_error) {
            (Some((download, disk)), _) => {
                tr!("Download {download}  \u{b7}  On disk {disk}", download = file_size_local(download), disk = file_size_local(disk))
            }
            (None, Some(e)) => tr!("Could not read the sizes: {error}", error = e.lines().next().unwrap_or("")),
            (None, None) => tr!("Getting the download and install size\u{2026}").into(),
        };
        Row::info("sizes", tr!("Size"), text).icon(Icon::FaHardDrive)
    }

    pub(in crate::dialogs) fn path_row(&self, cx: &App) -> Row {
        Row::text("path", tr!("Install folder"), text_of(&self.path, cx)).icon(Icon::FolderOpen).desc(
            self.space
                .as_ref()
                .map(|s| {
                    if s.writable {
                        tr!("Free space: {space}", space = s.message)
                    } else {
                        tr!("Free space: {space} (may not be writable)", space = s.message)
                    }
                })
                .unwrap_or_default(),
        )
    }

    pub(in crate::dialogs) fn push_dlc_rows(&self, rows: &mut Vec<Row>) {
        if self.dlcs.is_empty() {
            return;
        }
        rows.push(Row::header("DLC"));
        rows.push(Row::toggle("dlc-all", tr!("Install all DLCs"), self.dlcs.iter().all(|d| d.on)));
        for (i, dlc) in self.dlcs.iter().enumerate() {
            rows.push(Row::toggle(SharedString::from(format!("dlc{i}")), dlc.title.clone(), dlc.on));
        }
    }

    fn push_wine_rows(&self, rows: &mut Vec<Row>, cx: &App) {
        rows.push(Row::header("Wine"));
        rows.push(
            Row::toggle("shared", tr!("Use the shared Wine prefix"), self.shared_prefix)
                .desc(tr!("Only if you know what you are doing: games can break each other's dependencies")),
        );
        if self.shared_prefix {
            return;
        }
        rows.push(Row::text("prefix", tr!("Wine prefix"), text_of(&self.prefix, cx)).icon(Icon::FolderOpen));
        if self.wine_list.is_empty() {
            rows.push(Row::info(
                "wine",
                tr!("Wine version"),
                if self.wine_loaded { crate::dialogs::no_wine_text(cx) } else { tr!("Looking for Wine and Proton\u{2026}").into() },
            ));
        } else {
            let names = self.wine_list.iter().map(|w| SharedString::from(w.name.clone())).collect();
            rows.push(Row::choice("wine", tr!("Wine version"), names, self.wine_pick).icon(Icon::WineBar));
        }
    }

    pub(in crate::dialogs) fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        vec![hint(Btn::A, tr!("Select")), hint(Btn::LeftRight, tr!("Change")), hint(Btn::B, tr!("Cancel"))]
    }
}

fn rows<T: InstallView>(this: &T, cx: &App) -> Vec<Row> {
    let form = this.form();
    let import_path = text_of(&form.import_path, cx);
    let has_folder = !import_path.is_empty();
    let mut rows = Vec::new();
    if form.importing {
        rows.push(
            Row::text("import-path", tr!("Game folder"), import_path)
                .icon(Icon::FolderOpen)
                .desc(tr!("The folder that holds the installed game files")),
        );
    } else {
        this.install_rows(&mut rows, cx);
    }
    if this.wine_applies() {
        form.push_wine_rows(&mut rows, cx);
    }
    rows.push(Row::header(""));
    if form.importing {
        rows.push(Row::action("import", tr!("Import")).icon(Icon::Check).enabled(has_folder));
        rows.push(Row::action("mode", tr!("Download and install instead")).icon(Icon::Download));
    } else {
        rows.push(Row::action("install", this.install_label()).icon(Icon::Download).enabled(this.can_install(cx)));
        if this.can_import() {
            rows.push(Row::action("mode", tr!("Import an existing install instead")).icon(Icon::FolderOpen));
        }
    }
    rows.push(Row::action("cancel", tr!("Cancel")));
    rows
}

fn pick_folder<T: InstallView>(this: &mut T, input: Entity<InputState>, title: &str, window: &mut Window, cx: &mut Context<T>) {
    let start = std::path::PathBuf::from(input.read(cx).value().to_string());
    let browser = cx.new(|cx| Browser::new(title.to_string(), PickKind::Folder, Some(&start), cx));
    let sub = cx.subscribe_in(&browser, window, move |this, _, ev: &BrowserEvent, window, cx| {
        if let BrowserEvent::Picked(p) = ev {
            let v = p.display().to_string();
            input.update(cx, |s, cx| s.set_value(v, window, cx));
            this.check_space(cx);
        }
        this.form_mut().layer.close();
        cx.notify();
    });
    this.form_mut().layer.open(&browser, sub);
}

pub(in crate::dialogs) fn render<T: InstallView>(this: &mut T, cx: &mut Context<T>) -> AnyElement {
    let rows = rows(this, cx);
    let store = this.store_name();
    let form = this.form_mut();
    let kicker = if form.importing { tr!("Import game") } else { tr!("Install") };
    let list = form.console_list.render_cards(format!("console-{}-install", T::ID), &rows, !form.layer.is_open());
    div()
        .absolute()
        .inset_0()
        .bg(theme::console_bg())
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(u(76.))
                .px(u(46.))
                .child(kit::wordmark(&store))
                .child(div().flex_1())
                .child(kit::clock()),
        )
        .child(
            div().flex().flex_col().gap(u(4.)).px(u(46.)).pb(u(16.)).child(kit::kicker(kicker)).child(kit::title(form.title.clone(), 40.)),
        )
        .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(76.)).child(list))
        .children(form.layer.view())
        .into_any_element()
}

pub(in crate::dialogs) fn on_pad<T: InstallView>(this: &mut T, pad: Pad, window: &mut Window, cx: &mut Context<T>) -> bool {
    if this.form_mut().layer.pad(pad, window, cx) {
        cx.notify();
        return true;
    }
    let rows = rows(this, cx);
    let form = this.form_mut();
    match form.console_list.on_pad(pad, &rows) {
        Outcome::Changed(id, value) => match (id.as_ref(), value) {
            ("dlc-all", Value::Toggle(on)) => form.dlcs.iter_mut().for_each(|d| d.on = on),
            ("shared", Value::Toggle(on)) => form.shared_prefix = on,
            ("wine", Value::Choice { index, .. }) => form.wine_pick = index,
            (id, value) => match (id.strip_prefix("dlc").and_then(|n| n.parse::<usize>().ok()), value) {
                (Some(i), Value::Toggle(on)) => {
                    if let Some(d) = form.dlcs.get_mut(i) {
                        d.on = on;
                    }
                }
                (_, value) => this.row_changed(id, value, cx),
            },
        },
        Outcome::Activate(id) => match id.as_ref() {
            "path" => {
                let input = form.path.clone();
                pick_folder(this, input, tr!("Install folder"), window, cx);
            }
            "import-path" => {
                let input = form.import_path.clone();
                pick_folder(this, input, tr!("Game folder"), window, cx);
            }
            "prefix" => {
                let input = form.prefix.clone();
                pick_folder(this, input, tr!("Wine prefix"), window, cx);
            }
            "install" => this.install(cx),
            "import" => this.import(cx),
            "mode" => {
                this.toggle_mode(cx);
                this.form_mut().console_list.reset();
            }
            "cancel" => cx.emit(DialogEvent::Close),
            _ => {}
        },
        Outcome::Ignored => return false,
        _ => {}
    }
    cx.notify();
    true
}
