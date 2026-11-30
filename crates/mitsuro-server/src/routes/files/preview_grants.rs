//! Scoped, expiring capability grants for multi-file HTML previews and binary
//! downloads (PDFs, ZIPs, images, route galleries).
//!
//! Mobile WebViews and native external viewers (Android/iOS PDF viewers,
//! system browsers) cannot attach `Authorization: Bearer` headers to relative
//! subresources (`<img src="...">`, `<a href="route-01.html">`) or external
//! download intents. Authenticated clients call `POST /api/files/preview-grant`
//! to mint a short-lived opaque token (`pv_<hex>`) strictly jailed to a
//! verified workspace directory, then load `/api/files/view/:token/*rel_path`.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use axum::{
    extract::{Path as AxumPath, Query, State},
    http::{header, HeaderValue, Response, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};
use tokio::fs;
use uuid::Uuid;

use super::policy::FilesPolicy;
use super::workspace::{preview_content_type, resolve_file_path};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::routes::session_access::request_workspace_scope;
use crate::utils::paths::validate_path_within;
use crate::utils::workspace::resolve_scoped_workspace_path;
use crate::AppState;

const GRANT_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_GRANTS: usize = 512;

/// Content Security Policy for multi-file HTML workspace previews.
/// Allows relative images, SVGs, CSS, and inline scripts within the granted
/// workspace origin while blocking cross-origin requests and framing elsewhere.
const HTML_VIEW_CSP: &str =
    "default-src 'self' 'unsafe-inline' data: blob:; img-src 'self' data: blob:; media-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; frame-ancestors 'self'; base-uri 'self'";

#[derive(Debug, Clone)]
struct PreviewGrant {
    mount_root: PathBuf,
    created_at: Instant,
    expires_at: Instant,
}

#[derive(Debug, Default)]
pub struct FilePreviewGrantStore {
    grants: RwLock<HashMap<String, PreviewGrant>>,
}

impl FilePreviewGrantStore {
    pub fn mint(&self, mount_root: PathBuf) -> String {
        let now = Instant::now();
        let token = format!("pv_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let grant = PreviewGrant {
            mount_root,
            created_at: now,
            expires_at: now + GRANT_TTL,
        };

        if let Ok(mut guard) = self.grants.write() {
            guard.retain(|_, existing| existing.expires_at > now);
            while guard.len() >= MAX_GRANTS {
                let oldest_key = guard
                    .iter()
                    .min_by_key(|(_, existing)| existing.created_at)
                    .map(|(k, _)| k.clone());
                match oldest_key {
                    Some(key) => {
                        guard.remove(&key);
                    }
                    None => break,
                }
            }
            guard.insert(token.clone(), grant);
        }
        token
    }

    pub fn lookup(&self, token: &str) -> Option<PathBuf> {
        let now = Instant::now();
        let guard = self.grants.read().ok()?;
        let grant = guard.get(token)?;
        if grant.expires_at <= now {
            return None;
        }
        Some(grant.mount_root.clone())
    }
}

#[derive(Debug, Deserialize)]
pub struct PreviewGrantRequest {
    pub path: String,
    #[serde(default)]
    pub root_dir: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PreviewGrantResponse {
    pub token: String,
    pub url: String,
    pub download_url: String,
    pub content_type: String,
    pub file_name: String,
    pub size: u64,
}

#[derive(Debug, Deserialize, Default)]
pub struct ViewFileQuery {
    #[serde(default)]
    pub download: Option<String>,
}

impl ViewFileQuery {
    pub(super) fn wants_download(&self) -> bool {
        matches!(
            self.download
                .as_deref()
                .map(|value| value.trim().to_ascii_lowercase())
                .as_deref(),
            Some("1" | "true" | "yes")
        )
    }
}

/// Authenticated endpoint: validate a workspace file and mint a scoped,
/// path-hierarchical preview URL under `/api/files/view/:token/*rel_path`.
pub(super) async fn create_preview_grant(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<PreviewGrantRequest>,
) -> Result<Json<PreviewGrantResponse>, AppError> {
    let policy = FilesPolicy::default();
    let requested_path = resolve_file_path(&state, user.as_ref(), Some(req.path.as_str()))?;

    let metadata = fs::metadata(&requested_path).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound(format!("File not found: {}", req.path))
        } else {
            AppError::Internal(format!("Failed to read file metadata: {}", e))
        }
    })?;
    if metadata.is_dir() {
        return Err(AppError::BadRequest(format!(
            "Path is a directory: {}",
            req.path
        )));
    }
    if policy.exceeds_text_file_limit(metadata.len()) {
        return Err(AppError::BadRequest(policy.read_limit_error()));
    }

    let canonical_file = fs::canonicalize(&requested_path)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to canonicalize file: {}", e)))?;

    let workspace_scope = request_workspace_scope(&state, user.as_ref());
    validate_path_within(&workspace_scope.allowed_root, &canonical_file)?;

    // Choose the tightest safe mount root that still contains relative siblings
    // (e.g. `walkthrough/walk-gallery/route-01-1.html` -> `../views/r01.jpg`).
    let requested_root = req.root_dir.as_deref().and_then(|root| {
        let resolved = resolve_scoped_workspace_path(
            Some(root),
            &workspace_scope.base_dir,
            &workspace_scope.allowed_root,
        )
        .ok()?;
        let canonical = std::fs::canonicalize(resolved).ok()?;
        validate_path_within(&workspace_scope.allowed_root, &canonical)
            .ok()
            .map(|()| canonical)
    });

    let mount_root = if let Some(root) =
        requested_root.filter(|root| canonical_file.starts_with(root))
    {
        root
    } else if let Ok(base) = fs::canonicalize(&workspace_scope.base_dir).await {
        if validate_path_within(&workspace_scope.allowed_root, &base).is_ok()
            && canonical_file.starts_with(&base)
        {
            base
        } else {
            canonical_file
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| canonical_file.clone())
        }
    } else {
        canonical_file
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| canonical_file.clone())
    };

    let rel_path = canonical_file
        .strip_prefix(&mount_root)
        .map_err(|_| AppError::BadRequest("Unable to resolve relative preview path".to_string()))?;

    let encoded_rel = encode_relative_url_path(rel_path);
    let token = state.file_preview_grants.mint(mount_root);
    let url = format!("/api/files/view/{token}/{encoded_rel}");
    let download_url = format!("{url}?download=1");
    let content_type = preview_content_type(&canonical_file).to_string();
    let file_name = canonical_file
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file")
        .to_string();

    Ok(Json(PreviewGrantResponse {
        token,
        url,
        download_url,
        content_type,
        file_name,
        size: metadata.len(),
    }))
}

/// Capability-authenticated static file handler for workspace previews and
/// binary downloads (`GET /api/files/view/:token/*rel_path`).
pub(super) async fn serve_granted_file(
    State(state): State<AppState>,
    AxumPath((token, rel_path)): AxumPath<(String, String)>,
    Query(query): Query<ViewFileQuery>,
) -> Result<Response<axum::body::Body>, AppError> {
    let mount_root = state
        .file_preview_grants
        .lookup(&token)
        .ok_or_else(|| AppError::NotFound("Preview link expired or invalid".to_string()))?;

    let candidate = join_safe_relative_path(&mount_root, &rel_path)?;
    let canonical_target = fs::canonicalize(&candidate).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound("Preview file not found".to_string())
        } else {
            AppError::Internal(format!("Failed to access preview file: {}", e))
        }
    })?;

    if !canonical_target.starts_with(&mount_root) {
        return Err(AppError::BadRequest(
            "Requested file is outside the granted workspace scope".to_string(),
        ));
    }

    let metadata = fs::metadata(&canonical_target)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to read file metadata: {}", e)))?;
    if metadata.is_dir() {
        return Err(AppError::BadRequest("Path is a directory".to_string()));
    }

    let policy = FilesPolicy::default();
    if policy.exceeds_text_file_limit(metadata.len()) {
        return Err(AppError::BadRequest(policy.read_limit_error()));
    }

    let bytes = fs::read(&canonical_target)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to read file: {}", e)))?;

    let content_type = preview_content_type(&canonical_target);
    let is_html = content_type.starts_with("text/html");
    let file_name = canonical_target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static(content_type))
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );

    let wants_download = query.wants_download();
    if is_html && !wants_download {
        builder = builder.header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(HTML_VIEW_CSP),
        );
    }

    if wants_download {
        let safe_name = sanitize_content_disposition_filename(file_name);
        if let Ok(header_value) =
            HeaderValue::from_str(&format!("attachment; filename=\"{safe_name}\""))
        {
            builder = builder.header(header::CONTENT_DISPOSITION, header_value);
        }
    } else if content_type == "application/pdf" {
        let safe_name = sanitize_content_disposition_filename(file_name);
        if let Ok(header_value) = HeaderValue::from_str(&format!("inline; filename=\"{safe_name}\""))
        {
            builder = builder.header(header::CONTENT_DISPOSITION, header_value);
        }
    }

    builder
        .body(axum::body::Body::from(bytes))
        .map_err(|e| AppError::Internal(format!("Failed to build preview response: {}", e)))
}

fn join_safe_relative_path(mount_root: &Path, rel_path: &str) -> Result<PathBuf, AppError> {
    if rel_path.contains('\0') {
        return Err(AppError::BadRequest("Invalid file path".to_string()));
    }
    let trimmed = rel_path.trim_start_matches('/');
    if trimmed.is_empty() {
        return Err(AppError::BadRequest("Empty file path".to_string()));
    }

    let mut out = mount_root.to_path_buf();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::BadRequest(
                    "Path traversal is not permitted".to_string(),
                ));
            }
        }
    }
    Ok(out)
}

fn encode_relative_url_path(rel_path: &Path) -> String {
    rel_path
        .components()
        .filter_map(|component| match component {
            Component::Normal(segment) => Some(percent_encode_segment(&segment.to_string_lossy())),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn percent_encode_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(*byte as char);
        } else {
            encoded.push_str(&format!("%{:02X}", byte));
        }
    }
    encoded
}

fn sanitize_content_disposition_filename(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control() && !matches!(*ch, '"' | '\\' | '/' | '\r' | '\n'))
        .collect::<String>()
        .trim()
        .to_string()
}
