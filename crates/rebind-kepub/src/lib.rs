//! Pure, zero-I/O Kobo `KePub` (`.kepub.epub`) emitter.
//!
//! Operates exclusively on `rebind_core::Book<Verified>`, guaranteeing that only
//! structurally verified books can be packaged for Kobo's native `WebKit` engine.

use rebind_core::emit::refine_metrics_with_zip_sizes;
use rebind_core::epub::FileEntry;
use rebind_core::xml::{XmlDoc, XmlElement, XmlNode};
use rebind_core::{
    ArchivePath, Book, EmitError, EmittedArchive, KepubFontScale, TargetFormat, Verified,
    write_epub_zip,
};
use std::collections::BTreeSet;

/// Emit a Kobo `.kepub.epub` archive from a verified book.
pub fn emit_kepub(book: &Book<Verified>) -> Result<EmittedArchive, EmitError> {
    let verified = book.verified_data();
    let mut files = verified.transformed.files.clone();

    let spine_paths: BTreeSet<ArchivePath> = verified
        .transformed
        .package
        .spine
        .iter()
        .map(|s| s.path.clone())
        .collect();

    let font_scale = verified.transformed.kepub_font_scale;
    for path in &spine_paths {
        if let Some(doc) = verified.transformed.docs.get(path) {
            let mut kepub_doc = doc.clone();
            transform_doc_for_kepub_with_scale(&mut kepub_doc, font_scale);

            let serialized = kepub_doc.to_xml_string();
            // Self-check strict XML validity of emitted KePub XHTML before packaging.
            XmlDoc::parse(path.as_str(), &serialized).map_err(|e| EmitError::ZipWrite {
                path: path.to_string(),
                message: format!("kepub XML validation failed: {e}"),
            })?;

            files.insert(
                path.clone(),
                FileEntry {
                    compressed_size: 0,
                    bytes: serialized.into_bytes(),
                },
            );
        }
    }

    let bytes = write_epub_zip(&files)?;
    let after_metrics = refine_metrics_with_zip_sizes(verified, &bytes);
    Ok(EmittedArchive {
        bytes,
        target_format: TargetFormat::Kepub,
        before_metrics: verified.transformed.before_metrics.clone(),
        after_metrics,
        summary: verified.transformed.summary.clone(),
        verification: verified.verification.clone(),
    })
}

/// Apply Kobo `KePub` DOM structure (`<!DOCTYPE html>`, `kobostylehacks`,
/// `#book-columns > #book-inner`, and `koboSpan` sentence spans) using native font scale.
pub fn transform_doc_for_kepub(doc: &mut XmlDoc) {
    transform_doc_for_kepub_with_scale(doc, KepubFontScale::Native);
}

/// Apply Kobo `KePub` DOM structure with an explicit [`KepubFontScale`] multiplier.
pub fn transform_doc_for_kepub_with_scale(doc: &mut XmlDoc, font_scale: KepubFontScale) {
    // Always emit HTML5 doctype so Kobo's WebKit engine renders in Standards Mode
    // rather than Quirks Mode (which breaks font scaling and CSS inheritance).
    doc.doctype = Some("html".to_owned());

    if let Some(head) = doc.head_mut() {
        let has_style_hacks = head.child_elements().any(|el| {
            el.local_name().eq_ignore_ascii_case("style") && el.has_class("kobostylehacks")
        });
        if !has_style_hacks {
            let mut css = String::from("div#book-inner { margin-top: 0; margin-bottom: 0; }");
            if let Some(em) = font_scale.css_font_size_em() {
                css.push_str(" body div#book-columns div#book-inner { font-size: ");
                css.push_str(&em);
                css.push_str("; }");
            }
            let mut style = XmlElement::new("style");
            style.set_attr("type", "text/css");
            style.set_attr("class", "kobostylehacks");
            style.children.push(XmlNode::Text(css));
            head.children.push(XmlNode::Text("\n  ".to_owned()));
            head.children.push(XmlNode::Element(style));
        }
    }

    let Some(body) = doc.body_mut() else {
        return;
    };

    // Avoid double-wrapping if the input already had Kobo wrappers.
    let already_wrapped = body
        .child_elements()
        .any(|el| el.attr("id") == Some("book-columns"));

    let mut counter = KoboCounter {
        paragraph: 0,
        segment: 0,
    };

    for child in &mut body.children {
        if let XmlNode::Element(el) = child {
            inject_kobo_spans(el, &mut counter, false);
        }
    }

    if !already_wrapped {
        let original_children = std::mem::take(&mut body.children);
        let mut inner = XmlElement::new("div");
        inner.set_attr("id", "book-inner");
        inner.children = original_children;

        let mut columns = XmlElement::new("div");
        columns.set_attr("id", "book-columns");
        columns.children.push(XmlNode::Element(inner));

        body.children.push(XmlNode::Element(columns));
    }
}

struct KoboCounter {
    paragraph: usize,
    segment: usize,
}

impl KoboCounter {
    fn next_paragraph(&mut self) {
        self.paragraph += 1;
        self.segment = 0;
    }

    fn next_id(&mut self) -> String {
        if self.paragraph == 0 {
            self.paragraph = 1;
        }
        self.segment += 1;
        format!("kobo.{}.{}", self.paragraph, self.segment)
    }
}

fn inject_kobo_spans(el: &mut XmlElement, counter: &mut KoboCounter, in_skip_zone: bool) {
    let local = el.local_name().to_ascii_lowercase();

    // Never inject koboSpan inside non-prose / verbatim / already-spanned / popup-footnote containers.
    let is_skip_tag = matches!(
        local.as_str(),
        "script" | "style" | "pre" | "code" | "svg" | "math" | "title" | "head" | "option"
    ) || el.has_class("koboSpan")
        || is_footnote_aside(el)
        || is_noteref_anchor(el);

    if in_skip_zone || is_skip_tag {
        return;
    }

    if is_block_container(&local) {
        counter.next_paragraph();
    }

    let mut new_children: Vec<XmlNode> = Vec::with_capacity(el.children.len());
    for child in std::mem::take(&mut el.children) {
        match child {
            XmlNode::Text(text) => {
                if text.trim().is_empty() {
                    new_children.push(XmlNode::Text(text));
                } else {
                    for seg in split_sentences_preserving_whitespace(&text) {
                        if seg.trim().is_empty() {
                            new_children.push(XmlNode::Text(seg));
                        } else {
                            let mut span = XmlElement::new("span");
                            span.set_attr("class", "koboSpan");
                            span.set_attr("id", counter.next_id());
                            span.children.push(XmlNode::Text(seg));
                            new_children.push(XmlNode::Element(span));
                        }
                    }
                }
            }
            XmlNode::Element(mut cel) => {
                inject_kobo_spans(&mut cel, counter, false);
                new_children.push(XmlNode::Element(cel));
            }
            other => new_children.push(other),
        }
    }
    el.children = new_children;
}

fn is_block_container(local: &str) -> bool {
    matches!(
        local,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "li"
            | "blockquote"
            | "dd"
            | "dt"
            | "td"
            | "th"
    )
}

fn is_footnote_aside(el: &XmlElement) -> bool {
    el.local_name().eq_ignore_ascii_case("aside")
        && el.attr_local("type").is_some_and(|t| {
            t.split_whitespace()
                .any(|w| matches!(w, "footnote" | "endnote" | "rearnote"))
        })
}

fn is_noteref_anchor(el: &XmlElement) -> bool {
    el.local_name().eq_ignore_ascii_case("a")
        && el
            .attr_local("type")
            .is_some_and(|t| t.split_whitespace().any(|w| w == "noteref"))
}

/// Split prose text into sentence-like segments while preserving exact original characters.
fn split_sentences_preserving_whitespace(input: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?') {
            // Consume any immediately following closing quotes/brackets.
            while let Some(&next) = chars.peek() {
                if matches!(next, '"' | '\'' | '\u{201D}' | '\u{2019}' | ')' | ']') {
                    current.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            // Split only if followed by whitespace (avoids splitting decimals/abbreviations mid-word).
            if chars.peek().is_some_and(|c| c.is_whitespace()) {
                while let Some(&ws) = chars.peek() {
                    if ws.is_whitespace() {
                        current.push(ws);
                        chars.next();
                    } else {
                        break;
                    }
                }
                segments.push(std::mem::take(&mut current));
            }
        }
    }

    if !current.is_empty() {
        segments.push(current);
    }

    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kepub_preserves_noteref_and_aside_while_wrapping_prose() {
        let src = r##"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>Ch1</title></head>
<body>
  <p>First sentence. Second sentence.<a epub:type="noteref" id="r1" href="#n1">[a]</a></p>
  <section epub:type="footnotes">
    <aside epub:type="footnote" id="n1"><p><a href="#r1">a.</a> Footnote body.</p></aside>
  </section>
</body>
</html>"##;
        let doc = XmlDoc::parse("ch1.xhtml", src).ok();
        assert!(doc.is_some());
        if let Some(mut doc) = doc {
            transform_doc_for_kepub(&mut doc);
            let out = doc.to_xml_string();
            assert!(out.starts_with("<?xml "));
            assert!(out.contains("<!DOCTYPE html>"));
            assert!(out.contains("class=\"kobostylehacks\""));
            assert!(out.contains("id=\"book-columns\""));
            assert!(out.contains("id=\"book-inner\""));
            assert!(out.contains("class=\"koboSpan\""));
            assert!(out.contains("<a epub:type=\"noteref\" id=\"r1\" href=\"#n1\">[a]</a>"));
            assert!(out.contains("<aside epub:type=\"footnote\" id=\"n1\"><p><a href=\"#r1\">a.</a> Footnote body.</p></aside>"));
            assert!(XmlDoc::parse("out.xhtml", &out).is_ok());
        }
    }

    #[test]
    fn kepub_match_epub_font_scale_injects_book_inner_em_rule() {
        let src = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Ch1</title></head><body><p>Hello world.</p></body></html>"#;
        let doc = XmlDoc::parse("ch1.xhtml", src).ok();
        assert!(doc.is_some());
        if let Some(mut doc) = doc {
            transform_doc_for_kepub_with_scale(&mut doc, KepubFontScale::MatchEpub);
            let out = doc.to_xml_string();
            assert!(out.contains("body div#book-columns div#book-inner { font-size: 1.5em; }"));
            assert!(XmlDoc::parse("out.xhtml", &out).is_ok());
        }
    }
}
