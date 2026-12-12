//! The focused game's description in the interface language
//! ([`localized_steam_id`]): when the Steam store's text in that language is
//! not cached yet, it is asked for the game the selection stays on, at most
//! one request every [`MIN_GAP`], and the Focus panel is built again with it.
//!
//! Nothing is asked in bulk: switching the language asks for the focused game
//! only, and the others as they are looked at. A text once cached stays
//! (`MetadataService::steam_details` keeps it 30 days, and the Focus reads it
//! however old), and a game Steam has no page for is not asked again for 30
//! minutes. The stored metadata never changes, so going back to a language
//! asks for nothing.

use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_data::focus::{localized_steam_id, steam_language};

use super::CollectionView;
use crate::dialogs::metadata_wizard::{hub, HubGlobal};

/// Browsing the list with the keys asks only for the game the selection stays on.
const ASK_DELAY: Duration = Duration::from_millis(400);
/// The Steam store answers about 200 requests in 5 minutes: one every 3 s
/// takes at most half of that, leaving the rest to the metadata job.
const MIN_GAP: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct LocalTexts {
    /// The focused game's Steam app id and Steam language, when the Focus
    /// would show that text.
    wanted: Option<(String, &'static str)>,
    /// When the last request went out.
    last: Option<Instant>,
}

/// How long to wait before asking: [`ASK_DELAY`], or until [`MIN_GAP`] has
/// passed since the request at `last`.
fn wait_before_asking(last: Option<Instant>, now: Instant) -> Duration {
    last.map_or(Duration::ZERO, |t| (t + MIN_GAP).saturating_duration_since(now)).max(ASK_DELAY)
}

impl CollectionView {
    /// Every frame: asks for the focused game's store text in the interface
    /// language when the Focus would show it and it is not cached.
    pub(super) fn sync_local_texts(&mut self, cx: &mut Context<Self>) {
        let language = heronite_i18n::current().code();
        let wanted = self.lib.as_ref().zip(self.selected.as_ref()).and_then(|(lib, key)| {
            let id = localized_steam_id(lib.get(key)?, language, &lib.settings.metadata)?;
            Some((id.to_owned(), steam_language(language)))
        });
        if self.local_texts.wanted == wanted {
            return;
        }
        self.local_texts.wanted = wanted.clone();
        let Some(target) = wanted else { return };
        if self.data_paths.steam_details(&target.0, target.1).exists() || !cx.has_global::<HubGlobal>() {
            return;
        }
        let service = hub(cx).read(cx).service.clone();
        let mut wait = wait_before_asking(self.local_texts.last, Instant::now());
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(wait).await;
                // Another game (or language) since: that one asks for itself.
                // A request that went out meanwhile pushes this one back.
                let next = this.update(cx, |this, _| {
                    let texts = &mut this.local_texts;
                    if texts.wanted.as_ref() != Some(&target) {
                        return None;
                    }
                    let now = Instant::now();
                    let left = texts.last.map_or(Duration::ZERO, |t| (t + MIN_GAP).saturating_duration_since(now));
                    if left.is_zero() {
                        texts.last = Some(now);
                    }
                    Some(left)
                });
                match next {
                    Ok(Some(left)) if left.is_zero() => break,
                    Ok(Some(left)) => wait = left,
                    _ => return,
                }
            }
            let id = target.0.clone();
            let found = cx.background_spawn(async move { service.steam_details(&id, Some(language)).is_some() }).await;
            this.update(cx, |this, cx| {
                if found && this.local_texts.wanted.as_ref() == Some(&target) {
                    this.refresh_focus();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{wait_before_asking, ASK_DELAY, MIN_GAP};

    #[test]
    fn requests_wait_for_the_selection_and_stay_apart() {
        let now = Instant::now();
        assert_eq!(wait_before_asking(None, now), ASK_DELAY);
        assert_eq!(wait_before_asking(Some(now), now), MIN_GAP);
        assert_eq!(wait_before_asking(Some(now - Duration::from_millis(2000)), now), Duration::from_millis(1000));
        assert_eq!(wait_before_asking(Some(now - Duration::from_secs(10)), now), ASK_DELAY);
    }
}
