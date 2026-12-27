use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_mods::fluffy::{self, Group, OptionRow};
use heronite_mods::{GameDirs, ModSource};

use super::{ModsPanel, View};
use crate::dialogs::art_images::whole_picture;
use crate::icons::Icon;
use crate::pages::icon_action;
use crate::theme;
use crate::ui::controls::{button_sm, caption, card_box, icon_button_sm, panel_button, toggle, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::{fields, icon, scroll_of, tooltip, tooltip_titled, with_scrollbar};

const OPTION_HEIGHT: f32 = 34.;
const OPTION_GAP: f32 = 3.;
const OPTIONS_MAX_HEIGHT: f32 = 320.;
const OPTIONS_MAX_WIDTH: f32 = 360.;
const BROWSER_INSET: f32 = 70.;
const INLINE_PREVIEW_MIN_WIDTH: f32 = 466.;
const PREVIEW_GAP: f32 = 10.;

fn active_options(v: &View) -> HashSet<(&str, usize)> {
    fluffy::enabled_layers(&v.g.list)
        .into_iter()
        .filter_map(|layer| layer.part.map(|(index, _)| (layer.entry.id.as_str(), index)))
        .collect()
}

#[derive(Clone)]
pub(super) struct Screenshot {
    title: String,
    path: PathBuf,
    cache_key: String,
}

struct VisibleOption<'a> {
    row: OptionRow<'a>,
    submenu: Option<bool>,
    screenshot: Option<Screenshot>,
}

fn visible_options<'a>(rows: &[OptionRow<'a>], expanded: &HashSet<(String, usize)>, dirs: &GameDirs) -> Vec<VisibleOption<'a>> {
    let mut collapsed = None;
    rows.iter()
        .enumerate()
        .filter_map(|(i, &row)| {
            if collapsed.is_some_and(|depth| row.depth > depth) {
                return None;
            }
            let submenu =
                rows.get(i + 1).filter(|next| next.depth > row.depth).map(|_| expanded.contains(&(row.entry.id.clone(), row.index)));
            collapsed = (submenu == Some(false)).then_some(row.depth);
            let screenshot = row.part.preview(dirs, &row.entry.id, row.index).map(|path| Screenshot {
                title: row.part.name.clone(),
                path,
                cache_key: format!("fluffy-{}-{}:{}", row.entry.id, row.index, row.entry.installed_at),
            });
            Some(VisibleOption { row, submenu, screenshot })
        })
        .collect()
}

fn option_button(id: String, symbol: Icon, label: &'static str) -> Stateful<Div> {
    panel_button(id, symbol, 15.).size(px(25.)).bg(transparent_black()).tooltip(tooltip(label))
}

pub(super) fn paused_group_message() -> &'static str {
    tr!("This group is paused. Turn it back on to edit its settings.")
}

fn option_section(contents: Div) -> Div {
    div().flex().flex_col().gap(px(4.)).mx(px(6.)).mb(px(8.)).child(caption(tr!("Options")).m_0().pl(px(18.))).child(contents)
}

impl ModsPanel {
    pub(super) fn fluffy_group_options(&mut self, v: &View, group: &Group<'_>, cx: &mut Context<Self>) -> Div {
        option_section(self.fluffy_option_browser(v, &group.id(), &group.rows, cx))
    }

    pub(super) fn fluffy_options(&mut self, v: &View, id: &str, ids: &[&str], cx: &mut Context<Self>) -> Div {
        let rows = fluffy::groups(&v.g.list)
            .into_iter()
            .flat_map(|group| fluffy::filter_rows(&group.rows, |row| ids.contains(&row.entry.id.as_str())))
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return div().when(ids.len() == 1, |d| {
                d.px(px(10.))
                    .py(px(8.))
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(tr!("Import an add-on for this package to see its options."))
            });
        }
        option_section(self.fluffy_option_browser(v, id, &rows, cx))
    }

    fn fluffy_option_browser(&mut self, v: &View, id: &str, rows: &[OptionRow<'_>], cx: &mut Context<Self>) -> Div {
        let shown = fluffy::filter_rows(rows, |row| !v.g.list.hidden_fluffy_archives.contains(&row.entry.id));
        if shown.is_empty() {
            return div()
                .px(px(8.))
                .py(px(10.))
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(tr!("All archive options are hidden."));
        }
        let active = active_options(v);
        let paused = v.g.list.paused_groups.contains(id);
        let dirs = self.service.read(cx).root().game(&self.key);
        let rows = visible_options(&shown, &self.fluffy_submenus, &dirs);
        let first_screenshot = rows.iter().position(|option| option.screenshot.is_some());
        let focus = self
            .fluffy_focus
            .as_ref()
            .and_then(|(id, key)| rows.iter().position(|option| option.row.entry.id == *id && option.row.part.key == *key))
            .or(first_screenshot);
        let scroll = scroll_of(format!("fluffy-options:{}:{id}", self.key), cx);
        let wheel_scroll = scroll.clone();
        let overflowing = rows.len() as f32 * (OPTION_HEIGHT + OPTION_GAP) - OPTION_GAP > OPTIONS_MAX_HEIGHT;
        let mut list = div()
            .id(format!("fluffy-options-{id}"))
            .flex()
            .flex_col()
            .w_full()
            .max_h(px(OPTIONS_MAX_HEIGHT))
            .overflow_hidden()
            .track_scroll(&scroll)
            .gap(px(OPTION_GAP))
            .when(overflowing, |d| d.pr(px(10.)))
            // Let the drawer scroll once the option list reaches an edge.
            .on_scroll_wheel(move |event, window, cx| {
                let old = wheel_scroll.offset();
                let delta = event.delta.pixel_delta(window.line_height()).y;
                let y = (old.y + delta).clamp(-wheel_scroll.max_offset().y, px(0.));
                if y != old.y {
                    wheel_scroll.set_offset(point(old.x, y));
                    window.refresh();
                    cx.stop_propagation();
                }
            });
        for (i, option) in rows.iter().enumerate() {
            let effective = active.contains(&(option.row.entry.id.as_str(), option.row.index));
            list = list.child(self.fluffy_option(option, &dirs, id, effective, paused, focus == Some(i), cx));
        }
        let list = with_scrollbar(div().flex_1().min_w_0().child(list), "fluffy-options-scrollbar", &scroll, 0., 2.);
        let Some(option) = first_screenshot.and(focus).and_then(|i| rows.get(i)) else {
            return div().child(list);
        };
        // The drawer and installed-mod card add padding around this browser.
        let width = (self.content_width - BROWSER_INSET).max(120.);
        // Reserve the sidebar at the breakpoint so it cannot squeeze the preview
        // back above the options when the drawer switches to two columns.
        let side_by_side = self.column_content_width - BROWSER_INSET >= INLINE_PREVIEW_MIN_WIDTH;
        let split_width = width - PREVIEW_GAP;
        let options_width = (split_width * 0.57).min(OPTIONS_MAX_WIDTH);
        let preview_width = if side_by_side { split_width - options_width } else { width };
        let preview_height = if side_by_side { (preview_width * 0.70).max(140.) } else { 140. };
        let mut preview = div().flex().flex_col().flex_none().min_w_0().gap(px(4.)).when(side_by_side, |d| d.w(px(preview_width)));
        preview = preview.child(div().text_size(px(12.)).text_color(theme::text_muted()).truncate().child(option.row.part.name.clone()));
        preview = preview.child(match &option.screenshot {
            Some(screenshot) => {
                let screenshot = screenshot.clone();
                self.fluffy_picture(&screenshot, preview_width, preview_height, cx)
                    .id(format!("fluffy-preview-{id}"))
                    .w_full()
                    .h(px(preview_height))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .tooltip(tooltip(tr!("Open larger screenshot")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.fluffy_screenshot = Some(screenshot.clone());
                        cx.notify();
                    }))
                    .into_any_element()
            }
            None => div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(preview_height))
                .rounded(px(8.))
                .bg(theme::recess_a(0.28))
                .text_size(px(12.))
                .text_color(theme::text_dim())
                .child(tr!("No screenshot for this option"))
                .into_any_element(),
        });
        let frame = div().flex().gap(px(PREVIEW_GAP));
        if side_by_side {
            frame.items_start().child(list.flex_none().w(px(options_width))).child(preview)
        } else {
            frame.flex_col().child(preview).child(list.w_full())
        }
    }

    pub(super) fn fluffy_archive_visibility_button(&self, v: &View, id: &str, archive_id: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let visible = !v.g.list.hidden_fluffy_archives.contains(archive_id);
        let paused = v.g.list.paused_groups.contains(id);
        let scroll = scroll_of(format!("fluffy-options:{}:{id}", self.key), cx);
        let button_id = format!("fluffy-visibility-{id}-{archive_id}");
        let (symbol, label) = if visible { (Icon::Visibility, tr!("Hide options")) } else { (Icon::VisibilityOff, tr!("Show options")) };
        let archive_id = archive_id.to_owned();
        let scope = id.to_owned();
        icon_action(button_id, symbol, !paused).tooltip(tooltip(if paused { paused_group_message() } else { label })).when(
            !paused,
            |button| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    let key = this.key.clone();
                    this.service.update(cx, |s, cx| s.set_fluffy_archive_visible(&key, &scope, &archive_id, !visible, cx));
                    scroll.set_offset(point(px(0.), px(0.)));
                    window.refresh();
                }))
            },
        )
    }

    fn fluffy_picture(&self, screenshot: &Screenshot, w: f32, h: f32, cx: &mut Context<Self>) -> Div {
        let src = self
            .images
            .update(cx, |images, _| images.get_whole(&screenshot.cache_key, vec![ImageRef::File(screenshot.path.clone())], w, h));
        whole_picture(src)
    }

    pub(super) fn fluffy_screenshot_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let screenshot = self.fluffy_screenshot.as_ref()?;
        let viewport = crate::ui::content_size(window);
        let width = (f32::from(viewport.width) * 0.92).clamp(160., 1360.);
        let height = (f32::from(viewport.height) * 0.92 - 122.).clamp(100., 880.);
        let picture =
            self.fluffy_picture(screenshot, width - 2. * crate::ui::dialog::PAD, height, cx).w_full().h(px(height)).rounded(px(10.));
        let entity = cx.entity().downgrade();
        Some(dialog(
            DialogProps::new("fluffy-screenshot", Icon::Image, screenshot.title.clone(), width).height(height + 36.).priority(50),
            picture.into_any_element(),
            None,
            move |_, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.fluffy_screenshot = None;
                        cx.notify();
                    })
                    .ok();
            },
        ))
    }

    fn fluffy_option(
        &self,
        option: &VisibleOption<'_>,
        dirs: &GameDirs,
        scope: &str,
        effective: bool,
        paused: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let OptionRow { entry, index, part, depth, .. } = option.row;
        let id = entry.id.clone();
        let row_id = format!("fluffy-{id}-{index}");
        let selected = entry.enabled && part.enabled;
        let can_toggle = !part.dummy && !paused;
        let focus_key = (id.clone(), part.key.clone());
        let waiting = selected && !paused && !effective && !part.requirements.is_empty();
        let download = entry.file_title.as_deref().filter(|title| !title.is_empty()).unwrap_or_else(|| entry.download_name());
        let mut details = vec![tr!("Download: {name}", name = download.to_owned())];
        if let Some(version) = entry.version.as_deref().filter(|version| !version.is_empty()) {
            details.push(tr!("Download version: {version}", version = version.to_owned()));
        }
        if let Some(archive) =
            entry.archive.as_deref().and_then(|path| Path::new(path).file_name()?.to_str()).filter(|name| *name != download)
        {
            details.push(tr!("Archive: {name}", name = archive.to_owned()));
        }
        if let ModSource::Nexus { file_id, .. } = &entry.source {
            details.push(tr!("Nexus file ID: {id}", id = *file_id));
        }
        if !part.key.is_empty() && part.key != "." {
            details.push(tr!("Option folder: {path}", path = part.key.clone()));
        }
        let metadata = part.author.iter().chain(part.version.iter()).chain(part.categories.iter()).map(String::as_str).collect::<Vec<_>>();
        if !metadata.is_empty() {
            details.push(metadata.join(" · "));
        }
        if let Some(parent) = &part.addon_for {
            details.push(tr!("Add-on for {name}", name = parent.clone()));
        }
        if let Some(description) = &part.description {
            details.push(description.clone());
        }
        if !part.requirements.is_empty() {
            let names = part.requirements.join(", ");
            details.push(if waiting {
                tr!("Waiting for required mods: {names}", names = names)
            } else {
                tr!("Requires {names}", names = names)
            });
        }
        let name = div().flex_1().min_w_0().flex().pl(px(3.)).child(
            div()
                .id(format!("{row_id}-name"))
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .font_weight(if part.dummy { theme::W_BOLD } else { theme::W_500 })
                .child(part.name.clone())
                .tooltip(tooltip_titled(part.name.clone(), details.join("\n"))),
        );
        let files = (!part.dummy).then(|| {
            let path = fluffy::Layer { entry, part: Some((index, part)) }.path(dirs);
            option_button(format!("{row_id}-files"), Icon::FolderOpen, tr!("Open files")).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_dir(path.clone(), cx);
            }))
        });
        let homepage = part.homepage.clone().map(|url| {
            option_button(format!("{row_id}-homepage"), Icon::OpenInNew, tr!("Mod homepage")).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_url(url.clone(), cx);
                },
            ))
        });
        let submenu = option.submenu.map(|open| {
            let key = (id.clone(), index);
            option_button(
                format!("{row_id}-submenu"),
                if open { Icon::ExpandMore } else { Icon::ChevronRight },
                if open { tr!("Hide add-ons") } else { tr!("Show add-ons") },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if !this.fluffy_submenus.remove(&key) {
                    this.fluffy_submenus.insert(key.clone());
                }
                cx.notify();
            }))
        });
        let switch = (!part.dummy).then(|| {
            let switch_id = format!("{row_id}-enabled");
            let tip = if paused {
                paused_group_message()
            } else if selected {
                tr!("Disable option")
            } else {
                tr!("Enable option")
            };
            toggle(switch_id, selected, paused).tooltip(tooltip(tip))
        });
        let hover_key = focus_key.clone();
        let scope = scope.to_owned();
        div()
            .id(row_id)
            .flex()
            .items_center()
            .flex_none()
            .h(px(OPTION_HEIGHT))
            .gap(px(4.))
            .ml(px(depth.min(4) as f32 * 12.))
            .px(px(6.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(paused && !part.dummy, |row| row.cursor_not_allowed())
            .bg(if focused && !paused {
                theme::accent_tint()
            } else if part.dummy {
                theme::white_a(0.08)
            } else {
                theme::white_a(0.045)
            })
            .when(paused, |row| row.text_color(theme::text_muted()))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over && this.fluffy_screenshot.is_none() && this.fluffy_focus.as_ref() != Some(&hover_key) {
                    this.fluffy_focus = Some(hover_key.clone());
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.fluffy_focus = Some(focus_key.clone());
                if can_toggle {
                    let game_key = this.key.clone();
                    let (id, part_key) = &focus_key;
                    this.service.update(cx, |s, cx| s.set_fluffy_part(&game_key, &scope, id, part_key, !selected, cx));
                }
                cx.notify();
            }))
            .children(submenu)
            .child(name)
            .children(waiting.then(|| icon(Icon::Warning, px(14.), theme::warning())))
            .children(homepage)
            .children(files)
            .children(switch)
    }

    pub(super) fn fluffy_presets(&self, v: &View, cx: &mut Context<Self>) -> Div {
        let names = self.preset_name.clone();
        let save =
            button_sm("fluffy-save-loadout", ButtonKind::Primary, tr!("Save loadout")).on_click(cx.listener(move |this, _, window, cx| {
                let name = names.read(cx).value().trim().to_string();
                if !name.is_empty() {
                    let key = this.key.clone();
                    this.service.update(cx, |s, cx| s.save_fluffy_preset(&key, name, cx));
                    names.update(cx, |input, cx| input.set_value("", window, cx));
                }
            }));
        let mut card = card_box().px(px(14.)).py(px(12.)).gap(px(10.)).child(caption(tr!("Saved loadouts")));
        for (index, preset) in v.g.list.fluffy_presets.iter().enumerate() {
            let name = preset.name.clone();
            let remove_name = name.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().truncate().text_size(px(13.)).child(name.clone()))
                    .child(button_sm(format!("fluffy-load-{index}"), ButtonKind::Glass, tr!("Apply")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let key = this.key.clone();
                            this.service.update(cx, |s, cx| s.apply_fluffy_preset(&key, &name, cx));
                        },
                    )))
                    .child(icon_button_sm(
                        format!("fluffy-remove-{index}"),
                        ButtonKind::Ghost,
                        Icon::DeleteOutline,
                        tr!("Remove loadout"),
                        true,
                        cx.listener(move |this, _, _, cx| {
                            let key = this.key.clone();
                            this.service.update(cx, |s, cx| s.remove_fluffy_preset(&key, &remove_name, cx));
                        }),
                    )),
            );
        }
        card.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(fields::input_box(&self.preset_name, false)))
                .child(save),
        )
    }
}
