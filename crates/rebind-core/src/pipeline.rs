use crate::diagnose::{DiagnosisReport, diagnose_book};
use crate::emit::{EmittedArchive, emit_epub3};
use crate::epub::{ParsedData, parse_archive};
use crate::error::{EmitError, ParseError, PlanError, TransformError, VerificationReport};
use crate::graph::{BookGraph, build_book_graph};
use crate::plan::{FixPlan, FixPolicy, build_fix_plan};
use crate::transform::{TransformedData, apply_plan};
use crate::verify::{VerifiedData, verify_transformed};

mod sealed {
    pub trait Sealed {}
}

/// Sealed marker trait for compile-time typestate pipeline stages.
pub trait BookStage: sealed::Sealed {}

/// Stage 1: Raw container ZIP bytes (not yet parsed).
#[derive(Debug, Clone)]
pub struct RawArchive {
    bytes: Vec<u8>,
}

/// Stage 2: Parsed container, OPF package, TOC, and XHTML DOM trees.
#[derive(Debug, Clone)]
pub struct Parsed {
    data: ParsedData,
}

/// Stage 3: Complete typed `BookGraph` indexed over all documents, links, and anchors.
#[derive(Debug, Clone)]
pub struct Indexed {
    parsed: ParsedData,
    graph: BookGraph,
}

/// Stage 4: Immutable `DiagnosisReport` attached.
#[derive(Debug, Clone)]
pub struct Diagnosed {
    parsed: ParsedData,
    graph: BookGraph,
    report: DiagnosisReport,
}

/// Stage 5: Validated, conflict-free `FixPlan` bound to the diagnosis.
#[derive(Debug, Clone)]
pub struct Planned {
    parsed: ParsedData,
    graph: BookGraph,
    report: DiagnosisReport,
    plan: FixPlan,
}

/// Stage 6: Pure IR mutations applied (must pass `verify()` before emission).
#[derive(Debug, Clone)]
pub struct Transformed {
    data: TransformedData,
}

/// Stage 7: Mandatory structural verification gate passed — safe to emit to any target format.
#[derive(Debug, Clone)]
pub struct Verified {
    data: VerifiedData,
}

impl sealed::Sealed for RawArchive {}
impl sealed::Sealed for Parsed {}
impl sealed::Sealed for Indexed {}
impl sealed::Sealed for Diagnosed {}
impl sealed::Sealed for Planned {}
impl sealed::Sealed for Transformed {}
impl sealed::Sealed for Verified {}

impl BookStage for RawArchive {}
impl BookStage for Parsed {}
impl BookStage for Indexed {}
impl BookStage for Diagnosed {}
impl BookStage for Planned {}
impl BookStage for Transformed {}
impl BookStage for Verified {}

/// Typestate-enforced EPUB transformation pipeline.
///
/// Each stage owns ONLY the fields valid in that stage — there are zero `Option` fields
/// acting as implicit state flags, and illegal stage orderings fail at compile time.
#[derive(Debug, Clone)]
pub struct Book<S: BookStage> {
    state: S,
}

impl Book<RawArchive> {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            state: RawArchive { bytes },
        }
    }

    pub fn parse_container(self) -> Result<Book<Parsed>, ParseError> {
        let data = parse_archive(&self.state.bytes)?;
        Ok(Book {
            state: Parsed { data },
        })
    }
}

impl Book<Parsed> {
    pub fn build_graph(self) -> Book<Indexed> {
        let graph = build_book_graph(&self.state.data);
        Book {
            state: Indexed {
                parsed: self.state.data,
                graph,
            },
        }
    }
}

impl Book<Indexed> {
    pub fn graph(&self) -> &BookGraph {
        &self.state.graph
    }

    pub fn diagnose(self) -> Book<Diagnosed> {
        let report = diagnose_book(&self.state.parsed, &self.state.graph);
        Book {
            state: Diagnosed {
                parsed: self.state.parsed,
                graph: self.state.graph,
                report,
            },
        }
    }
}

impl Book<Diagnosed> {
    pub fn report(&self) -> &DiagnosisReport {
        &self.state.report
    }

    pub fn graph(&self) -> &BookGraph {
        &self.state.graph
    }

    pub fn plan(self, policy: &FixPolicy) -> Result<Book<Planned>, PlanError> {
        let plan = build_fix_plan(&self.state.graph, &self.state.report, policy)?;
        Ok(Book {
            state: Planned {
                parsed: self.state.parsed,
                graph: self.state.graph,
                report: self.state.report,
                plan,
            },
        })
    }
}

impl Book<Planned> {
    pub fn report(&self) -> &DiagnosisReport {
        &self.state.report
    }

    pub fn fix_plan(&self) -> &FixPlan {
        &self.state.plan
    }

    pub fn apply_transforms(self) -> Result<Book<Transformed>, TransformError> {
        let data = apply_plan(
            self.state.parsed,
            &self.state.graph,
            &self.state.report,
            &self.state.plan,
        )?;
        Ok(Book {
            state: Transformed { data },
        })
    }
}

impl Book<Transformed> {
    pub fn verify(self) -> Result<Book<Verified>, VerificationReport> {
        let data = verify_transformed(self.state.data)?;
        Ok(Book {
            state: Verified { data },
        })
    }
}

impl Book<Verified> {
    /// Read-only access to verified data for external target emitters (such as `rebind-kepub`).
    pub fn verified_data(&self) -> &VerifiedData {
        &self.state.data
    }

    /// Emit a standards-compliant universal EPUB 3.3 archive (with EPUB 2 NCX fallback).
    pub fn emit_epub3(&self) -> Result<EmittedArchive, EmitError> {
        emit_epub3(&self.state.data)
    }
}
