use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::DialogEvent;
use crate::icons::Icon;
use crate::ui::controls::{button, card, checkbox, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};

pub struct DetailRowsDialog {
    rows: Vec<(SharedString, SharedString)>,
    hidden: BTreeSet<String>,
    on_change: Rc<dyn Fn(BTreeSet<String>, &mut App)>,
}

impl EventEmitter<DialogEvent> for DetailRowsDialog {}

impl DetailRowsDialog {
    pub fn new(
        rows: Vec<(SharedString, SharedString)>,
        hidden: BTreeSet<String>,
        on_change: Rc<dyn Fn(BTreeSet<String>, &mut App)>,
    ) -> Self {
        Self { rows, hidden, on_change }
    }

    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.hidden.remove(key) {
            self.hidden.insert(key.to_owned());
        }
        (self.on_change)(self.hidden.clone(), cx);
        cx.notify();
    }
}

impl Render for DetailRowsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (key, label) in &self.rows {
            let key = key.clone();
            rows.push(
                checkbox(SharedString::from(format!("detail-row-{key}")), !self.hidden.contains(key.as_ref()), label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
                    .into_any_element(),
            );
        }
        let body = card(rows);
        let footer = div().flex().child(
            button("detail-rows-done", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))),
        );
        let entity = cx.entity().downgrade();
        let vh = f32::from(crate::ui::content_size(window).height);
        dialog(
            DialogProps::new("detail-rows", Icon::ViewList, tr!("Details rows"), 460.)
                .lead(tr!("Pick the rows Details shows. A row a game has no value for stays out anyway."))
                .height(560f32.min(vh * 0.75)),
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}
