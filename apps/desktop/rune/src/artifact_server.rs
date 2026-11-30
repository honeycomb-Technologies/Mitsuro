//! Loopback-only (`127.0.0.1`) ephemeral HTTP server for live interactive HTML/SVG/React artifacts
//! and directory-mounted workspace bundles (multi-file HTML walkthroughs, image galleries, PDFs).
//!
//! Serves registered artifact HTML documents and scoped workspace directories strictly on loopback so
//! both the embedded Atlas Chromium viewport and the native WebKitGTK WebView window can load
//! relative assets (`<img>`, `<a href="route-01.html">`, CSS, JS) with zero 404s.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::RwLock;

#[derive(Clone)]
pub struct ArtifactHttpServer {
    port: u16,
    docs: Arc<RwLock<HashMap<String, String>>>,
    mounts: Arc<RwLock<HashMap<String, PathBuf>>>,
}

impl ArtifactHttpServer {
    pub async fn start() -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let docs: Arc<RwLock<HashMap<String, String>>> = Arc::new(RwLock::new(HashMap::new()));
        let mounts: Arc<RwLock<HashMap<String, PathBuf>>> = Arc::new(RwLock::new(HashMap::new()));
        let docs_store = Arc::clone(&docs);
        let mounts_store = Arc::clone(&mounts);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let docs_store = Arc::clone(&docs_store);
                let mounts_store = Arc::clone(&mounts_store);
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let raw_path = req
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let clean_path = raw_path.split('?').next().unwrap_or(raw_path);

                    if let Some(rest) = clean_path.strip_prefix("/workspace/") {
                        let (mount_id, rel_encoded) = match rest.split_once('/') {
                            Some((m, r)) => (m, r),
                            None => (rest, ""),
                        };
                        let maybe_root = mounts_store.read().await.get(mount_id).cloned();
                        if let Some(root) = maybe_root {
                            let rel_decoded = percent_decode(rel_encoded);
                            if let Some(target) = resolve_mounted_file(&root, &rel_decoded) {
                                if let Ok(bytes) = tokio::fs::read(&target).await {
                                    let mime = content_type_for_path(&target);
                                    let header = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        bytes.len()
                                    );
                                    let _ = socket.write_all(header.as_bytes()).await;
                                    let _ = socket.write_all(&bytes).await;
                                    let _ = socket.shutdown().await;
                                    return;
                                }
                            }
                        }
                    }

                    let id = clean_path.trim_start_matches("/artifact/");
                    let maybe_html = docs_store.read().await.get(id).cloned();

                    let response = if let Some(html) = maybe_html {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            html.len(),
                            html
                        )
                    } else {
                        let body = "<!doctype html><html><body style=\"background:#0e0e11;color:#edeae6;font:14px system-ui;padding:24px\">Artifact not found</body></html>";
                        format!(
                            "HTTP/1.1 404 Not Found\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    };
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        Ok(Self { port, docs, mounts })
    }

    /// Store/update an artifact's full HTML document and return its loopback URL.
    pub async fn register(&self, artifact_id: &str, html: String) -> String {
        let safe_id = sanitize_id(artifact_id);
        self.docs.write().await.insert(safe_id.clone(), html);
        format!("http://127.0.0.1:{}/artifact/{safe_id}", self.port)
    }

    /// Mount a local workspace directory and return the loopback URL to `entry_rel_path`,
    /// preserving full relative asset resolution (`<img>`, `<a href>`, CSS, JS).
    pub async fn register_workspace_dir(
        &self,
        mount_id: &str,
        root: PathBuf,
        entry_rel_path: &Path,
    ) -> Option<String> {
        let canonical_root = std::fs::canonicalize(&root).ok()?;
        let safe_id = sanitize_id(mount_id);
        self.mounts
            .write()
            .await
            .insert(safe_id.clone(), canonical_root);
        let encoded_rel = encode_relative_path(entry_rel_path);
        Some(format!(
            "http://127.0.0.1:{}/workspace/{safe_id}/{encoded_rel}",
            self.port
        ))
    }
}

fn sanitize_id(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn resolve_mounted_file(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.contains('\0') {
        return None;
    }
    let trimmed = rel.trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let mut candidate = root.to_path_buf();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => candidate.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let canonical = std::fs::canonicalize(&candidate).ok()?;
    if !canonical.starts_with(root) || canonical.is_dir() {
        return None;
    }
    Some(canonical)
}

fn encode_relative_path(rel_path: &Path) -> String {
    rel_path
        .components()
        .filter_map(|component| match component {
            Component::Normal(seg) => Some(percent_encode_segment(&seg.to_string_lossy())),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn content_type_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("svg") => "image/svg+xml; charset=utf-8",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("md" | "markdown") => "text/markdown; charset=utf-8",
        _ => "application/octet-stream",
    }
}
