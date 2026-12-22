use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::frame_gen::Method;
use heronite_launch::gpu::detect::{Card, Machine, ProtonFeatures};
use heronite_launch::gpu::{self, DlssPreset, Gpu, Preference, Vendor, Vsync};
use serde_json::{json, Value};

use super::folds::DLSS;
use super::layout::Setting;
use super::parts::{field_help, help};
use super::SettingsPanel;
use crate::ui::controls::with_sub_rows;
use crate::ui::fields::SelectOption;

static MACHINE: OnceLock<Arc<Machine>> = OnceLock::new();

pub(super) type Pick = Rc<dyn Fn(&mut SettingsPanel, usize, &mut Context<SettingsPanel>)>;

/// One row about the graphics card.
pub(super) enum GpuRow {
    Toggle {
        key: &'static str,
        label: &'static str,
        desc: String,
        enabled: bool,
        tip: Option<String>,
    },
    Choice {
        id: &'static str,
        label: &'static str,
        desc: String,
        options: Vec<(String, Option<String>)>,
        selected: usize,
        enabled: bool,
        pick: Pick,
    },
    Info {
        id: &'static str,
        label: String,
        value: String,
    },
}

impl SettingsPanel {
    /// Looks at the cards (once per run) and at the game's Proton.
    pub(super) fn load_gpu(&mut self, cx: &mut Context<Self>) {
        self.load_proton_features(cx);
        if let Some(m) = MACHINE.get() {
            self.machine = Some(m.clone());
            return;
        }
        // Debug captures only keep the first frames: look in place there.
        if crate::env::flag("HERONITE_DEBUG_DIALOG") {
            self.machine = Some(MACHINE.get_or_init(|| Arc::new(Machine::detect(&heronite_launch::SystemProbe))).clone());
            return;
        }
        cx.spawn(async move |this, cx| {
            let m = cx.background_spawn(async move { Machine::detect(&heronite_launch::SystemProbe) }).await;
            let m = MACHINE.get_or_init(|| Arc::new(m)).clone();
            this.update(cx, |this, cx| {
                this.machine = Some(m);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// What the game's Proton offers (Windows games run here; Steam's own
    /// Proton is not read).
    pub(super) fn load_proton_features(&mut self, cx: &mut Context<Self>) {
        if !self.is_game() || self.is_steam() || self.native() {
            return;
        }
        let w = self.wine_version();
        if w.kind != "proton" {
            self.proton_features = Some((w.bin, ProtonFeatures::default()));
            return;
        }
        if self.proton_features.as_ref().is_some_and(|(bin, _)| *bin == w.bin) {
            return;
        }
        let bin = w.bin.clone();
        cx.spawn(async move |this, cx| {
            let read = bin.clone();
            let f = cx.background_spawn(async move { gpu::detect::proton_features(&read, &heronite_launch::SystemProbe) }).await;
            this.update(cx, |this, cx| {
                this.proton_features = Some((bin, f));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn gpu_settings(&self) -> Gpu {
        Gpu::from_map(&self.settings)
    }

    /// Whether Smooth Motion is on where it applies: its row shows
    /// (Linux, a card that may be NVIDIA's) and a launch passes it on.
    pub(super) fn smooth_motion_on(&self) -> bool {
        let g = self.gpu_settings();
        let Some(m) = self.machine.as_deref().filter(|_| g.smooth_motion && !super::logic::windows_gpu()) else { return false };
        gpu_target(m, &g).is_none_or(|c| c.vendor_id == gpu::NVIDIA)
    }

    fn gpu_windows(&self) -> bool {
        !self.native()
    }

    fn gpu_proton(&self) -> Option<ProtonFeatures> {
        if self.is_steam() || !self.is_game() {
            return None;
        }
        self.proton_features.as_ref().filter(|(bin, _)| *bin == self.wine_version().bin).map(|(_, f)| *f)
    }

    /// The rows of `setting` for the card that draws the game, its
    /// sub-settings after it; none when it does not apply. `disabled`: a Steam
    /// game whose launch options cannot change now.
    pub(super) fn gpu_rows(&self, setting: Setting, disabled: bool) -> Vec<GpuRow> {
        let Some(m) = self.machine.clone() else {
            let looking =
                || GpuRow::Info { id: "gpu-looking", label: tr!("Looking for graphics cards\u{2026}").into(), value: String::new() };
            return (setting == Setting::GpuDevice).then(looking).into_iter().collect();
        };
        let g = self.gpu_settings();
        if super::logic::windows_gpu() {
            return (setting == Setting::GpuDevice).then(|| gpu_preference_row(&m, &g, disabled)).into_iter().collect();
        }
        // No card found: every option shows, as every one applies.
        let target = gpu_target(&m, &g);
        let vendor = target.map(|c| c.vendor_id);
        let nvidia = vendor.is_none_or(|v| v == gpu::NVIDIA);
        let mesa = vendor.is_none_or(|v| v != gpu::NVIDIA);
        let windows = self.gpu_windows();
        match setting {
            Setting::GpuDevice => vec![self.gpu_device_row(&m, &g, disabled)],
            Setting::GpuVendor if windows => vec![gpu_vendor_row(&g, disabled)],
            Setting::GpuVram if windows => vec![gpu_vram_row(&g, disabled)],
            Setting::Vsync => vec![gpu_vsync_row(&g, disabled)],
            Setting::SmoothMotion if nvidia => vec![self.gpu_smooth_motion_row(target, &m, &g, disabled)],
            Setting::Reflex if nvidia && windows => vec![self.gpu_reflex_row(&g, disabled)],
            Setting::ShaderCache if nvidia => vec![GpuRow::Toggle {
                key: gpu::KEY_SHADER_CACHE,
                label: tr!("Bigger shader cache"),
                desc: tr!("10 GB that is never trimmed: big games stop compiling shaders again").into(),
                enabled: !disabled,
                tip: None,
            }],
            Setting::AntiLag if mesa => vec![GpuRow::Toggle {
                key: gpu::KEY_ANTI_LAG,
                label: tr!("Anti-Lag"),
                desc: if m.anti_lag {
                    tr!("Less input lag, from Mesa's Anti-Lag layer").into()
                } else {
                    tr!("Needs a Mesa with its Anti-Lag layer").into()
                },
                enabled: !disabled && (m.anti_lag || g.anti_lag),
                tip: None,
            }],
            Setting::ThreadedGl if mesa => vec![GpuRow::Toggle {
                key: gpu::KEY_GLTHREAD,
                label: tr!("Threaded OpenGL"),
                desc: tr!("Faster OpenGL games, like Minecraft and older Source games").into(),
                enabled: !disabled,
                tip: None,
            }],
            Setting::Dlss | Setting::Fsr4 | Setting::Xess if windows => self.gpu_upscaler_rows(setting, vendor, &g, disabled),
            _ => Vec::new(),
        }
    }

    fn gpu_device_row(&self, m: &Machine, g: &Gpu, disabled: bool) -> GpuRow {
        let kind = |integrated: Option<bool>| match integrated {
            Some(true) => Some(tr!("integrated").to_string()),
            Some(false) => Some(tr!("dedicated").to_string()),
            None => None,
        };
        if m.cards.len() < 2 && g.device.is_empty() && !g.dedicated {
            let value = m.cards.first().map(|c| c.name.clone()).unwrap_or_else(|| tr!("None found").into());
            return GpuRow::Info { id: "gpu-card", label: tr!("Graphics card").into(), value };
        }
        let mut options: Vec<(String, Option<String>)> = vec![(tr!("The system's choice").into(), m.cards.first().map(|c| c.name.clone()))];
        // Heroic's switch is kept while it is the setting.
        let dedicated = g.dedicated && g.device.is_empty();
        if dedicated {
            options.push((tr!("The dedicated GPU").into(), Some("NVIDIA PRIME".into())));
        }
        let cards: Vec<String> = m.cards.iter().map(|c| c.slot.clone()).collect();
        options.extend(m.cards.iter().map(|c| (c.name.clone(), kind(c.integrated))));
        let missing = !g.device.is_empty() && m.card(&g.device).is_none();
        if missing {
            options.push((tr!("Card at {slot}", slot = g.device.as_str()), Some(tr!("not connected").into())));
        }
        let selected = if missing {
            options.len() - 1
        } else if let Some(i) = cards.iter().position(|s| *s == g.device) {
            i + 1 + usize::from(dedicated)
        } else {
            usize::from(dedicated)
        };
        let desc = if missing {
            tr!("This card is not in the computer now: the game gets the system's choice.")
        } else {
            tr!("For laptops and computers with two cards. The options below are the picked card's.")
        };
        GpuRow::Choice {
            id: "gpu-device",
            label: tr!("Draws the game"),
            desc: desc.into(),
            options,
            selected,
            enabled: !disabled,
            pick: Rc::new(move |this, i, cx| {
                let first_card = 1 + usize::from(dedicated);
                let (device, prime) = match i {
                    0 => (String::new(), false),
                    1 if dedicated => (String::new(), true),
                    i if i >= first_card && i - first_card < cards.len() => (cards[i - first_card].clone(), false),
                    _ => return,
                };
                this.set_all(vec![(gpu::KEY_DEVICE, json!(device)), (gpu::KEY_PRIME, Value::Bool(prime))], cx);
            }),
        }
    }

    fn gpu_smooth_motion_row(&self, card: Option<&Card>, m: &Machine, g: &Gpu, disabled: bool) -> GpuRow {
        let blocked = self.smooth_motion_blocked();
        let desc = if !m.smooth_motion {
            tr!("Needs NVIDIA driver 575 or newer")
        } else if card.and_then(|c| c.smooth_motion_capable()) == Some(false) {
            tr!("Needs a GeForce RTX 40 series card or newer")
        } else if g.smooth_motion && self.fg_method() != Method::Off {
            tr!("Frame generation is on too: use one of them")
        } else {
            tr!("The driver generates frames between the game's: about twice the FPS. Vulkan and DirectX games")
        };
        GpuRow::Toggle {
            key: gpu::KEY_SMOOTH_MOTION,
            label: tr!("Smooth Motion"),
            desc: desc.into(),
            enabled: !disabled && blocked.is_none() && (m.smooth_motion || g.smooth_motion),
            tip: blocked,
        }
    }

    fn gpu_reflex_row(&self, g: &Gpu, disabled: bool) -> GpuRow {
        let has = self.gpu_proton().is_none_or(|f| f.reflex);
        GpuRow::Toggle {
            key: gpu::KEY_REFLEX,
            label: tr!("Reflex in Vulkan games"),
            desc: if has {
                tr!("Less input lag in Vulkan games with Reflex. DirectX games have it already").into()
            } else {
                tr!("Needs GE-Proton or Proton-CachyOS").into()
            },
            enabled: !disabled && (has || g.reflex),
            tip: None,
        }
    }

    fn gpu_upscaler_rows(&self, setting: Setting, vendor: Option<u16>, g: &Gpu, disabled: bool) -> Vec<GpuRow> {
        let proton = self.gpu_proton();
        let has = proton.is_none_or(|f| f.upgrades);
        let enabled = |on: bool| !disabled && (has || on);
        let needs = tr!("Needs GE-Proton or Proton-CachyOS");
        let desc = |text: &str| if has { text.to_string() } else { needs.to_string() };
        let mut v = Vec::new();
        if setting == Setting::Dlss && vendor.is_none_or(|v| v == gpu::NVIDIA) {
            v.push(GpuRow::Toggle {
                key: gpu::KEY_DLSS_UPGRADE,
                label: tr!("Newest DLSS"),
                desc: desc(tr!("Games with DLSS get its newest version, downloaded into the prefix")),
                enabled: enabled(g.dlss_upgrade),
                tip: None,
            });
            if g.dlss_upgrade {
                let names = [
                    (tr!("The game's"), None),
                    (tr!("Newest"), Some(tr!("recommended"))),
                    ("K", Some(tr!("transformer, DLSS 4"))),
                    ("E", Some(tr!("CNN, lighter"))),
                ];
                v.push(GpuRow::Choice {
                    id: "gpu-dlss-preset",
                    label: tr!("DLSS model"),
                    desc: tr!("The newer models look sharper and cost a little more").into(),
                    options: names.iter().map(|(n, note)| (n.to_string(), note.map(str::to_string))).collect(),
                    selected: DlssPreset::ALL.iter().position(|p| *p == g.dlss_preset).unwrap_or(0),
                    enabled: !disabled,
                    pick: Rc::new(|this, i, cx| this.set(gpu::KEY_DLSS_PRESET, json!(DlssPreset::ALL[i].id()), cx)),
                });
                v.push(GpuRow::Toggle {
                    key: gpu::KEY_DLSS_INDICATOR,
                    label: tr!("Show the DLSS indicator"),
                    desc: tr!("The DLSS version and model in a corner of the game").into(),
                    enabled: !disabled,
                    tip: None,
                });
            }
        }
        if setting == Setting::Fsr4 && vendor.is_none_or(|v| v == gpu::AMD) {
            v.push(GpuRow::Toggle {
                key: gpu::KEY_FSR4_UPGRADE,
                label: tr!("FSR 4"),
                desc: desc(tr!("Games with FSR 3.1 use FSR 4 (Radeon RX 9000)")),
                enabled: enabled(g.fsr4_upgrade),
                tip: None,
            });
            if g.fsr4_upgrade {
                v.push(GpuRow::Toggle {
                    key: gpu::KEY_FSR4_INDICATOR,
                    label: tr!("Show the FSR indicator"),
                    desc: tr!("A mark in the game while FSR 4 runs").into(),
                    enabled: !disabled,
                    tip: None,
                });
            }
        }
        if setting == Setting::Xess {
            v.push(GpuRow::Toggle {
                key: gpu::KEY_XESS_UPGRADE,
                label: tr!("Newest XeSS"),
                desc: desc(tr!("Games with XeSS get its newest version (any card)")),
                enabled: enabled(g.xess_upgrade),
                tip: None,
            });
        }
        v
    }

    /// The desktop rows of `setting`, its sub-settings under it.
    pub(super) fn gpu_piece(&self, setting: Setting, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = self.gpu_rows(setting, disabled);
        // DLSS has a model and an indicator under it once on.
        let main = match rows.first() {
            Some(GpuRow::Toggle { label, desc, enabled, .. }) if setting == Setting::Dlss && rows.len() > 1 => {
                Some(self.gpu_dlss_row(label, desc, *enabled, cx))
            }
            _ => None,
        };
        if main.is_some() && !self.is_open(DLSS) {
            rows.truncate(1);
        }
        let mut rows = rows.into_iter();
        let first = rows.next().map(|r| main.unwrap_or_else(|| self.gpu_desktop_row(r, cx)));
        let under = rows.map(|r| self.gpu_desktop_row(r, cx)).collect::<Vec<_>>();
        with_sub_rows(first.unwrap_or_else(|| div().into_any_element()), under)
    }

    /// DLSS's switch while on, with its chevron.
    fn gpu_dlss_row(&self, label: &str, desc: &str, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let fold = self.fold_button(DLSS, cx);
        let row = self.switch_row(DLSS, DLSS, label, Some(desc), true, Some(fold), cx);
        if !enabled {
            return row.opacity(0.4).cursor_not_allowed().into_any_element();
        }
        row.on_click(cx.listener(|this, _, _, cx| this.toggle(DLSS, false, cx))).into_any_element()
    }

    fn gpu_desktop_row(&self, row: GpuRow, cx: &mut Context<Self>) -> AnyElement {
        match row {
            GpuRow::Toggle { key, label, desc, enabled, tip } => {
                let row = self.toggle_row(key, key, false, label, Some(&desc), !enabled, cx);
                match tip {
                    Some(why) => {
                        div().id(SharedString::from(format!("{key}-tip"))).child(row).tooltip(crate::ui::tooltip(why)).into_any_element()
                    }
                    None => row,
                }
            }
            GpuRow::Info { label, value, .. } => crate::ui::controls::row(label, None, help(&value)).into_any_element(),
            GpuRow::Choice { id, label, desc, options, selected, enabled, pick } => {
                let shown = options.get(selected).map(|(n, _)| n.clone()).unwrap_or_default();
                let options = options
                    .into_iter()
                    .enumerate()
                    .map(|(i, (label, note))| SelectOption {
                        label: label.into(),
                        selected: i == selected,
                        dot: None,
                        group: None,
                        note: note.map(Into::into),
                        ..Default::default()
                    })
                    .collect();
                let select = self.select_menu_row(id, Some(label), shown, options, !enabled, cx, move |this, i, _, cx| pick(this, i, cx));
                field_help(select, vec![help(&desc)])
            }
        }
    }
}

fn gpu_vsync_row(g: &Gpu, disabled: bool) -> GpuRow {
    let names = [tr!("The game's"), tr!("Always on"), tr!("Always off")];
    GpuRow::Choice {
        id: "gpu-vsync",
        label: tr!("VSync"),
        desc: tr!("Off: more FPS and less lag, with tearing. NVIDIA's Vulkan follows the game").into(),
        options: names.iter().map(|n| (n.to_string(), None)).collect(),
        selected: Vsync::ALL.iter().position(|s| *s == g.vsync).unwrap_or(0),
        enabled: !disabled,
        pick: Rc::new(|this, i, cx| this.set(gpu::KEY_VSYNC, json!(Vsync::ALL[i].id()), cx)),
    }
}

fn gpu_vendor_row(g: &Gpu, disabled: bool) -> GpuRow {
    let mut vendors: Vec<(String, Option<String>)> = vec![(tr!("The real one").into(), None)];
    vendors.extend(Vendor::ALL.iter().map(|x| (x.name().to_string(), None)));
    GpuRow::Choice {
        id: "gpu-vendor",
        label: tr!("Card maker the game sees"),
        desc: tr!("For DirectX games that refuse a card, or hide options from it").into(),
        options: vendors,
        selected: g.vendor.and_then(|x| Vendor::ALL.iter().position(|y| *y == x)).map_or(0, |i| i + 1),
        enabled: !disabled,
        pick: Rc::new(|this, i, cx| {
            let id = if i == 0 { "" } else { Vendor::ALL[i - 1].id() };
            this.set(gpu::KEY_VENDOR, json!(id), cx);
        }),
    }
}

fn gpu_vram_row(g: &Gpu, disabled: bool) -> GpuRow {
    let mut sizes: Vec<(String, Option<String>)> = vec![(tr!("All of it").into(), None)];
    sizes.extend(gpu::VRAM_CHOICES.iter().map(|mb| (format!("{} GB", mb / 1024), None)));
    // A size set by hand (in the launch options) stays shown.
    let mut values: Vec<u32> = std::iter::once(0).chain(gpu::VRAM_CHOICES).collect();
    if g.vram > 0 && !values.contains(&g.vram) {
        sizes.push((format!("{} MB", g.vram), None));
        values.push(g.vram);
    }
    GpuRow::Choice {
        id: "gpu-vram",
        label: tr!("Video memory the game sees"),
        desc: tr!("For DirectX games that misjudge the memory and crash or refuse settings").into(),
        options: sizes,
        selected: values.iter().position(|x| *x == g.vram).unwrap_or(0),
        enabled: !disabled,
        pick: Rc::new(move |this, i, cx| {
            if let Some(mb) = values.get(i) {
                this.set(gpu::KEY_VRAM, json!(mb), cx);
            }
        }),
    }
}

fn gpu_preference_row(m: &Machine, g: &Gpu, disabled: bool) -> GpuRow {
    let cards = &m.preference_cards;
    let names = [
        (tr!("Windows' choice"), Some(tr!("as in Windows' graphics settings").to_string())),
        (tr!("Power saving"), cards.power_saving.clone()),
        (tr!("High performance"), cards.high_performance.clone()),
    ];
    let desc = if cards.same() {
        tr!("Windows sees one graphics card here: every choice draws on it.")
    } else {
        tr!(
            "Set for the game's program in Windows while it runs, then put back. Games Steam or another launcher starts keep Windows' choice."
        )
    };
    GpuRow::Choice {
        id: "gpu-preference",
        label: tr!("Draws the game"),
        desc: desc.into(),
        options: names.into_iter().map(|(n, note)| (n.to_string(), note)).collect(),
        selected: Preference::ALL.iter().position(|p| *p == g.preference).unwrap_or(0),
        enabled: !disabled,
        pick: Rc::new(|this, i, cx| {
            if let Some(p) = Preference::ALL.get(i) {
                this.set(gpu::KEY_PREFERENCE, json!(p.id()), cx);
            }
        }),
    }
}

/// The card that draws the game: the picked one, the NVIDIA card for
/// Heroic's "dedicated GPU", else the one the screens start on (listed
/// first). `None`: no card found.
fn gpu_target<'a>(m: &'a Machine, g: &Gpu) -> Option<&'a Card> {
    if let Some(c) = m.card(&g.device) {
        return Some(c);
    }
    let nvidia = |offload: bool| m.cards.iter().find(|c| c.vendor_id == gpu::NVIDIA && (!offload || !c.primary));
    match g.device.is_empty() && g.dedicated {
        true => nvidia(true).or_else(|| nvidia(false)).or(m.cards.first()),
        false => m.cards.first(),
    }
}
