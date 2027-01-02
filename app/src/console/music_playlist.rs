//! Playlist editor shared by the game options and console settings.
use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{MusicOrder, MusicPlaylist};
use heronite_i18n::tr;

use super::browser::{Browser, BrowserEvent, PickKind};
use super::kit::{self, u};
use super::layers::{self, HasLayer};
use super::list::{ListNav, Outcome, Row, Value};
use super::{hint, Btn, Hint, Layer, Pad, PadTarget};
use crate::icons::Icon;
use crate::theme;

pub fn summary(playlist: Option<&MusicPlaylist>) -> String {
    match playlist.filter(|p| !p.tracks.is_empty()) {
        None => tr!("Add tracks").into(),
        Some(p) => format!("{} · {}", p.tracks.len(), if p.order == MusicOrder::Random { tr!("Random") } else { tr!("Sequential") }),
    }
}

pub struct PlaylistChanged(pub MusicPlaylist);

pub struct PlaylistEditor {
    title: SharedString,
    playlist: MusicPlaylist,
    nav: ListNav,
    layer: Layer,
}

impl EventEmitter<PlaylistChanged> for PlaylistEditor {}

impl HasLayer for PlaylistEditor {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

impl PlaylistEditor {
    pub fn new(title: String, playlist: MusicPlaylist) -> Self {
        Self { title: title.into(), playlist, nav: ListNav::default(), layer: Layer::default() }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::choice(
            "order",
            tr!("Playback order"),
            vec![tr!("Sequential").into(), tr!("Random").into()],
            usize::from(self.playlist.order == MusicOrder::Random),
        )
        .compact()];
        for (i, path) in self.playlist.tracks.iter().enumerate() {
            let name = Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or(path);
            rows.push(Row::action(format!("track:{i}"), name.to_owned()).icon(Icon::MusicNote).action_icon(Icon::MoreHoriz));
        }
        rows.push(Row::action("add", tr!("Add tracks")).icon(Icon::Add));
        rows
    }

    fn changed(&self, cx: &mut Context<Self>) {
        cx.emit(PlaylistChanged(self.playlist.clone()));
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.playlist.tracks.last().and_then(|p| Path::new(p).parent()).map(Path::to_path_buf);
        let kind = PickKind::Files(heronite_media::music::EXTENSIONS.iter().map(|s| s.to_string()).collect());
        let browser = cx.new(|cx| Browser::new(tr!("Add tracks"), kind, start.as_deref(), cx));
        let sub = cx.subscribe_in(&browser, window, |this, _, ev: &BrowserEvent, _, cx| {
            this.layer.close();
            if let BrowserEvent::PickedMany(paths) = ev {
                let before = this.playlist.tracks.len();
                for path in paths.iter().filter(|p| heronite_media::music::supported(p)) {
                    let path = path.to_string_lossy().into_owned();
                    if !this.playlist.tracks.contains(&path) {
                        this.playlist.tracks.push(path);
                    }
                }
                if before != this.playlist.tracks.len() {
                    let rows = this.rows();
                    this.nav.focus_id(&rows, "add");
                    this.changed(cx);
                }
            }
            cx.notify();
        });
        self.layer.open(&browser, sub);
    }

    fn track_index(id: &str) -> Option<usize> {
        id.strip_prefix("track:")?.parse().ok()
    }

    fn track_options(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.playlist.tracks.get(i).cloned() else { return };
        let name = Path::new(&path).file_name().and_then(|s| s.to_str()).unwrap_or(&path).to_owned();
        let rows = vec![
            Row::action("earlier", tr!("Move earlier")).icon(Icon::ArrowUpward).enabled(i > 0),
            Row::action("later", tr!("Move later")).icon(Icon::ArrowDownward).enabled(i + 1 < self.playlist.tracks.len()),
            Row::action("remove", tr!("Remove")).icon(Icon::DeleteOutline).danger(),
        ];
        layers::open_sheet(&mut self.layer, name, Some(path), rows, window, cx, move |this: &mut Self, id, _, cx| {
            let len = this.playlist.tracks.len();
            if i >= len {
                return;
            }
            let next = match id {
                "earlier" if i > 0 => {
                    this.playlist.tracks.swap(i, i - 1);
                    i - 1
                }
                "later" if i + 1 < len => {
                    this.playlist.tracks.swap(i, i + 1);
                    i + 1
                }
                "remove" => {
                    this.playlist.tracks.remove(i);
                    i.min(this.playlist.tracks.len())
                }
                _ => return,
            };
            let focus = if next == this.playlist.tracks.len() { "add".to_owned() } else { format!("track:{next}") };
            let rows = this.rows();
            this.nav.focus_id(&rows, &focus);
            this.changed(cx);
        });
    }
}

impl PadTarget for PlaylistEditor {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let rows = self.rows();
        match self.nav.on_pad(pad, &rows) {
            Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "order" => {
                self.playlist.order = if index == 0 { MusicOrder::Sequential } else { MusicOrder::Random };
                self.changed(cx);
            }
            Outcome::Activate(id) if id.as_ref() == "add" => self.add(window, cx),
            Outcome::Activate(id) => {
                if let Some(i) = Self::track_index(&id) {
                    self.track_options(i, window, cx);
                }
            }
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        self.layer
            .hints(cx)
            .unwrap_or_else(|| vec![hint(Btn::A, tr!("Select")), hint(Btn::LeftRight, tr!("Change")), hint(Btn::B, tr!("Back"))])
    }
}

impl Render for PlaylistEditor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows();
        let list = self.nav.render("music-playlist", &rows, true);
        div()
            .absolute()
            .inset_0()
            .child(kit::scrim())
            .child(
                div().absolute().inset_0().flex().items_center().justify_center().child(kit::panel_in(
                    "music-playlist-panel",
                    div()
                        .w(u(640.))
                        .max_h(u(620.))
                        .flex()
                        .flex_col()
                        .gap(u(14.))
                        .p(u(26.))
                        .rounded(u(24.))
                        .bg(theme::console_sidebar())
                        .border_1()
                        .border_color(kit::ink(0.1))
                        .shadow(kit::shadow(0.5, 18., 48.))
                        .child(kit::title(self.title.clone(), 26.))
                        .child(list.min_h_0()),
                )),
            )
            .children(self.layer.view())
    }
}
