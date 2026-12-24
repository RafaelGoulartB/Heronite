use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_wine::{Job, JobKind, JobPhase, WineVersionInfo};

use super::{View, WineManagerPage};
use crate::icons::Icon;
use crate::pages::side_nav::{self, Dot, Mark};
use crate::pages::{icon_action, settings, status_pill, Page, PageEvent};
use crate::services::widgets::progress_bar;
use crate::theme;
use crate::ui::controls::{button_sm, button_sm_enabled, ButtonKind};

pub(super) fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024. && i < UNITS.len() - 1 {
        v /= 1024.;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{} {}", heronite_i18n::decimal(v, 1), UNITS[i])
    }
}

fn fmt_eta(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub(super) fn open_path(target: &str) {
    if let Err(err) = heronite_platform::shell::open(target) {
        log::warn!("opening {target}: {err}");
    }
}

/// Progress bar percentage under a row (Heroic's `--progress`); `None` = no job.
fn job_fraction(job: Option<&Job>) -> Option<f32> {
    match job.map(|j| &j.phase) {
        Some(JobPhase::Downloading { percentage, .. }) => Some(*percentage as f32),
        Some(JobPhase::Unzipping) | Some(JobPhase::Removing) => Some(100.),
        Some(JobPhase::Starting) => Some(0.),
        None => None,
    }
}

/// Text of the size column: the job's progress, or the size on disk / to download.
pub(super) fn size_text(job: Option<&Job>, r: &WineVersionInfo) -> SharedString {
    match job.map(|j| &j.phase) {
        Some(JobPhase::Downloading { percentage, speed, eta_secs, .. }) => {
            let (percent, speed) = (heronite_i18n::decimal(*percentage, 1), fmt_size(*speed as u64));
            match eta_secs {
                Some(eta) => tr!("{percent}%  \u{b7}  {speed}/s  \u{b7}  ETA {eta}", percent, speed, eta = fmt_eta(*eta)),
                None => tr!("{percent}%  \u{b7}  {speed}/s", percent, speed),
            }
            .into()
        }
        Some(JobPhase::Unzipping) => tr!("Unzipping...").into(),
        Some(JobPhase::Starting) => tr!("Starting...").into(),
        Some(JobPhase::Removing) => tr!("Removing...").into(),
        None => if r.installed() { fmt_size(r.disksize) } else { fmt_size(r.downsize.unwrap_or(0)) }.into(),
    }
}

/// Two letters that tell the source `kind` apart: "GE" for GE-Proton, "CA"
/// for Proton-CachyOS; others than the ones `taken` when its name has them.
fn letters(kind: &str, taken: &[String]) -> String {
    let plain = |w: &&str| !w.is_empty() && !w.eq_ignore_ascii_case("proton") && !w.eq_ignore_ascii_case("wine");
    let own = kind.split(['-', ' ', '_']).find(plain).unwrap_or(kind).to_uppercase();
    let mut chars = own.chars();
    let Some(first) = chars.next() else { return String::new() };
    let pairs = chars.map(|c| format!("{first}{c}"));
    pairs.clone().find(|p| !taken.contains(p)).or_else(|| pairs.clone().next()).unwrap_or_else(|| first.to_string())
}

/// The letters of the sources `kinds`, in their order.
fn letters_of<'a>(kinds: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for kind in kinds {
        out.push(letters(kind, &out));
    }
    out
}

const SHEET: &str = "page-wine_manager";

/// Where a build's row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// Among builds of every source: it says which one it comes from.
    Overview,
    /// In the list of its source, by date.
    Source,
}

impl WineManagerPage {
    pub(super) fn render_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let nav = self.render_nav(window, cx);
        self.arrive(window, cx);
        let (header, body) = match self.view {
            View::Overview => (self.render_overview_header(cx), self.render_overview(cx)),
            View::Prefixes => (self.render_prefixes_header(cx), self.render_prefixes(cx)),
            View::Source => (self.render_source_header(cx), self.render_source(cx)),
            View::AddSource => (Self::render_add_source_header(), self.render_add_source(window, cx)),
        };
        side_nav::sheet(SHEET, Some(nav), header, window, cx, body)
    }

    /// Another view or source is on screen, whatever led there: it starts at
    /// its top, without the search of the one before.
    fn arrive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = Some((self.view, self.source.clone()));
        if self.drawn == here {
            return;
        }
        // A capture may start with every version listed.
        if self.drawn.is_some() {
            self.show_all = false;
        }
        self.drawn = here;
        self.query.clear();
        let hint = if self.view == View::Prefixes { tr!("Search prefixes...") } else { tr!("Search versions...") };
        self.search.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(hint, window, cx);
        });
        self.scroll_to_top(cx);
    }

    pub(super) fn scroll_to_top(&self, cx: &mut App) {
        crate::ui::scroll_of(SHEET, cx).set_offset(Point::default());
    }

    /// The list: every installed build, the prefixes, then the sources the
    /// builds come from.
    fn render_nav(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let rail = side_nav::compact(window);
        let heading = side_nav::heading(Icon::WineBar, tr!("Wine Manager"), None);
        let prefixes = self.prefix_count().map(|n| trn!(n, "{n} prefix", "{n} prefixes")).unwrap_or_default();
        let mut items = vec![
            side_nav::item(rail, "wine-nav-all", Icon::Home, tr!("Overview"), self.installed_line(), None, self.view == View::Overview)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show(View::Overview);
                    cx.notify();
                }))
                .into_any_element(),
            side_nav::item(rail, "wine-nav-prefixes", Icon::Folder, tr!("Prefixes"), prefixes, None, self.view == View::Prefixes)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.select_prefixes(cx);
                    cx.notify();
                }))
                .into_any_element(),
        ];
        if !rail {
            items.push(side_nav::group(tr!("Sources"), Some(self.sources.len())).into_any_element());
        }
        let mut selected = match self.view {
            View::Overview => Some(0),
            View::Prefixes => Some(1),
            _ => None,
        };
        for (i, src) in self.sources.iter().enumerate() {
            let active = self.view == View::Source && src == &self.source;
            if active {
                selected = Some(items.len());
            }
            let (dot, line) = self.source_glance(src.kind());
            let src = src.clone();
            items.push(
                side_nav::item(
                    rail,
                    SharedString::from(format!("wine-nav-source-{i}")),
                    self.mark_of(src.kind()),
                    src.kind().to_owned(),
                    line,
                    dot,
                    active,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_source(src.clone());
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        let adding = self.view == View::AddSource;
        if adding {
            selected = Some(items.len());
        }
        items.push(
            side_nav::add_item(rail, "wine-nav-add", tr!("Add source"), tr!("From a GitHub repository"))
                .mt(px(4.))
                .when(adding, |d| d.bg(theme::accent_tint()))
                .on_click(cx.listener(|this, _, window, cx| this.open_add_source(window, cx)))
                .into_any_element(),
        );
        let defaults = side_nav::link(rail, "wine-nav-defaults", Icon::Tune, tr!("Game defaults"), "DXVK, VKD3D, NTSync\u{2026}").on_click(
            cx.listener(|_, _, _, cx| {
                settings::request_section(settings::Section::GameDefaults, cx);
                cx.emit(PageEvent::Navigate(Page::Settings));
            }),
        );
        side_nav::nav("wine-nav", heading, items, selected, Some(defaults.into_any_element()), window, cx)
    }

    /// What tells the source `kind` apart from the others of the list.
    pub(super) fn mark_of(&self, kind: &str) -> Mark {
        let all = letters_of(self.sources.iter().map(|s| s.kind()));
        // A source removed since: only its builds are left.
        let own = self.sources.iter().position(|s| s.kind() == kind).map(|i| all[i].clone());
        Mark::Letters(own.unwrap_or_else(|| letters(kind, &all)).into())
    }

    /// "3 builds \u{b7} 2.4 GB", of every source.
    pub(super) fn installed_line(&self) -> String {
        if !self.loaded {
            return String::new();
        }
        let installed = self.installed();
        match installed.len() {
            0 => tr!("Nothing installed").into(),
            n => format!("{} \u{b7} {}", trn!(n, "{n} build", "{n} builds"), fmt_size(installed.iter().map(|r| r.disksize).sum())),
        }
    }

    /// What the list says of the source `kind`: what it is doing, then what
    /// is installed from it.
    fn source_glance(&self, kind: &str) -> (Option<Dot>, String) {
        if !self.loaded {
            return (None, String::new());
        }
        let of = || self.releases.iter().filter(|r| r.kind == kind);
        if of().any(|r| self.job(&r.version).is_some_and(|j| j.kind != JobKind::Remove)) {
            return (Some(Dot::Busy), tr!("Installing").into());
        }
        let updates = of().filter(|r| r.installed() && r.has_update()).count();
        if updates > 0 {
            return (Some(Dot::Attention), trn!(updates, "{n} update", "{n} updates"));
        }
        match of().filter(|r| r.installed()).count() {
            0 => (None, tr!("Nothing installed").into()),
            n => (Some(Dot::On), crate::pages::store::installed_count(n)),
        }
    }

    /// A build: its name and state, a line on where it comes from and what
    /// uses it, what can be done with it, and under them the progress of its
    /// download or the question before removing it.
    pub(super) fn render_build(&self, r: &WineVersionInfo, place: Place, cx: &mut Context<Self>) -> AnyElement {
        let job = self.job(&r.version);
        let recommended = self.recommended(&r.kind).is_some_and(|b| b.version == r.version);
        let pick = recommended && !r.installed();
        let name = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(9.))
            .gap_y(px(4.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.))
                    .text_color(theme::text_primary())
                    .when(r.installed(), |d| d.font_weight(theme::W_BOLD))
                    .child(r.version.clone()),
            )
            .when(self.is_default(r), |d| d.child(status_pill(tr!("Default"), theme::accent())))
            .when(pick, |d| d.child(status_pill(tr!("Recommended"), theme::accent())))
            .when(r.installed() && place == Place::Source, |d| d.child(status_pill(tr!("Installed"), theme::success())))
            .when(r.has_update() && job.is_none(), |d| d.child(status_pill(tr!("Update available"), theme::warning())));
        let line = match &job {
            Some(_) => div().text_color(theme::readable(theme::accent())).child(size_text(job.as_ref(), r)),
            None => div().text_color(theme::text_muted()).child(self.build_line(r, place)),
        };
        let about = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(3.))
            .child(name)
            .child(line.text_size(px(12.5)).line_height(px(17.)))
            .when(pick, |d| d.child(div().text_size(px(12.5)).text_color(theme::text_dim()).child(self.recommended_note(r))));
        let row = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(54.))
            .py(px(10.))
            .when(place == Place::Overview, |d| d.child(side_nav::mark_box(self.mark_of(&r.kind), theme::text_muted())))
            .child(about)
            .child(self.build_actions(r, job.as_ref(), pick, cx));
        let confirming = self.confirm_remove.as_deref() == Some(r.version.as_str()) && job.is_none();
        div()
            .flex()
            .flex_col()
            .child(row)
            .children(job_fraction(job.as_ref()).map(|p| div().pb(px(12.)).child(progress_bar(Some(p), 4., theme::accent()))))
            .when(confirming, |d| d.child(self.removal_question(r, cx)))
            .into_any_element()
    }

    /// Where the build comes from (or when it came out), its size, and what
    /// runs on it.
    fn build_line(&self, r: &WineVersionInfo, place: Place) -> String {
        let mut parts = vec![match place {
            Place::Overview => r.kind.clone(),
            Place::Source => super::release_date(r),
        }];
        let size = size_text(None, r).to_string();
        parts.push(size);
        if r.installed() {
            parts.extend(self.users_of(r).map(|u| u.line()));
        }
        parts.retain(|p| !p.is_empty());
        parts.join(" \u{b7} ")
    }

    fn build_actions(&self, r: &WineVersionInfo, job: Option<&Job>, pick: bool, cx: &mut Context<Self>) -> Div {
        let actions = div().flex().flex_none().items_center().gap(px(6.));
        if let Some(job) = job {
            let version = r.version.clone();
            return actions.when(job.kind != JobKind::Remove, |d| {
                d.child(button_sm(row_id("cancel", r), ButtonKind::Glass, tr!("Cancel")).on_click(cx.listener(move |this, _, _, cx| {
                    this.manager.cancel(&version);
                    cx.notify();
                })))
            });
        }
        let install = |part: &str, kind: ButtonKind, label: &'static str, cx: &mut Context<Self>| {
            let info = r.clone();
            button_sm(row_id(part, r), kind, label).on_click(cx.listener(move |this, _, _, cx| {
                this.confirm_remove = None;
                this.manager.start_install(info.clone());
                cx.notify();
            }))
        };
        let notes = r.release_notes_link.clone();
        let notes = (!notes.is_empty()).then(|| {
            icon_action(row_id("notes", r), Icon::Description, true)
                .tooltip(crate::ui::tooltip(tr!("Release notes")))
                .on_click(move |_, _, _| open_path(&notes))
        });
        if !r.installed() {
            let kind = if pick { ButtonKind::Primary } else { ButtonKind::Glass };
            return actions.children(notes).child(install("install", kind, tr!("Install"), cx));
        }
        let folder = r.install_dir.clone().map(|dir| {
            icon_action(row_id("folder", r), Icon::FolderOpen, true)
                .tooltip(crate::ui::tooltip(tr!("Open folder")))
                .on_click(move |_, _, _| open_path(&dir))
        });
        let version = r.version.clone();
        let remove = icon_action(row_id("remove", r), Icon::DeleteOutline, true).tooltip(crate::ui::tooltip(tr!("Remove"))).on_click(
            cx.listener(move |this, _, _, cx| {
                this.retry_usage(cx);
                // Asked again: the question goes.
                this.confirm_remove = (this.confirm_remove.as_deref() != Some(version.as_str())).then(|| version.clone());
                cx.notify();
            }),
        );
        actions
            .when(r.has_update(), |d| d.child(install("update", ButtonKind::Primary, tr!("Update"), cx)))
            .children(notes)
            .children(folder)
            .child(remove)
    }

    /// Under a build: what removing it changes, before it does.
    fn removal_question(&self, r: &WineVersionInfo, cx: &mut Context<Self>) -> Div {
        let info = r.clone();
        let note = self.removal_note(r);
        let known = note.is_some();
        question(
            tr!("Remove {version}?", version = r.version),
            note.unwrap_or_else(|| self.unknown_note().into()),
            button_sm(row_id("no", r), ButtonKind::Glass, tr!("Keep it")).on_click(cx.listener(|this, _, _, cx| {
                this.confirm_remove = None;
                cx.notify();
            })),
            button_sm_enabled(row_id("yes", r), ButtonKind::Danger, tr!("Remove"), known).when(known, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.confirm_remove = None;
                    this.manager.start_remove(info.clone());
                    cx.notify();
                }))
            }),
        )
    }

    /// Under the recommended build: why it is the one to pick.
    fn recommended_note(&self, r: &WineVersionInfo) -> &'static str {
        match (r.version.ends_with("-latest"), self.auto_update_latest) {
            (true, true) => tr!("Follows the stable releases. Once installed, it updates by itself."),
            (true, false) => tr!("Follows the stable releases."),
            _ => tr!("The newest release."),
        }
    }
}

/// A question inside a card, under what it is about: `title`, what a yes
/// changes, then the way out and the way on.
pub(super) fn question(title: impl Into<SharedString>, note: impl Into<SharedString>, keep: impl IntoElement, go: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(16.))
        .gap_y(px(10.))
        .mb(px(12.))
        .px(px(14.))
        .py(px(11.))
        .rounded(px(theme::R_ITEM))
        .bg(theme::ink_a(0.07))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_grow(1.)
                .flex_basis(px(260.))
                .min_w_0()
                .gap(px(2.))
                .child(div().text_size(px(13.5)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(title.into()))
                .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_primary()).child(note.into())),
        )
        .child(div().flex().flex_none().items_center().gap(px(8.)).child(keep).child(go))
}

fn row_id(part: &str, r: &WineVersionInfo) -> SharedString {
    SharedString::from(format!("wine-{part}-{}", r.version))
}

#[cfg(test)]
mod tests {
    use super::letters_of;

    #[test]
    fn every_source_has_letters_of_its_own() {
        let kinds = ["GE-Proton", "Proton-CachyOS", "Proton-Sarek", "proton-salkim", "Proton", "X", "X"];
        assert_eq!(letters_of(kinds), ["GE", "CA", "SA", "SL", "PR", "X", "X"], "a name too short for two shares them");
    }
}
