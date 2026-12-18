use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::super::CollectionView;
use super::render::{count_label, pill, section_head};
use super::Pick;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

impl CollectionView {
    /// The running extensions' collections and filters, under each
    /// extension's name; `None` when none is offered.
    pub(super) fn vm_extensions(&self, cx: &mut Context<Self>) -> Option<Div> {
        let views = self.ext_views.clone();
        if views.nothing_offered() {
            return None;
        }
        let d = self.vm_density();
        let ui = &self.ui;
        let chip = |id: ElementId, on: bool| {
            pill(id, d).when(on, |s| s.bg(theme::accent_tint()).border_color(theme::accent_tint_border()).text_color(theme::text_bright()))
        };
        let tint = |on: bool| if on { theme::accent() } else { theme::text_muted() };
        let mut names: Vec<&str> = Vec::new();
        for name in views
            .collections
            .iter()
            .filter(|c| c.offered)
            .map(|c| &c.ext_name)
            .chain(views.filters.iter().filter(|f| f.offered).map(|f| &f.ext_name))
        {
            if !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
        let mut n: usize = 0;
        let mut next = || {
            n += 1;
            n
        };
        let mut block = div().flex().flex_col().gap(px(d.head_gap));
        for name in names {
            let mut pills: Vec<Stateful<Div>> = Vec::new();
            for c in views.collections.iter().filter(|c| c.offered && c.ext_name == name) {
                let on = ui.smart_groups.contains(&c.id);
                let pick = Pick::Group(c.id.clone());
                pills.push(
                    chip(("vm-ext", next()).into(), on)
                        .child(icon(c.icon, px(14.), tint(on)))
                        .child(div().min_w_0().truncate().child(c.label.clone()))
                        .child(count_label(c.count))
                        .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&pick, cx))),
                );
            }
            let filters: Vec<_> = views.filters.iter().filter(|f| f.offered && f.ext_name == name).collect();
            for f in filters.iter().filter(|f| f.switch) {
                let on = ui.ext_filters.contains_key(&f.id);
                let count = f.choices.first().map_or(0, |c| c.count);
                let pick = Pick::ExtFilter(f.id.clone(), Some("true".to_owned()));
                pills.push(
                    chip(("vm-ext", next()).into(), on)
                        .child(icon(if on { Icon::Check } else { Icon::Tune }, px(14.), tint(on)))
                        .child(div().min_w_0().truncate().child(f.label.clone()))
                        .child(count_label(count))
                        .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&pick, cx))),
                );
            }
            let mut rows = div().flex().flex_col().gap(px(6.));
            if !pills.is_empty() {
                rows = rows.child(div().flex().flex_wrap().gap(px(6.)).children(pills));
            }
            // A filter of choices: "Any" and one pill per value.
            for f in filters.iter().filter(|f| !f.switch) {
                let picked = ui.ext_filters.get(&f.id);
                let any = Pick::ExtFilter(f.id.clone(), None);
                let mut choices = vec![chip(("vm-ext", next()).into(), picked.is_none())
                    .child(tr!("Any"))
                    .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&any, cx)))];
                for c in &f.choices {
                    let on = picked == Some(&c.value);
                    let pick = Pick::ExtFilter(f.id.clone(), Some(c.value.clone()));
                    choices.push(
                        chip(("vm-ext", next()).into(), on)
                            .child(div().min_w_0().truncate().child(c.label.clone()))
                            .child(count_label(c.count))
                            .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&pick, cx))),
                    );
                }
                rows = rows.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(div().px(px(4.)).text_size(px(12.)).text_color(theme::text_muted()).child(f.label.clone()))
                        .children(choices),
                );
            }
            block = block.child(section_head(name.to_owned()).child(icon(Icon::Extension, px(13.), theme::text_dim()))).child(rows);
        }
        Some(block)
    }
}
