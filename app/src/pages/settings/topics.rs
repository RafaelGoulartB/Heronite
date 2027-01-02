//! Subdivide the longest desktop forms without adding stops to the sidebar.
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_platform::{supported, Feature};

use super::{search::TOPICS, Section, SettingsPage};
use crate::icons::Icon;
use crate::ui::controls::icon_tabs;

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
    Moments,
    Options,
    Favourites,
    Hidden,
    Panel,
    Shortcuts,
    Audio,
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
            Self::Moments => (heronite_i18n::trc!("achievements", "Moments"), Icon::PhotoCamera),
            Self::Alerts => (tr!("How they show"), Icon::Visibility),
            Self::Options => (tr!("Options"), Icon::Tune),
            Self::Favourites => (tr!("Favourites"), Icon::Favorite),
            Self::Hidden => (tr!("Hidden games"), Icon::VisibilityOff),
            Self::Panel => (tr!("Panel"), Icon::ViewSidebar),
            Self::Audio => (tr!("Audio"), Icon::VolumeUp),
            Self::Shortcuts => (tr!("Buttons and keys"), Icon::Keyboard),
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

/// A tab of the header: a section of the item on screen, or one of its topics.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Place {
    pub section: Section,
    pub topic: Option<Topic>,
}

impl SettingsPage {
    pub(super) fn choose_topic(&mut self, topic: Topic, cx: &mut Context<Self>) {
        self.topic = Some(topic);
        self.topic_changed(cx);
    }

    fn topic_changed(&mut self, cx: &mut Context<Self>) {
        // The controller's tabs are in the page: they stay under the pointer.
        if self.section != Section::Controls {
            self.content_scroll.set_offset(Point::default());
        }
        self.library.tab_left();
        crate::ui::find::clear();
        self.find_frames = 0;
        cx.notify();
    }

    /// Left/right when the sidebar has focus. Search results still use up/down.
    pub(super) fn step_topic(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.section {
            Section::Controls => super::controls::tabs(self).step(self, right, window, cx),
            Section::MangoHud => super::mangohud::tabs(self).step(self, right, window, cx),
            _ => match self.places() {
                Some(tabs) => tabs.step(self, right, window, cx),
                None => return false,
            },
        }
        true
    }

    /// The header's tabs, when the item on screen has more than one place.
    pub(super) fn topic_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        Some(self.places()?.render(cx))
    }

    /// Opens `place`, as a click on its tab does.
    pub(super) fn open_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.select(place.section, window, cx);
        self.topic = place.topic;
    }

    fn places(&self) -> Option<Tabs<Place>> {
        let mut items = Vec::new();
        for section in self.section.family() {
            let topics = TOPICS.iter().filter(|(s, t, _)| *s == section && t.available()).map(|&(_, t, _)| t);
            let before = items.len();
            items.extend(topics.map(|t| {
                let (title, icon) = t.title();
                let title = self.library.tab_label(t).unwrap_or_else(|| title.into());
                (Place { section, topic: Some(t) }, title, icon)
            }));
            if items.len() == before {
                let (title, icon) = section.tab();
                items.push((Place { section, topic: None }, title.into(), icon));
            }
        }
        if items.len() < 2 {
            return None;
        }
        // Without a topic chosen, the section's first one is on screen.
        let active = items.iter().map(|i| i.0).find(|p| p.section == self.section && (self.topic.is_none() || p.topic == self.topic))?;
        Some(Tabs { items, active, select: |d, p, window, cx| d.open_place(p, window, cx) })
    }
}

/// Mouse and keyboard navigation share the same list of visible tabs and selection logic.
pub(super) struct Tabs<T> {
    pub items: Vec<(T, SharedString, Icon)>,
    pub active: T,
    pub select: fn(&mut SettingsPage, T, &mut Window, &mut Context<SettingsPage>),
}

impl<T: Copy + PartialEq + 'static> Tabs<T> {
    fn step(self, d: &mut SettingsPage, right: bool, window: &mut Window, cx: &mut Context<SettingsPage>) {
        let Some(i) = self.items.iter().position(|t| t.0 == self.active) else { return };
        let len = self.items.len();
        let next = if right { (i + 1) % len } else { (i + len - 1) % len };
        (self.select)(d, self.items[next].0, window, cx);
        d.topic_changed(cx);
    }

    pub(super) fn render(self, cx: &mut Context<SettingsPage>) -> Div {
        let Self { items, active, select } = self;
        let page = cx.entity().downgrade();
        icon_tabs("settings-topic", &items, active, move |place, window, cx| {
            if place == active {
                return;
            }
            page.update(cx, |d, cx| {
                select(d, place, window, cx);
                d.topic_changed(cx);
            })
            .ok();
        })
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
