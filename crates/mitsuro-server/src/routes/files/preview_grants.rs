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
    http::{header, HeaderMap, HeaderValue, Response, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;

use super::workspace::{preview_content_type, resolve_file_path};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::routes::session_access::request_workspace_scope;
use crate::utils::paths::validate_path_within;
use crate::utils::workspace::resolve_scoped_workspace_path;
use crate::AppState;

const GRANT_TTL: Duration = Duration::from_secs(2 * 60 * 60);
const MAX_GRANTS: usize = 512;
const MAX_PREVIEW_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const MAX_MEDIA_OPEN_RANGE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PDF_VIEWER_PAGES: u32 = 300;
const PDF_RENDER_TIMEOUT: Duration = Duration::from_secs(15);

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
    #[serde(default)]
    pub viewer: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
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

    pub(super) fn viewer_kind(&self) -> Option<&str> {
        self.viewer
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
}

/// Authenticated endpoint: validate a workspace file and mint a scoped,
/// path-hierarchical preview URL under `/api/files/view/:token/*rel_path`.
pub(super) async fn create_preview_grant(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<PreviewGrantRequest>,
) -> Result<Json<PreviewGrantResponse>, AppError> {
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
    if metadata.len() > MAX_PREVIEW_FILE_BYTES {
        return Err(AppError::BadRequest(format!(
            "File exceeds maximum preview size of {}MB",
            MAX_PREVIEW_FILE_BYTES / (1024 * 1024)
        )));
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

/// Capability-authenticated static file handler for workspace previews,
/// in-app media/PDF viewers, Range streaming, and binary downloads
/// (`GET /api/files/view/:token/*rel_path`).
pub(super) async fn serve_granted_file(
    State(state): State<AppState>,
    AxumPath((token, rel_path)): AxumPath<(String, String)>,
    Query(query): Query<ViewFileQuery>,
    headers: HeaderMap,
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

    let total_size = metadata.len();
    if total_size > MAX_PREVIEW_FILE_BYTES {
        return Err(AppError::BadRequest(format!(
            "File exceeds maximum preview size of {}MB",
            MAX_PREVIEW_FILE_BYTES / (1024 * 1024)
        )));
    }

    let content_type = preview_content_type(&canonical_target);
    let file_name = canonical_target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    let encoded_name = percent_encode_segment(file_name);

    // Server-rendered single PDF page (`?page=N`) for in-app Android/Desktop viewing.
    if let Some(page) = query.page {
        if content_type != "application/pdf" {
            return Err(AppError::BadRequest(
                "Page rendering is only supported for PDF files".to_string(),
            ));
        }
        return serve_rendered_pdf_page(&canonical_target, page).await;
    }

    // Built-in self-contained in-app HTML viewers (`?viewer=pdf`, `?viewer=video`).
    if !query.wants_download() {
        if let Some(viewer) = query.viewer_kind() {
            match viewer.to_ascii_lowercase().as_str() {
                "pdf" if content_type == "application/pdf" => {
                    return serve_pdf_viewer_html(&canonical_target, file_name, &encoded_name)
                        .await;
                }
                "video" if content_type.starts_with("video/") => {
                    return serve_video_viewer_html(file_name, &encoded_name, content_type);
                }
                _ => {}
            }
        }
    }

    let wants_download = query.wants_download();
    let is_html = content_type.starts_with("text/html");

    // Support HTTP byte Range requests (`206 Partial Content`) for both media
    // scrubbing (`<video>`) and resumable multi-GB file/APK downloads (`?download=1`).
    if let Some(range_header) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if total_size > 0 {
            let cap_open_range =
                !wants_download && (content_type.starts_with("video/") || content_type.starts_with("audio/"));
            return serve_byte_range(
                &canonical_target,
                total_size,
                content_type,
                file_name,
                wants_download,
                cap_open_range,
                range_header,
            )
            .await;
        }
    }

    let file = fs::File::open(&canonical_target)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to open file: {}", e)))?;

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static(content_type))
        .header(header::CONTENT_LENGTH, total_size)
        .header(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"))
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );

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
        .body(stream_file_slice(file, total_size))
        .map_err(|e| AppError::Internal(format!("Failed to build preview response: {}", e)))
}

fn stream_file_slice(file: fs::File, total_bytes: u64) -> axum::body::Body {
    let stream = futures::stream::try_unfold((file, total_bytes), |(mut file, remaining)| async move {
        if remaining == 0 {
            return Ok::<_, std::io::Error>(None);
        }
        let to_read = (remaining as usize).min(STREAM_CHUNK_BYTES);
        let mut buf = vec![0u8; to_read];
        let n = file.read(&mut buf).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.truncate(n);
        Ok(Some((buf, (file, remaining.saturating_sub(n as u64)))))
    });
    axum::body::Body::from_stream(stream)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParsedRange {
    Satisfiable { start: u64, end: u64 },
    Unsatisfiable,
}

fn parse_single_byte_range(
    raw: &str,
    total_size: u64,
    cap_open_range: bool,
) -> Option<ParsedRange> {
    if total_size == 0 {
        return Some(ParsedRange::Unsatisfiable);
    }
    let spec = raw.trim().strip_prefix("bytes=")?.trim();
    if spec.contains(',') {
        return None;
    }
    let (start_str, end_str) = spec.split_once('-')?;
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        let suffix: u64 = end_str.parse().ok()?;
        if suffix == 0 {
            return Some(ParsedRange::Unsatisfiable);
        }
        let start = total_size.saturating_sub(suffix);
        return Some(ParsedRange::Satisfiable {
            start,
            end: total_size - 1,
        });
    }

    let start: u64 = start_str.parse().ok()?;
    if start >= total_size {
        return Some(ParsedRange::Unsatisfiable);
    }

    let end = if end_str.is_empty() {
        if cap_open_range {
            start
                .saturating_add(MAX_MEDIA_OPEN_RANGE_CHUNK_BYTES)
                .saturating_sub(1)
                .min(total_size - 1)
        } else {
            total_size - 1
        }
    } else {
        let requested_end: u64 = end_str.parse().ok()?;
        if requested_end < start {
            return Some(ParsedRange::Unsatisfiable);
        }
        requested_end.min(total_size - 1)
    };

    Some(ParsedRange::Satisfiable { start, end })
}

async fn serve_byte_range(
    path: &Path,
    total_size: u64,
    content_type: &'static str,
    file_name: &str,
    wants_download: bool,
    cap_open_range: bool,
    range_header: &str,
) -> Result<Response<axum::body::Body>, AppError> {
    match parse_single_byte_range(range_header, total_size, cap_open_range) {
        Some(ParsedRange::Satisfiable { start, end }) => {
            let slice_len = end - start + 1;
            let mut file = fs::File::open(path)
                .await
                .map_err(|e| AppError::Internal(format!("Failed to open file for range: {}", e)))?;
            file.seek(std::io::SeekFrom::Start(start))
                .await
                .map_err(|e| AppError::Internal(format!("Failed to seek file: {}", e)))?;

            let mut builder = Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, HeaderValue::from_static(content_type))
                .header(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"))
                .header(header::CONTENT_LENGTH, slice_len)
                .header(
                    header::CONTENT_RANGE,
                    HeaderValue::from_str(&format!("bytes {start}-{end}/{total_size}"))
                        .map_err(|e| AppError::Internal(format!("Invalid content-range: {}", e)))?,
                )
                .header(
                    header::X_CONTENT_TYPE_OPTIONS,
                    HeaderValue::from_static("nosniff"),
                )
                .header(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, no-store"),
                );

            if wants_download {
                let safe_name = sanitize_content_disposition_filename(file_name);
                if let Ok(header_value) =
                    HeaderValue::from_str(&format!("attachment; filename=\"{safe_name}\""))
                {
                    builder = builder.header(header::CONTENT_DISPOSITION, header_value);
                }
            }

            builder
                .body(stream_file_slice(file, slice_len))
                .map_err(|e| AppError::Internal(format!("Failed to build range response: {}", e)))
        }
        Some(ParsedRange::Unsatisfiable) => Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"))
            .header(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{total_size}"))
                    .map_err(|e| AppError::Internal(format!("Invalid content-range: {}", e)))?,
            )
            .body(axum::body::Body::empty())
            .map_err(|e| AppError::Internal(format!("Failed to build 416 response: {}", e))),
        None => {
            let bytes = fs::read(path)
                .await
                .map_err(|e| AppError::Internal(format!("Failed to read file: {}", e)))?;
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, HeaderValue::from_static(content_type))
                .header(header::CONTENT_LENGTH, bytes.len())
                .header(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"))
                .header(
                    header::X_CONTENT_TYPE_OPTIONS,
                    HeaderValue::from_static("nosniff"),
                )
                .header(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, no-store"),
                )
                .body(axum::body::Body::from(bytes))
                .map_err(|e| AppError::Internal(format!("Failed to build response: {}", e)))
        }
    }
}

async fn probe_pdf_page_count(pdf_path: &Path) -> Option<u32> {
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("pdfinfo")
            .arg(pdf_path)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("Pages:") {
            if let Ok(pages) = rest.trim().parse::<u32>() {
                if pages > 0 {
                    return Some(pages.min(MAX_PDF_VIEWER_PAGES));
                }
            }
        }
    }
    None
}

async fn serve_rendered_pdf_page(
    pdf_path: &Path,
    page: u32,
) -> Result<Response<axum::body::Body>, AppError> {
    if page == 0 || page > MAX_PDF_VIEWER_PAGES {
        return Err(AppError::BadRequest(format!(
            "PDF page must be between 1 and {MAX_PDF_VIEWER_PAGES}"
        )));
    }
    let page_str = page.to_string();
    let output = tokio::time::timeout(
        PDF_RENDER_TIMEOUT,
        tokio::process::Command::new("pdftoppm")
            .args([
                "-jpeg",
                "-jpegopt",
                "quality=88",
                "-r",
                "150",
                "-f",
                &page_str,
                "-l",
                &page_str,
                "-singlefile",
            ])
            .arg(pdf_path)
            .output(),
    )
    .await
    .map_err(|_| AppError::Internal("PDF page render timed out".to_string()))?
    .map_err(|e| AppError::Internal(format!("PDF renderer unavailable: {}", e)))?;

    if !output.status.success() || output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::NotFound(format!(
            "Could not render PDF page {page}: {}",
            stderr.trim()
        )));
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"))
        .header(header::CONTENT_LENGTH, output.stdout.len())
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=300"),
        )
        .body(axum::body::Body::from(output.stdout))
        .map_err(|e| AppError::Internal(format!("Failed to build PDF page response: {}", e)))
}

async fn serve_pdf_viewer_html(
    pdf_path: &Path,
    file_name: &str,
    encoded_name: &str,
) -> Result<Response<axum::body::Body>, AppError> {
    let safe_title = escape_html(file_name);
    let page_count = probe_pdf_page_count(pdf_path).await;

    let html = if let Some(total_pages) = page_count {
        let mut pages_markup = String::with_capacity((total_pages as usize) * 140);
        for page in 1..=total_pages {
            let loading = if page <= 2 { "eager" } else { "lazy" };
            pages_markup.push_str(&format!(
                "<section class=\"page\" data-page=\"{page}\" id=\"p-{page}\">\
                 <div class=\"page-badge\">Page {page} / {total_pages}</div>\
                 <img src=\"{encoded_name}?page={page}\" loading=\"{loading}\" decoding=\"async\" alt=\"Page {page}\" />\
                 </section>\n"
            ));
        }
        format!(
            r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=5, user-scalable=yes" />
<title>{safe_title}</title>
<style>
  :root {{ color-scheme: dark; }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; background: #0d1016; color: #e5e7eb; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }}
  .bar {{ position: sticky; top: 0; z-index: 20; display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 14px; background: rgba(15, 19, 27, 0.92); backdrop-filter: blur(12px); border-bottom: 1px solid rgba(255,255,255,0.08); }}
  .title {{ font-size: 13px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; max-width: 45vw; }}
  .controls {{ display: flex; align-items: center; gap: 6px; flex-shrink: 0; }}
  .pill {{ font-size: 12px; color: #cbd5e1; padding: 4px 8px; border-radius: 999px; background: rgba(255,255,255,0.06); font-variant-numeric: tabular-nums; }}
  button {{ appearance: none; border: 1px solid rgba(255,255,255,0.14); background: rgba(255,255,255,0.06); color: #f8fafc; border-radius: 8px; padding: 5px 10px; font-size: 12px; font-weight: 600; cursor: pointer; }}
  button:active {{ opacity: 0.7; }}
  main {{ display: flex; flex-direction: column; align-items: center; gap: 16px; padding: 14px 10px 40px; }}
  .page {{ width: min(100%, var(--page-width, 960px)); background: #161b24; border-radius: 10px; overflow: hidden; border: 1px solid rgba(255,255,255,0.07); box-shadow: 0 8px 24px rgba(0,0,0,0.35); }}
  .page-badge {{ padding: 6px 10px; font-size: 11px; color: #94a3b8; border-bottom: 1px solid rgba(255,255,255,0.06); display: flex; justify-content: space-between; }}
  .page img {{ display: block; width: 100%; height: auto; background: #ffffff; min-height: 180px; }}
</style>
</head>
<body>
  <header class="bar">
    <div class="title">{safe_title}</div>
    <div class="controls">
      <button type="button" id="prevBtn" aria-label="Previous page">Prev</button>
      <span class="pill" id="indicator">1 / {total_pages}</span>
      <button type="button" id="nextBtn" aria-label="Next page">Next</button>
      <button type="button" id="zoomOut" aria-label="Zoom out">-</button>
      <button type="button" id="zoomIn" aria-label="Zoom in">+</button>
    </div>
  </header>
  <main id="pages">{pages_markup}</main>
  <script>
    (function() {{
      var total = {total_pages};
      var current = 1;
      var zoom = 100;
      var indicator = document.getElementById('indicator');
      var main = document.getElementById('pages');
      function updateIndicator(p) {{
        current = Math.max(1, Math.min(total, p));
        indicator.textContent = current + ' / ' + total;
      }}
      function jump(p) {{
        updateIndicator(p);
        var el = document.getElementById('p-' + current);
        if (el) el.scrollIntoView({{ behavior: 'smooth', block: 'start' }});
      }}
      function applyZoom(next) {{
        zoom = Math.max(60, Math.min(220, next));
        main.style.setProperty('--page-width', Math.round(960 * zoom / 100) + 'px');
      }}
      document.getElementById('prevBtn').addEventListener('click', function() {{ jump(current - 1); }});
      document.getElementById('nextBtn').addEventListener('click', function() {{ jump(current + 1); }});
      document.getElementById('zoomOut').addEventListener('click', function() {{ applyZoom(zoom - 20); }});
      document.getElementById('zoomIn').addEventListener('click', function() {{ applyZoom(zoom + 20); }});
      if ('IntersectionObserver' in window) {{
        var observer = new IntersectionObserver(function(entries) {{
          var best = null;
          for (var i = 0; i < entries.length; i++) {{
            if (entries[i].isIntersecting && (!best || entries[i].intersectionRatio > best.intersectionRatio)) {{
              best = entries[i];
            }}
          }}
          if (best) updateIndicator(parseInt(best.target.getAttribute('data-page') || '1', 10));
        }}, {{ threshold: [0.2, 0.5, 0.8] }});
        document.querySelectorAll('.page').forEach(function(el) {{ observer.observe(el); }});
      }}
    }})();
  </script>
</body>
</html>"#
        )
    } else {
        format!(
            r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{safe_title}</title>
<style>
  html, body {{ margin: 0; height: 100%; background: #0d1016; color: #e5e7eb; font-family: -apple-system, BlinkMacSystemFont, sans-serif; }}
  embed, iframe {{ width: 100%; height: 100%; border: 0; display: block; }}
</style>
</head>
<body>
  <embed src="{encoded_name}" type="application/pdf" />
</body>
</html>"#
        )
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )
        .header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(HTML_VIEW_CSP),
        )
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        )
        .body(axum::body::Body::from(html))
        .map_err(|e| AppError::Internal(format!("Failed to build PDF viewer HTML: {}", e)))
}

fn serve_video_viewer_html(
    file_name: &str,
    encoded_name: &str,
    content_type: &str,
) -> Result<Response<axum::body::Body>, AppError> {
    let safe_title = escape_html(file_name);
    let safe_mime = escape_html(content_type);
    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=3, user-scalable=yes" />
<title>{safe_title}</title>
<style>
  :root {{ color-scheme: dark; }}
  * {{ box-sizing: border-box; }}
  html, body {{ margin: 0; min-height: 100%; background: #090b10; color: #e5e7eb; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; display: flex; flex-direction: column; }}
  .stage {{ flex: 1; display: flex; align-items: center; justify-content: center; padding: 12px; min-height: 100vh; }}
  video {{ width: 100%; max-width: 1280px; max-height: 92vh; border-radius: 10px; background: #000000; box-shadow: 0 12px 32px rgba(0,0,0,0.55); outline: none; }}
</style>
</head>
<body>
  <div class="stage">
    <video controls playsinline webkit-playsinline preload="metadata">
      <source src="{encoded_name}" type="{safe_mime}" />
    </video>
  </div>
</body>
</html>"#
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )
        .header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(HTML_VIEW_CSP),
        )
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        )
        .body(axum::body::Body::from(html))
        .map_err(|e| AppError::Internal(format!("Failed to build video viewer HTML: {}", e)))
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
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
