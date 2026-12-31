use std::time::Duration;

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode, header},
};
use bot_vm_ops::{
    api::{self, AppServices, AppState},
    auth,
    collector::Collector,
    config::CollectorConfig,
    review::{self, ReviewConfig},
};
use serde_json::{Value, json};
use tokio::sync::watch;
use tower::ServiceExt;

struct Fixture {
    router: axum::Router,
    token: String,
    pack_dir: std::path::PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("packs");
    let pack_dir = root.join("quarter");
    std::fs::create_dir_all(pack_dir.join("docs")).unwrap();
    std::fs::write(pack_dir.join("报告.txt"), "hello-review").unwrap();
    std::fs::write(pack_dir.join("docs").join("附录.txt"), "appendix").unwrap();
    std::fs::write(
        pack_dir.join("说明.md"),
        "# 标题\n\n- 一项\n\n<script>alert(1)</script>\n",
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(pack_dir.join("报告.txt"), pack_dir.join("link.txt")).unwrap();
    let root = root.canonicalize().unwrap();
    let pack_dir = pack_dir.canonicalize().unwrap();
    let kept = temp.keep();
    let config = ReviewConfig::new(
        kept.join("review.sqlite"),
        vec![root],
        Vec::new(),
        Some("https://share.example.com"),
    )
    .expect("review config");
    let review = review::ReviewService::open(config).expect("review service");
    let token = auth::load_or_create_token(&kept.join("token")).unwrap();
    let snapshot = Collector::new().sample(&CollectorConfig::default());
    let (_sender, receiver) = watch::channel(Some(std::sync::Arc::new(snapshot)));
    let router = api::router_with_services(
        AppState {
            snapshots: receiver,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://127.0.0.1:9876".into(),
            web_origin: "http://127.0.0.1:9876".into(),
            roots: None,
        },
        token.clone(),
        AppServices {
            review: Some(review),
            ..AppServices::default()
        },
    );
    Fixture {
        router,
        token: token.bearer(),
        pack_dir,
    }
}

async fn call(
    fixture: &Fixture,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
    extra: &[(&str, &str)],
) -> (StatusCode, Value, String, String) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, token);
    }
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    for (name, value) in extra {
        builder = builder.header(*name, *value);
    }
    let response = fixture
        .router
        .clone()
        .oneshot(
            builder
                .body(Body::from(body.unwrap_or("").to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let csp = response
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let bytes = to_bytes(response.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let json = serde_json::from_str(&text).unwrap_or(json!({ "body": text }));
    (status, json, content_type, csp)
}

#[tokio::test]
async fn local_packs_register_preview_serve_and_revoke() {
    let fixture = fixture();
    let (status, denied, _, _) = call(&fixture, "GET", "/api/admin/packs", None, None, &[]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(denied["error"]["code"], "unauthorized");

    let outside = call(
        &fixture,
        "POST",
        "/api/admin/packs",
        Some(&fixture.token),
        Some(r#"{"title":"越界","creator":"alice","path":"/etc"}"#),
        &[],
    )
    .await;
    assert_eq!(outside.0, StatusCode::BAD_REQUEST);
    assert_eq!(outside.1["error"]["code"], "invalid_query");

    let body = json!({
        "title": "季度报告",
        "creator": "alice",
        "path": fixture.pack_dir
    });
    let (status, created, _, _) = call(
        &fixture,
        "POST",
        "/api/admin/packs",
        Some(&fixture.token),
        Some(&body.to_string()),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", created);
    assert_eq!(created["data"]["title"], "季度报告");
    assert_eq!(created["data"]["creator"], "alice");
    assert_eq!(created["data"]["status"], "pending");
    assert!(created["data"]["pack_url"].is_null());
    assert_eq!(created["data"]["file_count"], 3);
    assert_eq!(created["data"]["visits"], 0);
    let pack_id = created["data"]["pack_id"].as_str().unwrap().to_owned();
    let labels: Vec<_> = created["data"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|file| file["label"].as_str())
        .collect();
    assert_eq!(labels, ["docs/附录.txt", "报告.txt", "说明.md"]);

    let duplicate = call(
        &fixture,
        "POST",
        "/api/admin/packs",
        Some(&fixture.token),
        Some(&body.to_string()),
        &[],
    )
    .await;
    assert_eq!(duplicate.0, StatusCode::CONFLICT);

    let (status, blocked, _, _) = call(
        &fixture,
        "POST",
        &format!("/api/admin/packs/{pack_id}/preview"),
        None,
        Some(r#"{"ttl_hours":24}"#),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(blocked["error"]["code"], "unauthorized");

    let (status, minted, _, _) = call(
        &fixture,
        "POST",
        &format!("/api/admin/packs/{pack_id}/preview"),
        Some(&fixture.token),
        Some(r#"{"ttl_hours":24}"#),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    assert_eq!(minted["data"]["status"], "active");
    let pack_url = minted["data"]["pack_url"].as_str().unwrap();
    assert!(pack_url.starts_with("https://share.example.com/review/packs/"));
    assert!(!pack_url.contains("droplink.cloud"));
    assert!(pack_url.contains(&pack_id));
    let token = pack_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert!(!minted.to_string().replace(pack_url, "").contains(&token));

    let viewer_path = format!("/review/packs/{pack_id}/{token}/");
    let slashless = viewer_path.trim_end_matches('/').to_owned();
    let redirect = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(&slashless)
                .body(Body::from(""))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(redirect.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(redirect.headers()[header::LOCATION], viewer_path);

    let (status, _json, content_type, csp) = call(
        &fixture,
        "GET",
        &viewer_path,
        None,
        None,
        &[("sec-fetch-site", "cross-site")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/html"));
    let html = _json["body"].as_str().unwrap();
    assert!(html.contains("季度报告"));
    assert!(html.contains("class=\"rail collapsed\""));
    assert!(html.contains("id=\"rail\""));
    assert!(html.contains("drawer-toggle"));
    assert!(html.contains("mobile-nav"));
    assert!(html.contains("\"url\":\"报告.txt\""));
    assert!(html.contains("\"url\":\"docs/附录.txt\""));
    assert!(html.contains("\"url\":\"说明.md\""));
    assert!(html.contains("\"type\":\"text\""));
    assert!(html.contains("\"type\":\"markdown\""));
    assert!(html.contains("function renderMarkdown"));
    assert!(html.contains("DOMPurify.sanitize"));
    assert!(!html.contains("rendered_url"));
    assert!(html.contains("title=\"pdf\""));
    assert!(!html.contains("link.txt"));
    assert!(!html.contains("class=\"sidebar\""));
    assert!(!html.contains("class=\"mobile-list\""));
    assert!(csp.contains("script-src 'unsafe-inline'"));
    assert!(csp.contains("style-src 'unsafe-inline'"));
    assert!(csp.contains("img-src 'self' blob: data:"));
    assert!(csp.contains("media-src 'self' blob:"));
    assert!(csp.contains("connect-src 'self' blob:"));
    assert!(csp.contains("frame-src 'self'"));
    assert!(!csp.contains("script-src 'none'"));

    let (status, file_json, content_type, file_csp) = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{token}/报告.txt"),
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/plain"));
    assert_eq!(file_json["body"], "hello-review");
    assert!(file_csp.contains("script-src 'none'"));
    assert!(!file_csp.contains("script-src 'unsafe-inline'"));

    let (status, markdown, md_type, md_csp) = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{token}/说明.md"),
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(md_type.contains("text/plain"));
    assert_eq!(
        markdown["body"],
        "# 标题\n\n- 一项\n\n<script>alert(1)</script>\n"
    );
    assert!(md_csp.contains("script-src 'none'"));
    assert!(!md_csp.contains("script-src 'unsafe-inline'"));

    let (status, nested, _, _) = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{token}/docs/附录.txt"),
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(nested["body"], "appendix");

    let traversal = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{token}/../quarter/报告.txt"),
        None,
        None,
        &[],
    )
    .await;
    assert_ne!(traversal.0, StatusCode::OK);

    let (status, listed, _, _) = call(
        &fixture,
        "GET",
        "/api/admin/packs",
        Some(&fixture.token),
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["data"]["packs"][0]["visits"], 1);
    assert!(listed["data"]["packs"][0]["last_visit_at"].is_string());

    let (status, revoked, _, _) = call(
        &fixture,
        "POST",
        &format!("/api/admin/packs/{pack_id}/revoke"),
        Some(&fixture.token),
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{revoked}");
    assert_eq!(revoked["data"]["status"], "revoked");
    assert!(revoked["data"]["pack_url"].is_null());

    let (status, gone, _, _) = call(&fixture, "GET", &viewer_path, None, None, &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(gone["body"].as_str().unwrap().contains("失效"));
}

#[cfg(unix)]
#[tokio::test]
async fn review_pack_serves_hardlink_and_explains_oversize() {
    use std::os::unix::fs::MetadataExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("packs");
    let pack_dir = root.join("quarter");
    let publish = temp.path().join("publish");
    std::fs::create_dir_all(&pack_dir).unwrap();
    std::fs::create_dir_all(&publish).unwrap();
    std::fs::write(pack_dir.join("plain.txt"), "plain-bytes").unwrap();
    std::fs::write(publish.join("clip.mp4"), "video-bytes").unwrap();
    std::fs::hard_link(publish.join("clip.mp4"), pack_dir.join("clip.mp4")).unwrap();
    let big = pack_dir.join("big.mp4");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(512 * 1024 * 1024 + 1)
        .unwrap();
    assert!(
        std::fs::metadata(pack_dir.join("clip.mp4"))
            .unwrap()
            .nlink()
            >= 2
    );
    assert_eq!(
        std::fs::metadata(pack_dir.join("plain.txt"))
            .unwrap()
            .nlink(),
        1
    );
    let root = root.canonicalize().unwrap();
    let pack_dir = pack_dir.canonicalize().unwrap();
    let config = ReviewConfig::new(
        temp.path().join("review.sqlite"),
        vec![root],
        Vec::new(),
        Some("https://share.example.com"),
    )
    .expect("review config");
    let review = review::ReviewService::open(config).expect("review service");
    let token = auth::load_or_create_token(&temp.path().join("token")).unwrap();
    let snapshot = Collector::new().sample(&CollectorConfig::default());
    let (_sender, receiver) = watch::channel(Some(std::sync::Arc::new(snapshot)));
    let router = api::router_with_services(
        AppState {
            snapshots: receiver,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://127.0.0.1:9876".into(),
            web_origin: "http://127.0.0.1:9876".into(),
            roots: None,
        },
        token.clone(),
        AppServices {
            review: Some(review),
            ..AppServices::default()
        },
    );
    let fixture = Fixture {
        router,
        token: token.bearer(),
        pack_dir,
    };

    let body = json!({
        "title": "成片",
        "creator": "alice",
        "path": fixture.pack_dir
    });
    let (status, created, _, _) = call(
        &fixture,
        "POST",
        "/api/admin/packs",
        Some(&fixture.token),
        Some(&body.to_string()),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let pack_id = created["data"]["pack_id"].as_str().unwrap();
    let (status, minted, _, _) = call(
        &fixture,
        "POST",
        &format!("/api/admin/packs/{pack_id}/preview"),
        Some(&fixture.token),
        Some(r#"{"ttl_hours":24}"#),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    let pack_url = minted["data"]["pack_url"].as_str().unwrap();
    let preview = pack_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();

    let (status, linked, content_type, _) = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{preview}/clip.mp4"),
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{linked}");
    assert!(content_type.contains("video/mp4"));
    assert_eq!(linked["body"], "video-bytes");

    let (status, plain, _, _) = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{preview}/plain.txt"),
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{plain}");
    assert_eq!(plain["body"], "plain-bytes");

    let (status, too_big, content_type, _) = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{preview}/big.mp4"),
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{too_big}");
    assert!(content_type.contains("text/html"));
    let page = too_big["body"].as_str().unwrap();
    assert!(page.contains("文件超过 512 MiB，无法预览"));
    assert!(!page.contains("链接无效或已失效"));

    let (status, ranged_big, content_type, _) = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{preview}/big.mp4"),
        None,
        None,
        &[("range", "bytes=0-15")],
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{ranged_big}");
    assert!(content_type.contains("text/html"));
    assert!(
        ranged_big["body"]
            .as_str()
            .unwrap()
            .contains("文件超过 512 MiB，无法预览")
    );
}

async fn exchange(
    fixture: &Fixture,
    method: &str,
    path: &str,
    range: Option<&str>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(range) = range {
        builder = builder.header(header::RANGE, range);
    }
    let response = fixture
        .router
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, body)
}

fn header_str<'a>(headers: &'a HeaderMap, name: &'static str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

#[tokio::test]
async fn review_pack_file_supports_single_ranges() {
    let fixture = fixture();
    let video = b"0123456789VIDEO!!";
    std::fs::write(fixture.pack_dir.join("translated.mp4"), video).unwrap();
    let body = json!({
        "title": "成片",
        "creator": "alice",
        "path": fixture.pack_dir
    });
    let (status, created, _, _) = call(
        &fixture,
        "POST",
        "/api/admin/packs",
        Some(&fixture.token),
        Some(&body.to_string()),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let pack_id = created["data"]["pack_id"].as_str().unwrap();
    let (status, minted, _, _) = call(
        &fixture,
        "POST",
        &format!("/api/admin/packs/{pack_id}/preview"),
        Some(&fixture.token),
        Some(r#"{"ttl_hours":24}"#),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    let token = minted["data"]["pack_url"]
        .as_str()
        .unwrap()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let path = format!("/review/packs/{pack_id}/{token}/translated.mp4");

    let (status, headers, body) = exchange(&fixture, "GET", &path, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(header_str(&headers, "accept-ranges"), "bytes");
    assert_eq!(header_str(&headers, "content-length"), "17");
    assert!(headers.get(header::CONTENT_RANGE).is_none());
    assert!(header_str(&headers, "content-type").contains("video/mp4"));
    assert_eq!(
        header_str(&headers, "content-disposition"),
        "inline; filename=\"translated.mp4\""
    );
    assert!(header_str(&headers, "content-security-policy").contains("script-src 'none'"));
    assert_eq!(body, video);

    let (status, headers, body) =
        exchange(&fixture, "GET", &format!("{path}?download=1"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        header_str(&headers, "content-disposition"),
        "attachment; filename=\"translated.mp4\""
    );
    assert_eq!(
        header_str(&headers, "content-type"),
        "application/octet-stream"
    );
    assert_eq!(header_str(&headers, "accept-ranges"), "bytes");
    assert_eq!(body, video);

    let (status, headers, body) =
        exchange(&fixture, "HEAD", &format!("{path}?download=1"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        header_str(&headers, "content-disposition"),
        "attachment; filename=\"translated.mp4\""
    );
    assert_eq!(
        header_str(&headers, "content-type"),
        "application/octet-stream"
    );
    assert!(body.is_empty());

    let (status, headers, body) = exchange(
        &fixture,
        "GET",
        &format!("{path}?download=1"),
        Some("bytes=0-3"),
    )
    .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_str(&headers, "content-range"), "bytes 0-3/17");
    assert_eq!(
        header_str(&headers, "content-disposition"),
        "attachment; filename=\"translated.mp4\""
    );
    assert_eq!(
        header_str(&headers, "content-type"),
        "application/octet-stream"
    );
    assert_eq!(body, b"0123");

    let (status, headers, _) = exchange(&fixture, "GET", &format!("{path}?download=0"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        header_str(&headers, "content-disposition"),
        "inline; filename=\"translated.mp4\""
    );
    assert!(header_str(&headers, "content-type").contains("video/mp4"));

    let (status, headers, body) = exchange(&fixture, "HEAD", &path, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(header_str(&headers, "accept-ranges"), "bytes");
    assert_eq!(header_str(&headers, "content-length"), "17");
    assert!(headers.get(header::CONTENT_RANGE).is_none());
    assert!(header_str(&headers, "content-type").contains("video/mp4"));
    assert!(body.is_empty());

    let (status, headers, body) = exchange(&fixture, "GET", &path, Some("bytes=0-")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_str(&headers, "content-range"), "bytes 0-16/17");
    assert_eq!(header_str(&headers, "content-length"), "17");
    assert_eq!(header_str(&headers, "accept-ranges"), "bytes");
    assert!(header_str(&headers, "content-security-policy").contains("script-src 'none'"));
    assert_eq!(
        header_str(&headers, "content-disposition"),
        "inline; filename=\"translated.mp4\""
    );
    assert_eq!(body, video);

    let (status, headers, body) = exchange(&fixture, "GET", &path, Some("bytes=8-11")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_str(&headers, "content-range"), "bytes 8-11/17");
    assert_eq!(header_str(&headers, "content-length"), "4");
    assert_eq!(body, b"89VI");

    let (status, headers, body) = exchange(&fixture, "GET", &path, Some("bytes=-4")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_str(&headers, "content-range"), "bytes 13-16/17");
    assert_eq!(header_str(&headers, "content-length"), "4");
    assert_eq!(body, b"EO!!");

    let (status, headers, body) = exchange(&fixture, "HEAD", &path, Some("bytes=8-11")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_str(&headers, "content-range"), "bytes 8-11/17");
    assert_eq!(header_str(&headers, "content-length"), "4");
    assert!(body.is_empty());

    let (status, headers, body) = exchange(&fixture, "GET", &path, Some("bytes=17-")).await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(header_str(&headers, "content-range"), "bytes */17");
    assert_eq!(header_str(&headers, "accept-ranges"), "bytes");
    assert!(header_str(&headers, "content-security-policy").contains("script-src 'none'"));
    assert!(body.is_empty());

    let (status, headers, body) = exchange(&fixture, "GET", &path, Some("bytes=0-1,3-4")).await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(header_str(&headers, "content-range"), "bytes */17");
    assert!(body.is_empty());

    let wrong = "ab".repeat(32);
    let (status, _, body) = exchange(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{wrong}/translated.mp4"),
        Some("bytes=0-3"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(String::from_utf8_lossy(&body).contains("失效"));
}

#[cfg(unix)]
#[tokio::test]
async fn review_pack_denies_hardlinked_credentials_and_serves_hardlinked_media() {
    use std::os::unix::fs::MetadataExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("packs");
    let pack_dir = root.join("quarter");
    let data = temp.path().join("data");
    let publish = temp.path().join("publish");
    std::fs::create_dir_all(&pack_dir).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&publish).unwrap();
    let token_file = data.join("token");
    std::fs::write(&token_file, "a".repeat(64)).unwrap();
    std::fs::write(data.join("review.sqlite"), b"sqlite-bytes").unwrap();
    std::fs::hard_link(&token_file, pack_dir.join("hard-token.txt")).unwrap();
    std::fs::hard_link(data.join("review.sqlite"), pack_dir.join("hard-review.db")).unwrap();
    std::fs::write(publish.join("clip.mp4"), b"video-bytes-0123456789").unwrap();
    std::fs::hard_link(publish.join("clip.mp4"), pack_dir.join("clip.mp4")).unwrap();
    assert!(
        std::fs::metadata(pack_dir.join("clip.mp4"))
            .unwrap()
            .nlink()
            >= 2
    );

    let root = root.canonicalize().unwrap();
    let pack_dir = pack_dir.canonicalize().unwrap();
    let data = data.canonicalize().unwrap();
    let config = ReviewConfig::new(
        temp.path().join("review.sqlite"),
        vec![root],
        vec![token_file.clone(), data.join("review.sqlite")],
        Some("https://share.example.com"),
    )
    .expect("review config")
    .with_data_dir(data);
    let review = review::ReviewService::open(config).expect("review service");
    let token = auth::load_or_create_token(&temp.path().join("admin-token")).unwrap();
    let snapshot = Collector::new().sample(&CollectorConfig::default());
    let (_sender, receiver) = watch::channel(Some(std::sync::Arc::new(snapshot)));
    let router = api::router_with_services(
        AppState {
            snapshots: receiver,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://127.0.0.1:9876".into(),
            web_origin: "http://127.0.0.1:9876".into(),
            roots: None,
        },
        token.clone(),
        AppServices {
            review: Some(review),
            ..AppServices::default()
        },
    );
    let fixture = Fixture {
        router,
        token: token.bearer(),
        pack_dir,
    };

    let body = json!({
        "title": "成片",
        "creator": "alice",
        "path": fixture.pack_dir
    });
    let (status, created, _, _) = call(
        &fixture,
        "POST",
        "/api/admin/packs",
        Some(&fixture.token),
        Some(&body.to_string()),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let pack_id = created["data"]["pack_id"].as_str().unwrap();
    let (status, minted, _, _) = call(
        &fixture,
        "POST",
        &format!("/api/admin/packs/{pack_id}/preview"),
        Some(&fixture.token),
        Some(r#"{"ttl_hours":24}"#),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    let pack_url = minted["data"]["pack_url"].as_str().unwrap();
    let preview = pack_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();

    for leaked in ["hard-token.txt", "hard-review.db"] {
        let (status, body, _, _) = call(
            &fixture,
            "GET",
            &format!("/review/packs/{pack_id}/{preview}/{leaked}"),
            None,
            None,
            &[],
        )
        .await;
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN,
            "{leaked} -> {status} {body}"
        );
        let text = body.to_string();
        assert!(!text.contains(&"a".repeat(64)), "{leaked} leaked token");
        assert!(!text.contains("sqlite-bytes"), "{leaked} leaked sqlite");
    }

    let (status, media, content_type, _) = call(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{preview}/clip.mp4"),
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{media}");
    assert!(content_type.contains("video/mp4"));
    assert_eq!(media["body"], "video-bytes-0123456789");

    let (status, headers, body) = exchange(
        &fixture,
        "GET",
        &format!("/review/packs/{pack_id}/{preview}/clip.mp4"),
        Some("bytes=0-4"),
    )
    .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        headers
            .get(header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok()),
        Some("bytes 0-4/22")
    );
    assert_eq!(body, b"video");
}

#[tokio::test]
async fn review_share_link_uses_host_or_relative_path_without_author_default() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("packs");
    let pack_dir = root.join("quarter");
    std::fs::create_dir_all(&pack_dir).unwrap();
    std::fs::write(pack_dir.join("note.txt"), "hello").unwrap();
    let root = root.canonicalize().unwrap();
    let pack_dir = pack_dir.canonicalize().unwrap();
    let config = ReviewConfig::new(
        temp.path().join("review.sqlite"),
        vec![root],
        Vec::new(),
        None,
    )
    .expect("review config");
    let review = review::ReviewService::open(config).expect("review service");
    let token = auth::load_or_create_token(&temp.path().join("token")).unwrap();
    let snapshot = Collector::new().sample(&CollectorConfig::default());
    let (_sender, receiver) = watch::channel(Some(std::sync::Arc::new(snapshot)));
    let router = api::router_with_services(
        AppState {
            snapshots: receiver,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://127.0.0.1:9876".into(),
            web_origin: "http://127.0.0.1:9876".into(),
            roots: None,
        },
        token.clone(),
        AppServices {
            review: Some(review),
            ..AppServices::default()
        },
    );
    let fixture = Fixture {
        router,
        token: token.bearer(),
        pack_dir,
    };
    let body = json!({
        "title": "链接",
        "creator": "alice",
        "path": fixture.pack_dir
    });
    let (status, created, _, _) = call(
        &fixture,
        "POST",
        "/api/admin/packs",
        Some(&fixture.token),
        Some(&body.to_string()),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let pack_id = created["data"]["pack_id"].as_str().unwrap().to_owned();

    let (status, minted, _, _) = call(
        &fixture,
        "POST",
        &format!("/api/admin/packs/{pack_id}/preview"),
        Some(&fixture.token),
        Some(r#"{"ttl_hours":24}"#),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted}");
    let relative = minted["data"]["pack_url"].as_str().unwrap();
    assert!(
        relative.starts_with("/review/packs/"),
        "expected relative share link, got {relative}"
    );
    assert!(!relative.contains("droplink.cloud"));

    let (status, minted_host, _, _) = call(
        &fixture,
        "POST",
        &format!("/api/admin/packs/{pack_id}/preview"),
        Some(&fixture.token),
        Some(r#"{"ttl_hours":24}"#),
        &[("host", "127.0.0.1:9876")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{minted_host}");
    let hosted = minted_host["data"]["pack_url"].as_str().unwrap();
    assert!(
        hosted.starts_with("http://127.0.0.1:9876/review/packs/"),
        "{hosted}"
    );
    assert!(!hosted.contains("droplink.cloud"));
}
