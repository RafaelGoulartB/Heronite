use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::console_theme::{MusicMode, MusicPlaylist};
use heronite_i18n::tr;
use heronite_media::music::{Failure, Player};

use super::{activity::Tone, CollectionView, Screen};
use crate::console::{list::Row, theme_rows::Host, themes};
use crate::icons::Icon;
use crate::pages::Page;

pub(in crate::collection) struct Playback {
    player: Player,
    playlist: Option<MusicPlaylist>,
    volume: u8,
    waiting_for_output: bool,
    _events: Task<()>,
}

impl CollectionView {
    pub(super) fn game_music_row(&self, key: &str) -> Row {
        themes::read(&self.app_paths, |p| {
            let playlist = p.music.games.get(key);
            Row::action("x:music", tr!("Game music")).icon(Icon::MusicNote).desc(crate::console::music_playlist::summary(playlist))
        })
    }

    pub(super) fn pick_game_music(&mut self, key: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let key = key.to_string();
        let current = themes::read(&self.app_paths, |p| p.music.games.get(&key).cloned().unwrap_or_default());
        let title = self
            .lib
            .as_ref()
            .and_then(|l| l.get(&key))
            .map(|g| format!("{} · {}", g.title, tr!("Game music")))
            .unwrap_or_else(|| tr!("Game music").into());
        self.open_playlist(title, current, window, cx, move |this, playlist, cx| {
            themes::update_music(&this.app_paths, |m| {
                if playlist == MusicPlaylist::default() {
                    m.games.remove(&key);
                } else {
                    m.games.insert(key.clone(), playlist);
                }
            });
            cx.notify();
        });
    }

    fn start_music(&mut self, cx: &mut Context<Self>) -> Option<Playback> {
        let (tx, mut rx) = unbounded();
        let player = Player::new(move |error| {
            let _ = tx.unbounded_send(error);
        })
        .map_err(|e| log::warn!("console music: {e}"))
        .ok()?;
        let events = cx.spawn(async move |this, cx| {
            while let Some(error) = rx.next().await {
                let title = match error {
                    Failure::Dependency => tr!("Music requires FFmpeg with audio output."),
                    Failure::Output => tr!("Could not play music through the audio output."),
                    Failure::File => tr!("Could not play the music file."),
                };
                if this
                    .update(cx, |this, cx| {
                        if error == Failure::Dependency {
                            if let Some(active) = &mut this.console.music {
                                active.waiting_for_output = true;
                            }
                        }
                        this.push_activity_toast(Icon::MusicNote, Tone::Failed, title.into(), None);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Some(Playback { player, playlist: None, volume: 0, waiting_for_output: false, _events: events })
    }

    pub(super) fn sync_console_music(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !window.is_window_active()
            || !self.playing.is_empty()
            || !self.preparing.is_empty()
            || !self.console.launch.cover_is_none()
            || self.console.captures.playing()
            || self.media_playing()
            || self.console_idle_shown()
            || self.boot_cover_active()
            || self.shots.view.is_some()
        {
            self.console.music = None;
            return;
        }
        // A failed dependency check leaves the selection idle. Start over when
        // the user installs/checks FFmpeg, rather than requiring a focus change.
        if self.console.music.as_ref().is_some_and(|p| p.waiting_for_output) && heronite_media::stream::sound_known() == Some(true) {
            self.console.music = None;
        }
        enum Update {
            Stop,
            Keep,
            Select(Option<MusicPlaylist>, u8),
        }
        let next = themes::read(&self.app_paths, |p| {
            let m = &p.music;
            if m.mode == MusicMode::Off || m.volume == 0 {
                return Update::Stop;
            }
            let focus = match &self.console.screen {
                _ if self.page != Page::Collection || m.mode == MusicMode::Global => None,
                Screen::Game(key) => Some(key),
                Screen::Tabs => self.console.music_focus.as_ref(),
            };
            // Resolve grouped games the same way as the Options menu without cloning a game on every frame.
            let key = focus.and_then(|key| self.copy_to_play(self.lib.as_ref()?, key)).map(|g| g.key.as_str());
            let playlist = m.playlist(key);
            match &self.console.music {
                Some(active) if active.waiting_for_output => Update::Keep,
                Some(active) if active.playlist.as_ref() == playlist && active.volume == m.volume => Update::Keep,
                None if playlist.is_none() => Update::Keep,
                _ => Update::Select(playlist.cloned(), m.volume),
            }
        });
        match next {
            Update::Stop => self.console.music = None,
            Update::Keep => {}
            Update::Select(playlist, volume) => {
                if self.console.music.is_none() {
                    self.console.music = self.start_music(cx);
                }
                if let Some(active) = &mut self.console.music {
                    active.player.select(playlist.as_ref(), volume);
                    active.playlist = playlist;
                    active.volume = volume;
                }
            }
        }
    }
}
