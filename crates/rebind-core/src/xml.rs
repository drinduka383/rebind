use crate::error::ParseError;
use quick_xml::Reader;
use quick_xml::events::Event;

/// A lossless, strict XML/XHTML DOM document.
///
/// All EPUB XHTML, OPF, NCX, and container files are parsed into this typed tree so
/// transforms operate on real DOM structure (never fragile regexes) and always emit
/// guaranteed well-formed XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDoc {
    pub xml_decl: Option<String>,
    pub doctype: Option<String>,
    pub root: XmlElement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlNode {
    Element(XmlElement),
    Text(String),
    CData(String),
    Comment(String),
    ProcessingInstruction(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlElement {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
}

impl XmlElement {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    /// Local tag name without any XML namespace prefix (e.g. `opf:item` -> `item`).
    pub fn local_name(&self) -> &str {
        self.name
            .rsplit_once(':')
            .map_or(self.name.as_str(), |(_, local)| local)
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Lookup attribute by exact key or local suffix (useful for `epub:type`).
    pub fn attr_local(&self, local: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == local || k.rsplit_once(':').is_some_and(|(_, l)| l == local))
            .map(|(_, v)| v.as_str())
    }

    pub fn set_attr(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        if let Some((_, existing)) = self.attrs.iter_mut().find(|(k, _)| *k == key) {
            *existing = value;
        } else {
            self.attrs.push((key, value));
        }
    }

    pub fn remove_attr(&mut self, key: &str) -> Option<String> {
        if let Some(pos) = self.attrs.iter().position(|(k, _)| k == key) {
            Some(self.attrs.remove(pos).1)
        } else {
            None
        }
    }

    pub fn add_class(&mut self, class_name: &str) {
        let existing = self.attr("class").unwrap_or("");
        if existing.split_whitespace().any(|c| c == class_name) {
            return;
        }
        let next = if existing.trim().is_empty() {
            class_name.to_owned()
        } else {
            format!("{} {class_name}", existing.trim())
        };
        self.set_attr("class", next);
    }

    pub fn has_class(&self, class_name: &str) -> bool {
        self.attr("class")
            .is_some_and(|c| c.split_whitespace().any(|token| token == class_name))
    }

    pub fn text_content(&self) -> String {
        let mut out = String::new();
        self.collect_text(&mut out);
        out
    }

    fn collect_text(&self, out: &mut String) {
        for child in &self.children {
            match child {
                XmlNode::Text(t) | XmlNode::CData(t) => out.push_str(t),
                XmlNode::Element(el) => el.collect_text(out),
                XmlNode::Comment(_) | XmlNode::ProcessingInstruction(_) => {}
            }
        }
    }

    pub fn normalized_text(&self) -> String {
        let raw = self.text_content();
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub fn child_elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.children.iter().filter_map(|n| match n {
            XmlNode::Element(el) => Some(el),
            _ => None,
        })
    }

    pub fn find_first_local(&self, local: &str) -> Option<&XmlElement> {
        if self.local_name().eq_ignore_ascii_case(local) {
            return Some(self);
        }
        for child in self.child_elements() {
            if let Some(found) = child.find_first_local(local) {
                return Some(found);
            }
        }
        None
    }

    pub fn find_first_local_mut(&mut self, local: &str) -> Option<&mut XmlElement> {
        if self.local_name().eq_ignore_ascii_case(local) {
            return Some(self);
        }
        for child in &mut self.children {
            if let XmlNode::Element(el) = child
                && let Some(found) = el.find_first_local_mut(local)
            {
                return Some(found);
            }
        }
        None
    }

    pub fn walk_elements(&self, f: &mut impl FnMut(&XmlElement)) {
        f(self);
        for child in self.child_elements() {
            child.walk_elements(f);
        }
    }

    pub fn walk_elements_mut(&mut self, f: &mut impl FnMut(&mut XmlElement)) {
        f(self);
        for child in &mut self.children {
            if let XmlNode::Element(el) = child {
                el.walk_elements_mut(f);
            }
        }
    }
}

impl XmlDoc {
    /// Parse an XML or XHTML string into an `XmlDoc`.
    pub fn parse(path_hint: &str, input: &str) -> Result<Self, ParseError> {
        // Strip UTF-8 BOM if present.
        let cleaned = input.strip_prefix('\u{feff}').unwrap_or(input);
        let mut reader = Reader::from_str(cleaned);
        reader.config_mut().trim_text(false);
        reader.config_mut().check_end_names = true;

        let mut xml_decl: Option<String> = None;
        let mut doctype: Option<String> = None;
        let mut stack: Vec<XmlElement> = Vec::new();
        let mut root: Option<XmlElement> = None;

        loop {
            match reader.read_event() {
                Ok(Event::Decl(decl)) => {
                    let s = String::from_utf8_lossy(decl.as_ref()).into_owned();
                    xml_decl = Some(s);
                }
                Ok(Event::DocType(dt)) => {
                    let s = String::from_utf8_lossy(dt.as_ref()).into_owned();
                    doctype = Some(s);
                }
                Ok(Event::Start(e)) => {
                    let el = build_element(&e, path_hint)?;
                    stack.push(el);
                }
                Ok(Event::Empty(e)) => {
                    let el = build_element(&e, path_hint)?;
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(XmlNode::Element(el));
                    } else if root.is_none() {
                        root = Some(el);
                    }
                }
                Ok(Event::End(_)) => {
                    let Some(finished) = stack.pop() else {
                        return Err(ParseError::XmlError {
                            path: path_hint.to_owned(),
                            message: "unexpected closing tag".to_owned(),
                        });
                    };
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(XmlNode::Element(finished));
                    } else if root.is_none() {
                        root = Some(finished);
                    }
                }
                Ok(Event::Text(t)) => {
                    let raw = String::from_utf8_lossy(t.as_ref());
                    let decoded = decode_xml_entities(&raw);
                    if let Some(parent) = stack.last_mut() {
                        if let Some(XmlNode::Text(prev)) = parent.children.last_mut() {
                            prev.push_str(&decoded);
                        } else {
                            parent.children.push(XmlNode::Text(decoded));
                        }
                    }
                }
                Ok(Event::CData(c)) => {
                    let decoded = String::from_utf8_lossy(c.as_ref()).into_owned();
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(XmlNode::CData(decoded));
                    }
                }
                Ok(Event::Comment(c)) => {
                    let decoded = String::from_utf8_lossy(c.as_ref()).into_owned();
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(XmlNode::Comment(decoded));
                    }
                }
                Ok(Event::PI(pi)) => {
                    let decoded = String::from_utf8_lossy(pi.as_ref()).into_owned();
                    if let Some(parent) = stack.last_mut() {
                        parent
                            .children
                            .push(XmlNode::ProcessingInstruction(decoded));
                    }
                }
                Ok(Event::Eof) => break,
                Err(err) => {
                    return Err(ParseError::XmlError {
                        path: path_hint.to_owned(),
                        message: err.to_string(),
                    });
                }
            }
        }

        if !stack.is_empty() {
            return Err(ParseError::XmlError {
                path: path_hint.to_owned(),
                message: "unclosed XML element(s) at EOF".to_owned(),
            });
        }

        let Some(root) = root else {
            return Err(ParseError::XmlError {
                path: path_hint.to_owned(),
                message: "document has no root element".to_owned(),
            });
        };

        Ok(Self {
            xml_decl,
            doctype,
            root,
        })
    }

    /// Serialize the DOM tree as strict, well-formed UTF-8 XML/XHTML.
    pub fn to_xml_string(&self) -> String {
        let mut out = String::with_capacity(1024);
        if let Some(decl) = &self.xml_decl {
            let trimmed = decl.trim();
            if trimmed.starts_with("xml ") || trimmed == "xml" {
                out.push_str("<?");
                out.push_str(trimmed);
                out.push_str("?>\n");
            } else {
                out.push_str("<?xml ");
                out.push_str(trimmed);
                out.push_str("?>\n");
            }
        } else {
            out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
        }
        if let Some(dt) = &self.doctype {
            out.push_str("<!DOCTYPE");
            if !dt.starts_with(' ') {
                out.push(' ');
            }
            out.push_str(dt);
            out.push_str(">\n");
        }
        write_element(&self.root, &mut out);
        out
    }

    pub fn body(&self) -> Option<&XmlElement> {
        self.root.find_first_local("body")
    }

    pub fn body_mut(&mut self) -> Option<&mut XmlElement> {
        self.root.find_first_local_mut("body")
    }

    pub fn head_mut(&mut self) -> Option<&mut XmlElement> {
        self.root.find_first_local_mut("head")
    }
}

fn build_element(
    start: &quick_xml::events::BytesStart<'_>,
    path_hint: &str,
) -> Result<XmlElement, ParseError> {
    let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
    let mut attrs = Vec::new();
    for attr_res in start.attributes() {
        let attr = attr_res.map_err(|e| ParseError::XmlError {
            path: path_hint.to_owned(),
            message: e.to_string(),
        })?;
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        let raw_val = String::from_utf8_lossy(attr.value.as_ref());
        let val = decode_xml_entities(&raw_val);
        attrs.push((key, val));
    }
    Ok(XmlElement {
        name,
        attrs,
        children: Vec::new(),
    })
}

fn write_element(el: &XmlElement, out: &mut String) {
    out.push('<');
    out.push_str(&el.name);
    for (k, v) in &el.attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        escape_attr(v, out);
        out.push('"');
    }

    if el.children.is_empty() && is_safe_self_closing(el.local_name()) {
        out.push_str("/>");
        return;
    }

    out.push('>');
    for child in &el.children {
        match child {
            XmlNode::Element(c) => write_element(c, out),
            XmlNode::Text(t) => escape_text(t, out),
            XmlNode::CData(c) => {
                out.push_str("<![CDATA[");
                out.push_str(c);
                out.push_str("]]>");
            }
            XmlNode::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c);
                out.push_str("-->");
            }
            XmlNode::ProcessingInstruction(pi) => {
                out.push_str("<?");
                out.push_str(pi);
                out.push_str("?>");
            }
        }
    }
    out.push_str("</");
    out.push_str(&el.name);
    out.push('>');
}

/// Only self-close XHTML void elements and pure XML metadata elements.
/// Never self-close `<script>`, `<div>`, `<a>`, `<p>`, `<span>`, etc., which confuses
/// some e-reader WebKit/HTML parsers if serialized as `<a id="x"/>`.
fn is_safe_self_closing(local: &str) -> bool {
    matches!(
        local.to_ascii_lowercase().as_str(),
        "br" | "hr"
            | "img"
            | "meta"
            | "link"
            | "col"
            | "area"
            | "base"
            | "input"
            | "param"
            | "source"
            | "track"
            | "wbr"
            | "item"
            | "itemref"
            | "reference"
            | "content"
            | "rootfile"
    )
}

fn escape_text(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

fn escape_attr(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// Decode XML + common HTML4/EPUB2 entities to pure Unicode.
pub fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp_idx) = rest.find('&') {
        if let Some(prefix) = rest.get(..amp_idx) {
            out.push_str(prefix);
        }
        let after_amp = rest.get(amp_idx + 1..).unwrap_or("");
        if let Some(semi_idx) = after_amp.find(';') {
            let entity = after_amp.get(..semi_idx).unwrap_or("");
            if let Some(decoded) = resolve_entity(entity) {
                out.push_str(&decoded);
                rest = after_amp.get(semi_idx + 1..).unwrap_or("");
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn resolve_entity(entity: &str) -> Option<String> {
    if let Some(hex) = entity
        .strip_prefix("#x")
        .or_else(|| entity.strip_prefix("#X"))
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string());
    }
    if let Some(dec) = entity.strip_prefix('#') {
        return dec
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string());
    }
    let mapped = match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00A0}",
        "ndash" => "\u{2013}",
        "mdash" => "\u{2014}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201C}",
        "rdquo" => "\u{201D}",
        "hellip" => "\u{2026}",
        "copy" => "\u{00A9}",
        "reg" => "\u{00AE}",
        "trade" => "\u{2122}",
        "sect" => "\u{00A7}",
        "para" => "\u{00B6}",
        "bull" => "\u{2022}",
        "middot" => "\u{00B7}",
        "deg" => "\u{00B0}",
        "times" => "\u{00D7}",
        "divide" => "\u{00F7}",
        "plusmn" => "\u{00B1}",
        "laquo" => "\u{00AB}",
        "raquo" => "\u{00BB}",
        "thinsp" => "\u{2009}",
        "ensp" => "\u{2002}",
        "emsp" => "\u{2003}",
        "shy" => "\u{00AD}",
        "dagger" => "\u{2020}",
        "Dagger" => "\u{2021}",
        _ => return None,
    };
    Some(mapped.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_xhtml_preserves_entities_and_non_void_tags() {
        let src = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>T</title><link rel="stylesheet" href="a.css"/></head><body><p><a id="fn1"></a>Hello&nbsp;&mdash;&nbsp;world</p></body></html>"#;
        let doc = XmlDoc::parse("test.xhtml", src).ok();
        assert!(doc.is_some());
        if let Some(doc) = doc {
            let xml = doc.to_xml_string();
            assert!(xml.contains("<a id=\"fn1\"></a>"));
            assert!(xml.contains("<link rel=\"stylesheet\" href=\"a.css\"/>"));
            assert!(xml.contains('\u{2014}'));
            // Must re-parse cleanly!
            assert!(XmlDoc::parse("roundtrip.xhtml", &xml).is_ok());
            assert!(xml.starts_with("<?xml "));
        }
    }

    #[test]
    fn xml_decl_always_emits_xml_prefix() {
        let doc = XmlDoc {
            xml_decl: Some("version=\"1.0\" encoding=\"utf-8\"".to_owned()),
            doctype: Some("html".to_owned()),
            root: XmlElement::new("html"),
        };
        let xml = doc.to_xml_string();
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n"));
        assert!(!xml.contains("<?version="));
    }
}
