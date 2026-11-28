use anyhow::Result;
use reqwest::Client;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tracing::{error, info};

use crate::ai::providers::{AuthHeader, ProviderId};
use crate::ai::transport_policy::{build_provider_http_client, provider_http_client_builder};
use crate::constants;

use super::client::AiClient;

/// API version header for Anthropic
const API_VERSION: &str = "2023-06-01";

/// OAuth beta header required for Bearer token auth on Anthropic
const OAUTH_BETA_HEADER: &str = "claude-code-20250219,oauth-2025-04-20";

impl AiClient {
    /// Create the HTTP client with configuration optimized for SSE streaming.
    ///
    /// Uses `read_timeout` (per-chunk idle timeout) instead of a total wall-clock
    /// `timeout` so actively streaming purposeful reasoning turns are never
    /// force-killed while genuinely stalled/hung sockets still time out cleanly.
    pub(super) fn create_http_client() -> Client {
        Self::create_http_client_with_timeouts(
            constants::http::CONNECT_TIMEOUT,
            constants::http::STREAM_TIMEOUT,
        )
    }

    fn create_http_client_with_timeouts(
        connect_timeout: std::time::Duration,
        read_timeout: std::time::Duration,
    ) -> Client {
        provider_http_client_builder()
            .user_agent("Mitsuro/1.0")
            .connect_timeout(connect_timeout)
            .read_timeout(read_timeout)
            .build()
            .unwrap_or_else(|e| {
                error!(
                    "Failed to build configured HTTP client: {}. Using fail-closed fallback client.",
                    e
                );
                build_provider_http_client().unwrap_or_else(|fallback_error| {
                    panic!(
                        "failed to build provider HTTP client without redirects: {fallback_error}"
                    )
                })
            })
    }

    /// Build a request with proper authentication headers
    pub(crate) fn build_request(&self, url: &str) -> reqwest::RequestBuilder {
        self.build_request_with_session(url, None)
    }

    /// Build a request with authentication headers and an optional conversation
    /// session ID (used by OpenCode Go/Console for mandatory `x-opencode-session`
    /// routing and prompt-cache locality).
    pub(crate) fn build_request_with_session(
        &self,
        url: &str,
        session_id: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let mut request = self.http.post(url);

        match self.config.auth_header {
            AuthHeader::Bearer => {
                let token = self.api_key.trim();
                if !token.is_empty() {
                    request = request.header("authorization", format!("Bearer {token}"));
                    info!(
                        "Using Bearer authentication for {}",
                        self.config.provider_id
                    );
                } else {
                    info!(
                        "Sending keyless request to local provider {}",
                        self.config.provider_id
                    );
                }
            }
            AuthHeader::XApiKey => {
                let token = self.api_key.trim();
                if !token.is_empty() {
                    request = request.header("x-api-key", token);
                    info!("Using API key authentication");
                }
            }
            AuthHeader::GoogleApiKey => {
                let token = self.api_key.trim();
                if !token.is_empty() {
                    request = request.header("x-goog-api-key", token);
                    info!("Using Google API key authentication");
                }
            }
        }

        if self.config.uses_anthropic_api() {
            request = request.header("anthropic-version", API_VERSION);

            if self.config.auth_header == AuthHeader::Bearer
                && self.config.provider_id() == ProviderId::Anthropic
            {
                request = request.header("anthropic-beta", OAUTH_BETA_HEADER);
            }
        }

        request = request.header("content-type", "application/json");

        for (key, value) in &self.config.custom_headers {
            if self.config.provider_id.is_opencode()
                && key.eq_ignore_ascii_case("x-opencode-session")
            {
                continue;
            }
            request = request.header(key.as_str(), value.as_str());
        }

        if self.config.provider_id.is_opencode() {
            let effective_session = session_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(self.fallback_session_id.as_str());
            request = request.header("x-opencode-session", effective_session);
        }

        request
    }

    /// Build a WebSocket request with auth + configured headers.
    pub(crate) fn build_websocket_request(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<tokio_tungstenite::tungstenite::http::Request<()>> {
        let mut request = url
            .into_client_request()
            .map_err(|e| anyhow::anyhow!("Invalid websocket request URL: {}", e))?;

        let headers = request.headers_mut();

        match self.config.auth_header {
            AuthHeader::Bearer => {
                if !self.api_key.trim().is_empty() {
                    headers.insert("authorization", format!("Bearer {}", self.api_key).parse()?);
                }
            }
            AuthHeader::XApiKey => {
                if !self.api_key.trim().is_empty() {
                    headers.insert("x-api-key", self.api_key.parse()?);
                }
            }
            AuthHeader::GoogleApiKey => {
                if !self.api_key.trim().is_empty() {
                    headers.insert("x-goog-api-key", self.api_key.parse()?);
                }
            }
        }

        headers.insert("content-type", "application/json".parse()?);

        for (key, value) in &self.config.custom_headers {
            if let (Ok(name), Ok(val)) = (
                key.parse::<tokio_tungstenite::tungstenite::http::header::HeaderName>(),
                value.parse::<tokio_tungstenite::tungstenite::http::HeaderValue>(),
            ) {
                headers.insert(name, val);
            }
        }

        for (key, value) in extra_headers {
            if let (Ok(name), Ok(val)) = (
                (*key).parse::<tokio_tungstenite::tungstenite::http::header::HeaderName>(),
                (*value).parse::<tokio_tungstenite::tungstenite::http::HeaderValue>(),
            ) {
                headers.insert(name, val);
            }
        }

        Ok(request)
    }

    /// Build a request with beta headers and an optional session identifier.
    pub(crate) fn build_request_with_beta_and_session(
        &self,
        url: &str,
        beta_headers: &[&str],
        session_id: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let mut request = self.build_request_with_session(url, session_id);

        if self.config.provider_id == ProviderId::Anthropic {
            let mut all_betas: Vec<&str> = Vec::new();

            if self.config.auth_header == AuthHeader::Bearer {
                all_betas.push(OAUTH_BETA_HEADER);
            }

            all_betas.extend_from_slice(beta_headers);

            if !all_betas.is_empty() {
                let combined = all_betas.join(",");
                request = request.header("anthropic-beta", combined);
            }
        } else if self.config.provider_id.is_opencode()
            && self.config.uses_anthropic_api()
            && !beta_headers.is_empty()
        {
            request = request.header("anthropic-beta", beta_headers.join(","));
        }

        request
    }

    /// Handle an error response and return a formatted error
    pub(crate) async fn handle_error_response(
        &self,
        response: reqwest::Response,
    ) -> Result<reqwest::Response> {
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }

        if self.provider_id().is_local() {
            let err = crate::ai::retry::local_provider_http_error(
                response,
                self.provider_id(),
                "API error",
            )
            .await;
            return Err(err);
        }

        let error = crate::ai::retry::provider_http_error(response, "API error").await;
        error.log();
        Err(error.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use reqwest::StatusCode;
    use tiny_http::{Header, Response, Server};

    use super::*;

    #[tokio::test]
    async fn shared_provider_http_client_returns_redirect_without_replaying_request() {
        let server = Server::http("127.0.0.1:0").expect("test server should bind");
        let base_url = format!("http://{}", server.server_addr());
        let redirect_url = format!("{base_url}/followed");
        let (request_tx, request_rx) = mpsc::channel();
        let server_thread = thread::spawn(move || {
            let request = server.recv().expect("initial request should arrive");
            let initial_path = request.url().to_string();
            request
                .respond(
                    Response::from_string("redirect")
                        .with_status_code(307)
                        .with_header(
                            Header::from_bytes("Location", redirect_url)
                                .expect("redirect header should be valid"),
                        ),
                )
                .expect("redirect should be sent");

            let followed_path = server
                .recv_timeout(Duration::from_millis(300))
                .expect("redirect probe should succeed")
                .map(|request| {
                    let path = request.url().to_string();
                    request
                        .respond(Response::from_string("followed"))
                        .expect("followed response should be sent");
                    path
                });
            request_tx
                .send((initial_path, followed_path))
                .expect("request evidence should be recorded");
        });

        let response = AiClient::create_http_client()
            .post(format!("{base_url}/initial"))
            .body("one governed request")
            .send()
            .await
            .expect("redirect response should be returned");

        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        server_thread.join().expect("server thread should finish");
        let (initial_path, followed_path) = request_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("request evidence should arrive");
        assert_eq!(initial_path, "/initial");
        assert_eq!(followed_path, None);
    }

    #[tokio::test]
    async fn streaming_client_allows_active_stream_beyond_read_timeout_but_aborts_stalled_stream() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // 1. Active stream: sends 4 chunks spaced 90ms apart (360ms total > 200ms read_timeout).
        let active_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let active_addr = active_listener.local_addr().unwrap();
        let active_task = tokio::spawn(async move {
            let (mut socket, _) = active_listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = socket.read(&mut req_buf).await;
            let header = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream\r\n\r\n";
            socket.write_all(header.as_bytes()).await.unwrap();
            for i in 0..4 {
                tokio::time::sleep(Duration::from_millis(90)).await;
                let chunk = format!("data: c{i}\n");
                let frame = format!("{:x}\r\n{chunk}\r\n", chunk.len());
                socket.write_all(frame.as_bytes()).await.unwrap();
                socket.flush().await.unwrap();
            }
            socket.write_all(b"0\r\n\r\n").await.unwrap();
            socket.flush().await.unwrap();
        });

        let client = AiClient::create_http_client_with_timeouts(
            Duration::from_secs(2),
            Duration::from_millis(200),
        );
        let body = client
            .post(format!("http://{active_addr}/stream"))
            .send()
            .await
            .expect("active stream response headers should arrive")
            .text()
            .await
            .expect("actively streaming response must not be killed by read_timeout");
        assert!(body.contains("data: c3"));
        active_task.await.unwrap();

        // 2. Stalled stream: sends headers and first chunk, then hangs silently past read_timeout.
        let stalled_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stalled_addr = stalled_listener.local_addr().unwrap();
        let stalled_task = tokio::spawn(async move {
            let (mut socket, _) = stalled_listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = socket.read(&mut req_buf).await;
            let header = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream\r\n\r\n";
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(600)).await;
        });

        let stalled_err = client
            .post(format!("http://{stalled_addr}/stalled"))
            .send()
            .await
            .expect("stalled headers arrive")
            .text()
            .await
            .expect_err("truly silent stalled stream must time out");
        assert!(
            stalled_err.is_timeout(),
            "expected timeout error, got {stalled_err}"
        );
        stalled_task.abort();
    }

    #[test]
    fn local_provider_omits_empty_authorization_header_and_sends_optional_bearer() {
        use crate::ai::client::AiClientConfig;

        let keyless_config = AiClientConfig::for_local_provider(
            ProviderId::Exo,
            "http://127.0.0.1:52415",
            "llama-3.3-70b",
            4096,
        );
        let keyless_client = AiClient::new(keyless_config, "   ".to_string());
        let keyless_req = keyless_client
            .build_request("http://127.0.0.1:52415/v1/chat/completions")
            .build()
            .expect("keyless request should build");
        assert!(
            keyless_req.headers().get("authorization").is_none(),
            "empty/whitespace local API key must not emit an Authorization header"
        );

        let authed_config = AiClientConfig::for_local_provider(
            ProviderId::Vllm,
            "http://127.0.0.1:8000",
            "Qwen/Qwen3-32B",
            4096,
        );
        let authed_client = AiClient::new(authed_config, " secret-token ".to_string());
        let authed_req = authed_client
            .build_request("http://127.0.0.1:8000/v1/chat/completions")
            .build()
            .expect("authed local request should build");
        assert_eq!(
            authed_req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer secret-token")
        );
    }

    #[test]
    fn opencode_requests_emit_session_and_protocol_specific_auth_headers() {
        use crate::ai::client::AiClientConfig;

        let go_client = AiClient::new(
            AiClientConfig::for_opencode(ProviderId::OpenCodeGo, "glm-5.3"),
            "oc_sk_go_123".to_string(),
        );
        let fallback_req = go_client
            .build_request(&go_client.config().api_url())
            .build()
            .expect("fallback request should build");
        assert_eq!(
            fallback_req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer oc_sk_go_123")
        );
        assert!(fallback_req
            .headers()
            .get("x-opencode-session")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|val| val.starts_with("ses_mitsuro_")));
        assert_eq!(
            fallback_req
                .headers()
                .get("x-opencode-client")
                .and_then(|v| v.to_str().ok()),
            Some("mitsuro")
        );

        let scoped_req = go_client
            .build_request_with_session(&go_client.config().api_url(), Some("ses_thread_42"))
            .build()
            .expect("scoped request should build");
        assert_eq!(
            scoped_req
                .headers()
                .get_all("x-opencode-session")
                .iter()
                .count(),
            1
        );
        assert_eq!(
            scoped_req
                .headers()
                .get("x-opencode-session")
                .and_then(|v| v.to_str().ok()),
            Some("ses_thread_42")
        );

        let claude_client = AiClient::new(
            AiClientConfig::for_opencode(ProviderId::OpenCode, "claude-opus-5-5"),
            "oc_sk_console_123".to_string(),
        );
        let claude_req = claude_client
            .build_request_with_beta_and_session(
                &claude_client.config().api_url(),
                &["interleaved-thinking-2025-05-14"],
                Some("ses_claude_7"),
            )
            .build()
            .expect("claude request should build");
        assert_eq!(
            claude_req
                .headers()
                .get("x-api-key")
                .and_then(|v| v.to_str().ok()),
            Some("oc_sk_console_123")
        );
        assert_eq!(
            claude_req
                .headers()
                .get("anthropic-version")
                .and_then(|v| v.to_str().ok()),
            Some("2023-06-01")
        );
        assert_eq!(
            claude_req
                .headers()
                .get("anthropic-beta")
                .and_then(|v| v.to_str().ok()),
            Some("interleaved-thinking-2025-05-14")
        );
        assert_eq!(
            claude_req
                .headers()
                .get("x-opencode-session")
                .and_then(|v| v.to_str().ok()),
            Some("ses_claude_7")
        );

        let gemini_client = AiClient::new(
            AiClientConfig::for_opencode(ProviderId::OpenCode, "gemini-3.8-flash"),
            "oc_sk_console_123".to_string(),
        );
        let gemini_req = gemini_client
            .build_request_with_session(&gemini_client.config().api_url(), Some("ses_gem_9"))
            .build()
            .expect("gemini request should build");
        assert_eq!(
            gemini_req
                .headers()
                .get("x-goog-api-key")
                .and_then(|v| v.to_str().ok()),
            Some("oc_sk_console_123")
        );
        assert!(gemini_req.headers().get("authorization").is_none());
        assert_eq!(
            gemini_req
                .headers()
                .get("x-opencode-session")
                .and_then(|v| v.to_str().ok()),
            Some("ses_gem_9")
        );
    }
}
