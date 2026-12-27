use std::collections::{HashMap, HashSet};

use heronite_ext::hui::{HuiNode, HuiSurface, TabItem, WizardStep};

/// Local choices survive a script refresh until it changes the default or removes the node.
#[derive(Default)]
pub(super) struct Selections {
    pub tabs: HashMap<String, String>,
    tabs_seen: HashMap<String, Option<String>>,
    pub disclosures: HashMap<String, bool>,
}

impl Selections {
    pub fn sync(&mut self, surface: &HuiSurface) {
        let mut live_tabs = HashSet::new();
        let mut overrides = HashMap::new();
        each_surface_node(surface, &mut |node| match node {
            HuiNode::Tabs { id, active, .. } => {
                live_tabs.insert(id.clone());
                if self.tabs_seen.get(id) != Some(active) {
                    self.tabs.remove(id);
                    self.tabs_seen.insert(id.clone(), active.clone());
                }
            }
            HuiNode::Disclosure { id, open, .. } => {
                if let Some(&choice) = self.disclosures.get(id).filter(|&choice| choice != open) {
                    overrides.insert(id.clone(), choice);
                }
            }
            _ => {}
        });
        self.tabs_seen.retain(|k, _| live_tabs.contains(k));
        self.tabs.retain(|k, _| live_tabs.contains(k));
        self.disclosures = overrides;
    }

    pub fn is_open(&self, id: &str, default: bool) -> bool {
        self.disclosures.get(id).copied().unwrap_or(default)
    }

    pub fn selected_tab<'a>(&self, id: &str, active: Option<&str>, tabs: &'a [TabItem]) -> Option<&'a TabItem> {
        let current = self.tabs.get(id).map(String::as_str).or(active);
        tabs.iter().find(|t| Some(t.id.as_str()) == current).or_else(|| tabs.first())
    }

    /// Media follows the visible branch. Inputs use the full walk so a hidden field keeps its value.
    pub fn visible_nodes(&self, surface: &HuiSurface, f: &mut dyn FnMut(&HuiNode)) {
        walk_surface(surface, Some(self), f);
    }
}

fn walk(nodes: &[HuiNode], visible: Option<&Selections>, f: &mut dyn FnMut(&HuiNode)) {
    for n in nodes {
        f(n);
        match n {
            HuiNode::Layout { children, .. }
            | HuiNode::Stack { children, .. }
            | HuiNode::Row { children, .. }
            | HuiNode::Section { children, .. }
            | HuiNode::Card { children, .. } => walk(children, visible, f),
            HuiNode::Disclosure { id, open, children, .. } => {
                if visible.is_none_or(|v| v.is_open(id, *open)) {
                    walk(children, visible, f);
                }
            }
            HuiNode::Tabs { id, active, tabs } => {
                if let Some(v) = visible {
                    if let Some(t) = v.selected_tab(id, active.as_deref(), tabs) {
                        walk(&t.body, visible, f);
                    }
                } else {
                    for t in tabs {
                        walk(&t.body, visible, f);
                    }
                }
            }
            _ => {}
        }
    }
}

/// All the nodes of this frame including collapsed controls. Only the current wizard step is live.
pub(super) fn each_surface_node(surface: &HuiSurface, f: &mut dyn FnMut(&HuiNode)) {
    walk_surface(surface, None, f);
}

fn walk_surface(surface: &HuiSurface, visible: Option<&Selections>, f: &mut dyn FnMut(&HuiNode)) {
    match surface {
        HuiSurface::Dialog { body, footer, .. } => {
            walk(body, visible, f);
            walk(footer, visible, f);
        }
        HuiSurface::Wizard { steps, current_step, .. } => {
            if let Some(step) = steps.get(*current_step).or_else(|| steps.first()) {
                walk(&step.body, visible, f);
                walk(&step.footer, visible, f);
            }
        }
        HuiSurface::Page { body, .. }
        | HuiSurface::Sheet { body, .. }
        | HuiSurface::Widget { body, .. }
        | HuiSurface::Overlay { body, .. } => walk(body, visible, f),
    }
}

/// A wizard step's required pickers count even inside a closed section.
pub(crate) fn step_valid(step: &WizardStep) -> bool {
    fn valid(node: &HuiNode) -> bool {
        match node {
            HuiNode::FolderPicker { handle_id, display, .. } | HuiNode::FilePicker { handle_id, display, .. } => {
                handle_id.is_some() || display.as_deref().is_some_and(|d| !d.is_empty())
            }
            HuiNode::Layout { children, .. }
            | HuiNode::Disclosure { children, .. }
            | HuiNode::Stack { children, .. }
            | HuiNode::Row { children, .. }
            | HuiNode::Section { children, .. }
            | HuiNode::Card { children, .. } => children.iter().all(valid),
            // Tabs offer alternatives. As in older wizards, the script
            // validates the chosen alternative when advancing the step.
            _ => true,
        }
    }
    step.body.iter().all(valid)
}

#[cfg(test)]
mod tests {
    use heronite_ext::hui::parse_hui_surface;
    use serde_json::json;

    use super::*;

    #[test]
    fn wizard_pickers_in_alternative_tabs_do_not_block_the_whole_step() {
        let picker = json!({"type":"folderPicker","name":"dir","pickId":"dir"});
        let valid = |child| {
            let surface = parse_hui_surface(
                "demo",
                "import",
                json!({
                    "kind":"wizard","title":"Setup","steps":[{"id":"source","title":"Source",
                        "body":[{"type":"layout","children":[
                            {"type":"disclosure","id":"more","title":"More","children":[child]}
                        ]}]
                    }]
                }),
            )
            .unwrap();
            let HuiSurface::Wizard { steps, .. } = surface else { unreachable!() };
            step_valid(&steps[0])
        };
        assert!(!valid(picker.clone()));
        assert!(valid(json!({"type":"tabs","id":"pick","active":"address","tabs":[
            {"id":"folder","label":"Folder","body":[picker]},
            {"id":"address","label":"URL","body":[{"type":"textInput","name":"url"}]}
        ]})));
    }

    #[test]
    fn hidden_fields_survive_but_media_only_follows_the_visible_branch() {
        let page = |open, active: &str| {
            parse_hui_surface(
                "demo",
                "page",
                json!({
                    "kind":"page", "title":"Dashboard",
                    "body":[{"type":"layout","children":[
                        {"type":"disclosure","title":"Sources","id":"sources","open":open,"children":[
                            {"type":"textInput","name":"search"},
                            {"type":"tabs","id":"tabs","active":active,"tabs":[
                                {"id":"one","label":"A","body":[{"type":"image","src":"game-art:one"}]},
                                {"id":"two","label":"B","body":[{"type":"image","src":"game-art:two"}]}
                            ]}
                        ]}
                    ]}]
                }),
            )
            .unwrap()
        };
        let media = |local: &Selections, surface: &HuiSurface| {
            let mut images = Vec::new();
            local.visible_nodes(surface, &mut |node| {
                if let HuiNode::Image { src, .. } = node {
                    images.push(src.clone());
                }
            });
            images
        };
        let mut local = Selections::default();
        let initial = page(false, "one");
        local.sync(&initial);
        let mut fields = 0;
        each_surface_node(&initial, &mut |node| fields += usize::from(matches!(node, HuiNode::TextInput { .. })));
        assert_eq!(fields, 1);
        assert!(media(&local, &initial).is_empty());
        local.disclosures.insert("ext:demo:page:sources".into(), true);
        local.sync(&initial);
        assert_eq!(media(&local, &initial), ["game-art:one"]);
        local.tabs.insert("ext:demo:page:tabs".into(), "two".into());
        local.sync(&initial);
        assert_eq!(media(&local, &initial), ["game-art:two"]);
        local.sync(&page(true, "two"));
        local.sync(&initial);
        assert!(media(&local, &initial).is_empty());
        local.disclosures.insert("ext:demo:page:sources".into(), true);
        local.sync(&HuiSurface::Widget { body: vec![], actions: vec![] });
        local.sync(&initial);
        assert!(media(&local, &initial).is_empty());
    }
}
