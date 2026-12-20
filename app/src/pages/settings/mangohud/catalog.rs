//! What Settings → MangoHud offers: the HUD's rows by card, the presets and the colours.

use heronite_i18n::n_;

/// A switch of "What it shows" and the switches under it (shown while it is on).
pub(super) struct Item {
    pub key: &'static str,
    pub label: &'static str,
    pub note: Option<&'static str>,
    pub subs: &'static [(&'static str, &'static str)],
}

const fn item(key: &'static str, label: &'static str) -> Item {
    Item { key, label, note: None, subs: &[] }
}

const fn noted(key: &'static str, label: &'static str, note: &'static str) -> Item {
    Item { key, label, note: Some(note), subs: &[] }
}

/// A card of "What it shows".
pub(super) struct Card {
    pub title: &'static str,
    pub items: &'static [Item],
}

pub(super) const CARDS: &[Card] = &[
    Card {
        title: n_!("Frame rate"),
        items: &[
            Item {
                key: "fps",
                label: n_!("Frames per second"),
                note: Some(n_!("With the graphics API the game draws through")),
                subs: &[("frametime", n_!("Frame time beside it")), ("fps_color_change", n_!("Red when slow, green when smooth"))],
            },
            noted("fps_metrics", n_!("Average and 1% low"), n_!("The slowest frames show stutter better than the average")),
            Item { key: "frame_timing", label: n_!("Frame time graph"), note: None, subs: &[("histogram", n_!("As bars"))] },
            item("show_fps_limit", n_!("FPS limit in use")),
            item("frame_count", n_!("Frames drawn")),
            noted("present_mode", n_!("Present mode"), n_!("VSync, mailbox or immediate")),
        ],
    },
    Card {
        title: n_!("Graphics card"),
        items: &[
            Item {
                key: "gpu_stats",
                label: n_!("Load"),
                note: Some(n_!("How busy the graphics card is")),
                subs: &[
                    ("gpu_temp", n_!("Temperature")),
                    ("gpu_junction_temp", n_!("Hotspot temperature")),
                    ("gpu_core_clock", n_!("Clock speed")),
                    ("gpu_power", n_!("Power draw")),
                    ("gpu_fan", n_!("Fan speed")),
                    ("gpu_voltage", n_!("Voltage")),
                    ("gpu_load_change", n_!("Colour the load by how busy it is")),
                ],
            },
            Item {
                key: "vram",
                label: n_!("Video memory"),
                note: None,
                subs: &[("gpu_mem_temp", n_!("Memory temperature")), ("gpu_mem_clock", n_!("Memory clock"))],
            },
            noted("throttling_status", n_!("Throttling"), n_!("Why the card slows down (heat, power), when it does")),
            item("gpu_name", n_!("Card name")),
            item("vulkan_driver", n_!("Vulkan driver")),
        ],
    },
    Card {
        title: n_!("Processor"),
        items: &[
            Item {
                key: "cpu_stats",
                label: n_!("Load"),
                note: Some(n_!("How busy the processor is")),
                subs: &[
                    ("cpu_temp", n_!("Temperature")),
                    ("cpu_power", n_!("Power draw")),
                    ("cpu_mhz", n_!("Clock speed")),
                    ("cpu_load_change", n_!("Colour the load by how busy it is")),
                ],
            },
            Item { key: "core_load", label: n_!("Load of each core"), note: None, subs: &[("core_bars", n_!("As bars"))] },
        ],
    },
    Card {
        title: n_!("Memory and disk"),
        items: &[
            Item { key: "ram", label: "RAM", note: None, subs: &[("swap", n_!("Swap too"))] },
            noted("procmem", n_!("The game's own memory"), n_!("What the game takes, apart from the rest of the system")),
            item("io_read", n_!("Disk reads")),
            item("io_write", n_!("Disk writes")),
        ],
    },
    Card {
        title: n_!("Game and system"),
        items: &[
            noted("engine_version", n_!("Graphics API version"), n_!("DXVK, VKD3D-Proton, OpenGL or Vulkan, with its version")),
            item("wine", n_!("Wine or Proton version")),
            noted("winesync", n_!("Wine sync"), n_!("esync, fsync or NTSync")),
            noted("arch", n_!("32 or 64 bits"), n_!("Whether the game is a 32-bit or 64-bit program")),
            item("resolution", n_!("Resolution")),
            noted("display_server", n_!("Display server"), n_!("Wayland or X11")),
            item("gamemode", "GameMode"),
            item("vkbasalt", "vkBasalt"),
            noted("fsr", "FSR", n_!("gamescope's upscaling")),
            noted("hdr", "HDR", n_!("In gamescope")),
            noted("refresh_rate", n_!("Refresh rate"), n_!("In gamescope")),
            Item {
                key: "battery",
                label: n_!("Battery"),
                note: Some(n_!("Laptops and handhelds")),
                subs: &[("battery_time", n_!("Time left")), ("battery_watt", n_!("Power draw"))],
            },
            Item { key: "time", label: n_!("Clock"), note: None, subs: &[("time_no_label", n_!("Without its label"))] },
            item("version", n_!("MangoHud version")),
            item("exec_name", n_!("Program name")),
        ],
    },
];

/// A ready-made set of rows, the HUD's direction and what changes the rows.
pub(super) struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub rows: &'static [&'static str],
    pub details: &'static [&'static str],
    pub horizontal: bool,
    pub frametime: bool,
}

pub(super) const PRESETS: &[Preset] = &[
    Preset {
        id: "fps",
        label: n_!("Just the frame rate"),
        note: n_!("A small counter in a corner"),
        rows: &["fps"],
        details: &[],
        horizontal: false,
        frametime: false,
    },
    Preset {
        id: "essentials",
        label: n_!("Essentials"),
        note: n_!("Load and temperature, memory, FPS and its graph"),
        rows: &["gpu_stats", "cpu_stats", "vram", "ram", "fps", "frame_timing"],
        details: &["gpu_temp", "cpu_temp"],
        horizontal: false,
        frametime: true,
    },
    Preset {
        id: "bar",
        label: n_!("A bar across the top"),
        note: n_!("The essentials in one line"),
        rows: &["gpu_stats", "cpu_stats", "vram", "ram", "fps", "frame_timing"],
        details: &["gpu_temp", "cpu_temp"],
        horizontal: true,
        frametime: true,
    },
    Preset {
        id: "detailed",
        label: n_!("All the details"),
        note: n_!("Clocks, power, disk, the game's API and Wine"),
        rows: &[
            "gpu_stats",
            "cpu_stats",
            "core_load",
            "io_read",
            "io_write",
            "vram",
            "ram",
            "procmem",
            "throttling_status",
            "fps",
            "fps_metrics",
            "engine_version",
            "gpu_name",
            "vulkan_driver",
            "arch",
            "wine",
            "frame_timing",
            "gamemode",
            "resolution",
        ],
        details: &[
            "gpu_temp",
            "gpu_junction_temp",
            "gpu_core_clock",
            "gpu_power",
            "gpu_mem_clock",
            "cpu_temp",
            "cpu_power",
            "cpu_mhz",
            "swap",
        ],
        horizontal: false,
        frametime: true,
    },
];

/// `fps_metrics`'s value: the average and the 1% low.
pub(super) const FPS_METRICS: &str = "avg,0.01";

/// The colours of the Look tab, in the order they show.
pub(super) const COLOURS: &[(&str, &str)] = &[
    ("text_color", n_!("Text")),
    ("background_color", n_!("Background")),
    ("gpu_color", n_!("Graphics card")),
    ("cpu_color", n_!("Processor")),
    ("vram_color", n_!("Video memory")),
    ("ram_color", "RAM"),
    ("frametime_color", n_!("Frame time graph")),
    ("engine_color", n_!("Graphics API")),
    ("wine_color", "Wine"),
    ("io_color", n_!("Disk")),
    ("battery_color", n_!("Battery")),
];

/// MangoHud's positions with their names, in reading order.
pub(super) fn position_label(p: &str) -> &'static str {
    use heronite_i18n::tr;
    match p {
        "top-center" => tr!("Top centre"),
        "top-right" => tr!("Top right"),
        "middle-left" => tr!("Middle left"),
        "middle-right" => tr!("Middle right"),
        "bottom-left" => tr!("Bottom left"),
        "bottom-center" => tr!("Bottom centre"),
        "bottom-right" => tr!("Bottom right"),
        _ => tr!("Top left"),
    }
}
