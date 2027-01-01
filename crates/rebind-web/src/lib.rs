//! Embedded local Web UI, JSON API, and zero-JS `/kobo` LAN download shelf.
//!
//! All session mutations execute strictly through [`session_fsm::transition`].

pub mod session_fsm;

use crate::session_fsm::{SessionEffect, SessionEvent, SessionSnapshot, SessionState, transition};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, Path, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use rebind_core::{Book, DiagnosisReport, EmittedArchive, FixPolicy, TargetFormat};
use rust_embed::Embed;
use serde::Serialize;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use tower_http::cors::CorsLayer;
use uuid::Uuid;

#[derive(Embed)]
#[folder = "assets/"]
struct WebAssets;

/// Runtime configuration for the embedded web server.
#[derive(Debug, Clone)]
pub struct WebConfig {
    pub host: String,
    pub port: u16,
    pub default_target: TargetFormat,
    pub max_upload_bytes: usize,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: 8080,
            default_target: TargetFormat::Epub3,
            max_upload_bytes: 128 * 1024 * 1024,
        }
    }
}

#[derive(Clone)]
struct SharedState {
    default_target: TargetFormat,
    sessions: Arc<RwLock<HashMap<String, SessionState>>>,
}

#[derive(Debug, Serialize)]
struct ApiErrorBody {
    error: String,
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
        }
    }

    fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
        }
    }

    fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
        }
    }

    fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiErrorBody {
                error: self.message,
            }),
        )
            .into_response()
    }
}

/// Build the Axum router (useful for both `serve` and in-memory HTTP tests).
pub fn build_router(config: &WebConfig) -> Router {
    let state = SharedState {
        default_target: config.default_target,
        sessions: Arc::new(RwLock::new(HashMap::new())),
    };

    Router::new()
        .route("/", get(serve_index))
        .route("/kobo", get(serve_kobo_shelf))
        .route("/api/health", get(api_health))
        .route("/api/sessions", post(api_create_session))
        .route("/api/sessions/{id}", get(api_get_session))
        .route("/api/sessions/{id}", delete(api_delete_session))
        .route("/api/sessions/{id}/policy", patch(api_update_policy))
        .route("/api/sessions/{id}/fix", post(api_confirm_fix))
        .route("/api/sessions/{id}/edit", post(api_edit_plan))
        .route("/api/sessions/{id}/download", get(api_download))
        .route("/api/direct/analyze", post(api_direct_analyze))
        .route("/api/direct/fix", post(api_direct_fix))
        .layer(DefaultBodyLimit::max(config.max_upload_bytes))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

/// Start the embedded HTTP server until Ctrl-C.
pub async fn serve(config: WebConfig) -> Result<(), String> {
    let addr: SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .map_err(|e| {
            format!(
                "invalid bind address '{}:{}': {e}",
                config.host, config.port
            )
        })?;
    let router = build_router(&config);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;

    tracing::info!("rebind web UI listening on http://{addr}");
    tracing::info!("kobo e-ink wireless shelf at http://{addr}/kobo");

    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| format!("server error: {e}"))
}

async fn serve_index() -> Response {
    match WebAssets::get("index.html") {
        Some(file) => {
            let html = String::from_utf8_lossy(file.data.as_ref()).into_owned();
            Html(html).into_response()
        }
        None => (StatusCode::NOT_FOUND, "index.html missing").into_response(),
    }
}

/// Zero-JS high-contrast HTML download shelf optimized for Kobo's built-in e-ink browser.
async fn serve_kobo_shelf(State(state): State<SharedState>) -> Result<Html<String>, ApiError> {
    let guard = state
        .sessions
        .read()
        .map_err(|_| ApiError::internal("session lock poisoned"))?;

    let mut items_html = String::new();
    for (id, session) in guard.iter() {
        if let SessionState::ReadyToExport {
            output_filename,
            emitted,
            report,
            ..
        } = session
        {
            let title = html_escape(&report.metadata.title);
            let fname = html_escape(output_filename);
            let kb = emitted.bytes.len() / 1024;
            let _ = write!(
                items_html,
                "<li class=\"book\"><a href=\"/api/sessions/{id}/download\"><strong>{title}</strong><br/><span class=\"meta\">{fname} &middot; {kb} KB &middot; {} &rarr; {} pages ({}% body end)</span></a></li>",
                emitted.before_metrics.estimated_ade_pages,
                emitted.after_metrics.estimated_ade_pages,
                emitted.after_metrics.body_end_percent
            );
        }
    }

    if items_html.is_empty() {
        items_html.push_str(
            "<p class=\"empty\">No rebound books ready yet. Upload &amp; rebind an EPUB from your computer or phone at <code>/</code>, then refresh this page on your Kobo.</p>",
        );
    } else {
        items_html = format!("<ul class=\"list\">{items_html}</ul>");
    }

    let page = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>Rebind — Kobo Wireless Shelf</title>
<style>
  body {{ font-family: Georgia, serif; background: #fff; color: #000; margin: 20px; max-width: 700px; }}
  h1 {{ font-size: 26px; border-bottom: 2px solid #000; padding-bottom: 8px; }}
  .list {{ list-style: none; padding: 0; }}
  .book {{ margin: 16px 0; }}
  .book a {{ display: block; border: 2px solid #000; padding: 16px; color: #000; text-decoration: none; font-size: 20px; }}
  .meta {{ font-size: 14px; font-family: sans-serif; }}
  .empty {{ font-size: 18px; line-height: 1.5; }}
  .refresh {{ display: inline-block; margin-top: 12px; padding: 10px 18px; border: 2px solid #000; color: #000; text-decoration: none; font-family: sans-serif; font-size: 16px; }}
</style>
</head>
<body>
  <h1>Rebind &mdash; Ready for Kobo</h1>
  {items_html}
  <p><a class="refresh" href="/kobo">Refresh Shelf</a></p>
</body>
</html>"#
    );

    Ok(Html(page))
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    engine: &'static str,
    version: &'static str,
}

async fn api_health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        engine: "rebind",
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn api_create_session(
    State(state): State<SharedState>,
    mut multipart: Multipart,
) -> Result<Json<SessionSnapshot>, ApiError> {
    let mut file_name: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut target = state.default_target;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("invalid multipart payload: {e}")))?
    {
        let field_name = field.name().unwrap_or("").to_owned();
        if field_name == "file" {
            file_name = field.file_name().map(str::to_owned);
            let data = field
                .bytes()
                .await
                .map_err(|e| ApiError::bad_request(format!("failed reading uploaded file: {e}")))?;
            file_bytes = Some(data.to_vec());
        } else if field_name == "target" {
            let text = field
                .text()
                .await
                .map_err(|e| ApiError::bad_request(format!("invalid target field: {e}")))?;
            if text.trim().eq_ignore_ascii_case("kepub") {
                target = TargetFormat::Kepub;
            } else if text.trim().eq_ignore_ascii_case("epub3") {
                target = TargetFormat::Epub3;
            }
        }
    }

    let bytes = file_bytes.ok_or_else(|| ApiError::bad_request("missing 'file' upload field"))?;
    let upload_name = file_name.unwrap_or_else(|| "book.epub".to_owned());
    let session_id = Uuid::new_v4().to_string();

    // Drive the explicit FSM: Idle -> Analyzing -> ReviewingPlan | Failed.
    let (analyzing_state, effects) = transition(
        SessionState::Idle,
        SessionEvent::UploadReceived {
            upload_name,
            bytes,
            default_target: target,
        },
    )
    .map_err(|e| ApiError::conflict(e.to_string()))?;

    let mut current = analyzing_state;
    for effect in effects {
        if let SessionEffect::RunAnalysis {
            bytes,
            default_target,
        } = effect
        {
            let outcome = tokio::task::spawn_blocking(move || analyze_bytes(bytes, default_target))
                .await
                .map_err(|e| ApiError::internal(format!("worker join error: {e}")))?;
            let next_event = match outcome {
                Ok((raw_bytes, report, policy, plan)) => SessionEvent::AnalysisSucceeded {
                    raw_bytes,
                    report: Box::new(report),
                    policy,
                    plan,
                },
                Err(error) => SessionEvent::AnalysisFailed { error },
            };
            let (next_state, _) =
                transition(current, next_event).map_err(|e| ApiError::conflict(e.to_string()))?;
            current = next_state;
        }
    }

    let snapshot = current.to_snapshot(&session_id);
    let mut guard = state
        .sessions
        .write()
        .map_err(|_| ApiError::internal("session lock poisoned"))?;
    guard.insert(session_id, current);
    Ok(Json(snapshot))
}

async fn api_get_session(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Json<SessionSnapshot>, ApiError> {
    let guard = state
        .sessions
        .read()
        .map_err(|_| ApiError::internal("session lock poisoned"))?;
    let session = guard
        .get(&id)
        .ok_or_else(|| ApiError::not_found("session not found"))?;
    Ok(Json(session.to_snapshot(&id)))
}

async fn api_delete_session(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let mut guard = state
        .sessions
        .write()
        .map_err(|_| ApiError::internal("session lock poisoned"))?;
    guard.remove(&id);
    Ok(StatusCode::NO_CONTENT)
}

async fn api_update_policy(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    Json(policy): Json<FixPolicy>,
) -> Result<Json<SessionSnapshot>, ApiError> {
    let raw_bytes = {
        let guard = state
            .sessions
            .read()
            .map_err(|_| ApiError::internal("session lock poisoned"))?;
        match guard.get(&id) {
            Some(SessionState::ReviewingPlan { raw_bytes, .. }) => raw_bytes.clone(),
            Some(other) => {
                return Err(ApiError::conflict(format!(
                    "cannot update policy while session is in state '{}'",
                    other.name()
                )));
            }
            None => return Err(ApiError::not_found("session not found")),
        }
    };

    let policy_clone = policy.clone();
    let validated_plan = tokio::task::spawn_blocking(move || {
        let diagnosed = Book::from_bytes(raw_bytes)
            .parse_container()
            .map_err(|e| e.to_string())?
            .build_graph()
            .diagnose();
        let planned = diagnosed.plan(&policy_clone).map_err(|e| e.to_string())?;
        Ok::<_, String>(planned.fix_plan().clone())
    })
    .await
    .map_err(|e| ApiError::internal(format!("worker join error: {e}")))?
    .map_err(ApiError::bad_request)?;

    let mut guard = state
        .sessions
        .write()
        .map_err(|_| ApiError::internal("session lock poisoned"))?;
    let current = guard
        .remove(&id)
        .ok_or_else(|| ApiError::not_found("session not found"))?;
    let (next, _) = transition(
        current,
        SessionEvent::PolicyUpdated {
            policy,
            plan: validated_plan,
        },
    )
    .map_err(|e| ApiError::conflict(e.to_string()))?;
    let snapshot = next.to_snapshot(&id);
    guard.insert(id, next);
    Ok(Json(snapshot))
}

async fn api_confirm_fix(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Json<SessionSnapshot>, ApiError> {
    let (mut current, effects) = {
        let mut guard = state
            .sessions
            .write()
            .map_err(|_| ApiError::internal("session lock poisoned"))?;
        let prev = guard
            .remove(&id)
            .ok_or_else(|| ApiError::not_found("session not found"))?;
        match transition(prev, SessionEvent::ConfirmFix) {
            Ok(pair) => pair,
            Err(err) => return Err(ApiError::conflict(err.to_string())),
        }
    };

    for effect in effects {
        if let SessionEffect::RunFix {
            raw_bytes,
            policy,
            upload_name,
        } = effect
        {
            let target = policy.target_format;
            let outcome = tokio::task::spawn_blocking(move || run_full_rebind(raw_bytes, &policy))
                .await
                .map_err(|e| ApiError::internal(format!("worker join error: {e}")))?;
            let event = match outcome {
                Ok(emitted) => SessionEvent::FixSucceeded {
                    emitted: Box::new(emitted),
                    output_filename: make_output_filename(&upload_name, target),
                },
                Err(error) => SessionEvent::FixFailed { error },
            };
            let (next, _) =
                transition(current, event).map_err(|e| ApiError::conflict(e.to_string()))?;
            current = next;
        }
    }

    let snapshot = current.to_snapshot(&id);
    let mut guard = state
        .sessions
        .write()
        .map_err(|_| ApiError::internal("session lock poisoned"))?;
    guard.insert(id, current);
    Ok(Json(snapshot))
}

async fn api_edit_plan(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Json<SessionSnapshot>, ApiError> {
    let mut guard = state
        .sessions
        .write()
        .map_err(|_| ApiError::internal("session lock poisoned"))?;
    let current = guard
        .remove(&id)
        .ok_or_else(|| ApiError::not_found("session not found"))?;
    let (next, _) = transition(current, SessionEvent::EditPlan)
        .map_err(|e| ApiError::conflict(e.to_string()))?;
    let snapshot = next.to_snapshot(&id);
    guard.insert(id, next);
    Ok(Json(snapshot))
}

async fn api_download(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let (bytes, filename) = {
        let guard = state
            .sessions
            .read()
            .map_err(|_| ApiError::internal("session lock poisoned"))?;
        match guard.get(&id) {
            Some(SessionState::ReadyToExport {
                emitted,
                output_filename,
                ..
            }) => (emitted.bytes.clone(), output_filename.clone()),
            Some(other) => {
                return Err(ApiError::conflict(format!(
                    "book is not ready for download (current state: '{}')",
                    other.name()
                )));
            }
            None => return Err(ApiError::not_found("session not found")),
        }
    };

    build_download_response(bytes, &filename)
}

/// Stateless one-shot analyze endpoint for `KOReader` `RemoteServer` mode.
async fn api_direct_analyze(body: Bytes) -> Result<Json<DiagnosisReport>, ApiError> {
    let raw = body.to_vec();
    let report = tokio::task::spawn_blocking(move || {
        let diagnosed = Book::from_bytes(raw)
            .parse_container()
            .map_err(|e| e.to_string())?
            .build_graph()
            .diagnose();
        Ok::<_, String>(diagnosed.report().clone())
    })
    .await
    .map_err(|e| ApiError::internal(format!("worker join error: {e}")))?
    .map_err(ApiError::bad_request)?;
    Ok(Json(report))
}

/// Stateless one-shot fix endpoint for `KOReader` `RemoteServer` mode.
async fn api_direct_fix(mut multipart: Multipart) -> Result<Response, ApiError> {
    let mut file_name = "book.epub".to_owned();
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut policy_override: Option<FixPolicy> = None;
    let mut target = TargetFormat::Epub3;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("invalid multipart payload: {e}")))?
    {
        let name = field.name().unwrap_or("").to_owned();
        if name == "file" {
            if let Some(fname) = field.file_name() {
                file_name = fname.to_owned();
            }
            let data = field
                .bytes()
                .await
                .map_err(|e| ApiError::bad_request(format!("read error: {e}")))?;
            file_bytes = Some(data.to_vec());
        } else if name == "policy" {
            let txt = field
                .text()
                .await
                .map_err(|e| ApiError::bad_request(format!("invalid policy field: {e}")))?;
            let parsed: FixPolicy = serde_json::from_str(&txt)
                .map_err(|e| ApiError::bad_request(format!("invalid policy JSON: {e}")))?;
            policy_override = Some(parsed);
        } else if name == "target" {
            let txt = field
                .text()
                .await
                .map_err(|e| ApiError::bad_request(format!("invalid target field: {e}")))?;
            if txt.trim().eq_ignore_ascii_case("kepub") {
                target = TargetFormat::Kepub;
            }
        }
    }

    let raw = file_bytes.ok_or_else(|| ApiError::bad_request("missing 'file' upload field"))?;
    let emitted = tokio::task::spawn_blocking(move || {
        let diagnosed = Book::from_bytes(raw)
            .parse_container()
            .map_err(|e| e.to_string())?
            .build_graph()
            .diagnose();
        let policy = policy_override
            .unwrap_or_else(|| FixPolicy::recommended_for(diagnosed.report(), target));
        let verified = diagnosed
            .plan(&policy)
            .map_err(|e| e.to_string())?
            .apply_transforms()
            .map_err(|e| e.to_string())?
            .verify()
            .map_err(|e| e.to_string())?;
        match policy.target_format {
            TargetFormat::Epub3 => verified.emit_epub3().map_err(|e| e.to_string()),
            TargetFormat::Kepub => rebind_kepub::emit_kepub(&verified).map_err(|e| e.to_string()),
        }
    })
    .await
    .map_err(|e| ApiError::internal(format!("worker join error: {e}")))?
    .map_err(ApiError::bad_request)?;

    let out_name = make_output_filename(&file_name, emitted.target_format);
    build_download_response(emitted.bytes, &out_name)
}

fn analyze_bytes(
    bytes: Vec<u8>,
    default_target: TargetFormat,
) -> Result<(Vec<u8>, DiagnosisReport, FixPolicy, rebind_core::FixPlan), String> {
    let diagnosed = Book::from_bytes(bytes.clone())
        .parse_container()
        .map_err(|e| e.to_string())?
        .build_graph()
        .diagnose();
    let report = diagnosed.report().clone();
    let policy = FixPolicy::recommended_for(&report, default_target);
    let planned = diagnosed.plan(&policy).map_err(|e| e.to_string())?;
    let plan = planned.fix_plan().clone();
    Ok((bytes, report, policy, plan))
}

fn run_full_rebind(raw_bytes: Vec<u8>, policy: &FixPolicy) -> Result<EmittedArchive, String> {
    let verified = Book::from_bytes(raw_bytes)
        .parse_container()
        .map_err(|e| e.to_string())?
        .build_graph()
        .diagnose()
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

pub fn make_output_filename(upload_name: &str, target: TargetFormat) -> String {
    let base = upload_name
        .rsplit_once(['/', '\\'])
        .map_or(upload_name, |(_, f)| f);
    let stem = base
        .strip_suffix(".kepub.epub")
        .or_else(|| base.strip_suffix(".epub"))
        .unwrap_or(base);
    let sanitized: String = stem
        .chars()
        .map(|c| match c {
            '"' | '\r' | '\n' | '\\' | '/' => '_',
            other => other,
        })
        .collect();
    format!("{sanitized}.rebind.{}", target.file_extension())
}

fn build_download_response(bytes: Vec<u8>, filename: &str) -> Result<Response, ApiError> {
    let ascii_fallback: String = filename
        .chars()
        .map(|c| if c.is_ascii() && c != '"' { c } else { '_' })
        .collect();
    let disposition = format!("attachment; filename=\"{ascii_fallback}\"");
    let disp_header = HeaderValue::from_str(&disposition)
        .map_err(|e| ApiError::internal(format!("invalid header value: {e}")))?;
    let mime_header = HeaderValue::from_static("application/epub+zip");

    let mut resp = bytes.into_response();
    resp.headers_mut().insert(CONTENT_TYPE, mime_header);
    resp.headers_mut().insert(CONTENT_DISPOSITION, disp_header);
    Ok(resp)
}

fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}
