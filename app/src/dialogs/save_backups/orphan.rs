//! The backups of a save no library game owns: the same list as a game's
//! Saves tab, without the automatic-backup choice (there is no game).

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;

use super::SaveBackupsView;
use crate::dialogs::DialogEvent;
use crate::services::saves::OrphanSave;
use crate::ui::dialog::{dialog, DialogProps};

pub struct OrphanSaveDialog {
    inner: Entity<SaveBackupsView>,
    title: String,
}

impl EventEmitter<DialogEvent> for OrphanSaveDialog {}

impl OrphanSaveDialog {
    pub fn new(paths: DataPaths, orphan: &OrphanSave, cx: &mut Context<Self>) -> Self {
        let inner = cx.new(|_| SaveBackupsView::new_orphan(paths, orphan));
        cx.observe(&inner, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&inner, |_, _, &(), cx| cx.emit(DialogEvent::Changed)).detach();
        inner.update(cx, |v, cx| v.shown(cx));
        Self { inner, title: orphan.title.clone() }
    }
}

impl Render for OrphanSaveDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return div().size_full().child(self.inner.clone()).into_any_element();
        }
        let entity = cx.entity().downgrade();
        let body = div().child(self.inner.clone()).into_any_element();
        dialog(
            DialogProps { id: "orphan-save".into(), title: self.title.clone().into(), width: 620., height: None },
            body,
            None,
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
        .into_any_element()
    }
}

impl crate::console::PadTarget for OrphanSaveDialog {
    fn on_pad(&mut self, pad: crate::console::Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.inner.read(cx).captures(pad) {
            return self.inner.update(cx, |v, cx| v.on_pad(pad, window, cx));
        }
        if pad == crate::console::Pad::B {
            cx.emit(DialogEvent::Close);
            return true;
        }
        self.inner.update(cx, |v, cx| v.on_pad(pad, window, cx))
    }

    fn hints(&self, cx: &App) -> Vec<crate::console::Hint> {
        self.inner.read(cx).hints(cx)
    }
}
