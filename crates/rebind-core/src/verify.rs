use crate::epub::ParsedData;
use crate::error::{VerificationCode, VerificationIssue, VerificationReport};
use crate::graph::{BrokenLinkReason, build_book_graph, compute_metrics};
use crate::transform::TransformedData;
use crate::types::{ArchivePath, BookMetrics, SpineIdx};
use crate::xml::XmlDoc;
use serde::{Deserialize, Serialize};

/// Verified summary metrics attached to `Book<Verified>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationSummary {
    pub xml_documents_verified: usize,
    pub internal_links_verified: usize,
    pub broken_links_remaining: usize,
    pub has_epub3_nav: bool,
}

/// Complete verified book ready for final target emission (Stage 7 payload).
#[derive(Debug, Clone)]
pub struct VerifiedData {
    pub transformed: TransformedData,
    pub after_metrics: BookMetrics,
    pub verification: VerificationSummary,
}

/// Mandatory structural verification gate between `Book<Transformed>` and `Book<Verified>`.
///
/// Guarantees:
/// 1. Non-empty spine and surviving body text.
/// 2. Every manifest & spine item exists in the container files.
/// 3. Every XHTML, OPF, and NCX document re-parses as strictly well-formed XML.
/// 4. Zero dangling internal links or broken `#fragment` targets.
/// 5. EPUB 3 `nav` manifest item exists when OPF version is 3.x.
pub fn verify_transformed(
    transformed: TransformedData,
) -> Result<VerifiedData, VerificationReport> {
    let mut issues: Vec<VerificationIssue> = Vec::new();

    if transformed.package.spine.is_empty() {
        issues.push(VerificationIssue {
            code: VerificationCode::EmptySpine,
            path: Some(transformed.opf_path.clone()),
            detail: "OPF spine is empty after transform".to_owned(),
        });
    }

    for item in transformed.package.manifest.values() {
        if !transformed.files.contains_key(&item.path) {
            issues.push(VerificationIssue {
                code: VerificationCode::MissingArchiveFile,
                path: Some(item.path.clone()),
                detail: format!(
                    "manifest item '{}' references missing archive file '{}'",
                    item.id, item.path
                ),
            });
        }
    }

    for spine_item in &transformed.package.spine {
        if !transformed.package.manifest.contains_key(&spine_item.idref) {
            issues.push(VerificationIssue {
                code: VerificationCode::MissingManifestEntry,
                path: Some(spine_item.path.clone()),
                detail: format!("spine itemref '{}' missing from manifest", spine_item.idref),
            });
        }
    }

    // Re-parse every XHTML/OPF/NCX file from its serialized bytes to prove strict XML validity
    // AND confirm valid `<?xml ...?>` declarations (never malformed `<?version=...?>`).
    let mut xml_documents_verified = 0usize;
    let mut check_xml_file = |path: &ArchivePath| {
        if let Some(entry) = transformed.files.get(path) {
            let xml_str = String::from_utf8_lossy(&entry.bytes);
            if !xml_str.trim_start().starts_with("<?xml ") {
                issues.push(VerificationIssue {
                    code: VerificationCode::InvalidXmlOutput,
                    path: Some(path.clone()),
                    detail: format!("'{path}' missing valid `<?xml ...?>` declaration"),
                });
            } else if let Err(err) = XmlDoc::parse(path.as_str(), &xml_str) {
                issues.push(VerificationIssue {
                    code: VerificationCode::InvalidXmlOutput,
                    path: Some(path.clone()),
                    detail: err.to_string(),
                });
            } else {
                xml_documents_verified += 1;
            }
        }
    };

    for path in transformed.docs.keys() {
        check_xml_file(path);
    }
    check_xml_file(&transformed.opf_path);
    if let Some(ncx) = &transformed.ncx {
        check_xml_file(&ncx.path);
    }

    let has_epub3_nav = transformed
        .package
        .manifest
        .values()
        .any(|m| m.properties.iter().any(|p| p == "nav"));
    if transformed.package.metadata.opf_version.starts_with('3') && !has_epub3_nav {
        issues.push(VerificationIssue {
            code: VerificationCode::MissingNavDocument,
            path: Some(transformed.opf_path.clone()),
            detail: "OPF version is 3.x but no manifest item carries properties=\"nav\"".to_owned(),
        });
    }

    // Build fresh graph over transformed container to verify every link & fragment and compute exact metrics.
    let temp_parsed = ParsedData {
        files: transformed.files.clone(),
        opf_path: transformed.opf_path.clone(),
        package: transformed.package.clone(),
        docs: transformed.docs.clone(),
        ncx: transformed.ncx.clone(),
        nav: transformed.nav.clone(),
    };
    let after_graph = build_book_graph(&temp_parsed);

    for broken in &after_graph.broken_links {
        let code = match broken.reason {
            BrokenLinkReason::MissingFragment => VerificationCode::DanglingFragment,
            BrokenLinkReason::InvalidPath | BrokenLinkReason::MissingFile => {
                VerificationCode::DanglingInternalLink
            }
        };
        issues.push(VerificationIssue {
            code,
            path: Some(broken.source_doc.clone()),
            detail: format!(
                "broken internal reference '{}' in '{}' ({:?})",
                broken.raw_ref, broken.source_doc, broken.reason
            ),
        });
    }

    if after_graph.metrics.total_chars == 0 {
        issues.push(VerificationIssue {
            code: VerificationCode::EmptyBodyGuard,
            path: None,
            detail: "transformed book contains zero visible body characters".to_owned(),
        });
    }

    if !issues.is_empty() {
        return Err(VerificationReport { issues });
    }

    let new_last_body_spine: Option<SpineIdx> = transformed
        .original_last_body_path
        .as_ref()
        .and_then(|p| after_graph.spine_by_path.get(p).copied())
        .or_else(|| after_graph.spine_profiles.last().map(|p| p.spine_idx));

    let after_metrics = compute_metrics(
        &after_graph.spine_profiles,
        after_graph.links.len(),
        after_graph.broken_links.len(),
        new_last_body_spine,
    );

    let verification = VerificationSummary {
        xml_documents_verified,
        internal_links_verified: after_graph.links.len(),
        broken_links_remaining: after_graph.broken_links.len(),
        has_epub3_nav,
    };

    Ok(VerifiedData {
        transformed,
        after_metrics,
        verification,
    })
}
