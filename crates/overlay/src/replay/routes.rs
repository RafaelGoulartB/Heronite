//! Pin custom tracks for the lifetime of a single recorder process.
//!
//! When a monitor disappears GSR can reconnect by name, and PipeWire may
//! silently satisfy that request with the default device. Opt out of fallback
//! on our streams only. Also check where they actually landed, including on
//! servers that ignore PipeWire properties. An observation of a changed route
//! invalidates the whole buffer, even if the device has since returned.
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use heronite_data::proc::Run;
use heronite_i18n::tr;
use serde_json::Value;

static NEXT: AtomicU64 = AtomicU64::new(1);

pub(super) struct Routes {
    tag: String,
    // Source indices may recur in multiple tracks.
    sources: Vec<u64>,
    streams: Mutex<Option<Vec<(u64, u64)>>>,
    lost: AtomicBool,
}

fn list(kind: &str) -> Option<Vec<Value>> {
    let mut cmd = Command::new("pactl");
    cmd.args(["-f", "json", "list", kind]);
    let out = Run::new().timeout(Duration::from_secs(2)).run(&mut cmd).ok()?;
    out.success().then(|| serde_json::from_str(&out.stdout_text()).ok()).flatten()
}

pub(super) fn unavailable() -> String {
    tr!("Replay paused. Waiting for the selected audio devices.").to_string()
}

impl Routes {
    pub(super) fn new(audio: &[String]) -> Result<Self, String> {
        let devices = list("sources").ok_or_else(unavailable)?;
        let mut sources = Vec::new();
        for source in audio.iter().flat_map(|track| track.split('|')) {
            let name = source.strip_prefix("device:").ok_or_else(unavailable)?;
            let device = devices.iter().find(|d| d["name"] == name).ok_or_else(unavailable)?;
            sources.push(device["index"].as_u64().ok_or_else(unavailable)?);
        }
        sources.sort_unstable();
        Ok(Self {
            tag: format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)),
            sources,
            streams: Mutex::default(),
            lost: AtomicBool::new(false),
        })
    }

    pub(super) fn properties(&self) -> String {
        format!("heronite.replay.id={} node.dont-fallback=true node.dont-reconnect=true", self.tag)
    }

    /// Distinguish a disconnect from a backend that never exposed our streams.
    pub(super) fn verified(&self) -> bool {
        self.streams.lock().unwrap().is_some()
    }

    pub(super) fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// Called on the recorder thread and on both sides of a save request.
    pub(super) fn intact(&self) -> bool {
        self.check(|| list("source-outputs"))
    }

    fn check(&self, mut read: impl FnMut() -> Option<Vec<Value>>) -> bool {
        if self.lost() {
            return false;
        }
        // Retry a failed query once. A valid snapshot showing a change
        // invalidates the buffer immediately, even if the route returns.
        if !read().or_else(read).is_some_and(|outputs| self.matches(&outputs)) {
            self.lost.store(true, Ordering::Release);
        }
        !self.lost()
    }

    fn matches(&self, outputs: &[Value]) -> bool {
        let mut streams = Vec::new();
        for o in outputs.iter().filter(|o| o["properties"]["heronite.replay.id"] == self.tag) {
            let (Some(source), Some(index)) = (o["source"].as_u64(), o["index"].as_u64()) else { return false };
            streams.push((source, index));
        }
        streams.sort_unstable();
        if streams.is_empty() || !streams.iter().map(|s| s.0).eq(self.sources.iter().copied()) {
            return false;
        }
        // GSR reopening a source between checks also starts a fresh buffer.
        let mut first = self.streams.lock().unwrap();
        if let Some(initial) = &*first {
            return *initial == streams;
        }
        *first = Some(streams);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failed_query_can_recover_but_a_wrong_route_is_final() {
        let routes = Routes { tag: "test".into(), sources: vec![4], streams: Mutex::default(), lost: AtomicBool::new(false) };
        let stream = |source| json!({"index":1,"source":source,"properties":{"heronite.replay.id":"test"}});
        let mut replies = [None, Some(vec![stream(4)]), Some(vec![stream(5)]), Some(vec![stream(4)])].into_iter();
        assert!(routes.check(|| replies.next().unwrap()));
        assert!(!routes.check(|| replies.next().unwrap()));
        assert!(!routes.check(|| replies.next().unwrap()));
        assert_eq!(replies.len(), 1);
    }

    #[test]
    fn every_stream_must_stay_on_its_source_even_if_reconnected_between_checks() {
        let routes = Routes { tag: "test".into(), sources: vec![4, 4, 7], streams: Mutex::default(), lost: AtomicBool::new(false) };
        let stream = |index, source| json!({"index":index,"source":source,"properties":{"heronite.replay.id":"test"}});
        let other = json!({"index":20,"source":7,"properties":{"heronite.replay.id":"other"}});
        let a = stream(1, 4);
        let b = stream(2, 4);
        let mic = stream(3, 7);
        assert!(routes.matches(&[a.clone(), b.clone(), mic.clone(), other.clone()]));
        assert!(routes.matches(&[mic.clone(), b.clone(), a.clone()]));
        assert!(!routes.matches(&[a.clone(), b.clone(), other]));
        assert!(!routes.matches(&[a.clone(), b.clone(), stream(3, 8)]));
        assert!(!routes.matches(&[a.clone(), b.clone(), stream(9, 7)]));
        assert!(!routes.matches(&[a, stream(2, 7), stream(3, 4)]));
    }
}
