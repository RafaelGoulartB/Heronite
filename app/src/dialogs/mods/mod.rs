mod actions;
mod browse;
mod debug;
mod filters;
mod fixture;
mod format;
mod game_tab;
mod placement;
mod render_browse;
mod render_conflicts;
mod render_fluffy;
mod render_game;
mod render_jobs;
mod render_list;
mod render_menu;
mod render_notes;
mod render_order;
mod render_plugins;
mod render_row;
mod render_selection;
mod render_support;
mod reorder;

pub use render_support::experimental_pill;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::CollectionGame;
use heronite_i18n::tr;
use heronite_mods::nexus::StoredAccount;

use super::art_images::DialogImages;
use super::DialogCtx;
use crate::icons::Icon;
use crate::services::mods::{self, GameMods, HandlerState, Job, ModsService};
use crate::theme;
use crate::ui::controls::{icon_tabs, toggle};
use crate::ui::dialog::drawer_bar;

// The dialog caps its height at 95% of the window. Keep the body steady
// while option lists, groups and conflict details expand inside the scrollbar.
const MOD_DIALOG_HEIGHT: f32 = 620.;

pub fn supported_for(game: &CollectionGame) -> bool {
    mods::available() && game.launch_kind.as_deref() != Some("emulator") && !crate::console::active()
}

/// Offer the section for an installed game or one whose mods are still stored.
pub fn can_manage(game: &CollectionGame, cx: &App) -> bool {
    supported_for(game) && (game.installed || mods::started(cx).is_some_and(|s| s.read(cx).counts(&game.key).is_some()))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Installed,
    Browse,
    Game,
    Plugins,
}

impl Tab {
    pub fn parse(s: &str) -> Option<Tab> {
        match s {
            "installed" => Some(Tab::Installed),
            "browse" => Some(Tab::Browse),
            "game" => Some(Tab::Game),
            "plugins" => Some(Tab::Plugins),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tab::Installed => tr!("Installed"),
            Tab::Browse => tr!("Browse"),
            Tab::Game => tr!("Game"),
            Tab::Plugins => tr!("Plugins"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Tab::Installed => Icon::AutoAwesome,
            Tab::Browse => Icon::TravelExplore,
            Tab::Game => Icon::SportsEsports,
            Tab::Plugins => Icon::ViewList,
        }
    }
}

/// What the manager asks the Collection to do besides closing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModsPanelEvent {
    OpenSettings,
    OpenInstaller,
}

/// What the service holds for the game, copied for one frame.
pub(super) struct View {
    pub g: GameMods,
    pub jobs: Vec<Job>,
    pub account: Option<StoredAccount>,
    pub support_problem: Option<String>,
    pub handlers: HandlerState,
    /// Mods whose files do not look like they belong in the game's folders.
    pub misplaced: HashSet<String>,
}

impl View {
    pub fn premium(&self) -> bool {
        self.account.as_ref().is_some_and(|a| a.account.is_premium)
    }
}

/// A question asked inside the drawer, answered by the next click.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Confirm {
    Remove(String),
    RemoveGroup(String),
    DeletePackages(std::collections::BTreeSet<String>),
    ClearOverwrite,
    ForgetGame,
}

pub(super) struct Rename {
    pub id: String,
    pub input: Entity<InputState>,
}

/// The "⋯" menu of a mod, opened at the click.
pub(super) struct RowMenu {
    pub id: String,
    pub at: Point<Pixels>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ConflictRow {
    Mod(String),
    Package { group: String, id: String },
    Layer(heronite_mods::order::LayerId),
}

#[derive(Default)]
struct ConflictDetails {
    expanded: Option<ConflictRow>,
    peers: HashSet<render_conflicts::PeerKey>,
}

pub struct ModsPanel {
    game: Arc<CollectionGame>,
    key: String,
    service: Entity<ModsService>,
    images: Entity<DialogImages>,
    tab: Tab,
    running: bool,
    menu: Option<RowMenu>,
    rename: Option<Rename>,
    confirm: Option<Confirm>,
    mod_conflicts: ConflictDetails,
    layer_conflicts: ConflictDetails,
    _order_keys: Subscription,
    configuring: Option<String>,
    fluffy_submenus: HashSet<(String, usize)>,
    fluffy_focus: Option<(String, String)>,
    fluffy_screenshot: Option<render_fluffy::Screenshot>,
    advanced_order: bool,
    config_width: f32,
    checking: HashSet<String>,
    debug_tip: Option<render_support::Tip>,
    naming_overwrite: Option<Entity<InputState>>,
    loadout_name: Entity<InputState>,
    installed_filter: filters::ListFilter,
    order_filter: filters::ListFilter,
    browse: browse::Browse,
    links: game_tab::LinksForm,
    placement: Option<placement::Placement>,
    reorder: reorder::Reorder,
    fixture: Option<fixture::Fixture>,
}

impl EventEmitter<ModsPanelEvent> for ModsPanel {}

pub(super) struct Parts {
    pub header: Option<AnyElement>,
    pub body: AnyElement,
    pub footer: Option<AnyElement>,
    pub overlay: Option<AnyElement>,
}

impl ModsPanel {
    pub fn new(ctx: DialogCtx, game: Arc<CollectionGame>, tab: Tab, running: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = mods::service(cx);
        let images = cx.new(|cx| DialogImages::new(&ctx, cx));
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        cx.observe_in(&service, window, |this, _, window, cx| {
            this.sync_links_form(window, cx);
            if this.tab == Tab::Browse {
                this.browse_shown(cx);
            }
            cx.notify();
        })
        .detach();
        let fixture = fixture::load(&ctx, &game);
        if fixture.is_none() {
            service.update(cx, |s, cx| {
                s.load(&game, cx);
                s.refresh_handlers(cx);
            });
        }
        let browse = browse::Browse::new(window, cx);
        let links = game_tab::LinksForm::new(window, cx);
        let loadout_name = crate::ui::fields::new_input(window, cx, "", tr!("Loadout name"));
        let mut this = Self {
            key: game.key.clone(),
            game,
            service,
            images,
            tab,
            running,
            menu: None,
            rename: None,
            confirm: None,
            mod_conflicts: ConflictDetails::default(),
            layer_conflicts: ConflictDetails::default(),
            _order_keys: Self::order_shortcuts(window, cx),
            configuring: None,
            fluffy_submenus: HashSet::new(),
            fluffy_focus: None,
            fluffy_screenshot: None,
            advanced_order: false,
            config_width: 0.,
            checking: HashSet::new(),
            debug_tip: None,
            naming_overwrite: None,
            loadout_name,
            installed_filter: filters::ListFilter::new(filters::Filter::All, window, cx),
            order_filter: filters::ListFilter::new(filters::Filter::Enabled, window, cx),
            browse,
            links,
            placement: None,
            reorder: Default::default(),
            fixture,
        };
        this.sync_links_form(window, cx);
        this.debug_state(window, cx);
        if this.tab == Tab::Browse {
            this.browse_shown(cx);
        }
        this
    }

    pub fn set_running(&mut self, running: bool, cx: &mut Context<Self>) {
        if self.running != running {
            self.running = running;
            cx.notify();
        }
    }

    /// Esc closes what is open inside the drawer first. True when it did.
    pub fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.reorder.cancel() {
            cx.stop_active_drag(window);
            cx.notify();
            return true;
        }
        if matches!(self.confirm, Some(Confirm::DeletePackages(_))) {
            self.confirm = None;
            cx.notify();
            return true;
        }
        let used = if self.placement.take().is_some() || self.fluffy_screenshot.take().is_some() || self.menu.take().is_some() {
            true
        } else if self.advanced_order {
            if self.layer_conflicts.expanded.is_some() {
                self.close_conflicts();
            } else {
                self.close_order();
            }
            true
        } else if self.mod_conflicts.expanded.is_some() {
            self.close_conflicts();
            true
        } else {
            self.rename.take().is_some()
                || self.confirm.take().is_some()
                || self.naming_overwrite.take().is_some()
                || self.configuring.take().is_some()
        };
        if used {
            cx.notify();
        }
        used
    }

    fn snapshot(&self, cx: &App) -> Option<View> {
        let svc = self.service.read(cx);
        let support_problem = svc.support().and_then(|s| s.problem());
        let account = svc.account().cloned();
        let handlers = svc.handlers();
        match svc.game(&self.key) {
            Some(g) => Some(View {
                g: g.clone(),
                jobs: svc.jobs(Some(&self.key)).cloned().collect(),
                account,
                support_problem: support_problem.filter(|_| g.list.deployment_backend != heronite_mods::DeploymentBackend::KernelOverlayfs),
                handlers,
                misplaced: svc.misplaced(&self.key),
            }),
            None => self.fixture.as_ref().map(|f| View {
                g: f.game.clone(),
                jobs: f.jobs.clone(),
                account: account.or_else(|| f.account.clone()),
                support_problem: support_problem.or_else(|| f.support_problem.clone()),
                handlers,
                misplaced: f.misplaced.clone(),
            }),
        }
    }

    fn tab_list(&self, v: Option<&View>) -> Vec<Tab> {
        let mut t = vec![Tab::Installed, Tab::Browse, Tab::Game];
        if v.is_some_and(|v| v.g.info.profile.plugins.is_some()) {
            t.push(Tab::Plugins);
        }
        t
    }

    pub(in crate::dialogs) fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.close_order();
        self.close_conflicts();
        self.configuring = None;
        self.tab = tab;
        self.menu = None;
        self.confirm = None;
        self.placement = None;
        self.fluffy_screenshot = None;
        if tab == Tab::Browse {
            self.browse_shown(cx);
        }
        cx.notify();
    }

    fn render_header(&mut self, v: Option<&View>, cx: &mut Context<Self>) -> Div {
        let (status, active) = match v {
            None => (tr!("Loading…").to_string(), false),
            Some(v) => (format::status_line(&v.g), v.g.list.active),
        };
        let key = self.key.clone();
        let switch = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Play with mods")))
            .child(toggle("mods-active", active, v.is_none()).on_click(cx.listener(move |this, _, _, cx| {
                this.service.update(cx, |s, cx| s.set_active(&key, !active, cx));
            })));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(self.experimental_label())
                    .children(v.map(|v| self.support_label(v)))
                    .child(div().text_size(px(12.5)).text_color(theme::text_muted()).child(status)),
            )
            .child(switch)
    }

    pub(in crate::dialogs) fn render_parts(&mut self, drawer_scroll: ScrollHandle, window: &mut Window, cx: &mut Context<Self>) -> Parts {
        self.config_width = (f32::from(crate::ui::content_size(window).width) * 0.96).min(920.);
        self.images.update(cx, |im, _| im.frame(window));
        let view = self.snapshot(cx);
        let tab_items: Vec<(Tab, &'static str, Icon)> =
            self.tab_list(view.as_ref()).into_iter().map(|t| (t, t.label(), t.icon())).collect();
        if view.is_some() && !tab_items.iter().any(|(t, ..)| *t == self.tab) {
            self.tab = Tab::Installed;
        }
        let entity = cx.entity().downgrade();
        let tab_bar = icon_tabs("mods", &tab_items, self.tab, move |t, _, cx| {
            entity.update(cx, |this, cx| this.show_tab(t, cx)).ok();
        });
        let status = self.render_header(view.as_ref(), cx);

        let vh = f32::from(window.viewport_size().height);
        let body = match (&view, self.tab) {
            (_, Tab::Browse) => self.render_browse(view.as_ref(), window, cx),
            (None, _) => self.render_loading(),
            (Some(v), Tab::Installed) => self.render_installed(v, drawer_scroll, window, cx),
            (Some(v), Tab::Game) => self.render_game(v, window, cx),
            (Some(v), Tab::Plugins) => self.render_plugins(v, cx),
        };
        // Accept archives throughout the Mods body, even with an empty list.
        let body = div()
            .id("mods-drop")
            .min_h(px((vh - 320.).max(200.)))
            .rounded(px(theme::r_card()))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(theme::accent_wash()).border_1().border_color(theme::accent_wash_border()))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let [path] = paths.paths() {
                    this.add_picked_mod(path.clone(), window, cx);
                } else {
                    this.install_paths(paths.paths().to_vec(), cx);
                }
            }))
            .child(body);

        let footer = (self.tab == Tab::Installed).then(|| self.render_footer(view.as_ref(), cx).into_any_element());
        // In short windows, the settings menu and both sets of fixed controls
        // would leave too little room to use the scrollable mod list.
        let (header, body, footer) = if f32::from(crate::ui::content_size(window).height) < 600. {
            let body = div().flex().flex_col().gap(px(10.)).child(status).child(tab_bar).children(footer).child(body);
            (None, body.into_any_element(), None)
        } else {
            let header = div().flex().flex_col().child(div().px(px(20.)).pt(px(10.)).child(status)).child(drawer_bar(tab_bar));
            (Some(header.into_any_element()), body.into_any_element(), footer)
        };
        // Keep parent dialogs mounted so their scrollers and open rows survive
        // a child dialog. Each deferred backdrop intercepts input at its priority.
        let mut stack = Vec::new();
        if let Some(v) = &view {
            stack.extend(self.configure_dialog(v, window, cx));
            stack.extend(self.render_row_menu(v, cx));
            stack.extend(self.advanced_order_dialog(v, window, cx));
            stack.extend(self.delete_dialog(v, cx));
        }
        stack.extend(self.placement_dialog(window, cx));
        stack.extend(self.fluffy_screenshot_dialog(window, cx));
        let overlay = (!stack.is_empty()).then(|| div().absolute().inset_0().children(stack).into_any_element());
        Parts { header, body, footer, overlay }
    }

    fn render_loading(&self) -> Div {
        div().py(px(40.)).flex().justify_center().text_size(px(14.)).text_color(theme::text_dim()).child(tr!("Loading…"))
    }
}
