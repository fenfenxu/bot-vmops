use crate::{
    audit::{AuditEvent, AuditQuery, AuditResult},
    auth::Token,
    config::StreamLimitConfig,
    history::{
        HistoryError, HistoryObject, HistoryRequest, HistoryResult, HistoryService,
        ProcessHistoryResult,
    },
    model::{
        ErrorResponse, Health, ProcessIdentity, Response, Snapshot, SystemMetrics, UpdateStatus,
        unix_ms,
    },
    service::{self, ProcessQuery},
    session::{self, SessionService},
    web,
};
#[path = "bot/service.rs"]
pub mod bot_service;
use axum::{
    Json, Router,
    extract::{Extension, Path, Query, State, rejection::JsonRejection, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware,
    response::{IntoResponse, Response as HttpResponse},
    routing::{get, post},
};
use bot_service::{
    BotListQuery, BotLogQuery, BotResourceHistoryQuery, BotService, BotServiceError,
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, oneshot, watch};

use crate::process_control;

#[derive(Clone)]
pub struct AppState {
    pub snapshots: watch::Receiver<Option<Arc<Snapshot>>>,
    pub stale_after: Duration,
    pub listener_origin: String,
    pub web_origin: String,
    pub roots: Option<crate::roots_registry::RootsRegistry>,
}

/// Optional services injected into the router. Absent services keep their
/// endpoints mounted but unavailable; `Default` matches the minimal router.
#[derive(Default)]
pub struct AppServices {
    pub files: Option<crate::files::FileService>,
    pub history: Option<HistoryService>,
    pub bots: Option<BotService>,
    pub process_control: Option<process_control::ProcessControlService>,
    pub stream_limit: StreamLimitConfig,
    /// Registry of authorized roots for file operations.
    pub roots: Option<crate::roots_registry::RootsRegistry>,
    /// Review-pack admin proxy. Absent means the routes stay mounted and
    /// report that the upload key is not configured.
    pub review: Option<crate::review::ReviewService>,
    /// Peer addresses allowed to supply `CF-Connecting-IP`. Loopback is
    /// always trusted because the service binds to loopback by default.
    pub trusted_proxies: Vec<std::net::IpAddr>,
}

pub fn router(state: AppState, token: Token) -> Router {
    router_with_services(state, token, AppServices::default())
}

/// Build the application router with injectable services. Production uses
/// [`process_control::ProcessControlService::system`] when no backend is
/// supplied; the injectable form keeps API tests isolated from user processes.
pub fn router_with_services(state: AppState, token: Token, services: AppServices) -> Router {
    let AppServices {
        files,
        history,
        bots,
        process_control,
        stream_limit,
        roots,
        review,
        trusted_proxies,
    } = services;
    let process_control =
        process_control.unwrap_or_else(process_control::ProcessControlService::system);
    let sessions = SessionService::with_stream_limit(
        token,
        state.web_origin.clone(),
        &state.listener_origin,
        stream_limit,
    )
    .with_audit(history.clone())
    .with_trusted_proxies(trusted_proxies);
    let review = review.unwrap_or_else(crate::review::ReviewService::unconfigured_default);
    let public_review = crate::review::public_routes(review.clone());
    let runtime_previews =
        crate::files_api::runtime_routes(roots.clone(), state.web_origin.clone());
    let signal_audit_history = history.clone();
    let evidence_audit = BotEvidenceAuditState {
        history: bots.as_ref().map(BotService::history_service),
        sessions: sessions.clone(),
        slots: Arc::new(Semaphore::new(4)),
        timeout: Duration::from_secs(3),
    };
    let process_signal_routes = Router::new()
        .route("/api/processes/{pid}/signal", post(process_signal))
        .with_state(ProcessSignalState {
            control: process_control,
            history: history.clone(),
        })
        .route_layer(middleware::from_fn_with_state(
            sessions.clone(),
            session::authenticate,
        ))
        .layer(axum::extract::DefaultBodyLimit::max(4096));
    let protected = Router::new()
        .route("/api/system/current", get(current))
        .route("/api/processes", get(processes))
        .route("/api/processes/{pid}", get(process))
        .route("/api/update/check", get(update_check))
        .route("/api/roots", get(roots_list))
        .with_state(state.clone())
        .merge(web::stream_routes(state.clone(), sessions.clone()))
        .merge(crate::files_api::routes(roots.clone()))
        .merge(
            Router::new()
                .route("/api/history", get(history_query))
                .route("/api/system/history", get(history_query))
                .route("/api/audit", get(audit_query))
                .with_state(history),
        )
        .merge(
            bots.map(|bots| bot_routes(bots.with_files(files), state.snapshots.clone()))
                .unwrap_or_default(),
        )
        .merge(review_routes(review))
        .route_layer(middleware::from_fn_with_state(
            sessions.clone(),
            session::authenticate,
        ));
    Router::new()
        .route("/api/health", get(health))
        .with_state(state)
        .merge(protected)
        .merge(process_signal_routes)
        .merge(runtime_previews)
        .merge(public_review)
        .merge(session::routes(sessions.clone()))
        .fallback(web::asset)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(middleware::from_fn_with_state(
            sessions.clone(),
            session::browser_guard,
        ))
        .layer(middleware::from_fn_with_state(
            SignalAuditState {
                history: signal_audit_history,
            },
            audit_signal_rejection,
        ))
        .layer(middleware::from_fn_with_state(
            evidence_audit,
            audit_bot_evidence,
        ))
}

/// State for the Bot routes: the application service plus a read handle on the
/// collector's latest Snapshot so the list endpoint can attach runtime samples.
#[derive(Clone)]
struct BotRouteState {
    service: BotService,
    snapshots: watch::Receiver<Option<Arc<Snapshot>>>,
}

fn review_routes(service: crate::review::ReviewService) -> Router {
    Router::new()
        .route("/api/admin/packs", get(review_list).post(review_register))
        .route("/api/admin/packs/{pack_id}", get(review_detail))
        .route("/api/admin/packs/{pack_id}/revoke", post(review_revoke))
        .route("/api/admin/packs/{pack_id}/preview", post(review_preview))
        .with_state(service)
}

#[derive(Deserialize)]
struct ReviewRegisterBody {
    title: String,
    creator: String,
    path: String,
}

#[derive(Deserialize)]
struct ReviewPreviewBody {
    ttl_hours: Option<u32>,
}

fn review_link_base(service: &crate::review::ReviewService, headers: &HeaderMap) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    service.link_base(host)
}

async fn review_list(
    State(service): State<crate::review::ReviewService>,
    headers: HeaderMap,
) -> Result<Json<Response<crate::review::ReviewPackList>>, ApiError> {
    let link_base = review_link_base(&service, &headers);
    Ok(Json(Response::new(
        service.list(&link_base).await.map_err(review_failure)?,
    )))
}

async fn review_register(
    State(service): State<crate::review::ReviewService>,
    headers: HeaderMap,
    body: Result<Json<ReviewRegisterBody>, JsonRejection>,
) -> Result<Json<Response<crate::review::ReviewPack>>, ApiError> {
    let Json(body) =
        body.map_err(|_| ApiError::bad_query("登记请求必须包含标题、创建者和绝对路径"))?;
    let link_base = review_link_base(&service, &headers);
    Ok(Json(Response::new(
        service
            .register(&body.title, &body.creator, &body.path, &link_base)
            .await
            .map_err(review_failure)?,
    )))
}

async fn review_detail(
    State(service): State<crate::review::ReviewService>,
    headers: HeaderMap,
    Path(pack_id): Path<String>,
) -> Result<Json<Response<crate::review::ReviewPack>>, ApiError> {
    let link_base = review_link_base(&service, &headers);
    Ok(Json(Response::new(
        service
            .get(&pack_id, &link_base)
            .await
            .map_err(review_failure)?,
    )))
}

async fn review_revoke(
    State(service): State<crate::review::ReviewService>,
    headers: HeaderMap,
    Path(pack_id): Path<String>,
) -> Result<Json<Response<crate::review::ReviewPack>>, ApiError> {
    let link_base = review_link_base(&service, &headers);
    Ok(Json(Response::new(
        service
            .revoke(&pack_id, &link_base)
            .await
            .map_err(review_failure)?,
    )))
}

async fn review_preview(
    State(service): State<crate::review::ReviewService>,
    headers: HeaderMap,
    Path(pack_id): Path<String>,
    body: Result<Json<ReviewPreviewBody>, JsonRejection>,
) -> Result<Json<Response<crate::review::ReviewPack>>, ApiError> {
    let ttl_hours = match body {
        Ok(Json(body)) => body.ttl_hours,
        Err(_) => None,
    };
    let link_base = review_link_base(&service, &headers);
    Ok(Json(Response::new(
        service
            .mint(&pack_id, ttl_hours, &link_base)
            .await
            .map_err(review_failure)?,
    )))
}

fn review_failure(error: crate::review::ReviewFailure) -> ApiError {
    match error {
        crate::review::ReviewFailure::Unconfigured(message) => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "review_unconfigured",
            message,
        ),
        crate::review::ReviewFailure::Busy => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "review_busy",
            "审阅请求过多，请稍后重试",
        ),
        crate::review::ReviewFailure::Invalid(message) => ApiError::bad_query(message),
        crate::review::ReviewFailure::NotFound => {
            ApiError::new(StatusCode::NOT_FOUND, "review_not_found", "审阅包不存在")
        }
        crate::review::ReviewFailure::Conflict(message) => {
            ApiError::new(StatusCode::CONFLICT, "review_conflict", message)
        }
    }
}

fn bot_routes(service: BotService, snapshots: watch::Receiver<Option<Arc<Snapshot>>>) -> Router {
    Router::new()
        .route("/api/bots", get(bot_list))
        .route("/api/bots/{bot_id}", get(bot_detail))
        .route("/api/bots/{bot_id}/avatar", get(bot_avatar))
        .route("/api/bots/{bot_id}/history", get(bot_resource_history))
        .route("/api/bots/{bot_id}/logs", get(bot_logs))
        .route("/api/bots/{bot_id}/diagnose", get(bot_diagnose))
        .with_state(BotRouteState { service, snapshots })
}

async fn bot_list(
    State(state): State<BotRouteState>,
    query: Result<Query<BotListQuery>, QueryRejection>,
) -> Result<Json<Response<bot_service::BotListItemPage>>, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::bad_query("invalid Bot pagination query"))?;
    let snapshot = state.snapshots.borrow().clone();
    let runtime_samples = snapshot
        .as_ref()
        .map(|snapshot| snapshot.bot_samples.as_ref().clone())
        .unwrap_or_default();
    let main_desktop = snapshot.and_then(|snapshot| snapshot.main_desktop.clone());
    let service = state.service.clone();
    let page = tokio::task::spawn_blocking(move || {
        service.list_items(query, &runtime_samples, main_desktop.as_ref())
    })
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "bot_catalog_unavailable",
            "Bot catalog worker failed",
        )
    })?
    .map_err(bot_service_error)?;
    Ok(Json(Response::new(page)))
}

async fn bot_detail(
    State(state): State<BotRouteState>,
    Path(raw_id): Path<String>,
) -> Result<Json<Response<bot_service::BotListItem>>, ApiError> {
    let id = crate::bot::BotId::new(raw_id).map_err(|_| ApiError::bad_query("invalid Bot ID"))?;
    let runtime_samples = state
        .snapshots
        .borrow()
        .as_ref()
        .map(|snapshot| snapshot.bot_samples.as_ref().clone())
        .unwrap_or_default();
    let service = state.service.clone();
    let bot = tokio::task::spawn_blocking(move || service.detail_item(&id, &runtime_samples))
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "bot_catalog_unavailable",
                "Bot catalog worker failed",
            )
        })?
        .map_err(bot_service_error)?;
    Ok(Json(Response::new(bot)))
}

async fn bot_avatar(
    State(state): State<BotRouteState>,
    Path(raw_id): Path<String>,
) -> Result<HttpResponse, ApiError> {
    let id = crate::bot::BotId::new(raw_id).map_err(|_| ApiError::bad_query("invalid Bot ID"))?;
    let service = state.service.clone();
    let image = tokio::task::spawn_blocking(move || service.avatar(&id))
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "bot_catalog_unavailable",
                "Bot catalog worker failed",
            )
        })?
        .map_err(bot_service_error)?;
    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, image.content_type)
        .header(axum::http::header::CACHE_CONTROL, "private, max-age=60")
        .header(axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(axum::body::Body::from(image.bytes))
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "bot_avatar_unavailable",
                "Bot avatar response failed",
            )
        })
}

async fn bot_resource_history(
    State(state): State<BotRouteState>,
    Path(raw_id): Path<String>,
    query: Result<Query<BotResourceHistoryQuery>, QueryRejection>,
) -> Result<Json<Response<crate::history::BotHistoryResult>>, ApiError> {
    let id = crate::bot::BotId::new(raw_id).map_err(|_| ApiError::bad_query("invalid Bot ID"))?;
    let Query(query) = query.map_err(|_| ApiError::bad_query("invalid Bot history query"))?;
    let result = state
        .service
        .resource_history(&id, query)
        .await
        .map_err(bot_service_error)?;
    Ok(Json(Response::new(result)))
}

async fn bot_logs(
    State(state): State<BotRouteState>,
    Path(raw_id): Path<String>,
    query: Result<Query<BotLogQuery>, QueryRejection>,
) -> Result<Json<Response<crate::files::logs::LogReadResult>>, ApiError> {
    let id = crate::bot::BotId::new(raw_id).map_err(|_| ApiError::bad_query("invalid Bot ID"))?;
    let Query(query) = query.map_err(|_| ApiError::bad_query("invalid Bot log query"))?;
    let result = state
        .service
        .logs(&id, query)
        .await
        .map_err(bot_service_error)?;
    Ok(Json(Response::new(result)))
}

async fn bot_diagnose(
    State(state): State<BotRouteState>,
    Path(raw_id): Path<String>,
    query: Result<Query<BotResourceHistoryQuery>, QueryRejection>,
) -> Result<Json<Response<crate::bot::diagnose::BotDiagnosisResult>>, ApiError> {
    let id = crate::bot::BotId::new(raw_id).map_err(|_| ApiError::bad_query("invalid Bot ID"))?;
    let Query(query) = query.map_err(|_| ApiError::bad_query("invalid Bot diagnosis query"))?;
    let result = state
        .service
        .diagnose(&id, query)
        .await
        .map_err(bot_service_error)?;
    Ok(Json(Response::new(result)))
}

#[derive(Clone)]
struct BotEvidenceAuditState {
    history: Option<HistoryService>,
    sessions: SessionService,
    slots: Arc<Semaphore>,
    timeout: Duration,
}

/// Audit evidence reads as downloads using only the endpoint and outcome.
/// A bounded supervisor survives request cancellation long enough to persist
/// its terminal event; dropping `next.run` also cancels B05's log scan.
async fn audit_bot_evidence(
    State(state): State<BotEvidenceAuditState>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> HttpResponse {
    let Some((id, action)) = request
        .uri()
        .path()
        .strip_prefix("/api/bots/")
        .and_then(|path| path.split_once('/'))
    else {
        return next.run(request).await;
    };
    if !matches!(action, "logs" | "diagnose") || state.history.is_none() {
        return next.run(request).await;
    }
    let Ok(permit) = state.slots.clone().try_acquire_owned() else {
        return ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "bot_evidence_busy",
            "Bot evidence reads are busy; retry shortly",
        )
        .into_response();
    };
    let Some(correlation_id) = process_signal_audit_id() else {
        return bot_read_audit_error().into_response();
    };
    let id =
        crate::bot::BotId::new(id).map_or_else(|_| "invalid".into(), |id| id.as_str().to_owned());
    let event = AuditEvent {
        at_unix_ms: unix_ms(),
        correlation_id,
        operation: "download".into(),
        path: format!("/api/bots/{id}/{action}"),
        destination: None,
        outcome: "attempt".into(),
        actor: state
            .sessions
            .identity(request.headers())
            .map_or("anonymous", |identity| identity.actor)
            .into(),
    };
    let (cancel, cancelled) = oneshot::channel::<()>();
    let worker = tokio::spawn(async move {
        let _permit = permit;
        let Some(history) = state.history else {
            return bot_read_audit_error().into_response();
        };
        if persist_bot_read_event(history.clone(), event.clone())
            .await
            .is_err()
        {
            return bot_read_audit_error().into_response();
        }
        let (response, outcome, detail) = tokio::select! {
            biased;
            _ = cancelled => (None, "failure", "cancelled".to_owned()),
            result = tokio::time::timeout(state.timeout, next.run(request)) => match result {
                Ok(response) => {
                    let status = response.status();
                    let outcome = if status.is_success() { "success" } else if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS && status != StatusCode::REQUEST_TIMEOUT { "denied" } else { "failure" };
                    (Some(response), outcome, format!("http_{}", status.as_u16()))
                }
                Err(_) => (Some(ApiError::new(StatusCode::REQUEST_TIMEOUT, "bot_evidence_timeout", "Bot evidence read timed out").into_response()), "failure", "timeout".into()),
            },
        };
        let terminal = AuditEvent {
            at_unix_ms: unix_ms(),
            outcome: outcome.into(),
            destination: Some(detail),
            ..event
        };
        if persist_bot_read_event(history, terminal).await.is_err() {
            return bot_read_audit_error().into_response();
        }
        response.unwrap_or_else(|| StatusCode::REQUEST_TIMEOUT.into_response())
    });
    let result = worker
        .await
        .unwrap_or_else(|_| bot_read_audit_error().into_response());
    drop(cancel);
    result
}

async fn persist_bot_read_event(history: HistoryService, event: AuditEvent) -> Result<(), ()> {
    tokio::task::spawn_blocking(move || history.record_audit(event))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}

fn bot_read_audit_error() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "audit_unavailable",
        "Bot evidence audit could not be persisted",
    )
}

#[cfg(test)]
mod bot_evidence_tests {
    use super::*;
    use crate::history::{HistoryConfig, HistoryHandle};
    use axum::{body::Body, http::Request};
    use std::sync::atomic::AtomicBool;
    use tokio::sync::Notify;
    use tower::ServiceExt;

    struct ReadGuard(Arc<AtomicBool>);
    impl Drop for ReadGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    async fn stalled_read(
        Extension((started, dropped)): Extension<(Arc<Notify>, Arc<AtomicBool>)>,
    ) -> StatusCode {
        let _guard = ReadGuard(dropped);
        started.notify_one();
        std::future::pending().await
    }

    async fn audit_fixture(
        timeout: Duration,
    ) -> (
        tempfile::TempDir,
        HistoryHandle,
        Router,
        BotEvidenceAuditState,
        Arc<Notify>,
        Arc<AtomicBool>,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let history = HistoryHandle::start(HistoryConfig {
            path: temp.path().join("history.sqlite"),
            retention_days: 30,
        })
        .await
        .unwrap();
        let token = crate::auth::load_or_create_token(&temp.path().join("token")).unwrap();
        let state = BotEvidenceAuditState {
            history: Some(history.service.clone()),
            sessions: SessionService::new(token, "http://localhost".into(), "http://localhost"),
            slots: Arc::new(Semaphore::new(4)),
            timeout,
        };
        let started = Arc::new(Notify::new());
        let dropped = Arc::new(AtomicBool::new(false));
        let router = Router::new()
            .route("/api/bots/active/logs", get(stalled_read))
            .layer(Extension((started.clone(), dropped.clone())))
            .layer(middleware::from_fn_with_state(
                state.clone(),
                audit_bot_evidence,
            ));
        (temp, history, router, state, started, dropped)
    }

    async fn wait_for_terminal(state: &BotEvidenceAuditState, count: usize) -> AuditResult {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let result = state
                    .history
                    .as_ref()
                    .unwrap()
                    .query_audit(AuditQuery {
                        from: 0,
                        to: unix_ms() + 1000,
                        limit: 200,
                        cursor: None,
                        operation: Some("download".into()),
                        outcome: None,
                    })
                    .await
                    .unwrap();
                if result.items.len() == count && state.slots.available_permits() == 4 {
                    break result;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("terminal audit and request permits must complete after cancellation")
    }

    #[tokio::test]
    async fn bot_evidence_timeout_drops_read_and_persists_correlated_failure() {
        let (_temp, history, router, state, _started, dropped) =
            audit_fixture(Duration::from_millis(30)).await;
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/bots/active/logs?path=secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert!(dropped.load(Ordering::Acquire));
        let result = wait_for_terminal(&state, 2).await;
        assert!(result.items.iter().any(
            |item| item.outcome == "failure" && item.destination.as_deref() == Some("timeout")
        ));
        assert!(!serde_json::to_string(&result).unwrap().contains("secret"));
        history.stop().await.unwrap();
    }

    #[tokio::test]
    async fn bot_evidence_cancellation_finishes_audit_and_releases_bounded_requests() {
        let (_temp, history, router, state, started, dropped) =
            audit_fixture(Duration::from_secs(10)).await;
        let mut requests = Vec::new();
        for _ in 0..4 {
            requests.push(tokio::spawn(
                router.clone().oneshot(
                    Request::builder()
                        .uri("/api/bots/active/logs")
                        .body(Body::empty())
                        .unwrap(),
                ),
            ));
            tokio::time::timeout(Duration::from_secs(2), started.notified())
                .await
                .unwrap();
        }
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/bots/active/logs")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        for request in requests {
            request.abort();
            let _ = request.await;
        }
        let result = wait_for_terminal(&state, 8).await;
        assert!(dropped.load(Ordering::Acquire));
        assert_eq!(
            result
                .items
                .iter()
                .filter(|item| item.outcome == "failure"
                    && item.destination.as_deref() == Some("cancelled"))
                .count(),
            4
        );
        let path = _temp.path().join("history.sqlite");
        history.stop().await.unwrap();
        let connection = rusqlite::Connection::open(path).unwrap();
        let bad: i64 = connection.query_row("SELECT COUNT(*) FROM (SELECT correlation_id FROM operation_audit GROUP BY correlation_id HAVING COUNT(*) != 2 OR SUM(outcome='attempt') != 1 OR SUM(outcome='failure') != 1)", [], |row| row.get(0)).unwrap();
        assert_eq!(bad, 0);
    }
}

fn bot_service_error(error: BotServiceError) -> ApiError {
    match error {
        BotServiceError::InvalidQuery(message) => ApiError::bad_query(message),
        BotServiceError::NotFound => ApiError::new(
            StatusCode::NOT_FOUND,
            "bot_not_found",
            "Bot is not registered",
        ),
        BotServiceError::History(error) => history_query_error(error),
        BotServiceError::File(error) => ApiError::new(error.status, error.code, error.message),
        BotServiceError::Unavailable(message) => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "bot_evidence_unavailable",
            message,
        ),
    }
}

const SIGNAL_AUDIT_NONE: u8 = 0;
const SIGNAL_AUDIT_STARTED: u8 = 1;
const SIGNAL_AUDIT_TERMINAL: u8 = 2;

#[derive(Clone)]
struct SignalAuditState {
    history: Option<HistoryService>,
}

#[derive(Clone)]
struct ProcessSignalAuditContext {
    correlation_id: String,
    request_path: String,
    actor: String,
    progress: Arc<AtomicU8>,
}

#[derive(Clone)]
struct ProcessSignalState {
    control: process_control::ProcessControlService,
    history: Option<HistoryService>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessSignalRequest {
    start_time_unix_seconds: u64,
    signal: process_control::ProcessSignal,
}

#[derive(Serialize)]
struct ProcessSignalReceipt {
    pid: u32,
    start_time_unix_seconds: u64,
    signal: process_control::ProcessSignal,
    result: &'static str,
}

async fn audit_signal_rejection(
    State(state): State<SignalAuditState>,
    mut request: axum::extract::Request,
    next: middleware::Next,
) -> HttpResponse {
    let Some(pid) = process_signal_request_path(request.uri()) else {
        return next.run(request).await;
    };
    let Some(correlation_id) = process_signal_audit_id() else {
        return ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "cannot create a process signal audit id",
        )
        .into_response();
    };
    let actor = "anonymous".to_owned();
    let mut context = ProcessSignalAuditContext {
        correlation_id,
        request_path: pid.map_or_else(|| "process:invalid".into(), |pid| format!("process:{pid}")),
        actor,
        progress: Arc::new(AtomicU8::new(SIGNAL_AUDIT_NONE)),
    };
    let identity = request
        .extensions()
        .get::<crate::session::Identity>()
        .map(|identity| identity.actor.to_owned())
        .unwrap_or_else(|| "anonymous".to_owned());
    context.actor = identity;
    request.extensions_mut().insert(context.clone());
    let response = next.run(request).await;
    if (response.status().is_client_error() || response.status().is_server_error())
        && context.progress.load(Ordering::Acquire) == SIGNAL_AUDIT_NONE
    {
        let detail = format!("http_{}", response.status().as_u16());
        if record_process_signal_event(
            state.history,
            context,
            None,
            None,
            "denied",
            Some(detail),
            SIGNAL_AUDIT_TERMINAL,
        )
        .await
        .is_err()
        {
            return ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "audit_unavailable",
                "process signal rejection could not be persisted",
            )
            .into_response();
        }
    }
    response
}

fn process_signal_request_path(uri: &Uri) -> Option<Option<u32>> {
    let remainder = uri.path().strip_prefix("/api/processes/")?;
    let (pid, action) = remainder.split_once('/')?;
    (action == "signal").then(|| pid.parse::<u32>().ok().filter(|pid| *pid > 0))
}

fn process_signal_audit_id() -> Option<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

async fn record_process_signal_event(
    history: Option<HistoryService>,
    context: ProcessSignalAuditContext,
    identity: Option<ProcessIdentity>,
    signal: Option<process_control::ProcessSignal>,
    outcome: &'static str,
    detail: Option<String>,
    progress: u8,
) -> Result<(), ApiError> {
    let Some(history) = history else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "process signal audit storage is unavailable",
        ));
    };
    tokio::task::spawn_blocking(move || {
        let event = process_signal_audit_event(&context, identity, signal, outcome, detail);
        history.record_audit(event).map_err(|_| ())?;
        context.progress.store(progress, Ordering::Release);
        Ok::<(), ()>(())
    })
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "process signal audit worker failed",
        )
    })?
    .map_err(|_| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "process signal audit could not be persisted",
        )
    })
}

fn process_signal_audit_event(
    context: &ProcessSignalAuditContext,
    identity: Option<ProcessIdentity>,
    signal: Option<process_control::ProcessSignal>,
    outcome: &str,
    detail: Option<String>,
) -> AuditEvent {
    let path = identity.map_or_else(
        || context.request_path.clone(),
        |identity| {
            format!(
                "process:{}@{}",
                identity.pid, identity.start_time_unix_seconds
            )
        },
    );
    let destination = match (signal, detail) {
        (Some(signal), Some(detail)) => Some(format!("{}:{detail}", signal.as_str())),
        (Some(signal), None) => Some(signal.as_str().to_owned()),
        (None, detail) => detail,
    };
    AuditEvent {
        at_unix_ms: unix_ms(),
        correlation_id: context.correlation_id.clone(),
        operation: "process_signal".into(),
        path,
        destination,
        outcome: outcome.into(),
        actor: context.actor.clone(),
    }
}

async fn process_signal(
    State(state): State<ProcessSignalState>,
    Extension(mut context): Extension<ProcessSignalAuditContext>,
    Extension(identity): Extension<crate::session::Identity>,
    Path(pid): Path<String>,
    body: Result<Json<ProcessSignalRequest>, JsonRejection>,
) -> Result<Json<Response<ProcessSignalReceipt>>, ApiError> {
    context.actor = identity.actor.to_owned();
    let pid: u32 = pid
        .parse()
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| ApiError::bad_query("pid must be a positive 32-bit integer"))?;
    let Json(body) = body.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_signal_request",
            "request must contain a supported signal and start_time_unix_seconds",
        )
    })?;
    if body.start_time_unix_seconds == 0 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_signal_request",
            "start_time_unix_seconds must be greater than zero",
        ));
    }
    let identity = ProcessIdentity {
        pid,
        start_time_unix_seconds: body.start_time_unix_seconds,
    };
    let history = state.history.clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "process signal audit storage is unavailable",
        )
    })?;
    record_process_signal_event(
        Some(history.clone()),
        context.clone(),
        Some(identity),
        Some(body.signal),
        "attempt",
        None,
        SIGNAL_AUDIT_STARTED,
    )
    .await?;

    let control = state.control;
    let authorized_context = context.clone();
    let authorized_history = history.clone();
    let signal = body.signal;
    let result = tokio::task::spawn_blocking(move || {
        let mut on_authorized = || {
            let event = process_signal_audit_event(
                &authorized_context,
                Some(identity),
                Some(signal),
                "allowed",
                None,
            );
            authorized_history
                .record_audit(event)
                .map_err(|_| process_control::ProcessControlError::AuditUnavailable)?;
            authorized_context
                .progress
                .store(SIGNAL_AUDIT_STARTED, Ordering::Release);
            Ok(())
        };
        control.send(identity, signal, &mut on_authorized)
    })
    .await
    .unwrap_or_else(|_| {
        Err(process_control::ProcessControlError::Failed(
            "process signal worker failed".into(),
        ))
    });

    match result {
        Ok(()) => {
            if record_process_signal_event(
                Some(history),
                context,
                Some(identity),
                Some(signal),
                "success",
                None,
                SIGNAL_AUDIT_TERMINAL,
            )
            .await
            .is_err()
            {
                return Err(ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "process_signal_result_unknown",
                    "the signal may have been sent, but its final audit record could not be persisted",
                ));
            }
            Ok(Json(Response::new(ProcessSignalReceipt {
                pid,
                start_time_unix_seconds: identity.start_time_unix_seconds,
                signal,
                result: "sent",
            })))
        }
        Err(error) => {
            if error == process_control::ProcessControlError::AuditUnavailable {
                return Err(ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "audit_unavailable",
                    "allowed process signal could not be audited; no signal was sent",
                ));
            }
            let outcome = match &error {
                process_control::ProcessControlError::Failed(_) => "failure",
                _ => "denied",
            };
            let detail = Some(process_control_error_code(&error).to_owned());
            record_process_signal_event(
                Some(history),
                context,
                Some(identity),
                Some(signal),
                outcome,
                detail,
                SIGNAL_AUDIT_TERMINAL,
            )
            .await?;
            Err(process_control_api_error(error))
        }
    }
}

fn process_control_error_code(error: &process_control::ProcessControlError) -> &'static str {
    use process_control::ProcessControlError as Error;
    match error {
        Error::InvalidIdentity => "invalid_identity",
        Error::ProcessNotFound => "process_not_found",
        Error::ProcessExited => "process_exited",
        Error::IdentityChanged => "identity_changed",
        Error::IdentityUnavailable => "identity_unavailable",
        Error::PermissionDenied => "permission_denied",
        Error::Unsupported => "unsupported",
        Error::AuditUnavailable => "audit_unavailable",
        Error::Failed(_) => "signal_failed",
    }
}

fn process_control_api_error(error: process_control::ProcessControlError) -> ApiError {
    use process_control::ProcessControlError as Error;
    match error {
        Error::InvalidIdentity => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_signal_request",
            "process identity must include a positive PID and start time",
        ),
        Error::ProcessNotFound => ApiError::new(
            StatusCode::NOT_FOUND,
            "process_not_found",
            "process is no longer available",
        ),
        Error::ProcessExited => ApiError::new(
            StatusCode::CONFLICT,
            "process_exited",
            "process exited before the signal was sent",
        ),
        Error::IdentityChanged => ApiError::new(
            StatusCode::CONFLICT,
            "process_identity_changed",
            "PID now belongs to a different process instance",
        ),
        Error::IdentityUnavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "process_identity_unavailable",
            "the service cannot safely re-read this process identity; no signal was sent",
        ),
        Error::PermissionDenied => ApiError::new(
            StatusCode::FORBIDDEN,
            "process_permission_denied",
            "the service lacks permission to signal this process",
        ),
        Error::Unsupported => ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "process_signal_unsupported",
            "safe process signaling is unsupported on this platform or kernel",
        ),
        Error::AuditUnavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "process signal audit storage is unavailable",
        ),
        Error::Failed(message) => ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "process_signal_failed",
            message,
        ),
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum HistoryPayload {
    System(HistoryResult),
    Process(ProcessHistoryResult),
}

async fn history_query(
    State(history): State<Option<HistoryService>>,
    query: Result<Query<HistoryRequest>, QueryRejection>,
) -> Result<Json<Response<HistoryPayload>>, ApiError> {
    let Query(query) = query.map_err(|_| {
        ApiError::bad_query(
            "invalid history query; from and to use Unix milliseconds, object and resolution must be supported values",
        )
    })?;
    query
        .validate(unix_ms(), None)
        .map_err(ApiError::bad_query)?;
    let history = history.ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "history_unavailable",
            "history storage is unavailable",
        )
    })?;
    query
        .validate(unix_ms(), Some(history.retention_days()))
        .map_err(ApiError::bad_query)?;
    let result = match query.object {
        HistoryObject::Process => HistoryPayload::Process(
            history
                .query_processes(query.process_query())
                .await
                .map_err(history_query_error)?,
        ),
        object => {
            let mut result = history
                .query_with_resolution(query.system_query(), query.resolution.milliseconds())
                .await
                .map_err(history_query_error)?;
            result.object = object;
            match object {
                HistoryObject::System => {}
                HistoryObject::Network => {
                    for point in &mut result.points {
                        point.disks.clear();
                        if let Some(device_id) = &query.device_id {
                            point.networks.retain(|network| network.id == *device_id);
                        }
                    }
                }
                HistoryObject::Disk => {
                    for point in &mut result.points {
                        point.networks.clear();
                        if let Some(device_id) = &query.device_id {
                            point.disks.retain(|disk| disk.id == *device_id);
                        }
                    }
                }
                HistoryObject::Process => unreachable!("process result handled above"),
            }
            HistoryPayload::System(result)
        }
    };
    Ok(Json(Response::new(result)))
}

async fn audit_query(
    State(history): State<Option<HistoryService>>,
    query: Result<Query<AuditQuery>, QueryRejection>,
) -> Result<Json<Response<AuditResult>>, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::bad_query("invalid audit query"))?;
    query.validate(unix_ms()).map_err(ApiError::bad_query)?;
    let history = history.ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "audit storage is unavailable",
        )
    })?;
    let result = history
        .query_audit(query)
        .await
        .map_err(audit_query_error)?;
    Ok(Json(Response::new(result)))
}

fn history_query_error(error: HistoryError) -> ApiError {
    match error {
        HistoryError::Busy => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "history_busy",
            "history storage is busy; retry shortly",
        ),
        HistoryError::Unavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "history_unavailable",
            "history storage is unavailable; check service logs",
        ),
    }
}

fn audit_query_error(error: HistoryError) -> ApiError {
    match error {
        HistoryError::Busy => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "audit_busy",
            "audit storage is busy; retry shortly",
        ),
        HistoryError::Unavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "audit storage is unavailable; check service logs",
        ),
    }
}

impl AppState {
    pub(crate) fn snapshot(&self) -> Result<Arc<Snapshot>, ApiError> {
        let snapshot = self.snapshots.borrow().clone().ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "warming_up",
                "collector is starting",
            )
        })?;
        if snapshot.collected_at.elapsed() > self.stale_after
            || self.snapshots.has_changed().is_err()
        {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "collector_unavailable",
                "collector snapshot is stale or the collector has stopped",
            ));
        }
        Ok(snapshot)
    }
}

async fn roots_list(
    State(state): State<AppState>,
) -> Result<Json<Response<Vec<crate::roots_registry::RootInfo>>>, ApiError> {
    // Roots are configuration, not collector state; list them even while the
    // collector is warming up or unavailable.
    let roots = state
        .roots
        .as_ref()
        .map(|registry| registry.list())
        .unwrap_or_default();
    Ok(Json(Response::new(roots)))
}

async fn health(State(state): State<AppState>) -> HttpResponse {
    let snapshot = state.snapshot();
    let ready = snapshot.as_ref().is_ok_and(|snapshot| {
        snapshot.system.cpu_percent.is_some() && snapshot.system.memory_total_bytes.is_some()
    });
    let sample = snapshot
        .as_ref()
        .ok()
        .map(|snapshot| snapshot.system.sampled_at_unix_ms);
    let status = if ready {
        "ready"
    } else if snapshot.as_ref().is_ok_and(|snapshot| {
        snapshot.system.cpu_count == 0 || snapshot.system.memory_total_bytes.is_none()
    }) || snapshot
        .as_ref()
        .err()
        .is_some_and(|error| error.code == "collector_unavailable")
    {
        "unavailable"
    } else {
        "warming_up"
    };
    (
        if ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        Json(Response::new(Health {
            status: status.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            sampled_at_unix_ms: sample,
            sample_age_ms: sample.map(|time| unix_ms().saturating_sub(time)),
        })),
    )
        .into_response()
}

async fn current(State(state): State<AppState>) -> Result<Json<Response<SystemMetrics>>, ApiError> {
    Ok(Json(Response::new(state.snapshot()?.system.clone())))
}

async fn processes(
    State(state): State<AppState>,
    query: Result<Query<ProcessQuery>, QueryRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::bad_query("invalid process query"))?;
    query.validate().map_err(ApiError::bad_query)?;
    let snapshot = state.snapshot()?;
    Ok(Json(Response::new(service::process_list(
        &snapshot, &query,
    ))))
}

async fn process(
    State(state): State<AppState>,
    Path(pid): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let pid: u32 = pid
        .parse()
        .map_err(|_| ApiError::bad_query("pid must be a positive 32-bit integer"))?;
    if pid == 0 {
        return Err(ApiError::bad_query("pid must be greater than zero"));
    }
    let snapshot = state.snapshot()?;
    let detail = service::process_detail(&snapshot, pid).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "process_not_found",
            "process is not in the cached sample",
        )
    })?;
    Ok(Json(Response::new(detail)))
}

async fn update_check() -> Result<Json<Response<UpdateStatus>>, ApiError> {
    tokio::task::spawn_blocking(|| {
        let output = std::process::Command::new("npm")
            .args(["view", "@chufa/bot-vm-ops", "version", "--json"])
            .output()
            .map_err(|e| {
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "update_check_failed",
                    format!("cannot run npm: {e}"),
                )
            })?;
        if !output.status.success() {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "update_check_failed",
                format!("npm view failed: {}", String::from_utf8_lossy(&output.stderr)),
            ));
        }
        let latest: String = serde_json::from_slice(&output.stdout).map_err(|e| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "update_check_failed",
                format!("invalid npm response: {e}"),
            )
        })?;
        let current = env!("CARGO_PKG_VERSION").to_owned();
        let available = latest != current;
        let instructions = if available {
            format!(
                "当前 bot-vm-ops 版本 {current}，最新版本 {latest}。\n\n请执行以下命令升级：\n\n  bot-vm-ops update\n\n升级完成后请重启服务以运行新版本。"
            )
        } else {
            format!("当前 bot-vm-ops 版本 {current}，已是最新版本。")
        };
        Ok(Json(Response::new(UpdateStatus {
            current_version: current,
            latest_version: latest,
            update_available: available,
            instructions,
        })))
    })
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "update_check_failed",
            "update check worker failed",
        )
    })?
}

async fn method_not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "unsupported HTTP method",
    )
}

pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    fn bad_query(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_query", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> HttpResponse {
        (
            self.status,
            Json(ErrorResponse::new(self.code, self.message)),
        )
            .into_response()
    }
}
