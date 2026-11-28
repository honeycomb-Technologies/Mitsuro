use anyhow::{bail, Result};
use reqwest::{Client, StatusCode};
use tracing::{debug, info};

use crate::ai::models::ModelMetadata;

use super::mapping::parse_model;
use super::types::ModelsResponse;

const ZAI_CODING_MODELS_URL: &str = "https://api.z.ai/api/coding/paas/v4/models";
const ZAI_PAAS_MODELS_URL: &str = "https://api.z.ai/api/paas/v4/models";

/// Fetch live GLM models available to a Z.ai API key.
///
/// Queries the Coding Plan `/models` endpoint first and falls back to the general
/// PAAS `/models` endpoint if the coding prefix does not expose `/models`.
pub async fn fetch_models(api_key: &str) -> Result<Vec<ModelMetadata>> {
    fetch_models_with_client(api_key, None).await
}

/// Fetch Z.ai models with an optional shared HTTP client.
pub async fn fetch_models_with_client(
    api_key: &str,
    client: Option<&Client>,
) -> Result<Vec<ModelMetadata>> {
    if api_key.trim().is_empty() {
        bail!("Z.ai model discovery requires an API key");
    }

    let owned_client;
    let client = match client {
        Some(client) => client,
        None => {
            owned_client = Client::new();
            &owned_client
        }
    };

    fetch_models_from_urls(
        api_key,
        client,
        &[ZAI_CODING_MODELS_URL, ZAI_PAAS_MODELS_URL],
    )
    .await
}

async fn fetch_models_from_urls(
    api_key: &str,
    client: &Client,
    urls: &[&str],
) -> Result<Vec<ModelMetadata>> {
    let mut last_error: Option<anyhow::Error> = None;

    for (idx, url) in urls.iter().enumerate() {
        info!(url = %url, "Fetching models from Z.ai...");
        let response = client.get(*url).bearer_auth(api_key).send().await?;
        let status = response.status();
        if status.is_success() {
            let mut models: Vec<ModelMetadata> = response
                .json::<ModelsResponse>()
                .await?
                .data
                .into_iter()
                .filter_map(parse_model)
                .collect();
            models.sort_by(|left, right| left.id.cmp(&right.id));
            models.dedup_by(|left, right| left.id == right.id);
            debug!(count = models.len(), "Fetched usable Z.ai models");
            return Ok(models);
        }

        let is_fallback_candidate = matches!(
            status,
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        ) && idx + 1 < urls.len();
        let detail = response.text().await.unwrap_or_default();
        let err = anyhow::anyhow!("Z.ai models API error ({url}): {status} - {detail}");
        if is_fallback_candidate {
            debug!(%err, "Z.ai endpoint did not expose /models; trying fallback");
            last_error = Some(err);
            continue;
        }
        return Err(err);
    }

    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Z.ai model discovery failed")))
}

#[cfg(test)]
mod tests {
    use std::thread;

    use reqwest::Client;
    use tiny_http::{Response, Server};

    use super::fetch_models_from_urls;

    #[tokio::test]
    async fn falls_back_from_coding_404_to_paas_models_endpoint() {
        let server = Server::http("127.0.0.1:0").expect("bind test server");
        let base = format!("http://{}", server.server_addr());

        let handle = thread::spawn(move || {
            let first = server.recv().expect("first request");
            assert_eq!(first.url(), "/api/coding/paas/v4/models");
            first
                .respond(Response::from_string("not found").with_status_code(404))
                .expect("respond 404");

            let second = server.recv().expect("fallback request");
            assert_eq!(second.url(), "/api/paas/v4/models");
            second
                .respond(Response::from_string(
                    r#"{"data":[{"id":"glm-5.4"},{"id":"glm-5.3-flash"},{"id":"embedding-3"}]}"#,
                ))
                .expect("respond 200");
        });

        let models = fetch_models_from_urls(
            "zai-test-key",
            &Client::new(),
            &[
                &format!("{base}/api/coding/paas/v4/models"),
                &format!("{base}/api/paas/v4/models"),
            ],
        )
        .await
        .expect("fallback should succeed");

        handle.join().expect("server thread");
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["glm-5.3-flash", "glm-5.4"]);
    }
}
