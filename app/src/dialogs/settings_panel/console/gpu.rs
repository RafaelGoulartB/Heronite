use std::rc::Rc;

use gpui_kit::*;

use super::super::gpu::GpuRow;
use super::super::layout::Setting;
use super::{grouped, item, Act, Item, SettingsPanel};
use crate::console::list::Row;

impl SettingsPanel {
    /// The rows of a setting about the graphics card.
    pub(super) fn c_gpu(&self, setting: Setting, disabled: bool) -> Vec<Item> {
        let rows = self
            .gpu_rows(setting, disabled)
            .into_iter()
            .map(|r| match r {
                GpuRow::Toggle { key, label, desc, enabled, tip } => {
                    self.c_toggle(key, false, label, Some(tip.as_deref().unwrap_or(&desc)), !enabled)
                }
                GpuRow::Info { id, label, value } => Self::c_info(id, &label, value),
                GpuRow::Choice { id, label, desc, options, selected, enabled, pick } => {
                    let names = options
                        .into_iter()
                        .map(|(name, note)| SharedString::from(note.map_or(name.clone(), |n| format!("{name} \u{b7} {n}"))))
                        .collect();
                    item(
                        Row::choice(SharedString::from(format!("c:{id}")), label.to_string(), names, selected).desc(desc).enabled(enabled),
                        Act::Choice(Rc::new(move |this, i, cx| pick(this, i, cx))),
                    )
                }
            })
            .collect();
        grouped(rows)
    }
}
