//! Walking a HUI tree.

use heronite_ext::hui::{HuiNode, HuiSurface};

/// Calls `f` on every node of `nodes`, parents first, inside tabs too.
pub fn each_node(nodes: &[HuiNode], f: &mut dyn FnMut(&HuiNode)) {
    for n in nodes {
        f(n);
        match n {
            HuiNode::Stack { children, .. }
            | HuiNode::Row { children, .. }
            | HuiNode::Section { children, .. }
            | HuiNode::Card { children, .. } => each_node(children, f),
            HuiNode::Tabs { tabs, .. } => {
                for t in tabs {
                    each_node(&t.body, f);
                }
            }
            _ => {}
        }
    }
}

/// The nodes `surface` draws now (a wizard: its current step only).
pub fn each_surface_node(surface: &HuiSurface, f: &mut dyn FnMut(&HuiNode)) {
    match surface {
        HuiSurface::Dialog { body, footer, .. } => {
            each_node(body, f);
            each_node(footer, f);
        }
        HuiSurface::Wizard { steps, current_step, .. } => {
            if let Some(step) = steps.get(*current_step).or_else(|| steps.first()) {
                each_node(&step.body, f);
                each_node(&step.footer, f);
            }
        }
        HuiSurface::Page { body, .. }
        | HuiSurface::Sheet { body, .. }
        | HuiSurface::Widget { body, .. }
        | HuiSurface::Overlay { body, .. } => each_node(body, f),
    }
}

#[cfg(test)]
mod tests {
    use heronite_ext::hui::{Gap, HuiNode, Size, Tone};

    use super::each_node;

    fn text(id: &str) -> HuiNode {
        HuiNode::Text { id: id.into(), text: "t".into(), tone: Tone::Neutral, size: Size::Md, bold: false }
    }

    #[test]
    fn visits_nested_nodes_parents_first() {
        let tree = vec![HuiNode::Stack { id: "s".into(), gap: Gap::Normal, children: vec![text("a"), text("b")] }];
        let mut seen = Vec::new();
        each_node(&tree, &mut |n| {
            if let HuiNode::Text { id, .. } | HuiNode::Stack { id, .. } = n {
                seen.push(id.clone());
            }
        });
        assert_eq!(seen, ["s", "a", "b"]);
    }
}
