//! File operations endpoints

mod browse;
mod policy;
mod preview_grants;
mod workspace;

use axum::{
    routing::{get, post},
    Router,
};

pub use preview_grants::FilePreviewGrantStore;

use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(workspace::read_file).put(workspace::write_file))
        .route("/preview", get(workspace::preview_file))
        .route("/preview-grant", post(preview_grants::create_preview_grant))
        .route("/tree", get(workspace::get_tree))
        .route("/browse", get(browse::browse_directories))
}

/// Capability-authenticated static file view routes for multi-file HTML
/// previews and binary downloads (PDFs, ZIPs, images).
pub fn public_view_router() -> Router<AppState> {
    Router::new().route(
        "/api/files/view/:token/*rel_path",
        get(preview_grants::serve_granted_file),
    )
}

#[cfg(test)]
mod tests {
    use crate::routes::test_support::current_user;
    use std::collections::HashMap;
    use std::sync::Arc;

    use axum::{
        extract::{Query, State},
        Json,
    };
    use tokio::sync::{Mutex, RwLock};

    use mitsuro_core::agent::{AgentCancellation, UserHookManager};
    use mitsuro_core::ai::models::create_model_registry;
    use mitsuro_core::mcp::McpManager;
    use mitsuro_core::process::ProcessRegistry;
    use mitsuro_core::skills::SkillsManager;
    use mitsuro_core::storage::credentials::CredentialStore;
    use mitsuro_core::storage::Database;
    use mitsuro_core::tools::registry::ToolRegistry;

    use super::browse::browse_directories;
    use super::workspace::{get_tree, preview_file, read_file, resolve_file_path};
    use crate::error::AppError;
    use crate::types::{BrowseQuery, FileQuery, TreeQuery};
    use crate::AppState;

    use std::path::PathBuf;

    fn create_test_state() -> (AppState, PathBuf) {
        let temp_dir =
            std::env::temp_dir().join(format!("mitsuro-server-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).expect("temp dir should exist");
        let db_path = temp_dir.join("mitsuro.db");
        Database::new(&db_path).expect("database should initialize");
        let working_dir = temp_dir.join("workspace");
        std::fs::create_dir_all(&working_dir).expect("workspace should exist");

        (
            AppState {
                server_port: 3000,
                db_pool: mitsuro_core::storage::DatabasePool::new(&db_path).expect("db pool"),
                db_path: Arc::new(db_path),
                working_dir: Arc::new(working_dir.clone()),
                ai_client: None,
                tool_registry: Arc::new(ToolRegistry::new()),
                process_registry: Arc::new(ProcessRegistry::new()),
                model_registry: create_model_registry(),
                credential_store: Arc::new(RwLock::new(CredentialStore::default())),
                mcp_manager: Arc::new(McpManager::new(working_dir.clone())),
                hook_manager: Arc::new(RwLock::new(UserHookManager::new())),
                skills_manager: Arc::new(RwLock::new(SkillsManager::with_defaults(&working_dir))),
                cancellation: AgentCancellation::new(),
                session_locks: Arc::new(RwLock::new(HashMap::new())),
                session_inputs: Arc::new(RwLock::new(HashMap::new())),
                session_presence: Arc::new(RwLock::new(HashMap::new())),
                session_control_leases: Arc::new(RwLock::new(
                    crate::control_leases::SessionControlLeaseRegistry::default(),
                )),
                agent_streams: Arc::new(RwLock::new(
                    crate::agent_streams::AgentStreamHub::default(),
                )),
                sync_hub: Arc::new(crate::sync_hub::SyncHub::default()),
                remote_access: Arc::new(RwLock::new(crate::remote_access::RemoteAccessConfig {
                    enabled: true,
                    token: "test-token".to_string(),
                })),
                device_access: Default::default(),
                active_agent_streams: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                peak_rss_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                peak_virtual_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                push_service: None,
                oauth_flows: Arc::new(Mutex::new(HashMap::new())),
                scheduler: crate::scheduler::SchedulerService::new(),
                terminal_manager: Arc::new(crate::routes::terminals::TerminalManager::production()),
                browser_runtime: Arc::new(crate::routes::browser::AtlasRuntime::default()),
                file_preview_grants: Arc::new(super::FilePreviewGrantStore::default()),
            },
            temp_dir,
        )
    }

    #[tokio::test]
    async fn resolve_file_path_rejects_paths_outside_user_root() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        let outside_root = temp_dir.join("outside");
        std::fs::create_dir_all(&user_root).expect("user root should exist");
        std::fs::create_dir_all(&outside_root).expect("outside root should exist");

        let result = resolve_file_path(
            &state,
            Some(&current_user("alice", &user_root)),
            Some(outside_root.to_string_lossy().as_ref()),
        );

        assert!(matches!(result, Err(AppError::BadRequest(_))));
    }

    #[tokio::test]
    async fn resolve_file_path_allows_relative_paths_within_user_root() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        let repo_dir = user_root.join("repo");
        std::fs::create_dir_all(&repo_dir).expect("repo dir should exist");

        let result = resolve_file_path(
            &state,
            Some(&current_user("alice", &user_root)),
            Some("repo"),
        );
        let path = match result {
            Ok(path) => path,
            Err(_) => panic!("file path should resolve"),
        };

        assert_eq!(path, repo_dir);
    }

    #[tokio::test]
    async fn browse_directories_resolves_relative_paths_within_user_root() {
        let (_state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        let repo_dir = user_root.join("repo");
        std::fs::create_dir_all(&repo_dir).expect("repo dir should exist");

        let Json(response) = browse_directories(
            Some(current_user("alice", &user_root)),
            Query(BrowseQuery {
                path: Some("repo".to_string()),
            }),
        )
        .await
        .unwrap_or_else(|_| panic!("browse should succeed"));

        let canonical_repo = repo_dir.canonicalize().expect("repo should canonicalize");
        assert_eq!(response.current, canonical_repo.to_string_lossy());
    }

    #[tokio::test]
    async fn browse_directories_rejects_paths_outside_user_root() {
        let (_state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        let outside_root = temp_dir.join("outside");
        std::fs::create_dir_all(&user_root).expect("user root should exist");
        std::fs::create_dir_all(&outside_root).expect("outside root should exist");

        let result = browse_directories(
            Some(current_user("alice", &user_root)),
            Query(BrowseQuery {
                path: Some(outside_root.to_string_lossy().to_string()),
            }),
        )
        .await;

        assert!(matches!(result, Err(AppError::BadRequest(_))));
    }

    #[tokio::test]
    async fn read_file_rejects_non_utf8_content() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        std::fs::create_dir_all(&user_root).expect("user root should exist");
        std::fs::write(user_root.join("binary.bin"), [0, 159, 146, 150])
            .expect("binary file should exist");

        let result = read_file(
            State(state),
            Some(current_user("alice", &user_root)),
            Query(FileQuery {
                path: "binary.bin".to_string(),
            }),
        )
        .await;

        match result {
            Err(AppError::BadRequest(message)) => assert!(message.contains("UTF-8")),
            _ => panic!("expected UTF-8 rejection"),
        }
    }

    #[tokio::test]
    async fn browse_directories_hides_hidden_directories() {
        let (_state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        std::fs::create_dir_all(user_root.join("repo")).expect("repo dir should exist");
        std::fs::create_dir_all(user_root.join(".git")).expect("hidden dir should exist");

        let Json(response) = browse_directories(
            Some(current_user("alice", &user_root)),
            Query(BrowseQuery { path: None }),
        )
        .await
        .unwrap_or_else(|_| panic!("browse should succeed"));

        let names: Vec<_> = response
            .directories
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, vec!["repo"]);
    }

    #[tokio::test]
    async fn get_tree_hides_policy_filtered_entries() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        let repo_dir = user_root.join("repo");
        std::fs::create_dir_all(repo_dir.join("src")).expect("src dir should exist");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("hidden dir should exist");
        std::fs::create_dir_all(repo_dir.join("node_modules")).expect("node_modules should exist");
        std::fs::create_dir_all(repo_dir.join("target")).expect("target should exist");

        let Json(response) = get_tree(
            State(state),
            Some(current_user("alice", &user_root)),
            Query(TreeQuery {
                root: Some("repo".to_string()),
                depth: 3,
            }),
        )
        .await
        .unwrap_or_else(|_| panic!("tree should succeed"));

        let names: Vec<_> = response
            .entries
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, vec!["src"]);
    }

    #[tokio::test]
    async fn preview_file_serves_sandboxed_html_within_workspace() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        std::fs::create_dir_all(&user_root).expect("user root should exist");
        std::fs::write(
            user_root.join("pong.html"),
            "<!doctype html><html><body>Pong</body></html>",
        )
        .expect("html file should exist");

        let response = preview_file(
            State(state.clone()),
            Some(current_user("alice", &user_root)),
            Query(FileQuery {
                path: "pong.html".to_string(),
            }),
        )
        .await
        .expect("preview should succeed");

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
        let csp = response
            .headers()
            .get(axum::http::header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .expect("CSP header");
        assert!(csp.starts_with("sandbox"));
        assert!(!csp.contains("allow-same-origin"));

        let outside = temp_dir.join("outside.html");
        std::fs::write(&outside, "<h1>nope</h1>").expect("outside file");
        let rejected = preview_file(
            State(state),
            Some(current_user("alice", &user_root)),
            Query(FileQuery {
                path: outside.to_string_lossy().into_owned(),
            }),
        )
        .await;
        assert!(matches!(rejected, Err(AppError::BadRequest(_))));
    }

    #[tokio::test]
    async fn preview_file_serves_images_with_image_content_type() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        std::fs::create_dir_all(&user_root).expect("user root should exist");
        std::fs::write(
            user_root.join("gameplay-preview.gif"),
            b"GIF89a\x01\x00\x01\x00",
        )
        .expect("gif file should exist");
        std::fs::write(user_root.join("shot.png"), b"\x89PNG\r\n\x1a\n")
            .expect("png file should exist");

        let gif_resp = preview_file(
            State(state.clone()),
            Some(current_user("alice", &user_root)),
            Query(FileQuery {
                path: "gameplay-preview.gif".to_string(),
            }),
        )
        .await
        .expect("gif preview should succeed");
        assert_eq!(gif_resp.status(), axum::http::StatusCode::OK);
        assert_eq!(
            gif_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/gif")
        );

        let png_resp = preview_file(
            State(state),
            Some(current_user("alice", &user_root)),
            Query(FileQuery {
                path: "shot.png".to_string(),
            }),
        )
        .await
        .expect("png preview should succeed");
        assert_eq!(
            png_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/png")
        );
    }

    #[tokio::test]
    async fn preview_grant_serves_multi_file_html_pdf_zip_and_blocks_traversal() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("user");
        let gallery = user_root.join("reviews/walkthrough/walk-gallery");
        let views = user_root.join("reviews/walkthrough/views");
        std::fs::create_dir_all(&gallery).expect("gallery dir");
        std::fs::create_dir_all(&views).expect("views dir");
        std::fs::write(
            user_root.join("reviews/walkthrough/index.html"),
            "<html><img src=\"walk-gallery/routes.svg\"></html>",
        )
        .expect("index.html");
        std::fs::write(gallery.join("routes.svg"), "<svg></svg>").expect("routes.svg");
        std::fs::write(views.join("shot.jpg"), b"\xff\xd8\xff\xd9").expect("shot.jpg");
        std::fs::write(user_root.join("reviews/walkthrough.pdf"), b"%PDF-1.4\n%%EOF")
            .expect("pdf");
        std::fs::write(user_root.join("reviews/walkthrough.zip"), b"PK\x05\x06").expect("zip");
        std::fs::write(temp_dir.join("secret.txt"), "top secret").expect("outside");

        let Json(grant) = super::preview_grants::create_preview_grant(
            State(state.clone()),
            Some(current_user("alice", &user_root)),
            Json(super::preview_grants::PreviewGrantRequest {
                path: "reviews/walkthrough/index.html".to_string(),
                root_dir: Some(user_root.to_string_lossy().into_owned()),
            }),
        )
        .await
        .expect("grant should succeed");

        assert!(grant.url.starts_with(&format!("/api/files/view/{}/", grant.token)));
        assert_eq!(grant.content_type, "text/html; charset=utf-8");

        // Serve index.html, sibling SVG, and sibling JPEG through the same grant token.
        let html_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((
                grant.token.clone(),
                "reviews/walkthrough/index.html".to_string(),
            )),
            Query(super::preview_grants::ViewFileQuery::default()),
            axum::http::HeaderMap::new(),
        )
        .await
        .expect("html view should succeed");
        assert_eq!(
            html_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
        let html_csp = html_resp
            .headers()
            .get(axum::http::header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .expect("html csp");
        assert!(html_csp.contains("img-src 'self'"));

        let svg_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((
                grant.token.clone(),
                "reviews/walkthrough/walk-gallery/routes.svg".to_string(),
            )),
            Query(super::preview_grants::ViewFileQuery::default()),
            axum::http::HeaderMap::new(),
        )
        .await
        .expect("sibling svg should succeed");
        assert_eq!(
            svg_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/svg+xml; charset=utf-8")
        );

        let pdf_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "reviews/walkthrough.pdf".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            axum::http::HeaderMap::new(),
        )
        .await
        .expect("pdf should succeed");
        assert_eq!(
            pdf_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/pdf")
        );
        assert!(pdf_resp
            .headers()
            .get(axum::http::header::CONTENT_SECURITY_POLICY)
            .is_none());

        let zip_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "reviews/walkthrough.zip".to_string())),
            Query(super::preview_grants::ViewFileQuery {
                download: Some("1".to_string()),
                ..Default::default()
            }),
            axum::http::HeaderMap::new(),
        )
        .await
        .expect("zip download should succeed");
        assert_eq!(
            zip_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/zip")
        );
        assert_eq!(
            zip_resp
                .headers()
                .get(axum::http::header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            Some("attachment; filename=\"walkthrough.zip\"")
        );

        // Verify real URL query string deserialization (`?download=1`) through the Axum router.
        let router_download_resp = tower::ServiceExt::oneshot(
            super::public_view_router().with_state(state.clone()),
            axum::http::Request::builder()
                .uri(&grant.download_url)
                .body(axum::body::Body::empty())
                .expect("download request"),
        )
        .await
        .expect("router oneshot");
        assert_eq!(router_download_resp.status(), axum::http::StatusCode::OK);
        assert_eq!(
            router_download_resp
                .headers()
                .get(axum::http::header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            Some("attachment; filename=\"index.html\"")
        );

        let traversal = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "../secret.txt".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            axum::http::HeaderMap::new(),
        )
        .await;
        assert!(matches!(traversal, Err(AppError::BadRequest(_))));

        let invalid = super::preview_grants::serve_granted_file(
            State(state),
            axum::extract::Path(("pv_nonexistent".to_string(), "reviews/walkthrough.pdf".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            axum::http::HeaderMap::new(),
        )
        .await;
        assert!(matches!(invalid, Err(AppError::NotFound(_))));
    }

    #[tokio::test]
    async fn preview_grant_supports_byte_ranges_and_video_pdf_viewers() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("workspace");
        let reviews = user_root.join("reviews");
        std::fs::create_dir_all(&reviews).expect("reviews dir");
        std::fs::write(reviews.join("walk.mp4"), b"0123456789abcdef").expect("mp4");
        std::fs::write(reviews.join("report.pdf"), b"%PDF-1.4\n%%EOF").expect("pdf");

        let Json(grant) = super::preview_grants::create_preview_grant(
            State(state.clone()),
            Some(current_user("alice", &user_root)),
            Json(super::preview_grants::PreviewGrantRequest {
                path: "reviews/walk.mp4".to_string(),
                root_dir: Some(user_root.to_string_lossy().into_owned()),
            }),
        )
        .await
        .expect("video grant should succeed");

        // Closed byte range -> 206 Partial Content
        let mut closed_headers = axum::http::HeaderMap::new();
        closed_headers.insert(
            axum::http::header::RANGE,
            axum::http::HeaderValue::from_static("bytes=0-3"),
        );
        let partial = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "reviews/walk.mp4".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            closed_headers,
        )
        .await
        .expect("closed byte range");
        assert_eq!(partial.status(), axum::http::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            partial
                .headers()
                .get(axum::http::header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        assert_eq!(
            partial
                .headers()
                .get(axum::http::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 0-3/16")
        );
        let bytes = axum::body::to_bytes(partial.into_body(), 64)
            .await
            .expect("partial body");
        assert_eq!(&bytes[..], b"0123");

        // Open-ended byte range -> 206 Partial Content
        let mut open_headers = axum::http::HeaderMap::new();
        open_headers.insert(
            axum::http::header::RANGE,
            axum::http::HeaderValue::from_static("bytes=10-"),
        );
        let open_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "reviews/walk.mp4".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            open_headers,
        )
        .await
        .expect("open byte range");
        assert_eq!(open_resp.status(), axum::http::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            open_resp
                .headers()
                .get(axum::http::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 10-15/16")
        );
        let open_bytes = axum::body::to_bytes(open_resp.into_body(), 64)
            .await
            .expect("open body");
        assert_eq!(&open_bytes[..], b"abcdef");

        // Suffix byte range -> 206 Partial Content
        let mut suffix_headers = axum::http::HeaderMap::new();
        suffix_headers.insert(
            axum::http::header::RANGE,
            axum::http::HeaderValue::from_static("bytes=-4"),
        );
        let suffix_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "reviews/walk.mp4".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            suffix_headers,
        )
        .await
        .expect("suffix byte range");
        assert_eq!(suffix_resp.status(), axum::http::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            suffix_resp
                .headers()
                .get(axum::http::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 12-15/16")
        );
        let suffix_bytes = axum::body::to_bytes(suffix_resp.into_body(), 64)
            .await
            .expect("suffix body");
        assert_eq!(&suffix_bytes[..], b"cdef");

        // Out-of-bounds range -> 416 Range Not Satisfiable
        let mut oob_headers = axum::http::HeaderMap::new();
        oob_headers.insert(
            axum::http::header::RANGE,
            axum::http::HeaderValue::from_static("bytes=9999-"),
        );
        let oob_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "reviews/walk.mp4".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            oob_headers,
        )
        .await
        .expect("oob range returns 416 response");
        assert_eq!(
            oob_resp.status(),
            axum::http::StatusCode::RANGE_NOT_SATISFIABLE
        );
        assert_eq!(
            oob_resp
                .headers()
                .get(axum::http::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes */16")
        );

        // Video HTML5 viewer shell
        let video_viewer = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "reviews/walk.mp4".to_string())),
            Query(super::preview_grants::ViewFileQuery {
                viewer: Some("video".to_string()),
                ..Default::default()
            }),
            axum::http::HeaderMap::new(),
        )
        .await
        .expect("video viewer html");
        assert_eq!(video_viewer.status(), axum::http::StatusCode::OK);
        assert_eq!(
            video_viewer
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
        let video_html = String::from_utf8(
            axum::body::to_bytes(video_viewer.into_body(), 64 * 1024)
                .await
                .expect("video html body")
                .to_vec(),
        )
        .expect("utf8 video html");
        assert!(video_html.contains("<video"));
        assert!(video_html.contains("<source src=\""));

        // APK streaming download + resumable ?download=1 Range support
        let apk_bytes = vec![0x50u8, 0x4b, 0x03, 0x04, 0x14, 0x00, 0x08, 0x00, 0xde, 0xad, 0xbe, 0xef];
        std::fs::write(reviews.join("app-release.apk"), &apk_bytes).expect("apk");
        let Json(apk_grant) = super::preview_grants::create_preview_grant(
            State(state.clone()),
            Some(current_user("alice", &user_root)),
            Json(super::preview_grants::PreviewGrantRequest {
                path: "reviews/app-release.apk".to_string(),
                root_dir: Some(user_root.to_string_lossy().into_owned()),
            }),
        )
        .await
        .expect("apk grant should succeed");
        assert_eq!(
            apk_grant.content_type,
            "application/vnd.android.package-archive"
        );

        let mut resume_headers = axum::http::HeaderMap::new();
        resume_headers.insert(
            axum::http::header::RANGE,
            axum::http::HeaderValue::from_static("bytes=4-"),
        );
        let apk_resume = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((apk_grant.token, "reviews/app-release.apk".to_string())),
            Query(super::preview_grants::ViewFileQuery {
                download: Some("1".to_string()),
                ..Default::default()
            }),
            resume_headers,
        )
        .await
        .expect("resumable apk download");
        assert_eq!(apk_resume.status(), axum::http::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            apk_resume
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/vnd.android.package-archive")
        );
        assert_eq!(
            apk_resume
                .headers()
                .get(axum::http::header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            Some("attachment; filename=\"app-release.apk\"")
        );
        assert_eq!(
            apk_resume
                .headers()
                .get(axum::http::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 4-11/12")
        );
        let resumed_bytes = axum::body::to_bytes(apk_resume.into_body(), 64)
            .await
            .expect("apk resumed bytes");
        assert_eq!(&resumed_bytes[..], &apk_bytes[4..]);

        // PDF viewer HTML shell (falls back cleanly on minimal dummy PDF)
        let pdf_viewer = super::preview_grants::serve_granted_file(
            State(state),
            axum::extract::Path((grant.token, "reviews/report.pdf".to_string())),
            Query(super::preview_grants::ViewFileQuery {
                viewer: Some("pdf".to_string()),
                ..Default::default()
            }),
            axum::http::HeaderMap::new(),
        )
        .await
        .expect("pdf viewer html");
        assert_eq!(pdf_viewer.status(), axum::http::StatusCode::OK);
        assert_eq!(
            pdf_viewer
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn preview_grant_allows_mounted_workspace_symlink_and_blocks_escape() {
        let (state, temp_dir) = create_test_state();
        let user_root = temp_dir.join("home");
        let data_mount = temp_dir.join("mnt-data-work");
        let project = data_mount.join("Games/sd-prototype");
        let review_dir = project.join("reviews/walkthrough");
        std::fs::create_dir_all(&user_root).expect("home dir");
        std::fs::create_dir_all(&review_dir).expect("review dir");
        std::os::unix::fs::symlink(&data_mount, user_root.join("Work")).expect("Work symlink");
        std::fs::write(review_dir.join("index.html"), "<html>ok</html>").expect("index.html");
        std::fs::write(project.join("reviews/report.pdf"), b"%PDF-1.4\n%%EOF").expect("pdf");

        let outside = temp_dir.join("outside-secret");
        std::fs::create_dir_all(&outside).expect("outside dir");
        std::fs::write(outside.join("secret.txt"), "nope").expect("secret");
        std::os::unix::fs::symlink(&outside, project.join("escape")).expect("escape symlink");

        let symlinked_project = user_root.join("Work/Games/sd-prototype");
        let symlinked_html = symlinked_project.join("reviews/walkthrough/index.html");

        let Json(grant) = super::preview_grants::create_preview_grant(
            State(state.clone()),
            Some(current_user("alice", &user_root)),
            Json(super::preview_grants::PreviewGrantRequest {
                path: symlinked_html.to_string_lossy().into_owned(),
                root_dir: Some(symlinked_project.to_string_lossy().into_owned()),
            }),
        )
        .await
        .expect("mounted symlink preview grant should succeed");

        assert!(grant.url.ends_with("/reviews/walkthrough/index.html"));

        let html_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((
                grant.token.clone(),
                "reviews/walkthrough/index.html".to_string(),
            )),
            Query(super::preview_grants::ViewFileQuery::default()),
            axum::http::HeaderMap::new(),
        )
        .await
        .expect("granted html should serve");
        assert_eq!(html_resp.status(), axum::http::StatusCode::OK);

        let pdf_resp = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "reviews/report.pdf".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            axum::http::HeaderMap::new(),
        )
        .await
        .expect("sibling pdf should serve");
        assert_eq!(pdf_resp.status(), axum::http::StatusCode::OK);

        let escape = super::preview_grants::serve_granted_file(
            State(state.clone()),
            axum::extract::Path((grant.token.clone(), "escape/secret.txt".to_string())),
            Query(super::preview_grants::ViewFileQuery::default()),
            axum::http::HeaderMap::new(),
        )
        .await;
        assert!(matches!(escape, Err(AppError::BadRequest(_))));

        let nested_grant = super::preview_grants::create_preview_grant(
            State(state),
            Some(current_user("alice", &user_root)),
            Json(super::preview_grants::PreviewGrantRequest {
                path: symlinked_project
                    .join("escape/secret.txt")
                    .to_string_lossy()
                    .into_owned(),
                root_dir: Some(symlinked_project.to_string_lossy().into_owned()),
            }),
        )
        .await;
        assert!(matches!(nested_grant, Err(AppError::BadRequest(_))));
    }
}
