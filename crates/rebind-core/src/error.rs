use crate::types::{ArchivePath, FindingId, SpineIdx};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors that can occur while validating a normalized path inside an EPUB ZIP archive.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathError {
    #[error("archive path must not be empty")]
    Empty,
    #[error("archive path escapes container root: {0}")]
    EscapesRoot(String),
}

/// Errors produced during `Book<RawArchive>::parse_container`.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParseError {
    #[error("invalid ZIP archive: {0}")]
    InvalidZip(String),
    #[error("missing META-INF/container.xml")]
    MissingContainer,
    #[error("container.xml missing OPF rootfile full-path")]
    MissingRootfile,
    #[error("missing OPF package file at {0}")]
    MissingOpf(String),
    #[error("invalid path '{path}': {source}")]
    InvalidPath {
        path: String,
        #[source]
        source: PathError,
    },
    #[error("XML parse error in '{path}': {message}")]
    XmlError { path: String, message: String },
    #[error("OPF spine references unknown manifest id '{0}'")]
    UnknownSpineId(String),
    #[error("manifest item '{id}' points to missing archive entry '{path}'")]
    MissingManifestFile { id: String, path: String },
}

/// Errors produced while validating a user `FixPolicy` against a `DiagnosisReport`.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanError {
    #[error("backmatter policy references invalid spine index {0}")]
    InvalidSpineIndex(SpineIdx),
    #[error("policy would remove all body content chapters, leaving an empty book")]
    RemovesAllBodyContent,
    #[error("unknown finding id referenced in policy: {0}")]
    UnknownFinding(FindingId),
}

/// Errors produced while applying deterministic IR transforms.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransformError {
    #[error("missing expected document in IR: {0}")]
    MissingDocument(ArchivePath),
    #[error("document '{path}' has no <body> element")]
    MissingBody { path: ArchivePath },
    #[error("internal path error: {0}")]
    Path(#[from] PathError),
}

/// A single structural violation detected by the mandatory verification gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationIssue {
    pub code: VerificationCode,
    pub path: Option<ArchivePath>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerificationCode {
    EmptySpine,
    MissingManifestEntry,
    MissingArchiveFile,
    DanglingInternalLink,
    DanglingFragment,
    InvalidXmlOutput,
    MissingNavDocument,
    EmptyBodyGuard,
}

/// Returned when `Book<Transformed>::verify` rejects an invalid transformed book.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[error("verification failed with {count} issue(s): {summary}", count = issues.len(), summary = self.summary())]
pub struct VerificationReport {
    pub issues: Vec<VerificationIssue>,
}

impl VerificationReport {
    pub fn summary(&self) -> String {
        self.issues
            .iter()
            .take(5)
            .map(|issue| issue.detail.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Errors produced when packaging the final EPUB/KePub ZIP archive.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EmitError {
    #[error("failed to write ZIP entry '{path}': {message}")]
    ZipWrite { path: String, message: String },
    #[error("failed to finalize ZIP archive: {0}")]
    ZipFinish(String),
}

/// Top-level convenience error aggregating all pipeline stages.
#[derive(Debug, Error)]
pub enum RebindError {
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error(transparent)]
    Transform(#[from] TransformError),
    #[error(transparent)]
    Verify(#[from] VerificationReport),
    #[error(transparent)]
    Emit(#[from] EmitError),
}
