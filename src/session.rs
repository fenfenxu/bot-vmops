use crate::{
    audit::AuditEvent,
    auth::Token,
    config::StreamLimitConfig,
    history::HistoryService,
    model::{ErrorResponse, Response, unix_ms},
};
use axum::{
    Json, Router,
    extract::{ConnectInfo, FromRequestParts, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response as HttpResponse},
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError, watch};

const COOKIE: &str = "bot_vm_ops_session";
const TTL: Duration = Duration::from_secs(8 * 3600);
const MAX_SESSIONS: usize = 64;
/// Failed logins allowed per client inside [`LOGIN_WINDOW`] before a lockout.
const LOGIN_MAX_FAILURES: u32 = 5;
const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);
const LOGIN_LOCKOUT: Duration = Duration::from_secs(15 * 60);
/// Memory bound for the in-process per-client failure map.
const MAX_LOGIN_CLIENTS: usize = 4096;

struct Session {
    csrf: String,
    expires: Instant,
}

struct LoginEntry {
    window_start: Instant,
    failures: u32,
    locked_until: Option<Instant>,
}

struct LoginLimiter {
    entries: HashMap<String, LoginEntry>,
    max_failures: u32,
    window: Duration,
    lockout: Duration,
}

impl Default for LoginLimiter {
    fn default() -> Self {
        Self::with_policy(LOGIN_MAX_FAILURES, LOGIN_WINDOW, LOGIN_LOCKOUT)
    }
}

impl LoginLimiter {
    fn with_policy(max_failures: u32, window: Duration, lockout: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            max_failures: max_failures.max(1),
            window,
            lockout,
        }
    }

    fn prune(&mut self, now: Instant) {
        let window = self.window;
        self.entries.retain(|_, entry| {
            now.saturating_duration_since(entry.window_start) < window
                || entry.locked_until.is_some_and(|until| until > now)
        });
    }

    fn locked_for(&mut self, key: &str, now: Instant) -> Option<Duration> {
        self.prune(now);
        let entry = self.entries.get_mut(key)?;
        if let Some(until) = entry.locked_until {
            if until > now {
                return Some(until.saturating_duration_since(now));
            }
            entry.locked_until = None;
            entry.window_start = now;
            entry.failures = 0;
        }
        None
    }

    fn record_failure(&mut self, key: &str, now: Instant) -> Option<Duration> {
        self.prune(now);
        if self.entries.len() >= MAX_LOGIN_CLIENTS
            && !self.entries.contains_key(key)
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.window_start)
                .map(|(key, _)| key.clone())
        {
            self.entries.remove(&oldest);
        }
        let entry = self.entries.entry(key.to_owned()).or_insert(LoginEntry {
            window_start: now,
            failures: 0,
            locked_until: None,
        });
        if now.saturating_duration_since(entry.window_start) >= self.window
            || entry.locked_until.is_some_and(|until| until <= now)
        {
            entry.window_start = now;
            entry.failures = 0;
            entry.locked_until = None;
        }
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures >= self.max_failures {
            entry.locked_until = Some(now + self.lockout);
            return Some(self.lockout);
        }
        None
    }

    fn clear(&mut self, key: &str) {
        self.entries.remove(key);
    }
}

#[derive(Clone)]
pub struct SessionService {
    token: Token,
    origin: String,
    hosts: Arc<Vec<String>>,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    login: Arc<Mutex<LoginLimiter>>,
    streams: Arc<Semaphore>,
    max_stream_connections: usize,
    audit: Option<HistoryService>,
    trusted_proxies: Arc<Vec<IpAddr>>,
    pub revocations: watch::Sender<u64>,
}

#[derive(Clone)]
pub struct Identity {
    pub session_id: Option<String>,
    pub actor: &'static str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginRequest {
    token: String,
}

#[derive(Serialize)]
struct SessionData {
    authenticated: bool,
    csrf_token: String,
    expires_in_seconds: u64,
}

impl SessionService {
    pub fn new(token: Token, origin: String, listener_origin: &str) -> Self {
        Self::with_stream_limit(token, origin, listener_origin, StreamLimitConfig::default())
    }

    pub fn with_stream_limit(
        token: Token,
        origin: String,
        listener_origin: &str,
        stream_limit: StreamLimitConfig,
    ) -> Self {
        let authority = |url: &str| {
            url.split_once("://")
                .map_or(url, |(_, value)| value)
                .to_owned()
        };
        let (revocations, _) = watch::channel(0);
        Self {
            token,
            hosts: Arc::new(vec![authority(&origin), authority(listener_origin)]),
            origin,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            login: Arc::new(Mutex::new(LoginLimiter::default())),
            streams: Arc::new(Semaphore::new(stream_limit.max_connections())),
            max_stream_connections: stream_limit.max_connections(),
            audit: None,
            trusted_proxies: Arc::new(Vec::new()),
            revocations,
        }
    }

    pub fn with_trusted_proxies(mut self, proxies: Vec<IpAddr>) -> Self {
        self.trusted_proxies = Arc::new(proxies);
        self
    }

    /// Attach the bounded audit store. Login succeeds even if audit storage is
    /// unavailable; the failure is reported to stderr instead of locking the
    /// operator out.
    pub fn with_audit(mut self, audit: Option<HistoryService>) -> Self {
        self.audit = audit;
        self
    }

    fn login_locked(&self, key: &str) -> Option<Duration> {
        self.login.lock().ok()?.locked_for(key, Instant::now())
    }

    fn record_login_failure(&self, key: &str) -> Option<Duration> {
        self.login.lock().ok()?.record_failure(key, Instant::now())
    }

    fn clear_login_failures(&self, key: &str) {
        if let Ok(mut limiter) = self.login.lock() {
            limiter.clear(key);
        }
    }

    pub fn max_stream_connections(&self) -> usize {
        self.max_stream_connections
    }

    /// Try to admit one streaming connection against the configured limit.
    /// The returned permit releases the slot when it is dropped.
    pub fn acquire_stream(&self) -> Result<OwnedSemaphorePermit, TryAcquireError> {
        self.streams.clone().try_acquire_owned()
    }

    pub fn origin_allowed(&self, headers: &HeaderMap) -> bool {
        headers.get_all(header::ORIGIN).iter().count() == 1
            && headers
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                == Some(self.origin.as_str())
    }

    pub fn session_active(&self, id: &str) -> bool {
        self.sessions.lock().is_ok_and(|sessions| {
            sessions
                .get(id)
                .is_some_and(|session| session.expires > Instant::now())
        })
    }

    pub fn identity(&self, headers: &HeaderMap) -> Option<Identity> {
        if let Some(value) = headers.get(header::AUTHORIZATION) {
            return value
                .to_str()
                .ok()?
                .strip_prefix("Bearer ")
                .filter(|value| self.token.accepts(value))
                .map(|_| Identity {
                    session_id: None,
                    actor: "cli",
                });
        }
        let id = cookie_id(headers)?;
        self.session_active(id).then(|| Identity {
            session_id: Some(id.into()),
            actor: "web",
        })
    }

    fn mutation_allowed(&self, identity: &Identity, headers: &HeaderMap) -> bool {
        let Some(id) = &identity.session_id else {
            return true;
        };
        if !self.origin_allowed(headers) || headers.get_all("x-csrf-token").iter().count() != 1 {
            return false;
        }
        let candidate = headers
            .get("x-csrf-token")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        self.sessions.lock().is_ok_and(|sessions| {
            sessions.get(id).is_some_and(|s| {
                s.expires > Instant::now()
                    && bool::from(s.csrf.as_bytes().ct_eq(candidate.as_bytes()))
            })
        })
    }

    fn cookie(&self, id: &str, max_age: u64) -> HeaderValue {
        let secure = if self.origin.starts_with("https://") {
            "; Secure"
        } else {
            ""
        };
        HeaderValue::from_str(&format!(
            "{COOKIE}={id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{secure}"
        ))
        .expect("hexadecimal session cookie")
    }
}

pub fn routes(service: SessionService) -> Router {
    Router::new()
        .route("/api/session", get(get_session).post(login).delete(logout))
        .layer(axum::extract::DefaultBodyLimit::max(4096))
        .with_state(service)
}

fn cookie_id(headers: &HeaderMap) -> Option<&str> {
    let mut matches = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|value| value.trim().split_once('='))
        .filter(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value);
    let value = matches.next()?;
    (matches.next().is_none()
        && value.len() == 64
        && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then_some(value)
}

fn random_secret() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn error(status: StatusCode, code: &str, message: &str) -> HttpResponse {
    (status, Json(ErrorResponse::new(code, message))).into_response()
}

/// Client identity for the login limiter. `CF-Connecting-IP` is trusted only
/// when the TCP peer is loopback or a configured trusted proxy. Direct
/// clients cannot pick their own bucket by spoofing the header. Without a
/// trusted forwarded address, loopback / missing peers share the `local`
/// bucket used by local and SSH access.
fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>, trusted_proxies: &[IpAddr]) -> String {
    let peer_ip = peer.map(|addr| addr.ip());
    let trust_forwarded = match peer_ip {
        Some(ip) => ip.is_loopback() || trusted_proxies.contains(&ip),
        None => false,
    };
    if trust_forwarded {
        let values: Vec<_> = headers.get_all("cf-connecting-ip").iter().collect();
        if values.len() == 1
            && let Some(value) = values[0].to_str().ok()
            && let Ok(ip) = value.trim().parse::<IpAddr>()
        {
            return ip.to_string();
        }
        return "local".to_owned();
    }
    peer_ip
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "local".to_owned())
}

/// Actor shown in the audit table. The column is capped at 32 bytes, so long
/// IPv6 addresses are represented by a stable hash; the full address remains
/// in the event path for API/CLI consumers.
fn audit_actor(ip: &str) -> String {
    let candidate = format!("web@{ip}");
    if candidate.len() <= 32 {
        return candidate;
    }
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    ip.hash(&mut hasher);
    format!("web@v6:{:016x}", hasher.finish())
}

fn retry_after(remaining: Duration) -> HeaderValue {
    HeaderValue::from_str(&remaining.as_secs().max(1).to_string())
        .expect("retry-after is a bounded number of seconds")
}

/// Best-effort audit write. A storage failure is logged, never returned to the
/// caller: an audit outage must not block all logins.
async fn audit_login(service: &SessionService, ip: &str, outcome: &str, reason: &str) {
    let Some(history) = service.audit.clone() else {
        return;
    };
    let event = AuditEvent {
        at_unix_ms: unix_ms(),
        correlation_id: random_secret().unwrap_or_else(|_| format!("login-{}", unix_ms())),
        operation: "login".to_owned(),
        path: format!("client={ip}"),
        destination: Some(reason.to_owned()),
        outcome: outcome.to_owned(),
        actor: audit_actor(ip),
    };
    match tokio::task::spawn_blocking(move || history.record_audit(event)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("login audit failed: {error}"),
        Err(error) => eprintln!("login audit worker failed: {error}"),
    }
}

struct MaybePeer(Option<SocketAddr>);

impl<S> FromRequestParts<S> for MaybePeer
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| *addr),
        ))
    }
}

async fn login(
    State(service): State<SessionService>,
    MaybePeer(peer): MaybePeer,
    headers: HeaderMap,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> HttpResponse {
    if !service.origin_allowed(&headers) {
        return error(
            StatusCode::FORBIDDEN,
            "invalid_origin",
            "browser origin is not allowed",
        );
    }
    let ip = client_ip(&headers, peer, service.trusted_proxies.as_slice());
    if let Some(remaining) = service.login_locked(&ip) {
        audit_login(&service, &ip, "denied", "rate_limited").await;
        let mut response = error(
            StatusCode::TOO_MANY_REQUESTS,
            "login_rate_limited",
            "too many failed login attempts; retry later",
        );
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, retry_after(remaining));
        return response;
    }
    let Json(login) = match body {
        Ok(body) => body,
        Err(rejection) => {
            audit_login(&service, &ip, "failure", "invalid_request").await;
            return error(
                rejection.status(),
                "invalid_request",
                "invalid login request",
            );
        }
    };
    if !service.token.accepts(&login.token) {
        let locked = service.record_login_failure(&ip);
        audit_login(&service, &ip, "failure", "invalid_token").await;
        let response = if let Some(remaining) = locked {
            let mut response = error(
                StatusCode::TOO_MANY_REQUESTS,
                "login_rate_limited",
                "too many failed login attempts; retry later",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, retry_after(remaining));
            response
        } else {
            error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "invalid local token",
            )
        };
        return response;
    }
    let (id, csrf) = match (random_secret(), random_secret()) {
        (Ok(id), Ok(csrf)) => (id, csrf),
        _ => {
            audit_login(&service, &ip, "failure", "random_unavailable").await;
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session_unavailable",
                "cannot create browser session",
            );
        }
    };
    let session_state = match service.sessions.lock() {
        Ok(mut sessions) => {
            sessions.retain(|_, session| session.expires > Instant::now());
            if let Some(old) = cookie_id(&headers) {
                sessions.remove(old);
            }
            if sessions.len() >= MAX_SESSIONS {
                Some(true)
            } else {
                sessions.insert(
                    id.clone(),
                    Session {
                        csrf: csrf.clone(),
                        expires: Instant::now() + TTL,
                    },
                );
                Some(false)
            }
        }
        Err(_) => None,
    };
    match session_state {
        None => {
            audit_login(&service, &ip, "failure", "session_unavailable").await;
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "session_unavailable",
                "session store unavailable",
            );
        }
        Some(true) => {
            audit_login(&service, &ip, "denied", "session_limit").await;
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "session_limit",
                "browser session limit reached",
            );
        }
        Some(false) => {}
    }
    service.clear_login_failures(&ip);
    audit_login(&service, &ip, "success", "session_created").await;
    service
        .revocations
        .send_modify(|version| *version = version.wrapping_add(1));
    (
        [(header::SET_COOKIE, service.cookie(&id, TTL.as_secs()))],
        Json(Response::new(SessionData {
            authenticated: true,
            csrf_token: csrf,
            expires_in_seconds: TTL.as_secs(),
        })),
    )
        .into_response()
}

async fn get_session(State(service): State<SessionService>, headers: HeaderMap) -> HttpResponse {
    let Some(id) = cookie_id(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthorized", "login required");
    };
    let Ok(sessions) = service.sessions.lock() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "session_unavailable",
            "session store unavailable",
        );
    };
    let Some(session) = sessions
        .get(id)
        .filter(|session| session.expires > Instant::now())
    else {
        return error(StatusCode::UNAUTHORIZED, "unauthorized", "session expired");
    };
    Json(Response::new(SessionData {
        authenticated: true,
        csrf_token: session.csrf.clone(),
        expires_in_seconds: session
            .expires
            .saturating_duration_since(Instant::now())
            .as_secs(),
    }))
    .into_response()
}

async fn logout(State(service): State<SessionService>, headers: HeaderMap) -> HttpResponse {
    if !service.origin_allowed(&headers) {
        return error(
            StatusCode::FORBIDDEN,
            "invalid_origin",
            "browser origin is not allowed",
        );
    }
    let Some(id) = cookie_id(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthorized", "login required");
    };
    let candidate = headers
        .get("x-csrf-token")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let Ok(mut sessions) = service.sessions.lock() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "session_unavailable",
            "session store unavailable",
        );
    };
    let valid = sessions.get(id).is_some_and(|session| {
        session.expires > Instant::now()
            && bool::from(session.csrf.as_bytes().ct_eq(candidate.as_bytes()))
    });
    if !valid {
        return error(
            StatusCode::FORBIDDEN,
            "invalid_csrf",
            "valid session and CSRF token required",
        );
    }
    sessions.remove(id);
    service
        .revocations
        .send_modify(|version| *version = version.wrapping_add(1));
    (
        [(header::SET_COOKIE, service.cookie("", 0))],
        Json(Response::new(serde_json::json!({"authenticated": false}))),
    )
        .into_response()
}

/// One Host header, and its value is on the listener / web-origin allowlist.
/// A missing Host is not allowed here. `host_rejected` still permits a
/// missing Host for ordinary in-process requests; document navigations call
/// this so they cannot skip the cross-site and Origin checks without it.
fn host_allowed(service: &SessionService, headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::HOST).iter();
    match (values.next(), values.next()) {
        (Some(host), None) => service
            .hosts
            .iter()
            .any(|value| host.to_str().ok() == Some(value.as_str())),
        _ => false,
    }
}

/// Duplicate Host, or one Host that is not on the allowlist.
/// A missing Host stays permitted, matching the previous guard.
fn host_rejected(service: &SessionService, headers: &HeaderMap) -> bool {
    let count = headers.get_all(header::HOST).iter().count();
    count > 1 || (count == 1 && !host_allowed(service, headers))
}

#[derive(Clone, Copy)]
enum FetchMetadata<'a> {
    Absent,
    Single(&'a str),
    Rejected,
}

fn fetch_metadata<'a>(headers: &'a HeaderMap, name: &'static str) -> FetchMetadata<'a> {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (None, _) => FetchMetadata::Absent,
        (Some(value), None) => match value.to_str() {
            Ok(text) => FetchMetadata::Single(text),
            Err(_) => FetchMetadata::Rejected,
        },
        _ => FetchMetadata::Rejected,
    }
}

/// Top-level document load: address bar, link click, or the redirect back
/// from a login broker such as Cloudflare Access.
///
/// `Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document` may each be
/// absent (older browsers). Any other value — `cors`, `websocket`,
/// `empty`, `iframe`, and the rest — is a subresource or fetch/XHR and is
/// not a navigation. When both headers are absent, only the console HTML
/// routes qualify. `/api/*` clients also omit Fetch Metadata, and a foreign
/// Origin on those routes must stay rejected. Preview and review keep their
/// own exceptions in [`browser_guard`].
fn top_level_document_navigation(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return false;
    }
    let mode = fetch_metadata(headers, "sec-fetch-mode");
    let dest = fetch_metadata(headers, "sec-fetch-dest");
    let mode_ok = matches!(
        mode,
        FetchMetadata::Absent | FetchMetadata::Single("navigate")
    );
    let dest_ok = matches!(
        dest,
        FetchMetadata::Absent | FetchMetadata::Single("document")
    );
    if !mode_ok || !dest_ok {
        return false;
    }
    if matches!(mode, FetchMetadata::Absent) && matches!(dest, FetchMetadata::Absent) {
        return console_document(path);
    }
    true
}

/// HTML shell routes served by `web::asset`. Keep this list aligned with it.
fn console_document(path: &str) -> bool {
    matches!(
        path,
        "/" | "/processes" | "/files" | "/history" | "/bots" | "/review-packs"
    )
}

pub async fn browser_guard(
    State(service): State<SessionService>,
    request: axum::extract::Request,
    next: Next,
) -> HttpResponse {
    let headers = request.headers();
    let runtime_preview = request.uri().path().starts_with("/__preview/")
        && matches!(
            *request.method(),
            Method::GET | Method::HEAD | Method::OPTIONS
        );
    // Shared review links are opened from other sites. The capability token is
    // the credential; a foreign Origin is still rejected below.
    let public_review = request.uri().path().starts_with("/review/packs/")
        && matches!(*request.method(), Method::GET | Method::HEAD);
    // Cloudflare Access and ordinary cross-site links arrive as a top-level
    // document GET. That navigation does not use Origin for CSRF. The Host
    // allowlist still applies, and the exemption requires one allowlisted
    // Host so a missing Host cannot turn the exemption on.
    let document_navigation = host_allowed(&service, headers)
        && top_level_document_navigation(request.method(), request.uri().path(), headers);
    let origin_invalid = if runtime_preview {
        headers.contains_key(header::ORIGIN)
            && headers
                .get(header::ORIGIN)
                .is_none_or(|value| value != "null")
    } else if document_navigation && !public_review {
        headers.get_all(header::ORIGIN).iter().count() > 1
    } else {
        headers.contains_key(header::ORIGIN) && !service.origin_allowed(headers)
    };
    if host_rejected(&service, headers)
        || origin_invalid
        || headers.get("sec-fetch-site").is_some_and(|value| {
            value == "cross-site" && !runtime_preview && !public_review && !document_navigation
        })
    {
        return error(
            StatusCode::FORBIDDEN,
            "invalid_origin",
            "request host or origin is not allowed",
        );
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if !headers.contains_key("content-security-policy") {
        headers.insert("content-security-policy", HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"));
    }
    response
}

pub async fn authenticate(
    State(service): State<SessionService>,
    mut request: axum::extract::Request,
    next: Next,
) -> HttpResponse {
    let Some(identity) = service.identity(request.headers()) else {
        let mut response = error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "a valid bearer token or browser session is required",
        );
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return response;
    };
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    ) && !service.mutation_allowed(&identity, request.headers())
    {
        return error(
            StatusCode::FORBIDDEN,
            "invalid_csrf",
            "valid Origin and CSRF token required",
        );
    }
    request.extensions_mut().insert(identity);
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_logins_lock_the_client_then_expire() {
        let mut limiter =
            LoginLimiter::with_policy(3, Duration::from_secs(60), Duration::from_secs(30));
        let now = Instant::now();
        assert_eq!(limiter.locked_for("ip", now), None);
        assert_eq!(limiter.record_failure("ip", now), None);
        assert_eq!(limiter.record_failure("ip", now), None);
        assert!(limiter.record_failure("ip", now).is_some());
        assert!(limiter.locked_for("ip", now).is_some());
        assert!(
            limiter
                .locked_for("ip", now + Duration::from_secs(31))
                .is_none()
        );
    }

    #[test]
    fn successful_login_clears_failures_and_buckets_are_bounded() {
        let mut limiter =
            LoginLimiter::with_policy(5, Duration::from_secs(60), Duration::from_secs(60));
        let now = Instant::now();
        limiter.record_failure("a", now);
        limiter.record_failure("a", now);
        limiter.clear("a");
        assert!(limiter.entries.is_empty());
        for index in 0..(MAX_LOGIN_CLIENTS + 10) {
            limiter.record_failure(&format!("ip-{index}"), now);
        }
        assert!(limiter.entries.len() <= MAX_LOGIN_CLIENTS);
    }

    #[test]
    fn client_ip_trusts_only_a_single_cloudflare_header() {
        let loopback = "127.0.0.1:9".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(client_ip(&headers, Some(loopback), &[]), "local");
        headers.insert("cf-connecting-ip", "203.0.113.7".parse().unwrap());
        assert_eq!(client_ip(&headers, Some(loopback), &[]), "203.0.113.7");
        headers.append("cf-connecting-ip", "203.0.113.8".parse().unwrap());
        assert_eq!(client_ip(&headers, Some(loopback), &[]), "local");
        let mut invalid = HeaderMap::new();
        invalid.insert("cf-connecting-ip", "not-an-ip".parse().unwrap());
        assert_eq!(client_ip(&invalid, Some(loopback), &[]), "local");
    }

    #[test]
    fn client_ip_ignores_spoofed_cloudflare_header_from_untrusted_peer() {
        let mut headers = HeaderMap::new();
        headers.insert("cf-connecting-ip", "203.0.113.7".parse().unwrap());
        let peer = "198.51.100.20:443".parse().unwrap();
        assert_eq!(client_ip(&headers, Some(peer), &[]), "198.51.100.20");
        assert_eq!(
            client_ip(&headers, Some(peer), &["198.51.100.20".parse().unwrap()]),
            "203.0.113.7"
        );
        assert_eq!(client_ip(&headers, None, &[]), "local");
    }

    #[test]
    fn login_audit_actor_fits_the_audit_column() {
        assert_eq!(audit_actor("203.0.113.7"), "web@203.0.113.7");
        let compact = audit_actor("2001:db8:85a3::8a2e:370:7334");
        assert_eq!(compact.len(), 32);
        let long = audit_actor("2001:db8:85a3:8d3:1319:8a2e:370:7348");
        assert!(long.len() <= 32);
        assert!(long.starts_with("web@v6:"));
    }

    #[test]
    fn expired_and_duplicate_session_cookies_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let token = crate::auth::load_or_create_token(&temp.path().join("token")).unwrap();
        let service = SessionService::new(
            token,
            "http://127.0.0.1:9876".into(),
            "http://127.0.0.1:9876",
        );
        let id = "a".repeat(64);
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={id}").parse().unwrap());
        service.sessions.lock().unwrap().insert(
            id.clone(),
            Session {
                csrf: "b".repeat(64),
                expires: Instant::now() - Duration::from_secs(1),
            },
        );
        assert!(service.identity(&headers).is_none());
        service
            .sessions
            .lock()
            .unwrap()
            .get_mut(&id)
            .unwrap()
            .expires = Instant::now() + Duration::from_secs(10);
        assert!(service.identity(&headers).is_some());
        headers.append(header::COOKIE, format!("{COOKIE}={id}").parse().unwrap());
        assert!(service.identity(&headers).is_none());
    }
}
