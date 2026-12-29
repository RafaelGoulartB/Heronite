//! A release's notes sorted into the parts "What's new" shows. They are the
//! text of the release on GitHub, so everything goes by its headings:
//!
//! * "Highlights" (or "What's new", "Features"): `- **Title:** text`, each
//!   with an optional picture under it (`![](https://…)`). A comment on the
//!   line above it says more of it: `<!-- main -->` opens the notes with it,
//!   large, and `<!-- icon: palette -->` picks its icon.
//! * "New official extensions", "New community extensions".
//! * "Improvements", "Fixes", "Thanks".
//! * "Download" is left out: who reads this has the app.
//! * Anything else goes under "More" with its own heading.

use super::notes::{heading, inline, take_image};

/// A line of a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    /// What it is about, or empty.
    pub title: String,
    /// The title is the part of the app a commit was for (`**settings:** …`), as
    /// the first releases listed them, and not a name to show it by.
    pub scope: bool,
    /// `@name`, for an extension someone in the community made.
    pub author: String,
    pub text: String,
    /// `https://` address of its picture.
    pub image: Option<String>,
    /// The icon its author asked for.
    pub icon: Option<String>,
    /// Its author wants the notes to open with it.
    pub main: bool,
}

/// A part of the notes under its own heading.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub text: Vec<String>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changelog {
    /// The heading of a first part with no list ("Heronite is now on
    /// Windows!"), and its text.
    pub headline: String,
    pub intro: Vec<String>,
    /// The heading of the highlights when it is not one of the usual ones.
    pub highlights_title: String,
    pub highlights: Vec<Item>,
    pub official: Vec<Item>,
    pub community: Vec<Item>,
    pub improvements: Vec<Item>,
    pub fixes: Vec<Item>,
    pub more: Vec<Section>,
    pub thanks: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Highlights,
    Official,
    Community,
    Improvements,
    Fixes,
    Thanks,
    Download,
    More,
}

impl Part {
    fn of(title: &str) -> Self {
        let title = title.to_lowercase().replace('\u{2019}', "'");
        match title.as_str() {
            "highlights" | "what's new" | "features" | "new features" => Part::Highlights,
            "improvements" => Part::Improvements,
            "fixes" | "bug fixes" => Part::Fixes,
            t if t.starts_with("download") => Part::Download,
            t if t.starts_with("thank") => Part::Thanks,
            t if t.contains("official extension") => Part::Official,
            t if t.contains("community extension") => Part::Community,
            _ => Part::More,
        }
    }
}

/// Around what a comment says of an item, while the other comments are taken out.
const MARK: char = '\u{1}';

/// Takes the comments out, but for those about an item.
fn keep_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find("-->") else { return out };
        // `<!-->` closes as it opens: there is nothing in it.
        let comment = rest.get(start + 4..start + len).unwrap_or_default().trim();
        if comment == "main" || comment.starts_with("icon:") {
            out.push(MARK);
            out.push_str(comment);
            out.push(MARK);
        }
        rest = &rest[start + len + 3..];
    }
    out.push_str(rest);
    out
}

/// What the comments of a line, and a picture in it, say of an item.
#[derive(Default)]
struct Extras {
    main: bool,
    icon: Option<String>,
    image: Option<String>,
}

impl Extras {
    /// Those of `line`, and the line without them.
    fn take(line: &str) -> (String, Self) {
        let mut extras = Extras::default();
        let mut text = String::with_capacity(line.len());
        // Every other piece is between marks.
        for (i, piece) in line.split(MARK).enumerate() {
            match piece.strip_prefix("icon:") {
                _ if i % 2 == 0 => text.push_str(piece),
                Some(name) => extras.icon = Some(name.trim().to_owned()),
                None => extras.main = true,
            }
        }
        let (text, image) = take_image(&text);
        extras.image = image;
        (text, extras)
    }

    /// Adds `more`, for what is not said yet.
    fn add(&mut self, more: Extras) {
        self.main |= more.main;
        self.icon = self.icon.take().or(more.icon);
        self.image = self.image.take().or(more.image);
    }
}

fn capitalised(text: String) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if c.is_lowercase() => c.to_uppercase().chain(chars).collect(),
        _ => text,
    }
}

/// `**Title:** text` or `**[Name](url) by @author:** text`, else all text.
fn item(line: &str) -> Item {
    if let Some((title, text)) = line.strip_prefix("**").and_then(|l| l.split_once("**")) {
        let named = title.trim_end().ends_with(':') || text.trim_start().starts_with(':');
        let text = inline(text.trim_start().trim_start_matches(':'));
        if named || !text.is_empty() {
            let title = inline(title.trim_end().trim_end_matches(':'));
            // Not a name that starts small, as in "eGPU".
            let scope = !title.is_empty() && !title.contains(|c: char| c.is_whitespace() || c.is_uppercase());
            let (title, author) = match title.rsplit_once(" by @") {
                Some((name, author)) => (name.to_owned(), format!("@{author}")),
                None => (title, String::new()),
            };
            return Item { title: capitalised(title), scope, author, text: capitalised(text), ..Item::default() };
        }
    }
    Item { text: capitalised(inline(line)), ..Item::default() }
}

/// The parts of the text, one for each heading, and what comes before them.
fn sections(markdown: &str) -> (Section, Vec<Section>) {
    let mut before = Section::default();
    let mut all: Vec<Section> = Vec::new();
    // Said on a line above the item it is for.
    let mut above = Extras::default();
    // How far in the last item of the list starts.
    let mut depth = 0;
    for raw in keep_marks(markdown).lines() {
        let (line, extras) = Extras::take(raw);
        let indent = raw.len() - raw.trim_start().len();
        let line = line.trim();
        if line.starts_with('#') {
            above = Extras::default();
            let title = heading(line);
            if !title.is_empty() {
                all.push(Section { title, ..Section::default() });
            }
            continue;
        }
        let section = all.last_mut().unwrap_or(&mut before);
        let bullet = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "));
        // A list inside an item is part of what it says.
        let inside = section.items.last_mut().filter(|_| bullet.is_some() && indent > depth);
        if let (Some(item), Some(text)) = (inside, bullet) {
            if !item.text.is_empty() {
                item.text.push('\n');
            }
            item.text.push_str("\u{2022} ");
            item.text.push_str(&inline(text));
        } else if let Some(text) = bullet {
            depth = indent;
            section.items.push(item(text));
            above.add(extras);
            let Extras { main, icon, image } = std::mem::take(&mut above);
            let last = section.items.last_mut().expect("just added");
            (last.main, last.icon, last.image) = (main, icon, image);
            continue;
        } else if !line.is_empty() && !line.starts_with(['|', '<']) && !line.starts_with("---") {
            let text = inline(line);
            match section.items.last_mut().filter(|_| indent > depth) {
                Some(item) => {
                    item.text.push(' ');
                    item.text.push_str(&text);
                }
                // The invitation closing every release: the dialog has its own.
                None if text.starts_with("Enjoying Heronite?") => {}
                None => section.text.push(text),
            }
        }
        // Indented or in its text, it is about the item before; a picture always is.
        match section.items.last_mut() {
            Some(item) => {
                item.image = item.image.take().or(extras.image);
                if indent > depth {
                    item.main |= extras.main;
                    item.icon = item.icon.take().or(extras.icon);
                } else {
                    above.add(Extras { image: None, ..extras });
                }
            }
            None => above.add(extras),
        }
    }
    (before, all)
}

impl Item {
    /// It has a name of its own.
    fn named(&self) -> bool {
        !self.title.is_empty() && !self.scope
    }
}

/// Most of the items have a name.
fn titled(items: &[Item]) -> bool {
    !items.is_empty() && items.iter().filter(|i| i.named()).count() * 2 >= items.len()
}

/// The line that says where to install extensions: the dialog has a button.
fn says_where(item: &Item) -> bool {
    item.title.is_empty() && item.text.contains("Add-ons")
}

/// What a list says, with the paragraphs written instead of it, or before it.
fn lines(s: Section) -> impl Iterator<Item = Item> {
    s.text.into_iter().map(|text| Item { text, ..Item::default() }).chain(s.items)
}

/// The same as text.
fn paragraphs(s: Section) -> impl Iterator<Item = String> {
    s.text.into_iter().chain(s.items.into_iter().map(|i| if i.title.is_empty() { i.text } else { format!("{}: {}", i.title, i.text) }))
}

impl Changelog {
    pub fn parse(markdown: &str) -> Self {
        let (before, sections) = sections(markdown);
        let mut log = Changelog::default();
        // Before the headings there is only what to download, except in notes with no heading at all.
        if sections.is_empty() {
            log.intro = before.text;
            log.highlights = before.items;
            return log;
        }
        for (i, s) in sections.into_iter().enumerate() {
            match Part::of(&s.title) {
                Part::Highlights => {
                    log.intro.extend(s.text);
                    log.highlights.extend(s.items);
                }
                Part::Official => log.official.extend(lines(s).filter(|i| !says_where(i))),
                Part::Community => log.community.extend(lines(s).filter(|i| !says_where(i))),
                Part::Improvements => log.improvements.extend(lines(s)),
                Part::Fixes => log.fixes.extend(lines(s)),
                Part::Thanks => log.thanks.extend(paragraphs(s)),
                Part::Download => {}
                Part::More if i == 0 && s.items.is_empty() => {
                    log.headline = s.title;
                    log.intro = s.text;
                }
                Part::More if s.items.is_empty() && s.text.is_empty() => {}
                Part::More => log.more.push(s),
            }
        }
        // A release without highlights opens on what comes closest to them.
        if log.highlights.is_empty() {
            if let Some(at) = log.more.iter().position(|s| titled(&s.items)) {
                let s = log.more.remove(at);
                log.highlights_title = s.title;
                log.intro.extend(s.text);
                log.highlights = s.items;
            }
        }
        log
    }

    /// The highlights are things with a name, not a plain list.
    pub fn named(&self) -> bool {
        titled(&self.highlights) || self.cover().is_some()
    }

    /// The highlight that opens the notes, large: the one its author chose, else the first with a picture. Without either none stands out.
    pub fn cover(&self) -> Option<usize> {
        let first = |f: fn(&Item) -> bool| self.highlights.iter().position(f);
        first(|i| i.main && !i.title.is_empty()).or_else(|| first(|i| i.named() && i.image.is_some()))
    }

    pub fn is_empty(&self) -> bool {
        *self == Changelog::default()
    }

    /// Nothing but the lists shown folded.
    pub fn only_folds(&self) -> bool {
        self.intro.is_empty() && self.highlights.is_empty() && self.official.is_empty() && self.community.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTES: &str = "**Linux:** `Heronite-x86_64.AppImage` runs anywhere.

## ✨ Highlights

- **Animated covers:** bring your library to life ([1a2b3c4](https://x/1a2b3c4))
- **Recomps:** browse and install <!-- icon: download -->

  ![Recomps](https://x/recomps.webp)
- **A fresh look:** redesigned Settings
  and Downloads

## 🧩 New official extensions

- **Viewer Mode:** your library without Play
- Install them from **☰ → Add-ons**

## 🧩 New community extensions

- **[Custom Importer](https://x/y) by @TIGamingTV:** import a game

## 🛠 Improvements

- Drag pinned tabs

## 🐛 Fixes

- Steam backgrounds load again

## ⚡ Performance

- Faster startup

## 📥 Download

| Download | Details |
|:---|:---|
| [Linux](https://x) | Any distro |

The Windows files are not code-signed yet.

## 💜 Thanks

Thanks to @Arda501!

**Enjoying Heronite?** [Star it on GitHub](https://x).";

    #[test]
    fn each_part_goes_by_its_heading() {
        let log = Changelog::parse(NOTES);
        assert_eq!(log.highlights.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["Animated covers", "Recomps", "A fresh look"]);
        assert_eq!(log.highlights[0].text, "Bring your library to life");
        assert_eq!(log.highlights[1].image.as_deref(), Some("https://x/recomps.webp"));
        assert_eq!(log.highlights[1].icon.as_deref(), Some("download"));
        assert_eq!(log.highlights[1].text, "Browse and install");
        assert_eq!(log.highlights[2].text, "Redesigned Settings and Downloads");
        assert_eq!(log.official.len(), 1, "where to install them is the dialog's button");
        assert_eq!((log.community[0].title.as_str(), log.community[0].author.as_str()), ("Custom Importer", "@TIGamingTV"));
        assert_eq!((log.improvements.len(), log.fixes.len()), (1, 1));
        assert_eq!(log.more.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Performance"], "not Download");
        assert_eq!(log.thanks, ["Thanks to @Arda501!"]);
        assert!(log.intro.is_empty() && log.headline.is_empty());
    }

    #[test]
    fn the_cover_is_the_highlight_chosen_else_the_first_with_a_picture() {
        assert_eq!(Changelog::parse(NOTES).cover(), Some(1));
        let plain = Changelog::parse(&NOTES.replace("https://x/recomps", "http://x/recomps"));
        assert_eq!((plain.cover(), plain.named()), (None, true), "only https, and no other takes its place");
        let main = Changelog::parse(&NOTES.replace("- **A fresh", "<!-- main -->\n<!-- icon: tv -->\n- **A fresh"));
        assert_eq!(main.cover(), Some(2), "before the one with a picture");
        assert_eq!((main.highlights[2].icon.as_deref(), main.highlights[1].icon.as_deref()), (Some("tv"), Some("download")));
        for at in ["- **Two:** b <!-- main -->", "- **Two:** b\n  <!-- main -->", "<!-- main -->\n\n- **Two:** b"] {
            assert_eq!(Changelog::parse(&format!("## Highlights\n- **One:** a\n{at}\n- **Three:** c")).cover(), Some(1), "{at}");
        }
        let first = Changelog::parse("## Highlights\n<!-- main -->\n- **One:** a\n- **Two:** b");
        assert_eq!((first.cover(), first.highlights[0].text.as_str()), (Some(0), "A"));
        let above = "## Highlights\n![](https://x/a.png)\n- **One:** a\n- **Two:** b";
        assert_eq!(Changelog::parse(above).highlights[0].image.as_deref(), Some("https://x/a.png"));
        assert_eq!(Changelog::parse("## Highlights\n- one\n- two").cover(), None);
    }

    #[test]
    fn a_release_without_highlights_opens_on_its_first_titled_list() {
        let log = Changelog::parse(
            "# 🪟 Heronite is now on Windows!\nThe same library.\n## What works on Windows\n- **Stores:** Steam and Epic\n## ✨ Also new\n- Window controls",
        );
        assert_eq!((log.headline.as_str(), log.intro.as_slice()), ("Heronite is now on Windows!", &["The same library.".to_owned()][..]));
        assert_eq!((log.highlights_title.as_str(), log.highlights.len()), ("What works on Windows", 1));
        assert_eq!(log.more[0].title, "Also new");
        assert!(Changelog::parse("### Bug fixes\n- One").only_folds());
    }

    #[test]
    fn a_list_inside_an_item_is_part_of_it() {
        let log =
            Changelog::parse("## Highlights\n- **Cloud:**\n  - Syncs your library\n  - Sends backups\n- **Flatpak:** a bundle\n  - to try");
        assert_eq!(log.highlights.len(), 2);
        assert_eq!((log.highlights[0].title.as_str(), log.highlights[0].text.as_str()), ("Cloud", "• Syncs your library\n• Sends backups"));
        assert_eq!(log.highlights[1].text, "A bundle\n• to try");
    }

    #[test]
    fn a_list_of_commits_has_no_cover() {
        let log =
            Changelog::parse("### ✨ Features\n- **settings:** One FPS limit ([1a2b3c4](https://x))\n- **launch:** Actions next to Play");
        assert_eq!((log.highlights[0].title.as_str(), log.highlights[0].text.as_str()), ("Settings", "One FPS limit"));
        assert_eq!(log.cover(), None);
        let docs = Changelog::parse("### Bug fixes\n- **app:** A fix\n### Documentation\n- **readme:** A line");
        assert!(docs.only_folds(), "a commit's part is no highlight");
    }

    #[test]
    fn notes_without_headings_or_with_nothing_still_read() {
        assert_eq!(Changelog::parse("First public release. See the [README](https://x).").intro, ["First public release. See the README."]);
        assert!(Changelog::parse("").is_empty());
        assert!(Changelog::parse("<!-- never closed").is_empty());
        for odd in ["<!-->", "<!--->", "é<!-->é", "<!----><!--"] {
            let _ = Changelog::parse(&format!("## Highlights\n{odd}\n- **Ação:** é {odd}"));
        }
        assert_eq!(Changelog::parse("## Highlights\n<!-->\n- **One:** a").highlights.len(), 1);
        let prose = Changelog::parse("## Fixes\nSteam covers load again.\n## Thanks\n- @someone\n- **@other:** the translation");
        assert_eq!(
            (prose.fixes[0].text.as_str(), prose.thanks.as_slice()),
            ("Steam covers load again.", &["@someone".to_owned(), "@other: The translation".into()][..])
        );
        let small = Changelog::parse("## Highlights\n<!-- main -->\n- **eGPU:** a\n- **Two:** b\n  ![](https://x/2.png)");
        assert_eq!(small.cover(), Some(0), "what its author chose comes first");
        assert!(Changelog::parse("## Highlights\n\n## Download\n- a file").is_empty());
    }
}
