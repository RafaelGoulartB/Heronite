//! Recomps page: the recomps of the community catalogues to browse and install, and the ones
//! installed.

mod browse;
mod console;
mod import;
mod options;
mod palette;
mod recomp;
mod render;

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::fuzzy::fold;
use heronite_i18n::tr;
use heronite_recomp::{console_name, Catalog, Os, Recomp};

use super::store_folder::{Owner, StoreFolder};
use super::{PageCtx, PageEvent};
use crate::services::recomps::{self, Recomps};
use crate::services::widgets::Covers;

/// What the page shows beside its list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum View {
    Browse,
    /// The recomp with this key.
    Recomp(String),
    Options,
    /// The recomps other launchers installed.
    Import,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Popular,
    Newest,
    Name,
}

impl Sort {
    const ALL: [Sort; 3] = [Sort::Popular, Sort::Newest, Sort::Name];

    fn label(self) -> &'static str {
        match self {
            Sort::Popular => tr!("Most popular"),
            Sort::Newest => tr!("Recently updated"),
            Sort::Name => tr!("Name"),
        }
    }
}

/// Which recomps the list has, and in which order.
#[derive(Clone, Debug, Default, PartialEq)]
struct Filter {
    /// Folded; every word of it is in the recomp.
    query: String,
    console: Option<String>,
    /// Without the ones that only have a Windows build, on Linux.
    native: bool,
    sort: Sort,
}

impl Filter {
    fn takes(&self, r: &Recomp) -> bool {
        if self.console.as_ref().is_some_and(|c| *c != r.console) || (self.native && !r.builds.iter().any(|b| b.os == Os::THIS)) {
            return false;
        }
        if self.query.is_empty() {
            return true;
        }
        let text = [r.name.as_str(), &r.game, &r.developer, console_name(&r.console)].map(fold).join(" ");
        self.query.split_whitespace().all(|word| text.contains(word))
    }

    /// The recomps it takes, as positions in `list` (the most popular first).
    fn of(&self, list: &[Recomp]) -> Vec<usize> {
        let mut out: Vec<usize> = (0..list.len()).filter(|&i| self.takes(&list[i])).collect();
        match self.sort {
            Sort::Popular => {}
            Sort::Newest => out.sort_by_key(|&i| std::cmp::Reverse(list[i].released)),
            Sort::Name => out.sort_by_cached_key(|&i| fold(&list[i].name)),
        }
        out
    }
}

/// The recomps [`Filter`] gives, kept until it or the list changes.
struct Shown {
    catalog: Arc<Catalog>,
    filter: Filter,
    recomps: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Consoles,
    Sort,
    /// What else can be done with the recomp shown.
    More,
}

pub struct RecompsPage {
    svc: Entity<Recomps>,
    view: View,
    search: Entity<InputState>,
    filter: Filter,
    shown: Option<Shown>,
    open: Option<Open>,
    /// Recomps of other launchers not to bring in (`Found::key`).
    not_imported: BTreeSet<String>,
    covers: Covers,
    folder: Entity<StoreFolder>,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PageEvent> for RecompsPage {}

impl RecompsPage {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc = recomps::get(cx);
        let search = crate::ui::fields::new_input(window, cx, "", tr!("Search recomps and games"));
        let folder = cx.new(|cx| StoreFolder::new(ctx.data_paths.clone(), Owner::Recomps, cx));
        let subs = vec![
            cx.observe(&svc, |_, _, cx| cx.notify()),
            cx.observe(&folder, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let query = fold(input.read(cx).value().trim());
                    this.set_filter(|f| f.query = query, cx);
                }
            }),
        ];
        let covers = Covers::new(&ctx.data_paths, &ctx.app, cx, |this: &mut Self| &mut this.covers);
        // Screenshots: `HERONITE_DEBUG_RECOMPS=options`, `import`, or the key of a recomp.
        let view = match crate::env::value("HERONITE_DEBUG_RECOMPS") {
            Some(v) if v == "options" => View::Options,
            Some(v) if v == "import" => View::Import,
            Some(key) => View::Recomp(key),
            None => View::Browse,
        };
        Self {
            svc,
            view,
            search,
            filter: Filter::default(),
            shown: None,
            open: None,
            not_imported: BTreeSet::new(),
            covers,
            folder,
            console_list: Default::default(),
            layer: Default::default(),
            _subs: subs,
        }
    }

    /// The page comes into view.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.folder.update(cx, |f, cx| f.reload(cx));
        self.svc.update(cx, |s, cx| s.show(true, cx));
    }

    /// The page goes out of sight: the list and the pictures leave the memory.
    pub fn hidden(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = None;
        self.open = None;
        self.covers.forget(window);
        self.svc.update(cx, |s, cx| s.show(false, cx));
    }

    /// Shows the recomp with this key.
    pub fn open_recomp(&mut self, key: String, cx: &mut Context<Self>) {
        self.go(View::Recomp(key), cx);
    }

    fn go(&mut self, view: View, cx: &mut Context<Self>) {
        self.open = None;
        if self.view != view {
            // The list of recomps keeps its place while one is looked at.
            if view != View::Browse {
                crate::ui::scroll_of(render::DETAIL_SCROLL, cx).set_offset(Point::default());
            }
            self.view = view;
        }
        cx.notify();
    }

    fn set_filter(&mut self, change: impl FnOnce(&mut Filter), cx: &mut Context<Self>) {
        let before = self.filter.clone();
        change(&mut self.filter);
        if self.filter != before {
            crate::ui::scroll_of(render::LIST_SCROLL, cx).set_offset(Point::default());
        }
        cx.notify();
    }

    /// The recomps the filter takes; `None` while there is no list yet.
    fn shown_recomps(&mut self, cx: &App) -> Option<&Shown> {
        let catalog = self.svc.read(cx).catalog()?.clone();
        let fresh = self.shown.as_ref().is_some_and(|s| Arc::ptr_eq(&s.catalog, &catalog) && s.filter == self.filter);
        if !fresh {
            let recomps = self.filter.of(&catalog.recomps);
            self.shown = Some(Shown { catalog, filter: self.filter.clone(), recomps });
        }
        self.shown.as_ref()
    }

    /// The recomp with this key: the catalogue's, or what a download running knows of it.
    fn find(&self, key: &str, cx: &App) -> Option<Recomp> {
        let svc = self.svc.read(cx);
        svc.catalog().and_then(|c| c.by_key(key)).cloned()
    }

    fn toast(&self, result: Result<(), String>, cx: &mut Context<Self>) {
        if let Err(why) = result {
            cx.emit(PageEvent::Toast(why, true));
        }
    }

    fn install(&mut self, recomp: &Recomp, build: &heronite_recomp::Build, cx: &mut Context<Self>) {
        let result = self.svc.update(cx, |s, cx| s.install(recomp, build, cx));
        self.toast(result, cx);
    }

    fn update_all(&mut self, cx: &mut Context<Self>) {
        let result = self.svc.update(cx, |s, cx| s.update_all(cx));
        self.toast(result, cx);
    }

    fn update(&mut self, app_name: &str, cx: &mut Context<Self>) {
        let result = self.svc.update(cx, |s, cx| s.update(app_name, cx));
        self.toast(result, cx);
    }
}

impl Render for RecompsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(cx);
        }
        let page = self.render_desktop(window, cx).into_any_element();
        self.covers.drop_evicted(window);
        page
    }
}

#[cfg(test)]
mod tests {
    use super::{Filter, Os, Recomp, Sort};
    use heronite_recomp::{Build, File, Source};

    fn recomp(name: &str, game: &str, console: &str, released: i64, os: Os) -> Recomp {
        let file = File::Quiver { slug: String::new() };
        Recomp {
            name: name.into(),
            game: game.into(),
            console: console.into(),
            released,
            builds: vec![Build { source: Source::Quiver, os, version: "1".into(), file }],
            ..Default::default()
        }
    }

    #[test]
    fn the_list_is_searched_by_name_game_and_console() {
        let other = if cfg!(windows) { Os::Linux } else { Os::Windows };
        let list = [
            recomp("Ship of Harkinian", "The Legend of Zelda: Ocarina of Time", "n64", 3, Os::THIS),
            recomp("Dusklight", "The Legend of Zelda: Twilight Princess", "gc", 9, other),
            recomp("Banjo: Recompiled", "Banjo-Kazooie", "n64", 5, Os::THIS),
        ];
        let of = |f: Filter| f.of(&list);
        assert_eq!(of(Filter::default()), [0, 1, 2]);
        assert_eq!(of(Filter { query: "zelda 64".into(), ..Default::default() }), [0]);
        assert_eq!(of(Filter { query: "zelda".into(), native: true, ..Default::default() }), [0]);
        assert_eq!(of(Filter { console: Some("n64".into()), sort: Sort::Newest, ..Default::default() }), [2, 0]);
        assert_eq!(of(Filter { sort: Sort::Name, ..Default::default() }), [2, 1, 0]);
        assert!(of(Filter { query: "mario".into(), ..Default::default() }).is_empty());
    }
}
