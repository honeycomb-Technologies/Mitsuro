//! Loopback-only (`127.0.0.1`) ephemeral HTTP server for live interactive HTML/SVG/React artifacts.
//!
//! Serves registered artifact HTML documents strictly on loopback so both the embedded Atlas
//! Chromium viewport and the native WebKitGTK WebView window can load artifacts with full
//! HTML5/CSS/JS/SVG interactivity and zero temporary file clutter.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::RwLock;

#[derive(Clone)]
pub struct ArtifactHttpServer {
    port: u16,
    docs: Arc<RwLock<HashMap<String, String>>>,
}

impl ArtifactHttpServer {
    pub async fn start() -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let docs: Arc<RwLock<HashMap<String, String>>> = Arc::new(RwLock::new(HashMap::new()));
        let store = Arc::clone(&docs);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let store = Arc::clone(&store);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let clean_path = path.split('?').next().unwrap_or(path);
                    let id = clean_path.trim_start_matches("/artifact/");
                    let maybe_html = store.read().await.get(id).cloned();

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

        Ok(Self { port, docs })
    }

    /// Store/update an artifact's full HTML document and return its loopback URL.
    pub async fn register(&self, artifact_id: &str, html: String) -> String {
        let safe_id: String = artifact_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.docs.write().await.insert(safe_id.clone(), html);
        format!("http://127.0.0.1:{}/artifact/{safe_id}", self.port)
    }
}
