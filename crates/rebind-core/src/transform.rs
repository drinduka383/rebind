use crate::diagnose::{BacklinkStatus, DiagnosisReport, FootnoteRelation, NotePlacement};
use crate::epub::{
    FileEntry, ManifestItem, NavData, NcxData, PackageData, ParsedData, SpineItem, TocEntry,
};
use crate::error::TransformError;
use crate::graph::BookGraph;
use crate::plan::{FixPlan, FootnoteMode, KepubFontScale, TapTargetStyle};
use crate::types::{ArchivePath, BookMetrics, FragmentId, ResourceId, parse_internal_href};
use crate::xml::{XmlDoc, XmlElement, XmlNode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const EPUB_NS: &str = "http://www.idpf.org/2007/ops";
const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";

/// Summary of deterministic mutations applied during `apply_transforms`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransformSummary {
    pub footnotes_upgraded: usize,
    pub backlinks_synthesized: usize,
    pub exploded_files_removed: usize,
    pub backmatter_files_removed: usize,
    pub backmatter_files_moved: usize,
    pub broken_links_cleaned: usize,
    pub calibre_spacers_removed: usize,
    pub css_rules_normalized: usize,
    pub upgraded_to_epub3: bool,
}

/// Complete post-transform container (Stage 6 payload, prior to mandatory `verify()`).
#[derive(Debug, Clone)]
pub struct TransformedData {
    pub files: BTreeMap<ArchivePath, FileEntry>,
    pub opf_path: ArchivePath,
    pub package: PackageData,
    pub docs: BTreeMap<ArchivePath, XmlDoc>,
    pub ncx: Option<NcxData>,
    pub nav: Option<NavData>,
    pub summary: TransformSummary,
    pub before_metrics: BookMetrics,
    pub original_last_body_path: Option<ArchivePath>,
    pub kepub_font_scale: KepubFontScale,
}

#[derive(Debug, Clone)]
struct PreparedNote {
    note_id: String,
    ref_id: String,
    label: String,
    content_nodes: Vec<XmlNode>,
    source_doc: ArchivePath,
}

/// Apply all planned, deterministic transforms to `ParsedData` using `DiagnosisReport` + `FixPlan`.
pub fn apply_plan(
    parsed: ParsedData,
    graph: &BookGraph,
    report: &DiagnosisReport,
    plan: &FixPlan,
) -> Result<TransformedData, TransformError> {
    let before_metrics = report.metrics.clone();
    let original_last_body_path = report
        .last_body_spine
        .and_then(|idx| graph.spine_profiles.get(idx.0))
        .map(|p| p.path.clone());

    let mut files = parsed.files;
    let opf_path = parsed.opf_path;
    let mut package = parsed.package;
    let mut docs = parsed.docs;
    let mut ncx = parsed.ncx;
    let mut nav = parsed.nav;
    let mut summary = TransformSummary::default();

    // Determine content directory for any synthesized assets (rebind.css, nav.xhtml, notes.xhtml).
    let asset_dir = infer_content_dir(&opf_path, &package.spine);

    let mut paths_to_remove: BTreeSet<ArchivePath> = plan.remove_spine_paths.clone();

    // -------------------------------------------------------------------------
    // PASS 1: Footnote extraction, upgrade, relocation, or stripping
    // -------------------------------------------------------------------------
    let exploded_set: BTreeSet<ArchivePath> =
        report.exploded_footnote_files.iter().cloned().collect();
    let consolidated_set: BTreeSet<ArchivePath> =
        report.consolidated_endnote_files.iter().cloned().collect();

    if plan.footnote_mode != FootnoteMode::KeepAsIs && !report.footnote_relations.is_empty() {
        let mut by_source: BTreeMap<ArchivePath, Vec<&FootnoteRelation>> = BTreeMap::new();
        for rel in &report.footnote_relations {
            if paths_to_remove.contains(&rel.source_doc) {
                continue;
            }
            by_source
                .entry(rel.source_doc.clone())
                .or_default()
                .push(rel);
        }

        // Snapshot target docs before mutating so extraction is 100% pure & order-independent.
        let target_snapshot = docs.clone();
        let mut all_appendix_notes: Vec<PreparedNote> = Vec::new();
        let mut global_counter = 0usize;
        let mut relocated_targets: BTreeSet<ArchivePath> = BTreeSet::new();
        let mut appendix_path_opt: Option<ArchivePath> = None;

        if plan.footnote_mode == FootnoteMode::PopupSingleAppendix {
            let p = make_sibling_path(asset_dir.as_deref(), "rebind_notes.xhtml")?;
            appendix_path_opt = Some(p);
        }

        for (source_path, rels) in &by_source {
            let mut chapter_notes: Vec<PreparedNote> = Vec::new();

            // Build lookup from raw_href -> prepared note metadata.
            let mut trigger_map: BTreeMap<String, (String, String, String)> = BTreeMap::new();

            for rel in rels {
                global_counter += 1;
                let ref_id = format!("rebind-fnref-{global_counter}");
                let note_id = format!("rebind-fn-{global_counter}");
                let label = if rel.trigger_text.is_empty() {
                    global_counter.to_string()
                } else {
                    rel.trigger_text.clone()
                };

                if plan.footnote_mode != FootnoteMode::StripFootnotes {
                    if let Some(target_doc) = target_snapshot.get(&rel.target_doc) {
                        let is_exploded = rel.note_placement == NotePlacement::ExplodedFile;
                        let extracted = extract_note_nodes(
                            target_doc,
                            rel.target_fragment.as_ref(),
                            is_exploded,
                            source_path,
                            &label,
                        );
                        if !extracted.is_empty() {
                            if rel.backlink_status == BacklinkStatus::Missing {
                                summary.backlinks_synthesized += 1;
                            }
                            let prepared = PreparedNote {
                                note_id: note_id.clone(),
                                ref_id: ref_id.clone(),
                                label: label.clone(),
                                content_nodes: extracted,
                                source_doc: source_path.clone(),
                            };
                            match plan.footnote_mode {
                                FootnoteMode::PopupEndOfChapter => chapter_notes.push(prepared),
                                FootnoteMode::PopupSingleAppendix => {
                                    all_appendix_notes.push(prepared);
                                }
                                FootnoteMode::StripFootnotes | FootnoteMode::KeepAsIs => {}
                            }
                            if is_exploded || consolidated_set.contains(&rel.target_doc) {
                                relocated_targets.insert(rel.target_doc.clone());
                            }
                        }
                    }
                } else if rel.note_placement == NotePlacement::ExplodedFile
                    || consolidated_set.contains(&rel.target_doc)
                {
                    relocated_targets.insert(rel.target_doc.clone());
                }

                let new_href = match plan.footnote_mode {
                    FootnoteMode::PopupEndOfChapter => format!("#{note_id}"),
                    FootnoteMode::PopupSingleAppendix => {
                        if let Some(app_path) = &appendix_path_opt {
                            format!("{}#{note_id}", source_path.relative_href_to(app_path))
                        } else {
                            format!("#{note_id}")
                        }
                    }
                    FootnoteMode::StripFootnotes | FootnoteMode::KeepAsIs => String::new(),
                };

                trigger_map.insert(rel.raw_href.clone(), (ref_id, new_href, label));
            }

            if let Some(source_doc) = docs.get_mut(source_path) {
                let Some(body) = source_doc.body_mut() else {
                    return Err(TransformError::MissingBody {
                        path: source_path.clone(),
                    });
                };

                if plan.footnote_mode == FootnoteMode::StripFootnotes {
                    let removed = strip_footnote_triggers(body, &trigger_map);
                    summary.footnotes_upgraded += removed;
                } else {
                    let rewritten =
                        rewrite_footnote_triggers(body, &trigger_map, plan.tap_target_style);
                    summary.footnotes_upgraded += rewritten;

                    if plan.footnote_mode == FootnoteMode::PopupEndOfChapter
                        && !chapter_notes.is_empty()
                    {
                        // Also remove old same-file footnote blocks if they were extracted & upgraded.
                        let section = build_chapter_footnotes_section(&chapter_notes);
                        body.children.push(XmlNode::Text("\n".to_owned()));
                        body.children.push(XmlNode::Element(section));
                    }
                }
            }
        }

        // Remove all exploded footnote files (and relocated consolidated endnote files).
        for exploded_path in &exploded_set {
            if paths_to_remove.insert(exploded_path.clone()) {
                summary.exploded_files_removed += 1;
            }
        }
        for target_path in &relocated_targets {
            if consolidated_set.contains(target_path) {
                paths_to_remove.insert(target_path.clone());
            }
        }

        // Synthesize consolidated appendix if requested.
        if let Some(app_path) = appendix_path_opt
            && !all_appendix_notes.is_empty()
        {
            let css_rel = make_sibling_path(asset_dir.as_deref(), "rebind.css")
                .map(|css| app_path.relative_href_to(&css))
                .ok();
            let notes_doc = build_appendix_notes_doc(
                &app_path,
                &all_appendix_notes,
                css_rel.as_deref(),
                &package.metadata.language,
            );
            let id = ResourceId("rebind_notes".to_owned());
            package.manifest.insert(
                id.clone(),
                ManifestItem {
                    id: id.clone(),
                    path: app_path.clone(),
                    media_type: "application/xhtml+xml".to_owned(),
                    properties: Vec::new(),
                },
            );
            package.spine.push(SpineItem {
                idref: id,
                path: app_path.clone(),
                // Non-linear auxiliary reference file: triggers pop-ups in Kobo KePub / KOReader /
                // Apple Books / Kindle while staying out of sequential page turning!
                linear: false,
            });
            docs.insert(app_path, notes_doc);
        }
    }

    // -------------------------------------------------------------------------
    // PASS 2: Backmatter removal & move-to-front reordering
    // -------------------------------------------------------------------------
    let explicit_backmatter_removals = plan.remove_spine_paths.len();
    summary.backmatter_files_removed = explicit_backmatter_removals;

    if !paths_to_remove.is_empty() {
        package.spine.retain(|s| !paths_to_remove.contains(&s.path));
        package
            .manifest
            .retain(|_, item| !paths_to_remove.contains(&item.path));
        package.guide.retain(|g| !paths_to_remove.contains(&g.path));
        for p in &paths_to_remove {
            docs.remove(p);
            files.remove(p);
        }
        if let Some(ncx_data) = &mut ncx {
            prune_toc_entries(&mut ncx_data.entries, &paths_to_remove);
        }
        if let Some(nav_data) = &mut nav {
            prune_toc_entries(&mut nav_data.entries, &paths_to_remove);
        }
    }

    if !plan.move_to_front_paths.is_empty() {
        let move_set: BTreeSet<ArchivePath> = plan.move_to_front_paths.iter().cloned().collect();
        let mut to_move: Vec<SpineItem> = Vec::new();
        let mut remaining: Vec<SpineItem> = Vec::new();
        for item in package.spine.drain(..) {
            if move_set.contains(&item.path) {
                to_move.push(item);
            } else {
                remaining.push(item);
            }
        }
        summary.backmatter_files_moved = to_move.len();
        // Insert right after cover/title/TOC front matter (index 1..=first_toc+1) or at start.
        let insert_pos = find_front_insert_position(&remaining, &package.guide);
        let tail = remaining.split_off(insert_pos);
        package.spine = remaining;
        package.spine.extend(to_move);
        package.spine.extend(tail);
    }

    // -------------------------------------------------------------------------
    // PASS 3: Structural hygiene, CSS polish, and dangling-link cleanup
    // -------------------------------------------------------------------------
    let rebind_css_path = make_sibling_path(asset_dir.as_deref(), "rebind.css")?;
    let need_rebind_css = summary.footnotes_upgraded > 0 || plan.fix_hygiene;
    if need_rebind_css {
        let css_content = build_rebind_css(plan.tap_target_style, plan.fix_hygiene);
        let css_bytes = css_content.into_bytes();
        let css_id = ResourceId("rebind_css".to_owned());
        package.manifest.insert(
            css_id.clone(),
            ManifestItem {
                id: css_id,
                path: rebind_css_path.clone(),
                media_type: "text/css".to_owned(),
                properties: Vec::new(),
            },
        );
        files.insert(
            rebind_css_path.clone(),
            FileEntry {
                compressed_size: 0,
                bytes: css_bytes,
            },
        );
    }

    if plan.fix_hygiene {
        // Normalize fixed-pixel width/height CSS rules in existing stylesheets.
        let css_paths: Vec<ArchivePath> = package
            .manifest
            .values()
            .filter(|m| {
                (m.media_type == "text/css" || m.path.is_css()) && m.path != rebind_css_path
            })
            .map(|m| m.path.clone())
            .collect();

        for css_path in css_paths {
            if let Some(entry) = files.get_mut(&css_path) {
                let text = String::from_utf8_lossy(&entry.bytes).into_owned();
                let (cleaned, count) = normalize_fixed_pixel_css(&text);
                if count > 0 {
                    entry.bytes = cleaned.into_bytes();
                    entry.compressed_size = 0;
                    summary.css_rules_normalized += count;
                }
            }
        }
    }

    // Build live anchor map across all surviving documents BEFORE cleaning dangling links.
    let mut live_anchors: BTreeMap<ArchivePath, BTreeSet<String>> = BTreeMap::new();
    for (doc_path, doc) in &docs {
        let mut ids = BTreeSet::new();
        doc.root.walk_elements(&mut |el| {
            if let Some(id) = el.attr("id") {
                ids.insert(id.to_owned());
            }
        });
        live_anchors.insert(doc_path.clone(), ids);
    }

    let live_files: BTreeSet<ArchivePath> =
        files.keys().cloned().chain(docs.keys().cloned()).collect();

    // Walk every surviving XHTML document to:
    // - Ensure EPUB 3 namespaces (`xmlns`, `xmlns:epub`) when upgrading
    // - Link `rebind.css`
    // - Remove empty `calibre_pb_*` spacer divs when `fix_hygiene` is enabled
    // - Unwrap any `<a href>` pointing to removed or missing files/fragments
    let doc_paths: Vec<ArchivePath> = docs.keys().cloned().collect();
    for doc_path in doc_paths {
        if let Some(doc) = docs.get_mut(&doc_path) {
            if plan.upgrade_to_epub3 {
                doc.root.set_attr("xmlns", XHTML_NS);
                doc.root.set_attr("xmlns:epub", EPUB_NS);
                // Always emit HTML5 doctype for EPUB 3 so WebKit readers (Kobo KePub, Apple Books)
                // stay in Standards Mode rather than Quirks Mode (which breaks font scaling!).
                doc.doctype = Some("html".to_owned());
            }

            if plan.fix_hygiene
                && let Some(head) = doc.head_mut()
            {
                prune_missing_head_links(head, &doc_path, &live_files);
            }

            if need_rebind_css {
                let rel_css = doc_path.relative_href_to(&rebind_css_path);
                if let Some(head) = doc.head_mut() {
                    let already_linked = head.child_elements().any(|el| {
                        el.local_name().eq_ignore_ascii_case("link")
                            && el.attr("href") == Some(rel_css.as_str())
                    });
                    if !already_linked {
                        let mut link = XmlElement::new("link");
                        link.set_attr("rel", "stylesheet");
                        link.set_attr("type", "text/css");
                        link.set_attr("href", rel_css);
                        head.children.push(XmlNode::Text("\n  ".to_owned()));
                        head.children.push(XmlNode::Element(link));
                    }
                }
            }

            if let Some(body) = doc.body_mut() {
                if plan.fix_hygiene {
                    summary.calibre_spacers_removed += remove_empty_calibre_spacers(body);
                }
                summary.broken_links_cleaned +=
                    unwrap_dangling_links(body, &doc_path, &live_files, &live_anchors);
            }
        }
    }

    // -------------------------------------------------------------------------
    // PASS 4: EPUB 3.0 upgrade (nav.xhtml synthesis + OPF 3.0 + updated NCX)
    // -------------------------------------------------------------------------
    if plan.upgrade_to_epub3 {
        summary.upgraded_to_epub3 = true;
        "3.0".clone_into(&mut package.metadata.opf_version);

        // Ensure cover image has EPUB 3 `cover-image` property.
        if let Some(cover_id) = &package.metadata.cover_id
            && let Some(item) = package.manifest.get_mut(cover_id)
            && !item.properties.iter().any(|p| p == "cover-image")
        {
            item.properties.push("cover-image".to_owned());
        }

        // Build clean TOC entries from existing NAV or NCX (or spine fallback).
        let toc_entries: Vec<TocEntry> = nav
            .as_ref()
            .map(|n| n.entries.clone())
            .filter(|e| !e.is_empty())
            .or_else(|| ncx.as_ref().map(|n| n.entries.clone()))
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| synthesize_toc_from_spine(&package.spine, &docs));

        let nav_path = if let Some(existing_nav) = &nav {
            existing_nav.path.clone()
        } else {
            // Place synthesized EPUB 3 nav right beside `content.opf` (same dir as `toc.ncx`)
            // so readers with relative-path depth quirks (notably Kobo firmware) always resolve
            // every TOC link identically to OPF/NCX paths.
            make_sibling_path(opf_path.parent_dir(), "rebind_nav.xhtml")?
        };

        let nav_doc = build_epub3_nav_doc(
            &nav_path,
            &package.metadata.title,
            &package.metadata.language,
            &toc_entries,
        );

        let nav_id = package
            .manifest
            .values()
            .find(|item| item.path == nav_path)
            .map_or_else(|| ResourceId("rebind_nav".to_owned()), |i| i.id.clone());

        package.manifest.insert(
            nav_id.clone(),
            ManifestItem {
                id: nav_id,
                path: nav_path.clone(),
                media_type: "application/xhtml+xml".to_owned(),
                properties: vec!["nav".to_owned()],
            },
        );
        docs.insert(nav_path.clone(), nav_doc);
        nav = Some(NavData {
            path: nav_path,
            entries: toc_entries.clone(),
        });

        // Keep NCX in sync too so EPUB 2 readers still have a spotless TOC.
        if let Some(ncx_data) = &mut ncx {
            ncx_data.entries = toc_entries;
        }
    }

    // Re-serialize modified XML documents back into `files` bytes so `verify` & `emit` see truth.
    for (doc_path, doc) in &docs {
        let xml_bytes = doc.to_xml_string().into_bytes();
        files.insert(
            doc_path.clone(),
            FileEntry {
                compressed_size: 0,
                bytes: xml_bytes,
            },
        );
    }

    if let Some(ncx_data) = &ncx {
        let ncx_doc = build_ncx_doc(ncx_data);
        files.insert(
            ncx_data.path.clone(),
            FileEntry {
                compressed_size: 0,
                bytes: ncx_doc.to_xml_string().into_bytes(),
            },
        );
    }

    let rebuilt_opf = build_opf_doc(&opf_path, &package);
    files.insert(
        opf_path.clone(),
        FileEntry {
            compressed_size: 0,
            bytes: rebuilt_opf.to_xml_string().into_bytes(),
        },
    );

    Ok(TransformedData {
        files,
        opf_path,
        package,
        docs,
        ncx,
        nav,
        summary,
        before_metrics,
        original_last_body_path,
        kepub_font_scale: plan.kepub_font_scale,
    })
}

fn infer_content_dir(opf_path: &ArchivePath, spine: &[SpineItem]) -> Option<String> {
    if let Some(first) = spine.iter().find(|s| s.path.parent_dir().is_some()) {
        return first.path.parent_dir().map(str::to_owned);
    }
    opf_path.parent_dir().map(str::to_owned)
}

fn make_sibling_path(dir: Option<&str>, file_name: &str) -> Result<ArchivePath, TransformError> {
    let raw = match dir {
        Some(d) if !d.is_empty() => format!("{d}/{file_name}"),
        _ => file_name.to_owned(),
    };
    Ok(ArchivePath::parse(&raw)?)
}

fn extract_note_nodes(
    target_doc: &XmlDoc,
    target_fragment: Option<&FragmentId>,
    is_exploded_file: bool,
    source_path: &ArchivePath,
    label: &str,
) -> Vec<XmlNode> {
    let Some(body) = target_doc.body() else {
        return Vec::new();
    };

    if is_exploded_file {
        let mut collected: Vec<XmlNode> = Vec::new();
        for child in &body.children {
            match child {
                XmlNode::Element(el) => {
                    if is_empty_calibre_spacer(el) {
                        continue;
                    }
                    let mut cloned = el.clone();
                    clean_extracted_note_element(&mut cloned, source_path, label);
                    collected.push(XmlNode::Element(cloned));
                }
                XmlNode::Text(t) if !t.trim().is_empty() => {
                    let mut p = XmlElement::new("p");
                    p.children.push(XmlNode::Text(t.trim().to_owned()));
                    collected.push(XmlNode::Element(p));
                }
                _ => {}
            }
        }
        return collected;
    }

    // Consolidated / same-file note: find the block owning or directly containing `#target_fragment`.
    if let Some(frag) = target_fragment
        && let Some(block) = find_note_block_for_id(body, frag.as_str())
    {
        let mut cloned = block.clone();
        clean_extracted_note_element(&mut cloned, source_path, label);
        if cloned.local_name().eq_ignore_ascii_case("aside")
            || cloned.local_name().eq_ignore_ascii_case("li")
        {
            return cloned.children;
        }
        return vec![XmlNode::Element(cloned)];
    }

    Vec::new()
}

fn find_note_block_for_id<'a>(el: &'a XmlElement, target_id: &str) -> Option<&'a XmlElement> {
    if el.attr("id") == Some(target_id) && is_block_tag(el.local_name()) {
        return Some(el);
    }
    for child in el.child_elements() {
        if child.attr("id") == Some(target_id) {
            if is_block_tag(child.local_name()) {
                return Some(child);
            }
            if is_block_tag(el.local_name()) {
                return Some(el);
            }
        }
        if let Some(found) = find_note_block_for_id(child, target_id) {
            return Some(found);
        }
    }
    None
}

fn is_block_tag(local: &str) -> bool {
    matches!(
        local.to_ascii_lowercase().as_str(),
        "p" | "aside" | "li" | "div" | "dd" | "blockquote"
    )
}

fn clean_extracted_note_element(el: &mut XmlElement, source_path: &ArchivePath, label: &str) {
    // Strip old `id` on block so `<aside id="rebind-fn-N">` owns the unique ID cleanly.
    el.remove_attr("id");

    // Strip empty leading `<a id="..."></a>`, old leading marker `<sup>`, and old backlinks to `source_path`.
    let mut new_children: Vec<XmlNode> = Vec::with_capacity(el.children.len());
    let mut stripped_leading_marker = false;

    for child in std::mem::take(&mut el.children) {
        match child {
            XmlNode::Element(mut cel) => {
                let local = cel.local_name().to_ascii_lowercase();
                if local == "a" && cel.attr("href").is_none() && cel.normalized_text().is_empty() {
                    continue;
                }
                if !stripped_leading_marker && local == "sup" {
                    let sup_txt = cel.normalized_text();
                    if sup_txt.trim() == label.trim() || sup_txt.trim().chars().count() <= 3 {
                        stripped_leading_marker = true;
                        continue;
                    }
                }
                if !stripped_leading_marker
                    && local == "a"
                    && let Some(href) = cel.attr("href")
                {
                    let a_txt = cel.normalized_text();
                    if href.contains(source_path.file_name()) || a_txt.trim() == label.trim() {
                        stripped_leading_marker = true;
                        continue;
                    }
                }
                // Strip any nested empty `<a id="..."></a>` or trailing backlink arrows.
                strip_nested_backlinks(&mut cel, source_path);
                new_children.push(XmlNode::Element(cel));
            }
            XmlNode::Text(t) => {
                if !stripped_leading_marker && t.trim().is_empty() {
                    continue;
                }
                if stripped_leading_marker && new_children.is_empty() {
                    let trimmed = t.trim_start();
                    if !trimmed.is_empty() {
                        new_children.push(XmlNode::Text(trimmed.to_owned()));
                    }
                } else {
                    new_children.push(XmlNode::Text(t));
                }
            }
            other => new_children.push(other),
        }
    }

    el.children = new_children;
}

fn strip_nested_backlinks(el: &mut XmlElement, source_path: &ArchivePath) {
    let mut out = Vec::with_capacity(el.children.len());
    for child in std::mem::take(&mut el.children) {
        match child {
            XmlNode::Element(mut cel) => {
                let local = cel.local_name().to_ascii_lowercase();
                if local == "a" && cel.attr("href").is_none() && cel.normalized_text().is_empty() {
                    continue;
                }
                if local == "a"
                    && let Some(href) = cel.attr("href")
                    && href.contains(source_path.file_name())
                {
                    let txt = cel.normalized_text();
                    if txt.chars().count() <= 4 || txt.contains('\u{21A9}') {
                        continue;
                    }
                }
                strip_nested_backlinks(&mut cel, source_path);
                out.push(XmlNode::Element(cel));
            }
            other => out.push(other),
        }
    }
    el.children = out;
}

fn build_chapter_footnotes_section(notes: &[PreparedNote]) -> XmlElement {
    let mut section = XmlElement::new("section");
    section.set_attr("epub:type", "footnotes");
    section.set_attr("role", "doc-endnotes");
    section.set_attr("class", "rebind-footnotes");

    for note in notes {
        let aside = build_note_aside(note, None);
        section.children.push(XmlNode::Text("\n  ".to_owned()));
        section.children.push(XmlNode::Element(aside));
    }
    section.children.push(XmlNode::Text("\n".to_owned()));
    section
}

fn build_note_aside(note: &PreparedNote, back_href_override: Option<&str>) -> XmlElement {
    let mut aside = XmlElement::new("aside");
    aside.set_attr("epub:type", "footnote");
    aside.set_attr("role", "doc-footnote");
    aside.set_attr("id", note.note_id.clone());
    aside.set_attr("class", "rebind-footnote");

    let back_href = back_href_override.map_or_else(|| format!("#{}", note.ref_id), str::to_owned);

    let mut back_a = XmlElement::new("a");
    back_a.set_attr("href", back_href);
    back_a.set_attr("role", "doc-backlink");
    back_a.set_attr("class", "rebind-noteback");
    back_a
        .children
        .push(XmlNode::Text(format!("{}.", note.label)));

    let mut nodes = note.content_nodes.clone();
    if let Some(XmlNode::Element(first_el)) = nodes.first_mut()
        && first_el.local_name().eq_ignore_ascii_case("p")
    {
        first_el.children.insert(0, XmlNode::Text(" ".to_owned()));
        first_el.children.insert(0, XmlNode::Element(back_a));
        aside.children = nodes;
        return aside;
    }

    let mut p = XmlElement::new("p");
    p.children.push(XmlNode::Element(back_a));
    p.children.push(XmlNode::Text(" ".to_owned()));
    p.children.extend(nodes);
    aside.children.push(XmlNode::Element(p));
    aside
}

fn build_appendix_notes_doc(
    appendix_path: &ArchivePath,
    notes: &[PreparedNote],
    css_rel: Option<&str>,
    language: &str,
) -> XmlDoc {
    let mut html = XmlElement::new("html");
    html.set_attr("xmlns", XHTML_NS);
    html.set_attr("xmlns:epub", EPUB_NS);
    html.set_attr("xml:lang", language);
    html.set_attr("lang", language);

    let mut head = XmlElement::new("head");
    let mut meta = XmlElement::new("meta");
    meta.set_attr("charset", "utf-8");
    head.children.push(XmlNode::Element(meta));
    let mut title = XmlElement::new("title");
    title.children.push(XmlNode::Text("Notes".to_owned()));
    head.children.push(XmlNode::Element(title));
    if let Some(css) = css_rel {
        let mut link = XmlElement::new("link");
        link.set_attr("rel", "stylesheet");
        link.set_attr("type", "text/css");
        link.set_attr("href", css);
        head.children.push(XmlNode::Element(link));
    }

    let mut body = XmlElement::new("body");
    let mut h1 = XmlElement::new("h1");
    h1.children.push(XmlNode::Text("Notes".to_owned()));
    body.children.push(XmlNode::Element(h1));

    let mut section = XmlElement::new("section");
    section.set_attr("epub:type", "endnotes");
    section.set_attr("role", "doc-endnotes");
    section.set_attr("class", "rebind-footnotes");

    for note in notes {
        let back_href = format!(
            "{}#{}",
            appendix_path.relative_href_to(&note.source_doc),
            note.ref_id
        );
        let aside = build_note_aside(note, Some(&back_href));
        section.children.push(XmlNode::Text("\n  ".to_owned()));
        section.children.push(XmlNode::Element(aside));
    }
    body.children.push(XmlNode::Element(section));

    html.children.push(XmlNode::Element(head));
    html.children.push(XmlNode::Element(body));

    XmlDoc {
        xml_decl: None,
        doctype: Some("html".to_owned()),
        root: html,
    }
}

fn rewrite_footnote_triggers(
    el: &mut XmlElement,
    trigger_map: &BTreeMap<String, (String, String, String)>,
    tap_style: TapTargetStyle,
) -> usize {
    let mut count = 0usize;

    // First clean empty backlink anchor `<a id="..."></a>` sitting directly before a rewritten trigger.
    let mut cleaned: Vec<XmlNode> = Vec::with_capacity(el.children.len());
    let children = std::mem::take(&mut el.children);
    let len = children.len();
    let mut i = 0usize;

    while i < len {
        let Some(node) = children.get(i).cloned() else {
            break;
        };
        if let XmlNode::Element(ref cel) = node
            && cel.local_name().eq_ignore_ascii_case("a")
            && cel.attr("href").is_none()
            && cel.normalized_text().is_empty()
            && cel.children.is_empty()
            && let Some(XmlNode::Element(next_el)) = children.get(i + 1)
            && element_contains_trigger(next_el, trigger_map)
        {
            i += 1;
            continue;
        }
        cleaned.push(node);
        i += 1;
    }

    for node in &mut cleaned {
        if let XmlNode::Element(cel) = node {
            if cel.local_name().eq_ignore_ascii_case("a")
                && let Some(raw_href) = cel.attr("href").map(str::to_owned)
                && let Some((ref_id, new_href, label)) = trigger_map.get(&raw_href)
            {
                cel.set_attr("id", ref_id.clone());
                cel.set_attr("href", new_href.clone());
                cel.set_attr("epub:type", "noteref");
                cel.set_attr("role", "doc-noteref");
                cel.add_class("rebind-noteref");
                match tap_style {
                    TapTargetStyle::Bracketed => {
                        let trimmed = label.trim();
                        if !trimmed.starts_with('[') && !trimmed.ends_with(']') {
                            cel.children = vec![XmlNode::Text(format!("[{trimmed}]"))];
                        }
                    }
                    TapTargetStyle::Underlined => {
                        cel.add_class("rebind-noteref-underlined");
                    }
                    TapTargetStyle::Unchanged => {}
                }
                count += 1;
                continue;
            }
            count += rewrite_footnote_triggers(cel, trigger_map, tap_style);
        }
    }

    el.children = cleaned;
    count
}

fn strip_footnote_triggers(
    el: &mut XmlElement,
    trigger_map: &BTreeMap<String, (String, String, String)>,
) -> usize {
    let mut removed = 0usize;
    let mut out: Vec<XmlNode> = Vec::with_capacity(el.children.len());
    let children = std::mem::take(&mut el.children);
    let len = children.len();
    let mut i = 0usize;

    while i < len {
        let Some(node) = children.get(i).cloned() else {
            break;
        };
        match node {
            XmlNode::Element(mut cel) => {
                let local = cel.local_name().to_ascii_lowercase();
                if local == "a"
                    && cel.attr("href").is_none()
                    && cel.normalized_text().is_empty()
                    && cel.children.is_empty()
                    && let Some(XmlNode::Element(next_el)) = children.get(i + 1)
                    && element_contains_trigger(next_el, trigger_map)
                {
                    i += 1;
                    continue;
                }
                if local == "a"
                    && let Some(raw_href) = cel.attr("href")
                    && trigger_map.contains_key(raw_href)
                {
                    removed += 1;
                    i += 1;
                    continue;
                }
                let sub_removed = strip_footnote_triggers(&mut cel, trigger_map);
                removed += sub_removed;
                // Drop now-empty `<sup>` or `<em>` wrappers that ONLY wrapped a stripped footnote trigger.
                if sub_removed > 0
                    && matches!(local.as_str(), "sup" | "em" | "i" | "span")
                    && cel.normalized_text().is_empty()
                    && cel.child_elements().next().is_none()
                {
                    i += 1;
                    continue;
                }
                out.push(XmlNode::Element(cel));
            }
            other => out.push(other),
        }
        i += 1;
    }

    el.children = out;
    removed
}

fn element_contains_trigger(
    el: &XmlElement,
    trigger_map: &BTreeMap<String, (String, String, String)>,
) -> bool {
    if el.local_name().eq_ignore_ascii_case("a")
        && let Some(href) = el.attr("href")
        && trigger_map.contains_key(href)
    {
        return true;
    }
    el.child_elements()
        .any(|c| element_contains_trigger(c, trigger_map))
}

fn prune_toc_entries(entries: &mut Vec<TocEntry>, removed: &BTreeSet<ArchivePath>) {
    entries.retain(|e| !removed.contains(&e.path));
    for entry in entries.iter_mut() {
        prune_toc_entries(&mut entry.children, removed);
    }
}

fn find_front_insert_position(spine: &[SpineItem], guide: &[crate::epub::GuideRef]) -> usize {
    if let Some(toc_ref) = guide
        .iter()
        .find(|g| g.ref_type.eq_ignore_ascii_case("toc"))
        && let Some(pos) = spine.iter().position(|s| s.path == toc_ref.path)
    {
        return (pos + 1).min(spine.len());
    }
    1usize.min(spine.len())
}

fn is_empty_calibre_spacer(el: &XmlElement) -> bool {
    el.local_name().eq_ignore_ascii_case("div")
        && el.attr("id").is_some_and(|id| id.starts_with("calibre_pb"))
        && el.normalized_text().is_empty()
        && el.child_elements().next().is_none()
}

fn prune_missing_head_links(
    head: &mut XmlElement,
    source_doc: &ArchivePath,
    live_files: &BTreeSet<ArchivePath>,
) {
    head.children.retain(|node| {
        if let XmlNode::Element(el) = node
            && el.local_name().eq_ignore_ascii_case("link")
            && let Some(href) = el.attr("href")
            && let Some(parsed) = parse_internal_href(source_doc, href)
        {
            return parsed.is_ok_and(|target| live_files.contains(&target.path));
        }
        true
    });
}

fn remove_empty_calibre_spacers(el: &mut XmlElement) -> usize {
    let mut removed = 0usize;
    let mut out = Vec::with_capacity(el.children.len());
    for child in std::mem::take(&mut el.children) {
        match child {
            XmlNode::Element(mut cel) => {
                if is_empty_calibre_spacer(&cel) {
                    removed += 1;
                    continue;
                }
                removed += remove_empty_calibre_spacers(&mut cel);
                out.push(XmlNode::Element(cel));
            }
            other => out.push(other),
        }
    }
    el.children = out;
    removed
}

fn unwrap_dangling_links(
    el: &mut XmlElement,
    source_doc: &ArchivePath,
    live_files: &BTreeSet<ArchivePath>,
    live_anchors: &BTreeMap<ArchivePath, BTreeSet<String>>,
) -> usize {
    let mut cleaned = 0usize;
    let mut out = Vec::with_capacity(el.children.len());
    for child in std::mem::take(&mut el.children) {
        match child {
            XmlNode::Element(mut cel) => {
                cleaned += unwrap_dangling_links(&mut cel, source_doc, live_files, live_anchors);
                if cel.local_name().eq_ignore_ascii_case("a")
                    && let Some(raw_href) = cel.attr("href")
                    && let Some(parsed) = parse_internal_href(source_doc, raw_href)
                {
                    let is_dangling = match parsed {
                        Err(_) => true,
                        Ok(target) => {
                            if !live_files.contains(&target.path) {
                                true
                            } else if let Some(frag) = target.fragment {
                                live_anchors
                                    .get(&target.path)
                                    .is_some_and(|ids| !ids.contains(frag.as_str()))
                            } else {
                                false
                            }
                        }
                    };
                    if is_dangling {
                        cleaned += 1;
                        // Preserve visible link text / children while removing the dead hyperlink.
                        out.extend(cel.children);
                        continue;
                    }
                }
                out.push(XmlNode::Element(cel));
            }
            other => out.push(other),
        }
    }
    el.children = out;
    cleaned
}

fn normalize_fixed_pixel_css(css: &str) -> (String, usize) {
    let mut out = String::with_capacity(css.len());
    let mut count = 0usize;
    let mut in_body_block = false;
    for line in css.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.contains('{') {
            let selector = lower.split('{').next().unwrap_or("").trim();
            in_body_block = !selector.is_empty()
                && selector
                    .split(',')
                    .all(|s| matches!(s.trim(), "html" | "body" | ".calibre" | "body.calibre"));
        }
        let semi = if trimmed.ends_with(';') { ";" } else { "" };
        if lower.starts_with("width:") && lower.contains("px") && is_large_px_decl(&lower) {
            out.push_str("    max-width: 100%");
            out.push_str(semi);
            out.push('\n');
            count += 1;
        } else if lower.starts_with("height:") && lower.contains("px") && is_large_px_decl(&lower) {
            out.push_str("    height: auto");
            out.push_str(semi);
            out.push('\n');
            count += 1;
        } else if in_body_block
            && ((lower.starts_with("font-family:") && !lower.contains("monospace"))
                || lower.starts_with("font-size:")
                || lower.starts_with("line-height:"))
        {
            // Drop root/body/`.calibre` font-family, font-size, and line-height locks so the
            // e-reader's native font, font-size, and line-spacing sliders aren't overridden by
            // `.calibre` CSS specificity (`0,1,0` > `body` `0,0,1`).
            count += 1;
        } else {
            out.push_str(line);
            out.push('\n');
        }
        if trimmed.contains('}') {
            in_body_block = false;
        }
    }
    (out, count)
}

fn is_large_px_decl(lower: &str) -> bool {
    lower
        .split_once(':')
        .and_then(|(_, rhs)| rhs.trim().trim_end_matches(';').trim().strip_suffix("px"))
        .and_then(|n| n.trim().parse::<u32>().ok())
        .is_some_and(|px| px >= 180)
}

fn build_rebind_css(tap_style: TapTargetStyle, fix_hygiene: bool) -> String {
    let mut css = String::from(
        "/* Added by Rebind for universal EPUB 3 pop-up footnotes & clean e-reader layout */\n\
         a.rebind-noteref {\n\
           text-decoration: none;\n\
           font-style: normal;\n\
           padding: 0 0.18em;\n\
         }\n",
    );
    if tap_style == TapTargetStyle::Underlined {
        css.push_str(
            "a.rebind-noteref-underlined {\n\
               text-decoration: underline;\n\
               text-underline-offset: 2px;\n\
             }\n",
        );
    }
    css.push_str(
        "section.rebind-footnotes {\n\
           margin-top: 1.6em;\n\
           padding-top: 0.75em;\n\
           border-top: 1px solid currentColor;\n\
           font-size: 0.88em;\n\
         }\n\
         aside.rebind-footnote {\n\
           margin: 0.45em 0;\n\
         }\n\
         a.rebind-noteback {\n\
           font-weight: bold;\n\
           text-decoration: none;\n\
           margin-right: 0.3em;\n\
         }\n",
    );
    if fix_hygiene {
        css.push_str(
            "img {\n\
               max-width: 100%;\n\
               height: auto;\n\
             }\n",
        );
    }
    css
}

fn synthesize_toc_from_spine(
    spine: &[SpineItem],
    docs: &BTreeMap<ArchivePath, XmlDoc>,
) -> Vec<TocEntry> {
    let mut entries = Vec::new();
    for (idx, item) in spine.iter().enumerate() {
        let label = docs
            .get(&item.path)
            .and_then(XmlDoc::body)
            .and_then(|body| {
                let mut heading = None;
                body.walk_elements(&mut |el| {
                    if heading.is_none()
                        && matches!(
                            el.local_name().to_ascii_lowercase().as_str(),
                            "h1" | "h2" | "h3"
                        )
                    {
                        let t = el.normalized_text();
                        if !t.is_empty() {
                            heading = Some(t);
                        }
                    }
                });
                heading
            })
            .unwrap_or_else(|| format!("Section {}", idx + 1));
        entries.push(TocEntry {
            label,
            path: item.path.clone(),
            fragment: None,
            children: Vec::new(),
        });
    }
    entries
}

fn build_epub3_nav_doc(
    nav_path: &ArchivePath,
    title: &str,
    language: &str,
    entries: &[TocEntry],
) -> XmlDoc {
    let mut html = XmlElement::new("html");
    html.set_attr("xmlns", XHTML_NS);
    html.set_attr("xmlns:epub", EPUB_NS);
    html.set_attr("xml:lang", language);
    html.set_attr("lang", language);

    let mut head = XmlElement::new("head");
    let mut meta = XmlElement::new("meta");
    meta.set_attr("charset", "utf-8");
    head.children.push(XmlNode::Element(meta));
    let mut title_el = XmlElement::new("title");
    title_el.children.push(XmlNode::Text(title.to_owned()));
    head.children.push(XmlNode::Element(title_el));

    let mut body = XmlElement::new("body");
    let mut nav = XmlElement::new("nav");
    nav.set_attr("epub:type", "toc");
    nav.set_attr("id", "toc");
    let mut h1 = XmlElement::new("h1");
    h1.children.push(XmlNode::Text("Contents".to_owned()));
    nav.children.push(XmlNode::Element(h1));
    nav.children
        .push(XmlNode::Element(build_nav_ol(nav_path, entries)));
    body.children.push(XmlNode::Element(nav));

    html.children.push(XmlNode::Element(head));
    html.children.push(XmlNode::Element(body));

    XmlDoc {
        xml_decl: None,
        doctype: Some("html".to_owned()),
        root: html,
    }
}

fn build_nav_ol(nav_path: &ArchivePath, entries: &[TocEntry]) -> XmlElement {
    let mut ol = XmlElement::new("ol");
    for entry in entries {
        let mut li = XmlElement::new("li");
        let mut a = XmlElement::new("a");
        let mut href = nav_path.relative_href_to(&entry.path);
        if let Some(frag) = &entry.fragment {
            href.push('#');
            href.push_str(frag.as_str());
        }
        a.set_attr("href", href);
        a.children.push(XmlNode::Text(entry.label.clone()));
        li.children.push(XmlNode::Element(a));
        if !entry.children.is_empty() {
            li.children
                .push(XmlNode::Element(build_nav_ol(nav_path, &entry.children)));
        }
        ol.children.push(XmlNode::Element(li));
    }
    ol
}

fn build_ncx_doc(ncx: &NcxData) -> XmlDoc {
    let mut root = XmlElement::new("ncx");
    root.set_attr("xmlns", "http://www.daisy.org/z3986/2005/ncx/");
    root.set_attr("version", "2005-1");

    let mut head = XmlElement::new("head");
    for (name, content) in [
        ("dtb:uid", ncx.uid.as_str()),
        ("dtb:depth", "2"),
        ("dtb:totalPageCount", "0"),
        ("dtb:maxPageNumber", "0"),
    ] {
        let mut m = XmlElement::new("meta");
        m.set_attr("name", name);
        m.set_attr("content", content);
        head.children.push(XmlNode::Element(m));
    }
    root.children.push(XmlNode::Element(head));

    let mut doc_title = XmlElement::new("docTitle");
    let mut text = XmlElement::new("text");
    text.children.push(XmlNode::Text(ncx.title.clone()));
    doc_title.children.push(XmlNode::Element(text));
    root.children.push(XmlNode::Element(doc_title));

    let mut nav_map = XmlElement::new("navMap");
    let mut play_order = 0usize;
    for entry in &ncx.entries {
        nav_map.children.push(XmlNode::Element(build_ncx_point(
            &ncx.path,
            entry,
            &mut play_order,
        )));
    }
    root.children.push(XmlNode::Element(nav_map));

    XmlDoc {
        xml_decl: None,
        doctype: None,
        root,
    }
}

fn build_ncx_point(ncx_path: &ArchivePath, entry: &TocEntry, play_order: &mut usize) -> XmlElement {
    *play_order += 1;
    let mut np = XmlElement::new("navPoint");
    np.set_attr("id", format!("navPoint-{play_order}"));
    np.set_attr("playOrder", play_order.to_string());

    let mut label = XmlElement::new("navLabel");
    let mut text = XmlElement::new("text");
    text.children.push(XmlNode::Text(entry.label.clone()));
    label.children.push(XmlNode::Element(text));
    np.children.push(XmlNode::Element(label));

    let mut content = XmlElement::new("content");
    let mut src = ncx_path.relative_href_to(&entry.path);
    if let Some(frag) = &entry.fragment {
        src.push('#');
        src.push_str(frag.as_str());
    }
    content.set_attr("src", src);
    np.children.push(XmlNode::Element(content));

    for child in &entry.children {
        np.children.push(XmlNode::Element(build_ncx_point(
            ncx_path, child, play_order,
        )));
    }
    np
}

fn build_opf_doc(opf_path: &ArchivePath, package: &PackageData) -> XmlDoc {
    let mut opf = package.raw_opf.clone();
    opf.root
        .set_attr("version", package.metadata.opf_version.clone());

    // Ensure `dcterms:modified` metadata exists for EPUB 3 compliance.
    if package.metadata.opf_version.starts_with('3')
        && let Some(meta_el) = opf.root.find_first_local_mut("metadata")
    {
        let has_modified = meta_el
            .child_elements()
            .any(|el| el.local_name() == "meta" && el.attr("property") == Some("dcterms:modified"));
        if !has_modified {
            let mut m = XmlElement::new("meta");
            m.set_attr("property", "dcterms:modified");
            m.children
                .push(XmlNode::Text("2026-01-01T00:00:00Z".to_owned()));
            meta_el.children.push(XmlNode::Text("\n    ".to_owned()));
            meta_el.children.push(XmlNode::Element(m));
        }
    }

    // Rebuild `<manifest>` cleanly from `package.manifest`.
    if let Some(man_el) = opf.root.find_first_local_mut("manifest") {
        man_el.children.clear();
        for item in package.manifest.values() {
            let mut el = XmlElement::new("item");
            el.set_attr("id", item.id.0.clone());
            el.set_attr("href", opf_path.relative_href_to(&item.path));
            el.set_attr("media-type", item.media_type.clone());
            if !item.properties.is_empty() {
                el.set_attr("properties", item.properties.join(" "));
            }
            man_el.children.push(XmlNode::Text("\n    ".to_owned()));
            man_el.children.push(XmlNode::Element(el));
        }
        man_el.children.push(XmlNode::Text("\n  ".to_owned()));
    }

    // Rebuild `<spine>` cleanly from `package.spine`.
    if let Some(spine_el) = opf.root.find_first_local_mut("spine") {
        spine_el.children.clear();
        if let Some(toc_id) = &package.spine_toc_id {
            if package.manifest.contains_key(toc_id) {
                spine_el.set_attr("toc", toc_id.0.clone());
            } else {
                spine_el.remove_attr("toc");
            }
        }
        for itemref in &package.spine {
            let mut el = XmlElement::new("itemref");
            el.set_attr("idref", itemref.idref.0.clone());
            if !itemref.linear {
                el.set_attr("linear", "no");
            }
            spine_el.children.push(XmlNode::Text("\n    ".to_owned()));
            spine_el.children.push(XmlNode::Element(el));
        }
        spine_el.children.push(XmlNode::Text("\n  ".to_owned()));
    }

    // Rebuild `<guide>` cleanly if present.
    if let Some(guide_el) = opf.root.find_first_local_mut("guide") {
        guide_el.children.clear();
        for g in &package.guide {
            let mut el = XmlElement::new("reference");
            el.set_attr("type", g.ref_type.clone());
            el.set_attr("title", g.title.clone());
            let mut href = opf_path.relative_href_to(&g.path);
            if let Some(frag) = &g.fragment {
                href.push('#');
                href.push_str(frag.as_str());
            }
            el.set_attr("href", href);
            guide_el.children.push(XmlNode::Text("\n    ".to_owned()));
            guide_el.children.push(XmlNode::Element(el));
        }
        guide_el.children.push(XmlNode::Text("\n  ".to_owned()));
    }

    opf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_normalizer_drops_body_and_calibre_font_locks_but_keeps_headings_and_mono() {
        let input = "\
.calibre {
    display: block;
    font-family: \"Charis\";
    font-size: 1em;
    line-height: 1.2;
    margin: 0 5pt
}
.h1 {
    font-size: 1.375em;
    line-height: 1.2;
}
.calibre14 {
    height: 612px;
    width: 450px
}
body {
    font-family: monospace;
}
";
        let (out, count) = normalize_fixed_pixel_css(input);
        assert_eq!(count, 5);
        assert!(!out.contains("Charis"));
        assert!(!out.contains("font-size: 1em;"));
        assert!(out.contains("font-size: 1.375em;"));
        assert!(out.contains("max-width: 100%"));
        assert!(out.contains("height: auto"));
        assert!(out.contains("font-family: monospace;"));
    }
}
