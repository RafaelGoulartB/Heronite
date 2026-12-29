//! Xbox on Linux. Store searches and Game Pass browsing are public.
//! Only the games the user chooses are added to the Collection.

use gpui_kit::base::input::{InputEvent, InputState};
use heronite_data::fuzzy::fold;
use heronite_epic::util::file_size_local;
use heronite_images::ImageRef;
use heronite_xbox::pc::{game_pass, store_games, Component, Product};

use super::*;
use crate::pages::shelf::{cover_tile, GameArt};
use crate::pages::store_folder::{Owner, StoreFolder};
use crate::ui::controls::row;
use crate::ui::fields::{input_box, meta_text, new_input, search_box};

const PER_PAGE: usize = 10;

#[derive(Clone, Copy, PartialEq)]
enum Catalog {
    Store,
    GamePass,
}

pub(super) struct Store {
    pub folder: Entity<StoreFolder>,
    art: Entity<GameArt>,
    product: Entity<InputState>,
    search: Entity<InputState>,
    catalog: Catalog,
    products: Vec<Product>,
    pass: Vec<Product>,
    matches: Vec<usize>,
    start: usize,
    loading: bool,
    error: Option<String>,
}

impl Store {
    pub fn new(ctx: &PageCtx, window: &mut Window, cx: &mut Context<XboxPage>) -> Self {
        let folder = cx.new(|cx| StoreFolder::new(ctx.data_paths.clone(), Owner::Store("xbox", "Xbox"), cx));
        cx.observe(&folder, |_, _, cx| cx.notify()).detach();
        let product = new_input(window, cx, "", tr!("Microsoft Store link or product ID"));
        cx.subscribe(&product, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::PressEnter { .. } => this.run_action("lookup", cx),
            InputEvent::Change if this.pc.catalog == Catalog::Store && !this.pc.loading => {
                this.pc.clear_products();
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let search = new_input(window, cx, "", tr!("Search games"));
        cx.subscribe(&search, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.pc.filter(cx);
                cx.notify();
            }
        })
        .detach();
        Self {
            folder,
            art: GameArt::get(&ctx.data_paths, &ctx.app, cx),
            product,
            search,
            catalog: Catalog::Store,
            products: Vec::new(),
            pass: Vec::new(),
            matches: Vec::new(),
            start: 0,
            loading: false,
            error: None,
        }
    }

    fn clear_products(&mut self) {
        self.products.clear();
        self.matches.clear();
        self.start = 0;
        self.error = None;
    }

    fn filter(&mut self, cx: &App) {
        self.start = 0;
        let query = if self.catalog == Catalog::GamePass { fold(self.search.read(cx).value().trim()) } else { String::new() };
        if query.is_empty() {
            self.matches = (0..self.games().len()).collect();
            return;
        }
        self.matches = self
            .pass
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                let title = fold(&g.name);
                query.split_whitespace().all(|word| title.contains(word)).then_some(i)
            })
            .collect();
    }

    fn games(&self) -> &[Product] {
        match self.catalog {
            Catalog::Store => &self.products,
            Catalog::GamePass => &self.pass,
        }
    }

    fn page(&self) -> impl Iterator<Item = &Product> {
        let games = self.games();
        self.matches.iter().skip(self.start).take(PER_PAGE).map(move |&i| &games[i])
    }

    fn browse_label(&self) -> &'static str {
        if self.catalog == Catalog::GamePass && self.loading {
            tr!("Loading…")
        } else if self.catalog == Catalog::GamePass && !self.pass.is_empty() {
            tr!("Refresh")
        } else {
            tr!("Browse PC Game Pass")
        }
    }

    fn lookup_label(&self) -> &'static str {
        if self.catalog == Catalog::Store && self.loading {
            tr!("Loading…")
        } else {
            tr!("Search")
        }
    }
}

fn key(game: &Product) -> String {
    format!("sideload_xbox_pc_{}", game.id.to_ascii_lowercase())
}

impl XboxPage {
    fn browse(&mut self, catalog: Catalog, cx: &mut Context<Self>) {
        if self.pc.loading || !self.reading.enabled(cx) {
            return;
        }
        let changed = self.pc.catalog != catalog;
        self.pc.catalog = catalog;
        self.pc.error = None;
        let input = if catalog == Catalog::Store {
            self.pc.clear_products();
            Some(self.pc.product.read(cx).value())
        } else {
            if changed {
                // Returning from a Store lookup reuses the last Game Pass download.
                self.pc.filter(cx);
                if !self.pc.pass.is_empty() {
                    return;
                }
            }
            None
        };
        self.pc.loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if let Some(input) = input {
                        return store_games(&input).map_err(|e| e.to_string());
                    }
                    game_pass()
                        .ok()
                        .filter(|games| !games.is_empty())
                        .ok_or_else(|| tr!("Could not load PC Game Pass. Try again later.").to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                this.pc.loading = false;
                match result {
                    Ok(games) if !games.is_empty() => {
                        match catalog {
                            Catalog::Store => this.pc.products = games,
                            Catalog::GamePass => this.pc.pass = games,
                        }
                        this.pc.filter(cx);
                    }
                    Ok(_) => this.pc.error = Some(tr!("No matches").into()),
                    Err(e) => this.pc.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn run_action(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            "read" => self.svc.update(cx, |s, cx| s.sync(cx)),
            "setup" => self.svc.update(cx, |s, cx| s.build_or_cancel(cx)),
            "account" => self.svc.update(cx, |s, cx| s.change_account(cx)),
            "browse" => self.browse(Catalog::GamePass, cx),
            "lookup" => self.browse(Catalog::Store, cx),
            "prev" => self.pc.start = self.pc.start.saturating_sub(PER_PAGE),
            "next" if self.pc.start + PER_PAGE < self.pc.matches.len() => self.pc.start += PER_PAGE,
            _ => {
                if let Some(game) = self.pc.page().find(|game| game.id == id) {
                    let key = key(game);
                    if self.shelf.in_sight(&key, cx) {
                        cx.emit(PageEvent::ShowGame(key));
                    } else {
                        self.svc.update(cx, |s, cx| s.add(game.clone(), cx));
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn result_line(&self, cx: &App) -> Option<(String, bool)> {
        let s = self.svc.read(cx);
        match s.last.as_ref()? {
            Ok(r) if r.added == 0 => Some((tr!("Everything was already up to date.").into(), false)),
            Ok(r) => Some((trn!(r.added, "Added {n} game to the Collection.", "Added {n} games to the Collection."), false)),
            Err(e) => Some((e.clone(), true)),
        }
    }

    fn setup_row(&self, cx: &App) -> Option<(&'static str, &'static str)> {
        let s = self.svc.read(cx);
        let component = s.missing?;
        if s.building.is_some() {
            let text = match component {
                Component::Wine => tr!("Building Xodus Wine from source…"),
                _ => tr!("Building Xodus from source…"),
            };
            return Some((text, tr!("Cancel")));
        }
        Some(match component {
            Component::Client => (tr!("Build the client with Git, Rust 1.98+, protoc and WebKitGTK 4.1."), tr!("Build Xodus")),
            Component::Update if s.account.signing_in => return None,
            Component::Update => {
                (tr!("Update Xodus to prevent keyring errors at sign-in. The new build uses a separate Xbox session."), tr!("Update Xodus"))
            }
            Component::Wine => {
                (tr!("Use an existing Xodus build in Settings or compile Wine with Clang. This can take hours."), tr!("Build Xodus Wine"))
            }
        })
    }

    fn account_label(&self, cx: &App) -> &'static str {
        let a = &self.svc.read(cx).account;
        if a.signing_in && a.gamertag.is_some() {
            tr!("Working…")
        } else if a.signing_in {
            tr!("Waiting for the login window...")
        } else if a.gamertag.is_some() {
            tr!("Sign out")
        } else {
            tr!("Sign in with Microsoft")
        }
    }

    pub(super) fn desktop(&mut self, games: Div, window: &mut Window, cx: &mut Context<Self>) -> (&'static str, Div) {
        let s = self.svc.read(cx);
        let name = s.account.gamertag.as_deref().filter(|s| !s.is_empty()).unwrap_or("Xbox");
        let update = s.missing == Some(Component::Update);
        let sign = action_button(
            "xbox-account",
            if s.account.gamertag.is_some() || update { ButtonKind::Glass } else { ButtonKind::Primary },
            self.account_label(cx),
            s.can_change_account(),
            cx.listener(|this, _, _, cx| this.run_action("account", cx)),
        )
        .when(s.can_change_account(), tab_button);
        let detail = if s.account.gamertag.is_some() {
            tr!("Signed in to Xbox")
        } else {
            tr!("Xodus opens Microsoft sign-in and uses your system keyring.")
        };
        let mut account = Vec::new();
        if s.missing != Some(Component::Client) {
            account.push(row(name.to_string(), Some(detail), sign).into_any_element());
        }
        if let Some((text, label)) = self.setup_row(cx) {
            let kind = if update && s.building.is_none() { ButtonKind::Primary } else { ButtonKind::Glass };
            let button = action_button("xbox-setup", kind, label, true, cx.listener(|this, _, _, cx| this.run_action("setup", cx)));
            account.push(row("Xodus", Some(text), tab_button(button)).into_any_element());
        }
        if let Some(Err(error)) = &s.account.last {
            account.push(methods::notice(error.clone(), methods::Tone::Warning).into_any_element());
        }
        let mut body = div().flex().flex_col().gap(px(16.)).child(card(account)).child(games);
        if self.reading.enabled(cx) {
            body = body.child(self.catalog(window, cx));
        }
        (tr!("Microsoft does not officially support Xbox on Linux."), body.child(self.pc.folder.clone()))
    }

    fn catalog(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let pc = &self.pc;
        let lookup = icon_button_sm(
            "xbox-lookup",
            ButtonKind::Glass,
            Icon::FaSearch,
            pc.lookup_label(),
            !pc.loading,
            cx.listener(|this, _, _, cx| this.run_action("lookup", cx)),
        )
        .when(!pc.loading, tab_button);
        let mut store = vec![div()
            .flex()
            .items_center()
            .gap(px(10.))
            .py(px(10.))
            .child(div().flex_1().min_w_0().child(input_box(&pc.product, pc.loading)))
            .child(lookup)
            .into_any_element()];
        let browse = icon_button_sm(
            "xbox-browse",
            ButtonKind::Glass,
            Icon::TravelExplore,
            pc.browse_label(),
            !pc.loading,
            cx.listener(|this, _, _, cx| this.run_action("browse", cx)),
        )
        .when(!pc.loading, tab_button);
        let mut pass = vec![row("PC Game Pass", Some(tr!("Choose games to add to your Collection.")), browse).into_any_element()];
        let rows = if pc.catalog == Catalog::Store { &mut store } else { &mut pass };
        if let Some(e) = &pc.error {
            rows.push(methods::notice(e.clone(), methods::Tone::Warning).into_any_element());
        }
        if !pc.games().is_empty() {
            if pc.catalog == Catalog::GamePass {
                rows.push(div().py(px(10.)).child(search_box(&pc.search)).into_any_element());
            }
            if pc.matches.is_empty() {
                rows.push(empty_row(tr!("No matches")).into_any_element());
            }
            for game in pc.page() {
                let chain: Vec<_> = game.cover.clone().map(ImageRef::Url).into_iter().collect();
                let src = pc.art.update(cx, |a, cx| a.cover(&game.id, &chain, 44., window.scale_factor(), cx));
                let cover = cover_tile(src, None, 44.).into_any_element();
                let shown = self.shelf.in_sight(&key(game), cx);
                let (icon, label) = if shown { (Icon::Visibility, tr!("Show")) } else { (Icon::Add, tr!("Add")) };
                let enabled = shown || !self.svc.read(cx).busy();
                let id = game.id.clone();
                let action = icon_button_sm(
                    SharedString::from(id.clone()),
                    ButtonKind::Glass,
                    icon,
                    label,
                    enabled,
                    cx.listener(move |this, _, _, cx| this.run_action(&id, cx)),
                )
                .aria_label(format!("{label} · {}", game.name))
                .when(enabled, tab_button);
                let content = div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(14.)).text_color(theme::text_primary()).truncate().child(game.name.clone()))
                    .children(game.bytes.map(|n| meta_text(file_size_local(n as f64))));
                rows.push(list_item(Some(cover), content, action).into_any_element());
            }
            pc.art.update(cx, |a, _| a.trim(window));
            let count = pc.matches.len();
            if count > PER_PAGE {
                let button = |id: &'static str, icon, title, on| {
                    icon_button_sm(id, ButtonKind::Glass, icon, title, on, cx.listener(move |this, _, _, cx| this.run_action(id, cx)))
                        .when(on, tab_button)
                };
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(12.))
                        .py(px(10.))
                        .child(button("prev", Icon::ChevronLeft, tr!("Back"), pc.start > 0))
                        .child(meta_text(format!("{} / {}", pc.start / PER_PAGE + 1, count.div_ceil(PER_PAGE))))
                        .child(button("next", Icon::ChevronRight, tr!("Next"), pc.start + PER_PAGE < count))
                        .into_any_element(),
                );
            }
        }
        div().flex().flex_col().gap(px(16.)).child(card(store)).child(card(pass))
    }

    pub(super) fn console_rows(&self, cx: &App) -> Vec<Row> {
        let s = self.svc.read(cx);
        let enabled = self.reading.enabled(cx);
        let mut rows = self.reading.console_rows(cx);
        let notice = tr!("Microsoft does not officially support Xbox on Linux.");
        if s.missing != Some(Component::Client) {
            rows.push(
                Row::action("account", self.account_label(cx)).icon(Icon::AccountCircle).desc(notice).enabled(s.can_change_account()),
            );
        }
        // Use the existing rows for errors so focus stays on the same game.
        if let Some(Err(error)) = &s.account.last {
            rows.push(Row::info("profile", error.clone(), ""));
        } else if s.missing == Some(Component::Client) {
            rows.push(Row::info("profile", notice, ""));
        } else if let Some(name) = &s.account.gamertag {
            rows.push(Row::info("profile", tr!("Signed in to Xbox"), name.clone()));
        } else {
            rows.push(Row::info("profile", tr!("Xodus opens Microsoft sign-in and uses your system keyring."), ""));
        }
        if let Some((text, label)) = self.setup_row(cx) {
            rows.push(Row::action("setup", label).desc(text).icon(Icon::Download));
        }
        let status = self.result_line(cx).map(|(text, _)| text).unwrap_or_else(|| self.summary_line(cx));
        rows.push(Row::action("read", tr!("Refresh installed games")).desc(status).icon(Icon::Refresh).enabled(!s.busy() && enabled));
        rows.extend(self.pc.folder.read(cx).console_rows());
        if enabled {
            let pc = &self.pc;
            rows.push(Row::header("Microsoft Store"));
            rows.push(
                Row::text("lookup", tr!("Microsoft Store link or product ID"), pc.product.read(cx).value().to_string())
                    .icon(Icon::FaSearch)
                    .verb(pc.lookup_label())
                    .enabled(!pc.loading),
            );
            let mut pass =
                vec![Row::header("PC Game Pass"), Row::action("browse", pc.browse_label()).icon(Icon::TravelExplore).enabled(!pc.loading)];
            let results = if pc.catalog == Catalog::Store { &mut rows } else { &mut pass };
            if let Some(e) = &pc.error {
                results.push(Row::info("error", e.clone(), ""));
            }
            if !pc.games().is_empty() {
                if pc.catalog == Catalog::GamePass {
                    results.push(Row::text("search", tr!("Search games"), pc.search.read(cx).value().to_string()).icon(Icon::FaSearch));
                }
                if pc.matches.is_empty() {
                    results.push(Row::info("empty", tr!("No matches"), ""));
                }
                if pc.start > 0 {
                    results.push(Row::action("prev", tr!("Back")).icon(Icon::ChevronLeft));
                }
                for game in pc.page() {
                    let shown = self.shelf.in_sight(&key(game), cx);
                    results.push(
                        Row::action(game.id.clone(), game.name.clone())
                            .verb(if shown { tr!("Show") } else { tr!("Add") })
                            .enabled(shown || !s.busy()),
                    );
                }
                if pc.start + PER_PAGE < pc.matches.len() {
                    results.push(Row::action("next", tr!("Next")).icon(Icon::ChevronRight));
                }
            }
            rows.extend(pass);
        }
        rows
    }

    pub(super) fn pc_pad(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(id, "browse" | "next" | "prev") {
            self.run_action(id, cx);
            if id == "browse" {
                self.console_list.focus_id(&self.console_rows(cx), id);
            } else if let Some(first) = self.pc.page().next() {
                self.console_list.focus_id(&self.console_rows(cx), &first.id);
            }
            return true;
        }
        if matches!(id, "lookup" | "search") {
            let lookup = id == "lookup";
            let (title, input) =
                if lookup { (tr!("Microsoft Store link or product ID"), &self.pc.product) } else { (tr!("Search games"), &self.pc.search) };
            let now = input.read(cx).value().to_string();
            crate::console::layers::open_osk(&mut self.layer, title, &now, window, cx, move |this: &mut Self, text, window, cx| {
                if lookup {
                    this.pc.product.update(cx, |s, cx| s.set_value(text, window, cx));
                    this.run_action("lookup", cx);
                } else {
                    this.pc.search.update(cx, |s, cx| s.set_value(text, window, cx));
                    this.pc.filter(cx);
                }
            });
            return true;
        }
        StoreFolder::console_activate(&self.pc.folder, id, &mut self.layer, window, cx)
    }
}
