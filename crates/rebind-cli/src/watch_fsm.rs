//! Explicit, zero-I/O Finite State Machine for the Raspberry Pi / folder watch daemon.
//!
//! Guards against mid-write partial file copies (`Stabilizing`), writes outputs atomically
//! (`AtomicCommit`), and quarantines corrupt inputs (`Quarantined`) without infinite loops.

use rebind_core::FixPolicy;
use std::path::PathBuf;
use thiserror::Error;

/// Number of consecutive unchanged poll ticks required before processing a newly dropped file.
pub(crate) const REQUIRED_STABLE_TICKS: u8 = 2;

#[derive(Debug, Clone)]
pub(crate) enum FileJobState {
    Discovered {
        path: PathBuf,
        first_size: u64,
        first_mtime_secs: u64,
    },
    Stabilizing {
        path: PathBuf,
        last_size: u64,
        last_mtime_secs: u64,
        stable_ticks: u8,
    },
    Analyzing {
        path: PathBuf,
    },
    Fixing {
        path: PathBuf,
    },
    AtomicCommit {
        path: PathBuf,
        output_path: PathBuf,
        before_pages: usize,
        after_pages: usize,
    },
    Completed {
        output_path: PathBuf,
        before_pages: usize,
        after_pages: usize,
    },
    Quarantined {
        reason: String,
    },
}

impl FileJobState {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Discovered { .. } => "discovered",
            Self::Stabilizing { .. } => "stabilizing",
            Self::Analyzing { .. } => "analyzing",
            Self::Fixing { .. } => "fixing",
            Self::AtomicCommit { .. } => "atomic_commit",
            Self::Completed { .. } => "completed",
            Self::Quarantined { .. } => "quarantined",
        }
    }

    pub(crate) fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed { .. } | Self::Quarantined { .. })
    }

    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Completed {
                output_path,
                before_pages,
                after_pages,
            } => format!(
                "completed '{}' ({before_pages} -> {after_pages} pages)",
                output_path.display()
            ),
            Self::Quarantined { reason } => format!("quarantined ({reason})"),
            other => other.name().to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum FileJobEvent {
    PollStat {
        size: u64,
        mtime_secs: u64,
    },
    AnalysisSucceeded {
        policy: Box<FixPolicy>,
    },
    AnalysisFailed {
        error: String,
    },
    FixSucceeded {
        output_path: PathBuf,
        bytes: Vec<u8>,
        before_pages: usize,
        after_pages: usize,
    },
    FixFailed {
        error: String,
    },
    CommitSucceeded,
    CommitFailed {
        error: String,
    },
}

impl FileJobEvent {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::PollStat { .. } => "poll_stat",
            Self::AnalysisSucceeded { .. } => "analysis_succeeded",
            Self::AnalysisFailed { .. } => "analysis_failed",
            Self::FixSucceeded { .. } => "fix_succeeded",
            Self::FixFailed { .. } => "fix_failed",
            Self::CommitSucceeded => "commit_succeeded",
            Self::CommitFailed { .. } => "commit_failed",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum FileJobEffect {
    WaitNextPoll,
    RunAnalysis {
        path: PathBuf,
    },
    RunFix {
        path: PathBuf,
        policy: Box<FixPolicy>,
    },
    WriteAtomic {
        output_path: PathBuf,
        bytes: Vec<u8>,
    },
    WriteQuarantineReport {
        source_path: PathBuf,
        reason: String,
    },
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("invalid watch job transition: event '{event}' is not permitted in state '{state}'")]
pub(crate) struct InvalidWatchTransition {
    pub(crate) state: &'static str,
    pub(crate) event: &'static str,
}

/// Pure, exhaustive watch-job transition function.
pub(crate) fn transition(
    state: FileJobState,
    event: FileJobEvent,
) -> Result<(FileJobState, Vec<FileJobEffect>), InvalidWatchTransition> {
    let state_name = state.name();
    let event_name = event.name();

    match (state, event) {
        (
            FileJobState::Discovered {
                path,
                first_size,
                first_mtime_secs,
            },
            FileJobEvent::PollStat { size, mtime_secs },
        ) => {
            let stable_ticks =
                u8::from(size > 0 && size == first_size && mtime_secs == first_mtime_secs);
            Ok((
                FileJobState::Stabilizing {
                    path,
                    last_size: size,
                    last_mtime_secs: mtime_secs,
                    stable_ticks,
                },
                vec![FileJobEffect::WaitNextPoll],
            ))
        }

        (
            FileJobState::Stabilizing {
                path,
                last_size,
                last_mtime_secs,
                stable_ticks,
            },
            FileJobEvent::PollStat { size, mtime_secs },
        ) => {
            let next_ticks = if size > 0 && size == last_size && mtime_secs == last_mtime_secs {
                stable_ticks.saturating_add(1)
            } else {
                0
            };
            if next_ticks >= REQUIRED_STABLE_TICKS {
                Ok((
                    FileJobState::Analyzing { path: path.clone() },
                    vec![FileJobEffect::RunAnalysis { path }],
                ))
            } else {
                Ok((
                    FileJobState::Stabilizing {
                        path,
                        last_size: size,
                        last_mtime_secs: mtime_secs,
                        stable_ticks: next_ticks,
                    },
                    vec![FileJobEffect::WaitNextPoll],
                ))
            }
        }

        (FileJobState::Analyzing { path }, FileJobEvent::AnalysisSucceeded { policy }) => {
            let effect = FileJobEffect::RunFix {
                path: path.clone(),
                policy,
            };
            Ok((FileJobState::Fixing { path }, vec![effect]))
        }

        (FileJobState::Analyzing { path }, FileJobEvent::AnalysisFailed { error })
        | (FileJobState::Fixing { path }, FileJobEvent::FixFailed { error })
        | (FileJobState::AtomicCommit { path, .. }, FileJobEvent::CommitFailed { error }) => Ok((
            FileJobState::Quarantined {
                reason: error.clone(),
            },
            vec![FileJobEffect::WriteQuarantineReport {
                source_path: path,
                reason: error,
            }],
        )),

        (
            FileJobState::Fixing { path },
            FileJobEvent::FixSucceeded {
                output_path,
                bytes,
                before_pages,
                after_pages,
            },
        ) => {
            let effect = FileJobEffect::WriteAtomic {
                output_path: output_path.clone(),
                bytes,
            };
            Ok((
                FileJobState::AtomicCommit {
                    path,
                    output_path,
                    before_pages,
                    after_pages,
                },
                vec![effect],
            ))
        }

        (
            FileJobState::AtomicCommit {
                output_path,
                before_pages,
                after_pages,
                ..
            },
            FileJobEvent::CommitSucceeded,
        ) => Ok((
            FileJobState::Completed {
                output_path,
                before_pages,
                after_pages,
            },
            Vec::new(),
        )),

        _ => Err(InvalidWatchTransition {
            state: state_name,
            event: event_name,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stabilizing_waits_for_two_unchanged_polls_before_analyzing() {
        let state = FileJobState::Discovered {
            path: PathBuf::from("inbox/book.epub"),
            first_size: 1000,
            first_mtime_secs: 42,
        };

        let r1 = transition(
            state,
            FileJobEvent::PollStat {
                size: 2000,
                mtime_secs: 43,
            },
        );
        assert!(r1.is_ok());
        let Ok((s1, e1)) = r1 else { return };
        assert_eq!(s1.name(), "stabilizing");
        assert!(matches!(e1.first(), Some(FileJobEffect::WaitNextPoll)));

        let Ok((s2, _)) = transition(
            s1,
            FileJobEvent::PollStat {
                size: 2000,
                mtime_secs: 43,
            },
        ) else {
            return;
        };
        assert_eq!(s2.name(), "stabilizing");

        let Ok((s3, e3)) = transition(
            s2,
            FileJobEvent::PollStat {
                size: 2000,
                mtime_secs: 43,
            },
        ) else {
            return;
        };
        assert_eq!(s3.name(), "analyzing");
        assert!(matches!(
            e3.first(),
            Some(FileJobEffect::RunAnalysis { .. })
        ));
    }

    #[test]
    fn corrupt_book_transitions_to_terminal_quarantined() {
        let analyzing = FileJobState::Analyzing {
            path: PathBuf::from("inbox/broken.epub"),
        };
        let Ok((next, effects)) = transition(
            analyzing,
            FileJobEvent::AnalysisFailed {
                error: "invalid zip".to_owned(),
            },
        ) else {
            return;
        };
        assert_eq!(next.name(), "quarantined");
        assert!(next.is_terminal());
        assert!(next.summary().contains("invalid zip"));
        assert!(matches!(
            effects.first(),
            Some(FileJobEffect::WriteQuarantineReport { .. })
        ));
    }
}
