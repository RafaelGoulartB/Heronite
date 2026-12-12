//! Console rows of "Frame generation" (see `settings_panel::frame_gen`): the
//! switch, then the method and its rows as its sub-settings. A locked row
//! says why in its description (no pointer to hover with).

use std::rc::Rc;

use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::frame_gen::Method;
use heronite_launch::mako::{self, Quality};
use serde_json::{json, Value};

use super::super::frame_gen::{method_label, method_note};
use super::super::mako::{credit_text, quality_label};
use super::{item, Act, Item, SettingsPanel};
use crate::console::list::Row;
use crate::icons::Icon;
use crate::ui::open_external;

/// The switch's id: the method and its rows hang under it.
const SWITCH_ROW: &str = "c:frame-gen";

impl SettingsPanel {
    /// `steam`: a Steam game, whose rows follow the launch options' lock.
    pub(super) fn c_frame_gen(&self, steam: bool, cx: &App) -> Vec<Item> {
        let disabled = steam && !self.steam_fields_editable();
        let method = self.fg_method();
        let blocked = self.fg_blocked();
        let generic = tr!("Generated frames between the game's own: smoother motion, a little more input lag.");
        let desc = blocked.clone().or_else(|| self.fg_conflict()).unwrap_or_else(|| generic.into());
        let mut out = vec![
            Self::c_header(tr!("Frame generation")),
            item(
                Row::toggle(SWITCH_ROW, tr!("Frame generation"), method != Method::Off).enabled(!disabled && blocked.is_none()).desc(desc),
                Act::Do(Rc::new(|this, _, cx| this.toggle_fg(cx))),
            ),
        ];
        if method == Method::Off {
            return out;
        }
        let methods = self.fg_methods();
        let mut v = Vec::new();
        if methods.len() > 1 {
            let names = methods
                .iter()
                .map(|m| {
                    SharedString::from(method_note(*m).map_or(method_label(*m).to_string(), |n| format!("{} \u{b7} {n}", method_label(*m))))
                })
                .collect();
            let at = methods.iter().position(|m| *m == method).unwrap_or(0);
            let missing = (method == Method::Lsfg).then(|| self.lsfg_missing()).flatten();
            v.push(item(
                Row::choice("c:fg-method", tr!("Method"), names, at)
                    .enabled(!disabled)
                    .desc(missing.map_or_else(|| self.fg_about(), |m| m.status().to_string())),
                Act::Choice(Rc::new(move |this, i, cx| {
                    if let Some(m) = methods.get(i) {
                        this.pick_fg_method(*m, cx);
                    }
                })),
            ));
        }
        v.extend(match method {
            Method::Lsfg => self.c_lsfg_rows(disabled),
            Method::Mako if mako::supported().is_ok() => self.c_mako_rows(disabled, cx),
            _ => Vec::new(),
        });
        out.extend(v.into_iter().map(|i| i.under(SWITCH_ROW)));
        out
    }

    fn c_mako_rows(&self, disabled: bool, cx: &App) -> Vec<Item> {
        let s = self.mako_status(!crate::system::running_games(cx).is_empty());
        let mut v = vec![match s.action {
            Some((label, _, enabled, act)) => item(
                Row::action("d:mako-action", format!("{}: {label}", s.title)).desc(s.detail).enabled(enabled),
                Act::Do(Rc::new(move |this, _, cx| this.run_mako_action(act, cx))),
            ),
            None => item(Row::info("i:mako-status", s.title, "").desc(s.detail), Act::None),
        }];
        if let Some(url) = s.notes_url {
            v.push(Self::c_do("mako-notes", tr!("What's new"), Icon::OpenInNew, true, move |_, _, _| open_external(&url)));
        }
        if self.mako.steam_pending {
            return v;
        }
        let m = self.mako_settings();
        let choice = |id: &'static str, label: &str, names: Vec<SharedString>, at: usize, desc: &str, pick: super::Pick| {
            item(Row::choice(id, label.to_string(), names, at).enabled(!disabled).desc(desc.to_string()), Act::Choice(pick))
        };
        v.push(choice(
            "c:mako-mode",
            tr!("Mode"),
            vec![tr!("Fixed").into(), tr!("Adaptive").into()],
            usize::from(m.adaptive),
            tr!("Fixed always multiplies the frames. Adaptive only makes what is missing to reach a target FPS."),
            Rc::new(|this, i, cx| this.set(mako::KEY_ADAPTIVE, Value::Bool(i == 1), cx)),
        ));
        let times = || mako::MULTIPLIERS.iter().map(|n| SharedString::from(format!("{n}×"))).collect::<Vec<_>>();
        let at = |list: &[u32], n: u32| list.iter().position(|x| *x == n).unwrap_or(0);
        if m.adaptive {
            v.push(choice(
                "c:mako-target",
                tr!("Target FPS"),
                mako::TARGET_FPS.iter().map(|n| SharedString::from(format!("{n} FPS"))).collect(),
                at(&mako::TARGET_FPS, m.target_fps),
                tr!("Usually your screen's refresh rate."),
                Rc::new(|this, i, cx| this.set(mako::KEY_TARGET_FPS, json!(mako::TARGET_FPS[i]), cx)),
            ));
            v.push(choice(
                "c:mako-max",
                tr!("Highest multiplier"),
                times(),
                at(&mako::MULTIPLIERS, m.max_multiplier),
                tr!("The most frames it may show for each frame the game draws."),
                Rc::new(|this, i, cx| this.set(mako::KEY_MAX_MULTIPLIER, json!(mako::MULTIPLIERS[i]), cx)),
            ));
        } else {
            v.push(choice(
                "c:mako-multiplier",
                tr!("Multiplier"),
                times(),
                at(&mako::MULTIPLIERS, m.multiplier),
                tr!("Frames shown for each frame the game draws: 2× turns 60 FPS into 120"),
                Rc::new(|this, i, cx| this.set(mako::KEY_MULTIPLIER, json!(mako::MULTIPLIERS[i]), cx)),
            ));
        }
        v.push(choice(
            "c:mako-quality",
            tr!("Quality"),
            Quality::ALL.iter().map(|q| SharedString::from(quality_label(*q))).collect(),
            Quality::ALL.iter().position(|q| *q == m.quality).unwrap_or(0),
            tr!("How closely it follows motion. The lower modes are lighter on the GPU."),
            Rc::new(|this, i, cx| this.set(mako::KEY_QUALITY, json!(Quality::ALL[i].id()), cx)),
        ));
        v.push(choice(
            "c:mako-flow",
            tr!("Flow scale"),
            mako::FLOW_SCALES.iter().map(|n| SharedString::from(format!("{n}%"))).collect(),
            at(&mako::FLOW_SCALES, m.flow_scale),
            tr!("Lower is lighter and less precise. 80% suits most games; try lower at 4K."),
            Rc::new(|this, i, cx| this.set(mako::KEY_FLOW_SCALE, json!(mako::FLOW_SCALES[i]), cx)),
        ));
        v.push(self.c_toggle(mako::KEY_HDR, false, "HDR", Some(tr!("Turn on when the game outputs HDR")), disabled));
        v.push(self.c_toggle(
            mako::KEY_OVERLAY,
            false,
            tr!("MAKO overlay"),
            Some(tr!("Shows the real and the generated FPS: a quick way to see it working.")),
            disabled,
        ));
        v.push(item(
            Row::action("d:mako-site", tr!("Project page")).icon(Icon::OpenInNew).desc(credit_text()),
            Act::Do(Rc::new(|_, _, _| open_external(mako::WEBSITE))),
        ));
        v
    }
}
