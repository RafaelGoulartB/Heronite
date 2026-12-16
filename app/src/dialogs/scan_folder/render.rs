use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::scan::{FoundGame, Kind, Known};
use super::ScanFolderDialog;
use crate::icons::Icon;
use crate::pages::tag_pill;
use crate::theme;
use crate::ui::controls::{action_button, button, card_box, checkbox, icon_button, mini_checkbox, ButtonKind};
use crate::ui::dropdown::{menu_item, menu_panel};
use crate::ui::fields::{choose_path, input_box, meta_text, panel, path_field};
use crate::ui::icon;

/// Lists this long or shorter are laid out whole. A longer one fills the
/// list's height anyway (a row is over 50px), and only the rows in view
/// are built, so a folder with thousands of games stays quick.
const PLAIN_ROWS: usize = 12;
const LIST_H: f32 = 420.;
const ROW_GAP: f32 = 2.;

impl ScanFolderDialog {
    pub(super) fn render_folder(&self, dir_value: &str, cx: &mut Context<Self>) -> Div {
        let has = !dir_value.is_empty();
        path_field(
            "sf-folder-pick",
            Some(tr!("Games folder")),
            &self.directory,
            has,
            self.importing,
            cx.listener(move |this, _, window, cx| {
                if has {
                    this.directory.update(cx, |s, cx| s.set_value("", window, cx));
                    this.stop_scan();
                    this.clear_results();
                    cx.notify();
                } else {
                    choose_path(window, cx, true, tr!("Games folder"), |this: &mut Self, p, window, cx| {
                        this.directory.update(cx, |s, cx| s.set_value(p, window, cx));
                        this.scan(cx);
                    });
                }
            }),
        )
    }

    /// A search cut short: says so, and offers to search all of the folder.
    pub(super) fn render_truncated(&self, dir_value: &str, busy: bool, cx: &mut Context<Self>) -> Option<Div> {
        self.scan.as_ref().filter(|s| s.truncated)?;
        Some(
            div().flex().items_center().gap(px(12.)).child(meta_text(tr!("This folder is very big: only part of it was searched."))).child(
                action_button(
                    "sf-scan-all",
                    ButtonKind::Glass,
                    tr!("Search the whole folder"),
                    !busy && dir_value == self.scanned,
                    cx.listener(|this, _, _, cx| this.scan_all(cx)),
                ),
            ),
        )
    }

    /// Linux: whether the Windows games get a Wine prefix each, when some
    /// are chosen.
    pub(super) fn render_prefix_option(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let windows = self.scan.as_ref()?.games.iter().any(|g| g.import && g.program().kind == Kind::Windows);
        (windows && heronite_platform::supported(heronite_platform::Feature::Wine)).then(|| {
            checkbox("sf-own-prefix", self.own_prefixes, tr!("Give each Windows game its own Wine prefix")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.own_prefixes = !this.own_prefixes;
                    cx.notify();
                },
            ))
        })
    }

    pub(super) fn render_results(&self, cx: &mut Context<Self>) -> Option<Div> {
        let scan = self.scan.as_ref()?;
        if scan.games.is_empty() {
            return Some(
                panel()
                    .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(tr!("No games were found in this folder.")))
                    .child(meta_text(if heronite_platform::supported(heronite_platform::Feature::Wine) {
                        tr!("Games are found by the programs that start them: Windows programs (.exe), AppImages, start scripts and Linux programs. Try the folder of one game, or the one that holds them.")
                    } else {
                        tr!("Games are found by the programs that start them (.exe). Try the folder of one game, or the one that holds them.")
                    })),
            );
        }
        let root = Path::new(&self.scanned);
        let shown = self.list_rows.len();
        let list = if shown > PLAIN_ROWS {
            div().id("sf-games").h(px(LIST_H)).child(list(self.games_list.clone(), cx.processor(Self::render_row)).size_full())
        } else {
            div()
                .id("sf-games")
                .flex()
                .flex_col()
                .gap(px(ROW_GAP))
                .max_h(px(LIST_H))
                .overflow_y_scroll()
                .children(self.list_rows.iter().filter_map(|&i| Some(self.render_game(i, scan.games.get(i)?, root, cx))))
        };
        let hidden = self.hidden();
        let hidden_toggle = (hidden > 0).then(|| {
            let label =
                if self.show_hidden { tr!("Hide the hidden ones").to_string() } else { trn!(hidden, "Show {n} hidden", "Show {n} hidden") };
            button("sf-show-hidden", ButtonKind::Ghost, label).on_click(cx.listener(|this, _, _, cx| {
                this.show_hidden = !this.show_hidden;
                cx.notify();
            }))
        });
        let header = div()
            .flex()
            .justify_between()
            .items_center()
            .gap(px(12.))
            .child(div().text_size(px(13.)).text_color(theme::text_muted()).children(self.summary()))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .children(hidden_toggle)
                    .child(button("sf-all", ButtonKind::Glass, tr!("Select all")).on_click(cx.listener(|this, _, _, cx| {
                        this.select_all(true);
                        cx.notify();
                    })))
                    .child(button("sf-none", ButtonKind::Glass, tr!("Select none")).on_click(cx.listener(|this, _, _, cx| {
                        this.select_all(false);
                        cx.notify();
                    }))),
            );
        Some(div().flex().flex_col().gap(px(8.)).child(header).when(shown > 0, |d| d.child(card_box().py(px(6.)).child(list))))
    }

    /// Row `ix` of a long list (see [`PLAIN_ROWS`]).
    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (Some(&i), Some(scan)) = (self.list_rows.get(ix), self.scan.as_ref()) else {
            return div().into_any_element();
        };
        let Some(g) = scan.games.get(i) else { return div().into_any_element() };
        let last = ix + 1 == self.list_rows.len();
        div()
            .w_full()
            .flex()
            .flex_col()
            .when(!last, |d| d.pb(px(ROW_GAP)))
            .child(self.render_game(i, g, Path::new(&self.scanned), cx))
            .into_any_element()
    }

    fn render_game(&self, i: usize, g: &FoundGame, root: &Path, cx: &mut Context<Self>) -> Stateful<Div> {
        let locked = g.known == Known::Path || g.hidden;
        let renaming = self.renaming == Some(i);
        let relative = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
        let title = if renaming {
            div().w_full().max_w(px(360.)).child(input_box(&self.rename, false).h(px(32.))).into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(theme::W_BOLD)
                        .text_size(px(14.))
                        .text_color(theme::text_primary())
                        .child(g.title.clone()),
                )
                .when(!locked, |d| {
                    d.child(
                        icon_button(SharedString::from(format!("sf-rename-{i}")), Icon::Edit, 14., true)
                            .size(px(24.))
                            .tooltip(crate::ui::tooltip(tr!("Rename")))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_rename(i, window, cx);
                            })),
                    )
                })
                .into_any_element()
        };
        let note = match g.known {
            _ if g.hidden => Some(tr!("Hidden from later searches")),
            Known::Path => Some(tr!("Already in Collection")),
            Known::Title => Some(tr!("A game with this name is in your Collection")),
            Known::No => None,
        };
        // A game already in the Collection is left out anyway.
        let hide = (g.hidden || g.known != Known::Path).then(|| {
            let (ic, tip) =
                if g.hidden { (Icon::Visibility, tr!("Unhide")) } else { (Icon::VisibilityOff, tr!("Hide from later searches")) };
            let hide = !g.hidden;
            icon_button(SharedString::from(format!("sf-hide-{i}")), ic, 16., true).size(px(24.)).tooltip(crate::ui::tooltip(tip)).on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_hidden(i, hide, cx);
                }),
            )
        });
        let more = g.programs.len() > 1 && !locked;
        let program = div()
            .id(SharedString::from(format!("sf-program-{i}")))
            .flex()
            .items_center()
            .gap(px(4.))
            .min_w_0()
            .text_size(px(12.))
            .text_color(theme::text_dim())
            .child(div().min_w_0().truncate().child(relative(&g.program().path)))
            .when(more, |d| {
                d.cursor_pointer()
                    .hover(|s| s.text_color(theme::text_primary()))
                    .child(icon(Icon::ExpandMore, px(16.), theme::text_muted()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.programs_open = if this.programs_open == Some(i) { None } else { Some(i) };
                        cx.notify();
                    }))
            });
        let menu = (self.programs_open == Some(i) && more).then(|| self.render_programs(i, g, root, cx));
        div()
            .id(SharedString::from(format!("sf-game-{i}")))
            .relative()
            .flex()
            .gap(px(12.))
            .items_start()
            .px(px(8.))
            .py(px(8.))
            .rounded(px(theme::R_ITEM))
            .when(locked, |d| d.opacity(0.6))
            .when(!locked && !renaming, |d| {
                d.cursor_pointer().hover(|s| s.bg(theme::menu_item_hover())).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(g) = this.scan.as_mut().and_then(|s| s.games.get_mut(i)) {
                        g.import = !g.import;
                    }
                    cx.notify();
                }))
            })
            .child(div().pt(px(2.)).child(mini_checkbox(SharedString::from(format!("sf-cb-{i}")), g.import, locked)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w_0()
                    .child(title)
                    .child(program)
                    .children(note.map(|n| div().text_size(px(12.)).text_color(theme::text_muted()).child(n))),
            )
            .child(div().pt(px(2.)).child(tag_pill(match g.program().kind {
                Kind::Windows => "Windows",
                Kind::Linux => "Linux",
            })))
            .children(hide)
            .children(menu)
    }

    fn render_programs(&self, i: usize, g: &FoundGame, root: &Path, cx: &mut Context<Self>) -> impl IntoElement {
        let mut menu = menu_panel(280.).max_w(px(560.)).on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.programs_open = None;
            cx.notify();
        }));
        for (j, p) in g.programs.iter().enumerate() {
            let label = p.path.strip_prefix(&g.folder).or_else(|_| p.path.strip_prefix(root)).unwrap_or(&p.path).display().to_string();
            menu = menu.child(
                menu_item(SharedString::from(format!("sf-program-{i}-{j}")), j == g.chosen)
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(tag_pill(match p.kind {
                        Kind::Windows => "Windows",
                        Kind::Linux => "Linux",
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(g) = this.scan.as_mut().and_then(|s| s.games.get_mut(i)) {
                            g.chosen = j;
                        }
                        this.programs_open = None;
                        cx.notify();
                    })),
            );
        }
        deferred(div().absolute().top(px(52.)).left(px(36.)).occlude().child(menu)).with_priority(40)
    }
}
