//! The console player stays over the game and keeps the gallery's selection.
use super::*;
use crate::ui::video::{VideoEvent, VideoOptions, VideoPlayer};

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Playing,
    Paused,
    Ended,
    Failed,
}

pub(super) struct Player {
    path: PathBuf,
    video: Entity<VideoPlayer>,
    state: State,
    _events: Subscription,
}

impl Player {
    pub(super) fn hints(&self) -> Vec<Hint> {
        let action = match self.state {
            State::Playing => tr!("Pause"),
            State::Paused => tr!("Resume"),
            State::Ended => tr!("Play again"),
            State::Failed => tr!("Open externally"),
        };
        vec![hint(Btn::A, action), hint(Btn::B, tr!("Back"))]
    }

    pub(super) fn render(&self) -> AnyElement {
        let layer = div().size_full().relative().bg(black()).child(self.video.clone()).on_pads([Pad::A]);
        let symbol = match self.state {
            State::Playing => return layer.into_any_element(),
            State::Paused => Icon::PlayArrow,
            State::Ended => Icon::Replay,
            State::Failed => Icon::Videocam,
        };
        let overlay = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(u(15.))
            .bg(theme::black_a(0.4))
            .child(div().flex().items_center().justify_center().size(u(82.)).rounded_full().bg(theme::black_a(0.65)).child(icon(
                symbol,
                u(46.),
                white(),
            )))
            .when(self.state == State::Failed, |d| {
                d.child(div().text_size(u(18.)).text_color(white()).child(tr!("Could not play this replay. Check the file and FFmpeg.")))
            });
        layer.child(overlay).into_any_element()
    }
}

impl CollectionView {
    pub(super) fn play_capture(&mut self, path: PathBuf, start: f64, window: &Window, cx: &mut Context<Self>) {
        let size = crate::ui::content_size(window);
        let opts = VideoOptions {
            path: path.clone(),
            width: (f32::from(size.width) * window.scale_factor()) as u32,
            height: (f32::from(size.height) * window.scale_factor()) as u32,
            sound: true,
            volume: 1.,
            looped: false,
            fill: false,
        };
        let video = cx.new(|cx| VideoPlayer::at(opts, start, cx));
        let events = cx.subscribe(&video, |this, video, event: &VideoEvent, cx| {
            let Some(player) = this.console.captures.player.as_mut().filter(|p| p.video == video) else { return };
            player.state = match event {
                VideoEvent::Ended => State::Ended,
                VideoEvent::Failed(_) => State::Failed,
            };
            cx.notify();
        });
        self.console.captures.player = Some(Player { path, video, state: State::Playing, _events: events });
        cx.notify();
    }

    pub(super) fn player_pad(&mut self, pad: Pad, window: &Window, cx: &mut Context<Self>) {
        let Some(player) = &mut self.console.captures.player else { return };
        match (pad, player.state) {
            (Pad::B, _) => {
                player.video.update(cx, |p, _| p.stop());
                self.console.captures.player = None;
            }
            (Pad::A, State::Playing) => {
                player.video.update(cx, |p, _| p.stop());
                player.state = State::Paused;
            }
            (Pad::A, State::Failed) => {
                let path = player.path.clone();
                self.console.captures.player = None;
                self.open_replay(path, cx);
            }
            (Pad::A, _) => {
                let path = player.path.clone();
                let start = if player.state == State::Paused { player.video.read(cx).position() } else { 0. };
                self.play_capture(path, start, window, cx);
            }
            _ => {}
        }
    }
}
