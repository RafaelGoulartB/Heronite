mod body;
mod kind;
mod side;

use std::collections::HashSet;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{AppPaths, DataPaths};
use heronite_i18n::tr;
use heronite_update::{History, ReleaseNotes, Version, REPO_PAGE};

use super::art_images::DialogImages;
use super::DialogEvent;
use crate::icons::Icon;
use crate::services::update::changelog::Changelog;
use crate::services::update::{self, Updater};
use crate::theme;
use crate::ui::controls::{button, icon_action_button, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps, PAD};
use body::Fold;

const WIDTH: f32 = 1080.;
const HEIGHT: f32 = 750.;
/// The dialog's own border, on both sides.
const BORDERS: f32 = 2.;
/// In a window under this height the notes take the room of the smaller things.
const SHORT: f32 = 560.;

/// "Browse extensions": the Collection opens their dialog in place of this one.
pub struct BrowseExtensions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Load {
    Reading,
    Done,
    /// The list may lack releases: GitHub did not answer.
    Failed,
}

/// The release on show, read once.
struct Shown {
    notes: ReleaseNotes,
    log: Changelog,
}

pub struct WhatsNewDialog {
    updater: Entity<Updater>,
    current: Version,
    /// The version that ran here before.
    from: Option<Version>,
    history: History,
    load: Load,
    /// GitHub may be asked. Not when it opened by itself and Heronite looks for nothing on its own, until the user asks.
    online: bool,
    /// The version picked, before its notes are here.
    wanted: Option<String>,
    shown: Option<Shown>,
    open: HashSet<Fold>,
    starred: bool,
    images: Entity<DialogImages>,
    scroll: ScrollHandle,
    list: ScrollHandle,
}

impl EventEmitter<DialogEvent> for WhatsNewDialog {}
impl EventEmitter<BrowseExtensions> for WhatsNewDialog {}

/// The version to open on: `wanted`, else the one running, else the newest before it.
fn pick<'a>(releases: &'a [ReleaseNotes], wanted: Option<&str>, current: &Version) -> Option<&'a ReleaseNotes> {
    let running = current.to_string();
    let named = |v: &str| releases.iter().find(|r| r.version == v);
    wanted
        .and_then(named)
        .or_else(|| named(&running))
        .or_else(|| releases.iter().find(|r| Version::parse(&r.version).is_some_and(|v| v < *current)))
        .or(releases.first())
}

impl WhatsNewDialog {
    /// `known`: the notes of the version that just arrived, shown while the others are read.
    pub fn new(
        updater: Entity<Updater>,
        known: Option<ReleaseNotes>,
        version: Option<String>,
        data_paths: &DataPaths,
        app: &AppPaths,
        cx: &mut Context<Self>,
    ) -> Self {
        let images = cx.new(|cx| DialogImages::for_paths(data_paths, app, cx));
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        let (current, from, online) = {
            let u = updater.read(cx);
            (u.current().clone(), u.updated_from(), known.is_none() || u.may_ask())
        };
        let mut this = Self {
            updater,
            current,
            from,
            history: History::default(),
            load: Load::Reading,
            online,
            wanted: version,
            shown: None,
            open: HashSet::new(),
            starred: false,
            images,
            scroll: ScrollHandle::new(),
            list: ScrollHandle::new(),
        };
        if known.is_some() {
            this.history.merge(known);
            this.show_picked(cx);
        }
        this.read(cx);
        this
    }

    /// "Try again".
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.online = true;
        self.read(cx);
        cx.notify();
    }

    /// Reads the notes of every release.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.load = Load::Reading;
        let job = self.updater.read(cx).history(self.online, cx);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                let (history, load) = match result {
                    Ok(h) => (h, Load::Done),
                    Err(h) => (h, Load::Failed),
                };
                this.load = load;
                this.history.merge(history.releases);
                this.show_picked(cx);
                this.reveal_selected();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn show_picked(&mut self, cx: &mut Context<Self>) {
        let Some(notes) = pick(&self.history.releases, self.wanted.as_deref(), &self.current) else { return };
        let before = self.shown.as_ref();
        if before.is_some_and(|s| s.notes == *notes) {
            return;
        }
        let same_version = before.is_some_and(|s| s.notes.version == notes.version);
        let log = Changelog::parse(&notes.notes);
        if notes.version == self.current.to_string() {
            self.updater.update(cx, |u, cx| u.whats_new_seen(cx));
        }
        self.shown = Some(Shown { notes: notes.clone(), log });
        if !same_version {
            self.open.clear();
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
    }

    fn select(&mut self, version: &str, cx: &mut Context<Self>) {
        self.wanted = Some(version.to_owned());
        self.show_picked(cx);
        cx.notify();
    }

    /// ↑ ↓: the next version in the list.
    pub fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = &ev.keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift {
            return false;
        }
        let step: isize = match ev.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            _ => return false,
        };
        let list = &self.history.releases;
        let at = self.shown.as_ref().and_then(|s| list.iter().position(|r| r.version == s.notes.version));
        if let Some(next) = at.and_then(|at| at.checked_add_signed(step)).and_then(|i| list.get(i)) {
            let version = next.version.clone();
            self.select(&version, cx);
            self.reveal_selected();
        }
        true
    }

    fn footer(&self, short: bool, cx: &mut Context<Self>) -> Div {
        let feedback = div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .when(!short, |d| {
                d.child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(tr!("Problem or suggestion?")))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    // The project takes issues through its forms only: the page to choose one.
                    .child(icon_action_button("whatsnew-issues", ButtonKind::Glass, Icon::Flag, tr!("Issues"), |_, _, _| {
                        update::open_page(&format!("{REPO_PAGE}/issues/new/choose"))
                    }))
                    .child(icon_action_button("whatsnew-discuss", ButtonKind::Glass, Icon::Notes, tr!("Discussions"), |_, _, _| {
                        update::open_page(&format!("{REPO_PAGE}/discussions"))
                    })),
            );
        let close = cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close));
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_end()
            .justify_between()
            .gap(px(12.))
            .child(feedback)
            .child(button("whatsnew-ok", ButtonKind::Primary, tr!("Got it")).flex_none().on_click(close))
    }
}

impl Render for WhatsNewDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.update(cx, |i, _| i.frame(window));
        let room = crate::ui::content_size(window);
        let (vw, vh) = (f32::from(room.width), f32::from(room.height));
        let (w, h) = (WIDTH.min(vw * 0.93), HEIGHT.min(vh * 0.92));
        let side_w = side::width(vw);
        let (title, lead) = match &self.shown {
            Some(s) => {
                let version = Version::parse(&s.notes.version);
                let title = match version {
                    Some(v) if v < self.current => tr!("What was new in {version}", version = s.notes.version),
                    Some(v) if v > self.current => tr!("What's new in {version}", version = s.notes.version),
                    _ => tr!("What's new").to_string(),
                };
                let date = heronite_data::text::format_timestamp(&s.notes.published_at, heronite_data::text::DateLocale::current());
                (title, if date.is_empty() { String::new() } else { tr!("Released {date}", date) })
            }
            None => (tr!("What's new").to_string(), String::new()),
        };
        let body = self.body(w - side_w - 2. * PAD - BORDERS, cx);
        let side = self.side(vw, vh, cx);
        let footer = self.footer(vh < SHORT, cx);
        let entity = cx.entity().downgrade();
        dialog_scrolled(
            DialogProps::new("whats-new", Icon::AutoAwesome, title, w).lead(lead).side(side, h),
            &self.scroll,
            // `HERONITE_DEBUG_DIALOG_SCROLL=<px>`: the body starts scrolled (captures).
            div().when_some(crate::env::parse::<f32>("HERONITE_DEBUG_DIALOG_SCROLL"), |d, y| d.mt(px(-y))).child(body).into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{pick, ReleaseNotes, Version};

    #[test]
    fn it_opens_on_the_version_asked_for_else_the_one_running() {
        let list: Vec<ReleaseNotes> = ["2.6.0", "2.5.0", "2.4.0"]
            .map(|v| ReleaseNotes { version: v.into(), published_at: String::new(), notes: String::new() })
            .to_vec();
        let of = |wanted, current| pick(&list, wanted, &Version::parse(current).unwrap()).map(|r| r.version.as_str());
        assert_eq!(of(Some("2.4.0"), "2.5.0"), Some("2.4.0"));
        assert_eq!(of(Some("9.0.0"), "2.5.0"), Some("2.5.0"));
        assert_eq!(of(None, "2.5.1"), Some("2.5.0"), "a build of its own: the release before it");
        assert_eq!(of(None, "1.0.0"), Some("2.6.0"));
        assert_eq!(pick(&[], None, &Version::parse("1.0.0").unwrap()), None);
    }
}
