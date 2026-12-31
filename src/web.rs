use crate::{
    api::AppState,
    model::{ErrorResponse, ProcessList, Response, SystemMetrics},
    service::{self, ProcessQuery},
    session::{Identity, SessionService},
};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response as HttpResponse},
    routing::get,
};
use include_dir::{Dir, include_dir};
use serde::Serialize;
use std::time::Duration;

static ASSETS: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/web/dist");

pub async fn asset(method: Method, uri: Uri) -> HttpResponse {
    if method != Method::GET && method != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(ErrorResponse::new(
                "method_not_allowed",
                "static resources are read-only",
            )),
        )
            .into_response();
    }
    let path = uri.path();
    let file = if matches!(
        path,
        "/" | "/processes" | "/files" | "/history" | "/bots" | "/review-packs"
    ) {
        ASSETS.get_file("index.html")
    } else if path.starts_with("/assets/") || path == "/favicon.svg" {
        ASSETS.get_file(path.trim_start_matches('/'))
    } else {
        None
    };
    let Some(file) = file else {
        return (
            StatusCode::NOT_FOUND,
            Json(ErrorResponse::new("not_found", "unknown endpoint or asset")),
        )
            .into_response();
    };
    let content_type = match file.path().extension().and_then(|value| value.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    };
    (
        [(header::CONTENT_TYPE, content_type)],
        if method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(file.contents())
        },
    )
        .into_response()
}

#[derive(Serialize)]
struct StreamData {
    system: SystemMetrics,
    processes: ProcessList,
}

pub fn stream_routes(state: AppState, sessions: SessionService) -> Router {
    Router::new()
        .route("/api/stream", get(upgrade))
        .with_state((state, sessions))
}

async fn upgrade(
    State((state, sessions)): State<(AppState, SessionService)>,
    headers: HeaderMap,
    Extension(identity): Extension<Identity>,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> HttpResponse {
    if identity.session_id.is_some() && !sessions.origin_allowed(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(ErrorResponse::new(
                "invalid_origin",
                "WebSocket origin is not allowed",
            )),
        )
            .into_response();
    }
    let Ok(ws) = ws else {
        return (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse::new(
                "invalid_upgrade",
                "a valid WebSocket handshake is required",
            )),
        )
            .into_response();
    };
    let Ok(permit) = sessions.acquire_stream() else {
        let limit = sessions.max_stream_connections();
        let connection_word = if limit == 1 {
            "connection"
        } else {
            "connections"
        };
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ErrorResponse::new(
                "stream_limit",
                format!("maximum {limit} active WebSocket {connection_word}"),
            )),
        )
            .into_response();
    };
    ws.read_buffer_size(4096)
        .write_buffer_size(4096)
        .max_write_buffer_size(262144)
        .max_message_size(4096)
        .max_frame_size(4096)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            stream(socket, state, sessions, identity).await;
        })
}

async fn send_snapshot(socket: &mut WebSocket, state: &AppState) -> bool {
    let payload = match state.snapshot() {
        Ok(snapshot) => serde_json::to_string(&Response::new(StreamData {
            system: snapshot.system.clone(),
            processes: service::process_list(
                &snapshot,
                &ProcessQuery {
                    limit: 20,
                    ..ProcessQuery::default()
                },
            ),
        })),
        Err(_) => serde_json::to_string(&ErrorResponse::new(
            "collector_unavailable",
            "waiting for a fresh sample",
        )),
    };
    let Ok(payload) = payload else {
        return false;
    };
    if payload.len() > 131072 {
        return false;
    }
    matches!(
        tokio::time::timeout(
            Duration::from_secs(2),
            socket.send(Message::Text(payload.into()))
        )
        .await,
        Ok(Ok(()))
    )
}

async fn stream(
    mut socket: WebSocket,
    state: AppState,
    sessions: SessionService,
    identity: Identity,
) {
    let mut updates = state.snapshots.clone();
    let mut revocations = sessions.revocations.subscribe();
    let mut timer = tokio::time::interval(Duration::from_secs(5));
    let active = || {
        identity
            .session_id
            .as_ref()
            .is_none_or(|id| sessions.session_active(id))
    };
    if !active() || !send_snapshot(&mut socket, &state).await {
        return;
    }
    loop {
        tokio::select! {
            changed = updates.changed() => {
                if changed.is_err() || !active() || !send_snapshot(&mut socket, &state).await { break; }
            }
            changed = revocations.changed() => { if changed.is_err() || !active() { break; } }
            _ = timer.tick() => { if !active() || state.snapshot().is_err() { break; } }
            message = socket.recv() => {
                match message { Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {}, _ => break }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.send(Message::Close(None))).await;
}
