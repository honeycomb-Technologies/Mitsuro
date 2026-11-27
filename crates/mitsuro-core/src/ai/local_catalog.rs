//! Live model discovery and URL normalization for local & self-hosted providers.
//!
//! Supports runtime-native metadata endpoints (Exo `/models`, Ollama `/api/tags`
//! + `/api/show`, LM Studio `/api/v0/models`, llama.cpp `/props`, vLLM `/v1/models`)
//! with clean fallback to standard OpenAI-compatible `GET /v1/models`.

use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use serde_json::Value;
use tracing::debug;

use super::models::{ApiFormat, ModelCatalogSource, ModelMetadata};
use super::providers::{ProviderId, ReasoningControl, ReasoningEffort, ReasoningFormat};

const LOCAL_DISCOVERY_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const LOCAL_DISCOVERY_REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const OLLAMA_SHOW_TIMEOUT: Duration = Duration::from_secs(2);
const OLLAMA_SHOW_MAX_MODELS: usize = 24;
const DEFAULT_LOCAL_CONTEXT_WINDOW: usize = 32_768;
pub const MIN_LOCAL_CONTEXT_WINDOW: usize = 4_096;
const MIN_LOCAL_MAX_OUTPUT: usize = 4_096;
const MAX_DEFAULT_LOCAL_OUTPUT: usize = 32_768;

/// Validate and normalize a user-provided local or self-hosted base URL down to
/// the clean server root (preserving any custom reverse-proxy path prefix while
/// stripping standard OpenAI/Ollama/LM Studio API path suffixes).
pub fn normalize_local_base_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Endpoint URL cannot be empty");
    }

    let mut url = reqwest::Url::parse(trimmed)
        .with_context(|| format!("Invalid endpoint URL '{trimmed}' (expected http:// or https://)"))?;

    match url.scheme() {
        "http" | "https" => {}
        scheme => bail!("Unsupported URL scheme '{scheme}' (expected http or https)"),
    }
    if url.host_str().is_none() {
        bail!("Endpoint URL '{trimmed}' must include a hostname or IP address");
    }

    url.set_query(None);
    url.set_fragment(None);

    let mut path = url.path().trim_end_matches('/').to_string();
    for suffix in [
        "/v1/chat/completions",
        "/v1/responses",
        "/v1/messages",
        "/v1/models",
        "/api/v0/models",
        "/api/tags",
        "/v1",
    ] {
        if path.eq_ignore_ascii_case(suffix) {
            path.clear();
            break;
        }
        if path.len() > suffix.len()
            && path[path.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        {
            path.truncate(path.len() - suffix.len());
            path = path.trim_end_matches('/').to_string();
            break;
        }
    }

    url.set_path(&path);
    Ok(url.to_string().trim_end_matches('/').to_string())
}

/// Build the OpenAI-compatible chat completions URL for a normalized local root.
pub fn local_chat_completions_url(root_url: &str) -> String {
    format!("{}/v1/chat/completions", root_url.trim_end_matches('/'))
}

/// Build the OpenAI-compatible `/v1/models` URL for a normalized local root.
pub fn local_models_url(root_url: &str) -> String {
    format!("{}/v1/models", root_url.trim_end_matches('/'))
}

fn discovery_http_client(timeout: Duration) -> Result<Client> {
    Client::builder()
        .connect_timeout(LOCAL_DISCOVERY_CONNECT_TIMEOUT)
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("build local discovery HTTP client")
}

fn apply_optional_auth(request: RequestBuilder, api_key: Option<&str>) -> RequestBuilder {
    match api_key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => request.header("Authorization", format!("Bearer {key}")),
        None => request,
    }
}

/// Fetch live models from a local or self-hosted provider.
pub async fn fetch_models(
    provider: ProviderId,
    base_url: &str,
    api_key: Option<&str>,
) -> Result<Vec<ModelMetadata>> {
    fetch_models_with_options(provider, base_url, api_key, None).await
}

/// Fetch live models from a local or self-hosted provider with an optional
/// per-provider context window cap (for example, to trigger proactive
/// compaction before hitting a 12 GB GPU VRAM ceiling).
pub async fn fetch_models_with_options(
    provider: ProviderId,
    base_url: &str,
    api_key: Option<&str>,
    context_window_override: Option<usize>,
) -> Result<Vec<ModelMetadata>> {
    let root = normalize_local_base_url(base_url)?;
    let client = discovery_http_client(LOCAL_DISCOVERY_REQUEST_TIMEOUT)?;

    let mut models = match provider {
        ProviderId::Exo => fetch_exo_models(&client, &root, api_key).await?,
        ProviderId::Ollama => fetch_ollama_models(&client, &root, api_key).await?,
        ProviderId::LmStudio => fetch_lm_studio_models(&client, &root, api_key).await?,
        ProviderId::LlamaCpp => fetch_llama_cpp_models(&client, &root, api_key).await?,
        ProviderId::Vllm | ProviderId::OpenAiCompatible => {
            fetch_openai_compat_models(&client, provider, &root, api_key).await?
        }
        _ => bail!("{provider} is not a local provider"),
    };

    if let Some(cap) = effective_local_context_window_cap(context_window_override) {
        for model in &mut models {
            apply_context_window_cap(model, cap);
        }
    }

    models.sort_by(|left, right| left.id.cmp(&right.id));
    models.dedup_by(|left, right| left.id == right.id);
    debug!(
        provider = ?provider,
        count = models.len(),
        endpoint = %root,
        context_cap = ?context_window_override,
        "Fetched local model catalog"
    );
    Ok(models)
}

enum ExoRunningProbe {
    Running(Vec<String>),
    EmptyConfirmed,
    Unavailable,
}

async fn fetch_exo_models(
    client: &Client,
    root: &str,
    api_key: Option<&str>,
) -> Result<Vec<ModelMetadata>> {
    // 1. Check currently running/loaded Exo instances via `/ollama/api/ps`.
    // Exo rejects chat requests to unloaded catalog cards with 404, so when
    // one or more instances are loaded we surface the ready-to-chat instances
    // enriched with their `/models` card metadata.
    let running_probe = fetch_exo_running_instance_ids(client, root, api_key).await;

    // 2. Fetch Exo's rich `/models` card endpoint for `context_length`, `tasks`,
    // and `capabilities`.
    let native_url = format!("{root}/models");
    let mut all_cards = Vec::new();
    let mut models_endpoint_ok = false;
    if let Ok(resp) = apply_optional_auth(client.get(&native_url), api_key)
        .send()
        .await
    {
        if resp.status().is_success() {
            models_endpoint_ok = true;
            if let Ok(body) = resp.json::<Value>().await {
                all_cards = parse_exo_model_cards(&body);
            }
        }
    }

    match running_probe {
        ExoRunningProbe::Running(running_ids) => {
            let mut by_id: std::collections::HashMap<String, ModelMetadata> = all_cards
                .into_iter()
                .map(|model| (model.id.clone(), model))
                .collect();
            let mut ready = Vec::with_capacity(running_ids.len());
            for model_id in running_ids {
                if let Some(card) = by_id.remove(&model_id) {
                    ready.push(card);
                } else {
                    ready.push(build_local_model_metadata(
                        ProviderId::Exo,
                        &model_id,
                        format_local_display_name(&model_id),
                        None,
                        None,
                        true,
                        is_likely_vision_model(&model_id),
                        None,
                    ));
                }
            }
            return Ok(ready);
        }
        ExoRunningProbe::EmptyConfirmed => {
            // Live Exo node is reachable, but no model instance is running yet.
            // Don't flood the picker with 150+ unloaded catalog cards that 404 on chat;
            // surface clear actionable guidance while keeping the saved endpoint.
            let _ = models_endpoint_ok;
            bail!(
                "Connected to Exo at {root}, but no model instance is loaded yet. Launch a model in the Exo dashboard and refresh models."
            );
        }
        ExoRunningProbe::Unavailable => {}
    }

    // 3. Fallback for Exo proxies/older builds without `/ollama/api/ps`: prefer
    // downloaded models when available, otherwise return parsed text cards.
    let downloaded_url = format!("{root}/models?status=downloaded");
    if let Ok(resp) = apply_optional_auth(client.get(&downloaded_url), api_key)
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(body) = resp.json::<Value>().await {
                let downloaded = parse_exo_model_cards(&body);
                if !downloaded.is_empty() {
                    return Ok(downloaded);
                }
            }
        }
    }

    if !all_cards.is_empty() {
        return Ok(all_cards);
    }

    fetch_openai_compat_models(client, ProviderId::Exo, root, api_key).await
}

async fn fetch_exo_running_instance_ids(
    client: &Client,
    root: &str,
    api_key: Option<&str>,
) -> ExoRunningProbe {
    let ps_url = format!("{root}/ollama/api/ps");
    let Ok(resp) = apply_optional_auth(client.get(&ps_url), api_key)
        .send()
        .await
    else {
        return ExoRunningProbe::Unavailable;
    };
    if !resp.status().is_success() {
        return ExoRunningProbe::Unavailable;
    }
    let Ok(body) = resp.json::<Value>().await else {
        return ExoRunningProbe::Unavailable;
    };
    let Some(models) = body.get("models").and_then(Value::as_array) else {
        return ExoRunningProbe::Unavailable;
    };
    let mut ids = Vec::new();
    for entry in models {
        let Some(id) = entry
            .get("model")
            .or_else(|| entry.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if !ids.iter().any(|existing| existing == id) {
            ids.push(id.to_string());
        }
    }
    if ids.is_empty() {
        ExoRunningProbe::EmptyConfirmed
    } else {
        ExoRunningProbe::Running(ids)
    }
}

fn parse_exo_model_cards(value: &Value) -> Vec<ModelMetadata> {
    let entries: &[Value] = if let Some(arr) = value.as_array() {
        arr
    } else if let Some(arr) = value.get("data").and_then(Value::as_array) {
        arr
    } else if let Some(arr) = value.get("models").and_then(Value::as_array) {
        arr
    } else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for entry in entries {
        if let Some(tasks) = entry.get("tasks").and_then(Value::as_array) {
            let allows_text = tasks.iter().filter_map(Value::as_str).any(|task| {
                let lower = task.to_ascii_lowercase();
                lower == "textgeneration"
                    || lower == "text_generation"
                    || lower == "chat"
                    || lower == "completion"
                    || (lower.contains("text")
                        && !lower.contains("image")
                        && !lower.contains("audio")
                        && !lower.contains("speech")
                        && !lower.contains("embed"))
            });
            if !tasks.is_empty() && !allows_text {
                continue;
            }
        }

        let Some(id) = entry
            .get("model_id")
            .or_else(|| entry.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };

        let display_name = entry
            .get("name")
            .or_else(|| entry.get("display_name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format_local_display_name(id));
        let context = extract_context_length(entry);
        let capabilities = entry
            .get("capabilities")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|item| item.to_ascii_lowercase())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let vision = capabilities.iter().any(|cap| cap == "vision")
            || entry
                .get("tasks")
                .and_then(Value::as_array)
                .is_some_and(|tasks| {
                    tasks
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|task| task.to_ascii_lowercase().contains("vision"))
                })
            || is_likely_vision_model(id);
        let thinking_toggle = capabilities.iter().any(|cap| cap == "thinking_toggle");
        let explicit_thinking = thinking_toggle
            || capabilities
                .iter()
                .any(|cap| cap == "thinking" || cap == "reasoning");

        let mut model = build_local_model_metadata(
            ProviderId::Exo,
            id,
            display_name,
            context,
            None,
            true,
            vision,
            explicit_thinking.then_some(true),
        );
        if thinking_toggle {
            model = model
                .with_reasoning_levels(
                    vec![ReasoningEffort::None, ReasoningEffort::High],
                    Some(ReasoningEffort::High),
                    false,
                )
                .with_reasoning_control(ReasoningControl::Boolean);
        }
        out.push(model);
    }
    out
}

#[derive(Debug, Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaTagEntry>,
}

#[derive(Debug, Deserialize)]
struct OllamaTagEntry {
    name: String,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OllamaShowResponse {
    #[serde(default)]
    parameters: Option<String>,
    #[serde(default)]
    model_info: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    capabilities: Vec<String>,
}

async fn fetch_ollama_models(
    client: &Client,
    root: &str,
    api_key: Option<&str>,
) -> Result<Vec<ModelMetadata>> {
    let tags_url = format!("{root}/api/tags");
    if let Ok(resp) = apply_optional_auth(client.get(&tags_url), api_key)
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(tags) = resp.json::<OllamaTagsResponse>().await {
                if !tags.models.is_empty() {
                    let show_client = discovery_http_client(OLLAMA_SHOW_TIMEOUT).ok();
                    let mut models = Vec::with_capacity(tags.models.len());

                    for (index, entry) in tags.models.into_iter().enumerate() {
                        let id = entry
                            .model
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| entry.name.trim())
                            .to_string();
                        if id.is_empty() || is_embedding_model_id(&id) {
                            continue;
                        }

                        let mut context = None;
                        let mut supports_tools = true;
                        let mut supports_vision = is_likely_vision_model(&id);
                        let mut supports_thinking = None;

                        if index < OLLAMA_SHOW_MAX_MODELS {
                            if let Some(ref show_client) = show_client {
                                if let Some(show) =
                                    fetch_ollama_show(show_client, root, &id, api_key).await
                                {
                                    context = extract_ollama_context(&show);
                                    if !show.capabilities.is_empty() {
                                        supports_tools = show
                                            .capabilities
                                            .iter()
                                            .any(|cap| cap.eq_ignore_ascii_case("tools"));
                                        supports_vision = supports_vision
                                            || show
                                                .capabilities
                                                .iter()
                                                .any(|cap| cap.eq_ignore_ascii_case("vision"));
                                        if show
                                            .capabilities
                                            .iter()
                                            .any(|cap| cap.eq_ignore_ascii_case("thinking"))
                                        {
                                            supports_thinking = Some(true);
                                        }
                                    }
                                }
                            }
                        }

                        models.push(build_local_model_metadata(
                            ProviderId::Ollama,
                            &id,
                            format_local_display_name(&id),
                            context,
                            None,
                            supports_tools,
                            supports_vision,
                            supports_thinking,
                        ));
                    }

                    if !models.is_empty() {
                        return Ok(models);
                    }
                }
            }
        }
    }

    fetch_openai_compat_models(client, ProviderId::Ollama, root, api_key).await
}

async fn fetch_ollama_show(
    client: &Client,
    root: &str,
    model: &str,
    api_key: Option<&str>,
) -> Option<OllamaShowResponse> {
    let url = format!("{root}/api/show");
    let resp = apply_optional_auth(client.post(&url), api_key)
        .json(&serde_json::json!({ "model": model }))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<OllamaShowResponse>().await.ok()
}

fn extract_ollama_context(show: &OllamaShowResponse) -> Option<usize> {
    // Explicit Modelfile `num_ctx` parameter takes precedence over architecture default.
    if let Some(params) = show.parameters.as_deref() {
        for line in params.lines() {
            let mut parts = line.split_whitespace();
            if parts.next().is_some_and(|key| key.eq_ignore_ascii_case("num_ctx")) {
                if let Some(val) = parts.next().and_then(|v| v.parse::<usize>().ok()) {
                    if val >= 512 {
                        return Some(val);
                    }
                }
            }
        }
    }

    let info = show.model_info.as_ref()?;
    for (key, value) in info {
        if key.ends_with(".context_length") || key == "context_length" {
            if let Some(val) = value.as_u64().and_then(|n| usize::try_from(n).ok()) {
                if val >= 512 {
                    return Some(val);
                }
            }
        }
    }
    None
}

#[derive(Debug, Deserialize)]
struct LmStudioModelsResponse {
    #[serde(default)]
    data: Vec<LmStudioModelEntry>,
}

#[derive(Debug, Deserialize)]
struct LmStudioModelEntry {
    id: String,
    #[serde(default, rename = "type")]
    model_type: Option<String>,
    #[serde(default)]
    max_context_length: Option<usize>,
    #[serde(default)]
    loaded_context_length: Option<usize>,
    #[serde(default)]
    capabilities: Vec<String>,
}

async fn fetch_lm_studio_models(
    client: &Client,
    root: &str,
    api_key: Option<&str>,
) -> Result<Vec<ModelMetadata>> {
    let url = format!("{root}/api/v0/models");
    if let Ok(resp) = apply_optional_auth(client.get(&url), api_key).send().await {
        if resp.status().is_success() {
            if let Ok(list) = resp.json::<LmStudioModelsResponse>().await {
                let mut models = Vec::new();
                for entry in list.data {
                    let id = entry.id.trim();
                    if id.is_empty() || is_embedding_model_id(id) {
                        continue;
                    }
                    if entry
                        .model_type
                        .as_deref()
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("embeddings"))
                    {
                        continue;
                    }
                    let context = entry
                        .loaded_context_length
                        .filter(|&n| n >= 512)
                        .or_else(|| entry.max_context_length.filter(|&n| n >= 512));
                    let supports_vision = entry
                        .model_type
                        .as_deref()
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("vlm"))
                        || is_likely_vision_model(id);
                    let supports_tools = if entry.capabilities.is_empty() {
                        true
                    } else {
                        entry.capabilities.iter().any(|cap| {
                            cap.eq_ignore_ascii_case("tool_use")
                                || cap.eq_ignore_ascii_case("tools")
                        })
                    };
                    models.push(build_local_model_metadata(
                        ProviderId::LmStudio,
                        id,
                        format_local_display_name(id),
                        context,
                        None,
                        supports_tools,
                        supports_vision,
                        None,
                    ));
                }
                if !models.is_empty() {
                    return Ok(models);
                }
            }
        }
    }

    fetch_openai_compat_models(client, ProviderId::LmStudio, root, api_key).await
}

async fn fetch_llama_cpp_models(
    client: &Client,
    root: &str,
    api_key: Option<&str>,
) -> Result<Vec<ModelMetadata>> {
    let props = fetch_llama_cpp_props(client, root, api_key).await;
    let mut models = fetch_openai_compat_models(client, ProviderId::LlamaCpp, root, api_key).await?;

    if let Some((n_ctx, vision)) = props {
        for model in &mut models {
            if let Some(ctx) = n_ctx {
                model.context_window = ctx.max(MIN_LOCAL_CONTEXT_WINDOW);
                model.max_output = default_local_max_output(model.context_window);
            }
            if vision {
                model.supports_vision = true;
            }
        }
    }
    Ok(models)
}

async fn fetch_llama_cpp_props(
    client: &Client,
    root: &str,
    api_key: Option<&str>,
) -> Option<(Option<usize>, bool)> {
    let url = format!("{root}/props");
    let resp = apply_optional_auth(client.get(&url), api_key)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json = resp.json::<Value>().await.ok()?;
    let n_ctx = json
        .get("default_generation_settings")
        .and_then(|s| s.get("n_ctx"))
        .or_else(|| json.get("n_ctx"))
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n >= 512);
    let vision = json
        .get("modalities")
        .and_then(|m| m.get("vision"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some((n_ctx, vision))
}

async fn fetch_openai_compat_models(
    client: &Client,
    provider: ProviderId,
    root: &str,
    api_key: Option<&str>,
) -> Result<Vec<ModelMetadata>> {
    let url = local_models_url(root);
    let response = apply_optional_auth(client.get(&url), api_key)
        .send()
        .await
        .with_context(|| format!("Failed to reach {provider} at {url}"))?;
    let status = response.status();
    if !status.is_success() {
        let detail = response.text().await.unwrap_or_default();
        bail!("{provider} models API error ({url}): {status} - {detail}");
    }

    let body = response
        .json::<Value>()
        .await
        .with_context(|| format!("Invalid JSON from {provider} at {url}"))?;
    let entries = body
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| body.get("models").and_then(Value::as_array))
        .or_else(|| body.as_array())
        .ok_or_else(|| anyhow::anyhow!("{provider} models response missing model list"))?;

    let mut models = Vec::new();
    for entry in entries {
        let Some(id) = entry
            .get("id")
            .or_else(|| entry.get("model_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if is_embedding_model_id(id) {
            continue;
        }
        let context = extract_context_length(entry);
        let max_output = entry
            .get("max_output_tokens")
            .or_else(|| entry.get("max_completion_tokens"))
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n >= 256);
        let display_name = entry
            .get("display_name")
            .or_else(|| entry.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format_local_display_name(id));

        models.push(build_local_model_metadata(
            provider,
            id,
            display_name,
            context,
            max_output,
            true,
            is_likely_vision_model(id),
            None,
        ));
    }

    if models.is_empty() {
        bail!("{provider} at {root} returned no chat models");
    }

    Ok(models)
}

fn local_context_window_cap() -> Option<usize> {
    std::env::var("MITSURO_LOCAL_CONTEXT_LIMIT")
        .ok()
        .and_then(|raw| raw.trim().parse::<usize>().ok())
        .filter(|&n| n >= MIN_LOCAL_CONTEXT_WINDOW)
}

pub fn effective_local_context_window_cap(override_limit: Option<usize>) -> Option<usize> {
    override_limit
        .filter(|&n| n >= MIN_LOCAL_CONTEXT_WINDOW)
        .or_else(local_context_window_cap)
}

fn apply_context_window_cap(model: &mut ModelMetadata, cap: usize) {
    let capped = model.context_window.min(cap).max(MIN_LOCAL_CONTEXT_WINDOW);
    model.context_window = capped;
    let max_allowed_output = (capped / 2).max(1_024);
    model.max_output = model.max_output.min(max_allowed_output);
}

#[allow(clippy::too_many_arguments)]
fn build_local_model_metadata(
    provider: ProviderId,
    id: &str,
    display_name: String,
    context_window: Option<usize>,
    max_output: Option<usize>,
    supports_tools: bool,
    supports_vision: bool,
    explicit_thinking: Option<bool>,
) -> ModelMetadata {
    let mut context = context_window
        .filter(|&n| n >= 512)
        .unwrap_or(DEFAULT_LOCAL_CONTEXT_WINDOW)
        .max(MIN_LOCAL_CONTEXT_WINDOW);
    if let Some(cap) = local_context_window_cap() {
        context = context.min(cap).max(MIN_LOCAL_CONTEXT_WINDOW);
    }
    let output = max_output
        .unwrap_or_else(|| default_local_max_output(context))
        .min((context / 2).max(1_024));

    let mut metadata = ModelMetadata::new(id, &display_name, provider)
        .with_transport(ApiFormat::OpenAI)
        .with_context(context, output)
        .with_catalog_provenance(ModelCatalogSource::LiveDynamic, None);
    metadata.supports_tools = supports_tools;
    metadata.supports_vision = supports_vision;
    metadata.is_free = true;

    let has_reasoning = explicit_thinking.unwrap_or_else(|| is_likely_reasoning_model(id));
    if has_reasoning {
        // Local runtimes stream reasoning in `delta.reasoning_content` /
        // `delta.reasoning` natively; OutputOnly parses thinking cleanly
        // without sending cloud-specific reasoning control keys that strict
        // local OpenAI servers reject.
        metadata = metadata
            .with_thinking(ReasoningFormat::OpenAI)
            .with_reasoning_control(ReasoningControl::OutputOnly);
    }

    metadata
}

fn default_local_max_output(context_window: usize) -> usize {
    (context_window / 4).clamp(MIN_LOCAL_MAX_OUTPUT, MAX_DEFAULT_LOCAL_OUTPUT)
}

fn extract_context_length(entry: &Value) -> Option<usize> {
    for key in [
        "loaded_context_length",
        "context_length",
        "max_model_len",
        "max_context_length",
        "context_window",
        "n_ctx",
    ] {
        if let Some(val) = entry
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n >= 512)
        {
            return Some(val);
        }
    }
    entry
        .get("meta")
        .and_then(|meta| meta.get("n_ctx_train"))
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n >= 512)
}

fn format_local_display_name(id: &str) -> String {
    let trimmed = id.trim();
    if let Some((_, tail)) = trimmed.rsplit_once('/') {
        if !tail.is_empty() {
            return tail.to_string();
        }
    }
    trimmed.to_string()
}

fn is_embedding_model_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.contains("embed") || lower.contains("bge-") || lower.contains("rerank")
}

fn is_likely_vision_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.contains("-vl")
        || lower.contains("vision")
        || lower.contains("llava")
        || lower.contains("pixtral")
        || lower.contains("minicpm-v")
        || lower.contains("gemma-3")
        || lower.contains("gemma3")
        || lower.contains("qwen2.5-vl")
        || lower.contains("qwen3-vl")
}

fn is_likely_reasoning_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.contains("deepseek-r1")
        || lower.contains("-r1")
        || lower.contains("qwq")
        || lower.contains("qwen3")
        || lower.contains("qwen-3")
        || lower.contains("gpt-oss")
        || lower.contains("magistral")
        || lower.contains("thinking")
        || lower.contains("reasoner")
        || lower.contains("glm-4.7")
        || lower.contains("glm-5")
        || lower.contains("minimax-m")
}

#[cfg(test)]
mod tests {
    use std::thread;

    use tiny_http::{Header, Response, Server};

    use super::*;

    #[test]
    fn normalize_local_base_url_strips_api_suffixes_and_preserves_proxy_prefix() {
        assert_eq!(
            normalize_local_base_url("http://127.0.0.1:52415/v1/chat/completions").unwrap(),
            "http://127.0.0.1:52415"
        );
        assert_eq!(
            normalize_local_base_url("http://mac-studio.local:52415/v1/").unwrap(),
            "http://mac-studio.local:52415"
        );
        assert_eq!(
            normalize_local_base_url("https://cluster.tail123.ts.net/exo/v1/models").unwrap(),
            "https://cluster.tail123.ts.net/exo"
        );
        assert_eq!(
            local_chat_completions_url("http://127.0.0.1:52415"),
            "http://127.0.0.1:52415/v1/chat/completions"
        );
        assert!(normalize_local_base_url("").is_err());
        assert!(normalize_local_base_url("ftp://127.0.0.1:52415").is_err());
        assert!(normalize_local_base_url("not-a-url").is_err());
    }

    #[test]
    fn exo_discovery_requires_an_explicit_per_model_thinking_toggle() {
        let models = parse_exo_model_cards(&serde_json::json!([
            {"id": "model-a", "capabilities": ["thinking_toggle"]},
            {"id": "model-b", "capabilities": ["thinking"]},
            {"id": "qwen3"},
            {"id": "model-c"}
        ]));
        let expected = [
            Some(ReasoningControl::Boolean),
            Some(ReasoningControl::OutputOnly),
            Some(ReasoningControl::OutputOnly),
            None,
        ];
        assert_eq!(models.len(), expected.len());
        for (model, control) in models.iter().zip(expected) {
            let runtime = model.resolve_runtime();
            assert_eq!(
                runtime.capabilities.reasoning_control, control,
                "{}",
                model.id
            );
            assert_eq!(runtime.capabilities.supports_thinking, control.is_some());
            if control == Some(ReasoningControl::Boolean) {
                assert_eq!(
                    model.supported_reasoning_levels,
                    vec![ReasoningEffort::None, ReasoningEffort::High]
                );
                assert_eq!(model.default_reasoning_level, Some(ReasoningEffort::High));
                assert!(!model.reasoning_is_mandatory);
            } else {
                assert!(model.supported_reasoning_levels.is_empty());
                assert_eq!(model.default_reasoning_level, None);
            }
            let initial = crate::ai::CallOptions::default().canonicalized_for_runtime(&runtime);
            assert_eq!(initial.reasoning_control, control);
            assert!(initial.thinking.is_none());
            assert!(initial.reasoning_effort.is_none());
            assert_eq!(
                initial.exo_enable_thinking(ProviderId::Exo, ApiFormat::OpenAI),
                None
            );

            let explicit_on = crate::ai::CallOptions {
                reasoning_effort: Some(ReasoningEffort::High),
                ..Default::default()
            }
            .canonicalized_for_runtime(&runtime);
            let explicit_off = crate::ai::CallOptions {
                reasoning_effort: Some(ReasoningEffort::None),
                ..Default::default()
            }
            .canonicalized_for_runtime(&runtime);
            if control == Some(ReasoningControl::Boolean) {
                assert_eq!(
                    explicit_on.exo_enable_thinking(ProviderId::Exo, ApiFormat::OpenAI),
                    Some(true)
                );
                assert_eq!(
                    explicit_off.exo_enable_thinking(ProviderId::Exo, ApiFormat::OpenAI),
                    Some(false)
                );
            } else {
                assert_eq!(
                    explicit_on.exo_enable_thinking(ProviderId::Exo, ApiFormat::OpenAI),
                    None
                );
                assert_eq!(
                    explicit_off.exo_enable_thinking(ProviderId::Exo, ApiFormat::OpenAI),
                    None
                );
            }
        }
    }

    #[tokio::test]
    async fn exo_discovery_parses_native_model_cards_with_context_length() {
        let server = Server::http("127.0.0.1:0").expect("bind mock exo");
        let base_url = format!("http://{}", server.server_addr());
        let handle = thread::spawn(move || {
            // 1. /ollama/api/ps -> 404 (legacy Exo / proxy without Ollama PS endpoint)
            let req_ps = server.recv().expect("receive /ollama/api/ps");
            assert_eq!(req_ps.url(), "/ollama/api/ps");
            req_ps
                .respond(Response::from_string("not found").with_status_code(404))
                .unwrap();

            // 2. /models -> full card catalog including image/embedding cards
            let req = server.recv().expect("receive /models");
            assert_eq!(req.url(), "/models");
            let body = r#"{"data":[
                {"id":"mlx-community/Qwen3.5-9B-4bit","name":"Qwen3.5-9B-4bit","context_length":262144,"tasks":["TextGeneration"],"capabilities":["text","thinking","vision"]},
                {"id":"mlx-community/flux-dev","context_length":4096,"tasks":["ImageGeneration"]},
                {"id":"mlx-community/bge-embed","context_length":8192,"tasks":["Embeddings"]}
            ]}"#;
            req.respond(
                Response::from_string(body).with_header(
                    Header::from_bytes("Content-Type", "application/json").unwrap(),
                ),
            )
            .unwrap();

            // 3. /models?status=downloaded -> none downloaded yet, falls back to /models
            let req_dl = server.recv().expect("receive /models?status=downloaded");
            assert_eq!(req_dl.url(), "/models?status=downloaded");
            req_dl
                .respond(
                    Response::from_string(r#"{"data":[]}"#).with_header(
                        Header::from_bytes("Content-Type", "application/json").unwrap(),
                    ),
                )
                .unwrap();
        });

        let models = fetch_models(ProviderId::Exo, &base_url, None)
            .await
            .expect("exo models");
        handle.join().unwrap();

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "mlx-community/Qwen3.5-9B-4bit");
        assert_eq!(models[0].display_name, "Qwen3.5-9B-4bit");
        assert_eq!(models[0].context_window, 262_144);
        assert_eq!(models[0].max_output, 32_768);
        assert_eq!(models[0].api_format, ApiFormat::OpenAI);
        assert!(models[0].supports_vision);
        assert!(models[0].supports_thinking);
        assert_eq!(
            models[0].reasoning_control,
            Some(ReasoningControl::OutputOnly)
        );
    }

    #[tokio::test]
    async fn exo_discovery_reports_actionable_guidance_when_zero_instances_running() {
        let server = Server::http("127.0.0.1:0").expect("bind mock exo");
        let base_url = format!("http://{}", server.server_addr());
        let handle = thread::spawn(move || {
            let req_ps = server.recv().expect("receive /ollama/api/ps");
            assert_eq!(req_ps.url(), "/ollama/api/ps");
            req_ps
                .respond(
                    Response::from_string(r#"{"models":[]}"#).with_header(
                        Header::from_bytes("Content-Type", "application/json").unwrap(),
                    ),
                )
                .unwrap();

            let req = server.recv().expect("receive /models");
            assert_eq!(req.url(), "/models");
            req.respond(
                Response::from_string(
                    r#"{"data":[{"id":"mlx-community/DeepSeek-V3.1-8bit","tasks":["TextGeneration"]}]}"#,
                )
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
            )
            .unwrap();
        });

        let err = fetch_models(ProviderId::Exo, &base_url, None)
            .await
            .expect_err("zero running Exo instances should surface actionable guidance");
        handle.join().unwrap();

        let msg = err.to_string();
        assert!(
            msg.contains("no model instance is loaded yet"),
            "unexpected error message: {msg}"
        );
    }

    #[tokio::test]
    async fn exo_discovery_prefers_running_instances_enriched_with_card_metadata() {
        let server = Server::http("127.0.0.1:0").expect("bind mock exo");
        let base_url = format!("http://{}", server.server_addr());
        let handle = thread::spawn(move || {
            let req_ps = server.recv().expect("receive /ollama/api/ps");
            assert_eq!(req_ps.url(), "/ollama/api/ps");
            req_ps
                .respond(
                    Response::from_string(
                        r#"{"models":[{"name":"mlx-community/Qwen3.5-9B-4bit","model":"mlx-community/Qwen3.5-9B-4bit"}]}"#,
                    )
                    .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
                )
                .unwrap();

            let req = server.recv().expect("receive /models");
            assert_eq!(req.url(), "/models");
            let body = r#"{"data":[
                {"id":"mlx-community/Qwen3.5-9B-4bit","name":"Qwen3.5-9B-4bit","context_length":262144,"tasks":["TextGeneration"],"capabilities":["text","thinking","vision"]},
                {"id":"mlx-community/DeepSeek-V3.1-8bit","name":"DeepSeek-V3.1-8bit","context_length":163840,"tasks":["TextGeneration"]}
            ]}"#;
            req.respond(
                Response::from_string(body).with_header(
                    Header::from_bytes("Content-Type", "application/json").unwrap(),
                ),
            )
            .unwrap();
        });

        let models = fetch_models(ProviderId::Exo, &base_url, None)
            .await
            .expect("exo running models");
        handle.join().unwrap();

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "mlx-community/Qwen3.5-9B-4bit");
        assert_eq!(models[0].context_window, 262_144);
        assert!(models[0].supports_vision);
        assert!(models[0].supports_thinking);
    }

    #[tokio::test]
    async fn context_window_override_caps_discovered_exo_card_and_output() {
        let server = Server::http("127.0.0.1:0").expect("bind mock exo");
        let base_url = format!("http://{}", server.server_addr());
        let handle = thread::spawn(move || {
            let req_ps = server.recv().expect("receive /ollama/api/ps");
            req_ps
                .respond(
                    Response::from_string(
                        r#"{"models":[{"model":"mlx-community/Qwen3.5-9B-4bit"}]}"#,
                    )
                    .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
                )
                .unwrap();

            let req = server.recv().expect("receive /models");
            req.respond(
                Response::from_string(
                    r#"{"data":[{"id":"mlx-community/Qwen3.5-9B-4bit","name":"Qwen3.5-9B-4bit","context_length":262144,"tasks":["TextGeneration"],"capabilities":["text","thinking"]}]}"#,
                )
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
            )
            .unwrap();
        });

        let models =
            fetch_models_with_options(ProviderId::Exo, &base_url, None, Some(10_240))
                .await
                .expect("capped exo models");
        handle.join().unwrap();

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].context_window, 10_240);
        assert!(models[0].max_output <= 5_120);
    }

    #[tokio::test]
    async fn ollama_discovery_reads_tags_and_show_context_and_capabilities() {
        let server = Server::http("127.0.0.1:0").expect("bind mock ollama");
        let base_url = format!("http://{}", server.server_addr());
        let handle = thread::spawn(move || {
            let req1 = server.recv().expect("receive /api/tags");
            assert_eq!(req1.url(), "/api/tags");
            req1.respond(
                Response::from_string(
                    r#"{"models":[{"name":"qwen3-coder:30b"},{"name":"nomic-embed-text:latest"}]}"#,
                )
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
            )
            .unwrap();

            let req2 = server.recv().expect("receive /api/show");
            assert_eq!(req2.url(), "/api/show");
            req2.respond(
                Response::from_string(
                    r#"{"model_info":{"qwen3.context_length":65536},"capabilities":["completion","tools","thinking","thinking_toggle"]}"#,
                )
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
            )
            .unwrap();
        });

        let models = fetch_models(ProviderId::Ollama, &base_url, None)
            .await
            .expect("ollama models");
        handle.join().unwrap();

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "qwen3-coder:30b");
        assert_eq!(models[0].context_window, 65_536);
        assert!(models[0].supports_tools);
        assert!(models[0].supports_thinking);
        assert_eq!(
            models[0].reasoning_control,
            Some(ReasoningControl::OutputOnly)
        );
    }

    #[tokio::test]
    async fn lm_studio_discovery_uses_loaded_context_and_filters_embeddings() {
        let server = Server::http("127.0.0.1:0").expect("bind mock lm studio");
        let base_url = format!("http://{}", server.server_addr());
        let handle = thread::spawn(move || {
            let req = server.recv().expect("receive /api/v0/models");
            assert_eq!(req.url(), "/api/v0/models");
            let body = r#"{"data":[
                {"id":"qwen2.5-vl-7b","type":"vlm","max_context_length":131072,"loaded_context_length":49152,"capabilities":["tool_use"]},
                {"id":"text-embedding-nomic","type":"embeddings","max_context_length":8192}
            ]}"#;
            req.respond(
                Response::from_string(body).with_header(
                    Header::from_bytes("Content-Type", "application/json").unwrap(),
                ),
            )
            .unwrap();
        });

        let models = fetch_models(ProviderId::LmStudio, &base_url, None)
            .await
            .expect("lm studio models");
        handle.join().unwrap();

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].context_window, 49_152);
        assert!(models[0].supports_vision);
        assert!(models[0].supports_tools);
    }

    #[tokio::test]
    async fn llama_cpp_merges_props_n_ctx_and_vllm_reads_max_model_len_with_bearer_key() {
        let llama = Server::http("127.0.0.1:0").expect("bind mock llama-server");
        let llama_url = format!("http://{}", llama.server_addr());
        let h1 = thread::spawn(move || {
            for _ in 0..2 {
                let req = llama.recv().expect("llama req");
                let body = if req.url() == "/props" {
                    r#"{"default_generation_settings":{"n_ctx":98304},"modalities":{"vision":true}}"#
                } else {
                    r#"{"data":[{"id":"DeepSeek-R1-Distill-Qwen-32B.gguf"}]}"#
                };
                req.respond(
                    Response::from_string(body).with_header(
                        Header::from_bytes("Content-Type", "application/json").unwrap(),
                    ),
                )
                .unwrap();
            }
        });
        let llama_models = fetch_models(ProviderId::LlamaCpp, &llama_url, None)
            .await
            .expect("llama models");
        h1.join().unwrap();
        assert_eq!(llama_models[0].context_window, 98_304);
        assert!(llama_models[0].supports_vision);
        assert!(llama_models[0].supports_thinking);

        let vllm = Server::http("127.0.0.1:0").expect("bind mock vllm");
        let vllm_url = format!("http://{}", vllm.server_addr());
        let h2 = thread::spawn(move || {
            let req = vllm.recv().expect("vllm req");
            let auth = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("Authorization"))
                .map(|h| h.value.as_str().to_string());
            assert_eq!(auth.as_deref(), Some("Bearer secret-vllm"));
            req.respond(
                Response::from_string(
                    r#"{"data":[{"id":"Qwen/Qwen3-Coder-480B-A35B","max_model_len":262144}]}"#,
                )
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
            )
            .unwrap();
        });
        let vllm_models = fetch_models(ProviderId::Vllm, &vllm_url, Some("secret-vllm"))
            .await
            .expect("vllm models");
        h2.join().unwrap();
        assert_eq!(vllm_models[0].context_window, 262_144);
        assert_eq!(vllm_models[0].max_output, 32_768);
        assert!(vllm_models[0].supports_thinking);
    }
}
