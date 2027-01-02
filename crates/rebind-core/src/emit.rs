use crate::epub::FileEntry;
use crate::error::EmitError;
use crate::graph::estimate_ade_pages;
use crate::transform::TransformSummary;
use crate::types::{ArchivePath, BookMetrics, TargetFormat};
use crate::verify::{VerificationSummary, VerifiedData};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const EPUB_MIMETYPE: &[u8] = b"application/epub+zip";

/// Final emitted EPUB / `KePub` archive bytes alongside before/after verification metrics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmittedArchive {
    #[serde(skip)]
    pub bytes: Vec<u8>,
    pub target_format: TargetFormat,
    pub before_metrics: BookMetrics,
    pub after_metrics: BookMetrics,
    pub summary: TransformSummary,
    pub verification: VerificationSummary,
}

/// Package a verified book as a standards-compliant EPUB 3.3 ZIP archive.
///
/// Enforces the OCF specification: `mimetype` is written FIRST, uncompressed (`Stored`),
/// with no extra fields, followed by deterministic sorted archive entries.
pub fn emit_epub3(verified: &VerifiedData) -> Result<EmittedArchive, EmitError> {
    let bytes = write_epub_zip(&verified.transformed.files)?;
    let after_metrics = refine_metrics_with_zip_sizes(verified, &bytes);
    Ok(EmittedArchive {
        bytes,
        target_format: TargetFormat::Epub3,
        before_metrics: verified.transformed.before_metrics.clone(),
        after_metrics,
        summary: verified.transformed.summary.clone(),
        verification: verified.verification.clone(),
    })
}

/// Compute exact post-compression ADE page metrics from the finalized ZIP archive bytes.
pub fn refine_metrics_with_zip_sizes(verified: &VerifiedData, zip_bytes: &[u8]) -> BookMetrics {
    let mut metrics = verified.after_metrics.clone();
    let Ok(mut archive) = ZipArchive::new(Cursor::new(zip_bytes)) else {
        return metrics;
    };

    let mut comp_by_path: BTreeMap<String, u64> = BTreeMap::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            comp_by_path.insert(entry.name().to_owned(), entry.compressed_size());
        }
    }

    let last_body_idx = verified
        .transformed
        .original_last_body_path
        .as_ref()
        .and_then(|p| {
            verified
                .transformed
                .package
                .spine
                .iter()
                .position(|s| &s.path == p)
        })
        .unwrap_or_else(|| verified.transformed.package.spine.len().saturating_sub(1));

    let mut total_ade = 0usize;
    let mut body_end_ade = 0usize;
    for (idx, item) in verified.transformed.package.spine.iter().enumerate() {
        if !item.linear {
            continue;
        }
        let comp = comp_by_path.get(item.path.as_str()).copied().unwrap_or(0);
        let raw = verified
            .transformed
            .files
            .get(&item.path)
            .map_or(0, |f| f.bytes.len());
        let pages = estimate_ade_pages(comp, raw);
        total_ade += pages;
        if idx <= last_body_idx {
            body_end_ade += pages;
        }
    }

    metrics.estimated_ade_pages = total_ade;
    metrics.body_end_ade_page = body_end_ade;
    metrics.body_end_percent = body_end_ade
        .saturating_mul(100)
        .checked_div(total_ade)
        .map_or(100, |pct| u8::try_from(pct.min(100)).unwrap_or(100));
    metrics
}

/// Reusable OCF-compliant ZIP writer shared by both `rebind-core` (EPUB 3) and `rebind-kepub`.
pub fn write_epub_zip(files: &BTreeMap<ArchivePath, FileEntry>) -> Result<Vec<u8>, EmitError> {
    let cursor = Cursor::new(Vec::new());
    let mut writer = ZipWriter::new(cursor);

    // 1. OCF mandatory uncompressed `mimetype` as very first archive entry.
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    writer
        .start_file("mimetype", stored)
        .map_err(|e| EmitError::ZipWrite {
            path: "mimetype".to_owned(),
            message: e.to_string(),
        })?;
    writer
        .write_all(EPUB_MIMETYPE)
        .map_err(|e| EmitError::ZipWrite {
            path: "mimetype".to_owned(),
            message: e.to_string(),
        })?;

    // 2. Write all remaining entries in deterministic sorted path order.
    // Already-compressed media (JPEG/PNG/WEBP/WOFF2/audio/video) is stored without
    // redundant Deflate passes — 100% EPUB OCF compliant and 5-10x faster on e-reader CPUs.
    let deflated = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(3));
    for (path, entry) in files {
        if path.as_str() == "mimetype" {
            continue;
        }
        let opts = if is_precompressed_media(path.as_str()) {
            stored
        } else {
            deflated
        };
        writer
            .start_file(path.as_str(), opts)
            .map_err(|e| EmitError::ZipWrite {
                path: path.to_string(),
                message: e.to_string(),
            })?;
        writer
            .write_all(&entry.bytes)
            .map_err(|e| EmitError::ZipWrite {
                path: path.to_string(),
                message: e.to_string(),
            })?;
    }

    let finished = writer
        .finish()
        .map_err(|e| EmitError::ZipFinish(e.to_string()))?;
    Ok(finished.into_inner())
}

fn is_precompressed_media(path: &str) -> bool {
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "webp"
            | "avif"
            | "woff"
            | "woff2"
            | "mp3"
            | "mp4"
            | "m4a"
            | "ogg"
            | "aac"
            | "opus"
            | "zip"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precompressed_media_detection_matches_images_and_skips_xhtml_css() {
        assert!(is_precompressed_media("OEBPS/Images/fig1.JPG"));
        assert!(is_precompressed_media("OEBPS/Images/diagram.png"));
        assert!(is_precompressed_media("OEBPS/Fonts/book.woff2"));
        assert!(!is_precompressed_media("OEBPS/Text/ch1.xhtml"));
        assert!(!is_precompressed_media("OEBPS/stylesheet.css"));
        assert!(!is_precompressed_media("OEBPS/Fonts/charis.ttf"));
    }
}
