use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::{
    extract::{Query, State},
    http::{header, HeaderValue, Response, StatusCode},
    Json,
};
use tokio::fs;

use super::super::session_access::request_workspace_scope;
use super::policy::FilesPolicy;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::types::{
    FileQuery, FileResponse, FileWriteRequest, FileWriteResponse, TreeEntry, TreeQuery,
    TreeResponse,
};
use crate::utils::workspace::resolve_scoped_workspace_path;
use crate::AppState;

const FILE_PREVIEW_SANDBOX_CSP: &str =
    "sandbox allow-forms allow-modals allow-pointer-lock allow-scripts";

pub(super) async fn preview_file(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<FileQuery>,
) -> Result<Response<axum::body::Body>, AppError> {
    let policy = FilesPolicy::default();
    let path = resolve_file_path(&state, user.as_ref(), Some(query.path.as_str()))?;

    let metadata = fs::metadata(&path).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound(format!("File not found: {}", query.path))
        } else {
            AppError::Internal(format!("Failed to read file metadata: {}", e))
        }
    })?;

    if metadata.is_dir() {
        return Err(AppError::BadRequest(format!(
            "Path is a directory: {}",
            query.path
        )));
    }

    if policy.exceeds_text_file_limit(metadata.len()) {
        return Err(AppError::BadRequest(policy.read_limit_error()));
    }

    let bytes = fs::read(&path)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to read file: {}", e)))?;

    let content_type = preview_content_type(&path);
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static(content_type))
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    if content_type.starts_with("text/html") || content_type.starts_with("image/svg+xml") {
        builder = builder.header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(FILE_PREVIEW_SANDBOX_CSP),
        );
    }

    builder
        .body(axum::body::Body::from(bytes))
        .map_err(|e| AppError::Internal(format!("Failed to build preview response: {}", e)))
}

pub(super) fn preview_content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("pdf") => "application/pdf",
        Some("apk") => "application/vnd.android.package-archive",
        Some("aab" | "ipa" | "appimage" | "deb" | "rpm" | "exe" | "msi" | "bin" | "iso" | "img"
            | "pck" | "wasm" | "so" | "dylib" | "dll") => "application/octet-stream",
        Some("dmg") => "application/x-apple-diskimage",
        Some("zip") => "application/zip",
        Some("7z") => "application/x-7z-compressed",
        Some("rar") => "application/vnd.rar",
        Some("gz" | "gzip" | "tgz") => "application/gzip",
        Some("tar") => "application/x-tar",
        Some("svg") => "image/svg+xml; charset=utf-8",
        Some("gif") => "image/gif",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("mkv") => "video/x-matroska",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "text/javascript; charset=utf-8",
        Some("json" | "jsonc") => "application/json; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("md" | "markdown" | "mdx") => "text/markdown; charset=utf-8",
        Some("txt" | "log" | "rs" | "ts" | "tsx" | "jsx" | "py" | "gd" | "gdshader" | "tscn"
            | "tres" | "toml" | "yaml" | "yml" | "ini" | "cfg" | "sh" | "bash" | "zsh" | "sql"
            | "c" | "h" | "cpp" | "cc" | "hpp" | "kt" | "java" | "swift" | "go") => {
            "text/plain; charset=utf-8"
        }
        _ => "application/octet-stream",
    }
}

pub(super) async fn read_file(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<FileQuery>,
) -> Result<Json<FileResponse>, AppError> {
    let policy = FilesPolicy::default();
    let path = resolve_file_path(&state, user.as_ref(), Some(query.path.as_str()))?;

    let metadata = fs::metadata(&path).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound(format!("File not found: {}", query.path))
        } else {
            AppError::Internal(format!("Failed to read file metadata: {}", e))
        }
    })?;

    if metadata.is_dir() {
        return Err(AppError::BadRequest(format!(
            "Path is a directory: {}",
            query.path
        )));
    }

    if policy.exceeds_text_file_limit(metadata.len()) {
        return Err(AppError::BadRequest(policy.read_limit_error()));
    }

    let bytes = fs::read(&path)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to read file: {}", e)))?;
    let content = String::from_utf8(bytes)
        .map_err(|_| AppError::BadRequest(policy.non_utf8_error().to_string()))?;

    Ok(Json(FileResponse {
        path: query.path,
        content,
        size: metadata.len(),
    }))
}

pub(super) async fn write_file(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<FileQuery>,
    Json(req): Json<FileWriteRequest>,
) -> Result<Json<FileWriteResponse>, AppError> {
    let policy = FilesPolicy::default();
    if policy.exceeds_text_file_limit(req.content.len() as u64) {
        return Err(AppError::BadRequest(policy.write_limit_error()));
    }

    let path = resolve_file_path(&state, user.as_ref(), Some(query.path.as_str()))?;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Internal(format!("Failed to create directories: {}", e)))?;
    }

    let bytes = req.content.as_bytes();
    fs::write(&path, bytes)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to write file: {}", e)))?;

    Ok(Json(FileWriteResponse {
        path: query.path,
        bytes_written: bytes.len(),
    }))
}

pub(super) async fn get_tree(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Query(query): Query<TreeQuery>,
) -> Result<Json<TreeResponse>, AppError> {
    let root_path = resolve_file_path(&state, user.as_ref(), query.root.as_deref())?;

    if !root_path.is_dir() {
        return Err(AppError::BadRequest(format!(
            "Path is not a directory: {}",
            root_path.display()
        )));
    }

    let policy = FilesPolicy::default();
    let counter = Arc::new(AtomicUsize::new(0));
    let entries = build_tree(&root_path, query.depth, &counter, policy).await?;

    Ok(Json(TreeResponse {
        root: root_path.display().to_string(),
        entries,
    }))
}

pub(super) fn resolve_file_path(
    state: &AppState,
    user: Option<&CurrentUser>,
    requested: Option<&str>,
) -> Result<PathBuf, AppError> {
    let workspace_scope = request_workspace_scope(state, user);
    resolve_scoped_workspace_path(
        requested,
        &workspace_scope.base_dir,
        &workspace_scope.allowed_root,
    )
}

async fn build_tree(
    path: &Path,
    depth: usize,
    counter: &Arc<AtomicUsize>,
    policy: FilesPolicy,
) -> Result<Vec<TreeEntry>, AppError> {
    if depth == 0 || counter.load(Ordering::Relaxed) >= policy.max_tree_entries() {
        return Ok(vec![]);
    }

    let mut entries = Vec::new();
    let mut read_dir = fs::read_dir(path)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to read directory: {}", e)))?;

    while let Some(entry) = read_dir
        .next_entry()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to read directory entry: {}", e)))?
    {
        if counter.load(Ordering::Relaxed) >= policy.max_tree_entries() {
            break;
        }

        let entry_path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        if policy.workspace_tree_hides(&name) {
            continue;
        }

        counter.fetch_add(1, Ordering::Relaxed);

        let is_dir = entry_path.is_dir();
        let children = if is_dir && depth > 1 {
            Some(Box::pin(build_tree(&entry_path, depth - 1, counter, policy)).await?)
        } else {
            None
        };

        entries.push(TreeEntry {
            name,
            path: entry_path.display().to_string(),
            is_dir,
            children,
        });
    }

    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.cmp(&b.name),
    });

    Ok(entries)
}
