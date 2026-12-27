//! Expand local components before the usual widget, style, shell and asset
//! checks. Substitutions are attribute values only. They never become XML.
use std::borrow::Cow;
use std::collections::BTreeMap;

use super::{MAX_DEPTH, MAX_LAYOUT_BYTES, MAX_NODES};

type Source<'a> = roxmltree::Node<'a, 'a>;

/// Keep the original XML node for diagnostics, even inside a component.
pub(super) struct Element<'a> {
    source: Source<'a>,
    caller: Option<Source<'a>>,
    pub attrs: Vec<(roxmltree::Attribute<'a, 'a>, Cow<'a, str>)>,
    pub children: Vec<Self>,
}

impl Element<'_> {
    pub fn at(&self) -> String {
        match self.caller {
            Some(site) => format!("{} (from {})", position(self.source), position(site)),
            None => position(self.source),
        }
    }

    pub fn tag(&self) -> &str {
        self.source.tag_name().name()
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| a.namespace().is_none() && a.name() == name).map(|(_, v)| v.as_ref())
    }
}

fn position(node: Source<'_>) -> String {
    let pos = node.document().text_pos_at(node.range().start);
    format!("<{}> at line {}", node.tag_name().name(), pos.row)
}

fn error(node: Source<'_>, reason: impl std::fmt::Display) -> String {
    format!("{}: {reason}", position(node))
}

fn elements(node: Source<'_>) -> impl Iterator<Item = Source<'_>> {
    node.children().filter(|n| n.is_element())
}

fn check(node: Source<'_>) -> Result<(), String> {
    if node.tag_name().namespace().is_some() {
        return Err(error(node, "is not a layout tag"));
    }
    if node.children().any(|c| c.is_text() && c.text().is_some_and(|s| !s.trim().is_empty())) {
        return Err(error(node, "can't hold text (use <text value=\"...\"/>)"));
    }
    Ok(())
}

fn valid(name: &str) -> bool {
    (1..=40).contains(&name.len()) && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

struct Definition<'a> {
    node: Source<'a>,
    params: BTreeMap<&'a str, Option<&'a str>>,
    slot: bool,
    used: bool,
}

fn definitions<'a>(root: Source<'a>, api: u32) -> Result<BTreeMap<&'a str, Definition<'a>>, String> {
    let mut defs = BTreeMap::new();
    let mut containers = elements(root).filter(|n| n.has_tag_name("defs"));
    let Some(container) = containers.next() else { return Ok(defs) };
    if api < 2 {
        return Err(error(container, "components need api = 2 in theme.toml"));
    }
    check(container)?;
    if container.attributes().len() != 0 || containers.next().is_some() {
        return Err(error(container, "use one <defs> without attributes"));
    }
    for node in elements(container) {
        check(node)?;
        if !node.has_tag_name("component") || elements(node).next().is_none() {
            return Err(error(node, "<defs> holds <component> elements, each with a body"));
        }
        let id = node.attribute("id").filter(|id| valid(id)).ok_or_else(|| error(node, "needs an id of 1 to 40 [a-z0-9_-] characters"))?;
        let mut params = BTreeMap::new();
        let mut declare = |name: &'a str, default: Option<&'a str>| {
            if !valid(name) || name == "component" || params.insert(name, default).is_some() {
                return Err(error(node, format!("invalid or repeated parameter \"{name}\"")));
            }
            Ok(())
        };
        for name in node.attribute("params").unwrap_or("").split_ascii_whitespace() {
            declare(name, None)?;
        }
        for a in node.attributes() {
            if a.namespace().is_some() {
                return Err(error(node, "parameters cannot have namespaces"));
            }
            if !matches!(a.name(), "id" | "params") {
                declare(a.name(), Some(a.value()))?;
            }
        }
        let slots = node.descendants().filter(|n| n.has_tag_name("slot")).count();
        if slots > 1 {
            return Err(error(node, "a component can have only one <slot/>"));
        }
        let def = Definition { node, params, slot: slots == 1, used: false };
        if defs.insert(id, def).is_some() {
            return Err(error(node, format!("two components are \"{id}\"")));
        }
    }
    Ok(defs)
}

/// A slot expands its caller's children in the caller's scope. Nesting two
/// independent uses of a frame is fine. Recursing through its definition isn't.
struct Scope<'a, 's> {
    call: Source<'a>,
    args: BTreeMap<&'a str, Cow<'a, str>>,
    parent: Option<&'s Scope<'a, 's>>,
}

/// Count even forwarded arguments, before copying any substituted bytes.
/// This also bounds intermediate values that never reach a visible node.
fn charge(left: &mut usize, n: usize) -> Result<(), String> {
    *left = left.checked_sub(n).ok_or_else(|| format!("expanded layout exceeds {} KiB", MAX_LAYOUT_BYTES / 1024))?;
    Ok(())
}

fn value<'a>(raw: &'a str, scope: Option<&Scope<'a, '_>>, left: &mut usize) -> Result<Cow<'a, str>, String> {
    let Some(scope) = scope.filter(|_| raw.contains("{param.")) else {
        charge(left, raw.len())?;
        return Ok(Cow::Borrowed(raw));
    };
    let mut text = String::new();
    let mut rest = raw;
    while let Some((literal, param)) = rest.split_once("{param.") {
        let (name, tail) = param.split_once('}').ok_or("unfinished {param.} reference")?;
        let arg = scope.args.get(name).ok_or_else(|| format!("unknown component parameter \"{name}\""))?;
        charge(left, literal.len() + arg.len())?;
        text.push_str(literal);
        text.push_str(arg);
        rest = tail;
    }
    charge(left, rest.len())?;
    text.push_str(rest);
    Ok(Cow::Owned(text))
}

struct Expansion<'a> {
    defs: BTreeMap<&'a str, Definition<'a>>,
    bytes_left: usize,
    calls: usize,
    nodes: usize,
}

impl<'a> Expansion<'a> {
    fn element(&mut self, node: Source<'a>, scope: Option<&Scope<'a, '_>>, depth: usize) -> Result<Element<'a>, String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(error(node, format!("a layout may have at most {MAX_NODES} elements")));
        }
        let mut attrs = Vec::with_capacity(node.attributes().len());
        charge(&mut self.bytes_left, node.tag_name().name().len() + 3)?;
        for attr in node.attributes() {
            charge(&mut self.bytes_left, attr.name().len() + 4)?;
            let v = value(attr.value(), scope, &mut self.bytes_left).map_err(|e| error(node, e))?;
            attrs.push((attr, v));
        }
        let mut children = Vec::new();
        self.children(node, scope, depth + 1, &mut children)?;
        Ok(Element { source: node, caller: scope.map(|s| s.call), attrs, children })
    }

    fn bind<'s>(&mut self, node: Source<'a>, scope: Option<&'s Scope<'a, 's>>) -> Result<(Source<'a>, Scope<'a, 's>), String> {
        self.calls += 1;
        if self.calls > MAX_NODES {
            return Err(error(node, format!("a layout may use components at most {MAX_NODES} times")));
        }
        let id = node.attribute("component").ok_or_else(|| error(node, "needs component=\"...\""))?;
        let def = self.defs.get_mut(id).ok_or_else(|| error(node, format!("unknown component \"{id}\"")))?;
        let mut outer = scope;
        while let Some(frame) = outer {
            if frame.call.attribute("component") == Some(id) {
                return Err(error(node, format!("recursive component \"{id}\"")));
            }
            outer = frame.parent;
        }
        if !def.slot && elements(node).next().is_some() {
            return Err(error(node, format!("component \"{id}\" has no <slot/>")));
        }
        let mut args = BTreeMap::new();
        charge(&mut self.bytes_left, def.params.len())?;
        for a in node.attributes() {
            if a.namespace().is_some() || (a.name() != "component" && !def.params.contains_key(a.name())) {
                return Err(error(node, format!("unknown parameter \"{}\" for \"{id}\"", a.name())));
            }
            if a.name() != "component" {
                args.insert(a.name(), value(a.value(), scope, &mut self.bytes_left).map_err(|e| error(node, e))?);
            }
        }
        for (&name, &default) in &def.params {
            if let std::collections::btree_map::Entry::Vacant(entry) = args.entry(name) {
                let raw = default.ok_or_else(|| error(node, format!("component \"{id}\" needs parameter \"{name}\"")))?;
                entry.insert(value(raw, None, &mut self.bytes_left)?);
            }
        }
        def.used = true;
        Ok((def.node, Scope { call: node, args, parent: scope }))
    }

    fn children(
        &mut self,
        parent: Source<'a>,
        scope: Option<&Scope<'a, '_>>,
        depth: usize,
        out: &mut Vec<Element<'a>>,
    ) -> Result<(), String> {
        for node in elements(parent) {
            if depth > MAX_DEPTH {
                return Err(error(node, format!("a layout may nest at most {MAX_DEPTH} deep")));
            }
            check(node)?;
            match node.tag_name().name() {
                "defs" if depth == 2 => {}
                "slot" => {
                    let caller = scope.ok_or_else(|| error(node, "a <slot/> belongs inside a component"))?;
                    if node.attributes().len() != 0 || elements(node).next().is_some() {
                        return Err(error(node, "use <slot/> without attributes or children"));
                    }
                    self.children(caller.call, caller.parent, depth + 1, out)?;
                }
                "use" => {
                    let (body, local) = self.bind(node, scope)?;
                    self.children(body, Some(&local), depth + 1, out)?;
                }
                _ => out.push(self.element(node, scope, depth)?),
            }
        }
        Ok(())
    }
}

pub(super) fn expand(root: Source<'_>, api: u32) -> Result<Element<'_>, String> {
    check(root)?;
    let mut ex = Expansion { defs: definitions(root, api)?, bytes_left: MAX_LAYOUT_BYTES, nodes: 0, calls: 0 };
    let layout = ex.element(root, None, 1)?;
    if let Some((id, def)) = ex.defs.iter().find(|(_, def)| !def.used) {
        return Err(error(def.node, format!("component \"{id}\" is never used")));
    }
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use crate::layout::{parse_layout, LayoutTarget, LayoutTree, MAX_DEPTH, MAX_NODES};

    fn focus(xml: &str) -> Result<LayoutTree, String> {
        parse_layout(LayoutTarget::Focus, xml, &[]).map(|(tree, warnings)| {
            assert!(warnings.is_empty(), "{warnings:?}");
            tree
        })
    }

    #[test]
    fn composition_keeps_the_callers_scope_and_the_usual_bindings() {
        let xml = r#"<col>
          <defs>
            <component id="section" params="heading" tone="$panel">
              <panel bg="{param.tone}"><text value="• {param.heading}"/><slot/></panel>
            </component>
            <component id="fact" params="heading field">
              <use component="section" heading="{param.heading}" tone="$lift">
                <widget id="game.{param.field}"/><slot/>
              </use>
            </component>
          </defs>
          <use component="fact" heading="Time &amp; dates" field="play_stats">
            <use component="section" heading="{ext.rating.score|number}"><widget id="game.rating"/></use>
          </use>
        </col>"#;
        let plain = r#"<col>
          <panel bg="$lift">
            <text value="• Time &amp; dates"/><widget id="game.play_stats"/>
            <panel bg="$panel"><text value="• {ext.rating.score|number}"/><widget id="game.rating"/></panel>
          </panel>
        </col>"#;
        let layout = focus(xml).unwrap();
        assert_eq!(layout, focus(plain).unwrap());
        assert!(layout.uses_ext_data());
    }

    #[test]
    fn arguments_are_values_and_cannot_create_markup_or_more_parameters() {
        let xml = r#"<col>
          <defs><component id="caption" params="s"><text value="{param.s}"/></component></defs>
          <use component="caption" s="&quot;/&gt;&lt;widget id=&quot;game.play_button&quot;/&gt; {param.x}"/>
        </col>"#;
        let plain = r#"<col><text value="&quot;/&gt;&lt;widget id=&quot;game.play_button&quot;/&gt; {param.x}"/></col>"#;
        assert_eq!(focus(xml).unwrap(), focus(plain).unwrap());
    }

    #[test]
    fn expanded_children_obey_the_parent_target_and_keep_their_source_lines() {
        let xml = r#"<col>
          <defs><component id="item" params="key"><widget id="{param.key}"/></component></defs>
          <use component="item" key="header.bar"/>
          <use component="item" key="library.body"/>
        </col>"#;
        assert!(parse_layout(LayoutTarget::Shell, xml, &[]).is_ok());
        let missing = xml.replace("library.body", "search.box");
        assert!(parse_layout(LayoutTarget::Shell, &missing, &[]).unwrap_err().contains("shell needs"));
        assert!(focus(xml).unwrap_err().contains("<widget> at line 2 (from <use> at line 3)"));
        let tabs = r#"<col><defs>
          <component id="leaf" params="name"><tab id="{param.name}" label="@overview"><slot/></tab></component>
        </defs><tabs>
          <use component="leaf" name="a"><widget id="game.overview"/></use>
          <use component="leaf" name="b"/>
        </tabs></col>"#;
        assert!(focus(tabs).unwrap().has_widget("game.overview"));
        assert!(focus(&tabs.replace("name=\"b\"", "name=\"a\"")).unwrap_err().contains("two tabs"));
    }

    #[test]
    fn bad_definitions_calls_and_unsafe_values_are_rejected() {
        for (body, call) in [
            (r#"<component id="a"><slot/></component>"#, r#"<use component="missing"/>"#),
            (
                r#"<component id="a"><use component="b"/></component><component id="b"><use component="a"/></component>"#,
                r#"<use component="a"/>"#,
            ),
            (r#"<component id="a"><slot/><slot/></component>"#, r#"<use component="a"/>"#),
            (r#"<component id="a"><slot/></component><component id="a"><divider/></component>"#, r#"<use component="a"/>"#),
            (r#"<component id="a" params="s" s="1"><divider/></component>"#, r#"<use component="a"/>"#),
            (r#"<component id="a"><row gap="{param.p}"/></component>"#, r#"<use component="a"/>"#),
            (r#"<component id="a" params="p"><row gap="{param.p}"/></component>"#, r#"<use component="a"/>"#),
            (r#"<component id="a" params="p"><row gap="{param.p}"/></component>"#, r#"<use component="a" p="-1"/>"#),
            (r#"<component id="a"><row/></component>"#, r#"<use component="a" typo="1"/>"#),
            (r#"<component id="a"><divider/></component>"#, r#"<use component="a"><text value="lost"/></use>"#),
            (
                r#"<component id="a" params="src"><image source="{param.src}"/></component>"#,
                r#"<use component="a" src="theme:../x.webp"/>"#,
            ),
            (r#"<component id="a"><slot/></component>"#, r#"<use component="a"><script/></use>"#),
            (r#"<component id="a"><slot/></component>"#, r#"<x:use xmlns:x="urn:x" component="a"/>"#),
            (r#"<component id="a"><slot/></component>"#, r#"<use component="a"><slot/></use>"#),
        ] {
            let xml = format!("<col><defs>{body}</defs>{call}</col>");
            assert!(focus(&xml).is_err(), "{xml}");
        }
    }

    #[test]
    fn expansion_bounds_nodes_depth_empty_calls_and_forwarded_values() {
        let wrap = |body: &str, calls: String| format!(r#"<col><defs><component id="a">{body}</component></defs>{calls}</col>"#);
        let call = r#"<use component="a"/>"#;
        assert_eq!(focus(&wrap("<divider/>", call.repeat(MAX_NODES - 1))).unwrap().node_count(), MAX_NODES);
        assert!(focus(&wrap("<divider/><divider/>", call.repeat(MAX_NODES / 2))).unwrap_err().contains("elements"));
        assert!(focus(&wrap("<slot/>", call.repeat(MAX_NODES + 1))).unwrap_err().contains("times"));
        let deep = format!("{}{}", r#"<use component="a">"#.repeat(MAX_DEPTH), "</use>".repeat(MAX_DEPTH));
        assert!(focus(&wrap("<slot/>", deep)).unwrap_err().contains("deep"));
        let xml = format!(
            r#"<col><defs>
              <component id="a" params="s"><use component="b" v="{}"/></component>
              <component id="b" params="v"><divider/></component>
            </defs><use component="a" s="{}"/></col>"#,
            "{param.s}".repeat(100),
            "x".repeat(1000)
        );
        assert!(focus(&xml).unwrap_err().contains("64 KiB"));
    }
}
