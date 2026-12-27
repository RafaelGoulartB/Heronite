//! What gpu-screen-recorder can do on this PC, from `--info`: sections
//! (`section=<name>`) of `key|value` lines or bare words.

use heronite_data::replay_prefs::{Codec, Encoder};

/// The first version with the `-ipc` socket, which saves a chosen length and
/// says where the file went.
pub const MIN_VERSION: (u32, u32, u32) = (6, 0, 0);

/// A monitor it can record, in physical pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub version: Option<(u32, u32, u32)>,
    pub vendor: String,
    pub app_audio: bool,
    pub codecs: Vec<String>,
    pub screens: Vec<Screen>,
}

impl Info {
    pub fn parse(text: &str) -> Self {
        let mut info = Info::default();
        let mut section = "";
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if let Some(name) = line.strip_prefix("section=") {
                section = name;
                continue;
            }
            let (key, value) = line.split_once('|').unwrap_or((line, ""));
            match section {
                "system_info" => match key {
                    "gsr_version" => info.version = parse_version(value),
                    "supports_app_audio" => info.app_audio = value == "yes",
                    _ => {}
                },
                "gpu_info" if key == "vendor" => info.vendor = value.to_string(),
                "video_codecs" => info.codecs.push(key.to_string()),
                // Monitors only: not the region, the portal nor cameras (`/dev/video0`).
                "capture_options" => {
                    if let Some(screen) = parse_screen_line(key, value) {
                        info.screens.push(screen);
                    }
                }
                _ => {}
            }
        }
        info
    }

    /// Parses the output of `gpu-screen-recorder --list-monitors` (`DP-1|3440x1440`).
    pub fn parse_monitors(text: &str) -> Vec<Screen> {
        text.lines()
            .map(str::trim)
            .filter_map(|line| {
                let (key, value) = line.split_once('|')?;
                parse_screen_line(key, value)
            })
            .collect()
    }

    /// Whether this version can be driven (it has the `-ipc` socket).
    pub fn recent_enough(&self) -> bool {
        self.version.is_some_and(|v| v >= MIN_VERSION)
    }

    /// Whether the graphics card encodes `codec` (never the CPU: that would
    /// take time from the game).
    pub fn encodes(&self, codec: Codec) -> bool {
        self.codecs.iter().any(|c| c == codec.as_str())
    }

    /// `codec` when the card encodes it, else the first one it does.
    pub fn codec_for(&self, wanted: Codec) -> Option<Codec> {
        std::iter::once(wanted).chain(Codec::ALL.iter().copied()).find(|c| self.encodes(*c))
    }

    /// Whether the card also encodes `codec` through Vulkan video.
    pub fn encodes_vulkan(&self, codec: Codec) -> bool {
        self.codecs.iter().any(|c| c.strip_suffix("_vulkan") == Some(codec.as_str()))
    }

    pub fn is_nvidia(&self) -> bool {
        self.vendor.eq_ignore_ascii_case("nvidia")
    }

    /// Whether `encoder` records `codec` through Vulkan here: asked for, or
    /// `auto` on NVIDIA (no CUDA: about half the video memory and less RAM,
    /// measured on an RTX 5070), and offered by the card.
    pub fn uses_vulkan(&self, encoder: Encoder, codec: Codec) -> bool {
        let wanted = match encoder {
            Encoder::Vulkan => true,
            Encoder::Auto => self.is_nvidia(),
            Encoder::Native => false,
        };
        wanted && self.encodes_vulkan(codec)
    }

    pub fn version_text(&self) -> String {
        self.version.map(|(a, b, c)| format!("{a}.{b}.{c}")).unwrap_or_default()
    }
}

fn parse_screen_line(key: &str, value: &str) -> Option<Screen> {
    if key.is_empty() || key.starts_with('/') {
        return None;
    }
    let (w, h) = value.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))?;
    Some(Screen { name: key.to_string(), width: w, height: h })
}

fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim().split(['.', '-']).map(|p| p.parse::<u32>().ok());
    let major = parts.next()??;
    let minor = parts.next().flatten().unwrap_or(0);
    let patch = parts.next().flatten().unwrap_or(0);
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "section=system_info\ndisplay_server|wayland\nsupports_app_audio|yes\nis_steam_deck|no\ngsr_version|6.1.4\n\
section=gpu_info\nvendor|nvidia\ncard_path|/dev/dri/card1\nsection=video_codecs\nh264\nh264_software\nhevc\nav1_10bit\nhevc_vulkan\n\
section=image_formats\njpeg\nsection=containers\nmp4\nsection=capture_options\nDP-1|3440x1440\nHDMI-A-1|1920x1080\nregion\n\
/dev/video0|1280x720@10hz|yuyv\nportal\n";

    #[test]
    fn reads_the_sections() {
        let info = Info::parse(INFO);
        assert_eq!(info.version, Some((6, 1, 4)));
        assert!(info.recent_enough());
        assert!(info.app_audio);
        assert_eq!(info.vendor, "nvidia");
        assert_eq!(info.codecs, ["h264", "h264_software", "hevc", "av1_10bit", "hevc_vulkan"]);
        assert_eq!(
            info.screens,
            [Screen { name: "DP-1".into(), width: 3440, height: 1440 }, Screen { name: "HDMI-A-1".into(), width: 1920, height: 1080 }]
        );
        assert!(info.encodes(Codec::Hevc));
        assert!(!info.encodes(Codec::Av1), "only the 10-bit AV1 is there");
        assert_eq!(info.codec_for(Codec::Av1), Some(Codec::H264));
        assert_eq!(info.version_text(), "6.1.4");
        assert_eq!(
            Info::parse_monitors("DP-1|3440x1440\nHDMI-A-1|1920x1080\n/dev/video0|640x480\n"),
            [Screen { name: "DP-1".into(), width: 3440, height: 1440 }, Screen { name: "HDMI-A-1".into(), width: 1920, height: 1080 }]
        );
    }
}
