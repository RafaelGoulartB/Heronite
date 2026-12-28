use gpui_kit::prelude::*;
use gpui_kit::*;

use super::render_support::Tip;
use super::{Confirm, ConflictRow, ModsPanel, RowMenu, Tab};

impl ModsPanel {
    pub(super) fn debug_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spec) = crate::env::value("HERONITE_DEBUG_MODS") else { return };
        let Some(v) = self.snapshot(cx) else { return };
        let mod_at = |n: &str| n.parse::<usize>().ok().and_then(|n| v.g.list.mods.get(n)).map(|m| (m.id.clone(), m.name.clone()));
        for step in spec.split(',') {
            match step.split_once(':') {
                Some(("menu", n)) => {
                    if let Some((id, _)) = mod_at(n) {
                        self.menu = Some(RowMenu { id, at: point(px(3300.), px(330.)) });
                    }
                }
                Some(("expand", n)) => {
                    if let Some((id, _)) = mod_at(n) {
                        self.mod_conflicts.expanded = Some(ConflictRow::Mod(id));
                    }
                }
                Some(("rename", n)) => {
                    if let Some((id, name)) = mod_at(n) {
                        self.start_rename(&id, &name, window, cx);
                    }
                }
                Some(("check", n)) => {
                    if let Some((id, _)) = mod_at(n) {
                        self.checking.insert(id);
                    }
                }
                Some(("tip", "experimental")) => self.debug_tip = Some(Tip::Experimental),
                Some(("tip", "support")) => self.debug_tip = Some(Tip::Support),
                Some(("remove", n)) => {
                    if let Some((id, _)) = mod_at(n) {
                        self.confirm = Some(Confirm::Remove(id));
                    }
                }
                _ => match step {
                    "overwrite-name" => self.start_naming_overwrite(window, cx),
                    "overwrite-clear" => self.confirm = Some(Confirm::ClearOverwrite),
                    "forget" => {
                        self.tab = Tab::Game;
                        self.confirm = Some(Confirm::ForgetGame);
                    }
                    "running" => self.running = true,
                    "thunderstore" => self.browse.source = super::browse::Source::Thunderstore,
                    _ => {}
                },
            }
        }
    }
}
