//! Pure, zero-I/O EPUB structural analysis, repair, and verification core.
//!
//! All transformations flow through the compile-time typestate pipeline [`Book<S>`],
//! eliminating implicit state machines and guaranteeing that unverified books cannot be emitted.

pub mod diagnose;
pub mod emit;
pub mod epub;
pub mod error;
pub mod graph;
pub mod pipeline;
pub mod plan;
pub mod transform;
pub mod types;
pub mod verify;
pub mod xml;

pub use diagnose::{
    BackmatterCandidate, BackmatterRecommendation, BackmatterRole, Confidence, DiagnosisReport,
    Finding, FindingKind, Severity,
};
pub use emit::{EmittedArchive, write_epub_zip};
pub use error::{
    EmitError, ParseError, PathError, PlanError, RebindError, TransformError, VerificationCode,
    VerificationIssue, VerificationReport,
};
pub use pipeline::{
    Book, BookStage, Diagnosed, Indexed, Parsed, Planned, RawArchive, Transformed, Verified,
};
pub use plan::{
    BackmatterAction, FixPlan, FixPolicy, FootnoteMode, KepubFontScale, TapTargetStyle,
};
pub use transform::TransformSummary;
pub use types::{
    ArchivePath, BookMetrics, FindingId, FragmentId, ResourceId, SpineIdx, TargetFormat,
};
pub use verify::{VerificationSummary, VerifiedData};
