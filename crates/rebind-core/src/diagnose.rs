use crate::epub::{BookMetadata, ParsedData};
use crate::graph::{
    BookGraph, DocumentKindHint, FootnoteMarkupHint, LinkEdge, SpineProfile, compute_metrics,
};
use crate::types::{ArchivePath, BookMetrics, FindingId, FragmentId, SpineIdx};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Confidence level assigned to heuristic structural classifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

/// Severity of a diagnostic finding for the reader's day-to-day experience.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    Warning,
    Info,
}

/// Role assigned to a trailing backmatter section after the final content chapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackmatterRole {
    Index,
    Endnotes,
    Bibliography,
    Chronology,
    Glossary,
    Acknowledgements,
    AboutAuthor,
    AlsoBy,
    Preview,
    Colophon,
    Unknown,
}

/// A detected trailing backmatter item that inflates page count / blocks 100% Finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackmatterCandidate {
    pub spine_idx: SpineIdx,
    pub path: ArchivePath,
    pub title: String,
    pub role: BackmatterRole,
    pub confidence: Confidence,
    pub ade_pages: usize,
    pub screen_pages: usize,
    pub word_count: usize,
    pub link_count: usize,
    pub page_ref_links: usize,
    pub recommended_action: BackmatterRecommendation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackmatterRecommendation {
    Remove,
    MoveToFront,
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerSemantics {
    Epub3Noteref,
    LegacyLink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerVisibility {
    Standard,
    LowVisibility,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotePlacement {
    ExplodedFile,
    ConsolidatedFile,
    SameDocument,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetAnchorKind {
    SemanticAside,
    EmptyAnchor,
    LegacyElement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacklinkStatus {
    Present,
    Missing,
}

/// A concrete footnote relation between an in-text trigger and a note target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FootnoteRelation {
    pub source_doc: ArchivePath,
    pub source_spine: SpineIdx,
    pub raw_href: String,
    pub trigger_text: String,
    pub trigger_anchor_id: Option<FragmentId>,
    pub trigger_semantics: TriggerSemantics,
    pub trigger_visibility: TriggerVisibility,
    pub target_doc: ArchivePath,
    pub target_spine: Option<SpineIdx>,
    pub target_fragment: Option<FragmentId>,
    pub note_placement: NotePlacement,
    pub target_anchor_kind: TargetAnchorKind,
    pub backlink_status: BacklinkStatus,
}

/// Specific structured payload of each diagnostic finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindingKind {
    ExplodedFootnoteFiles {
        file_count: usize,
        estimated_extra_ade_pages: usize,
        first_spine_idx: SpineIdx,
        last_spine_idx: SpineIdx,
    },
    LegacyOrBrokenFootnotes {
        total_footnotes: usize,
        missing_epub3_semantics: usize,
        empty_anchor_targets: usize,
        missing_backlinks: usize,
        low_visibility_triggers: usize,
    },
    PrintStyleIndex {
        spine_idx: SpineIdx,
        path: ArchivePath,
        title: String,
        ade_pages: usize,
        screen_pages: usize,
        print_page_links: usize,
    },
    TrailingBackmatter {
        items: Vec<BackmatterCandidate>,
        total_extra_ade_pages: usize,
    },
    StructuralHygiene {
        opf_version: String,
        missing_epub3_nav: bool,
        broken_internal_links: usize,
        calibre_spacer_files: usize,
        fixed_pixel_css_rules: usize,
    },
}

/// A user-facing diagnostic finding produced by the pure analyzer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub id: FindingId,
    pub severity: Severity,
    pub confidence: Confidence,
    pub title: String,
    pub summary: String,
    pub page_impact: usize,
    pub details: FindingKind,
}

/// Complete, serializable diagnostic report for CLI, Web UI, and `KOReader`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosisReport {
    pub metadata: BookMetadata,
    pub metrics: BookMetrics,
    pub last_body_spine: Option<SpineIdx>,
    pub last_body_title: Option<String>,
    pub findings: Vec<Finding>,
    pub backmatter_candidates: Vec<BackmatterCandidate>,
    pub exploded_footnote_files: Vec<ArchivePath>,
    pub consolidated_endnote_files: Vec<ArchivePath>,
    #[serde(skip)]
    pub footnote_relations: Vec<FootnoteRelation>,
}

/// Run all pure structural analyzers over `ParsedData` + `BookGraph`.
pub fn diagnose_book(parsed: &ParsedData, graph: &BookGraph) -> DiagnosisReport {
    // 1. Identify print-style index files first so links *from* an index don't confuse note detection.
    let mut index_paths: BTreeSet<ArchivePath> = BTreeSet::new();
    for profile in &graph.spine_profiles {
        if is_print_style_index(profile) {
            index_paths.insert(profile.path.clone());
        }
    }

    // 2. Detect exploded single-footnote files.
    let exploded_set = detect_exploded_footnote_files(graph, &index_paths);

    // 3. Detect consolidated endnotes/footnotes spine files (e.g., single `notes.xhtml`).
    let consolidated_set = detect_consolidated_endnote_files(graph, &exploded_set, &index_paths);

    // 4. Identify the last real content chapter in the spine.
    let last_body_spine =
        find_last_body_spine(graph, &exploded_set, &index_paths, &consolidated_set);
    let last_body_title = last_body_spine.and_then(|idx| {
        graph
            .spine_profiles
            .get(idx.0)
            .and_then(|p| p.toc_label.clone().or_else(|| p.first_heading.clone()))
    });

    // 5. Catalog all footnote relations across exploded files, consolidated note files, and same-file notes.
    let footnote_relations =
        collect_footnote_relations(graph, &exploded_set, &consolidated_set, &index_paths);

    // 6. Classify trailing linear backmatter sitting after `last_body_spine`.
    let mut backmatter_candidates = Vec::new();
    if let Some(last_body) = last_body_spine {
        for profile in &graph.spine_profiles {
            if profile.spine_idx <= last_body
                || profile.linearity != crate::graph::SpineLinearity::Linear
            {
                continue;
            }
            if exploded_set.contains(&profile.path) {
                continue;
            }
            let (role, confidence, recommended_action) =
                classify_backmatter(profile, &index_paths, &consolidated_set);
            let title = profile
                .toc_label
                .clone()
                .or_else(|| profile.first_heading.clone())
                .unwrap_or_else(|| profile.path.file_name().to_owned());

            backmatter_candidates.push(BackmatterCandidate {
                spine_idx: profile.spine_idx,
                path: profile.path.clone(),
                title,
                role,
                confidence,
                ade_pages: profile.ade_pages,
                screen_pages: profile.screen_pages,
                word_count: profile.word_count,
                link_count: profile.outgoing_links,
                page_ref_links: profile.page_ref_links,
                recommended_action,
            });
        }
    }

    // 7. Recompute top-level metrics with accurate `last_body_spine` boundary.
    let metrics = compute_metrics(
        &graph.spine_profiles,
        graph.links.len(),
        graph.broken_links.len(),
        last_body_spine,
    );

    // 8. Assemble structured findings.
    let mut findings: Vec<Finding> = Vec::new();

    if !exploded_set.is_empty() {
        let mut extra_pages = 0usize;
        let mut first_idx = SpineIdx(usize::MAX);
        let mut last_idx = SpineIdx(0);
        for profile in &graph.spine_profiles {
            if exploded_set.contains(&profile.path) {
                extra_pages += profile.ade_pages;
                if profile.spine_idx < first_idx {
                    first_idx = profile.spine_idx;
                }
                if profile.spine_idx > last_idx {
                    last_idx = profile.spine_idx;
                }
            }
        }
        findings.push(Finding {
            id: FindingId("exploded_footnotes".to_owned()),
            severity: Severity::Critical,
            confidence: Confidence::High,
            title: format!(
                "{} footnotes split into separate files",
                exploded_set.len()
            ),
            summary: format!(
                "Every single footnote sits in its own HTML file, forcing ~{extra_pages} extra pages and inflating reading progress."
            ),
            page_impact: extra_pages,
            details: FindingKind::ExplodedFootnoteFiles {
                file_count: exploded_set.len(),
                estimated_extra_ade_pages: extra_pages,
                first_spine_idx: first_idx,
                last_spine_idx: last_idx,
            },
        });
    }

    if !footnote_relations.is_empty() {
        let total = footnote_relations.len();
        let missing_sem = footnote_relations
            .iter()
            .filter(|r| {
                r.trigger_semantics != TriggerSemantics::Epub3Noteref
                    || r.target_anchor_kind != TargetAnchorKind::SemanticAside
            })
            .count();
        let empty_targets = footnote_relations
            .iter()
            .filter(|r| r.target_anchor_kind == TargetAnchorKind::EmptyAnchor)
            .count();
        let missing_backlinks = footnote_relations
            .iter()
            .filter(|r| r.backlink_status == BacklinkStatus::Missing)
            .count();
        let low_vis = footnote_relations
            .iter()
            .filter(|r| r.trigger_visibility == TriggerVisibility::LowVisibility)
            .count();

        if missing_sem > 0 || empty_targets > 0 || missing_backlinks > 0 || low_vis > 0 {
            findings.push(Finding {
                id: FindingId("legacy_footnotes".to_owned()),
                severity: if missing_sem > 0 || empty_targets > 0 {
                    Severity::Warning
                } else {
                    Severity::Info
                },
                confidence: Confidence::High,
                title: format!("{total} footnotes need EPUB 3 pop-up / link repair"),
                summary: format!(
                    "{missing_sem} lack EPUB 3 pop-up tags, {empty_targets} target empty anchor tags, {missing_backlinks} lack return backlinks, and {low_vis} have tiny un-underlined triggers."
                ),
                page_impact: 0,
                details: FindingKind::LegacyOrBrokenFootnotes {
                    total_footnotes: total,
                    missing_epub3_semantics: missing_sem,
                    empty_anchor_targets: empty_targets,
                    missing_backlinks,
                    low_visibility_triggers: low_vis,
                },
            });
        }
    }

    for profile in &graph.spine_profiles {
        if index_paths.contains(&profile.path) {
            let title = profile
                .toc_label
                .clone()
                .or_else(|| profile.first_heading.clone())
                .unwrap_or_else(|| "Index".to_owned());
            findings.push(Finding {
                id: FindingId(format!("print_index_{}", profile.spine_idx.0)),
                severity: Severity::Warning,
                confidence: Confidence::High,
                title: format!("Print-style Index ({} pages, {} links)", profile.ade_pages, profile.page_ref_links),
                summary: format!(
                    "'{title}' copies paperback page numbers into the e-book ({} ADE pages / ~{} screens) and delays book completion.",
                    profile.ade_pages, profile.screen_pages
                ),
                page_impact: profile.ade_pages,
                details: FindingKind::PrintStyleIndex {
                    spine_idx: profile.spine_idx,
                    path: profile.path.clone(),
                    title,
                    ade_pages: profile.ade_pages,
                    screen_pages: profile.screen_pages,
                    print_page_links: profile.page_ref_links,
                },
            });
        }
    }

    let non_index_backmatter: Vec<BackmatterCandidate> = backmatter_candidates
        .iter()
        .filter(|b| b.role != BackmatterRole::Index)
        .cloned()
        .collect();
    if !non_index_backmatter.is_empty() {
        let extra: usize = non_index_backmatter.iter().map(|b| b.ade_pages).sum();
        findings.push(Finding {
            id: FindingId("trailing_backmatter".to_owned()),
            severity: Severity::Info,
            confidence: Confidence::Medium,
            title: format!(
                "{} trailing backmatter section(s) after final chapter",
                non_index_backmatter.len()
            ),
            summary: format!(
                "Adds ~{extra} page(s) after the main text, delaying automatic 100% Finished status."
            ),
            page_impact: extra,
            details: FindingKind::TrailingBackmatter {
                items: non_index_backmatter,
                total_extra_ade_pages: extra,
            },
        });
    }

    let missing_epub3_nav =
        parsed.nav.is_none() || !parsed.package.metadata.opf_version.starts_with('3');
    let calibre_spacer_files = graph
        .spine_profiles
        .iter()
        .filter(|p| p.has_calibre_pb)
        .count();
    let broken_count = graph.broken_links.len();
    let fixed_px_count = graph.css_fixed_pixel_rules.len();

    if missing_epub3_nav || broken_count > 0 || calibre_spacer_files > 0 || fixed_px_count > 0 {
        findings.push(Finding {
            id: FindingId("structural_hygiene".to_owned()),
            severity: if broken_count > 0 {
                Severity::Warning
            } else {
                Severity::Info
            },
            confidence: Confidence::High,
            title: "EPUB container & layout hygiene".to_owned(),
            summary: format!(
                "OPF v{}, broken internal links: {broken_count}, Calibre spacer divs: {calibre_spacer_files} file(s), fixed-px CSS rules: {fixed_px_count}.",
                parsed.package.metadata.opf_version
            ),
            page_impact: 0,
            details: FindingKind::StructuralHygiene {
                opf_version: parsed.package.metadata.opf_version.clone(),
                missing_epub3_nav,
                broken_internal_links: broken_count,
                calibre_spacer_files,
                fixed_pixel_css_rules: fixed_px_count,
            },
        });
    }

    let exploded_footnote_files: Vec<ArchivePath> = graph
        .spine_profiles
        .iter()
        .filter(|p| exploded_set.contains(&p.path))
        .map(|p| p.path.clone())
        .collect();
    let consolidated_endnote_files: Vec<ArchivePath> = graph
        .spine_profiles
        .iter()
        .filter(|p| consolidated_set.contains(&p.path))
        .map(|p| p.path.clone())
        .collect();

    DiagnosisReport {
        metadata: parsed.package.metadata.clone(),
        metrics,
        last_body_spine,
        last_body_title,
        findings,
        backmatter_candidates,
        exploded_footnote_files,
        consolidated_endnote_files,
        footnote_relations,
    }
}

fn is_print_style_index(profile: &SpineProfile) -> bool {
    if profile.document_kind == DocumentKindHint::TableOfContents {
        return false;
    }
    let heading_is_index = [
        profile.toc_label.as_deref(),
        profile.first_heading.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|s| {
        let l = s
            .trim()
            .trim_end_matches(['.', ':', ';'])
            .to_ascii_lowercase();
        l == "index"
            || l == "general index"
            || l == "subject index"
            || l == "name index"
            || l.starts_with("index of ")
    });
    if heading_is_index
        && profile.outgoing_links >= 20
        && profile.page_ref_links.saturating_mul(160) >= profile.char_count
    {
        return true;
    }
    // Without an explicit "Index" heading, require BOTH high numeric-link share (>=60%)
    // AND high link density (>= ~1 page-ref link per 80 chars, i.e. ~13+ links per 100 words)
    // so normal prose chapters with 50-100 numbered footnote links are never misclassified.
    if profile.outgoing_links >= 50 {
        let ratio = (profile.page_ref_links.saturating_mul(100)) / profile.outgoing_links;
        let dense_links = profile.page_ref_links.saturating_mul(80) >= profile.char_count;
        if ratio >= 60 && dense_links {
            return true;
        }
    }
    false
}

fn detect_exploded_footnote_files(
    graph: &BookGraph,
    index_paths: &BTreeSet<ArchivePath>,
) -> BTreeSet<ArchivePath> {
    let toc_doc_paths: BTreeSet<&ArchivePath> = graph
        .spine_profiles
        .iter()
        .filter(|p| p.document_kind == DocumentKindHint::TableOfContents)
        .map(|p| &p.path)
        .collect();

    let mut candidates: BTreeSet<ArchivePath> = BTreeSet::new();

    for profile in &graph.spine_profiles {
        if profile.linearity != crate::graph::SpineLinearity::Linear
            || profile.document_kind == DocumentKindHint::TableOfContents
            || index_paths.contains(&profile.path)
        {
            continue;
        }
        // Must not be a listed chapter in TOC, and must be a small text-only note file.
        if profile.toc_label.is_some()
            || profile.image_count > 0
            || profile.char_count == 0
            || profile.char_count > 3000
        {
            continue;
        }

        // Check incoming links from non-TOC, non-Index spine files.
        let incoming = graph
            .incoming_links
            .get(&profile.path)
            .map_or(&[][..], Vec::as_slice);
        let referenced_by_body = incoming.iter().any(|&edge_idx| {
            graph.links.get(edge_idx).is_some_and(|edge| {
                edge.source_doc != profile.path
                    && !toc_doc_paths.contains(&edge.source_doc)
                    && !index_paths.contains(&edge.source_doc)
            })
        });

        let has_strong_cue =
            profile.footnote_markup != FootnoteMarkupHint::None || profile.has_calibre_pb;

        if referenced_by_body && (has_strong_cue || profile.char_count <= 1200) {
            candidates.insert(profile.path.clone());
        }
    }

    // Require at least 3 exploded files (or 1+ with explicit footnote class/aside) to avoid false positives
    // on tiny dedication/epigraph pages.
    let strong_count = graph
        .spine_profiles
        .iter()
        .filter(|p| candidates.contains(&p.path) && p.footnote_markup != FootnoteMarkupHint::None)
        .count();

    // Exploded means multiple separate files (>= 2 with footnote cues, or >= 3 generic tiny files).
    if candidates.len() < 2 || (candidates.len() < 3 && strong_count == 0) {
        candidates.clear();
    } else if !candidates.is_empty() {
        // Also absorb orphaned tiny footnote-marked files sitting inside or directly adjacent to
        // a contiguous exploded-footnote cluster (e.g. a publisher-unlinked footnote split).
        let mut min_idx = usize::MAX;
        let mut max_idx = 0usize;
        for profile in &graph.spine_profiles {
            if candidates.contains(&profile.path) {
                min_idx = min_idx.min(profile.spine_idx.0);
                max_idx = max_idx.max(profile.spine_idx.0);
            }
        }
        for profile in &graph.spine_profiles {
            if profile.spine_idx.0 >= min_idx
                && profile.spine_idx.0 <= max_idx
                && profile.toc_label.is_none()
                && profile.image_count == 0
                && profile.char_count > 0
                && profile.char_count <= 3000
                && profile.footnote_markup != FootnoteMarkupHint::None
            {
                candidates.insert(profile.path.clone());
            }
        }
    }

    candidates
}

fn detect_consolidated_endnote_files(
    graph: &BookGraph,
    exploded_set: &BTreeSet<ArchivePath>,
    index_paths: &BTreeSet<ArchivePath>,
) -> BTreeSet<ArchivePath> {
    let mut result = BTreeSet::new();
    for profile in &graph.spine_profiles {
        if exploded_set.contains(&profile.path)
            || index_paths.contains(&profile.path)
            || profile.document_kind == DocumentKindHint::TableOfContents
        {
            continue;
        }
        let heading_matches = [
            profile.toc_label.as_deref(),
            profile.first_heading.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|s| {
            let l = s.trim().to_ascii_lowercase();
            matches!(
                l.as_str(),
                "notes" | "endnotes" | "footnotes" | "explanatory notes" | "chapter notes"
            ) || l.starts_with("notes to ")
        });

        // Only count incoming footnote triggers from real body chapters (never backlinks from
        // exploded footnote files or print-index page links!).
        let incoming_sup_links = graph
            .incoming_links
            .get(&profile.path)
            .map_or(0usize, |edges| {
                edges
                    .iter()
                    .filter_map(|&idx| graph.links.get(idx))
                    .filter(|e| {
                        e.source_doc != profile.path
                            && !exploded_set.contains(&e.source_doc)
                            && !index_paths.contains(&e.source_doc)
                            && (e.in_sup || e.has_noteref)
                    })
                    .count()
            });

        let has_footnote_markup = profile.footnote_markup != FootnoteMarkupHint::None;
        if (heading_matches && incoming_sup_links >= 2)
            || (has_footnote_markup && incoming_sup_links >= 10)
        {
            result.insert(profile.path.clone());
        }
    }
    result
}

fn find_last_body_spine(
    graph: &BookGraph,
    exploded_set: &BTreeSet<ArchivePath>,
    index_paths: &BTreeSet<ArchivePath>,
    consolidated_set: &BTreeSet<ArchivePath>,
) -> Option<SpineIdx> {
    // Walk backwards from the end of the spine to find the last real content chapter.
    for profile in graph.spine_profiles.iter().rev() {
        if profile.linearity != crate::graph::SpineLinearity::Linear
            || exploded_set.contains(&profile.path)
            || index_paths.contains(&profile.path)
            || consolidated_set.contains(&profile.path)
            || profile.document_kind == DocumentKindHint::TableOfContents
        {
            continue;
        }
        let label = profile
            .toc_label
            .as_deref()
            .or(profile.first_heading.as_deref())
            .unwrap_or("");
        if classify_heading_as_backmatter(label).is_some() {
            continue;
        }
        if profile.char_count >= 120 || profile.toc_label.is_some() {
            return Some(profile.spine_idx);
        }
    }
    graph.spine_profiles.last().map(|p| p.spine_idx)
}

fn classify_backmatter(
    profile: &SpineProfile,
    index_paths: &BTreeSet<ArchivePath>,
    consolidated_set: &BTreeSet<ArchivePath>,
) -> (BackmatterRole, Confidence, BackmatterRecommendation) {
    if index_paths.contains(&profile.path) {
        return (
            BackmatterRole::Index,
            Confidence::High,
            BackmatterRecommendation::Remove,
        );
    }
    if consolidated_set.contains(&profile.path) {
        return (
            BackmatterRole::Endnotes,
            Confidence::High,
            BackmatterRecommendation::Keep,
        );
    }
    let label = profile
        .toc_label
        .as_deref()
        .or(profile.first_heading.as_deref())
        .unwrap_or("");
    if let Some((role, conf, rec)) = classify_heading_as_backmatter(label) {
        return (role, conf, rec);
    }
    (
        BackmatterRole::Unknown,
        Confidence::Low,
        BackmatterRecommendation::Keep,
    )
}

fn classify_heading_as_backmatter(
    raw: &str,
) -> Option<(BackmatterRole, Confidence, BackmatterRecommendation)> {
    let l = raw
        .trim()
        .trim_end_matches(['.', ':', ';'])
        .to_ascii_lowercase();
    if l.is_empty() {
        return None;
    }
    if l == "index" || l.ends_with(" index") || l.starts_with("index of ") {
        return Some((
            BackmatterRole::Index,
            Confidence::High,
            BackmatterRecommendation::Remove,
        ));
    }
    if matches!(
        l.as_str(),
        "notes" | "endnotes" | "footnotes" | "explanatory notes"
    ) {
        return Some((
            BackmatterRole::Endnotes,
            Confidence::High,
            BackmatterRecommendation::Keep,
        ));
    }
    if l.contains("also by")
        || l.contains("other books by")
        || l.contains("discover more")
        || l.contains("general catalogue")
        || l.contains("catalogue of books")
    {
        return Some((
            BackmatterRole::AlsoBy,
            Confidence::High,
            BackmatterRecommendation::Remove,
        ));
    }
    if l.contains("project gutenberg") && l.contains("license") {
        return Some((
            BackmatterRole::Colophon,
            Confidence::High,
            BackmatterRecommendation::Remove,
        ));
    }
    if l.contains("preview") || l.contains("excerpt") || l.contains("read on for") {
        return Some((
            BackmatterRole::Preview,
            Confidence::High,
            BackmatterRecommendation::Remove,
        ));
    }
    if l == "bibliography" || l.contains("select bibliography") || l.contains("further reading") {
        return Some((
            BackmatterRole::Bibliography,
            Confidence::Medium,
            BackmatterRecommendation::MoveToFront,
        ));
    }
    if l == "chronology" || l.starts_with("a chronology") {
        return Some((
            BackmatterRole::Chronology,
            Confidence::Medium,
            BackmatterRecommendation::MoveToFront,
        ));
    }
    if l == "glossary" || l.starts_with("glossary of ") {
        return Some((
            BackmatterRole::Glossary,
            Confidence::Medium,
            BackmatterRecommendation::MoveToFront,
        ));
    }
    if l == "acknowledgements" || l == "acknowledgments" {
        return Some((
            BackmatterRole::Acknowledgements,
            Confidence::Medium,
            BackmatterRecommendation::Keep,
        ));
    }
    if l == "about the author" || l == "about the translator" {
        return Some((
            BackmatterRole::AboutAuthor,
            Confidence::Medium,
            BackmatterRecommendation::Remove,
        ));
    }
    if l == "colophon" {
        return Some((
            BackmatterRole::Colophon,
            Confidence::High,
            BackmatterRecommendation::Remove,
        ));
    }
    None
}

fn collect_footnote_relations(
    graph: &BookGraph,
    exploded_set: &BTreeSet<ArchivePath>,
    consolidated_set: &BTreeSet<ArchivePath>,
    index_paths: &BTreeSet<ArchivePath>,
) -> Vec<FootnoteRelation> {
    let toc_doc_paths: BTreeSet<&ArchivePath> = graph
        .spine_profiles
        .iter()
        .filter(|p| p.document_kind == DocumentKindHint::TableOfContents)
        .map(|p| &p.path)
        .collect();

    // Map each target doc -> set of source docs that it links back to.
    let mut backlinks_by_target: BTreeMap<&ArchivePath, BTreeSet<&ArchivePath>> = BTreeMap::new();
    for edge in &graph.links {
        backlinks_by_target
            .entry(&edge.source_doc)
            .or_default()
            .insert(&edge.target.path);
    }

    let mut relations = Vec::new();
    let mut seen: BTreeSet<(ArchivePath, String, ArchivePath, Option<FragmentId>)> =
        BTreeSet::new();

    for edge in &graph.links {
        let Some(source_spine) = edge.source_spine else {
            continue;
        };
        if toc_doc_paths.contains(&edge.source_doc)
            || index_paths.contains(&edge.source_doc)
            || exploded_set.contains(&edge.source_doc)
            || consolidated_set.contains(&edge.source_doc)
        {
            continue;
        }

        let target_is_exploded = exploded_set.contains(&edge.target.path);
        let target_is_consolidated = consolidated_set.contains(&edge.target.path);
        let same_doc_footnote =
            edge.source_doc == edge.target.path && is_same_doc_footnote_link(edge, graph);

        if !target_is_exploded && !target_is_consolidated && !same_doc_footnote {
            continue;
        }

        let dedup_key = (
            edge.source_doc.clone(),
            edge.raw_href.clone(),
            edge.target.path.clone(),
            edge.target.fragment.clone(),
        );
        if !seen.insert(dedup_key) {
            continue;
        }

        let anchor_info = edge
            .target
            .fragment
            .as_ref()
            .and_then(|frag| graph.anchors.get(&edge.target.path)?.get(frag));

        let target_anchor_kind =
            if anchor_info.is_some_and(|a| a.tag_name == "aside" && a.has_footnote_type) {
                TargetAnchorKind::SemanticAside
            } else if anchor_info.is_some_and(|a| a.is_empty_anchor) {
                TargetAnchorKind::EmptyAnchor
            } else {
                TargetAnchorKind::LegacyElement
            };

        let backlink_present = if edge.source_doc == edge.target.path {
            edge.anchor_id
                .as_ref()
                .or(edge.preceding_anchor_id.as_ref())
                .is_some_and(|src_id| {
                    graph
                        .outgoing_links
                        .get(&edge.target.path)
                        .is_some_and(|indices| {
                            indices.iter().any(|&i| {
                                graph.links.get(i).is_some_and(|e| {
                                    e.target.path == edge.source_doc
                                        && e.target.fragment.as_ref() == Some(src_id)
                                })
                            })
                        })
                })
        } else {
            backlinks_by_target
                .get(&edge.target.path)
                .is_some_and(|dests| dests.contains(&edge.source_doc))
        };

        let trigger_text = edge.link_text.trim().to_owned();
        let has_nounder = edge
            .anchor_classes
            .iter()
            .any(|c| c.to_ascii_lowercase().contains("nounder"));
        let trigger_visibility =
            if (edge.in_sup && trigger_text.chars().count() <= 2) || has_nounder {
                TriggerVisibility::LowVisibility
            } else {
                TriggerVisibility::Standard
            };

        let note_placement = if target_is_exploded {
            NotePlacement::ExplodedFile
        } else if target_is_consolidated {
            NotePlacement::ConsolidatedFile
        } else {
            NotePlacement::SameDocument
        };

        relations.push(FootnoteRelation {
            source_doc: edge.source_doc.clone(),
            source_spine,
            raw_href: edge.raw_href.clone(),
            trigger_text,
            trigger_anchor_id: edge
                .anchor_id
                .clone()
                .or_else(|| edge.preceding_anchor_id.clone()),
            trigger_semantics: if edge.has_noteref {
                TriggerSemantics::Epub3Noteref
            } else {
                TriggerSemantics::LegacyLink
            },
            trigger_visibility,
            target_doc: edge.target.path.clone(),
            target_spine: graph.spine_by_path.get(&edge.target.path).copied(),
            target_fragment: edge.target.fragment.clone(),
            note_placement,
            target_anchor_kind,
            backlink_status: if backlink_present {
                BacklinkStatus::Present
            } else {
                BacklinkStatus::Missing
            },
        });
    }

    relations
}

fn is_same_doc_footnote_link(edge: &LinkEdge, graph: &BookGraph) -> bool {
    if edge.has_noteref {
        return true;
    }
    let Some(frag) = &edge.target.fragment else {
        return false;
    };
    let anchor = graph
        .anchors
        .get(&edge.target.path)
        .and_then(|m| m.get(frag));
    if anchor.is_some_and(|a| a.has_footnote_type || a.has_footnote_class) {
        return true;
    }
    let f_lower = frag.as_str().to_ascii_lowercase();
    edge.in_sup
        && (f_lower.starts_with("fn")
            || f_lower.starts_with("note")
            || f_lower.starts_with("endnote")
            || f_lower.starts_with("ftn"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{FootnoteMarkupHint, SpineLinearity};
    use crate::types::ResourceId;

    #[test]
    fn prose_chapter_with_many_numeric_footnotes_is_not_flagged_as_index() {
        let Ok(path) = ArchivePath::parse("OEBPS/ch2.xhtml") else {
            return;
        };
        let chapter = SpineProfile {
            spine_idx: SpineIdx(7),
            idref: ResourceId("ch2".to_owned()),
            path,
            linearity: SpineLinearity::Linear,
            raw_bytes: 72_000,
            compressed_bytes: 28_000,
            char_count: 68_000,
            word_count: 11_786,
            ade_pages: 28,
            screen_pages: 37,
            toc_label: Some("II. On Magnitude.".to_owned()),
            first_heading: Some("CHAPTER II. ON MAGNITUDE".to_owned()),
            text_preview: "CHAPTER II. ON MAGNITUDE".to_owned(),
            outgoing_links: 56,
            page_ref_links: 56,
            image_count: 4,
            has_calibre_pb: false,
            footnote_markup: FootnoteMarkupHint::None,
            document_kind: DocumentKindHint::ContentOrOther,
        };
        assert!(!is_print_style_index(&chapter));
    }

    #[test]
    fn dense_index_with_trailing_period_is_detected() {
        let Ok(path) = ArchivePath::parse("OEBPS/index.xhtml") else {
            return;
        };
        let index = SpineProfile {
            spine_idx: SpineIdx(53),
            idref: ResourceId("idx".to_owned()),
            path,
            linearity: SpineLinearity::Linear,
            raw_bytes: 190_000,
            compressed_bytes: 38_000,
            char_count: 42_000,
            word_count: 6_946,
            ade_pages: 37,
            screen_pages: 19,
            toc_label: Some("Index.".to_owned()),
            first_heading: Some("INDEX.".to_owned()),
            text_preview: "INDEX.".to_owned(),
            outgoing_links: 2_686,
            page_ref_links: 2_686,
            image_count: 0,
            has_calibre_pb: false,
            footnote_markup: FootnoteMarkupHint::None,
            document_kind: DocumentKindHint::ContentOrOther,
        };
        assert!(is_print_style_index(&index));
        assert_eq!(
            classify_heading_as_backmatter("THE FULL PROJECT GUTENBERG™ LICENSE"),
            Some((
                BackmatterRole::Colophon,
                Confidence::High,
                BackmatterRecommendation::Remove
            ))
        );
    }
}
