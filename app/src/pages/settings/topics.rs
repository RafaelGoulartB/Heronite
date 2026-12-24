//! Subdivide the longest desktop forms without adding stops to the sidebar.
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_platform::{supported, Feature};

use super::{search::TOPICS, Section, SettingsPage};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Topic {
    App,
    Paths,
    Games,
    Wine,
    Theme,
    Art,
    Covers,
    Reading,
    Layout,
    Stores,
    Emulators,
    Files,
    Alerts,
}

impl Topic {
    fn title(self) -> (&'static str, Icon) {
        match self {
            Self::App => (tr!("Interface"), Icon::Computer),
            Self::Paths => (tr!("Folders"), Icon::Folder),
            Self::Games => (tr!("Games"), Icon::SportsEsports),
            Self::Wine => (tr!("Wine and Proton"), Icon::WineBar),
            Self::Theme => (tr!("Theme"), Icon::Palette),
            Self::Art => (tr!("Background"), Icon::Image),
            Self::Covers => (tr!("Covers"), Icon::ViewCovers),
            Self::Reading => (tr!("Text and motion"), Icon::Language),
            Self::Layout => (tr!("Layout"), Icon::ViewSidebar),
            Self::Stores => (tr!("Stores"), Icon::Storefront),
            Self::Emulators => (tr!("Emulators"), Icon::SportsEsports),
            Self::Files => (tr!("Game files"), Icon::Folder),
            Self::Alerts => (tr!("How they show"), Icon::Visibility),
        }
    }

    pub(super) fn available(self) -> bool {
        match self {
            Self::Paths => supported(Feature::Wine) || heronite_platform::features::any_store(),
            Self::Wine => supported(Feature::Wine),
            _ => true,
        }
    }

    pub(super) fn for_setting(section: Section, label: &str) -> Option<Self> {
        TOPICS.iter().find(|(s, t, labels)| *s == section && t.available() && labels.contains(&label)).map(|&(_, t, _)| t)
    }
}

impl SettingsPage {
    pub(super) fn choose_topic(&mut self, topic: Topic, cx: &mut Context<Self>) {
        self.topic = Some(topic);
        self.topic_changed(cx);
    }

    fn topic_changed(&mut self, cx: &mut Context<Self>) {
        // Inline tabs should stay under the pointer when the user switches views.
        if self.section != Section::Controls {
            self.content_scroll.set_offset(Point::default());
        }
        crate::ui::find::clear();
        self.find_frames = 0;
        cx.notify();
    }

    /// Left/right when the sidebar has focus. Search results still use up/down.
    pub(super) fn step_topic(&mut self, right: bool, cx: &mut Context<Self>) -> bool {
        match self.section {
            Section::Controls => super::controls::tabs(self).step(self, right, cx),
            Section::MangoHud => super::mangohud::tabs(self).step(self, right, cx),
            _ => match self.topics() {
                Some(tabs) => tabs.step(self, right, cx),
                None => return false,
            },
        }
        true
    }

    pub(super) fn topic_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        Some(match self.section {
            Section::MangoHud => super::mangohud::tabs(self).render(cx),
            _ => self.topics()?.render(cx),
        })
    }

    fn topics(&self) -> Option<Tabs<Topic>> {
        let items = TOPICS
            .iter()
            .filter(|(s, t, _)| *s == self.section && t.available())
            .map(|&(_, t, _)| {
                let (title, icon) = t.title();
                (t, title, icon)
            })
            .collect::<Vec<_>>();
        let active = self.topic.unwrap_or(items.first()?.0);
        Some(Tabs { items, active, select: |d, t| d.topic = Some(t) })
    }
}

/// Mouse and keyboard navigation share the same list of visible tabs and selection logic.
pub(super) struct Tabs<T> {
    pub items: Vec<(T, &'static str, Icon)>,
    pub active: T,
    pub select: fn(&mut SettingsPage, T),
}

impl<T: Copy + PartialEq + 'static> Tabs<T> {
    fn step(self, d: &mut SettingsPage, right: bool, cx: &mut Context<SettingsPage>) {
        let Some(i) = self.items.iter().position(|t| t.0 == self.active) else { return };
        let len = self.items.len();
        let next = if right { (i + 1) % len } else { (i + len - 1) % len };
        (self.select)(d, self.items[next].0);
        d.topic_changed(cx);
    }

    pub(super) fn render(self, cx: &mut Context<SettingsPage>) -> Div {
        let Self { items, active, select } = self;
        let mut bar = div().flex().flex_wrap().gap_x(px(6.)).gap_y(px(4.)).border_b_1().border_color(theme::row_separator());
        for (ix, &(topic, title, mark)) in items.iter().enumerate() {
            let selected = active == topic;
            let ink = if selected { theme::accent() } else { theme::nav_text() };
            bar = bar.child(
                div()
                    .id(("settings-topic", ix))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .px(px(9.))
                    .py(px(10.))
                    .border_b_2()
                    .border_color(if selected { theme::accent() } else { theme::accent_alpha(0.) })
                    .text_size(px(14.))
                    .text_color(ink)
                    .cursor_pointer()
                    .when(selected, |d| d.font_weight(theme::W_BOLD))
                    .when(!selected, |d| d.hover(|s| s.bg(theme::ink_a(0.05))))
                    .child(icon(mark, px(16.), ink))
                    .child(title)
                    .on_click(cx.listener(move |d, _, _, cx| {
                        select(d, topic);
                        d.topic_changed(cx);
                    })),
            );
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::{Section, Topic, TOPICS};

    #[test]
    fn each_setting_has_a_single_destination_within_its_section() {
        for &(section, topic, labels) in TOPICS {
            for label in labels {
                assert_eq!(TOPICS.iter().filter(|(s, _, group)| *s == section && group.contains(label)).count(), 1, "{label}");
                if topic.available() {
                    assert_eq!(Topic::for_setting(section, label), Some(topic));
                }
            }
        }
        assert_eq!(Topic::for_setting(Section::Appearance, "Zoom"), Some(Topic::Reading));
        assert_eq!(Topic::for_setting(Section::Achievements, "Web API key"), Some(Topic::Emulators));
        assert_eq!(Topic::for_setting(Section::General, "Zoom"), None);
    }
}
