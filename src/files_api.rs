use crate::{
    byte_range::{RangeSelection, select_range, unsatisfiable_content_range},
    files::{FileError, FileResult, FileService, TRANSFER_LIMIT},
    model::Response,
    roots_registry::RootsRegistry,
    session::Identity,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{
        Extension, Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response as HttpResponse},
    routing::{get, post},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

#[derive(Default, Deserialize)]
pub struct FileQuery {
    #[serde(default)]
    pub path: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    path: String,
    revision: String,
    content: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    path: String,
    #[serde(default)]
    destination: Option<String>,
    #[serde(default)]
    confirm: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimePreviewRequest {
    path: String,
}
#[derive(Clone)]
struct RuntimeState {
    registry: Option<RootsRegistry>,
    app_origin: String,
}

pub fn routes(registry: Option<RootsRegistry>) -> Router {
    Router::new()
        .route("/api/files", get(list))
        .route("/api/files/text", get(text).put(save))
        .route("/api/files/download", get(download))
        .route("/api/files/preview", get(preview))
        .route("/api/files/preview-runtime", post(create_runtime_preview))
        .route("/api/files/upload", post(upload))
        .route("/api/files/mkdir", post(mkdir))
        .route("/api/files/move", post(move_entry))
        .route("/api/files/delete", post(remove))
        .layer(axum::extract::DefaultBodyLimit::max(6 * 1024 * 1024))
        .layer(axum::middleware::from_fn_with_state(registry.clone(), gate))
        .with_state(registry)
}

pub fn runtime_routes(registry: Option<RootsRegistry>, app_origin: String) -> Router {
    Router::new()
        .route(
            "/__preview/{token}/{*path}",
            get(runtime_resource)
                .head(runtime_head)
                .options(runtime_options),
        )
        .with_state(RuntimeState {
            registry,
            app_origin,
        })
}

async fn create_runtime_preview(
    State(registry): State<Option<RootsRegistry>>,
    body: Result<Json<RuntimePreviewRequest>, JsonRejection>,
) -> FileResult<impl IntoResponse> {
    let request = json(body)?;
    let path = request.path.clone();
    let (files, relative, _) = resolve_service(registry, &path)?;
    let token = blocking(files, move |files| files.create_runtime_preview(&relative)).await?;
    Ok(Json(Response::new(serde_json::json!({"token": token}))))
}

async fn runtime_options(
    State(state): State<RuntimeState>,
    Path((token, _path)): Path<(String, String)>,
) -> HttpResponse {
    let mut response = StatusCode::NO_CONTENT.into_response();
    runtime_headers(
        response.headers_mut(),
        &state.app_origin,
        &token,
        "application/octet-stream",
        None,
    );
    response
}

async fn runtime_head(
    State(state): State<RuntimeState>,
    Path((token, path)): Path<(String, String)>,
) -> FileResult<HttpResponse> {
    let (files, relative, _) = resolve_service(state.registry, &path)?;
    let _permit = files.permit()?;
    let capability = token.clone();
    let (file, size, mime) =
        tokio::task::spawn_blocking(move || files.runtime_resource(&capability, &relative))
            .await
            .map_err(|_| FileError::invalid("worker failed"))??;
    drop(file);
    let mut response = StatusCode::OK.into_response();
    runtime_headers(
        response.headers_mut(),
        &state.app_origin,
        &token,
        mime,
        Some(size),
    );
    Ok(response)
}

async fn runtime_resource(
    State(state): State<RuntimeState>,
    Path((token, path)): Path<(String, String)>,
) -> FileResult<HttpResponse> {
    let (files, relative, _) = resolve_service(state.registry.clone(), &path)?;
    let permit = files.permit()?;
    let capability = token.clone();
    let (file, size, mime) =
        tokio::task::spawn_blocking(move || files.runtime_resource(&capability, &relative))
            .await
            .map_err(|_| FileError::invalid("worker failed"))??;
    let stream = ReaderStream::with_capacity(tokio::fs::File::from_std(file).take(size), 64 * 1024);
    let stream =
        futures_util::stream::unfold((stream, permit), |(mut stream, permit)| async move {
            match tokio::time::timeout(Duration::from_secs(30), stream.next()).await {
                Ok(Some(chunk)) => Some((chunk, (stream, permit))),
                _ => None,
            }
        });
    let mut response = Body::from_stream(stream).into_response();
    runtime_headers(
        response.headers_mut(),
        &state.app_origin,
        &token,
        mime,
        Some(size),
    );
    Ok(response)
}

fn runtime_headers(
    headers: &mut HeaderMap,
    app_origin: &str,
    token: &str,
    mime: &str,
    size: Option<u64>,
) {
    headers.insert(header::CONTENT_TYPE, mime.parse().unwrap());
    headers.insert("access-control-allow-origin", "null".parse().unwrap());
    headers.insert(
        "access-control-allow-methods",
        "GET, HEAD, OPTIONS".parse().unwrap(),
    );
    headers.insert(
        "access-control-allow-headers",
        "content-type".parse().unwrap(),
    );
    headers.insert("access-control-max-age", "600".parse().unwrap());
    // A preview document can be navigated to directly instead of being loaded
    // inside the sandboxed iframe. Sever any opener relationship so a
    // same-origin window opened by preview script cannot be driven from it.
    headers.insert("cross-origin-opener-policy", "same-origin".parse().unwrap());
    if let Some(size) = size {
        headers.insert(header::CONTENT_LENGTH, size.to_string().parse().unwrap());
    }
    if mime.starts_with("text/html") {
        let capability = format!("{app_origin}/__preview/{token}/");
        // `sandbox allow-scripts` applies to top-level navigation too, so the
        // preview keeps its opaque origin even when the iframe sandbox
        // attribute is absent (open-in-new-tab, shared URL).
        let policy = format!(
            "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' {capability}; style-src 'unsafe-inline' {capability}; img-src {capability} data: blob:; font-src {capability} data:; media-src {capability} blob:; connect-src {capability}; worker-src {capability} blob:; manifest-src {capability}; frame-src {capability}; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors {app_origin}"
        );
        headers.insert("content-security-policy", policy.parse().unwrap());
    } else if mime.starts_with("image/svg") {
        // SVG opened as a top-level document is script-capable; keep it inert
        // outside the preview sandbox.
        headers.insert(
            "content-security-policy",
            "default-src 'none'; sandbox".parse().unwrap(),
        );
    }
}
async fn gate(
    State(registry): State<Option<RootsRegistry>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> HttpResponse {
    let Some(registry) = registry else {
        return next.run(request).await;
    };
    // If no roots are registered, there is no file service to gate.
    if registry.list().is_empty() {
        return next.run(request).await;
    }
    // Use the first files-purpose service for the permit check; actual routing happens later.
    let permit = registry
        .list()
        .iter()
        .find(|root| root.purposes.contains(&crate::roots::RootPurpose::Files))
        .and_then(|root| registry.service(&root.id))
        .and_then(|service| service.request_permit().ok());
    let Some(_permit) = permit else {
        return FileError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "file_busy",
            "文件请求过多，请稍后重试",
        )
        .into_response();
    };
    next.run(request).await
}

/// Directory listing plus the root id that served it.
/// `path` stays relative to that root; clients prefix later requests with `root_id`.
#[derive(Serialize)]
struct ListedDirectory {
    #[serde(flatten)]
    directory: crate::files::Directory,
    root_id: String,
}

/// Resolve a path to (FileService, relative path, root id).
///
/// - Empty, or no `/`: relative path under the first files-purpose root.
/// - Contains `/` and the first segment is a registered root id: that root,
///   even when it is not browsable (so a grok-only root does not fall through).
/// - Contains `/` but the first segment is not a root id: the whole path is
///   relative to the first files-purpose root. A folder such as `review-packs`
///   is not a root id.
fn resolve_service(
    registry: Option<RootsRegistry>,
    path: &str,
) -> FileResult<(FileService, String, String)> {
    let registry = registry
        .ok_or_else(|| files_disabled("文件管理未启用：使用 serve --file-root 指定授权目录"))?;
    if registry.list().is_empty() {
        return Err(files_disabled(
            "文件管理未启用：使用 serve --file-root 指定授权目录",
        ));
    }
    if path.is_empty() || !path.contains('/') {
        let (service, root_id) = default_files_root(&registry)?;
        return Ok((service, path.to_owned(), root_id));
    }
    let (root_id, relative) = crate::roots_registry::parse_path(path).ok_or_else(|| {
        FileError::invalid("路径必须包含根目录 ID，例如：root-id/子目录/文件.txt")
    })?;
    if registry.contains(root_id) {
        let service = registry.service(root_id).ok_or_else(|| {
            FileError::new(
                StatusCode::NOT_FOUND,
                "root_not_found",
                format!("授权根目录不存在：{root_id}"),
            )
        })?;
        return Ok((service, relative.to_owned(), root_id.to_owned()));
    }
    let (service, root_id) = default_files_root(&registry)?;
    Ok((service, path.to_owned(), root_id))
}

fn files_disabled(message: &str) -> FileError {
    FileError::new(StatusCode::SERVICE_UNAVAILABLE, "files_disabled", message)
}

fn default_files_root(registry: &RootsRegistry) -> FileResult<(FileService, String)> {
    let roots = registry.list();
    let root = roots
        .iter()
        .find(|candidate| {
            candidate
                .purposes
                .contains(&crate::roots::RootPurpose::Files)
        })
        .ok_or_else(|| files_disabled("文件管理未启用：没有可用于文件管理的授权目录"))?;
    let service = registry
        .service(&root.id)
        .ok_or_else(|| files_disabled("文件管理未启用：使用 serve --file-root 指定授权目录"))?;
    Ok((service, root.id.clone()))
}

fn query(value: Result<Query<FileQuery>, QueryRejection>) -> FileResult<FileQuery> {
    value
        .map(|Query(q)| q)
        .map_err(|_| FileError::invalid("invalid file query"))
}
fn json<T>(value: Result<Json<T>, JsonRejection>) -> FileResult<T> {
    value
        .map(|Json(q)| q)
        .map_err(|e| FileError::new(e.status(), "invalid_request", "invalid file request"))
}
async fn blocking<T: Send + 'static>(
    service: FileService,
    op: impl FnOnce(&FileService) -> FileResult<T> + Send + 'static,
) -> FileResult<T> {
    let permit = service.permit()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        op(&service)
    })
    .await
    .map_err(|_| {
        FileError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "file_worker_failed",
            "文件工作线程不可用",
        )
    })?
}

async fn list(
    State(registry): State<Option<RootsRegistry>>,
    q: Result<Query<FileQuery>, QueryRejection>,
) -> FileResult<impl IntoResponse> {
    let q = query(q)?;
    let (files, relative, root_id) = resolve_service(registry, &q.path)?;
    let directory = blocking(files, move |s| s.list(&relative)).await?;
    Ok(Json(Response::new(ListedDirectory { directory, root_id })))
}
async fn text(
    State(registry): State<Option<RootsRegistry>>,
    q: Result<Query<FileQuery>, QueryRejection>,
) -> FileResult<impl IntoResponse> {
    let q = query(q)?;
    let (files, relative, _) = resolve_service(registry, &q.path)?;
    Ok(Json(Response::new(
        blocking(files, move |s| s.read(&relative)).await?,
    )))
}
async fn save(
    State(registry): State<Option<RootsRegistry>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<Edit>, JsonRejection>,
) -> FileResult<impl IntoResponse> {
    let e = json(body)?;
    let (files, relative, _) = resolve_service(registry, &e.path)?;
    let files = files.for_actor(identity.actor);
    Ok(Json(Response::new(
        blocking(files, move |s| s.save(&relative, &e.revision, &e.content)).await?,
    )))
}
async fn mkdir(
    State(registry): State<Option<RootsRegistry>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<Change>, JsonRejection>,
) -> FileResult<impl IntoResponse> {
    let e = json(body)?;
    let (files, relative, _) = resolve_service(registry, &e.path)?;
    let files = files.for_actor(identity.actor);
    blocking(files, move |s| s.mkdir(&relative)).await?;
    Ok(Json(Response::new(serde_json::json!({"success":true}))))
}
async fn move_entry(
    State(registry): State<Option<RootsRegistry>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<Change>, JsonRejection>,
) -> FileResult<impl IntoResponse> {
    let e = json(body)?;
    if !e.confirm {
        return Err(FileError::invalid("移动需要 confirm=true"));
    }
    let to = e
        .destination
        .ok_or_else(|| FileError::invalid("missing destination"))?;
    let (files, relative, _) = resolve_service(registry.clone(), &e.path)?;
    let files = files.for_actor(identity.actor);
    let (to_files, to_relative, _) = resolve_service(registry, &to)?;
    // Cross-root moves are not supported. Compare by root path, not pointer.
    if files.root_label() != to_files.root_label() {
        return Err(FileError::invalid("不支持跨根目录移动"));
    }
    blocking(files, move |s| s.move_entry(&relative, &to_relative)).await?;
    Ok(Json(Response::new(serde_json::json!({"success":true}))))
}
async fn remove(
    State(registry): State<Option<RootsRegistry>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<Change>, JsonRejection>,
) -> FileResult<impl IntoResponse> {
    let e = json(body)?;
    if !e.confirm {
        return Err(FileError::invalid("删除需要 confirm=true"));
    }
    let (files, relative, _) = resolve_service(registry, &e.path)?;
    let files = files.for_actor(identity.actor);
    blocking(files, move |s| s.remove(&relative)).await?;
    Ok(Json(Response::new(serde_json::json!({"success":true}))))
}
async fn download(
    State(registry): State<Option<RootsRegistry>>,
    Extension(identity): Extension<Identity>,
    q: Result<Query<FileQuery>, QueryRejection>,
) -> FileResult<HttpResponse> {
    let q = query(q)?;
    let (files, relative, _) = resolve_service(registry, &q.path)?;
    let files = files.for_actor(identity.actor);
    let permit = files.permit()?;
    let (file, size) = tokio::task::spawn_blocking(move || files.download(&relative))
        .await
        .map_err(|_| FileError::invalid("worker failed"))??;
    let stream = ReaderStream::with_capacity(tokio::fs::File::from_std(file).take(size), 64 * 1024);
    let stream =
        futures_util::stream::unfold((stream, permit), |(mut stream, permit)| async move {
            match tokio::time::timeout(Duration::from_secs(30), stream.next()).await {
                Ok(Some(chunk)) => Some((chunk, (stream, permit))),
                _ => None,
            }
        });
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, "attachment"),
            (header::CONTENT_LENGTH, &size.to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

async fn preview(
    State(registry): State<Option<RootsRegistry>>,
    q: Result<Query<FileQuery>, QueryRejection>,
    request_headers: HeaderMap,
) -> FileResult<HttpResponse> {
    let q = query(q)?;
    let (files, relative, _) = resolve_service(registry, &q.path)?;
    let permit = files.permit()?;
    let (file, size, mime) = tokio::task::spawn_blocking(move || files.preview(&relative))
        .await
        .map_err(|_| FileError::invalid("worker failed"))??;

    let range_header = request_headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    let partial = match select_range(range_header, size) {
        RangeSelection::Unsatisfiable => {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
            headers.insert(
                header::CONTENT_RANGE,
                unsatisfiable_content_range(size).parse().unwrap(),
            );
            return Ok((StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response());
        }
        RangeSelection::Full => None,
        RangeSelection::Partial(range) => Some(range),
    };

    let (status, start, length) = match partial {
        Some(range) => (StatusCode::PARTIAL_CONTENT, range.start, range.len()),
        None => (StatusCode::OK, 0, size),
    };
    let mut file = tokio::fs::File::from_std(file);
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let stream = ReaderStream::with_capacity(file.take(length), 64 * 1024);
    let stream =
        futures_util::stream::unfold((stream, permit), |(mut stream, permit)| async move {
            match tokio::time::timeout(Duration::from_secs(30), stream.next()).await {
                Ok(Some(chunk)) => Some((chunk, (stream, permit))),
                _ => None,
            }
        });
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, mime.parse().unwrap());
    headers.insert(header::CONTENT_DISPOSITION, "inline".parse().unwrap());
    headers.insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
    headers.insert(header::CONTENT_LENGTH, length.to_string().parse().unwrap());
    if mime == "application/pdf" {
        headers.insert(
            "content-security-policy",
            "default-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'"
                .parse()
                .unwrap(),
        );
    }
    if let Some(range) = partial {
        headers.insert(
            header::CONTENT_RANGE,
            range.content_range(size).parse().unwrap(),
        );
    }
    Ok((status, headers, Body::from_stream(stream)).into_response())
}

async fn upload(
    State(registry): State<Option<RootsRegistry>>,
    Extension(identity): Extension<Identity>,
    q: Result<Query<FileQuery>, QueryRejection>,
    headers: HeaderMap,
    body: Body,
) -> FileResult<impl IntoResponse> {
    let q = query(q)?;
    let (files, relative, _) = resolve_service(registry, &q.path)?;
    let files = files.for_actor(identity.actor);
    let _permit = files.permit()?;
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<u64>().ok())
        .is_some_and(|n| n > TRANSFER_LIMIT)
    {
        return Err(FileError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file_too_large",
            "上传上限为 64 MiB",
        ));
    }
    let mut upload = tokio::task::spawn_blocking(move || files.begin_upload(&relative))
        .await
        .map_err(|_| FileError::invalid("worker failed"))??;
    let mut file = tokio::fs::File::from_std(upload.file.take().unwrap());
    let result = tokio::time::timeout(Duration::from_secs(120), async {
        let mut stream = body.into_data_stream();
        let mut total = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| FileError::invalid("上传中断"))?;
            total += chunk.len() as u64;
            if total > TRANSFER_LIMIT {
                return Err(FileError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "file_too_large",
                    "上传上限为 64 MiB",
                ));
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        file.sync_all().await?;
        Ok::<_, FileError>(())
    })
    .await;
    drop(file);
    let outcome = match result {
        Ok(r) => r,
        Err(_) => Err(FileError::new(
            StatusCode::REQUEST_TIMEOUT,
            "upload_timeout",
            "上传超时",
        )),
    };
    tokio::task::spawn_blocking(move || {
        outcome?;
        upload.commit()
    })
    .await
    .map_err(|_| FileError::invalid("worker failed"))??;
    Ok(Json(Response::new(serde_json::json!({"success":true}))))
}

#[cfg(test)]
mod preview_tests {
    use super::runtime_headers;
    use axum::http::HeaderMap;

    #[test]
    fn preview_headers_force_sandbox_and_svg_is_inert() {
        let token = "a".repeat(64);
        let mut headers = HeaderMap::new();
        runtime_headers(
            &mut headers,
            "https://vmops.example",
            &token,
            "text/html; charset=utf-8",
            Some(10),
        );
        let policy = headers["content-security-policy"].to_str().unwrap();
        assert!(policy.starts_with("sandbox allow-scripts;"), "{policy}");
        assert_eq!(headers["cross-origin-opener-policy"], "same-origin");

        let mut svg = HeaderMap::new();
        runtime_headers(
            &mut svg,
            "https://vmops.example",
            &token,
            "image/svg+xml",
            Some(1),
        );
        assert_eq!(
            svg["content-security-policy"],
            "default-src 'none'; sandbox"
        );
    }
}

#[cfg(test)]
mod resolve_tests {
    use super::resolve_service;
    use crate::{
        files::FileService,
        roots::{RootConfig, RootMode, RootPurpose, RootsDocument},
        roots_registry::RootsRegistry,
    };
    use std::{collections::HashSet, fs, path::Path};

    struct Roots {
        startup: std::path::PathBuf,
        other: std::path::PathBuf,
        registry: RootsRegistry,
    }

    fn roots() -> (tempfile::TempDir, Roots) {
        let temp = tempfile::tempdir().unwrap();
        // `a-` sorts before `z-`, so the default files root is startup even
        // when another files root is registered.
        let startup = temp.path().join("a-workspace");
        let other = temp.path().join("z-other");
        let grok = temp.path().join("grok");
        fs::create_dir_all(startup.join("review-packs/1010-Matt-ClaudeCode实战全流程")).unwrap();
        fs::write(
            startup.join("review-packs/1010-Matt-ClaudeCode实战全流程/note.txt"),
            "nested",
        )
        .unwrap();
        fs::create_dir_all(startup.join("startup/child")).unwrap();
        fs::write(startup.join("startup/child/inside.txt"), "named-like-root").unwrap();
        fs::create_dir_all(startup.join("other-root")).unwrap();
        fs::write(startup.join("other-root/decoy.txt"), "decoy").unwrap();
        fs::create_dir_all(other.join("nested")).unwrap();
        fs::write(other.join("nested/real.txt"), "real").unwrap();
        fs::create_dir(&grok).unwrap();

        let mut doc = RootsDocument::default();
        doc.add(config("startup", &startup, RootPurpose::Files))
            .unwrap();
        doc.add(config("other-root", &other, RootPurpose::Files))
            .unwrap();
        doc.add(config(
            "builtin-grok-agents",
            &grok,
            RootPurpose::GrokAgents,
        ))
        .unwrap();
        let registry = RootsRegistry::new(&doc, None).unwrap();
        registry
            .register_service(
                "startup",
                FileService::open(&startup, &temp.path().join("audit-startup"), &[]).unwrap(),
            )
            .unwrap();
        registry
            .register_service(
                "other-root",
                FileService::open(&other, &temp.path().join("audit-other"), &[]).unwrap(),
            )
            .unwrap();
        registry
            .register_service(
                "builtin-grok-agents",
                FileService::open(&grok, &temp.path().join("audit-grok"), &[]).unwrap(),
            )
            .unwrap();
        (
            temp,
            Roots {
                startup: startup.canonicalize().unwrap(),
                other: other.canonicalize().unwrap(),
                registry,
            },
        )
    }

    fn config(id: &str, path: &Path, purpose: RootPurpose) -> RootConfig {
        RootConfig {
            id: id.into(),
            path: path.canonicalize().unwrap(),
            label: id.into(),
            mode: RootMode::ReadWrite,
            purposes: HashSet::from([purpose]),
            added_at_unix_ms: 1,
            added_by: "startup".into(),
        }
    }

    fn resolve(registry: &RootsRegistry, path: &str) -> (String, String, String) {
        let (service, relative, root_id) =
            resolve_service(Some(registry.clone()), path).expect(path);
        (root_id, relative, service.root_label().to_owned())
    }

    #[test]
    fn nested_folder_under_the_default_root_is_not_a_root_id() {
        let (_temp, roots) = roots();
        let child = "review-packs/1010-Matt-ClaudeCode实战全流程";
        let (root_id, relative, label) = resolve(&roots.registry, child);
        assert_eq!(root_id, "startup");
        assert_eq!(relative, child);
        assert_eq!(label, roots.startup.display().to_string());
        let names = roots
            .registry
            .service("startup")
            .unwrap()
            .list(child)
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["note.txt".to_string()]);

        let (root_id, relative, label) = resolve(&roots.registry, &format!("startup/{child}"));
        assert_eq!(root_id, "startup");
        assert_eq!(relative, child);
        assert_eq!(label, roots.startup.display().to_string());

        let (root_id, relative, _) = resolve(&roots.registry, "review-packs");
        assert_eq!(root_id, "startup");
        assert_eq!(relative, "review-packs");

        let (root_id, relative, _) = resolve(&roots.registry, "");
        assert_eq!(root_id, "startup");
        assert_eq!(relative, "");
    }

    #[test]
    fn registered_root_id_beats_a_same_named_directory() {
        let (_temp, roots) = roots();
        let (root_id, relative, label) = resolve(&roots.registry, "other-root/nested");
        assert_eq!(root_id, "other-root");
        assert_eq!(relative, "nested");
        assert_eq!(label, roots.other.display().to_string());
        let names = roots
            .registry
            .service("other-root")
            .unwrap()
            .list("nested")
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["real.txt".to_string()]);

        // `startup` is a root id, so this is the root's `child`, not
        // workspace/startup/child. The folder of that name is addressed as
        // startup/startup/child.
        let (root_id, relative, label) = resolve(&roots.registry, "startup/child");
        assert_eq!(root_id, "startup");
        assert_eq!(relative, "child");
        assert_eq!(label, roots.startup.display().to_string());
        assert!(
            roots
                .registry
                .service("startup")
                .unwrap()
                .list("child")
                .is_err()
        );

        let (root_id, relative, _) = resolve(&roots.registry, "startup/startup/child");
        assert_eq!(root_id, "startup");
        assert_eq!(relative, "startup/child");
        let names = roots
            .registry
            .service("startup")
            .unwrap()
            .list("startup/child")
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["inside.txt".to_string()]);
    }

    #[test]
    fn non_files_root_does_not_fall_back_into_the_default_root() {
        let (_temp, roots) = roots();
        let error = match resolve_service(
            Some(roots.registry.clone()),
            "builtin-grok-agents/profile.json",
        ) {
            Ok(_) => panic!("grok root is registered and must not be browsed as a folder"),
            Err(error) => error,
        };
        assert_eq!(error.code, "root_not_found");

        let missing = resolve_service(Some(roots.registry), "review-packs/missing")
            .expect("unknown first segment stays on the default files root");
        let error = missing.0.list(&missing.1).expect_err("missing directory");
        assert_eq!(error.code, "file_not_found");
    }
}
