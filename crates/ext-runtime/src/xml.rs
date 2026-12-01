//! `ctx.xml.parse(text)`: a read-only XML document (an RSS or Atom feed, an
//! API's answer) the script asks with paths. Read with `quick-xml`: no DTD
//! is read and no entity it declares is expanded (only the five of XML and
//! character references), so a document is never larger than its text.
//! The documents stay on the host side; a script holds handles.
//!
//! A node (the document too) has `name()`, `text(path?)`, `attr(path,
//! name)` or `attr(name)`, `all(path)` and `children()`. A path is element
//! names joined by `/` (`channel/item`, `media:content`, `*` for any): the
//! first name is looked for at any depth under the node, each next one
//! among the children of the one before. Names are matched as written,
//! prefix included.

use std::cell::RefCell;
use std::rc::Rc;

use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Function, Object, Value};

use crate::convert::text_within;
use crate::type_error;

/// A document larger than this is refused.
const MAX_XML: usize = 4 * 1024 * 1024;
/// Documents parsed until the next reset, and their bytes together: they
/// stay in the host's memory, outside the engine's limit.
const MAX_DOCS: usize = 8;
const MAX_PARSED: usize = 8 * 1024 * 1024;
/// Elements of those documents together.
const MAX_ELEMENTS: usize = 200_000;
/// Elements nested in one another.
const MAX_DEPTH: usize = 256;
/// Nodes `all` returns at most.
const MAX_ALL: usize = 500;
/// Handles held until the next reset.
const MAX_NODES: usize = 20_000;
/// Bytes of a path.
const MAX_PATH: usize = 512;

enum Content {
    Element(usize),
    Text(String),
}

struct Element {
    /// As written (`media:content`); `""` for the document.
    name: String,
    attrs: Vec<(String, String)>,
    content: Vec<Content>,
}

/// A parsed document: its elements, the document itself first.
struct Doc {
    elements: Vec<Element>,
}

impl Doc {
    fn children(&self, el: usize) -> impl Iterator<Item = usize> + '_ {
        self.elements[el].content.iter().filter_map(|c| match c {
            Content::Element(i) => Some(*i),
            Content::Text(_) => None,
        })
    }

    /// The elements under `el` at any depth, in document order.
    fn descendants(&self, el: usize, out: &mut Vec<usize>) {
        let mut stack: Vec<usize> = self.children(el).collect();
        stack.reverse();
        while let Some(i) = stack.pop() {
            out.push(i);
            let at = stack.len();
            stack.extend(self.children(i));
            stack[at..].reverse();
        }
    }

    /// The matches of `path` under `el`, at most `max`.
    fn find(&self, el: usize, path: &[&str], max: usize) -> Vec<usize> {
        let matches = |i: usize, step: &str| step == "*" || self.elements[i].name == step;
        let Some((first, rest)) = path.split_first() else { return vec![el] };
        let mut under = Vec::new();
        self.descendants(el, &mut under);
        let mut found: Vec<usize> = under.into_iter().filter(|i| matches(*i, first)).collect();
        for step in rest {
            found = found.iter().flat_map(|i| self.children(*i).filter(|c| matches(*c, step)).collect::<Vec<_>>()).collect();
        }
        found.truncate(max);
        found
    }

    fn text(&self, el: usize, out: &mut String) {
        for c in &self.elements[el].content {
            match c {
                Content::Text(t) => out.push_str(t),
                Content::Element(i) => self.text(*i, out),
            }
        }
    }
}

/// The documents parsed since the last reset and the nodes handed to the
/// script.
#[derive(Default)]
pub struct XmlDocs {
    docs: Vec<Doc>,
    nodes: Vec<(usize, usize)>,
    bytes: usize,
    elements: usize,
    /// Bumped by `reset`: a handle made before reads nothing.
    generation: u64,
}

impl XmlDocs {
    /// Drops every document and handle, and starts the budgets again.
    pub fn reset(&mut self) {
        *self = Self { generation: self.generation + 1, ..Self::default() };
    }

    fn node(&self, generation: u64, handle: usize) -> Option<(&Doc, usize)> {
        if generation != self.generation {
            return None;
        }
        let (doc, el) = *self.nodes.get(handle)?;
        Some((self.docs.get(doc)?, el))
    }

    fn add(&mut self, doc: usize, el: usize) -> Option<usize> {
        (self.nodes.len() < MAX_NODES).then(|| {
            self.nodes.push((doc, el));
            self.nodes.len() - 1
        })
    }
}

/// The text a general reference stands for (`&amp;`, `&#8217;`); `None`
/// for one a DTD would declare, which is left out.
fn reference(r: &BytesRef<'_>) -> Result<Option<String>, String> {
    if let Some(c) = r.resolve_char_ref().map_err(|e| e.to_string())? {
        return Ok(Some(c.to_string()));
    }
    Ok(match r.decode().map_err(|e| e.to_string())?.as_ref() {
        "amp" => Some("&".into()),
        "lt" => Some("<".into()),
        "gt" => Some(">".into()),
        "quot" => Some("\"".into()),
        "apos" => Some("'".into()),
        _ => None,
    })
}

fn element(e: &BytesStart<'_>) -> Result<Element, String> {
    let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
    let mut attrs = Vec::new();
    for a in e.attributes() {
        let a = a.map_err(|e| e.to_string())?;
        let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
        let value = a.normalized_value(XmlVersion::Implicit1_0).map_err(|e| e.to_string())?.into_owned();
        attrs.push((key, value));
    }
    Ok(Element { name, attrs, content: Vec::new() })
}

/// `text` read as a document of at most `max_elements` elements.
fn read(text: &str, max_elements: usize) -> Result<Doc, String> {
    let mut reader = Reader::from_str(text);
    let mut doc = Doc { elements: vec![Element { name: String::new(), attrs: Vec::new(), content: Vec::new() }] };
    let mut open = vec![0usize];
    let add = |doc: &mut Doc, open: &[usize], el: Element| -> Result<usize, String> {
        if doc.elements.len() > max_elements {
            return Err("too many elements".into());
        }
        doc.elements.push(el);
        let i = doc.elements.len() - 1;
        let parent = *open.last().unwrap_or(&0);
        doc.elements[parent].content.push(Content::Element(i));
        Ok(i)
    };
    let push_text = |doc: &mut Doc, open: &[usize], t: String| {
        if t.is_empty() {
            return;
        }
        let parent = *open.last().unwrap_or(&0);
        match doc.elements[parent].content.last_mut() {
            Some(Content::Text(prev)) => prev.push_str(&t),
            _ => doc.elements[parent].content.push(Content::Text(t)),
        }
    };
    loop {
        let at = reader.buffer_position();
        let event = reader.read_event().map_err(|e| format!("not well-formed XML at byte {at}: {e}"))?;
        match event {
            Event::Start(e) => {
                if open.len() > MAX_DEPTH {
                    return Err(format!("elements nested deeper than {MAX_DEPTH}"));
                }
                let i = add(&mut doc, &open, element(&e)?)?;
                open.push(i);
            }
            Event::Empty(e) => {
                add(&mut doc, &open, element(&e)?)?;
            }
            Event::End(_) => {
                open.pop();
            }
            Event::Text(e) => push_text(&mut doc, &open, e.xml10_content().map_err(|e| e.to_string())?.into_owned()),
            Event::CData(e) => push_text(&mut doc, &open, e.decode().map_err(|e| e.to_string())?.into_owned()),
            Event::GeneralRef(r) => {
                if let Some(t) = reference(&r)? {
                    push_text(&mut doc, &open, t);
                }
            }
            Event::Eof => break,
            // Declarations, comments, processing instructions, the DTD.
            _ => {}
        }
    }
    if open.len() > 1 {
        let name = &doc.elements[open[open.len() - 1]].name;
        return Err(format!("the XML ends before <{name}> does"));
    }
    if doc.elements.len() == 1 {
        return Err("no element in the document".into());
    }
    Ok(doc)
}

/// The `xml` object of `ctx`: `{ parse(text) }`, its documents in `docs`.
pub fn api<'js>(ctx: &Ctx<'js>, docs: &Rc<RefCell<XmlDocs>>) -> rquickjs::Result<Object<'js>> {
    let xml = Object::new(ctx.clone())?;
    let d = docs.clone();
    xml.set("parse", Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: rquickjs::String<'js>| parse(&ctx, &d, &text))?)?;
    Ok(xml)
}

fn parse<'js>(ctx: &Ctx<'js>, docs: &Rc<RefCell<XmlDocs>>, text: &rquickjs::String<'js>) -> rquickjs::Result<Value<'js>> {
    let text = text_within(text, MAX_XML)?.ok_or_else(|| type_error(ctx, "the document is too large"))?;
    let (generation, handle) = {
        let mut docs = docs.borrow_mut();
        if docs.docs.len() >= MAX_DOCS {
            return Err(type_error(ctx, &format!("more than {MAX_DOCS} XML documents at once")));
        }
        if docs.bytes + text.len() > MAX_PARSED {
            return Err(type_error(ctx, "the XML documents parsed are too large together"));
        }
        let doc = read(&text, MAX_ELEMENTS - docs.elements).map_err(|e| type_error(ctx, &e))?;
        docs.bytes += text.len();
        docs.elements += doc.elements.len();
        docs.docs.push(doc);
        let index = docs.docs.len() - 1;
        (docs.generation, docs.add(index, 0))
    };
    match handle {
        Some(h) => node_object(ctx, docs, generation, h),
        None => Err(type_error(ctx, "too many XML nodes at once")),
    }
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `path` split into its names, or a `TypeError`.
fn steps<'a>(ctx: &Ctx<'_>, path: &'a str) -> rquickjs::Result<Vec<&'a str>> {
    let steps: Vec<&str> = path.split('/').collect();
    if path.len() > MAX_PATH || steps.iter().any(|s| s.is_empty() || s.chars().any(|c| c.is_whitespace() || c.is_control())) {
        return Err(type_error(ctx, &format!("invalid path \"{}\"", path.chars().take(80).collect::<String>())));
    }
    Ok(steps)
}

/// The first match of `path` under the node, or the node itself without one.
fn pick(ctx: &Ctx<'_>, doc: &Doc, el: usize, path: Option<&str>) -> rquickjs::Result<Option<usize>> {
    match path {
        None => Ok(Some(el)),
        Some(p) => Ok(doc.find(el, &steps(ctx, p)?, 1).first().copied()),
    }
}

/// Handles for `found`, the elements of document `doc` of the node `of`.
fn handles<'js>(
    ctx: &Ctx<'js>,
    docs: &Rc<RefCell<XmlDocs>>,
    generation: u64,
    of: usize,
    found: impl FnOnce(&Doc, usize) -> rquickjs::Result<Vec<usize>>,
) -> rquickjs::Result<Array<'js>> {
    let made: Vec<usize> = {
        let mut d = docs.borrow_mut();
        let Some((doc, el)) = d.node(generation, of) else { return Array::new(ctx.clone()) };
        let ids = found(doc, el)?;
        let index = d.nodes[of].0;
        ids.into_iter().map_while(|id| d.add(index, id)).collect()
    };
    let out = Array::new(ctx.clone())?;
    for (i, handle) in made.into_iter().enumerate() {
        out.set(i, node_object(ctx, docs, generation, handle)?)?;
    }
    Ok(out)
}

fn node_object<'js>(ctx: &Ctx<'js>, docs: &Rc<RefCell<XmlDocs>>, generation: u64, handle: usize) -> rquickjs::Result<Value<'js>> {
    let obj = Object::new(ctx.clone())?;

    let d = docs.clone();
    let name = Function::new(ctx.clone(), move || -> Option<String> {
        let docs = d.borrow();
        docs.node(generation, handle).map(|(doc, el)| doc.elements[el].name.clone())
    })?;
    obj.set("name", name)?;

    let d = docs.clone();
    let text = Function::new(ctx.clone(), move |ctx: Ctx<'js>, path: Opt<String>| -> rquickjs::Result<Option<String>> {
        let docs = d.borrow();
        let Some((doc, el)) = docs.node(generation, handle) else { return Ok(None) };
        Ok(pick(&ctx, doc, el, path.0.as_deref())?.map(|i| {
            let mut out = String::new();
            doc.text(i, &mut out);
            squash(&out)
        }))
    })?;
    obj.set("text", text)?;

    let d = docs.clone();
    let attr = Function::new(ctx.clone(), move |ctx: Ctx<'js>, a: String, b: Opt<String>| -> rquickjs::Result<Option<String>> {
        let docs = d.borrow();
        let Some((doc, el)) = docs.node(generation, handle) else { return Ok(None) };
        let (path, name) = match b.0 {
            Some(name) => (Some(a.as_str()), name),
            None => (None, a.clone()),
        };
        Ok(pick(&ctx, doc, el, path)?.and_then(|i| doc.elements[i].attrs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())))
    })?;
    obj.set("attr", attr)?;

    let d = docs.clone();
    let all = Function::new(ctx.clone(), move |ctx: Ctx<'js>, path: String| -> rquickjs::Result<Array<'js>> {
        let steps = steps(&ctx, &path)?;
        handles(&ctx, &d, generation, handle, |doc, el| Ok(doc.find(el, &steps, MAX_ALL)))
    })?;
    obj.set("all", all)?;

    let d = docs.clone();
    let children = Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<Array<'js>> {
        handles(&ctx, &d, generation, handle, |doc, el| Ok(doc.children(el).take(MAX_ALL).collect()))
    })?;
    obj.set("children", children)?;
    Ok(obj.into_value())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE rss [<!ENTITY boom "lol">]>
<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/">
  <channel>
    <title>Game  news</title>
    <item>
      <title>First &amp; best</title>
      <link>https://example.org/1</link>
      <description><![CDATA[<p>Hello <b>world</b></p>]]></description>
      <media:content url="https://example.org/1.jpg" medium="image"/>
      <enclosure url="https://example.org/1.mp3" type="audio/mpeg" />
    </item>
    <item>
      <title>Second &#8217;s &boom;</title>
      <link>https://example.org/2</link>
    </item>
  </channel>
</rss>"#;

    #[test]
    fn a_feed_reads_by_paths() {
        let doc = read(FEED, MAX_ELEMENTS).unwrap();
        let items = doc.find(0, &["item"], MAX_ALL);
        assert_eq!(items.len(), 2);
        assert_eq!(doc.find(0, &["channel", "item"], MAX_ALL), items);
        let text = |el: usize| {
            let mut out = String::new();
            doc.text(el, &mut out);
            squash(&out)
        };
        assert_eq!(text(doc.find(items[0], &["title"], 1)[0]), "First & best");
        assert_eq!(text(doc.find(items[1], &["title"], 1)[0]), "Second \u{2019}s", "an entity of the DTD is left out");
        assert_eq!(text(doc.find(items[0], &["description"], 1)[0]), "<p>Hello <b>world</b></p>");
        let media = doc.find(items[0], &["media:content"], 1)[0];
        assert_eq!(doc.elements[media].attrs[0], ("url".to_owned(), "https://example.org/1.jpg".to_owned()));
        assert_eq!(doc.find(0, &["rss", "*"], MAX_ALL).len(), 1);
        assert_eq!(doc.find(0, &["channel", "title"], MAX_ALL).len(), 1, "children only after the first name");
        assert_eq!(doc.find(0, &["title"], 2).len(), 2, "capped");
    }

    #[test]
    fn a_document_that_is_not_whole_is_refused() {
        assert!(read("<a><b></a>", MAX_ELEMENTS).is_err());
        assert!(read("<a><b>", MAX_ELEMENTS).err().unwrap().contains("ends before <b>"));
        assert!(read("just text", MAX_ELEMENTS).is_err());
        assert!(read(&"<a>".repeat(MAX_DEPTH + 2), MAX_ELEMENTS).err().unwrap().contains("deeper"));
        assert!(read(&format!("<r>{}</r>", "<x/>".repeat(50)), 10).err().unwrap().contains("too many"));
    }
}
