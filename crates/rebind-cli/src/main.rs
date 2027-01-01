mod watch_fsm;

use crate::watch_fsm::{FileJobEffect, FileJobEvent, FileJobState, transition};
use clap::{Parser, Subcommand, ValueEnum};
use rebind_core::{
    BackmatterAction, Book, DiagnosisReport, EmittedArchive, FixPolicy, FootnoteMode,
    KepubFontScale, TapTargetStyle, TargetFormat,
};
use rebind_web::{WebConfig, make_output_filename};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug, Parser)]
#[command(
    name = "rebind",
    version,
    about = "Universal EPUB structural repair tool (CLI, Raspberry Pi daemon, embedded Web UI, Kobo KePub)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Diagnose an EPUB's structural health, footnote bloat, and backmatter without modifying it.
    Analyze {
        input: PathBuf,
        /// Emit structured JSON (used by scripts and the `KOReader` plugin).
        #[arg(long)]
        json: bool,
    },

    /// Fix an EPUB via the verified typestate pipeline and write a clean copy.
    Fix {
        input: PathBuf,
        /// Output file path (defaults to `<stem>.rebind.epub` or `<stem>.rebind.kepub.epub`).
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Target output format.
        #[arg(long, value_enum, default_value_t = CliTarget::Epub3)]
        target: CliTarget,
        /// Kobo `KePub` font-size scaling (`native`, `match-epub` [=1.5x], or a multiplier like `1.4` / `140%`).
        #[arg(long, value_parser = parse_kepub_font_scale, default_value = "native")]
        kepub_font_scale: KepubFontScale,
        /// Footnote handling mode.
        #[arg(long, value_enum, default_value_t = CliFootnoteMode::PopupAppendix)]
        footnotes: CliFootnoteMode,
        /// Tap-target polish for verified footnote triggers (leaves verse numbers untouched).
        #[arg(long, value_enum, default_value_t = CliTapStyle::Bracketed)]
        tap_style: CliTapStyle,
        /// Keep all trailing backmatter untouched instead of applying smart recommendations.
        #[arg(long)]
        keep_backmatter: bool,
        /// Move detected trailing backmatter ahead of main body so final chapter ends at 100%.
        #[arg(long)]
        move_backmatter_front: bool,
        /// Optional path to a serialized `FixPolicy` JSON file (overrides individual flags).
        #[arg(long)]
        policy_json: Option<PathBuf>,
        /// Emit structured before/after JSON metrics on stdout.
        #[arg(long)]
        json: bool,
    },

    /// Batch-fix every `.epub` inside a folder into an output directory.
    Batch {
        input_dir: PathBuf,
        #[arg(short, long)]
        out_dir: PathBuf,
        #[arg(long, value_enum, default_value_t = CliTarget::Epub3)]
        target: CliTarget,
        /// Kobo `KePub` font-size scaling (`native`, `match-epub` [=1.5x], or a multiplier like `1.4` / `140%`).
        #[arg(long, value_parser = parse_kepub_font_scale, default_value = "native")]
        kepub_font_scale: KepubFontScale,
        /// Only repair footnotes & hygiene; never remove trailing backmatter automatically.
        #[arg(long)]
        conservative: bool,
    },

    /// Run the explicit Watch-Folder FSM daemon (ideal for Raspberry Pi automation).
    Watch {
        #[arg(long)]
        inbox: PathBuf,
        #[arg(long)]
        outbox: PathBuf,
        /// Directory for JSON error reports when an input file cannot be repaired.
        #[arg(long)]
        quarantine: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CliTarget::Kepub)]
        target: CliTarget,
        /// Kobo `KePub` font-size scaling (`native`, `match-epub` [=1.5x], or a multiplier like `1.4` / `140%`).
        #[arg(long, value_parser = parse_kepub_font_scale, default_value = "native")]
        kepub_font_scale: KepubFontScale,
        #[arg(long)]
        conservative: bool,
        #[arg(long, default_value_t = 1500)]
        poll_ms: u64,
    },

    /// Start the embedded local Web UI, JSON API, and zero-JS `/kobo` wireless shelf.
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8080)]
        port: u16,
        #[arg(long, value_enum, default_value_t = CliTarget::Epub3)]
        default_target: CliTarget,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliTarget {
    Epub3,
    Kepub,
}

impl From<CliTarget> for TargetFormat {
    fn from(value: CliTarget) -> Self {
        match value {
            CliTarget::Epub3 => Self::Epub3,
            CliTarget::Kepub => Self::Kepub,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliFootnoteMode {
    PopupChapter,
    PopupAppendix,
    Strip,
    Keep,
}

impl From<CliFootnoteMode> for FootnoteMode {
    fn from(value: CliFootnoteMode) -> Self {
        match value {
            CliFootnoteMode::PopupChapter => Self::PopupEndOfChapter,
            CliFootnoteMode::PopupAppendix => Self::PopupSingleAppendix,
            CliFootnoteMode::Strip => Self::StripFootnotes,
            CliFootnoteMode::Keep => Self::KeepAsIs,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliTapStyle {
    Bracketed,
    Underlined,
    Unchanged,
}

impl From<CliTapStyle> for TapTargetStyle {
    fn from(value: CliTapStyle) -> Self {
        match value {
            CliTapStyle::Bracketed => Self::Bracketed,
            CliTapStyle::Underlined => Self::Underlined,
            CliTapStyle::Unchanged => Self::Unchanged,
        }
    }
}

fn parse_kepub_font_scale(raw: &str) -> Result<KepubFontScale, String> {
    let norm = raw.trim().to_ascii_lowercase();
    match norm.as_str() {
        "native" | "default" | "1" | "1.0" | "100" | "100%" => Ok(KepubFontScale::Native),
        "match-epub" | "match_epub" | "epub" | "1.5" | "1.5x" | "150" | "150%" => {
            Ok(KepubFontScale::MatchEpub)
        }
        other => {
            let pct: u16 = if let Some(p) = other.strip_suffix('%') {
                p.trim()
                    .parse::<u16>()
                    .map_err(|_| format!("invalid font scale percentage '{raw}'"))?
            } else {
                let stripped = other.strip_suffix('x').unwrap_or(other).trim();
                if stripped.contains('.') {
                    let mult = stripped
                        .parse::<f64>()
                        .map_err(|_| format!("invalid font scale multiplier '{raw}'"))?;
                    if !mult.is_finite() || !(0.5..=2.5).contains(&mult) {
                        return Err(format!(
                            "font scale multiplier '{raw}' out of range (expected 0.5..=2.5)"
                        ));
                    }
                    // Safe positive range [50, 250] fits cleanly in u16.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let rounded = (mult * 100.0).round() as u16;
                    rounded
                } else {
                    stripped
                        .parse::<u16>()
                        .map_err(|_| format!("invalid font scale '{raw}'"))?
                }
            };
            if !(50..=250).contains(&pct) {
                return Err(format!(
                    "font scale '{raw}' out of range (expected 50%..=250% or 0.5..=2.5)"
                ));
            }
            if pct == 100 {
                Ok(KepubFontScale::Native)
            } else if pct == 150 {
                Ok(KepubFontScale::MatchEpub)
            } else {
                Ok(KepubFontScale::CustomPercent(pct))
            }
        }
    }
}

#[derive(Serialize)]
struct FixJsonOutput {
    output_path: PathBuf,
    target_format: TargetFormat,
    before_metrics: rebind_core::BookMetrics,
    after_metrics: rebind_core::BookMetrics,
    summary: rebind_core::TransformSummary,
    verification: rebind_core::VerificationSummary,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    if let Err(err) = run(cli).await {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::Analyze { input, json } => cmd_analyze(&input, json),
        Command::Fix {
            input,
            output,
            target,
            kepub_font_scale,
            footnotes,
            tap_style,
            keep_backmatter,
            move_backmatter_front,
            policy_json,
            json,
        } => cmd_fix(
            &input,
            output.as_deref(),
            target.into(),
            kepub_font_scale,
            footnotes.into(),
            tap_style.into(),
            keep_backmatter,
            move_backmatter_front,
            policy_json.as_deref(),
            json,
        ),
        Command::Batch {
            input_dir,
            out_dir,
            target,
            kepub_font_scale,
            conservative,
        } => cmd_batch(
            &input_dir,
            &out_dir,
            target.into(),
            kepub_font_scale,
            conservative,
        ),
        Command::Watch {
            inbox,
            outbox,
            quarantine,
            target,
            kepub_font_scale,
            conservative,
            poll_ms,
        } => {
            cmd_watch(
                &inbox,
                &outbox,
                quarantine.as_deref(),
                target.into(),
                kepub_font_scale,
                conservative,
                poll_ms,
            )
            .await
        }
        Command::Serve {
            host,
            port,
            default_target,
        } => {
            let cfg = WebConfig {
                host,
                port,
                default_target: default_target.into(),
                ..WebConfig::default()
            };
            rebind_web::serve(cfg).await
        }
    }
}

fn cmd_analyze(input: &Path, json: bool) -> Result<(), String> {
    let bytes =
        std::fs::read(input).map_err(|e| format!("failed to read '{}': {e}", input.display()))?;
    let diagnosed = Book::from_bytes(bytes)
        .parse_container()
        .map_err(|e| e.to_string())?
        .build_graph()
        .diagnose();
    let report = diagnosed.report();

    if json {
        let serialized = serde_json::to_string_pretty(report)
            .map_err(|e| format!("JSON serialization error: {e}"))?;
        println!("{serialized}");
    } else {
        print_human_report(report);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_fix(
    input: &Path,
    output: Option<&Path>,
    target: TargetFormat,
    kepub_font_scale: KepubFontScale,
    footnotes: FootnoteMode,
    tap_style: TapTargetStyle,
    keep_backmatter: bool,
    move_backmatter_front: bool,
    policy_json: Option<&Path>,
    json: bool,
) -> Result<(), String> {
    let bytes =
        std::fs::read(input).map_err(|e| format!("failed to read '{}': {e}", input.display()))?;
    let diagnosed = Book::from_bytes(bytes)
        .parse_container()
        .map_err(|e| e.to_string())?
        .build_graph()
        .diagnose();

    let policy = if let Some(policy_path) = policy_json {
        let raw = std::fs::read_to_string(policy_path)
            .map_err(|e| format!("failed to read policy '{}': {e}", policy_path.display()))?;
        serde_json::from_str::<FixPolicy>(&raw).map_err(|e| format!("invalid policy JSON: {e}"))?
    } else {
        let mut p = FixPolicy::recommended_for(diagnosed.report(), target);
        p.footnote_mode = footnotes;
        p.tap_target_style = tap_style;
        p.kepub_font_scale = kepub_font_scale;
        if keep_backmatter {
            p.backmatter_actions.clear();
        } else if move_backmatter_front {
            for item in &diagnosed.report().backmatter_candidates {
                p.backmatter_actions
                    .insert(item.spine_idx, BackmatterAction::MoveToFront);
            }
        }
        p
    };

    let emitted = execute_rebind(diagnosed, &policy)?;
    let out_path = match output {
        Some(p) => p.to_path_buf(),
        None => default_output_path(input, policy.target_format),
    };

    write_atomic(&out_path, &emitted.bytes)?;

    if json {
        let payload = FixJsonOutput {
            output_path: out_path,
            target_format: emitted.target_format,
            before_metrics: emitted.before_metrics,
            after_metrics: emitted.after_metrics,
            summary: emitted.summary,
            verification: emitted.verification,
        };
        let serialized = serde_json::to_string_pretty(&payload)
            .map_err(|e| format!("JSON serialization error: {e}"))?;
        println!("{serialized}");
    } else {
        println!("Rebound cleanly -> {}", out_path.display());
        println!(
            "  Spine files  : {} -> {}",
            emitted.before_metrics.spine_files, emitted.after_metrics.spine_files
        );
        println!(
            "  Est. pages   : {} -> {} (ADE)",
            emitted.before_metrics.estimated_ade_pages, emitted.after_metrics.estimated_ade_pages
        );
        println!(
            "  Body ends at : {}% -> {}%",
            emitted.before_metrics.body_end_percent, emitted.after_metrics.body_end_percent
        );
        println!(
            "  Footnotes    : {} upgraded ({} backlinks repaired, {} exploded files removed)",
            emitted.summary.footnotes_upgraded,
            emitted.summary.backlinks_synthesized,
            emitted.summary.exploded_files_removed
        );
        println!(
            "  Verified     : {} XML docs, {} internal links, {} broken",
            emitted.verification.xml_documents_verified,
            emitted.verification.internal_links_verified,
            emitted.verification.broken_links_remaining
        );
    }

    Ok(())
}

fn cmd_batch(
    input_dir: &Path,
    out_dir: &Path,
    target: TargetFormat,
    kepub_font_scale: KepubFontScale,
    conservative: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(out_dir)
        .map_err(|e| format!("failed creating '{}': {e}", out_dir.display()))?;
    let entries = std::fs::read_dir(input_dir)
        .map_err(|e| format!("failed reading '{}': {e}", input_dir.display()))?;

    let mut processed = 0usize;
    let mut failed = 0usize;

    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir read error: {e}"))?;
        let path = entry.path();
        if !is_epub_file(&path) {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("book.epub");
        let out_path = out_dir.join(make_output_filename(file_name, target));

        match rebind_file(&path, target, kepub_font_scale, conservative) {
            Ok(emitted) => {
                write_atomic(&out_path, &emitted.bytes)?;
                println!(
                    "[OK] {} -> {} ({} -> {} pages, body ends at {}%)",
                    path.display(),
                    out_path.display(),
                    emitted.before_metrics.estimated_ade_pages,
                    emitted.after_metrics.estimated_ade_pages,
                    emitted.after_metrics.body_end_percent
                );
                processed += 1;
            }
            Err(err) => {
                eprintln!("[FAIL] {}: {err}", path.display());
                failed += 1;
            }
        }
    }

    println!("Batch complete: {processed} succeeded, {failed} failed.");
    Ok(())
}

async fn cmd_watch(
    inbox: &Path,
    outbox: &Path,
    quarantine: Option<&Path>,
    target: TargetFormat,
    kepub_font_scale: KepubFontScale,
    conservative: bool,
    poll_ms: u64,
) -> Result<(), String> {
    std::fs::create_dir_all(inbox)
        .map_err(|e| format!("failed creating inbox '{}': {e}", inbox.display()))?;
    std::fs::create_dir_all(outbox)
        .map_err(|e| format!("failed creating outbox '{}': {e}", outbox.display()))?;
    let quarantine_dir = quarantine.map_or_else(|| outbox.join("_quarantine"), Path::to_path_buf);
    std::fs::create_dir_all(&quarantine_dir).map_err(|e| {
        format!(
            "failed creating quarantine '{}': {e}",
            quarantine_dir.display()
        )
    })?;

    tracing::info!(
        "watching '{}' -> '{}' (target={:?}, poll={}ms)",
        inbox.display(),
        outbox.display(),
        target,
        poll_ms
    );

    let mut jobs: HashMap<PathBuf, FileJobState> = HashMap::new();
    let mut ticker = tokio::time::interval(Duration::from_millis(poll_ms.max(250)));

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("watch daemon shutting down cleanly");
                break;
            }
            _ = ticker.tick() => {
                if let Ok(entries) = std::fs::read_dir(inbox) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if !is_epub_file(&path) {
                            continue;
                        }
                        if jobs.get(&path).is_some_and(FileJobState::is_terminal) {
                            continue;
                        }
                        let Ok((size, mtime_secs)) = stat_file(&path) else {
                            continue;
                        };
                        let current = jobs.remove(&path).unwrap_or_else(|| FileJobState::Discovered {
                            path: path.clone(),
                            first_size: size,
                            first_mtime_secs: mtime_secs,
                        });
                        let next = drive_watch_job(
                            current,
                            FileJobEvent::PollStat { size, mtime_secs },
                            outbox,
                            &quarantine_dir,
                            target,
                            kepub_font_scale,
                            conservative,
                        );
                        if next.is_terminal() {
                            tracing::info!("watch job finished: {}", next.summary());
                        }
                        jobs.insert(path, next);
                    }
                }
            }
        }
    }

    Ok(())
}

fn drive_watch_job(
    initial_state: FileJobState,
    initial_event: FileJobEvent,
    outbox: &Path,
    quarantine_dir: &Path,
    target: TargetFormat,
    kepub_font_scale: KepubFontScale,
    conservative: bool,
) -> FileJobState {
    let mut state = initial_state;
    let mut pending_event = Some(initial_event);

    while let Some(event) = pending_event.take() {
        let Ok((next_state, effects)) = transition(state.clone(), event) else {
            return state;
        };
        state = next_state;

        for effect in effects {
            match effect {
                FileJobEffect::WaitNextPoll => {}
                FileJobEffect::RunAnalysis { path } => {
                    pending_event = Some(match std::fs::read(&path) {
                        Ok(bytes) => match Book::from_bytes(bytes).parse_container() {
                            Ok(parsed) => {
                                let diagnosed = parsed.build_graph().diagnose();
                                let report = diagnosed.report().clone();
                                let mut policy = if conservative {
                                    FixPolicy::conservative(target)
                                } else {
                                    FixPolicy::recommended_for(&report, target)
                                };
                                policy.kepub_font_scale = kepub_font_scale;
                                FileJobEvent::AnalysisSucceeded {
                                    policy: Box::new(policy),
                                }
                            }
                            Err(e) => FileJobEvent::AnalysisFailed {
                                error: e.to_string(),
                            },
                        },
                        Err(e) => FileJobEvent::AnalysisFailed {
                            error: e.to_string(),
                        },
                    });
                }
                FileJobEffect::RunFix { path, policy } => {
                    let fname = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("book.epub");
                    let out_path = outbox.join(make_output_filename(fname, policy.target_format));
                    pending_event = Some(match std::fs::read(&path) {
                        Ok(bytes) => match Book::from_bytes(bytes).parse_container() {
                            Ok(parsed) => {
                                let diagnosed = parsed.build_graph().diagnose();
                                match execute_rebind(diagnosed, &policy) {
                                    Ok(emitted) => FileJobEvent::FixSucceeded {
                                        output_path: out_path,
                                        bytes: emitted.bytes,
                                        before_pages: emitted.before_metrics.estimated_ade_pages,
                                        after_pages: emitted.after_metrics.estimated_ade_pages,
                                    },
                                    Err(error) => FileJobEvent::FixFailed { error },
                                }
                            }
                            Err(e) => FileJobEvent::FixFailed {
                                error: e.to_string(),
                            },
                        },
                        Err(e) => FileJobEvent::FixFailed {
                            error: e.to_string(),
                        },
                    });
                }
                FileJobEffect::WriteAtomic { output_path, bytes } => {
                    pending_event = Some(match write_atomic(&output_path, &bytes) {
                        Ok(()) => {
                            tracing::info!("committed rebound book -> {}", output_path.display());
                            FileJobEvent::CommitSucceeded
                        }
                        Err(error) => FileJobEvent::CommitFailed { error },
                    });
                }
                FileJobEffect::WriteQuarantineReport {
                    source_path,
                    reason,
                } => {
                    let fname = source_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("unknown");
                    let report_path = quarantine_dir.join(format!("{fname}.error.json"));
                    let payload = serde_json::json!({
                        "source": source_path,
                        "reason": reason,
                    });
                    let _ = std::fs::write(
                        &report_path,
                        serde_json::to_string_pretty(&payload).unwrap_or_default(),
                    );
                    tracing::warn!(
                        "quarantined '{}': {reason} (report: {})",
                        source_path.display(),
                        report_path.display()
                    );
                }
            }
        }
    }

    state
}

fn rebind_file(
    path: &Path,
    target: TargetFormat,
    kepub_font_scale: KepubFontScale,
    conservative: bool,
) -> Result<EmittedArchive, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("failed reading '{}': {e}", path.display()))?;
    let diagnosed = Book::from_bytes(bytes)
        .parse_container()
        .map_err(|e| e.to_string())?
        .build_graph()
        .diagnose();
    let mut policy = if conservative {
        FixPolicy::conservative(target)
    } else {
        FixPolicy::recommended_for(diagnosed.report(), target)
    };
    policy.kepub_font_scale = kepub_font_scale;
    execute_rebind(diagnosed, &policy)
}

fn execute_rebind(
    diagnosed: Book<rebind_core::Diagnosed>,
    policy: &FixPolicy,
) -> Result<EmittedArchive, String> {
    let verified = diagnosed
        .plan(policy)
        .map_err(|e| e.to_string())?
        .apply_transforms()
        .map_err(|e| e.to_string())?
        .verify()
        .map_err(|e| e.to_string())?;

    match policy.target_format {
        TargetFormat::Epub3 => verified.emit_epub3().map_err(|e| e.to_string()),
        TargetFormat::Kepub => rebind_kepub::emit_kepub(&verified).map_err(|e| e.to_string()),
    }
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating '{}': {e}", parent.display()))?;
    }
    let tmp = dest.with_extension("rebind.tmp");
    std::fs::write(&tmp, bytes)
        .map_err(|e| format!("failed writing temp file '{}': {e}", tmp.display()))?;
    if dest.exists() {
        let _ = std::fs::remove_file(dest);
    }
    std::fs::rename(&tmp, dest)
        .map_err(|e| format!("failed renaming temp file to '{}': {e}", dest.display()))?;
    Ok(())
}

fn default_output_path(input: &Path, target: TargetFormat) -> PathBuf {
    let fname = input
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("book.epub");
    let out_name = make_output_filename(fname, target);
    input.with_file_name(out_name)
}

fn is_epub_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
}

fn stat_file(path: &Path) -> Result<(u64, u64), std::io::Error> {
    let meta = std::fs::metadata(path)?;
    let mtime = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Ok((meta.len(), mtime))
}

fn print_human_report(report: &DiagnosisReport) {
    println!("Title          : {}", report.metadata.title);
    if !report.metadata.authors.is_empty() {
        println!("Author(s)      : {}", report.metadata.authors.join(", "));
    }
    println!("OPF Version    : {}", report.metadata.opf_version);
    println!("Spine Files    : {}", report.metrics.spine_files);
    println!(
        "Est. Pages     : {} ADE pages (~{} screens)",
        report.metrics.estimated_ade_pages, report.metrics.estimated_screen_pages
    );
    if let Some(title) = &report.last_body_title {
        println!(
            "Final Chapter  : {} (ends at {}% — page {}/{})",
            title,
            report.metrics.body_end_percent,
            report.metrics.body_end_ade_page,
            report.metrics.estimated_ade_pages
        );
    }
    println!("\nFindings ({}):", report.findings.len());
    for finding in &report.findings {
        println!(
            "  [{:?}] {} (impact: +{}p)",
            finding.severity, finding.title, finding.page_impact
        );
        println!("    {}", finding.summary);
    }
    if !report.backmatter_candidates.is_empty() {
        println!("\nTrailing Backmatter:");
        for bm in &report.backmatter_candidates {
            println!(
                "  spine {} | {} | role={:?} confidence={:?} (+{}p, {} links) | recommended={:?}",
                bm.spine_idx,
                bm.title,
                bm.role,
                bm.confidence,
                bm.ade_pages,
                bm.link_count,
                bm.recommended_action
            );
        }
    }
}
