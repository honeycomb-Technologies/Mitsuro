use anyhow::{bail, Context, Result};
use reqwest::{Client, StatusCode};
use tracing::{debug, info};

use crate::ai::models::{ApiFormat, ModelMetadata};
use crate::ai::providers::ProviderId;
use crate::ai::transport_policy::build_provider_http_client;

use super::mapping::parse_model;
use super::types::ModelsResponse;

const OPENCODE_GO_GATEWAY_ROOT: &str = "https://opencode.ai/inference/go";
const OPENCODE_CONSOLE_GATEWAY_ROOT: &str = "https://opencode.ai/inference";

const OPENCODE_GO_MODELS_URLS: &[&str] = &[
    "https://opencode.ai/inference/go/v1/models",
    "https://opencode.ai/inference/go/openai/v1/models",
    "https://opencode.ai/zen/go/v1/models",
];

const OPENCODE_CONSOLE_MODELS_URLS: &[&str] = &[
    "https://opencode.ai/inference/v1/models",
    "https://opencode.ai/console/api/v1/models",
    "https://opencode.ai/inference/openai/v1/models",
    "https://opencode.ai/zen/v1/models",
];

/// Canonical gateway root (without trailing slash) for an OpenCode provider.
pub fn default_gateway_root(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::OpenCodeGo => OPENCODE_GO_GATEWAY_ROOT,
        _ => OPENCODE_CONSOLE_GATEWAY_ROOT,
    }
}

/// Resolve the active OpenCode gateway root, honoring optional environment overrides
/// (`OPENCODE_GO_BASE_URL` for OpenCode Go, `OPENCODE_BASE_URL` for OpenCode Console).
pub fn gateway_root_for_provider(provider: ProviderId) -> String {
    let env_var = match provider {
        ProviderId::OpenCodeGo => "OPENCODE_GO_BASE_URL",
        _ => "OPENCODE_BASE_URL",
    };
    if let Ok(raw) = std::env::var(env_var) {
        let normalized = normalize_gateway_root(&raw);
        if !normalized.is_empty() {
            return normalized;
        }
    }
    default_gateway_root(provider).to_string()
}

/// Build the full inference endpoint URL for a given OpenCode gateway root,
/// wire API format, and model ID.
pub fn endpoint_url_for_format(root: &str, api_format: ApiFormat, model: &str) -> String {
    let base = normalize_gateway_root(root);
    match api_format {
        ApiFormat::OpenAI => format!("{base}/openai/v1/chat/completions"),
        ApiFormat::OpenAIResponses => format!("{base}/openai/v1/responses"),
        ApiFormat::Anthropic => format!("{base}/anthropic/v1/messages"),
        ApiFormat::Google => {
            let model_slug = model.trim().trim_start_matches("models/");
            format!("{base}/google/v1beta/models/{model_slug}:streamGenerateContent?alt=sse")
        }
    }
}

/// Convert a streaming Google `:streamGenerateContent` URL into its non-streaming
/// `:generateContent` counterpart for simple/tool calls.
pub fn non_streaming_google_url(url: &str) -> String {
    if let Some(prefix) = url.strip_suffix(":streamGenerateContent?alt=sse") {
        return format!("{prefix}:generateContent");
    }
    if let Some(prefix) = url.strip_suffix(":streamGenerateContent") {
        return format!("{prefix}:generateContent");
    }
    url.to_string()
}

fn normalize_gateway_root(raw: &str) -> String {
    let mut base = raw.trim().trim_end_matches('/').to_string();
    for suffix in [
        "/openai/v1/chat/completions",
        "/openai/v1/responses",
        "/openai/v1/models",
        "/openai/v1",
        "/anthropic/v1/messages",
        "/anthropic/v1",
        "/google/v1beta",
        "/chat/completions",
        "/responses",
        "/messages",
        "/v1/models",
    ] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            base = stripped.trim_end_matches('/').to_string();
            break;
        }
    }
    base
}

/// Fetch live models available to an OpenCode Go or OpenCode Console API key.
pub async fn fetch_models(provider: ProviderId, api_key: &str) -> Result<Vec<ModelMetadata>> {
    fetch_models_with_client(provider, api_key, None).await
}

/// Fetch OpenCode models with an optional shared HTTP client.
pub async fn fetch_models_with_client(
    provider: ProviderId,
    api_key: &str,
    client: Option<&Client>,
) -> Result<Vec<ModelMetadata>> {
    if api_key.trim().is_empty() {
        bail!("{provider} model discovery requires an API key");
    }

    let owned_client;
    let client = match client {
        Some(client) => client,
        None => {
            owned_client = build_provider_http_client()
                .context("failed to build OpenCode catalog HTTP client without redirects")?;
            &owned_client
        }
    };

    let custom_urls: Vec<String>;
    let urls: Vec<&str> = match override_gateway_root(provider) {
        Some(root) => {
            custom_urls = vec![
                format!("{root}/v1/models"),
                format!("{root}/openai/v1/models"),
            ];
            custom_urls.iter().map(String::as_str).collect()
        }
        None => match provider {
            ProviderId::OpenCodeGo => OPENCODE_GO_MODELS_URLS.to_vec(),
            _ => OPENCODE_CONSOLE_MODELS_URLS.to_vec(),
        },
    };

    fetch_models_from_urls(provider, api_key, client, &urls).await
}

fn override_gateway_root(provider: ProviderId) -> Option<String> {
    let env_var = match provider {
        ProviderId::OpenCodeGo => "OPENCODE_GO_BASE_URL",
        _ => "OPENCODE_BASE_URL",
    };
    std::env::var(env_var)
        .ok()
        .map(|raw| normalize_gateway_root(&raw))
        .filter(|root| !root.is_empty())
}

async fn fetch_models_from_urls(
    provider: ProviderId,
    api_key: &str,
    client: &Client,
    urls: &[&str],
) -> Result<Vec<ModelMetadata>> {
    let mut last_error: Option<anyhow::Error> = None;

    for (idx, url) in urls.iter().enumerate() {
        info!(provider = %provider, url = %url, "Fetching models from OpenCode...");
        let response = client
            .get(*url)
            .bearer_auth(api_key.trim())
            .header("x-opencode-client", "mitsuro")
            .send()
            .await?;
        let status = response.status();
        if status.is_success() {
            let mut models: Vec<ModelMetadata> = response
                .json::<ModelsResponse>()
                .await?
                .data
                .into_iter()
                .filter_map(|model| parse_model(provider, model))
                .collect();
            models.sort_by(|left, right| left.id.cmp(&right.id));
            models.dedup_by(|left, right| left.id == right.id);
            debug!(provider = %provider, count = models.len(), "Fetched usable OpenCode models");
            return Ok(models);
        }

        let is_fallback_candidate = matches!(
            status,
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        ) && idx + 1 < urls.len();
        let err: anyhow::Error = crate::ai::retry::provider_http_error(
            response,
            &format!("{provider} models API error"),
        )
        .await
        .into();
        if is_fallback_candidate {
            debug!(provider = %provider, %err, "OpenCode models endpoint unavailable; trying fallback");
            last_error = Some(err);
            continue;
        }
        return Err(err);
    }

    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("{provider} model discovery failed")))
}

#[cfg(test)]
mod tests {
    use std::thread;

    use reqwest::Client;
    use tiny_http::{Response, Server};

    use super::*;

    #[test]
    fn builds_protocol_split_endpoints_for_go_and_console() {
        let go_root = default_gateway_root(ProviderId::OpenCodeGo);
        assert_eq!(
            endpoint_url_for_format(go_root, ApiFormat::OpenAI, "glm-5.3"),
            "https://opencode.ai/inference/go/openai/v1/chat/completions"
        );
        assert_eq!(
            endpoint_url_for_format(go_root, ApiFormat::OpenAIResponses, "gpt-6.1-sol"),
            "https://opencode.ai/inference/go/openai/v1/responses"
        );
        assert_eq!(
            endpoint_url_for_format(go_root, ApiFormat::Anthropic, "claude-opus-5-5"),
            "https://opencode.ai/inference/go/anthropic/v1/messages"
        );
        assert_eq!(
            endpoint_url_for_format(go_root, ApiFormat::Google, "gemini-3.8-flash"),
            "https://opencode.ai/inference/go/google/v1beta/models/gemini-3.8-flash:streamGenerateContent?alt=sse"
        );
        assert_eq!(
            non_streaming_google_url(&endpoint_url_for_format(
                go_root,
                ApiFormat::Google,
                "gemini-3.8-flash"
            )),
            "https://opencode.ai/inference/go/google/v1beta/models/gemini-3.8-flash:generateContent"
        );

        let console_root = default_gateway_root(ProviderId::OpenCode);
        assert_eq!(
            endpoint_url_for_format(console_root, ApiFormat::Anthropic, "claude-sonnet-5-5"),
            "https://opencode.ai/inference/anthropic/v1/messages"
        );
        assert_eq!(
            endpoint_url_for_format(
                "https://proxy.example/inference/go/openai/v1/chat/completions",
                ApiFormat::OpenAIResponses,
                "gpt-6.1-sol"
            ),
            "https://proxy.example/inference/go/openai/v1/responses"
        );
    }

    #[tokio::test]
    async fn falls_back_across_models_endpoints_on_404() {
        let server = Server::http("127.0.0.1:0").expect("bind test server");
        let base = format!("http://{}", server.server_addr());

        let handle = thread::spawn(move || {
            let first = server.recv().expect("first request");
            assert_eq!(first.url(), "/inference/go/v1/models");
            first
                .respond(Response::from_string("not found").with_status_code(404))
                .expect("respond 404");

            let second = server.recv().expect("fallback request");
            assert_eq!(second.url(), "/zen/go/v1/models");
            let auth = second
                .headers()
                .iter()
                .find(|h| h.field.equiv("Authorization"))
                .map(|h| h.value.as_str().to_string());
            assert_eq!(auth.as_deref(), Some("Bearer oc_sk_test"));
            second
                .respond(Response::from_string(
                    r#"{"object":"list","data":[{"id":"glm-5.3","context_length":1000000},{"id":"claude-opus-5-5"},{"id":"text-embedding-3"}]}"#,
                ))
                .expect("respond 200");
        });

        let models = fetch_models_from_urls(
            ProviderId::OpenCodeGo,
            "oc_sk_test",
            &Client::new(),
            &[
                &format!("{base}/inference/go/v1/models"),
                &format!("{base}/zen/go/v1/models"),
            ],
        )
        .await
        .expect("fallback should succeed");

        handle.join().expect("server thread");
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["claude-opus-5-5", "glm-5.3"]);
        assert_eq!(models[0].api_format, ApiFormat::Anthropic);
        assert_eq!(models[1].api_format, ApiFormat::OpenAI);
    }
}
