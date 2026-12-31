//! Prove an agent can follow the review-pack skill against an isolated serve.
//!
//! The skill is not shipped in this repo. `tests/fixtures/review-pack-SKILL.md`
//! is the pinned text. Public host `vmops.example.com` in that text is a
//! placeholder; requests go to the temp server only.

#[path = "skill_common/mod.rs"]
mod skill_common;

use skill_common::{
    HttpExchange, IsolatedServer, Prepared, ReviewCall, StartOpts, curl_local, file_contains,
    parse_review_skill, redact, regular_files, require_curl, unix_ms_from_rfc3339, unix_ms_now,
};
use std::{fs, os::unix::fs::MetadataExt, path::Path};

const MARKER: &str = "SKILLPACK-MARKER-9f3c2a";
const EDITED: &str = "SKILLPACK-MARKER-EDITED";
const PUBLIC_HOST: &str = "vmops.example.com";

#[test]
fn parser_reads_the_skill_curl_flow() {
    let spec = parse_review_skill(
        r#"
```bash
curl -sS -X POST http://127.0.0.1:9876/api/admin/packs \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -H 'Host: vmops.example.com' \
  -d '{"title":"标题","creator":"bot","path":"/tmp/review-packs/短名"}'
```
从 JSON 的 `data.pack_id` 取出 id。
`POST /api/admin/packs/<pack_id>/revoke`
`https://review.example.com`
"#,
    );
    assert!(
        spec.calls
            .iter()
            .any(|call| { call.method == "POST" && call.path == "/api/admin/packs" })
    );
    assert!(
        spec.calls
            .iter()
            .any(|call| { call.method == "POST" && call.path == "/api/admin/packs/{id}/revoke" })
    );
    assert_eq!(spec.body_fields, ["creator", "path", "title"]);
    assert_eq!(spec.response_fields, ["data.pack_id"]);
    assert_eq!(spec.hosts, ["vmops.example.com"]);
    assert!(
        spec.external_urls
            .iter()
            .any(|url| url.contains("review.example.com"))
    );
}

#[test]
fn following_the_review_pack_skill_on_an_isolated_service() {
    require_curl();
    let skill = skill_common::review_skill_text();
    let spec = parse_review_skill(&skill);
    assert_documented_contract(&spec, &skill);

    let prepared = Prepared::new();
    let pack_dir = prepared.file_root.join("review-packs/short");
    let bounds_dir = prepared.file_root.join("review-packs/bounds");
    fs::create_dir_all(pack_dir.join("docs")).unwrap();
    fs::create_dir_all(&bounds_dir).unwrap();
    let pack_dir = pack_dir.canonicalize().unwrap();
    let bounds_dir = bounds_dir.canonicalize().unwrap();
    let markdown = format!("# 验收标题\n\n正文 {MARKER}\n");
    fs::write(pack_dir.join("docs/note.md"), &markdown).unwrap();
    let png = png_bytes();
    let source_png = prepared.file_root.join("sources");
    fs::create_dir_all(&source_png).unwrap();
    let source_png = source_png.join("photo.png");
    fs::write(&source_png, &png).unwrap();
    let pack_png = pack_dir.join("photo.png");
    fs::hard_link(&source_png, &pack_png).unwrap();
    fs::write(pack_dir.join("tone.wav"), wav_bytes()).unwrap();
    let video = mp4_bytes();
    fs::write(pack_dir.join("clip.mp4"), &video).unwrap();
    fs::write(bounds_dir.join("note.md"), "bounds\n").unwrap();

    let server = prepared.start(StartOpts {
        file_root: true,
        fast_sample: false,
        web_origin: Some(format!("https://{PUBLIC_HOST}")),
    });
    let admin = server.token();
    let host = [("Host", PUBLIC_HOST)];

    let home = curl_local(&server, "GET", "/", &host, None);
    assert_status(&home, 200, &admin);

    let root_body = serde_json::json!({
        "title": "根目录",
        "creator": "skill-test",
        "path": server.file_root,
    });
    let rejected_root = post_json(&server, "/api/admin/packs", &admin, &root_body.to_string());
    assert_status(&rejected_root, 400, &admin);

    let body = serde_json::json!({
        "title": "技能验收",
        "creator": "skill-test",
        "path": pack_dir,
    });
    let created = post_json(&server, "/api/admin/packs", &admin, &body.to_string());
    assert_status(&created, 200, &admin);
    let created_json = created.json();
    let pack_id = created_json["data"]["pack_id"]
        .as_str()
        .expect("data.pack_id")
        .to_string();
    assert!(!pack_id.is_empty());

    let duplicate = post_json(&server, "/api/admin/packs", &admin, &body.to_string());
    assert_status(&duplicate, 409, &admin);

    let preview = post_json(
        &server,
        &format!("/api/admin/packs/{pack_id}/preview"),
        &admin,
        r#"{"ttl_hours":168}"#,
    );
    assert_status(&preview, 200, &admin);
    let preview_json = preview.json();
    let pack_url = preview_json["data"]["pack_url"]
        .as_str()
        .expect("data.pack_url")
        .to_string();
    assert!(pack_url.starts_with(&format!("https://{PUBLIC_HOST}/review/packs/")));
    assert!(pack_url.ends_with('/'), "{pack_url}");
    assert!(pack_url.contains(&pack_id), "{pack_url}");
    assert_ttl_hours(preview_json["data"]["expires_at"].as_str().unwrap(), 168);
    let viewer_path = pack_url
        .trim_start_matches(&format!("https://{PUBLIC_HOST}"))
        .to_string();
    assert!(viewer_path.starts_with("/review/packs/"));
    let capability = viewer_path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();

    let page = curl_local(&server, "GET", &viewer_path, &host, None);
    assert_status(&page, 200, &admin);
    let html = page.text();
    assert!(html.contains("技能验收"), "viewer title missing");
    assert!(html.contains("function renderMarkdown"), "{viewer_path}");
    assert!(html.contains("marked.parse"));
    assert!(
        !html.contains(MARKER),
        "viewer HTML should render markdown by fetching it, not inline the source"
    );
    let manifest = manifest_json(&html);
    let files = manifest["files"].as_array().unwrap();
    let kind = |name: &str| {
        files
            .iter()
            .find(|file| file["name"] == name)
            .unwrap_or_else(|| panic!("file list missing {name}: {manifest}"))["type"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(kind("docs/note.md"), "markdown");
    assert_eq!(kind("photo.png"), "image");
    assert_eq!(kind("tone.wav"), "audio");
    assert_eq!(kind("clip.mp4"), "video");

    let note_path = format!("/review/packs/{pack_id}/{capability}/docs/note.md");
    let note = curl_local(&server, "GET", &note_path, &host, None);
    assert_status(&note, 200, &admin);
    assert_eq!(note.text(), markdown);
    let note_csp = note
        .header_value("content-security-policy")
        .unwrap_or_default();
    assert!(
        note_csp.contains("script-src 'none'"),
        "pack file CSP: {note_csp}"
    );
    assert_eq!(
        note.header_value("content-type").unwrap_or_default(),
        "text/plain; charset=utf-8"
    );

    let image = curl_local(
        &server,
        "GET",
        &format!("/review/packs/{pack_id}/{capability}/photo.png"),
        &host,
        None,
    );
    assert_status(&image, 200, &admin);
    assert_eq!(image.body, png);
    assert_eq!(
        image.header_value("content-type").as_deref(),
        Some("image/png")
    );

    let audio = curl_local(
        &server,
        "GET",
        &format!("/review/packs/{pack_id}/{capability}/tone.wav"),
        &host,
        None,
    );
    assert_status(&audio, 200, &admin);
    assert_eq!(
        audio.header_value("content-type").as_deref(),
        Some("audio/wav")
    );

    let range = curl_local(
        &server,
        "GET",
        &format!("/review/packs/{pack_id}/{capability}/clip.mp4"),
        &[("Host", PUBLIC_HOST), ("Range", "bytes=0-3")],
        None,
    );
    assert_status(&range, 206, &admin);
    assert_eq!(range.body, video[..4]);
    let content_range = range.header_value("content-range").unwrap_or_default();
    assert!(content_range.starts_with("bytes 0-3/"), "{content_range}");
    assert_eq!(
        range.header_value("content-type").as_deref(),
        Some("video/mp4")
    );

    let wrong = curl_local(
        &server,
        "GET",
        &format!("/review/packs/{pack_id}/{}/", wrong_token(&capability)),
        &host,
        None,
    );
    assert_status(&wrong, 404, &admin);
    assert!(
        wrong.text().contains("链接无效或已失效"),
        "{}",
        wrong.text()
    );

    let edited = format!("# 验收标题\n\n正文 {EDITED}\n");
    fs::write(pack_dir.join("docs/note.md"), &edited).unwrap();
    let reread = curl_local(&server, "GET", &note_path, &host, None);
    assert_status(&reread, 200, &admin);
    assert_eq!(reread.text(), edited);
    let page_again = curl_local(&server, "GET", &viewer_path, &host, None);
    assert_status(&page_again, 200, &admin);
    assert!(!page_again.text().contains(EDITED));

    assert_ttl_bounds(&server, &admin, &bounds_dir);

    let revoked = curl_local(
        &server,
        "POST",
        &format!("/api/admin/packs/{pack_id}/revoke"),
        &[
            ("Host", PUBLIC_HOST),
            ("Authorization", &format!("Bearer {admin}")),
        ],
        None,
    );
    assert_status(&revoked, 200, &admin);
    let dead = curl_local(&server, "GET", &viewer_path, &host, None);
    assert_status(&dead, 404, &admin);
    assert!(dead.text().contains("链接无效或已失效"), "{}", dead.text());
    let dead_file = curl_local(&server, "GET", &note_path, &host, None);
    assert_status(&dead_file, 404, &admin);

    assert_no_copies(&server, &png);
    let pack_meta = fs::metadata(&pack_png).unwrap();
    let source_meta = fs::metadata(&source_png).unwrap();
    assert_eq!(pack_meta.ino(), source_meta.ino());
    assert_eq!(
        pack_meta.nlink(),
        2,
        "serve must not hard-link the file elsewhere"
    );
    let stderr = server.stderr_text();
    assert!(
        !stderr.contains(&admin),
        "serve stderr printed the admin token"
    );
    assert!(
        !stderr.contains(&capability),
        "serve stderr printed the preview capability token"
    );
}

fn assert_documented_contract(spec: &skill_common::ReviewSkillSpec, skill: &str) {
    let expected = [
        ReviewCall {
            method: "GET".into(),
            path: "/".into(),
        },
        ReviewCall {
            method: "GET".into(),
            path: "/review/packs/{id}/{token}/".into(),
        },
        ReviewCall {
            method: "POST".into(),
            path: "/api/admin/packs".into(),
        },
        ReviewCall {
            method: "POST".into(),
            path: "/api/admin/packs/{id}/preview".into(),
        },
        ReviewCall {
            method: "POST".into(),
            path: "/api/admin/packs/{id}/revoke".into(),
        },
    ];
    assert_eq!(spec.calls, expected, "review-pack endpoints drifted");
    assert_eq!(spec.body_fields, ["creator", "path", "title", "ttl_hours"]);
    assert_eq!(spec.response_fields, ["data.pack_id", "data.pack_url"]);
    assert_eq!(spec.hosts, [PUBLIC_HOST]);
    assert!(
        spec.external_urls
            .iter()
            .any(|url| url.contains("review.example.com")),
        "fallback URL disappeared from the skill: {:?}",
        spec.external_urls
    );
    assert!(skill.contains("review-pack-publish"));
    assert!(skill.contains("409"));
    assert!(skill.contains("168"));
    assert!(skill.contains("2160"));
}

fn assert_ttl_bounds(server: &IsolatedServer, admin: &str, bounds_dir: &Path) {
    let body = serde_json::json!({
        "title": "有效期",
        "creator": "skill-test",
        "path": bounds_dir,
    });
    let created = post_json(server, "/api/admin/packs", admin, &body.to_string());
    assert_status(&created, 200, admin);
    let pack_id = created.json()["data"]["pack_id"]
        .as_str()
        .unwrap()
        .to_string();
    let omitted = post_json(
        server,
        &format!("/api/admin/packs/{pack_id}/preview"),
        admin,
        "{}",
    );
    assert_status(&omitted, 200, admin);
    assert_ttl_hours(omitted.json()["data"]["expires_at"].as_str().unwrap(), 168);

    let max = post_json(
        server,
        &format!("/api/admin/packs/{pack_id}/preview"),
        admin,
        r#"{"ttl_hours":2160}"#,
    );
    assert_status(&max, 200, admin);
    assert_ttl_hours(max.json()["data"]["expires_at"].as_str().unwrap(), 2160);
    let link = max.json()["data"]["pack_url"].as_str().unwrap().to_string();
    let path = link
        .trim_start_matches(&format!("https://{PUBLIC_HOST}"))
        .to_string();

    for bad in ["0", "2161"] {
        let rejected = post_json(
            server,
            &format!("/api/admin/packs/{pack_id}/preview"),
            admin,
            &format!(r#"{{"ttl_hours":{bad}}}"#),
        );
        assert_status(&rejected, 400, admin);
    }
    let still = curl_local(server, "GET", &path, &[("Host", PUBLIC_HOST)], None);
    assert_status(&still, 200, admin);

    let anonymous = curl_local(
        server,
        "POST",
        "/api/admin/packs",
        &[("Host", PUBLIC_HOST), ("Content-Type", "application/json")],
        Some(&body.to_string()),
    );
    assert_status(&anonymous, 401, admin);
}

fn is_service_metadata(name: &str) -> bool {
    name == "token" || name.starts_with("history.sqlite") || name.starts_with("review.sqlite")
}

fn assert_no_copies(server: &IsolatedServer, png: &[u8]) {
    for file in regular_files(&server.data_dir) {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            is_service_metadata(&name),
            "data dir gained a file that is not service metadata: {}",
            file.display()
        );
        assert!(
            !file_contains(&file, MARKER.as_bytes()),
            "{}",
            file.display()
        );
        assert!(
            !file_contains(&file, EDITED.as_bytes()),
            "{}",
            file.display()
        );
        assert!(!file_contains(&file, png), "{}", file.display());
    }
}

fn post_json(server: &IsolatedServer, path: &str, admin: &str, body: &str) -> HttpExchange {
    let authorization = format!("Bearer {admin}");
    curl_local(
        server,
        "POST",
        path,
        &[
            ("Host", PUBLIC_HOST),
            ("Authorization", &authorization),
            ("Content-Type", "application/json"),
        ],
        if body.is_empty() { None } else { Some(body) },
    )
}

fn assert_status(exchange: &HttpExchange, expected: u16, admin: &str) {
    assert_eq!(
        exchange.status,
        expected,
        "{}\n{}",
        redact(&exchange.text(), admin),
        redact(&exchange.stderr, admin)
    );
}

fn assert_ttl_hours(expires_at: &str, hours: i64) {
    let delta = unix_ms_from_rfc3339(expires_at) as i64 - unix_ms_now() as i64;
    let hour = 3_600_000;
    assert!(
        delta > (hours - 1) * hour && delta <= hours * hour + 60_000,
        "expires_at {expires_at} is {delta} ms from now, expected about {hours}h"
    );
}

fn wrong_token(token: &str) -> String {
    let mut chars: Vec<char> = token.chars().collect();
    chars[0] = if chars[0] == 'a' { 'b' } else { 'a' };
    chars.into_iter().collect()
}

fn manifest_json(html: &str) -> serde_json::Value {
    let marker = "const M = ";
    let start = html.find(marker).expect("viewer manifest") + marker.len();
    let end = html[start..].find(";\n").expect("viewer manifest end") + start;
    serde_json::from_str(&html[start..end]).expect("viewer manifest json")
}

fn png_bytes() -> Vec<u8> {
    hex_bytes(
        "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000a49444154789c63000100000500010d0a2db40000000049454e44ae426082",
    )
}

fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

fn wav_bytes() -> Vec<u8> {
    let samples = [0x80_u8, 0x90, 0x70, 0x80];
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36u32 + samples.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&8_000u32.to_le_bytes());
    bytes.extend_from_slice(&8_000u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&8u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&samples);
    bytes
}

fn mp4_bytes() -> Vec<u8> {
    let mut bytes = vec![0, 0, 0, 0x18, b'f', b't', b'y', b'p'];
    bytes.extend_from_slice(b"isomSKILLVIDEO-PAYLOAD-9f3c");
    bytes
}
