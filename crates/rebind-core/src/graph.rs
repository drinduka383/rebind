use crate::epub::{ParsedData, TocEntry};
use crate::types::{
    ArchivePath, BookMetrics, FragmentId, HrefTarget, ResourceId, SpineIdx, parse_internal_href,
};
use crate::xml::{XmlDoc, XmlElement, XmlNode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A single parsed internal hyperlink discovered inside an XHTML document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkEdge {
    pub source_doc: ArchivePath,
    pub source_spine: Option<SpineIdx>,
    pub raw_href: String,
    pub target: HrefTarget,
    pub link_text: String,
    pub in_sup: bool,
    pub has_noteref: bool,
    pub anchor_id: Option<FragmentId>,
    pub anchor_classes: Vec<String>,
    /// Adjacent empty `<a id="..."></a>` immediately preceding this link inside the same parent.
    pub preceding_anchor_id: Option<FragmentId>,
}

/// A broken internal link or image/resource reference found during indexing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenLink {
    pub source_doc: ArchivePath,
    pub raw_ref: String,
    pub reason: BrokenLinkReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokenLinkReason {
    InvalidPath,
    MissingFile,
    MissingFragment,
}

/// Summary profile of an element owning an `id` attribute inside a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorInfo {
    pub tag_name: String,
    pub is_empty_anchor: bool,
    pub has_footnote_type: bool,
    pub has_footnote_class: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpineLinearity {
    Linear,
    NonLinear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentKindHint {
    TableOfContents,
    ContentOrOther,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FootnoteMarkupHint {
    SemanticAside,
    LegacyFootnoteClass,
    None,
}

/// Per-spine-item structural profile computed once during `build_graph()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpineProfile {
    pub spine_idx: SpineIdx,
    pub idref: ResourceId,
    pub path: ArchivePath,
    pub linearity: SpineLinearity,
    pub raw_bytes: usize,
    pub compressed_bytes: u64,
    pub char_count: usize,
    pub word_count: usize,
    pub ade_pages: usize,
    pub screen_pages: usize,
    pub toc_label: Option<String>,
    pub first_heading: Option<String>,
    pub text_preview: String,
    pub outgoing_links: usize,
    pub page_ref_links: usize,
    pub image_count: usize,
    pub has_calibre_pb: bool,
    pub footnote_markup: FootnoteMarkupHint,
    pub document_kind: DocumentKindHint,
}

/// Complete indexed representation of an EPUB's structure and hyperlink graph.
#[derive(Debug, Clone)]
pub struct BookGraph {
    pub spine_profiles: Vec<SpineProfile>,
    pub spine_by_path: BTreeMap<ArchivePath, SpineIdx>,
    pub anchors: BTreeMap<ArchivePath, BTreeMap<FragmentId, AnchorInfo>>,
    pub links: Vec<LinkEdge>,
    pub incoming_links: BTreeMap<ArchivePath, Vec<usize>>,
    pub outgoing_links: BTreeMap<ArchivePath, Vec<usize>>,
    pub broken_links: Vec<BrokenLink>,
    pub toc_paths: BTreeSet<ArchivePath>,
    pub toc_labels: BTreeMap<ArchivePath, String>,
    pub metrics: BookMetrics,
    pub css_fixed_pixel_rules: Vec<(ArchivePath, String)>,
}

/// Build the complete `BookGraph` from `ParsedData`.
pub fn build_book_graph(parsed: &ParsedData) -> BookGraph {
    let mut spine_by_path: BTreeMap<ArchivePath, SpineIdx> = BTreeMap::new();
    for (idx, item) in parsed.package.spine.iter().enumerate() {
        spine_by_path.insert(item.path.clone(), SpineIdx(idx));
    }

    // Collect TOC labels (preferring NAV, falling back to NCX).
    let mut toc_labels: BTreeMap<ArchivePath, String> = BTreeMap::new();
    let mut toc_paths: BTreeSet<ArchivePath> = BTreeSet::new();
    let toc_entries: &[TocEntry] = parsed
        .nav
        .as_ref()
        .map(|n| n.entries.as_slice())
        .filter(|e| !e.is_empty())
        .or_else(|| parsed.ncx.as_ref().map(|n| n.entries.as_slice()))
        .unwrap_or(&[]);

    for entry in toc_entries {
        entry.walk(&mut |node| {
            toc_paths.insert(node.path.clone());
            toc_labels
                .entry(node.path.clone())
                .or_insert_with(|| node.label.clone());
        });
    }

    // Index all element `id` attributes across all parsed XHTML documents.
    let mut anchors: BTreeMap<ArchivePath, BTreeMap<FragmentId, AnchorInfo>> = BTreeMap::new();
    for (path, doc) in &parsed.docs {
        let mut doc_anchors: BTreeMap<FragmentId, AnchorInfo> = BTreeMap::new();
        doc.root.walk_elements(&mut |el| {
            if let Some(id_raw) = el.attr("id")
                && let Some(frag) = FragmentId::parse(id_raw)
            {
                let local = el.local_name().to_ascii_lowercase();
                let is_empty_anchor =
                    local == "a" && el.normalized_text().is_empty() && el.children.is_empty();
                let epub_type = el.attr_local("type").unwrap_or("");
                let has_footnote_type = epub_type
                    .split_whitespace()
                    .any(|t| matches!(t, "footnote" | "endnote" | "rearnote"));
                let has_footnote_class = el.attr("class").is_some_and(class_looks_like_footnote);
                doc_anchors.insert(
                    frag,
                    AnchorInfo {
                        tag_name: local,
                        is_empty_anchor,
                        has_footnote_type,
                        has_footnote_class,
                    },
                );
            }
        });
        anchors.insert(path.clone(), doc_anchors);
    }

    // Index all internal links and resource references.
    let mut links: Vec<LinkEdge> = Vec::new();
    let mut incoming_links: BTreeMap<ArchivePath, Vec<usize>> = BTreeMap::new();
    let mut outgoing_links: BTreeMap<ArchivePath, Vec<usize>> = BTreeMap::new();
    let mut broken_links: Vec<BrokenLink> = Vec::new();

    for (path, doc) in &parsed.docs {
        let source_spine = spine_by_path.get(path).copied();
        let mut doc_edges: Vec<LinkEdge> = Vec::new();
        collect_links_from_element(
            &doc.root,
            path,
            source_spine,
            false,
            &mut doc_edges,
            &mut broken_links,
        );

        // Also validate image `src` / `<svg><image>` `xlink:href` references.
        doc.root.walk_elements(&mut |el| {
            let local = el.local_name().to_ascii_lowercase();
            let raw_src = match local.as_str() {
                "img" => el.attr("src"),
                "image" => el.attr("href").or_else(|| el.attr("xlink:href")),
                _ => None,
            };
            if let Some(raw) = raw_src
                && let Some(res) = parse_internal_href(path, raw)
            {
                match res {
                    Ok(target) => {
                        if !parsed.files.contains_key(&target.path) {
                            broken_links.push(BrokenLink {
                                source_doc: path.clone(),
                                raw_ref: raw.to_owned(),
                                reason: BrokenLinkReason::MissingFile,
                            });
                        }
                    }
                    Err(_) => {
                        broken_links.push(BrokenLink {
                            source_doc: path.clone(),
                            raw_ref: raw.to_owned(),
                            reason: BrokenLinkReason::InvalidPath,
                        });
                    }
                }
            }
        });

        for edge in doc_edges {
            if !parsed.files.contains_key(&edge.target.path) {
                broken_links.push(BrokenLink {
                    source_doc: path.clone(),
                    raw_ref: edge.raw_href.clone(),
                    reason: BrokenLinkReason::MissingFile,
                });
            } else if let Some(frag) = &edge.target.fragment
                && let Some(target_anchors) = anchors.get(&edge.target.path)
                && !target_anchors.contains_key(frag)
            {
                broken_links.push(BrokenLink {
                    source_doc: path.clone(),
                    raw_ref: edge.raw_href.clone(),
                    reason: BrokenLinkReason::MissingFragment,
                });
            }
            let edge_idx = links.len();
            incoming_links
                .entry(edge.target.path.clone())
                .or_default()
                .push(edge_idx);
            outgoing_links
                .entry(path.clone())
                .or_default()
                .push(edge_idx);
            links.push(edge);
        }
    }

    // Guide TOC paths.
    let guide_toc_paths: BTreeSet<ArchivePath> = parsed
        .package
        .guide
        .iter()
        .filter(|g| g.ref_type.eq_ignore_ascii_case("toc"))
        .map(|g| g.path.clone())
        .collect();

    // Build per-spine profiles.
    let mut spine_profiles = Vec::with_capacity(parsed.package.spine.len());
    for (idx, item) in parsed.package.spine.iter().enumerate() {
        let entry = parsed.files.get(&item.path);
        let raw_bytes = entry.map_or(0, |e| e.bytes.len());
        let compressed_bytes = entry.map_or(0, |e| e.compressed_size);
        let ade_pages = estimate_ade_pages(compressed_bytes, raw_bytes);

        let doc = parsed.docs.get(&item.path);
        let body_text = doc
            .and_then(XmlDoc::body)
            .map_or_default(XmlElement::normalized_text);
        let char_count = body_text.chars().count();
        let word_count = body_text.split_whitespace().count();
        let screen_pages = estimate_screen_pages(char_count);
        let text_preview: String = body_text.chars().take(110).collect();

        let first_heading = doc.and_then(extract_first_heading);
        let mut image_count = 0usize;
        let mut has_calibre_pb = false;
        let mut has_footnote_class = false;
        let mut has_aside_footnote = false;

        if let Some(d) = doc {
            d.root.walk_elements(&mut |el| {
                let local = el.local_name().to_ascii_lowercase();
                if matches!(local.as_str(), "img" | "svg") {
                    image_count += 1;
                }
                if el.attr("id").is_some_and(|id| id.starts_with("calibre_pb")) {
                    has_calibre_pb = true;
                }
                if el.attr("class").is_some_and(class_looks_like_footnote) {
                    has_footnote_class = true;
                }
                if local == "aside"
                    && el.attr_local("type").is_some_and(|t| {
                        t.split_whitespace()
                            .any(|w| matches!(w, "footnote" | "endnote" | "rearnote"))
                    })
                {
                    has_aside_footnote = true;
                }
            });
        }

        let footnote_markup = if has_aside_footnote {
            FootnoteMarkupHint::SemanticAside
        } else if has_footnote_class {
            FootnoteMarkupHint::LegacyFootnoteClass
        } else {
            FootnoteMarkupHint::None
        };

        let out_edges = outgoing_links
            .get(&item.path)
            .map_or(&[][..], Vec::as_slice);
        let page_ref_links = out_edges
            .iter()
            .filter_map(|&edge_idx| links.get(edge_idx))
            .filter(|edge| is_print_page_link(edge))
            .count();

        let heading_lower = first_heading
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let is_nav_doc = parsed.nav.as_ref().is_some_and(|n| n.path == item.path);
        let document_kind = if is_nav_doc
            || guide_toc_paths.contains(&item.path)
            || matches!(
                heading_lower.as_str(),
                "contents" | "table of contents" | "brief contents"
            ) {
            DocumentKindHint::TableOfContents
        } else {
            DocumentKindHint::ContentOrOther
        };

        spine_profiles.push(SpineProfile {
            spine_idx: SpineIdx(idx),
            idref: item.idref.clone(),
            path: item.path.clone(),
            linearity: if item.linear {
                SpineLinearity::Linear
            } else {
                SpineLinearity::NonLinear
            },
            raw_bytes,
            compressed_bytes,
            char_count,
            word_count,
            ade_pages,
            screen_pages,
            toc_label: toc_labels.get(&item.path).cloned(),
            first_heading,
            text_preview,
            outgoing_links: out_edges.len(),
            page_ref_links,
            image_count,
            has_calibre_pb,
            footnote_markup,
            document_kind,
        });
    }

    // Inspect CSS files for fixed pixel height/width rules that clip on e-readers.
    let mut css_fixed_pixel_rules = Vec::new();
    for item in parsed.package.manifest.values() {
        if (item.media_type == "text/css" || item.path.is_css())
            && let Some(entry) = parsed.files.get(&item.path)
        {
            let css_text = String::from_utf8_lossy(&entry.bytes);
            for line in css_text.lines() {
                let trimmed = line.trim();
                let lower = trimmed.to_ascii_lowercase();
                if (lower.starts_with("width:") || lower.starts_with("height:"))
                    && lower.contains("px")
                    && let Some(px) = extract_px_value(&lower)
                    && px >= 180
                {
                    css_fixed_pixel_rules.push((item.path.clone(), trimmed.to_owned()));
                }
            }
        }
    }

    let metrics = compute_metrics(&spine_profiles, links.len(), broken_links.len(), None);

    BookGraph {
        spine_profiles,
        spine_by_path,
        anchors,
        links,
        incoming_links,
        outgoing_links,
        broken_links,
        toc_paths,
        toc_labels,
        metrics,
        css_fixed_pixel_rules,
    }
}

pub fn compute_metrics(
    profiles: &[SpineProfile],
    total_internal_links: usize,
    broken_internal_links: usize,
    last_body_spine: Option<SpineIdx>,
) -> BookMetrics {
    let linear_profiles: Vec<&SpineProfile> = profiles
        .iter()
        .filter(|p| p.linearity == SpineLinearity::Linear)
        .collect();
    let spine_files = linear_profiles.len();
    let total_chars: usize = linear_profiles.iter().map(|p| p.char_count).sum();
    let estimated_ade_pages: usize = linear_profiles.iter().map(|p| p.ade_pages).sum();
    let estimated_screen_pages: usize = linear_profiles.iter().map(|p| p.screen_pages).sum();

    let body_end_ade_page = match last_body_spine {
        Some(end_idx) => linear_profiles
            .iter()
            .filter(|p| p.spine_idx <= end_idx)
            .map(|p| p.ade_pages)
            .sum(),
        None => estimated_ade_pages,
    };

    let body_end_percent = body_end_ade_page
        .saturating_mul(100)
        .checked_div(estimated_ade_pages)
        .map_or(100, |pct| u8::try_from(pct.min(100)).unwrap_or(100));

    BookMetrics {
        spine_files,
        total_chars,
        estimated_ade_pages,
        estimated_screen_pages,
        body_end_ade_page,
        body_end_percent,
        total_internal_links,
        broken_internal_links,
    }
}

pub fn estimate_ade_pages(compressed_bytes: u64, raw_bytes: usize) -> usize {
    let effective = if compressed_bytes > 0 {
        usize::try_from(compressed_bytes).unwrap_or(raw_bytes)
    } else {
        // Approximate deflate compression (~45%) for newly synthesized files.
        (raw_bytes.saturating_mul(45) / 100).max(1)
    };
    effective.div_ceil(1024).max(1)
}

pub fn estimate_screen_pages(char_count: usize) -> usize {
    char_count.div_ceil(1800).max(1)
}

fn collect_links_from_element(
    el: &XmlElement,
    source_doc: &ArchivePath,
    source_spine: Option<SpineIdx>,
    in_sup: bool,
    out_edges: &mut Vec<LinkEdge>,
    broken_links: &mut Vec<BrokenLink>,
) {
    let local = el.local_name().to_ascii_lowercase();
    let now_in_sup = in_sup || local == "sup";

    // Track empty `<a id="..."></a>` siblings immediately preceding a link or `<sup>` link.
    let mut last_empty_anchor_id: Option<FragmentId> = None;

    for child in &el.children {
        match child {
            XmlNode::Element(child_el) => {
                let child_local = child_el.local_name().to_ascii_lowercase();
                if child_local == "a" {
                    if let Some(raw_href) = child_el.attr("href") {
                        if let Some(parsed_res) = parse_internal_href(source_doc, raw_href) {
                            match parsed_res {
                                Ok(target) => {
                                    let epub_type = child_el.attr_local("type").unwrap_or("");
                                    let has_noteref =
                                        epub_type.split_whitespace().any(|t| t == "noteref");
                                    let anchor_id = child_el.attr("id").and_then(FragmentId::parse);
                                    let anchor_classes =
                                        child_el.attr("class").map_or_default(|c| {
                                            c.split_whitespace().map(str::to_owned).collect()
                                        });
                                    out_edges.push(LinkEdge {
                                        source_doc: source_doc.clone(),
                                        source_spine,
                                        raw_href: raw_href.to_owned(),
                                        target,
                                        link_text: child_el.normalized_text(),
                                        in_sup: now_in_sup,
                                        has_noteref,
                                        anchor_id,
                                        anchor_classes,
                                        preceding_anchor_id: last_empty_anchor_id.clone(),
                                    });
                                }
                                Err(_) => {
                                    broken_links.push(BrokenLink {
                                        source_doc: source_doc.clone(),
                                        raw_ref: raw_href.to_owned(),
                                        reason: BrokenLinkReason::InvalidPath,
                                    });
                                }
                            }
                        }
                        last_empty_anchor_id = None;
                    } else if let Some(id) = child_el.attr("id").and_then(FragmentId::parse) {
                        if child_el.normalized_text().is_empty() {
                            last_empty_anchor_id = Some(id);
                        } else {
                            last_empty_anchor_id = None;
                        }
                    } else {
                        last_empty_anchor_id = None;
                    }
                } else {
                    let before_len = out_edges.len();
                    collect_links_from_element(
                        child_el,
                        source_doc,
                        source_spine,
                        now_in_sup,
                        out_edges,
                        broken_links,
                    );
                    // Propagate preceding empty anchor id into a single wrapped `<sup>` link
                    // like `<a id="ipg3fna"></a><sup><em><a href="...">a</a></em></sup>`.
                    if last_empty_anchor_id.is_some()
                        && matches!(child_local.as_str(), "sup" | "em" | "i" | "span")
                        && out_edges.len() == before_len + 1
                        && let Some(edge) = out_edges.get_mut(before_len)
                        && edge.preceding_anchor_id.is_none()
                    {
                        edge.preceding_anchor_id.clone_from(&last_empty_anchor_id);
                    }
                    last_empty_anchor_id = None;
                }
            }
            XmlNode::Text(t) if !t.trim().is_empty() => {
                last_empty_anchor_id = None;
            }
            _ => {}
        }
    }
}

fn extract_first_heading(doc: &XmlDoc) -> Option<String> {
    let body = doc.body()?;
    let mut found: Option<String> = None;
    body.walk_elements(&mut |el| {
        if found.is_some() {
            return;
        }
        let local = el.local_name().to_ascii_lowercase();
        if matches!(local.as_str(), "h1" | "h2" | "h3" | "h4") {
            let text = el.normalized_text();
            if !text.is_empty() {
                found = Some(text);
            }
        }
    });
    found
}

pub fn class_looks_like_footnote(class_attr: &str) -> bool {
    class_attr.split_whitespace().any(|cls| {
        let lower = cls.to_ascii_lowercase();
        lower.contains("footnote")
            || lower.contains("endnote")
            || lower.contains("rearnote")
            || lower == "fn"
            || lower.starts_with("fn-")
            || lower.starts_with("fn_")
            || lower == "note"
            || lower == "notetext"
    })
}

fn is_print_page_link(edge: &LinkEdge) -> bool {
    if edge
        .target
        .fragment
        .as_ref()
        .is_some_and(|f| f.as_str().to_ascii_lowercase().starts_with("page_"))
    {
        return true;
    }
    let text = edge.link_text.trim();
    if text.is_empty() || text.len() > 12 {
        return false;
    }
    let stripped = text.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | ' ' | 'n'));
    if stripped.is_empty() {
        return false;
    }
    stripped
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '-' | '\u{2013}' | '\u{2014}' | 'f'))
        || is_roman_numeral(stripped)
}

fn is_roman_numeral(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    !lower.is_empty()
        && lower.len() <= 10
        && lower
            .chars()
            .all(|c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c' | '-' | '\u{2013}'))
}

fn extract_px_value(css_decl: &str) -> Option<u32> {
    let (_, rhs) = css_decl.split_once(':')?;
    let token = rhs.trim().trim_end_matches(';').trim();
    let num_str = token.strip_suffix("px")?.trim();
    num_str.parse::<u32>().ok()
}
