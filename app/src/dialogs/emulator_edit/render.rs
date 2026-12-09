//! Rendering of the emulator form pieces.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_emulation::catalog::emulator_definition;
use heronite_emulation::detect::profiles_for_definition;
use heronite_emulation::{emulator_definitions, SystemEnv};
use heronite_i18n::{tr, trn};

use super::{kind_of_pick, text_of, EmulatorEditDialog, Menu, KINDS, WORKING_DIRS};
use crate::dialogs::scan_roms::profile_label;
use crate::dialogs::system_picker::{self, SystemSelection};
use crate::dialogs::DialogEvent;
use crate::theme;
use crate::ui::controls::{action_button, button, button_sm, caption, ButtonKind};
use crate::ui::fields::{choose_path, meta_text, panel, path_field, select_field, select_menu_field, text_field};
use heronite_emulation::pathutil::has_dir;

impl EmulatorEditDialog {
    pub(super) fn render_fields(&mut self, mut body: Div, cx: &mut Context<Self>) -> Div {
        let flatpak = self.launch_kind == "flatpak";
        let exe_value = text_of(&self.executable, cx);
        if self.create {
            let mut options: Vec<(SharedString, bool)> = vec![(tr!("Custom").into(), self.definition_id == "custom")];
            let defs: Vec<_> = emulator_definitions().iter().filter(|d| d.id != "custom").collect();
            options.extend(defs.iter().map(|d| (SharedString::from(d.name.clone()), d.id == self.definition_id)));
            let current = emulator_definition(&self.definition_id).map(|d| d.name.clone()).unwrap_or_default();
            let ids: Vec<String> = std::iter::once("custom".to_string()).chain(defs.iter().map(|d| d.id.clone())).collect();
            body = body
                .child(meta_text(tr!(
                    "Pick an emulator from the catalog to start with its platforms and arguments, or Custom to describe any program."
                )))
                .child(select_field(
                    "emu-def",
                    Some(tr!("Emulator")),
                    if self.definition_id == "custom" { tr!("Custom").to_string() } else { current },
                    false,
                    self.menu == Some(Menu::Definition),
                    options,
                    cx,
                    |this: &mut Self, _, cx| {
                        this.menu = if this.menu == Some(Menu::Definition) { None } else { Some(Menu::Definition) };
                        cx.notify();
                    },
                    move |this: &mut Self, i, _, cx| {
                        if let Some(id) = ids.get(i) {
                            this.select_definition(&id.clone(), cx);
                        }
                    },
                ));
        }
        body = body.child(text_field(tr!("Name"), &self.name));
        let kind_label = KINDS.iter().find(|k| k.0 == self.launch_kind).map(|k| tr(k.1)).unwrap_or(tr!("Native (Linux)"));
        // Windows runs every emulator as it is.
        body = body.when(!cfg!(windows), |body| {
            body.child(select_field(
                "emu-kind",
                Some(tr!("Run as")),
                kind_label,
                false,
                self.menu == Some(Menu::Kind),
                KINDS.iter().map(|k| (SharedString::from(tr(k.1)), k.0 == self.launch_kind)).collect(),
                cx,
                |this: &mut Self, _, cx| {
                    this.menu = if this.menu == Some(Menu::Kind) { None } else { Some(Menu::Kind) };
                    cx.notify();
                },
                |this: &mut Self, i, _, cx| {
                    this.launch_kind = KINDS[i].0.to_string();
                    this.menu = None;
                    if this.launch_kind == "flatpak" && text_of(&this.flatpak_id, cx).is_empty() {
                        if let Some(fid) = emulator_definition(&this.definition_id).and_then(|d| d.flatpak_id.clone()) {
                            let input = this.flatpak_id.clone();
                            this.set_later(&input, fid);
                        }
                    }
                    cx.notify();
                },
            ))
        });
        if flatpak {
            body = body.child(text_field(tr!("Flatpak application id"), &self.flatpak_id));
        } else {
            let has = !exe_value.is_empty();
            body = body.child(path_field(
                "emu-exe-pick",
                Some(tr!("Executable")),
                &self.executable,
                has,
                false,
                cx.listener(move |this, _, window, cx| {
                    if has {
                        this.executable.update(cx, |s, cx| s.set_value("", window, cx));
                        cx.notify();
                    } else {
                        choose_path(window, cx, false, tr!("Emulator executable"), |this: &mut Self, p, window, cx| {
                            this.executable.update(cx, |s, cx| s.set_value(p.clone(), window, cx));
                            this.launch_kind = kind_of_pick(&p, &this.launch_kind);
                            if this.create {
                                let (def, kind) = (this.definition_id.clone(), this.launch_kind.clone());
                                if emulator_definition(&def).is_some_and(|d| d.profiles.iter().any(|p| p.core.is_some())) {
                                    this.profiles = profiles_for_definition(&SystemEnv, &def, &p, &kind);
                                    this.open_profile = None;
                                    this.form = None;
                                }
                            }
                            cx.notify();
                        });
                    }
                }),
            ));
            if has && !std::path::Path::new(&exe_value).exists() && has_dir(&exe_value) {
                body = body.child(div().text_size(px(13.33)).text_color(theme::danger_text()).child(tr!("This file does not exist.")));
            }
        }
        let dir_value = text_of(&self.install_dir, cx);
        let has_dir = !dir_value.is_empty();
        body = body
            .child(path_field(
                "emu-dir-pick",
                Some(tr!("Install folder (optional)")),
                &self.install_dir,
                has_dir,
                false,
                cx.listener(move |this, _, window, cx| {
                    if has_dir {
                        this.install_dir.update(cx, |s, cx| s.set_value("", window, cx));
                        cx.notify();
                    } else {
                        choose_path(window, cx, true, tr!("Install folder"), |this: &mut Self, p, window, cx| {
                            this.install_dir.update(cx, |s, cx| s.set_value(p, window, cx));
                            cx.notify();
                        });
                    }
                }),
            ))
            .child(meta_text(tr!("{EmulatorDir} in arguments. Leave empty to use the executable's folder.")));
        body
    }

    pub(super) fn render_profiles(&mut self, mut body: Div, cx: &mut Context<Self>) -> Div {
        body = body.child(caption(tr!("Profiles"))).child(meta_text(tr!(
            "One per system. Arguments may use {ImagePath} (the ROM), {ImageName}, {ImageNameNoExt}, {ImageDir}, {EmulatorDir}, {CorePath}, {Name} and {InstallDir}."
        )));
        for i in 0..self.profiles.len() {
            body = body.child(self.render_profile_card(i, cx));
        }
        let missing = self.missing_catalog_profiles();
        let mut adders = div().flex().gap(px(8.)).child(
            button("prof-add", ButtonKind::Glass, tr!("Add profile"))
                .on_click(cx.listener(|this, _, window, cx| this.add_profile(window, cx))),
        );
        if !missing.is_empty() {
            adders = adders.child(
                button("prof-add-catalog", ButtonKind::Glass, trn!(missing.len(), "Add {n} catalog profile", "Add {n} catalog profiles"))
                    .on_click(cx.listener(|this, _, _, cx| this.add_catalog_profiles(cx))),
            );
        }
        body.child(adders)
    }

    /// The Ludusavi entry that backs up the saves of all its games, and the
    /// user's Ludusavi custom games to pick it from.
    pub(super) fn render_saves(&self, body: Div, cx: &mut Context<Self>) -> Div {
        if !super::offers_saves() {
            return body;
        }
        let mut body =
            body.child(caption(tr!("Saves"))).child(text_field(tr!("Ludusavi entry (optional)"), &self.ludusavi_entry)).child(meta_text(tr!(
                "The name of a game or custom entry in Ludusavi that holds the saves of every game this emulator runs. After playing any of them, that entry is backed up. Leave empty to back up each game under its own name."
            )));
        if !self.ludusavi_games.is_empty() {
            let current = text_of(&self.ludusavi_entry, cx);
            let mut picks = div().flex().flex_wrap().items_center().gap(px(8.)).child(meta_text(tr!("Your Ludusavi custom entries:")));
            for (i, name) in self.ludusavi_games.iter().enumerate() {
                let kind = if *name == current { ButtonKind::Primary } else { ButtonKind::Glass };
                let value = name.clone();
                picks = picks.child(button_sm(SharedString::from(format!("emu-ludusavi-{i}")), kind, name.clone()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        let value = value.clone();
                        this.ludusavi_entry.update(cx, |s, cx| s.set_value(value, window, cx));
                        cx.notify();
                    },
                )));
            }
            body = body.child(picks);
        }
        body
    }

    fn render_profile_card(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let can_remove = self.profiles.len() > 1;
        let p = self.profiles[i].clone();
        let users = self.profile_users(&p);
        let open = self.open_profile == Some(i);
        let summary = format!(
            "{}  \u{b7}  {}",
            if p.arguments.is_empty() { tr!("(catalog arguments)").to_string() } else { p.arguments.clone() },
            if let Some(glob) = p.rom_glob.as_deref().filter(|g| !g.is_empty()) {
                glob.to_string()
            } else if p.extensions.is_empty() {
                tr!("any extension").to_string()
            } else {
                p.extensions.join(", ")
            }
        );
        let remove_block = if !can_remove {
            Some(tr!("An emulator needs at least one profile."))
        } else if users > 0 {
            Some(tr!("A ROM folder uses this profile."))
        } else {
            None
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().font_weight(theme::W_BOLD).text_size(px(16.)).truncate().child(profile_label(&p)))
                    .child(div().text_size(px(13.33)).text_color(theme::text_bright()).truncate().child(summary)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(8.))
                    .child(
                        button(
                            SharedString::from(format!("prof-edit-{i}")),
                            ButtonKind::Glass,
                            if open { tr!("Done") } else { tr!("Edit") },
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.open_profile == Some(i) {
                                this.close_form(cx);
                                cx.notify();
                            } else {
                                this.edit_profile(i, window, cx);
                            }
                        })),
                    )
                    .child(action_button(
                        SharedString::from(format!("prof-rm-{i}")),
                        ButtonKind::Glass,
                        tr!("Remove"),
                        remove_block.is_none(),
                        cx.listener(move |this, _, _, cx| this.remove_profile(i, cx)),
                    )),
            );
        let mut card = panel().child(header);
        if let Some(why) = remove_block.filter(|_| open && users > 0) {
            card = card.child(meta_text(why));
        }
        if open {
            if let Some(f) = self.form.as_ref() {
                let (name, args, ext, rom_glob, core) =
                    (f.name.clone(), f.arguments.clone(), f.extensions.clone(), f.rom_glob.clone(), f.core.clone());
                let system = self.render_profile_system(f, cx);
                let wd = f.working_dir.clone().unwrap_or_default();
                let wd_label = WORKING_DIRS.iter().find(|w| w.0 == wd).map(|w| tr(w.1)).unwrap_or(tr!("Default"));
                let glob_value = text_of(&rom_glob, cx);
                let glob_err = (!glob_value.is_empty()).then(|| heronite_emulation::glob::validate(&glob_value).err()).flatten();
                let presets = heronite_emulation::glob::presets_for_profile(p.platform_id.as_deref(), &p.extensions);
                let mut preset_row = div().flex().flex_wrap().items_center().gap(px(6.));
                for preset in presets {
                    let pat = preset.pattern.clone();
                    let active = glob_value == pat;
                    let target = rom_glob.clone();
                    preset_row = preset_row.child(
                        button_sm(
                            SharedString::from(format!("prof-preset-{i}-{}", preset.id)),
                            if active { ButtonKind::Primary } else { ButtonKind::Glass },
                            tr(preset.label),
                        )
                        .on_click(cx.listener(move |_, _, window, cx| {
                            let pat = pat.clone();
                            target.update(cx, |s, cx| s.set_value(pat, window, cx));
                            cx.notify();
                        })),
                    );
                }
                if !glob_value.is_empty() {
                    let target = rom_glob.clone();
                    preset_row = preset_row.child(
                        button_sm(SharedString::from(format!("prof-preset-clear-{i}")), ButtonKind::Ghost, tr!("Clear")).on_click(
                            cx.listener(move |_, _, window, cx| {
                                target.update(cx, |s, cx| s.set_value("", window, cx));
                                cx.notify();
                            }),
                        ),
                    );
                }
                card = card
                    .child(text_field(tr!("Profile name"), &name))
                    .child(system)
                    .child(text_field(tr!("Arguments"), &args))
                    .child(text_field(tr!("ROM extensions (comma-separated)"), &ext))
                    .child(text_field(tr!("ROM glob pattern (optional)"), &rom_glob))
                    .child(meta_text(tr!(
                        "Steam ROM Manager syntax (for example {example}). Leave empty to scan by file extensions.",
                        example = "${title}/@(*[BASE]*.nsp|*.xci)"
                    )))
                    .child(preset_row)
                    .children(glob_err.map(|e| div().text_color(theme::danger_text()).text_size(px(12.5)).child(e)));
                if self.core_relevant(&p) {
                    let has_core = !text_of(&core, cx).is_empty();
                    card = card.child(path_field(
                        SharedString::from(format!("prof-core-{i}")),
                        Some(super::core_label()),
                        &core,
                        has_core,
                        false,
                        cx.listener(move |this, _, window, cx| {
                            let core = this.form.as_ref().map(|f| f.core.clone());
                            let Some(core) = core else { return };
                            if has_core {
                                core.update(cx, |s, cx| s.set_value("", window, cx));
                                cx.notify();
                            } else {
                                choose_path(window, cx, false, tr!("Libretro core"), move |_: &mut Self, p, window, cx| {
                                    core.update(cx, |s, cx| s.set_value(p, window, cx));
                                    cx.notify();
                                });
                            }
                        }),
                    ));
                }
                card = card.child(select_field(
                    "prof-wd",
                    Some(tr!("Working folder")),
                    wd_label,
                    false,
                    self.menu == Some(Menu::WorkingDir),
                    WORKING_DIRS.iter().map(|w| (SharedString::from(tr(w.1)), w.0 == wd)).collect(),
                    cx,
                    |this: &mut Self, _, cx| {
                        this.menu = if this.menu == Some(Menu::WorkingDir) { None } else { Some(Menu::WorkingDir) };
                        cx.notify();
                    },
                    |this: &mut Self, i, _, cx| {
                        if let Some(f) = this.form.as_mut() {
                            f.working_dir = (!WORKING_DIRS[i].0.is_empty()).then(|| WORKING_DIRS[i].0.to_string());
                        }
                        this.menu = None;
                        cx.notify();
                    },
                ));
            }
        }
        card
    }

    /// The open profile's System: the searchable list of systems, and the
    /// name of one of the user's own.
    fn render_profile_system(&self, f: &super::ProfileForm, cx: &mut Context<Self>) -> Div {
        let selection = f.system.named(&text_of(&f.system_custom, cx));
        let (label, options) = system_picker::build_select_options(&selection);
        let select = select_menu_field(
            "prof-system",
            Some(tr!("System (optional)")),
            label,
            false,
            self.menu == Some(Menu::System),
            options,
            Some(&f.system_filter),
            cx,
            |this: &mut Self, window, cx| {
                this.menu = if this.menu == Some(Menu::System) { None } else { Some(Menu::System) };
                let open = this.menu.is_some();
                if let Some(filter) = this.form.as_ref().map(|f| f.system_filter.clone()) {
                    filter.update(cx, |s, cx| {
                        s.set_value("", window, cx);
                        if open {
                            s.focus(window, cx);
                        }
                    });
                }
                cx.notify();
            },
            |this: &mut Self, i, window, cx| {
                this.menu = None;
                let Some(f) = this.form.as_mut() else { return };
                let (selection, name) = system_picker::pick(i, &text_of(&f.system_filter, cx), &text_of(&f.system_custom, cx));
                f.system = selection;
                if let Some(name) = name {
                    f.system_custom.update(cx, |s, cx| s.set_value(name, window, cx));
                }
                f.system_filter.update(cx, |s, cx| s.set_value("", window, cx));
                cx.notify();
            },
        );
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(select)
            .child(meta_text(tr!("The console or system games launch on. Used to group and filter your library.")))
            .when(matches!(f.system, SystemSelection::Custom(_)), |d| {
                d.child(text_field(tr!("Custom system name"), &f.system_custom)).child(meta_text(tr!(
                    "Shows up under this name in your library and categories. Automatic console metadata may not match."
                )))
            })
    }

    pub(super) fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .gap(px(10.))
            .child(
                button("emu-edit-cancel", ButtonKind::Ghost, tr!("Cancel"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))),
            )
            .child(action_button(
                "emu-edit-save",
                ButtonKind::Primary,
                if self.saving {
                    tr!("Saving\u{2026}")
                } else if self.create {
                    tr!("Add emulator")
                } else {
                    tr!("Save")
                },
                !self.saving,
                cx.listener(|this, _, _, cx| this.save(cx)),
            ))
            .into_any_element()
    }
}
