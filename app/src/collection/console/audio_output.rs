//! The system output picker in the console's top bar.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Glyphs, Side};
use heronite_i18n::tr;
use heronite_overlay::audio::{self, Output};

use super::super::CollectionView;
use super::{activity::Tone, sidebar, Screen};
use crate::console::kit::{self, u};
use crate::console::list::{ListNav, Outcome, Row};
use crate::console::pointer::Clickable;
use crate::console::{hint, look, motion, themes, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

pub(super) fn button_width() -> f32 {
    match look::glyphs() {
        Glyphs::PlayStation => 112.,
        Glyphs::Keyboard | Glyphs::Nintendo => 96.,
        _ => 88.,
    }
}

pub(super) fn button(open: bool) -> impl IntoElement {
    div()
        .id("console-audio-output")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(u(7.))
        .w(u(button_width()))
        .h(u(36.))
        .rounded_full()
        .bg(kit::shade(0.35))
        .border_1()
        .border_color(kit::ink(if open { 0.7 } else { 0.18 }))
        .hover(|d| d.bg(kit::shade(0.65)).border_color(kit::ink(0.55)))
        .cursor_pointer()
        .tooltip(crate::ui::tooltip(tr!("Audio output")))
        .on_pads([Pad::Select])
        .child(kit::glyph(Btn::Select))
        .child(icon(Icon::VolumeUp, u(21.), kit::strong()))
        .child(icon(if open { Icon::ExpandLess } else { Icon::ExpandMore }, u(15.), kit::ink(0.8)))
}

impl CollectionView {
    pub(super) fn show_audio_output_button(&self) -> bool {
        matches!(self.console.screen, Screen::Tabs)
            && self.console.results.is_none()
            && themes::read(&self.app_paths, |p| p.audio_output_button)
    }

    pub(super) fn audio_outputs_open(&self) -> bool {
        self.console.overlay.as_ref().is_some_and(|o| o.view.entity_type() == std::any::TypeId::of::<OutputPicker>())
    }

    pub(super) fn open_audio_outputs(&mut self, window: &Window, cx: &mut Context<Self>) {
        let right = self.layout_hint_side(window).unwrap_or(46.);
        let picker = cx.new(|cx| OutputPicker::new(right, cx));
        let sub = cx.subscribe(&picker, |this, _, event: &PickerEvent, cx| {
            match event {
                PickerEvent::Updated => return cx.notify(),
                PickerEvent::Close => {}
                PickerEvent::Switched(name, ok) => {
                    let (tone, title) =
                        if *ok { (Tone::Done, tr!("Audio output")) } else { (Tone::Failed, tr!("Could not change the audio output.")) };
                    this.push_activity_toast(Icon::VolumeUp, tone, title.into(), Some(name.to_string()));
                }
            }
            this.close_console_overlay(cx);
        });
        self.open_console_overlay(&picker, sub, cx);
    }
}

enum PickerEvent {
    Updated,
    Close,
    Switched(SharedString, bool),
}

enum State {
    Loading,
    Unavailable(&'static str),
    Ready { rows: Vec<Row>, current: Option<String> },
    Saving,
}

struct OutputPicker {
    right: f32,
    state: State,
    nav: ListNav,
}

impl EventEmitter<PickerEvent> for OutputPicker {}

impl OutputPicker {
    fn new(right: f32, cx: &mut Context<Self>) -> Self {
        let mut picker = Self { right, state: State::Loading, nav: ListNav::default() };
        picker.load(cx);
        picker
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.state = State::Loading;
        cx.spawn(async move |this, cx| {
            let devices = cx.background_spawn(async { audio::read_outputs() }).await;
            this.update(cx, |p, cx| {
                p.set_devices(devices);
                cx.emit(PickerEvent::Updated);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_devices(&mut self, devices: Option<(Vec<Output>, Option<String>)>) {
        self.nav.reset();
        let Some((outputs, current)) = devices else {
            self.state = State::Unavailable(if cfg!(windows) {
                tr!("Windows audio devices are not available.")
            } else {
                tr!("It needs pactl (PipeWire or PulseAudio).")
            });
            return;
        };
        if outputs.is_empty() {
            self.state = State::Unavailable(tr!("No audio outputs found."));
            return;
        }
        // Endpoint names stay valid if a device disconnects or the system reorders the list.
        let rows: Vec<_> = outputs.into_iter().map(|o| Row::action(o.name, o.description)).collect();
        if let Some(id) = &current {
            self.nav.focus_id(&rows, id);
        }
        self.state = State::Ready { rows, current };
    }

    fn choose(&mut self, id: SharedString, cx: &mut Context<Self>) {
        let State::Ready { rows, current } = &self.state else { return };
        if current.as_deref() == Some(id.as_ref()) {
            cx.emit(PickerEvent::Close);
            return;
        }
        let Some(row) = rows.iter().find(|r| r.id == id) else { return };
        let name = row.label.clone();
        self.state = State::Saving;
        cx.spawn(async move |this, cx| {
            let ok = cx.background_spawn(async move { audio::set_default_output(&id) }).await;
            this.update(cx, |_, cx| cx.emit(PickerEvent::Switched(name, ok))).ok();
        })
        .detach();
    }
}

impl PadTarget for OutputPicker {
    fn on_pad(&mut self, pad: Pad, _: &mut Window, cx: &mut Context<Self>) -> bool {
        match (&self.state, pad) {
            (State::Saving, _) => return true,
            (_, Pad::B | Pad::Select) => cx.emit(PickerEvent::Close),
            (State::Loading, _) => return true,
            (_, Pad::X) | (State::Unavailable(_), Pad::A) => self.load(cx),
            (State::Ready { rows, .. }, _) => {
                if let Outcome::Activate(id) = self.nav.on_pad(pad, rows) {
                    self.choose(id, cx);
                }
            }
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<Hint> {
        let close = hint(Btn::B, tr!("Close"));
        match self.state {
            State::Ready { .. } => vec![hint(Btn::A, tr!("Select")), hint(Btn::X, tr!("Refresh")), close],
            State::Unavailable(_) => vec![hint(Btn::A, tr!("Try again")), close],
            State::Loading => vec![close],
            State::Saving => Vec::new(),
        }
    }
}

fn output_row(row: &Row, active: bool, focused: bool) -> Div {
    let ink = if focused { theme::console_on_focus() } else { theme::text_primary() };
    kit::row_base(focused)
        .min_h(u(48.))
        .px(u(14.))
        .py(u(8.))
        .gap(u(12.))
        .cursor_pointer()
        .child(div().relative().flex_none().w(u(20.)).children(active.then(|| icon(Icon::Check, u(20.), ink))))
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .line_clamp(3)
                .text_ellipsis()
                .text_size(u(16.))
                .line_height(u(21.))
                .text_color(ink)
                .when(active, |d| d.font_weight(theme::W_BOLD))
                .child(row.label.clone()),
        )
}

impl Render for OutputPicker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rail = sidebar::rail_inset().filter(|(side, _)| *side == Side::Right).map_or(px(0.), |(_, w)| w);
        let message = |s| kit::body_text(s).px(u(14.)).py(u(12.)).into_any_element();
        let body = match &self.state {
            State::Loading => message(tr!("Loading…")),
            State::Saving => message(tr!("Saving…")),
            State::Unavailable(reason) => message(*reason),
            State::Ready { rows, current } => self
                .nav
                .render_with("console-output-list", rows, true, |_, r, focused| {
                    output_row(r, current.as_deref() == Some(r.id.as_ref()), focused).into_any_element()
                })
                .min_h_0()
                .into_any_element(),
        };
        let refresh = div()
            .id("console-output-refresh")
            .flex()
            .items_center()
            .gap(u(6.))
            .px(u(8.))
            .h(u(32.))
            .rounded_full()
            .cursor_pointer()
            .hover(|d| d.bg(kit::ink(0.1)))
            .tooltip(crate::ui::tooltip(tr!("Refresh")))
            .on_pads([Pad::X])
            .child(kit::glyph(Btn::X))
            .child(icon(Icon::Refresh, u(18.), theme::text_muted()));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(u(10.))
            .pl(u(14.))
            .pr(u(6.))
            .min_h(u(44.))
            .child(icon(Icon::VolumeUp, u(22.), kit::accent_ink()))
            .child(kit::title(tr!("Audio output"), 20.).flex_1())
            .when(matches!(self.state, State::Ready { .. } | State::Unavailable(_)), |d| d.child(refresh));
        let panel = div()
            .relative()
            .flex()
            .flex_col()
            .gap(u(6.))
            .p(u(10.))
            .w(u(408.))
            .max_w_full()
            .max_h_full()
            .rounded(u(20.))
            .bg(theme::console_sidebar())
            .border_1()
            .border_color(kit::ink(0.14))
            .shadow(kit::shadow(0.48, 12., 40.))
            .eats_clicks()
            .child(header)
            .child(body);
        div().absolute().inset_0().on_pads([Pad::B]).child(div().absolute().inset_0().bg(kit::dim(0.22))).child(
            div()
                .absolute()
                .top(u(68.))
                .right(u(self.right) + rail)
                .left(u(24.))
                .bottom(u(90.))
                .flex()
                .flex_col()
                .items_end()
                .child(motion::enter("console-output-picker", panel, 180, 0., -10.)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ListNav, Outcome, Output, OutputPicker, Pad, State};

    fn picker() -> OutputPicker {
        OutputPicker { right: 46., state: State::Loading, nav: ListNav::default() }
    }

    fn output(id: &str) -> Output {
        Output { name: id.into(), description: "Headphones".into(), level: None, monitor: None }
    }

    #[test]
    fn the_default_and_the_choice_follow_device_ids_even_with_identical_labels() {
        let mut p = picker();
        p.set_devices(Some((vec![output("usb"), output("bluetooth")], Some("bluetooth".into()))));
        let State::Ready { rows, .. } = &p.state else { panic!() };
        assert_eq!(p.nav.at(), 1);
        assert_eq!(p.nav.on_pad(Pad::Up, rows), Outcome::Moved);
        assert_eq!(p.nav.on_pad(Pad::A, rows), Outcome::Activate("usb".into()));
        p.set_devices(Some((vec![output("bluetooth"), output("usb")], Some("bluetooth".into()))));
        assert_eq!(p.nav.at(), 0);
    }

    #[test]
    fn unavailable_and_empty_lists_can_recover_without_guessing_a_default() {
        let mut p = picker();
        p.set_devices(None);
        assert!(matches!(p.state, State::Unavailable(_)));
        p.set_devices(Some((Vec::new(), None)));
        assert!(matches!(p.state, State::Unavailable(_)));
        p.set_devices(Some((vec![output("usb")], None)));
        let State::Ready { rows, current: None } = &p.state else { panic!() };
        assert_eq!(p.nav.on_pad(Pad::A, rows), Outcome::Activate("usb".into()));
    }
}
