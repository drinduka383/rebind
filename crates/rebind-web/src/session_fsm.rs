//! Explicit, zero-I/O Finite State Machine for interactive Web UI / API sessions.
//!
//! Every session lives in exactly one tagged [`SessionState`] variant and advances solely
//! through [`transition`], returning the next state and an explicit list of [`SessionEffect`]s.
//! Invalid transitions return [`InvalidTransition`] (mapped to HTTP 409 Conflict).

use rebind_core::{
    BookMetrics, DiagnosisReport, EmittedArchive, FixPlan, FixPolicy, TargetFormat,
    TransformSummary, VerificationSummary,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Explicit tagged-enum state for a single interactive rebind session.
#[derive(Debug, Clone)]
pub enum SessionState {
    Idle,
    Analyzing {
        upload_name: String,
    },
    ReviewingPlan {
        upload_name: String,
        raw_bytes: Vec<u8>,
        report: Box<DiagnosisReport>,
        policy: FixPolicy,
        plan: FixPlan,
    },
    Processing {
        upload_name: String,
        raw_bytes: Vec<u8>,
        report: Box<DiagnosisReport>,
        policy: FixPolicy,
        plan: FixPlan,
    },
    ReadyToExport {
        upload_name: String,
        raw_bytes: Vec<u8>,
        report: Box<DiagnosisReport>,
        policy: FixPolicy,
        plan: FixPlan,
        emitted: Box<EmittedArchive>,
        output_filename: String,
    },
    Failed {
        upload_name: Option<String>,
        error: String,
    },
}

impl SessionState {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Analyzing { .. } => "analyzing",
            Self::ReviewingPlan { .. } => "reviewing_plan",
            Self::Processing { .. } => "processing",
            Self::ReadyToExport { .. } => "ready_to_export",
            Self::Failed { .. } => "failed",
        }
    }

    pub fn to_snapshot(&self, session_id: &str) -> SessionSnapshot {
        match self {
            Self::Idle => SessionSnapshot::Idle {
                session_id: session_id.to_owned(),
            },
            Self::Analyzing { upload_name } => SessionSnapshot::Analyzing {
                session_id: session_id.to_owned(),
                upload_name: upload_name.clone(),
            },
            Self::ReviewingPlan {
                upload_name,
                report,
                policy,
                plan,
                ..
            } => SessionSnapshot::ReviewingPlan {
                session_id: session_id.to_owned(),
                upload_name: upload_name.clone(),
                report: report.clone(),
                policy: Box::new(policy.clone()),
                plan: Box::new(plan.clone()),
            },
            Self::Processing {
                upload_name,
                policy,
                ..
            } => SessionSnapshot::Processing {
                session_id: session_id.to_owned(),
                upload_name: upload_name.clone(),
                policy: Box::new(policy.clone()),
            },
            Self::ReadyToExport {
                upload_name,
                report,
                policy,
                plan,
                emitted,
                output_filename,
                ..
            } => SessionSnapshot::ReadyToExport(Box::new(ReadyToExportSnapshot {
                session_id: session_id.to_owned(),
                upload_name: upload_name.clone(),
                report: report.as_ref().clone(),
                policy: policy.clone(),
                plan: plan.clone(),
                output_filename: output_filename.clone(),
                output_bytes_len: emitted.bytes.len(),
                target_format: emitted.target_format,
                before_metrics: emitted.before_metrics.clone(),
                after_metrics: emitted.after_metrics.clone(),
                summary: emitted.summary.clone(),
                verification: emitted.verification.clone(),
            })),
            Self::Failed { upload_name, error } => SessionSnapshot::Failed {
                session_id: session_id.to_owned(),
                upload_name: upload_name.clone(),
                error: error.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadyToExportSnapshot {
    pub session_id: String,
    pub upload_name: String,
    pub report: DiagnosisReport,
    pub policy: FixPolicy,
    pub plan: FixPlan,
    pub output_filename: String,
    pub output_bytes_len: usize,
    pub target_format: TargetFormat,
    pub before_metrics: BookMetrics,
    pub after_metrics: BookMetrics,
    pub summary: TransformSummary,
    pub verification: VerificationSummary,
}

/// Serializable wire snapshot mirroring [`SessionState`] 1:1 (zero boolean state flags).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SessionSnapshot {
    Idle {
        session_id: String,
    },
    Analyzing {
        session_id: String,
        upload_name: String,
    },
    ReviewingPlan {
        session_id: String,
        upload_name: String,
        report: Box<DiagnosisReport>,
        policy: Box<FixPolicy>,
        plan: Box<FixPlan>,
    },
    Processing {
        session_id: String,
        upload_name: String,
        policy: Box<FixPolicy>,
    },
    ReadyToExport(Box<ReadyToExportSnapshot>),
    Failed {
        session_id: String,
        upload_name: Option<String>,
        error: String,
    },
}

/// Explicit events accepted by [`transition`].
#[derive(Debug, Clone)]
pub enum SessionEvent {
    UploadReceived {
        upload_name: String,
        bytes: Vec<u8>,
        default_target: TargetFormat,
    },
    AnalysisSucceeded {
        raw_bytes: Vec<u8>,
        report: Box<DiagnosisReport>,
        policy: FixPolicy,
        plan: FixPlan,
    },
    AnalysisFailed {
        error: String,
    },
    PolicyUpdated {
        policy: FixPolicy,
        plan: FixPlan,
    },
    ConfirmFix,
    FixSucceeded {
        emitted: Box<EmittedArchive>,
        output_filename: String,
    },
    FixFailed {
        error: String,
    },
    EditPlan,
    Reset,
}

impl SessionEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::UploadReceived { .. } => "upload_received",
            Self::AnalysisSucceeded { .. } => "analysis_succeeded",
            Self::AnalysisFailed { .. } => "analysis_failed",
            Self::PolicyUpdated { .. } => "policy_updated",
            Self::ConfirmFix => "confirm_fix",
            Self::FixSucceeded { .. } => "fix_succeeded",
            Self::FixFailed { .. } => "fix_failed",
            Self::EditPlan => "edit_plan",
            Self::Reset => "reset",
        }
    }
}

/// Side-effect descriptors emitted by [`transition`] for the imperative shell to execute.
#[derive(Debug, Clone)]
pub enum SessionEffect {
    RunAnalysis {
        bytes: Vec<u8>,
        default_target: TargetFormat,
    },
    RunFix {
        raw_bytes: Vec<u8>,
        policy: FixPolicy,
        upload_name: String,
    },
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("invalid session transition: event '{event}' is not permitted in state '{state}'")]
pub struct InvalidTransition {
    pub state: &'static str,
    pub event: &'static str,
}

/// Pure, exhaustive state transition function: `(SessionState, SessionEvent) -> (SessionState, Vec<SessionEffect>)`.
pub fn transition(
    state: SessionState,
    event: SessionEvent,
) -> Result<(SessionState, Vec<SessionEffect>), InvalidTransition> {
    let state_name = state.name();
    let event_name = event.name();

    match (state, event) {
        (
            SessionState::Idle | SessionState::Failed { .. } | SessionState::ReadyToExport { .. },
            SessionEvent::UploadReceived {
                upload_name,
                bytes,
                default_target,
            },
        ) => Ok((
            SessionState::Analyzing { upload_name },
            vec![SessionEffect::RunAnalysis {
                bytes,
                default_target,
            }],
        )),

        (
            SessionState::Analyzing { upload_name },
            SessionEvent::AnalysisSucceeded {
                raw_bytes,
                report,
                policy,
                plan,
            },
        )
        | (
            SessionState::ReviewingPlan {
                upload_name,
                raw_bytes,
                report,
                ..
            },
            SessionEvent::PolicyUpdated { policy, plan },
        )
        | (
            SessionState::ReadyToExport {
                upload_name,
                raw_bytes,
                report,
                policy,
                plan,
                ..
            },
            SessionEvent::EditPlan,
        ) => Ok((
            SessionState::ReviewingPlan {
                upload_name,
                raw_bytes,
                report,
                policy,
                plan,
            },
            Vec::new(),
        )),

        (SessionState::Analyzing { upload_name }, SessionEvent::AnalysisFailed { error })
        | (SessionState::Processing { upload_name, .. }, SessionEvent::FixFailed { error }) => {
            Ok((
                SessionState::Failed {
                    upload_name: Some(upload_name),
                    error,
                },
                Vec::new(),
            ))
        }

        (
            SessionState::ReviewingPlan {
                upload_name,
                raw_bytes,
                report,
                policy,
                plan,
            },
            SessionEvent::ConfirmFix,
        ) => {
            let effect = SessionEffect::RunFix {
                raw_bytes: raw_bytes.clone(),
                policy: policy.clone(),
                upload_name: upload_name.clone(),
            };
            Ok((
                SessionState::Processing {
                    upload_name,
                    raw_bytes,
                    report,
                    policy,
                    plan,
                },
                vec![effect],
            ))
        }

        (
            SessionState::Processing {
                upload_name,
                raw_bytes,
                report,
                policy,
                plan,
            },
            SessionEvent::FixSucceeded {
                emitted,
                output_filename,
            },
        ) => Ok((
            SessionState::ReadyToExport {
                upload_name,
                raw_bytes,
                report,
                policy,
                plan,
                emitted,
                output_filename,
            },
            Vec::new(),
        )),

        (
            SessionState::ReviewingPlan { .. }
            | SessionState::ReadyToExport { .. }
            | SessionState::Failed { .. }
            | SessionState::Idle,
            SessionEvent::Reset,
        ) => Ok((SessionState::Idle, Vec::new())),

        _ => Err(InvalidTransition {
            state: state_name,
            event: event_name,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_confirm_fix_from_idle() {
        let res = transition(SessionState::Idle, SessionEvent::ConfirmFix);
        assert_eq!(
            res.err(),
            Some(InvalidTransition {
                state: "idle",
                event: "confirm_fix",
            })
        );
    }

    #[test]
    fn upload_moves_idle_to_analyzing_with_effect() {
        let res = transition(
            SessionState::Idle,
            SessionEvent::UploadReceived {
                upload_name: "book.epub".to_owned(),
                bytes: vec![1, 2, 3],
                default_target: TargetFormat::Kepub,
            },
        );
        assert!(res.is_ok());
        if let Ok((state, effects)) = res {
            assert_eq!(state.name(), "analyzing");
            assert_eq!(effects.len(), 1);
            assert!(matches!(
                effects.first(),
                Some(SessionEffect::RunAnalysis {
                    default_target: TargetFormat::Kepub,
                    ..
                })
            ));
        }
    }

    #[test]
    fn analysis_failure_transitions_to_failed_and_resets_cleanly() {
        let analyzing = SessionState::Analyzing {
            upload_name: "bad.epub".to_owned(),
        };
        let failed = transition(
            analyzing,
            SessionEvent::AnalysisFailed {
                error: "corrupt zip".to_owned(),
            },
        );
        assert!(failed.is_ok());
        if let Ok((state, _)) = failed {
            assert_eq!(state.name(), "failed");
            let reset = transition(state, SessionEvent::Reset);
            assert!(reset.is_ok());
            if let Ok((next, _)) = reset {
                assert_eq!(next.name(), "idle");
            }
        }
    }

    #[test]
    fn snapshot_serializes_internally_tagged_for_web_client() {
        let idle_json = serde_json::to_value(SessionSnapshot::Idle {
            session_id: "s1".to_owned(),
        })
        .ok();
        assert_eq!(
            idle_json
                .as_ref()
                .and_then(|v| v.get("state"))
                .and_then(|v| v.as_str()),
            Some("idle")
        );
    }
}
