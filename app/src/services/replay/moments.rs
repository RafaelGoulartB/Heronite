//! The recorder buffers a monitor. Only offer its last 30 seconds to an
//! achievement if that monitor has stayed on the same fullscreen game.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Weak;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui_kit::{App, AppContext, Task};
use heronite_data::replay_prefs::{Audio, Options};
use heronite_i18n::tr;
use heronite_media::capture::{replay_folder, ActiveGame};
use heronite_overlay::game_window::capture::Continuity;
use heronite_overlay::replay::{plan::buffer_seconds, State};

use super::{get, ReplayService, Saved, Saving, Status};
use crate::services::session::MomentGame;

const SECONDS: u32 = 30;
const POLL: Duration = Duration::from_millis(500);
const MAX_GAP: Duration = Duration::from_millis(1500);

fn audio_matches(audio: Audio, game_audio: Option<&str>) -> bool {
    audio != Audio::Game || game_audio.is_some_and(|a| a.starts_with("app:"))
}

#[derive(Clone)]
struct Buffer {
    recording: Weak<()>,
    monitor: String,
    pid: u32,
    /// Recheck the selected PipeWire streams if the runtime followed a
    /// different process after the recorder started.
    verify_audio: Option<String>,
}

impl Buffer {
    fn audio_for(&self, game: &MomentGame) -> bool {
        let Some(expected) = &self.verify_audio else { return true };
        let steam = if game.game.runner == "steam" {
            game.game.app_name.strip_prefix("steam_").or(game.game.steam_app_id.as_deref())
        } else {
            None
        };
        let streams = heronite_overlay::audio::game_stream_names(self.pid, steam);
        heronite_overlay::replay::plan::app_audio(&streams).as_ref() == Some(expected)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Limit {
    TooShort,
    GameAudio,
}

fn limit(options: &Options, audio_matches: bool) -> Option<Limit> {
    if buffer_seconds(options) < SECONDS {
        Some(Limit::TooShort)
    } else if !audio_matches {
        Some(Limit::GameAudio)
    } else {
        None
    }
}

impl ReplayService {
    /// A recording may still work for manual saves with the user's shorter
    /// length or the system audio fallback. Explain why Moments is waiting.
    pub(crate) fn moment_warning(&self) -> Option<&'static str> {
        let audio = self.running.as_ref().is_none_or(|r| audio_matches(self.prefs.options.audio, r.game_audio.as_deref()));
        Some(match limit(&self.prefs.options, audio)? {
            Limit::TooShort => tr!("Set the replay length to at least 30 seconds to save achievement moments."),
            Limit::GameAudio if self.running.as_ref().is_some_and(|r| r.seeking_audio) => {
                tr!("Waiting for the game’s own audio before saving achievement moments.")
            }
            Limit::GameAudio => tr!("Game audio is unavailable. Achievement replays are skipped with this audio setting."),
        })
    }

    fn moment_buffer(&self, key: &str) -> Option<Buffer> {
        let running = self.running.as_ref()?;
        let (owner, started_pid) = running.moment_target.as_ref()?;
        let pid = self.current_pid()?;
        let target = self.target.as_ref()?;
        if owner != key
            || self.current_key() != Some(key)
            || self.wanted().as_ref() != Some(target)
            || limit(target, audio_matches(target.audio, running.game_audio.as_deref())).is_some()
            || !matches!(self.status, Status::Recording { .. })
            || !matches!(running.recorder.state(), State::Recording { .. })
        {
            return None;
        }
        let verify_audio = if pid != *started_pid && target.audio == Audio::Game { running.game_audio.clone() } else { None };
        Some(Buffer {
            recording: std::sync::Arc::downgrade(&running.recording.as_ref()?.moments),
            monitor: running.monitor.clone(),
            pid,
            verify_audio,
        })
    }
}

#[derive(Default)]
struct Coverage {
    continuity: Option<Continuity>,
    span: Option<(Weak<()>, u32, Instant, Instant)>,
}

impl Coverage {
    fn observe(&mut self, buffer: &Buffer, output: Option<&str>, now: Instant) {
        if output != Some(&buffer.monitor) || buffer.recording.strong_count() == 0 {
            self.span = None;
            return;
        }
        let start = self.start(buffer, now).unwrap_or(now);
        self.span = Some((buffer.recording.clone(), buffer.pid, start, now));
    }

    fn start(&self, buffer: &Buffer, now: Instant) -> Option<Instant> {
        let (recording, pid, start, last) = self.span.as_ref()?;
        (*pid == buffer.pid && recording.ptr_eq(&buffer.recording) && now.duration_since(*last) <= MAX_GAP).then_some(*start)
    }

    fn ready(&self, buffer: &Buffer, now: Instant) -> Option<Duration> {
        let covered = now.duration_since(self.start(buffer, now)?);
        (covered.as_secs() >= u64::from(SECONDS)).then_some(covered)
    }
}

/// Owned by the live check. It never starts or reconfigures the recorder.
pub(crate) struct Watch {
    coverage: Rc<RefCell<Coverage>>,
    _task: Task<()>,
}

impl Watch {
    pub(crate) fn start(key: String, app: String, cx: &mut App) -> Option<Self> {
        let replay = get(cx)?;
        let coverage = Rc::new(RefCell::new(Coverage::default()));
        let observed = coverage.clone();
        let task = cx.spawn(async move |cx| loop {
            let sample = cx.update(|cx| {
                let buffer = replay.read(cx).moment_buffer(&key)?;
                let game = MomentGame::current(cx, &key, &app)?;
                (buffer.pid == game.pid).then_some((buffer, game))
            });
            if let Some((buffer, game)) = sample {
                let guard = observed.borrow().continuity.clone();
                let check = buffer.clone();
                let new_span = observed.borrow().start(&buffer, Instant::now()).is_none();
                let sample = cx
                    .background_spawn(async move {
                        let guard = guard.or_else(Continuity::start)?;
                        let window = game.foreground()?;
                        if !guard.unchanged(&window) || new_span && !check.audio_for(&game) {
                            return None;
                        }
                        Some((window.fullscreen_output?, guard))
                    })
                    .await;
                let mut covered = observed.borrow_mut();
                if let Some((output, guard)) = sample {
                    covered.continuity = Some(guard);
                    covered.observe(&buffer, Some(&output), Instant::now());
                } else {
                    *covered = Coverage::default();
                }
            } else {
                *observed.borrow_mut() = Coverage::default();
            }
            cx.background_executor().timer(POLL).await;
        });
        Some(Self { coverage, _task: task })
    }

    pub(crate) fn save(
        &self,
        key: &str,
        game: MomentGame,
        authorized: impl FnOnce() -> bool + Send + 'static,
        cx: &mut App,
    ) -> Option<Task<Result<Saved, String>>> {
        get(cx)?.update(cx, |s, cx| {
            let Some(buffer) = s.moment_buffer(key) else {
                log::debug!("achievements: no matching recorder, buffer or audio for {key}");
                return None;
            };
            if s.saving.busy() {
                log::debug!("achievements: already saving a replay for {key}");
                return None;
            }
            let covered = self.coverage.borrow().ready(&buffer, Instant::now());
            let Some(covered) = covered.filter(|_| buffer.pid == game.pid) else {
                log::debug!("achievements: no uninterrupted {SECONDS} s of fullscreen play for {key}");
                return None;
            };
            let guard = self.coverage.borrow().continuity.clone()?;
            let titles = s.track_titles();
            let request = s.request_save(
                Saving::Moment(None),
                move |recorder, root| {
                    let window = game
                        .foreground()
                        .filter(|w| w.fullscreen_output.as_ref() == Some(&buffer.monitor))
                        .ok_or("game lost focus before saving")?;
                    let request = guard.pending_replay(&window).ok_or("game interrupted before saving")?;
                    if buffer.recording.strong_count() == 0 || !authorized() {
                        return Err("game or recorder changed before saving".into());
                    }
                    let path = recorder.save_now(SECONDS)?;
                    // The recorder may have queued the request. The reply is
                    // the first point at which we know it took the snapshot.
                    let uninterrupted =
                        game.foreground().as_ref() == Some(&window) && request.unchanged(&window) && buffer.recording.strong_count() > 0;
                    let file = stage(path, &root.join(super::STAGING), uninterrupted)?;
                    Ok((file, game.game, root.to_owned()))
                },
                cx,
            );
            Some(cx.spawn(async move |_, _| {
                let result = match request.await {
                    Ok((file, game, root)) => publish(file, game, root, covered, titles).await,
                    Err(e) => Err(e),
                };
                Saved::complete(result, SECONDS)
            }))
        })
    }
}

/// A second save can reuse the recorder's name. Take ownership of the
/// staged MP4 before releasing the recorder, without copying its contents.
fn stage(path: PathBuf, staging: &Path, uninterrupted: bool) -> Result<PathBuf, String> {
    if path.parent() != Some(staging)
        || path.extension().and_then(|ext| ext.to_str()) != Some("mp4")
        || !path.symlink_metadata().is_ok_and(|m| m.is_file())
    {
        return Err("unexpected staged replay".into());
    }
    if !uninterrupted {
        std::fs::remove_file(&path).map_err(|e| format!("removing interrupted replay {}: {e}", path.display()))?;
        return Err("game or recorder changed while saving".into());
    }
    let staged = heronite_data::temps::unique_tmp_path(&path);
    std::fs::rename(&path, &staged).map_err(|e| e.to_string())?;
    Ok(staged)
}

/// The recorder is free. Use a dedicated thread because idle priority
/// would also slow unrelated work on a shared executor.
async fn publish(file: PathBuf, game: ActiveGame, root: PathBuf, covered: Duration, titles: Vec<String>) -> Result<PathBuf, String> {
    let (done, result) = oneshot::channel();
    std::thread::Builder::new()
        .name("moment-trim".into())
        .spawn(move || {
            heronite_data::proc::idle_priority();
            let saved = prepare(&file, &replay_folder(&game, &root), covered, &titles);
            let _ = done.send(saved);
        })
        .map_err(|e| e.to_string())?;
    result.await.map_err(|e| e.to_string())?
}

fn prepare(file: &Path, folder: &Path, covered: Duration, titles: &[String]) -> Result<PathBuf, String> {
    if let Err(e) = heronite_overlay::replay::trim::keep_last(file, SECONDS, covered, titles) {
        std::fs::remove_file(file).map_err(|why| format!("{e}, removing {}: {why}", file.display()))?;
        return Err(e);
    }
    super::move_into(file, folder, true)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn automatic_length_is_independent_of_manual_saves_and_never_grows_the_buffer() {
        let short = Options { seconds: 15, panel_margin: 10, ..Default::default() };
        assert_eq!(limit(&short, true), Some(Limit::TooShort));
        for seconds in [30, 60, 120, 300] {
            let opts = Options { seconds, panel_margin: 0, ..Default::default() };
            assert_eq!(limit(&opts, true), None);
            assert_eq!(limit(&opts, false), Some(Limit::GameAudio));
        }
    }

    #[test]
    fn game_audio_cannot_be_substituted_on_an_automatic_save() {
        for (audio, supported, streams, expected) in [
            (Audio::Off, false, false, true),
            (Audio::All, false, false, true),
            (Audio::Game, true, false, false),
            (Audio::Game, false, true, false),
            (Audio::Game, true, true, true),
        ] {
            let names = if streams { vec!["sky".into()] } else { vec![] };
            let (actual, _) = super::super::game_audio(audio, supported, &names);
            assert_eq!(audio_matches(audio, actual.as_deref()), expected);
        }
    }

    #[test]
    fn never_modify_a_file_outside_the_recorders_staging_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("manual.mp4");
        std::fs::write(&path, b"manual").unwrap();
        let staging = root.path().join(super::super::STAGING);
        assert!(stage(path.clone(), &staging, true).is_err());
        assert!(stage(path.clone(), &staging, false).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"manual");
    }

    #[test]
    fn a_focus_change_while_waiting_for_the_recorder_discards_the_file() {
        let root = tempfile::tempdir().unwrap();
        let name = root.path().join("Replay_test.mp4");
        std::fs::write(&name, b"interrupted").unwrap();
        assert!(stage(name, root.path(), false).is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_manual_save_can_reuse_the_name_even_if_the_moment_fails_validation() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("replays");
        let name = root.path().join("Replay_test.mp4");
        std::fs::write(&name, b"truncated").unwrap();
        let pending = stage(name.clone(), root.path(), true).unwrap();
        std::fs::write(&name, b"manual").unwrap();
        assert_eq!(std::fs::read(&pending).unwrap(), b"truncated");
        assert!(prepare(&pending, &folder, Duration::from_secs(60), &[]).is_err());
        assert!(!pending.exists());
        assert!(!folder.exists());
        assert_eq!(std::fs::read(name).unwrap(), b"manual");
    }

    #[test]
    fn cleanup_keeps_an_active_cut_and_removes_only_stale_replay_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let file = dir.join("Replay_test.mp4");
        let pending = heronite_data::temps::unique_tmp_path(&file);
        let cut = heronite_data::temps::unique_tmp_path(&pending);
        let old_cut = dir.join(".Replay_test.mp4.cut.mp4");
        let other = dir.join(".test.mp4.cut.mp4");
        let old = std::time::SystemTime::now() - super::super::STALE_AFTER - Duration::from_secs(1);
        for path in [&file, &pending, &cut, &old_cut, &other] {
            std::fs::File::create(path).unwrap();
        }
        super::super::clean_staging(dir);
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 5);
        for path in [&pending, &cut, &old_cut, &other] {
            std::fs::File::options().write(true).open(path).unwrap().set_modified(old).unwrap();
        }
        super::super::clean_staging(dir);
        assert!(file.exists() && other.exists());
        assert!(!pending.exists() && !cut.exists() && !old_cut.exists());
    }

    #[test]
    fn the_last_thirty_seconds_must_belong_to_this_game_and_this_buffer() {
        let recording = Arc::new(());
        let buffer = Buffer { recording: Arc::downgrade(&recording), monitor: "DP-1".into(), pid: 10, verify_audio: None };
        let now = Instant::now();
        let at = |n| now + Duration::from_secs(n);
        let mut seen = Coverage::default();
        for second in 0..=30 {
            seen.observe(&buffer, Some("DP-1"), at(second));
            assert_eq!(seen.ready(&buffer, at(second)), (second == 30).then_some(Duration::from_secs(30)));
        }
        let handed_over = Buffer { pid: 15, ..buffer.clone() };
        assert!(seen.ready(&handed_over, at(30)).is_none(), "the replacement process needs its own interval");
        let next = Arc::new(());
        let restarted = Buffer { recording: Arc::downgrade(&next), ..buffer.clone() };
        assert!(seen.ready(&restarted, at(30)).is_none());
        assert!(seen.ready(&buffer, at(32)).is_none(), "stale sample");
        seen.observe(&buffer, Some("DP-2"), at(31));
        assert!(seen.ready(&buffer, at(31)).is_none());
        seen.observe(&buffer, Some("DP-1"), at(32));
        seen.observe(&buffer, None, at(33));
        assert!(seen.span.is_none());
    }
}
