use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::fluffy::loose::Warning;
use heronite_mods::support::Level;

use super::render_jobs::{tinted, Tone};
use super::{ModsPanel, View};
use crate::icons::Icon;
use crate::services::mods::{LoaderCard, LoaderStart};
use crate::theme;
use crate::ui::controls::{button_sm, ButtonKind};

fn words(title: Option<SharedString>, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .children(title.map(|t| div().text_size(px(14.)).font_weight(theme::W_500).text_color(theme::text_primary()).child(t)))
        .child(div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(text.into()))
}

const BAN_RISK: [&str; 2] = ["eldenring", "darksouls3"];

impl ModsPanel {
    /// What to expect of mods for this game: short, one card each.
    pub(super) fn limit_notices(&self, v: &View) -> Vec<AnyElement> {
        let info = &v.g.info;
        let domain = info.nexus_domain.as_deref().or(info.known.and_then(|k| k.nexus_domain)).unwrap_or_default();
        let mut out = Vec::new();
        // A game expected to work says so in the header only.
        let support = super::render_support::support_of(v);
        let look = match support.level {
            Level::Expected => None,
            Level::Steps => Some((Tone::Warn, Icon::Build)),
            Level::Untested => Some((Tone::Info, Icon::InfoOutlined)),
            Level::Unsupported => Some((Tone::Error, Icon::Warning)),
        };
        let checks = v.g.conflicts.as_ref().filter(|_| v.g.list.active);
        if let Some(c) = checks.filter(|c| !c.compatibility_warnings.is_empty()) {
            let details = div()
                .id("mods-compatibility-warnings")
                .max_h(px(150.))
                .overflow_y_scroll()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(theme::text_muted())
                .children(c.compatibility_warnings.iter().map(|warning| div().mb(px(4.)).child(warning.clone())));
            out.push(
                tinted(Tone::Warn, Icon::Warning)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(14.)).font_weight(theme::W_500).mb(px(4.)).child(tr!("Check mod compatibility")))
                            .child(details),
                    )
                    .into_any_element(),
            );
        }
        if let Some(warning) = checks.and_then(|c| c.loader_warning) {
            let game = info.title.clone();
            let (title, text) = match warning {
                Warning::MissingFramework => (
                    tr!("REFramework not detected"),
                    tr!("Enabled mods for {game} include loose files in natives. Install REFramework for this game and turn on “Enable Loose File Loader” in its menu.", game),
                ),
                Warning::Disabled => (
                    tr!("Loose File Loader is off"),
                    tr!("Enabled mods for {game} include loose files in natives. In the REFramework menu, turn on “Enable Loose File Loader”.", game),
                ),
                Warning::Unconfirmed => (
                    tr!("Check Loose File Loader"),
                    tr!("Heronite could not confirm that {game} will load files from natives. Open the REFramework menu and check “Enable Loose File Loader”.", game),
                ),
                Warning::WorldPlugin => (
                    tr!("Check the plugin loader for Monster Hunter: World"),
                    tr!("Enabled mods include DLLs in nativePC/plugins. Heronite could not find loader.dll. Check that Stracker's Loader or another compatible plugin loader is installed.").to_string(),
                ),
            };
            out.push(tinted(Tone::Warn, Icon::Warning).child(words(Some(title.into()), text)).into_any_element());
        } else if let Some((tone, ic)) = look.filter(|_| checks.is_none_or(|c| c.compatibility_warnings.is_empty())) {
            out.push(tinted(tone, ic).child(words(Some(support.label().into()), support.explain())).into_any_element());
        }
        if BAN_RISK.contains(&domain) {
            let text = if domain == "eldenring" {
                tr!("Playing online with mods can get your account banned. Use Seamless Coop, or play offline.")
            } else {
                tr!("Playing online with mods can get your account banned. Play offline.")
            };
            out.push(tinted(Tone::Warn, Icon::Warning).child(words(None, text)).into_any_element());
        } else if !info.anticheat.is_empty() {
            let names = info.anticheat.join(", ");
            out.push(
                tinted(Tone::Warn, Icon::Warning)
                    .child(words(None, tr!("This game uses {names}: playing online with mods can get your account banned.", names)))
                    .into_any_element(),
            );
        }
        if info.native && !v.g.list.mods.is_empty() {
            out.push(
                tinted(Tone::Info, Icon::InfoOutlined)
                    .child(words(
                        None,
                        tr!("This is the Linux build of the game: loaders that work through DLLs (BepInEx for Windows, MelonLoader, ASI loaders) do not apply to it."),
                    ))
                    .into_any_element(),
            );
        }
        out
    }

    /// One card for each loader the enabled mods bring.
    pub(super) fn loader_notices(&self, v: &View, cx: &mut Context<Self>) -> Vec<AnyElement> {
        v.g.loaders.iter().enumerate().map(|(i, l)| self.loader_card(l, i, cx)).collect()
    }

    fn loader_card(&self, l: &LoaderCard, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let toggle = |rel: String, on: bool, id: SharedString, label: SharedString, kind: ButtonKind, cx: &mut Context<Self>| {
            button_sm(id, kind, label).self_center().on_click(cx.listener(move |this, _, _, cx| {
                let key = this.key.clone();
                this.service.update(cx, |s, cx| s.start_through(&key, &rel, on, cx));
            }))
        };
        let arguments = l.needs_arguments.then(|| {
            div().mt(px(4.)).text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_dim()).child(tr!(
                "It also needs its arguments (for ModEngine 2: -t er -c config_eldenring.toml): put them in the game's launcher arguments."
            ))
        });
        match &l.start {
            LoaderStart::On => tinted(Tone::Info, Icon::Check)
                .child(words(None, tr!("Starts through {file} \u{2713}", file = l.file.clone())))
                .child(toggle(l.rel.clone(), false, format!("mods-loader-off-{index}").into(), tr!("Undo").into(), ButtonKind::Ghost, cx))
                .into_any_element(),
            LoaderStart::Off => tinted(Tone::Warn, Icon::PlayArrow)
                .child(
                    words(
                        Some(tr!("{name} is installed: the game must start through {file}", name = l.name, file = l.file.clone()).into()),
                        tr!(
                            "{name} brings it, but the game starts through its own executable, so it does nothing yet.",
                            name = l.mod_name.clone()
                        ),
                    )
                    .children(arguments),
                )
                .child(toggle(
                    l.rel.clone(),
                    true,
                    format!("mods-loader-on-{index}").into(),
                    tr!("Start through {file}", file = l.file.clone()).into(),
                    ButtonKind::Glass,
                    cx,
                ))
                .into_any_element(),
            LoaderStart::Steam { line } => {
                let title = tr!("{name} is installed: the game must start through {file}", name = l.name, file = l.file.clone());
                let body: SharedString = match line {
                    Some(_) => tr!("Steam starts the game itself, so Heronite cannot change what it runs. Paste this line in the game's launch options in Steam:").into(),
                    None => tr!("Steam starts the game itself, so Heronite cannot change what it runs. Start the game through {file} instead.", file = l.file.clone()).into(),
                };
                let mut text = words(Some(title.into()), body).children(arguments);
                let mut card = tinted(Tone::Warn, Icon::Build);
                if let Some(line) = line.clone() {
                    let copy = line.clone();
                    text = text.child(
                        div()
                            .mt(px(6.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(8.))
                            .bg(theme::white_a(0.06))
                            .border_1()
                            .border_color(theme::white_a(0.08))
                            .font_family(theme::FONT_MONO)
                            .text_size(px(12.5))
                            .line_height(px(17.))
                            .text_color(theme::text_primary())
                            .child(line),
                    );
                    card = card.child(text).child(
                        button_sm(format!("mods-loader-copy-{index}"), ButtonKind::Glass, tr!("Copy the line"))
                            .self_center()
                            .on_click(cx.listener(move |_, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())))),
                    );
                } else {
                    card = card.child(text);
                }
                card.into_any_element()
            }
        }
    }
}
