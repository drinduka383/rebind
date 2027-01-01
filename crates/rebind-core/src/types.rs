use crate::error::PathError;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Normalized POSIX relative path inside an EPUB ZIP container.
///
/// Invariants guaranteed at construction:
/// - Non-empty
/// - Uses `/` separators (no `\`)
/// - No leading `/`
/// - No `.` or `..` segments
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ArchivePath(String);

impl ArchivePath {
    /// Parse and normalize a container-relative path.
    pub fn parse(raw: &str) -> Result<Self, PathError> {
        let cleaned = raw.trim().replace('\\', "/");
        let trimmed = cleaned.trim_start_matches('/');
        if trimmed.is_empty() {
            return Err(PathError::Empty);
        }

        let mut segments: Vec<&str> = Vec::new();
        for seg in trimmed.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    if segments.pop().is_none() {
                        return Err(PathError::EscapesRoot(raw.to_owned()));
                    }
                }
                other => segments.push(other),
            }
        }

        if segments.is_empty() {
            return Err(PathError::Empty);
        }

        Ok(Self(segments.join("/")))
    }

    /// Resolve a relative href (without `#fragment` or `?query`) against this path's parent directory.
    pub fn resolve_relative(&self, rel: &str) -> Result<Self, PathError> {
        let decoded = percent_decode(rel.trim());
        if decoded.is_empty() {
            return Ok(self.clone());
        }
        if decoded.starts_with('/') {
            return Self::parse(&decoded);
        }
        let combined = match self.parent_dir() {
            Some(dir) => format!("{dir}/{decoded}"),
            None => decoded,
        };
        Self::parse(&combined)
    }

    /// Compute a relative POSIX link from `self`'s parent directory to `target`.
    pub fn relative_href_to(&self, target: &Self) -> String {
        let from_dirs: Vec<&str> = match self.parent_dir() {
            Some(dir) => dir.split('/').collect(),
            None => Vec::new(),
        };
        let to_parts: Vec<&str> = target.0.split('/').collect();
        let to_dir_len = to_parts.len().saturating_sub(1);

        let mut common = 0usize;
        while common < from_dirs.len() && common < to_dir_len {
            if from_dirs.get(common) == to_parts.get(common) {
                common += 1;
            } else {
                break;
            }
        }

        let mut out: Vec<&str> = vec![".."; from_dirs.len().saturating_sub(common)];
        for part in to_parts.iter().skip(common) {
            out.push(part);
        }

        out.join("/")
    }

    pub fn parent_dir(&self) -> Option<&str> {
        self.0.rsplit_once('/').map(|(dir, _)| dir)
    }

    pub fn file_name(&self) -> &str {
        self.0
            .rsplit_once('/')
            .map_or(self.0.as_str(), |(_, name)| name)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_xhtml_like(&self) -> bool {
        std::path::Path::new(&self.0)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("xhtml")
                    || ext.eq_ignore_ascii_case("html")
                    || ext.eq_ignore_ascii_case("htm")
            })
    }

    pub fn is_css(&self) -> bool {
        std::path::Path::new(&self.0)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("css"))
    }
}

impl TryFrom<String> for ArchivePath {
    type Error = PathError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<ArchivePath> for String {
    fn from(value: ArchivePath) -> Self {
        value.0
    }
}

impl fmt::Display for ArchivePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Zero-based index into the OPF spine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SpineIdx(pub usize);

impl fmt::Display for SpineIdx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// OPF manifest item identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ResourceId(pub String);

impl fmt::Display for ResourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Non-empty HTML/XML `id` fragment identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FragmentId(pub String);

impl FragmentId {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(Self(trimmed.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for FragmentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Deterministic stable identifier for a diagnostic finding.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FindingId(pub String);

impl fmt::Display for FindingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Parsed internal link target resolved relative to a source document.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HrefTarget {
    pub path: ArchivePath,
    pub fragment: Option<FragmentId>,
}

/// Split an `href` into `(path_part, fragment_part)`, returning `None` for external URIs.
pub fn parse_internal_href(
    source: &ArchivePath,
    raw_href: &str,
) -> Option<Result<HrefTarget, PathError>> {
    let trimmed = raw_href.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("ftp://")
    {
        return None;
    }

    let (before_frag, frag_opt) = match trimmed.split_once('#') {
        Some((p, f)) => (p, FragmentId::parse(&percent_decode(f))),
        None => (trimmed, None),
    };
    let path_only = before_frag.split('?').next().unwrap_or(before_frag);

    let resolved = if path_only.is_empty() {
        Ok(source.clone())
    } else {
        source.resolve_relative(path_only)
    };

    Some(resolved.map(|path| HrefTarget {
        path,
        fragment: frag_opt,
    }))
}

/// Target e-reader archive format emitted at the final stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetFormat {
    /// Universal EPUB 3.3 (retains EPUB 2 `toc.ncx` fallback for older readers).
    Epub3,
    /// Kobo `.kepub.epub` (EPUB 3 + DOM-safe `koboSpan` sentence markup).
    Kepub,
}

impl TargetFormat {
    pub fn file_extension(self) -> &'static str {
        match self {
            Self::Epub3 => "epub",
            Self::Kepub => "kepub.epub",
        }
    }
}

/// Measurable structural & page-count metrics used for before/after verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookMetrics {
    pub spine_files: usize,
    pub total_chars: usize,
    pub estimated_ade_pages: usize,
    pub estimated_screen_pages: usize,
    pub body_end_ade_page: usize,
    pub body_end_percent: u8,
    pub total_internal_links: usize,
    pub broken_internal_links: usize,
}

/// Simple UTF-8 percent-decoder for EPUB hrefs.
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'%')
            && let (Some(&h1), Some(&h2)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(v1), Some(v2)) = (hex_val(h1), hex_val(h2))
        {
            out.push((v1 << 4) | v2);
            i += 3;
            continue;
        }
        if let Some(&b) = bytes.get(i) {
            out.push(b);
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_path_normalizes_and_resolves() {
        let base = ArchivePath::parse("OEBPS/Text/part0010.xhtml").ok();
        assert!(base.is_some());
        if let Some(base) = base {
            let resolved = base.resolve_relative("../../stylesheet.css").ok();
            assert_eq!(
                resolved.as_ref().map(ArchivePath::as_str),
                Some("stylesheet.css")
            );

            let sibling = base.resolve_relative("part0148.xhtml").ok();
            assert_eq!(
                sibling.as_ref().map(ArchivePath::as_str),
                Some("OEBPS/Text/part0148.xhtml")
            );
            if let Some(sib) = sibling {
                assert_eq!(base.relative_href_to(&sib), "part0148.xhtml");
            }
            if let Some(css) = resolved {
                assert_eq!(base.relative_href_to(&css), "../../stylesheet.css");
            }
        }
    }

    #[test]
    fn archive_path_rejects_root_escape() {
        assert!(ArchivePath::parse("../secret.txt").is_err());
        assert!(ArchivePath::parse("").is_err());
    }
}
