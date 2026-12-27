//! API 2 controls read the same localized display values that native
//! panels use. Only a click on a checked, static action can change the app.
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_themes::layout::{Button, ButtonAction, ImageSourceSpec, LayoutTarget, LayoutTree, Values, WhenVar};
use serde_json::{json, Value};

use super::{
    desktop_actions, theme_layout,
    vm::{CardVm, FocusVm},
    CollectionView,
};
use crate::dialogs::epic_confirm::{Confirm, EpicConfirmDialog};
use crate::icons::Icon;
use crate::pages::Page;
use crate::services::extensions::DesktopRequest;
use crate::ui::hui;

pub(super) type OnAction = Rc<dyn Fn(&ButtonAction, &mut Window, &mut App)>;

/// Local to one theme in one window. Never persisted or shared with scripts.
#[derive(Default)]
pub(super) struct State {
    epoch: u64,
    enabled: BTreeSet<String>,
}

impl State {
    pub fn sync(&mut self, epoch: u64) {
        if self.epoch != epoch {
            self.epoch = epoch;
            self.enabled.clear();
        }
    }

    /// A branch can hide the very control needed to get back. Try the
    /// layout defaults in the same frame, keeping unrelated tabs and flags.
    /// A genuinely unavailable layout must not erase the user's choices.
    pub(super) fn resolve_layout<T>(
        &mut self,
        tree: &LayoutTree,
        values: &mut Values,
        tabs: &mut HashMap<String, String>,
        render: impl Fn(&Values, &HashMap<String, String>) -> Option<T>,
    ) -> Option<T> {
        if let Some(layout) = render(values, tabs) {
            return Some(layout);
        }
        let prefix = format!("{}:", tree.target.as_str());
        let has_tabs = tabs.keys().any(|k| k.starts_with(&prefix));
        let reset_tabs = |tabs: &mut HashMap<String, String>| tabs.retain(|k, _| !k.starts_with(&prefix));
        if has_tabs {
            if let Some(layout) = render(values, &HashMap::new()) {
                reset_tabs(tabs);
                return Some(layout);
            }
        }
        if self.enabled.is_empty() {
            return None;
        }
        let mut defaults = values.clone();
        tree.root.visit(&mut |node| {
            if let heronite_themes::LayoutNode::When { expr, .. } = node {
                expr.visit_vars(&mut |var| {
                    if let WhenVar::Field(key) = var {
                        if self.enabled.contains(key) {
                            defaults.remove(key);
                        }
                    }
                });
            }
        });
        if defaults.len() == values.len() {
            return None;
        }
        let layout = render(&defaults, tabs).or_else(|| {
            if !has_tabs {
                return None;
            }
            let layout = render(&defaults, &HashMap::new())?;
            reset_tabs(tabs);
            Some(layout)
        })?;
        self.enabled.retain(|key| defaults.contains_key(key));
        *values = defaults;
        Some(layout)
    }

    fn toggle(&mut self, key: &str) {
        if !self.enabled.remove(key) {
            self.enabled.insert(key.to_owned());
        }
    }
}

pub(super) fn card_values(vm: &CardVm) -> Values {
    Values::from([
        ("game.title".into(), json!(vm.title.as_str())),
        ("game.caption".into(), json!(vm.caption.text.as_str())),
        ("game.copies".into(), json!(vm.copies)),
    ])
}

fn command_info(extension: &str, command: &str) -> Option<(String, Icon)> {
    let (slot, item) = hui::contribution_slot(hui::Contribution::Command, extension, command);
    if hui::slots::is_hidden(slot, &item) {
        return None;
    }
    let manifest = hui::cached_manifests().into_iter().find(|m| m.id == extension)?;
    let cmd = manifest.contributes.commands.iter().find(|c| c.expose && c.id == command)?;
    let icon = cmd.icon.as_deref().map(hui::ext_icon).unwrap_or(Icon::Extension);
    Some((format!("{} · {}", manifest.name, cmd.label), icon))
}

pub(super) fn presentation(button: &Button, theme: &heronite_themes::ResolvedTheme) -> Option<(String, Option<Icon>)> {
    let custom = button.label.as_deref().map(|label| theme.translate(heronite_i18n::current().code(), label));
    let label = match &button.action {
        ButtonAction::Desktop(action) => {
            let native = desktop_actions::label(*action)?;
            custom.unwrap_or(native).to_owned()
        }
        ButtonAction::Toggle(_) => custom?.to_owned(),
        ButtonAction::Command { extension, command } => {
            let (label, icon) = command_info(extension, command)?;
            return Some((label, Some(icon)));
        }
    };
    Some((label, button.icon.as_deref().map(hui::ext_icon)))
}

impl CollectionView {
    pub(super) fn theme_values(&self, tree: &LayoutTree, vm: Option<&FocusVm>) -> Values {
        if !tree.uses_values() {
            return Values::new();
        }
        let ui = &self.ui;
        let visible = self.groups.iter().filter(|g| !(g.collapsed && g.show_header)).map(|g| g.cards.len()).sum::<usize>();
        let mut values = Values::from([
            ("page.route".into(), json!(self.page.route())),
            ("page.title".into(), json!(self.page.title())),
            ("view.table".into(), json!(ui.mode == super::CollectionMode::List)),
            ("view.list".into(), json!(if ui.focus_list { "rows" } else { "covers" })),
            ("view.sort".into(), json!(ui.builtin_sort())),
            ("view.group".into(), json!(ui.group_by.as_str())),
            ("view.descending".into(), json!(ui.sort_descending)),
            ("view.install".into(), json!(ui.install_filter)),
            ("view.favourites".into(), json!(ui.only.favourites)),
            ("view.updates".into(), json!(ui.only.updates)),
            ("view.offline".into(), json!(ui.only.offline)),
            ("view.filtered".into(), json!(self.filters_on() > 0)),
            ("view.searching".into(), json!(!self.search.is_empty())),
            ("view.drawer".into(), json!(self.drawer_open())),
            ("view.expanded".into(), json!(self.drawer_open() && self.drawer_is_bar() && self.grid.bar_expanded)),
            ("library.count".into(), json!(self.lib.as_ref().map_or(0, |l| l.games.len()))),
            ("library.visible".into(), json!(visible)),
            ("library.selected".into(), json!(self.sel.keys.len())),
        ]);
        values.extend(self.theme_state.enabled.iter().map(|key| (key.clone(), Value::Bool(true))));
        if let Some(vm) = vm {
            values.extend([
                ("game.title".to_string(), json!(vm.title.as_str())),
                ("game.meta".into(), json!(vm.meta_line.as_str())),
                ("game.year".into(), json!(vm.release_year)),
                ("game.score".into(), json!(vm.score)),
                ("game.store".into(), json!(vm.library.as_str())),
                ("game.status".into(), json!(vm.status.as_ref().map(|s| s.id.as_str()))),
                ("game.statusLabel".into(), json!(vm.status.as_ref().map(|s| s.name.as_str()))),
                ("game.playtime".into(), json!(vm.playtime.as_str())),
                ("game.lastPlayed".into(), json!(vm.last_played.as_deref())),
                ("game.installSize".into(), json!(vm.install_size.as_deref())),
                ("game.system".into(), json!(vm.system.as_deref())),
                ("game.emulator".into(), json!(vm.emulator.as_deref())),
                ("game.hasOverview".into(), json!(vm.overview.is_some() || vm.overview_html.is_some())),
            ]);
        }
        values
    }

    pub(super) fn theme_button_handler(&self, cx: &mut Context<Self>) -> OnAction {
        let epoch = self.theme_state.epoch;
        Rc::new(cx.listener(move |this, action: &ButtonAction, window, cx| {
            if epoch != crate::theme::pack::epoch() || this.modal_open(cx) || this.palette_open() || crate::console::active() {
                return;
            }
            match action {
                ButtonAction::Desktop(action) => {
                    let _ = this.desktop_request(None, DesktopRequest::Run(*action), window, cx);
                }
                ButtonAction::Toggle(key) => {
                    this.theme_state.toggle(key);
                    cx.notify();
                }
                ButtonAction::Command { extension, command } => {
                    this.confirm_theme_command(extension.clone(), command.clone(), window, cx);
                }
            }
        }))
    }

    /// Theme controls can be obscured by other layers. Let the user see
    /// the actual extension and command outside the theme before running it.
    fn confirm_theme_command(&mut self, ext: String, cmd: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, _)) = command_info(&ext, &cmd) else {
            return;
        };
        let mut spec = Confirm::new("theme-command", tr!("Command"), format!("{name}\n{ext} · {cmd}"));
        spec.confirm = Some(tr!("Run").into());
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    if command_info(&ext, &cmd).is_some_and(|(current, _)| name == current) {
                        weak.update(cx, |this, cx| this.invoke_ext_command(ext.clone(), cmd.clone(), Value::Null, cx)).ok();
                    }
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    /// Frame a native or extension page. Keep Settings and the navigation
    /// bar accessible even if the theme omits the content in this branch.
    pub(super) fn theme_page(&mut self, view: AnyView, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let target = LayoutTarget::Page;
        let Some((drawn, tree)) = theme_layout::layout_of(target).filter(|_| self.page != Page::Settings) else {
            return view.into_any_element();
        };
        let size = crate::ui::content_size(window);
        let (w, h): (f32, f32) = (size.width.into(), size.height.into());
        let mut values = self.theme_values(&tree, None);
        let layout = self.theme_state.resolve_layout(&tree, &mut values, &mut self.theme_tabs, |values, tabs| {
            let mut ctx = drawn.eval_ctx((w, h), w);
            ctx.is_grid = self.ui.mode.uses_drawer();
            ctx.values = Some(values);
            let mut root = tree.evaluate(&ctx);
            theme_layout::page_frame(&mut root);
            let content = theme_layout::collect(&root, target, tabs);
            content.has("page.content").then_some((root, content))
        });
        let Some((root, content)) = layout else {
            return view.into_any_element();
        };
        let mut images = HashMap::new();
        for source in content.images {
            if let ImageSourceSpec::Theme(rel) = &source {
                if let Some(image) = self.theme_picture(&drawn, rel, w, h, window.scale_factor()) {
                    images.insert(source, image);
                }
            }
        }
        let mut renderer = theme_layout::Renderer::new(&drawn, target, &self.theme_tabs);
        renderer.on_tab = Some(self.theme_tab_picker(cx));
        renderer.on_action = Some(self.theme_button_handler(cx));
        renderer.values = Some(&values);
        renderer.id_prefix = self.page.route().into();
        renderer.images = images;
        renderer.widgets.insert("page.content", div().flex_1().size_full().min_h_0().min_w_0().child(view).into_any_element());
        renderer.render(&root)
    }
}

#[cfg(test)]
mod tests {
    use super::{json, HashMap, LayoutTarget, State, Values};
    use heronite_themes::layout::{parse_layout, EvalCtx};

    #[test]
    fn a_tab_or_toggle_cannot_make_the_shell_permanently_unreachable() {
        let xml = r#"<col>
            <when expr="!state.zen"><widget id="header.bar"/></when>
            <tabs default="library">
              <tab id="library" label="Library"><widget id="library.body"/></tab>
              <tab id="empty" label="Empty"><text value="No panels"/></tab>
            </tabs>
            <button action="toggle.zen" label="Zen"/>
        </col>"#;
        let target = LayoutTarget::Shell;
        let tree = parse_layout(target, xml, &[]).unwrap().0;
        let options = Default::default();
        let render = |values: &Values, tabs: &HashMap<String, String>| {
            let mut ctx = EvalCtx::new(&options);
            ctx.values = Some(values);
            super::theme_layout::collect(&tree.evaluate(&ctx), target, tabs).usable_shell().then_some(())
        };
        for (zen, tab) in [(true, false), (false, true), (true, true)] {
            let mut state = State::default();
            let mut tabs = HashMap::from([("focus:one,two".into(), "two".into())]);
            state.toggle("state.notes");
            if zen {
                state.toggle("state.zen");
            }
            if tab {
                tabs.insert("shell:library,empty".into(), "empty".into());
            }
            let mut values = state.enabled.iter().map(|key| (key.clone(), json!(true))).collect::<Values>();
            assert!(render(&values, &tabs).is_none());
            let original = (values.clone(), tabs.clone(), state.enabled.clone());
            assert_eq!(state.resolve_layout(&tree, &mut values, &mut tabs, |_, _| None::<()>), None);
            assert_eq!(original, (values.clone(), tabs.clone(), state.enabled.clone()));
            assert_eq!(state.resolve_layout(&tree, &mut values, &mut tabs, render), Some(()));
            assert_eq!(render(&values, &tabs), Some(()));
            assert!(state.enabled.contains("state.notes"));
            assert_eq!(tabs["focus:one,two"], "two");
        }
    }

    #[test]
    fn the_page_frame_recovers_without_resetting_choices_for_unframed_routes() {
        let xml = r#"<col>
            <when expr="page.route == 'downloads'">
              <tabs default="content">
                <tab id="content" label="Page">
                  <when expr="!state.zen"><widget id="page.content" flex="1"/></when>
                </tab>
                <tab id="about" label="About"><text value="About the theme"/></tab>
              </tabs>
              <button action="toggle.zen" label="Zen"/>
            </when>
        </col>"#;
        let target = LayoutTarget::Page;
        let tree = parse_layout(target, xml, &[]).unwrap().0;
        let options = Default::default();
        let render = |values: &Values, tabs: &HashMap<String, String>| {
            let mut ctx = EvalCtx::new(&options);
            ctx.values = Some(values);
            super::theme_layout::collect(&tree.evaluate(&ctx), target, tabs).has("page.content").then_some(())
        };
        let mut state = State::default();
        state.toggle("state.zen");
        let mut tabs = HashMap::from([("page:content,about".into(), "about".into()), ("shell:one,two".into(), "two".into())]);
        let mut values = Values::from([("page.route".into(), json!("stats")), ("state.zen".into(), json!(true))]);
        assert_eq!(state.resolve_layout(&tree, &mut values, &mut tabs, render), None);
        assert_eq!(tabs["page:content,about"], "about");
        assert!(state.enabled.contains("state.zen"));
        values.insert("page.route".into(), json!("downloads"));
        assert_eq!(state.resolve_layout(&tree, &mut values, &mut tabs, render), Some(()));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs["shell:one,two"], "two");
        assert!(!state.enabled.contains("state.zen"));
        assert_eq!(render(&values, &tabs), Some(()));
    }

    #[test]
    fn flags_are_local_to_one_load_and_survive_redraws() {
        let mut state = State::default();
        state.sync(1);
        state.toggle("state.extra");
        state.sync(1);
        assert!(state.enabled.contains("state.extra"));
        state.toggle("state.extra");
        assert!(state.enabled.is_empty());
        state.toggle("state.stats");
        state.sync(2);
        assert!(state.enabled.is_empty());
    }
}
