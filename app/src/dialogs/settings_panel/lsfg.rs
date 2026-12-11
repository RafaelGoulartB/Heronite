//! Lossless Scaling frame generation through lsfg-vk
//! (`heronite_launch::lsfg`), one of the methods of "Frame generation"
//! (`frame_gen.rs`). What is missing to run it is only explained once it is
//! the method.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::lsfg::{self, Install, Layer, Lsfg};
use serde_json::{json, Value};

use super::parts::{help, Rows};
use super::SettingsPanel;
use crate::ui::lsfg::{open_ui, Missing};

impl SettingsPanel {
    /// Looks for lsfg-vk, Lossless Scaling and lsfg-vk's profiles off the UI thread.
    pub(super) fn load_lsfg(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    // `HERONITE_DEBUG_LSFG=missing`: as if lsfg-vk were not installed.
                    if crate::env::value("HERONITE_DEBUG_LSFG").as_deref() == Some("missing") {
                        return (Install::default(), None);
                    }
                    let global = heronite_launch::settings::GlobalSettings::load(&paths);
                    (Install::detect(&global, &heronite_launch::SystemProbe), crate::ui::lsfg::ui_program())
                })
                .await;
            this.update(cx, |this, cx| {
                (this.lsfg, this.lsfg_ui) = (Some(found.0), found.1);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn lsfg_settings(&self) -> Lsfg {
        Lsfg::from_map(&self.settings)
    }

    /// What keeps frame generation from running (`None` also while the
    /// machine is being looked at).
    pub(super) fn lsfg_missing(&self) -> Option<Missing> {
        let install = self.lsfg.as_ref()?;
        if self.is_steam() && install.layer == Some(Layer::V1) {
            return Some(Missing::OldLayer);
        }
        Missing::of(install, install.uses_profile(&self.lsfg_settings().profile))
    }

    /// Steam games: the launch options name the DLL when lsfg-vk would not
    /// find it by itself (a Steam library outside the home's Steam folder).
    pub(super) fn steam_lsfg_dll(&mut self) {
        let Some(install) = &self.lsfg else { return };
        if !self.lsfg_settings().enabled {
            return;
        }
        let dll = install.dll.clone().filter(|d| !lsfg::found_by_layer(d, &self.home)).unwrap_or_default();
        self.settings.insert(lsfg::KEY_DLL.into(), Value::String(dll));
    }

    /// The settings of Lossless Scaling once it can run.
    pub(super) fn lsfg_rows(&self, mut card: Rows, s: &Lsfg, disabled: bool, cx: &mut Context<Self>) -> Rows {
        let Some(install) = &self.lsfg else { return card };
        let uses_profile = install.uses_profile(&s.profile);
        let profiles = match install.layer {
            Some(Layer::V2) => install.profiles.clone(),
            _ => Vec::new(),
        };
        if !profiles.is_empty() || !s.profile.is_empty() {
            let here: SharedString = tr!("Set here").into();
            let profile_label = |name: &str| SharedString::from(tr!("lsfg-vk profile: {name}", name));
            let mut items = vec![(here.clone(), !uses_profile)];
            items.extend(profiles.iter().map(|p| (profile_label(p), uses_profile && *p == s.profile)));
            let shown = if uses_profile { profile_label(&s.profile) } else { here };
            let mut notes = vec![help(tr!("These values, or a profile from lsfg-vk-ui (its changes apply while playing)."))];
            if !s.profile.is_empty() && !uses_profile {
                notes.push(help(&tr!("The profile {name} is gone: the values below are used.", name = s.profile)));
            }
            let list = profiles.clone();
            card = card.field_help(
                self.select_row("lsfg-source", Some(tr!("Settings")), shown.to_string(), items, disabled, cx, move |this, i, _, cx| {
                    let name = if i == 0 { String::new() } else { list[i - 1].clone() };
                    this.set(lsfg::KEY_PROFILE, Value::String(name), cx);
                }),
                notes,
            );
        }
        if uses_profile {
            if let Some(program) = self.lsfg_ui.clone() {
                card = card.field(self.outline_button("lsfg-ui", tr!("Open lsfg-vk-ui"), true, cx, move |_, _, _| open_ui(&program)));
            }
            return card;
        }
        let multipliers = lsfg::MULTIPLIERS.iter().map(|n| (SharedString::from(format!("{n}×")), *n == s.multiplier)).collect();
        let flows = lsfg::FLOW_SCALES.iter().map(|n| (SharedString::from(format!("{n}%")), *n == s.flow_scale)).collect();
        card.field_help(
            self.select_row(
                "lsfg-multiplier",
                Some(tr!("Multiplier")),
                format!("{}×", s.multiplier),
                multipliers,
                disabled,
                cx,
                |this, i, _, cx| this.set(lsfg::KEY_MULTIPLIER, json!(lsfg::MULTIPLIERS[i]), cx),
            ),
            vec![help(tr!("2× turns 60 FPS into 120. Set an FPS limit for the most even frames."))],
        )
        .field_help(
            self.select_row("lsfg-flow", Some(tr!("Flow scale")), format!("{}%", s.flow_scale), flows, disabled, cx, |this, i, _, cx| {
                this.set(lsfg::KEY_FLOW_SCALE, json!(lsfg::FLOW_SCALES[i]), cx)
            }),
            vec![help(tr!("Lower is lighter and less precise: about 100% at 1080p, 75% at 1440p, 50% at 4K."))],
        )
        .child(self.toggle_row(
            "lsfg-performance",
            lsfg::KEY_PERFORMANCE,
            false,
            tr!("Performance mode"),
            Some(tr!("A much lighter model: less GPU load for a little less quality.")),
            disabled,
            cx,
        ))
        .child(self.toggle_row(
            "lsfg-hdr",
            lsfg::KEY_HDR,
            false,
            "HDR",
            Some(tr!("Turn on when the game outputs HDR.")),
            disabled,
            cx,
        ))
    }
}
