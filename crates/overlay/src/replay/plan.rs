//! What a recording costs and the command line that starts it.

use std::ffi::OsString;
use std::path::PathBuf;

use heronite_data::audio_prefs::Track;
use heronite_data::replay_prefs::{Audio, Codec, Options, Quality, Storage};
use heronite_i18n::tr;

use super::info::Screen;

const KEYINT: u32 = 2;
/// Opus, per audio track.
pub const AUDIO_KBPS: u32 = 128;
const PROCESS_BYTES_NVENC: u64 = 120 * MB;
const PROCESS_BYTES_VULKAN_NVIDIA: u64 = 75 * MB;
const PROCESS_BYTES_OTHER: u64 = 40 * MB;
const PROCESS_BYTES_AUDIO: u64 = 15 * MB;
const VRAM_BASE_NVENC: u64 = 160 * MB;
const VRAM_BASE_OTHER: u64 = 40 * MB;
const MB: u64 = 1024 * 1024;

fn vram_base(codec: Codec, nvidia: bool, vulkan: bool) -> u64 {
    match (nvidia, vulkan, codec) {
        // Measured on RTX 5070 with Vulkan video + async_depth=1 (GSR 6.2).
        (true, true, Codec::H264) => 100 * MB,
        (true, true, Codec::Hevc) => 42 * MB,
        (true, true, Codec::Av1) => 48 * MB,
        (true, false, _) => VRAM_BASE_NVENC,
        (false, ..) => VRAM_BASE_OTHER,
    }
}

fn vram_per_megapixel(codec: Codec, nvidia: bool, vulkan: bool) -> u64 {
    match (nvidia, vulkan, codec) {
        (true, true, Codec::H264) => 15 * MB,
        (true, true, Codec::Hevc) => 12 * MB,
        (true, true, Codec::Av1) => 13 * MB,
        (true, false, Codec::H264) => 41 * MB,
        (true, false, Codec::Hevc) => 19 * MB,
        (true, false, Codec::Av1) => 27 * MB,
        (false, ..) => 18 * MB,
    }
}

fn bits_per_pixel(q: Quality) -> f64 {
    match q {
        Quality::Low => 0.05,
        Quality::Balanced => 0.08,
        Quality::High => 0.12,
    }
}

fn codec_factor(c: Codec) -> f64 {
    match c {
        Codec::H264 => 1.0,
        Codec::Hevc => 0.7,
        Codec::Av1 => 0.6,
    }
}

/// The video's size: the screen's, or scaled down (keeping its shape) to
/// fit the resolution chosen. Even sides, as the encoders want.
pub fn video_size(opts: &Options, width: u32, height: u32) -> (u32, u32) {
    let even = |n: f64| ((n / 2.).round() as u32 * 2).max(2);
    match opts.resolution.limit() {
        Some((lw, lh)) if width > lw || height > lh => {
            let scale = (f64::from(lw) / f64::from(width)).min(f64::from(lh) / f64::from(height));
            (even(f64::from(width) * scale), even(f64::from(height) * scale))
        }
        _ => (even(f64::from(width)), even(f64::from(height))),
    }
}

/// Video bitrate in kbit/s, for a video of `width` × `height`.
pub fn video_kbps(opts: &Options, codec: Codec, width: u32, height: u32) -> u32 {
    let bits = f64::from(width) * f64::from(height) * f64::from(opts.fps) * bits_per_pixel(opts.quality) * codec_factor(codec);
    let kbps = (bits / 1000. / 500.).round() as u32 * 500;
    kbps.clamp(2_000, 150_000)
}

/// Each mix is encoded once, regardless of how many sources feed it.
pub fn audio_tracks(opts: &Options) -> u32 {
    if opts.audio == Audio::Custom {
        return opts.tracks.len() as u32;
    }
    u32::from(opts.audio != Audio::Off) + u32::from(opts.microphone)
}

/// Seconds the buffer holds: the length saved and the panel's margin.
pub fn buffer_seconds(opts: &Options) -> u32 {
    opts.seconds + opts.panel_margin
}

/// How the video is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Encoding {
    pub codec: Codec,
    pub vulkan: bool,
}

/// The cost of the options on a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Estimate {
    pub width: u32,
    pub height: u32,
    pub video_kbps: u32,
    pub ram_bytes: u64,
    pub vram_bytes: u64,
    pub file_bytes: u64,
    pub disk_bytes_per_sec: u64,
}

/// `vendor` as `--info` says it (`nvidia` takes more memory for CUDA).
pub fn estimate(opts: &Options, encoding: Encoding, screen_w: u32, screen_h: u32, vendor: &str) -> Estimate {
    let (width, height) = video_size(opts, screen_w, screen_h);
    let video_kbps = video_kbps(opts, encoding.codec, width, height);
    let bytes_per_sec = u64::from(video_kbps + audio_tracks(opts) * AUDIO_KBPS) * 125;
    let in_ram = opts.storage == Storage::Ram;
    // Each packet is kept with a little bookkeeping, and CBR overshoots a bit.
    let buffer = if in_ram { u64::from(buffer_seconds(opts) + KEYINT) * bytes_per_sec * 21 / 20 } else { 0 };
    let nvidia = vendor.eq_ignore_ascii_case("nvidia");
    let process = match (nvidia, encoding.vulkan) {
        (true, false) => PROCESS_BYTES_NVENC,
        (true, true) => PROCESS_BYTES_VULKAN_NVIDIA,
        (false, _) => PROCESS_BYTES_OTHER,
    };
    let audio = if audio_tracks(opts) > 0 { PROCESS_BYTES_AUDIO } else { 0 };
    let base = vram_base(encoding.codec, nvidia, encoding.vulkan);
    let vram_bytes = base + vram_per_megapixel(encoding.codec, nvidia, encoding.vulkan) * u64::from(width) * u64::from(height) / 1_000_000;
    Estimate {
        width,
        height,
        video_kbps,
        ram_bytes: buffer + process + audio,
        vram_bytes,
        file_bytes: u64::from(opts.seconds) * bytes_per_sec,
        disk_bytes_per_sec: if in_ram { 0 } else { bytes_per_sec },
    }
}

/// One recording, ready to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub screen: Screen,
    pub fps: u32,
    pub encoding: Encoding,
    /// Whether `--info` reported NVIDIA as gpu-screen-recorder's GPU.
    pub nvidia_gpu: bool,
    pub video_kbps: u32,
    pub scale_to: Option<(u32, u32)>,
    pub buffer_seconds: u32,
    pub storage: Storage,
    pub(super) audio: AudioSources,
    pub out_dir: PathBuf,
    pub socket: PathBuf,
}

impl Plan {
    /// `game_audio` is the `-a` of the game's sound (`None` = nothing yet).
    pub fn new(
        opts: &Options,
        screen: Screen,
        encoding: Encoding,
        nvidia_gpu: bool,
        game_audio: Option<String>,
        out_dir: PathBuf,
        socket: PathBuf,
    ) -> Self {
        let (w, h) = video_size(opts, screen.width, screen.height);
        let scaled = w < screen.width || h < screen.height;
        Self {
            fps: opts.fps,
            encoding,
            nvidia_gpu,
            video_kbps: video_kbps(opts, encoding.codec, w, h),
            scale_to: scaled.then_some((w, h)),
            buffer_seconds: buffer_seconds(opts),
            storage: opts.storage,
            audio: AudioSources::new(opts, game_audio),
            out_dir,
            socket,
            screen,
        }
    }

    /// `-k`: `hevc`, or `hevc_vulkan` through Vulkan video.
    pub fn codec_arg(&self) -> String {
        let codec = self.encoding.codec.as_str();
        if self.encoding.vulkan {
            format!("{codec}_vulkan")
        } else {
            codec.to_string()
        }
    }

    /// The arguments of `gpu-screen-recorder`.
    pub fn args(&self, audio: &[String]) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
        let mut push = |k: &str, v: OsString| {
            a.push(k.into());
            a.push(v);
        };
        push("-w", self.screen.name.clone().into());
        push("-c", "mp4".into());
        push("-k", self.codec_arg().into());
        push("-bm", "cbr".into());
        push("-q", self.video_kbps.to_string().into());
        push("-f", self.fps.to_string().into());
        push("-fm", "vfr".into());
        push("-r", self.buffer_seconds.to_string().into());
        push("-replay-storage", self.storage.as_str().into());
        push("-encoder", "gpu".into());
        push("-cursor", "no".into());
        push("-v", "no".into());
        if self.encoding.vulkan {
            // Limits queued in-flight Vulkan Video frames to 1: saves ~17 MiB RAM
            // and ~4 MiB VRAM with identical visual quality and steady 60 FPS.
            push("-ffmpeg-video-opts", "async_depth=1".into());
        }
        if let Some((w, h)) = self.scale_to {
            push("-s", format!("{w}x{h}").into());
        }
        for source in audio {
            push("-a", source.into());
        }
        if !audio.is_empty() {
            push("-ac", "opus".into());
            push("-ab", AUDIO_KBPS.to_string().into());
        }
        push("-o", self.out_dir.clone().into_os_string());
        push("-ipc", self.socket.clone().into_os_string());
        a
    }
}

/// Custom mixes are resolved again before each start: a device can be
/// missing initially or return with a different monitor after hotplug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AudioSources {
    Simple(Vec<String>),
    Custom(Vec<Track>),
}

impl AudioSources {
    fn new(opts: &Options, game_audio: Option<String>) -> Self {
        let mut audio = Vec::new();
        match opts.audio {
            Audio::Game => audio.extend(game_audio),
            Audio::All => audio.push("default_output".into()),
            Audio::Off => {}
            Audio::Custom => return Self::Custom(opts.tracks.clone()),
        }
        if opts.microphone {
            audio.push("default_input".into());
        }
        Self::Simple(audio)
    }

    pub(super) fn resolve(&self, program: &super::Program) -> Result<Vec<String>, String> {
        match self {
            Self::Simple(audio) => Ok(audio.clone()),
            Self::Custom(tracks) => {
                let state = crate::audio::read(None, None).ok_or_else(|| tr!("The audio source was not found").to_string())?;
                custom_audio(tracks, &state, &program.audio_devices()?)
            }
        }
    }
}

fn custom_audio(tracks: &[Track], state: &crate::audio::AudioState, available: &[String]) -> Result<Vec<String>, String> {
    if tracks.is_empty() || tracks.iter().any(|t| t.sources.is_empty()) {
        return Err(tr!("Choose at least one source for each audio track.").into());
    }
    let mut audio = Vec::new();
    for track in tracks {
        let mut sources = Vec::new();
        for id in &track.sources {
            let device = state.device(id);
            let name = device.and_then(|d| if id.is_input() { Some(&d.name) } else { d.monitor.as_ref() });
            // GSR interprets separators inside even a single argv element.
            let Some(name) = name.filter(|n| !n.is_empty() && !n.contains(['|', ';', '\0', '\n', '\r']) && available.contains(n)) else {
                let label = device.map_or(id.name(), |d| d.description.as_str());
                return Err(tr!("Audio device unavailable: {device}", device = label));
            };
            let source = format!("device:{name}");
            if !sources.contains(&source) {
                sources.push(source);
            }
        }
        audio.push(sources.join("|"));
    }
    Ok(audio)
}

/// `-a` for the game's streams (`app:a|app:b`); `None` without any.
pub fn app_audio(names: &[String]) -> Option<String> {
    // `|` joins sources: a name holding one cannot be asked for.
    let list: Vec<String> = names.iter().filter(|n| !n.is_empty() && !n.contains('|')).map(|n| format!("app:{n}")).collect();
    (!list.is_empty()).then(|| list.join("|"))
}

#[cfg(test)]
mod tests {
    use heronite_data::replay_prefs::Resolution;

    use super::*;

    const H264: Encoding = Encoding { codec: Codec::H264, vulkan: false };

    fn native() -> Options {
        Options { resolution: Resolution::Native, ..Default::default() }
    }

    #[test]
    fn the_video_fits_the_chosen_resolution() {
        let mut p = native();
        assert_eq!(video_size(&p, 3440, 1440), (3440, 1440));
        p.resolution = Resolution::P1080;
        assert_eq!(video_size(&p, 3440, 1440), (1920, 804), "ultrawide keeps its shape");
        assert_eq!(video_size(&p, 2560, 1440), (1920, 1080));
        assert_eq!(video_size(&p, 1920, 1080), (1920, 1080), "never scaled up");
        assert_eq!(video_size(&p, 1280, 800), (1280, 800));
        assert_eq!(video_size(&Options::default(), 3840, 2160), (2560, 1440), "the default caps 4K at 1440p");
    }

    #[test]
    fn bitrate_follows_pixels_frames_and_quality() {
        let mut p = native();
        assert_eq!(video_kbps(&p, Codec::H264, 1920, 1080), 10_000);
        assert_eq!(video_kbps(&p, Codec::H264, 2560, 1440), 17_500);
        assert_eq!(video_kbps(&p, Codec::Hevc, 2560, 1440), 12_500);
        p.fps = 30;
        p.quality = Quality::Low;
        assert_eq!(video_kbps(&p, Codec::H264, 1280, 720), 2_000, "never below the floor");
    }

    #[test]
    fn memory_grows_with_the_length_and_the_margin() {
        let p = Options { panel_margin: 10, ..native() };
        let thirty = estimate(&p, H264, 2560, 1440, "nvidia");
        let long = estimate(&Options { seconds: 60, ..p.clone() }, H264, 2560, 1440, "nvidia");
        assert!(long.ram_bytes > thirty.ram_bytes);
        let buffer = 42 * (17_500 + 128) * 125 * 21 / 20;
        assert_eq!(thirty.ram_bytes, buffer + PROCESS_BYTES_NVENC + PROCESS_BYTES_AUDIO);
        assert_eq!(thirty.file_bytes, 30 * (17_500 + 128) * 125);
        assert_eq!(thirty.disk_bytes_per_sec, 0);
        assert_eq!(long.vram_bytes, thirty.vram_bytes, "the length is in RAM only");
        assert!(estimate(&p, H264, 2560, 1440, "amd").ram_bytes < thirty.ram_bytes);
        let no_margin = estimate(&Options { panel_margin: 0, ..p }, H264, 2560, 1440, "nvidia");
        assert_eq!(thirty.ram_bytes - no_margin.ram_bytes, 10 * (17_500 + 128) * 125 * 21 / 20);
        let hevc_vk = estimate(&Options::default(), Encoding { codec: Codec::Hevc, vulkan: true }, 3440, 1440, "nvidia");
        assert!(hevc_vk.vram_bytes < 90 * MB, "Vulkan HEVC uses ~74 MiB VRAM, got {}", hevc_vk.vram_bytes);
    }

    #[test]
    fn vulkan_plan_limits_async_depth_and_native_does_not() {
        let screen = Screen { name: "DP-1".into(), width: 3440, height: 1440 };
        let opts = Options::default();
        let vk = Plan::new(
            &opts,
            screen.clone(),
            Encoding { codec: Codec::Hevc, vulkan: true },
            true,
            None,
            PathBuf::from("/o"),
            PathBuf::from("/s"),
        );
        let vk_args: Vec<String> = vk.args(&[]).into_iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert!(vk_args.windows(2).any(|w| w == ["-ffmpeg-video-opts", "async_depth=1"]));

        let nv =
            Plan::new(&opts, screen, Encoding { codec: Codec::Hevc, vulkan: false }, true, None, PathBuf::from("/o"), PathBuf::from("/s"));
        let nv_args: Vec<String> = nv.args(&[]).into_iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert!(!nv_args.iter().any(|a| a == "-ffmpeg-video-opts"));
    }

    #[test]
    fn a_source_can_feed_two_different_tracks_but_never_twice_in_one_mix() {
        use crate::audio::{AudioState, Output};
        use heronite_data::audio_prefs::Device::{Input, Output as Sink};
        let device = |name: &str, monitor: Option<&str>| Output {
            name: name.into(),
            description: name.into(),
            level: None,
            monitor: monitor.map(str::to_owned),
        };
        let state = AudioState {
            outputs: vec![device("game", Some("game.monitor")), device("chat", Some("chat_record"))],
            inputs: vec![device("mic", None)],
            ..Default::default()
        };
        let game = Sink("game".into());
        let opts = Options {
            audio: Audio::Custom,
            microphone: true,
            tracks: vec![
                Track { name: "Voice".into(), sources: vec![game.clone(), Sink("chat".into()), Input("mic".into()), game.clone()] },
                Track { name: "Clean".into(), sources: vec![game] },
            ],
            ..native()
        };
        let devices = vec!["game.monitor".into(), "chat_record".into(), "mic".into()];
        assert_eq!(audio_tracks(&opts), 2);
        let args = custom_audio(&opts.tracks, &state, &devices).unwrap();
        assert_eq!(args, ["device:game.monitor|device:chat_record|device:mic", "device:game.monitor"]);
        let screen = Screen { name: "test".into(), width: 1280, height: 720 };
        let args = Plan::new(&opts, screen, H264, false, None, "dir".into(), "socket".into()).args(&args);
        assert_eq!(args.windows(2).filter(|a| a[0] == "-a").count(), 2);
        assert!(!args.iter().any(|a| a == "default_input" || a == "default_output"));
        assert!(custom_audio(&opts.tracks, &state, &devices[1..]).is_err());
        assert!(custom_audio(&opts.tracks, &AudioState::default(), &devices).is_err());
        assert!(custom_audio(&[], &state, &devices).is_err());
        assert!(custom_audio(&[Track::default()], &state, &devices).is_err());
        let bad = "game.monitor|default_input";
        let state = AudioState { outputs: vec![device("game", Some(bad))], ..Default::default() };
        assert!(custom_audio(&opts.tracks[1..], &state, &[bad.into()]).is_err());
    }
}
