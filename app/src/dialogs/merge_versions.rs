//! "Group ROM versions": every game whose ROMs look like versions of one
//! another (`CopyGroups::versions`), to review and group in one go.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::manage_fields::select_mark;
use super::DialogEvent;
use crate::pages::{empty_row, tag_pill};
use crate::theme;
use crate::ui::controls::{action_button, button, button_sm, card, help_text, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};

/// A game and the ROMs that look like its versions.
pub struct VersionsRow {
    pub title: SharedString,
    pub system: Option<SharedString>,
    pub names: Vec<SharedString>,
    /// Collection keys of the ROMs.
    pub keys: Vec<String>,
}

/// What the user decided, for the Collection to save.
pub enum VersionsChoice {
    Merge(Vec<Vec<String>>),
    Apart(Vec<String>),
}

pub struct MergeVersionsDialog {
    /// Each with whether it is picked.
    rows: Vec<(VersionsRow, bool)>,
    scroll: ScrollHandle,
}

impl EventEmitter<DialogEvent> for MergeVersionsDialog {}
impl EventEmitter<VersionsChoice> for MergeVersionsDialog {}

impl MergeVersionsDialog {
    pub fn new(rows: Vec<VersionsRow>) -> Self {
        Self { rows: rows.into_iter().map(|row| (row, false)).collect(), scroll: ScrollHandle::new() }
    }

    fn picked(&self) -> usize {
        self.rows.iter().filter(|(_, on)| *on).count()
    }

    fn select_all(&mut self, on: bool) {
        for (_, picked) in &mut self.rows {
            *picked = on;
        }
    }

    fn merge(&mut self, cx: &mut Context<Self>) {
        let groups = self.rows.iter().filter(|(_, on)| *on).map(|(row, _)| row.keys.clone()).collect();
        cx.emit(VersionsChoice::Merge(groups));
    }

    fn keep_apart(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.rows.len() {
            let (row, _) = self.rows.remove(i);
            cx.emit(VersionsChoice::Apart(row.keys));
            cx.notify();
        }
    }

    fn render_row(&self, i: usize, row: &VersionsRow, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let names = row.names.iter().map(|name| div().truncate().text_size(px(12.5)).text_color(theme::text_muted()).child(name.clone()));
        div()
            .id(("versions-row", i))
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some((_, on)) = this.rows.get_mut(i) {
                    *on = !*on;
                    cx.notify();
                }
            }))
            .child(select_mark(on))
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
                            .items_center()
                            .gap(px(8.))
                            .child(div().min_w_0().truncate().text_size(px(14.)).text_color(theme::text_primary()).child(row.title.clone()))
                            .children(row.system.clone().map(tag_pill)),
                    )
                    .children(names),
            )
            .child(button_sm(("versions-apart", i), ButtonKind::Ghost, tr!("Not the same")).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.keep_apart(i, cx);
            })))
            .into_any_element()
    }
}

impl Render for MergeVersionsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<AnyElement> = self.rows.iter().enumerate().map(|(i, (row, on))| self.render_row(i, row, *on, cx)).collect();
        let list = if rows.is_empty() { empty_row(tr!("No ROM versions to group.")) } else { card(rows) };
        let n = self.picked();
        let all = n == self.rows.len();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(help_text(tr!(
                "Versions of the same game share one card. Choose a version when you play. Your ROM files stay unchanged, and each version keeps its own saves and playtime."
            )))
            .when(self.rows.len() > 1, |body| {
                let label = if all { tr!("Select none") } else { tr!("Select all") };
                body.child(div().flex().child(button_sm("versions-all", ButtonKind::Glass, label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.select_all(!all);
                        cx.notify();
                    },
                ))))
            })
            .child(list);
        let footer = div()
            .flex()
            .gap(px(10.))
            .child(
                button("versions-cancel", ButtonKind::Ghost, tr!("Cancel"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))),
            )
            .child(action_button(
                "versions-merge",
                ButtonKind::Primary,
                trn!(n, "Group versions for {n} game", "Group versions for {n} games"),
                n > 0,
                cx.listener(|this, _, _, cx| this.merge(cx)),
            ));
        // The body's size is known only after it is laid out: draw once more
        // so the scrollbar shows from the start.
        if self.scroll.bounds().size.height <= px(0.) {
            let view = cx.entity_id();
            cx.defer(move |cx| cx.notify(view));
        }
        let entity = cx.entity().downgrade();
        dialog_scrolled(
            DialogProps { id: "merge-versions".into(), title: tr!("Group ROM versions").into(), width: 640., height: None },
            &self.scroll,
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{MergeVersionsDialog, VersionsRow};

    #[test]
    fn versions_selection_starts_empty_and_can_be_cleared() {
        let rows = ["Alpha", "Beta"].into_iter().map(|title| VersionsRow {
            title: title.into(),
            system: None,
            names: vec![],
            keys: vec![format!("{title}-usa"), format!("{title}-japan")],
        });
        let mut dialog = MergeVersionsDialog::new(rows.collect());
        assert_eq!(dialog.picked(), 0);
        dialog.select_all(true);
        assert_eq!(dialog.picked(), 2);
        dialog.select_all(false);
        assert_eq!(dialog.picked(), 0);
    }
}
