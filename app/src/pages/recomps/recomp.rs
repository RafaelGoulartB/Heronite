//! One recomp: what it is, what it needs, its builds, and what can be done with it.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::text::{format_timestamp, DateLocale};
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_recomp::import::launcher_name;
use heronite_recomp::{console_name, Build, Installed, Os, Recomp, Source};

use super::browse::poster;
use super::render::activity;
use super::{Open, RecompsPage};
use crate::icons::Icon;
use crate::pages::side_nav::{self, Opens};
use crate::pages::{icon_action, status_pill, tag_pill, Page, PageEvent};
use crate::services::recomps::{wine, JobState};
use crate::services::widgets::{busy_bar, progress_bar};
use crate::theme;
use crate::ui::controls::{button_sm, caption, card, card_box, error_box_with, icon_action_button, icon_button_sm, row, ButtonKind};
use crate::ui::dropdown::{menu_item, menu_panel, menu_separator};
use crate::ui::fields::{meta_text, paragraph};
use crate::ui::{chip, icon, open_external};

/// The wide picture is about three times as wide as it is tall.
const HERO_RATIO: f32 = 1920. / 620.;
/// The longest text shown whole; its page has the rest.
const MOST_TEXT: usize = 1400;

/// "Windows" is run by Wine on Linux: said where a build is offered.
pub(super) fn build_name(b: &Build) -> String {
    match b.os {
        Os::Windows if Os::THIS != Os::Windows => tr!("Windows, through Wine or Proton").to_string(),
        os => os.name().to_string(),
    }
}

/// `text` cut at a word when it is longer than [`MOST_TEXT`].
fn shortened(text: &str) -> String {
    match text.char_indices().nth(MOST_TEXT) {
        None => text.to_string(),
        Some((end, _)) => {
            let cut = &text[..end];
            format!("{}\u{2026}", cut.rsplit_once(char::is_whitespace).map_or(cut, |(cut, _)| cut).trim_end())
        }
    }
}

fn date(seconds: i64) -> Option<String> {
    let at = chrono::DateTime::from_timestamp(seconds, 0).filter(|_| seconds > 0)?;
    Some(format_timestamp(&at.to_rfc3339(), DateLocale::current())).filter(|d| !d.is_empty())
}

/// What the page of a recomp is there for: a little larger than the buttons around it.
fn main_button(
    id: &'static str,
    ic: Icon,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let run = move |ev: &ClickEvent, window: &mut Window, cx: &mut App| {
        if enabled {
            on_click(ev, window, cx);
        }
    };
    let b = icon_action_button(id, ButtonKind::Primary, ic, label, run).min_w(px(104.)).text_size(px(14.));
    b.when(!enabled, |b| b.opacity(0.45).cursor_not_allowed())
}

impl RecompsPage {
    /// The build that Install downloads: the first that runs here.
    pub(super) fn best_build(r: &Recomp) -> Option<&Build> {
        r.builds_here(wine()).next()
    }

    pub(super) fn render_recomp_header(&self, r: &Recomp, cx: &mut Context<Self>) -> Div {
        let svc = self.svc.read(cx);
        let installed = svc.installed_of(r).cloned();
        let update = installed.as_ref().is_some_and(|i| svc.update_of(&i.app_name).is_some());
        let running = svc.job_of(r).is_some_and(|j| j.running());
        let mut tags = vec![tag_pill(console_name(&r.console)).into_any_element()];
        tags.extend(match &installed {
            Some(i) if i.broken => Some(status_pill(tr!("Files not found"), theme::danger_text()).into_any_element()),
            Some(_) if update => Some(status_pill(tr!("Update available"), theme::warning()).into_any_element()),
            Some(_) => Some(status_pill(tr!("Installed"), theme::success()).into_any_element()),
            None => None,
        });
        if r.ended {
            tags.push(tag_pill(tr!("No longer developed")).into_any_element());
        }
        let lead = match r.developer.is_empty() || r.game.is_empty() {
            true => r.game.clone(),
            false => tr!("{game}, by {developer}", game = r.game, developer = r.developer),
        };
        let actions = div().flex().items_center().gap(px(8.));
        let actions = if running {
            let r = r.clone();
            actions.child(
                button_sm("recomp-cancel", ButtonKind::Glass, tr!("Cancel"))
                    .on_click(cx.listener(move |this, _, _, cx| this.svc.update(cx, |s, _| s.cancel(&r)))),
            )
        } else {
            match &installed {
                Some(i) => self.installed_actions(actions, i, update, cx),
                None => actions.children(Self::best_build(r).cloned().map(|build| {
                    let r = r.clone();
                    let install = cx.listener(move |this, _: &ClickEvent, _, cx| this.install(&r, &build, cx));
                    main_button("recomp-install", Icon::Download, tr!("Install"), true, install)
                })),
            }
        };
        side_nav::header(Page::Recomps.icon(), r.name.clone(), tags, lead, Some(actions.into_any_element()))
    }

    /// Play, Update and the menu of one that is installed.
    fn installed_actions(&self, actions: Div, i: &Installed, update: bool, cx: &mut Context<Self>) -> Div {
        let (game, app) = (i.game_key(), i.app_name.clone());
        let play = main_button(
            "recomp-play",
            Icon::PlayArrow,
            tr!("Play"),
            !i.broken,
            cx.listener(move |_, _, _, cx| cx.emit(PageEvent::Play(game.clone()))),
        );
        let update = update.then(|| {
            let run = cx.listener(move |this, _: &ClickEvent, _, cx| this.update(&app, cx));
            icon_action_button("recomp-update", ButtonKind::Glass, Icon::Update, tr!("Update"), run)
        });
        let more = icon_action("recomp-more", Icon::MoreHoriz, true).on_click(cx.listener(|this, _, _, cx| this.toggle(Open::More, cx)));
        let menu = (self.open == Some(Open::More)).then(|| {
            let (folder, game, gone) = (i.folder.clone(), i.game_key(), i.game_key());
            let panel = menu_panel(230.)
                .child(menu_item("recomp-menu-show", false).child(tr!("Show in the Collection")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.open = None;
                        cx.emit(PageEvent::ShowGame(game.clone()));
                    },
                )))
                .child(menu_item("recomp-menu-folder", false).child(tr!("Open install folder")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.open = None;
                        open_external(&folder.to_string_lossy());
                        cx.notify();
                    },
                )))
                .child(menu_separator())
                .child(menu_item("recomp-menu-remove", false).text_color(theme::danger_text()).child(tr!("Uninstall\u{2026}")).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.open = None;
                        cx.emit(PageEvent::Uninstall(gone.clone()));
                    }),
                ));
            let page = cx.entity().downgrade();
            let close = move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                page.update(cx, |this, cx| {
                    this.open = None;
                    cx.notify();
                })
                .ok();
            };
            side_nav::popover("recomp-menu", panel, Opens::Under, close)
        });
        actions.children(update).child(play).child(div().relative().child(more).children(menu))
    }

    pub(super) fn render_recomp(&mut self, r: &Recomp, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let width = side_nav::content_width(window);
        let back = self.render_back(cx);
        let job = self.render_job(r, cx);
        let picture = self.render_pictures(r, width, window.scale_factor());
        let needs = self.render_needs(r, cx);
        let builds = self.render_builds(r, cx);
        let about = (!r.about.is_empty()).then(|| {
            let lines = shortened(&r.about);
            let lines = lines.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| paragraph(l.to_string())).collect::<Vec<_>>();
            card_box().py(px(14.)).gap(px(8.)).children(lines)
        });
        div()
            .flex()
            .flex_col()
            .child(back)
            .children(job)
            .child(picture)
            .child(needs)
            .children(about.map(|about| div().child(caption(tr!("About"))).child(about)))
            .child(self.render_details(r, cx))
            .children(builds)
    }

    /// The wide picture, with the cover over it where there is room.
    fn render_pictures(&mut self, r: &Recomp, width: f32, scale: f32) -> Div {
        let height = (width / HERO_RATIO).round().clamp(150., 300.);
        let wide = if r.hero.is_empty() { &r.cover } else { &r.hero };
        let chain: Vec<ImageRef> = (!wide.is_empty()).then(|| ImageRef::Url(wide.clone())).into_iter().collect();
        // Asked for at a few widths only, so resizing the window loads little.
        let asked = (width / 250.).ceil() * 250.;
        let hero = self.covers.get_art(&format!("hero-{wide}"), &chain, asked, asked / HERO_RATIO, scale);
        let cover_w = ((height - 32.) / 1.5).round();
        let cover = (width >= 560. && !r.hero.is_empty())
            .then(|| poster(self.covers.get(Some(&r.cover), 180., 270., scale), &r.name, cover_w).absolute().left(px(16.)).top(px(16.)));
        let radius = px(theme::r_card());
        div()
            .relative()
            .w_full()
            .h(px(height))
            .mt(px(4.))
            .rounded(radius)
            .overflow_hidden()
            .bg(theme::ink_a(0.06))
            .children(hero.map(|src| img(src).size_full().object_fit(ObjectFit::Cover).rounded(radius)))
            .children(cover.map(|c| c.shadow_lg()))
    }

    /// How its download goes, or why it failed.
    fn render_job(&self, r: &Recomp, cx: &mut Context<Self>) -> Option<Div> {
        let job = self.svc.read(cx).job_of(r)?.clone();
        if let JobState::Failed(why) = &job.state {
            let title = match job.updates {
                true => tr!("Could not update {name}.", name = r.name),
                false => tr!("Could not install {name}.", name = r.name),
            };
            let (again, closed) = (r.clone(), r.clone());
            let build = job.build.clone();
            let retry = button_sm("recomp-retry", ButtonKind::Glass, tr!("Try again"))
                .on_click(cx.listener(move |this, _, _, cx| this.install(&again, &build, cx)));
            let close = button_sm("recomp-dismiss", ButtonKind::Ghost, tr!("Dismiss"))
                .on_click(cx.listener(move |this, _, _, cx| this.svc.update(cx, |s, cx| s.dismiss(&closed, cx))));
            let buttons = div().flex().justify_end().gap(px(8.)).mt(px(8.)).child(close).child(retry);
            return Some(div().my(px(10.)).child(error_box_with(title, Some(why.clone()))).child(buttons));
        }
        let bar = match job.fraction() {
            Some(f) => progress_bar(Some(f * 100.), 6., theme::accent()).into_any_element(),
            None => busy_bar("recomp-busy", 6.),
        };
        let what = div()
            .flex()
            .justify_between()
            .gap(px(12.))
            .text_size(px(13.))
            .child(div().truncate().child(activity(&job)))
            .child(div().flex_none().text_color(theme::text_muted()).child(job.build.version.clone()));
        Some(card_box().my(px(10.)).py(px(14.)).gap(px(10.)).child(what).child(bar))
    }

    /// The player's own copy of the game: said before the download, and where it goes after it.
    fn render_needs(&self, r: &Recomp, cx: &mut Context<Self>) -> Div {
        let installed = self.svc.read(cx).installed_of(r).cloned();
        let title = match r.game.is_empty() {
            true => tr!("It needs your own copy of the game").to_string(),
            false => tr!("It needs your own copy of {game}", game = r.game),
        };
        let help = match &installed {
            None => tr!("No game files are downloaded. The first time you play, it asks for your copy or says where to put it."),
            Some(_) => tr!("The first time you play, it asks for your copy or says where to put it: most often in its folder."),
        };
        let open = installed.map(|i| {
            button_sm("recomp-folder", ButtonKind::Glass, tr!("Open folder"))
                .on_click(move |_, _, _| open_external(&i.folder.to_string_lossy()))
        });
        let text = div()
            .flex()
            .flex_col()
            .flex_grow(1.)
            .flex_basis(px(260.))
            .min_w_0()
            .gap(px(3.))
            .child(div().text_size(px(14.)).font_weight(theme::W_500).child(title))
            .child(meta_text(help));
        card_box()
            .mt(px(14.))
            .py(px(13.))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(14.))
            .child(icon(Icon::InfoOutlined, px(20.), theme::accent()))
            .child(text)
            .children(open)
    }

    fn render_details(&self, r: &Recomp, cx: &App) -> Div {
        let mut rows: Vec<AnyElement> = vec![];
        if let Some(by) = self.svc.read(cx).installed_of(r).and_then(|i| i.kept_by()) {
            let note = tr!("It can go on updating it. The first time you update it here, Heronite takes its folder over.");
            rows.push(row(tr!("Installed with"), Some(note), meta_text(launcher_name(by.launcher))).into_any_element());
        }
        if !r.features.is_empty() {
            let chips = div().flex().flex_wrap().justify_end().gap(px(6.)).children(r.features.iter().take(10).map(|f| chip(f.clone())));
            rows.push(row(tr!("What it adds"), None, chips).into_any_element());
        }
        let version = Self::best_build(r).or(r.builds.first()).map(|b| b.version.clone());
        let newest = [version, date(r.released)].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ");
        if !newest.is_empty() {
            rows.push(row(tr!("Newest version"), None, meta_text(newest)).into_any_element());
        }
        let mut links = div().flex().flex_wrap().justify_end().gap(px(8.));
        let pages = r.pages.iter().map(|(source, url)| (source.name(), url.clone()));
        for (i, (name, url)) in std::iter::once((tr!("Project"), r.repo.clone())).chain(pages).enumerate() {
            links = links.child(icon_button_sm(
                SharedString::from(format!("recomp-page-{i}")),
                ButtonKind::Glass,
                Icon::OpenInNew,
                name,
                true,
                move |_, _, _| open_external(&url),
            ));
        }
        rows.push(row(tr!("Web pages"), None, links).into_any_element());
        div().child(caption(tr!("Details"))).child(card(rows))
    }

    /// The builds there are to choose from, when there is a choice, or why there is none.
    fn render_builds(&self, r: &Recomp, cx: &mut Context<Self>) -> Option<Div> {
        let builds: Vec<Build> = r.builds_here(wine()).cloned().collect();
        if builds.is_empty() {
            let text = tr!("The catalogues have no file Heronite can install on this computer: there is only an installer or a package, or its checks are not done yet. Its web pages have what there is.");
            return Some(div().child(caption(tr!("Downloads"))).child(card_box().py(px(13.)).child(meta_text(text))));
        }
        let svc = self.svc.read(cx);
        let installed = svc.installed_of(r).cloned();
        let busy = svc.job_of(r).is_some_and(|j| j.running());
        if builds.len() < 2 {
            return None;
        }
        let rows = builds.into_iter().enumerate().map(|(i, build)| {
            let used = installed.as_ref().is_some_and(|x| x.from.source == build.source && x.os == build.os);
            let from = tr!("{version}, from {catalogue}", version = build.version, catalogue = build.source.name());
            let control = if used {
                status_pill(tr!("Installed"), theme::success()).into_any_element()
            } else {
                let label = if installed.is_some() { tr!("Use this one") } else { tr!("Install") };
                let (r, b) = (r.clone(), build.clone());
                let install = cx.listener(move |this, _: &ClickEvent, _, cx| this.install(&r, &b, cx));
                let id = SharedString::from(format!("recomp-build-{i}"));
                icon_button_sm(id, ButtonKind::Glass, Icon::Download, label, !busy, install).into_any_element()
            };
            row(build_name(&build), Some(&from), control).into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();
        Some(div().child(caption(tr!("Downloads"))).child(card(rows)).child(self.render_checks()))
    }

    fn render_checks(&self) -> Div {
        let text = tr!("Every file comes from the project's own releases. Heronite checks it against its checksum when one is published.");
        div().mt(px(8.)).mx(px(6.)).child(meta_text(text))
    }

    pub(super) fn render_gone_header(&self, i: &Installed, cx: &mut Context<Self>) -> Div {
        let actions = self.installed_actions(div().flex().items_center().gap(px(8.)), i, false, cx);
        let tag = match i.broken {
            true => status_pill(tr!("Files not found"), theme::danger_text()),
            false => status_pill(tr!("Installed"), theme::success()),
        };
        side_nav::header(
            Page::Recomps.icon(),
            i.name.clone(),
            [tag.into_any_element()],
            i.version.clone(),
            Some(actions.into_any_element()),
        )
    }

    /// An installed recomp the list does not have.
    pub(super) fn render_gone(&self, i: &Installed, cx: &App) -> Div {
        let svc = self.svc.read(cx);
        let unread = |source: Source| svc.problems().iter().any(|(s, _)| *s == source);
        let text = match svc.catalog() {
            None => return div(),
            Some(_) if unread(i.from.source) => tr!("Its catalogue could not be read, so new versions of it are not known."),
            Some(_) => tr!("Its catalogue no longer lists it. It keeps working, but Heronite finds no new versions of it."),
        };
        div().child(card_box().mt(px(12.)).py(px(13.)).child(meta_text(text)))
    }
}

#[cfg(test)]
mod tests {
    use super::{date, shortened, MOST_TEXT};

    #[test]
    fn a_long_text_is_cut_at_a_word() {
        assert_eq!(shortened("A port."), "A port.");
        let long = "zelda é ".repeat(400);
        let cut = shortened(&long);
        assert!(cut.chars().count() <= MOST_TEXT + 1 && (cut.ends_with("zelda\u{2026}") || cut.ends_with("é\u{2026}")), "{cut}");
    }

    #[test]
    fn an_unknown_date_is_not_1970() {
        assert_eq!(date(0), None);
        assert!(date(1_797_638_400).unwrap().contains("2026"));
    }
}
