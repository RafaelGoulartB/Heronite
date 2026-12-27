//! An approved widget can occupy one of the native information panels.
//! Choose a provider before opening any surfaces. Only a live, nonempty
//! frame may displace the native content.
use std::collections::HashMap;

use gpui_kit::AnyElement;
use heronite_data::appearance::{Section, Sections};
use heronite_package::ui_parts::UiPart;
use heronite_themes::layout::LayoutNode;

use super::focus::{ext_section, with_bare_panels, FocusExtras};
use super::grid::ExtWidgetPart;
use super::theme_layout::{Contents, Slot};
use super::vm::FocusVm;

#[derive(Default)]
pub(super) struct GameWidgetSet {
    additions: HashMap<String, ExtWidgetPart>,
    replacements: Vec<Replacement>,
}

struct Replacement {
    id: String,
    native: &'static str,
    auto: bool,
    part: ExtWidgetPart,
}

fn available(panel: UiPart, look: Sections, related: bool, hltb: bool) -> bool {
    match panel {
        UiPart::Overview => look.shown(Section::Overview),
        UiPart::Details => look.shown(Section::Details),
        UiPart::Related => related && look.shown(Section::Related),
        UiPart::Hltb => hltb && look.shown(Section::Hltb),
        _ => false,
    }
}

pub(super) fn eligible(panel: UiPart, vm: &FocusVm, layout: Option<(&LayoutNode, bool)>, full_id: &str) -> bool {
    let look = crate::ui::hidden_parts::sections(crate::theme::appearance().sections);
    if !available(panel, look, !vm.related.is_empty(), vm.hltb.is_some() || vm.hltb_checked) {
        return false;
    }
    let Some((root, auto)) = layout else { return true };
    let mut present = false;
    root.visit(&mut |node| {
        if let LayoutNode::Widget { id, .. } = node {
            present |= id == full_id || (auto && id == panel.id());
        }
    });
    present
}

impl GameWidgetSet {
    pub fn insert(&mut self, id: String, panel: Option<UiPart>, auto: bool, part: ExtWidgetPart) {
        if let Some(panel) = panel {
            self.replacements.push(Replacement { id, native: panel.id(), auto, part });
        } else {
            self.additions.insert(id, part);
        }
    }

    pub fn apply(self, extras: &mut FocusExtras) {
        let mut sections: Vec<_> = self.additions.into_iter().map(|(id, part)| (id, ext_section(part))).collect();
        sections.sort_by(|a, b| a.0.cmp(&b.0));
        extras.ext_sections = sections;
        for Replacement { native, part, .. } in self.replacements {
            extras.replacements.insert(native, ext_section(part));
        }
    }

    pub fn available_ids(&self) -> impl Iterator<Item = String> + '_ {
        self.additions.keys().chain(self.replacements.iter().map(|r| &r.id)).cloned()
    }

    /// An explicit placement in the active tab wins over the native slot.
    /// The normal native element remains available until the widget is ready.
    pub fn apply_to_theme(
        mut self,
        contents: &Contents,
        slots: &HashMap<String, Slot>,
        widgets: &mut HashMap<&str, AnyElement>,
    ) -> HashMap<String, ExtWidgetPart> {
        for Replacement { id, native, auto, part } in self.replacements {
            if contents.has(&id) {
                widgets.remove(native);
                self.additions.insert(id, part);
            } else if auto {
                if let Some(slot) = widgets.get_mut(native) {
                    let bare = slots.get(native).is_some_and(|s| s.styled_box);
                    *slot = with_bare_panels(bare, || ext_section(part));
                }
            }
        }
        self.additions
    }
}

#[cfg(test)]
mod tests {
    use super::{available, Contents, ExtWidgetPart, GameWidgetSet, HashMap, Sections, UiPart};
    use gpui_kit::{div, IntoElement};
    use heronite_data::appearance::Section;

    #[test]
    fn replacement_panels_need_a_visible_native_section_and_its_data() {
        let look = Sections::DEFAULT;
        for (panel, section) in [
            (UiPart::Overview, Section::Overview),
            (UiPart::Details, Section::Details),
            (UiPart::Related, Section::Related),
            (UiPart::Hltb, Section::Hltb),
        ] {
            assert!(available(panel, look, true, true));
            assert!(!available(panel, look.toggled(section), true, true));
        }
        assert!(!available(UiPart::Related, look, false, true));
        assert!(!available(UiPart::Hltb, look, true, false));
        assert!(!available(UiPart::Play, look, true, true));
    }

    #[test]
    fn replacement_panel_explicit_placement_consumes_the_native_slot_only_when_ready() {
        let id = "ext:example.milestone";
        let native = "game.overview";
        let contents = Contents { widgets: vec![id.to_owned(), native.to_owned()], ..Default::default() };
        let mut widgets = HashMap::from([(native, div().into_any_element())]);
        let pending = GameWidgetSet::default();
        assert!(pending.apply_to_theme(&contents, &HashMap::new(), &mut widgets).is_empty());
        assert!(widgets.contains_key(native));
        let mut ready = GameWidgetSet::default();
        let part = ExtWidgetPart { title: "Panel".into(), source: None, body: div().into_any_element(), actions: vec![] };
        ready.insert(id.to_owned(), Some(UiPart::Overview), false, part);
        let placed = ready.apply_to_theme(&contents, &HashMap::new(), &mut widgets);
        assert!(!widgets.contains_key(native));
        assert_eq!(placed.len(), 1);
        assert!(placed.contains_key(id));
    }
}
