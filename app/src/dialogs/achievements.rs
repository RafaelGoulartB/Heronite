mod files;
mod listing;
mod results;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_achievements::sources::retro::GameHit;
use heronite_achievements::{Achievement, AchievementSet, Kind, Problem, Section, Source};
use heronite_data::CollectionGame;
use heronite_i18n::tr;

use self::listing::{listed, Filter, Pick, Sort};
use super::art_images::DialogImages;
use super::{DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::services::achievements as service;
use crate::theme;
use crate::ui::achievements::{badge, bar, grade_label, long_day, rarity_pill, section_label, section_line, set_chip, synced_label};
use crate::ui::controls::{button_sm, tabs, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, title_of, DialogProps};
use crate::ui::fields::{new_input, search_box};
use crate::ui::heading::empty_state;

const ICON: f32 = 44.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    List(Source),
    Files,
}

pub struct AchievementsDialog {
    game: Arc<CollectionGame>,
    tab: Option<Tab>,
    host_focus: FocusHandle,
    can_scan: bool,
    files: Option<files::Fields>,
    key: String,
    images: Entity<DialogImages>,
    search: Entity<InputState>,
    pick: Pick,
    filter: Filter,
    sort: Sort,
    revealed: HashSet<String>,
    scroll: ScrollHandle,
    hits: Option<Vec<GameHit>>,
    searching: bool,
    /// "Remove these achievements…" of an imported set was clicked: it asks to confirm.
    confirm_remove: bool,
}

impl EventEmitter<DialogEvent> for AchievementsDialog {}

impl AchievementsDialog {
    pub fn new(ctx: DialogCtx, game: Arc<CollectionGame>, files: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // A search field behind the dialog must stop receiving typed text.
        window.focus(&ctx.host_focus, cx);
        let images = cx.new(|cx| DialogImages::new(&ctx, cx));
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        let svc = service::get(cx);
        // Game settings can open this dialog before the game has been selected.
        svc.update(cx, |s, cx| s.want(&game, cx));
        cx.observe(&svc, |_, _, cx| cx.notify()).detach();
        let search = new_input(window, cx, "", tr!("Search achievements"));
        cx.subscribe_in(&search, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.search_games(cx),
            _ => {}
        })
        .detach();
        Self {
            key: service::key_of(&game.runner, &game.app_name),
            can_scan: crate::ui::achievements::can_find_files(&game),
            game,
            tab: files.then_some(Tab::Files),
            host_focus: ctx.host_focus,
            files: None,
            images,
            search,
            // `HERONITE_DEBUG_ACH_SET=<group id>|other` opens on that set.
            pick: match crate::env::value("HERONITE_DEBUG_ACH_SET").as_deref() {
                None => Pick::All,
                Some("other") => Pick::Ungrouped,
                Some(id) => Pick::Group(id.to_string()),
            },
            filter: Filter::All,
            sort: Sort::Recent,
            revealed: HashSet::new(),
            scroll: ScrollHandle::new(),
            hits: None,
            searching: false,
            confirm_remove: false,
        }
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        // A focused search or folder input is about to leave the event path.
        window.focus(&self.host_focus, cx);
        cx.emit(DialogEvent::Close);
    }

    fn search_games(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_string();
        if query.is_empty() || self.searching {
            return;
        }
        let Some(job) = service::get(cx).read(cx).retro_search(&self.key, query) else { return };
        self.searching = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let hits = cx.background_spawn(async move { job() }).await;
            this.update(cx, |this, cx| {
                this.searching = false;
                this.hits = Some(hits);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn picker(&mut self, file: &str, hash: Option<&str>, cx: &mut Context<Self>) -> Div {
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(px(13.5)).child(tr!("This ROM doesn't match any RetroAchievements set.")))
            .child(div().text_size(px(12.)).text_color(theme::ink_a(0.55)).child(match hash {
                Some(h) => format!("{file} · MD5 {h}"),
                None => file.to_string(),
            }))
            .child(div().text_size(px(12.5)).text_color(theme::ink_a(0.72)).child(tr!(
                "Sets accept specific dumps: a patched, translated or other-region file has none. Search for the game to use its set anyway (Enter searches)."
            )))
            .child(
                div().flex().gap(px(10.)).child(search_box(&self.search)).child(
                    button_sm("ach-pick-search", ButtonKind::Glass, if self.searching { tr!("Searching…") } else { tr!("Search") })
                        .on_click(cx.listener(|this, _, _, cx| this.search_games(cx))),
                ),
            );
        match &self.hits {
            Some(hits) if hits.is_empty() => {
                col = col.child(div().text_size(px(12.5)).text_color(theme::ink_a(0.5)).child(tr!("No game found.")));
            }
            Some(hits) => {
                for hit in hits.clone() {
                    let key = self.key.clone();
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(theme::ink_a(0.06))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).child(hit.title.clone()))
                            .child(div().text_size(px(12.)).text_color(theme::ink_a(0.55)).child(hit.console.clone()))
                            .child(
                                button_sm(SharedString::from(format!("ach-pick-{}", hit.id)), ButtonKind::Primary, tr!("Use this game"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.hits = None;
                                        service::get(cx).update(cx, |s, cx| s.pin_retro_game(&key, Some(hit.id), cx));
                                    })),
                            ),
                    );
                }
            }
            None => {}
        }
        col
    }

    fn row(&mut self, a: &Achievement, set_name: Option<String>, hide_secrets: bool, cx: &mut Context<Self>) -> Div {
        let secret = hide_secrets && a.is_secret() && !self.revealed.contains(&a.id);
        let url = a.icon_now().to_string();
        let image = (!secret && !url.is_empty()).then(|| {
            let chain = if url.starts_with("http") {
                vec![heronite_images::ImageRef::Url(url.clone())]
            } else {
                vec![heronite_images::ImageRef::File(url.clone().into())]
            };
            self.images.update(cx, |im, _| im.get(&format!("ach:{url}"), chain, ICON, ICON))
        });
        let grey = !a.unlocked && a.icon_locked.is_empty();
        let name: SharedString = if secret { tr!("Secret achievement").into() } else { a.name.clone().into() };
        let description: AnyElement = if secret {
            let id = a.id.clone();
            div()
                .flex()
                .gap(px(6.))
                .child(tr!("Hidden until you unlock it."))
                .child(
                    div()
                        .id(SharedString::from(format!("reveal-{id}")))
                        .cursor_pointer()
                        .text_color(theme::accent())
                        .child(tr!("Reveal"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.revealed.insert(id.clone());
                            cx.notify();
                        })),
                )
                .into_any_element()
        } else {
            div().child(a.description.clone()).into_any_element()
        };
        let mut meta = div().flex().flex_wrap().items_center().gap(px(6.)).mt(px(7.)).text_size(px(11.5)).text_color(theme::ink_a(0.5));
        if let Some(r) = a.rarity {
            let tier = theme::rarity_tier(r);
            meta = meta.child(rarity_pill(r)).child(div().text_color(theme::rarity_colour(tier)).child(tier_label(tier)));
        }
        if let Some(p) = a.points {
            meta = meta.child(pill(tr!("{n} points", n = p)));
        }
        if a.unlocked && a.hardcore {
            meta = meta.child(pill(tr!("Hardcore").to_string()));
        }
        if let Some(k) = a.kind {
            meta = meta.child(pill(kind_label(k).to_string()));
        }
        if let Some(g) = a.grade {
            meta = meta.child(pill(grade_label(g).to_string()));
        }
        if let Some(name) = set_name {
            meta = meta.child(pill(name));
        }
        meta = meta.child(div().flex_1());
        if a.unlocked {
            if let Some(t) = a.unlocked_at {
                let local = t.with_timezone(&chrono::Local);
                meta = meta.child(format!("{} · {}", long_day(local.date_naive()), local.format(heronite_i18n::time_pattern())));
            }
        } else if let Some(p) = a.progress.filter(|p| p.max > 1) {
            meta = meta.child(div().w(px(90.)).child(bar(p.fraction(), false, 4.))).child(format!("{}/{}", p.current.min(p.max), p.max));
        }
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .py(px(10.))
            .border_t_1()
            .border_color(theme::ink_a(0.06))
            .child(badge(image.flatten(), a.unlocked, grey, ICON))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(13.6)).font_weight(theme::W_BOLD).text_color(theme::text_bright()).child(name))
                    .child(div().mt(px(2.)).text_size(px(12.3)).text_color(theme::ink_a(0.62)).child(description))
                    .child(meta),
            )
    }

    fn sets_row(&self, set: &AchievementSet, sections: &[Section], cx: &mut Context<Self>) -> Div {
        let mut picks = vec![Pick::All];
        let mut items = vec![(0usize, tr!("All · {got}/{all}", got = set.unlocked(), all = set.total()))];
        for (i, section) in sections.iter().enumerate() {
            picks.push(Pick::of(section));
            items.push((i + 1, section_line(section)));
        }
        let active = picks.iter().position(|p| *p == self.pick).unwrap_or(0);
        let weak = cx.entity().downgrade();
        let mut col = div().flex().flex_col().gap(px(6.)).child(tabs("ach-sets", &items, active, move |i, _, cx| {
            let pick = picks[i].clone();
            weak.update(cx, |this, cx| {
                this.pick = pick;
                cx.notify();
            })
            .ok();
        }));
        if sections.iter().any(|s| s.group.is_some_and(|g| g.is_dlc())) {
            col = col.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme::ink_a(0.5))
                    .child(tr!("Counts include DLC sets whether or not you own the DLC; Steam counts only the DLC you own.")),
            );
        }
        col
    }

    fn header(&self, set: &AchievementSet, sections: &[Section], refreshing: bool, cx: &mut Context<Self>) -> Div {
        let (unlocked, total) = (set.unlocked(), set.total());
        // The filters count within the set shown.
        let (shown_unlocked, shown_total) =
            sections.iter().find(|s| Pick::of(s) == self.pick).map_or((unlocked, total), |s| (s.unlocked(), s.total()));
        let pct = (unlocked * 100).checked_div(total).unwrap_or(0);
        let mut counts = format!("{unlocked}/{total} · {pct}%");
        if let Some((got, all)) = set.points() {
            counts.push_str(&format!(" · {}", tr!("{got}/{all} points", got, all)));
        }
        let key = self.key.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(12.))
                    .text_color(theme::ink_a(0.55))
                    .child(set_chip(set))
                    .children(set.title.clone().filter(|t| *t != self.game.title).map(|t| div().truncate().child(t)))
                    .child(if refreshing && set.source.is_read() { tr!("Updating…").to_string() } else { synced_label(set.fetched_at) })
                    .child(div().flex_1())
                    .when(set.source.is_read(), |d| {
                        d.child(button_sm("ach-dialog-refresh", ButtonKind::Glass, tr!("Refresh")).on_click(cx.listener(
                            move |_, _, _, cx| {
                                service::get(cx).update(cx, |s, cx| s.refresh(&key, cx));
                            },
                        )))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().child(bar(pct as f32 / 100., set.is_complete(), 6.)))
                    .child(div().text_size(px(13.)).font_weight(theme::W_BOLD).child(counts)),
            )
            .when(!sections.is_empty(), |d| d.child(self.sets_row(set, sections, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .flex_wrap()
                    .child(tabs(
                        "ach-filter",
                        &[
                            (Filter::All, tr!("All {n}", n = shown_total)),
                            (Filter::Unlocked, tr!("Unlocked {n}", n = shown_unlocked)),
                            (Filter::Locked, tr!("Locked {n}", n = shown_total - shown_unlocked)),
                        ],
                        self.filter,
                        {
                            let weak = cx.entity().downgrade();
                            move |f, _, cx| {
                                weak.update(cx, |this, cx| {
                                    this.filter = f;
                                    cx.notify();
                                })
                                .ok();
                            }
                        },
                    ))
                    .child(tabs(
                        "ach-sort",
                        &[(Sort::Recent, tr!("Recent first").to_string()), (Sort::Rarest, tr!("Rarest first").to_string())],
                        self.sort,
                        {
                            let weak = cx.entity().downgrade();
                            move |s, _, cx| {
                                weak.update(cx, |this, cx| {
                                    this.sort = s;
                                    cx.notify();
                                })
                                .ok();
                            }
                        },
                    ))
                    .child(search_box(&self.search)),
            )
    }
}

fn pill(text: String) -> Div {
    div().px(px(7.)).rounded_full().bg(theme::ink_a(0.08)).text_color(theme::ink_a(0.78)).child(text)
}

fn tier_label(tier: theme::RarityTier) -> &'static str {
    match tier {
        theme::RarityTier::UltraRare => tr!("Ultra rare"),
        theme::RarityTier::Rare => tr!("Rare"),
        theme::RarityTier::Uncommon => tr!("Uncommon"),
        theme::RarityTier::Common => tr!("Common"),
    }
}

pub(crate) fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Progression => tr!("Progression"),
        Kind::WinCondition => tr!("Win condition"),
        Kind::Missable => tr!("Missable"),
    }
}

impl AchievementsDialog {
    /// Who imported the set shown, and the way to remove it (asked twice).
    fn imported_footer(&self, set: &AchievementSet, cx: &mut Context<Self>) -> Div {
        let name = crate::ui::hui::ext_display_name(&set.external_id);
        let line = tr!(
            "Imported by {name} on {date}.",
            name = name.as_str(),
            date = long_day(set.fetched_at.with_timezone(&chrono::Local).date_naive())
        );
        let link = |id: &'static str, text: String| div().id(id).cursor_pointer().text_color(theme::accent()).child(text);
        let ask = |this: &mut Self, on: bool, cx: &mut Context<Self>| {
            this.confirm_remove = on;
            cx.notify();
        };
        let links = if self.confirm_remove {
            let key = self.key.clone();
            div()
                .flex()
                .flex_wrap()
                .gap(px(14.))
                .child(div().text_color(theme::ink_a(0.72)).child(tr!("Remove the imported achievements?")))
                .child(link("ach-imported-remove-yes", tr!("Remove").into()).text_color(theme::danger_text()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        ask(this, false, cx);
                        service::get(cx).update(cx, |s, cx| s.remove_imported(&key, cx));
                    },
                )))
                .child(
                    link("ach-imported-remove-no", tr!("Cancel").into()).on_click(cx.listener(move |this, _, _, cx| ask(this, false, cx))),
                )
        } else {
            div().flex().child(
                link("ach-imported-remove", tr!("Remove these achievements…").into())
                    .on_click(cx.listener(move |this, _, _, cx| ask(this, true, cx))),
            )
        };
        div().flex().flex_col().gap(px(6.)).text_size(px(12.)).text_color(theme::ink_a(0.5)).child(line).child(links)
    }
}

impl Render for AchievementsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.update(cx, |im, _| im.frame(window));
        let (entry, hide_secrets) = {
            let svc = service::get(cx);
            let svc = svc.read(cx);
            (svc.entry(&self.key).cloned(), svc.prefs().hide_secrets)
        };
        let tabs = self.available_tabs(entry.as_ref());
        if self.tab.is_none_or(|t| !tabs.contains(&t)) {
            self.tab = tabs.first().copied();
        }
        let title = if self.tab == Some(Tab::Files) && tabs.len() == 1 { tr!("Local achievements") } else { tr!("Achievements") };
        let mut props = DialogProps::new("achievements", Icon::Trophy, title_of(title, &self.game.title), 760.)
            .height((self.tab != Some(Tab::Files)).then_some(620.));
        if tabs.len() > 1 {
            props = props.bar(self.source_tabs(&tabs, cx));
        }
        let (body, footer) = if self.tab == Some(Tab::Files) {
            self.file_setup(entry.as_ref(), window, cx)
        } else {
            let set = match self.tab {
                Some(Tab::List(source)) => entry.as_ref().and_then(|e| e.game.set(source)),
                _ => None,
            };
            (self.list(entry.as_ref(), set, hide_secrets, cx), None)
        };
        if self.scroll.bounds().size.height <= px(0.) {
            cx.notify();
        }
        let entity = cx.entity().downgrade();
        dialog_scrolled(props, &self.scroll, body.into_any_element(), footer, move |window, cx| {
            entity.update(cx, |this, cx| this.close(window, cx)).ok();
        })
    }
}

impl AchievementsDialog {
    fn list(
        &mut self,
        entry: Option<&service::GameEntry>,
        set: Option<&AchievementSet>,
        hide_secrets: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let refreshing = entry.is_some_and(|e| e.refreshing);
        let mut body = div().flex().flex_col().gap(px(14.)).text_color(theme::text_primary());
        match set {
            Some(set) => {
                let query = self.search.read(cx).value().to_string();
                let sections = set.sections();
                self.pick = std::mem::replace(&mut self.pick, Pick::All).valid_in(&sections);
                body = body.child(self.header(set, &sections, refreshing, cx));
                let list = listed(set, &self.pick, self.filter, self.sort, &self.revealed, hide_secrets, &query);
                // In All, each achievement says which set it is in.
                let name_sets = !sections.is_empty() && self.pick == Pick::All;
                let mut rows = div().flex().flex_col();
                if list.is_empty() {
                    rows = rows.child(empty_state(Icon::FaSearch, "", tr!("No achievements match.")));
                }
                let list: Vec<(Achievement, Option<String>)> =
                    list.into_iter().map(|a| (a.clone(), name_sets.then(|| section_label(set.group_of(a))))).collect();
                for (a, set_name) in list {
                    rows = rows.child(self.row(&a, set_name, hide_secrets, cx));
                }
                body = body.child(rows);
            }
            None => match entry.and_then(|e| e.problem()).cloned() {
                Some((_, Problem::Unmatched { file, hash })) => body = body.child(self.picker(&file, hash.as_deref(), cx)),
                problem => {
                    let text = match problem {
                        Some((Source::RetroAchievements, Problem::NeedsAccount)) => {
                            tr!("Connect your RetroAchievements account in Settings → Achievements to see this game's achievements.")
                        }
                        _ if refreshing => tr!("Reading the achievements…"),
                        _ => tr!("No achievements to show yet."),
                    };
                    body = body.child(empty_state(Icon::Trophy, "", text).pt(px(110.)));
                }
            },
        }
        let pinned = entry.is_some_and(|e| e.game.retro_game_id.is_some()) && set.is_some_and(|s| s.source == Source::RetroAchievements);
        if pinned {
            let key = self.key.clone();
            body = body.child(
                div().flex().gap(px(8.)).text_size(px(12.)).text_color(theme::ink_a(0.5)).child(tr!("The game was picked by hand.")).child(
                    div().id("ach-unpin").cursor_pointer().text_color(theme::accent()).child(tr!("Match by the file again")).on_click(
                        cx.listener(move |_, _, _, cx| {
                            service::get(cx).update(cx, |s, cx| s.pin_retro_game(&key, None, cx));
                        }),
                    ),
                ),
            );
        }
        if let Some(set) = set.filter(|s| s.source == Source::Extension) {
            body = body.child(self.imported_footer(set, cx));
        }
        body
    }
}
