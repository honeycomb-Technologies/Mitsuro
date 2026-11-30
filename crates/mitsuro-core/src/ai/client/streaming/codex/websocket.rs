use anyhow::Result;
use futures::{SinkExt, StreamExt};
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{info, warn};
use url::Url;

use super::super::super::config::CallOptions;
use super::super::super::core::AiClient;
use super::super::super::RemoteAttemptPolicy;
use super::super::shared::{ensure_success_stream_response, log_request_metrics, start_sse_stream};
use crate::ai::format::openai::OpenAIFormat;
use crate::ai::model_profile::SystemPromptSections;
use crate::ai::parsers::OpenAIParser;
use crate::ai::retry::safe_provider_event_error;
use crate::ai::sse::{create_streaming_channels, SseStreamProcessor};
use crate::ai::streaming::StreamPart;
use crate::ai::transport_policy::StreamTransportPolicy;
use crate::ai::types::ModelMessage;

use super::request::{assistant_fingerprint_from_response, prepare_codex_ws_request};
use super::session::{CodexContinuation, CodexSessionGuard, CodexWebSocket};

enum CodexPayloadState {
    Continue,
    Complete {
        response_id: Option<String>,
        assistant_fingerprint: Option<String>,
    },
    Error {
        error: String,
        retryable: bool,
    },
}

fn codex_cache_stable_instructions(prompt_sections: &SystemPromptSections) -> String {
    let mut sections = Vec::new();

    if !prompt_sections.base_prompt.is_empty() {
        sections.push(prompt_sections.base_prompt.as_str());
    }
    if !prompt_sections.identity_context.is_empty() {
        sections.push(prompt_sections.identity_context.as_str());
    }
    if !prompt_sections.project_context.is_empty() {
        sections.push(prompt_sections.project_context.as_str());
    }

    sections.join("\n\n---\n\n")
}

async fn process_codex_ws_payload(
    payload: &str,
    parser: &OpenAIParser,
    processor: &mut SseStreamProcessor,
    tx_err: &mpsc::UnboundedSender<StreamPart>,
) -> CodexPayloadState {
    if let Ok(json) = serde_json::from_str::<Value>(payload) {
        log_codex_ws_rate_limits(&json);
        let event_type = json.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if matches!(event_type, "error" | "response.failed") || event_type.contains("error") {
            let detail = AiClient::codex_ws_error_message(&json)
                .unwrap_or_else(|| "Codex websocket API error [metadata=unavailable]".to_string());
            return CodexPayloadState::Error {
                error: detail,
                retryable: AiClient::codex_api_event_is_retryable(&json),
            };
        }
        if matches!(event_type, "response.done" | "response.completed") {
            if let Err(e) = processor.process_sse_data(payload, parser).await {
                let _ = tx_err.send(StreamPart::Error {
                    error: safe_provider_event_error(
                        "Codex websocket parsing error",
                        None,
                        Some("invalid_request_error"),
                        Some(&e.to_string()),
                    ),
                });
                return CodexPayloadState::Error {
                    error: "Codex websocket parsing error".to_string(),
                    retryable: false,
                };
            }
            let response = json.get("response").unwrap_or(&json);
            return CodexPayloadState::Complete {
                response_id: response
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                assistant_fingerprint: assistant_fingerprint_from_response(response),
            };
        }
    }

    if let Err(e) = processor.process_sse_data(payload, parser).await {
        let _ = tx_err.send(StreamPart::Error {
            error: safe_provider_event_error(
                "Codex websocket parsing error",
                None,
                Some("invalid_request_error"),
                Some(&e.to_string()),
            ),
        });
        return CodexPayloadState::Error {
            error: "Codex websocket parsing error".to_string(),
            retryable: false,
        };
    }

    CodexPayloadState::Continue
}

fn codex_ws_error_code(payload: &str) -> Option<String> {
    let json = serde_json::from_str::<Value>(payload).ok()?;
    json.pointer("/error/code")
        .or_else(|| json.pointer("/response/error/code"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn should_retry_missing_codex_continuation(
    attempt_policy: RemoteAttemptPolicy,
    sent_delta: bool,
    retried_full: bool,
    error_code: Option<&str>,
) -> bool {
    attempt_policy.allows_retry()
        && sent_delta
        && !retried_full
        && error_code == Some("previous_response_not_found")
}

fn should_retry_codex_api_event(
    attempt_policy: RemoteAttemptPolicy,
    retryable: bool,
    saw_provider_output: bool,
    api_retries: u32,
) -> bool {
    attempt_policy.allows_retry() && retryable && !saw_provider_output && api_retries < 3
}

pub(super) async fn call_streaming_chatgpt_codex_ws(
    client: &AiClient,
    messages: Vec<ModelMessage>,
    options: &CallOptions,
    call_start: Instant,
    attempt_policy: RemoteAttemptPolicy,
) -> Result<mpsc::UnboundedReceiver<StreamPart>> {
    let format_handler = OpenAIFormat::new(client.config().api_format);
    let prompt_sections = client.system_prompt_sections(
        &client.config().model,
        &messages,
        options.system_prompt.as_deref(),
        options.tools.as_deref(),
    );
    let system_prompt = codex_cache_stable_instructions(&prompt_sections);
    let volatile_context = (!prompt_sections.session_context.trim().is_empty())
        .then_some(prompt_sections.session_context.as_str());

    let max_tokens = options.max_tokens.unwrap_or(client.config().max_tokens);
    let body = client.build_chatgpt_codex_body(
        &messages,
        &system_prompt,
        volatile_context,
        max_tokens,
        options,
        &format_handler,
    );

    let ws_url = resolve_codex_ws_url(&client.config().api_url())?;
    let session_key = options
        .session_id
        .as_deref()
        .filter(|session_id| !session_id.is_empty())
        .map(|session_id| {
            format!(
                "{}:{}:{}",
                client.provider_id(),
                client.config().model,
                session_id
            )
        });
    let mut state = if let Some(session_key) = session_key.as_deref() {
        client
            .codex_ws_pool
            .session(session_key)
            .await
            .lock_owned()
            .await
    } else {
        CodexSessionGuard::ephemeral().await
    };

    if !state.can_reuse_connection() {
        state.reset();
    }

    let prepared = prepare_codex_ws_request(
        body,
        &messages,
        volatile_context,
        state.continuation.as_ref(),
    );

    if state.connection.is_none() {
        match connect_codex_websocket(client, &ws_url, options).await {
            Ok(connection) => {
                state.connection = Some(connection);
                state.connected_at = Some(Instant::now());
                state.touch_activity();
                info!(
                    "ChatGPT Codex websocket connected in {:?}",
                    call_start.elapsed()
                );
            }
            Err(e) => {
                let safe_error = safe_provider_event_error(
                    "ChatGPT Codex websocket connect failed",
                    None,
                    Some("server_error"),
                    Some(&e.to_string()),
                );
                warn!(
                    error = %safe_error,
                    retry_allowed = attempt_policy.allows_retry(),
                    "ChatGPT Codex websocket connect failed"
                );
                if !attempt_policy.allows_retry() {
                    drop(state);
                    return Err(anyhow::Error::msg(safe_error));
                }
                let full_body = prepared.full_body;
                drop(state);
                return call_streaming_chatgpt_codex_http(client, full_body, call_start).await;
            }
        }
    }

    let mut create_payload = AiClient::codex_ws_create_payload(prepared.websocket_body.clone());
    let mut sent_delta = prepared.used_continuation;
    let send_result = state
        .connection
        .as_mut()
        .expect("Codex connection initialized")
        .send(Message::Text(create_payload.to_string()))
        .await;

    if let Err(error) = send_result {
        let safe_error = safe_provider_event_error(
            "ChatGPT Codex websocket send failed",
            None,
            Some("server_error"),
            Some(&error.to_string()),
        );
        warn!(
            error = %safe_error,
            retry_allowed = attempt_policy.allows_retry(),
            "ChatGPT Codex websocket send failed"
        );
        state.reset();
        if !attempt_policy.allows_retry() {
            drop(state);
            return Err(anyhow::Error::msg(safe_error));
        }
        match connect_codex_websocket(client, &ws_url, options).await {
            Ok(mut connection) => {
                create_payload = AiClient::codex_ws_create_payload(prepared.full_body.clone());
                if let Err(retry_error) = connection
                    .send(Message::Text(create_payload.to_string()))
                    .await
                {
                    let safe_error = safe_provider_event_error(
                        "ChatGPT Codex websocket retry failed",
                        None,
                        Some("server_error"),
                        Some(&retry_error.to_string()),
                    );
                    warn!(
                        error = %safe_error,
                        "ChatGPT Codex websocket retry failed; falling back to HTTP streaming"
                    );
                    let full_body = prepared.full_body;
                    drop(state);
                    return call_streaming_chatgpt_codex_http(client, full_body, call_start).await;
                }
                state.connection = Some(connection);
                state.connected_at = Some(Instant::now());
                state.touch_activity();
                sent_delta = false;
            }
            Err(reconnect_error) => {
                let safe_error = safe_provider_event_error(
                    "ChatGPT Codex websocket reconnect failed",
                    None,
                    Some("server_error"),
                    Some(&reconnect_error.to_string()),
                );
                warn!(
                    error = %safe_error,
                    "ChatGPT Codex websocket reconnect failed; falling back to HTTP streaming"
                );
                let full_body = prepared.full_body;
                drop(state);
                return call_streaming_chatgpt_codex_http(client, full_body, call_start).await;
            }
        }
    }

    info!(
        transport = "websocket",
        request_mode = if sent_delta { "delta" } else { "full" },
        request_fingerprint = %prepared.request_fingerprint,
        "ChatGPT Codex request sent"
    );
    let measured_body = if sent_delta {
        &prepared.websocket_body
    } else {
        &prepared.full_body
    };
    log_request_metrics(
        "codex_stream",
        &prompt_sections,
        &messages,
        options.tools.as_deref(),
        options.system_prompt.is_some(),
        if sent_delta {
            "websocket_delta"
        } else {
            "websocket_full"
        },
        options
            .session_id
            .as_deref()
            .is_some_and(|session_id| !session_id.is_empty()),
        serde_json::to_vec(measured_body).map_or(0, |value| value.len()),
    );

    let (tx, rx) = create_streaming_channels();
    let tx_err = tx.clone();

    let mut processor = SseStreamProcessor::new(tx).with_transform_context(
        client.provider_id(),
        client.config().api_format,
        client.config().model.clone(),
    );
    let parser = OpenAIParser::new();
    let ws_idle_timeout =
        StreamTransportPolicy::resolve(client.provider_id(), client.config().api_format)
            .idle_timeout
            .max(Duration::from_secs(30));

    tokio::spawn(async move {
        let mut retried_full = !sent_delta;
        let mut api_retries = 0_u32;
        let mut saw_provider_output = false;
        let mut completed = false;

        loop {
            let next = tokio::select! {
                _ = tx_err.closed() => break,
                next = tokio::time::timeout(
                    ws_idle_timeout,
                    state
                        .connection
                        .as_mut()
                        .expect("Codex connection initialized")
                        .next(),
                ) => next,
            };
            let msg = match next {
                Ok(Some(message)) => message,
                Ok(None) => {
                    let _ = tx_err.send(StreamPart::Error {
                        error: "Codex websocket ended before response completion".to_string(),
                    });
                    break;
                }
                Err(_) => {
                    let _ = tx_err.send(StreamPart::Error {
                        error: format!(
                            "Codex websocket produced no events for {} seconds",
                            ws_idle_timeout.as_secs()
                        ),
                    });
                    break;
                }
            };

            match msg {
                Ok(Message::Text(text)) => {
                    let payload = text.to_string();
                    if let Ok(event) = serde_json::from_str::<Value>(&payload) {
                        let event_type = event.get("type").and_then(Value::as_str).unwrap_or("");
                        saw_provider_output |= event_type.starts_with("response.output_")
                            || event_type.starts_with("response.function_call_");
                    }
                    if should_retry_missing_codex_continuation(
                        attempt_policy,
                        sent_delta,
                        retried_full,
                        codex_ws_error_code(&payload).as_deref(),
                    ) {
                        retried_full = true;
                        state.continuation = None;
                        let full_payload =
                            AiClient::codex_ws_create_payload(prepared.full_body.clone());
                        let retry = state
                            .connection
                            .as_mut()
                            .expect("Codex connection initialized")
                            .send(Message::Text(full_payload.to_string()))
                            .await;
                        if let Err(error) = retry {
                            let detail = error.to_string();
                            let _ = tx_err.send(StreamPart::Error {
                                error: safe_provider_event_error(
                                    "Codex websocket full-context retry failed",
                                    None,
                                    Some("server_error"),
                                    Some(&detail),
                                ),
                            });
                            break;
                        }
                        continue;
                    }
                    match process_codex_ws_payload(&payload, &parser, &mut processor, &tx_err).await
                    {
                        CodexPayloadState::Continue => {}
                        CodexPayloadState::Complete {
                            response_id,
                            assistant_fingerprint,
                        } => {
                            completed = true;
                            state.touch_activity();
                            state.continuation = response_id.map(|response_id| CodexContinuation {
                                response_id,
                                request_fingerprint: prepared.request_fingerprint.clone(),
                                message_fingerprints: prepared.message_fingerprints.clone(),
                                assistant_fingerprint,
                                volatile_context_fingerprint: prepared
                                    .volatile_context_fingerprint
                                    .clone(),
                            });
                            break;
                        }
                        CodexPayloadState::Error { error, retryable } => {
                            if should_retry_codex_api_event(
                                attempt_policy,
                                retryable,
                                saw_provider_output,
                                api_retries,
                            ) {
                                api_retries += 1;
                                state.continuation = None;
                                tokio::time::sleep(Duration::from_secs(1 << (api_retries - 1)))
                                    .await;
                                let retry_payload =
                                    AiClient::codex_ws_create_payload(prepared.full_body.clone());
                                if state
                                    .connection
                                    .as_mut()
                                    .expect("Codex connection initialized")
                                    .send(Message::Text(retry_payload.to_string()))
                                    .await
                                    .is_ok()
                                {
                                    continue;
                                }
                            }
                            let _ = tx_err.send(StreamPart::Error { error });
                            break;
                        }
                    }
                }
                Ok(Message::Binary(bytes)) => {
                    let payload = String::from_utf8_lossy(&bytes);
                    if let Ok(event) = serde_json::from_str::<Value>(payload.as_ref()) {
                        let event_type = event.get("type").and_then(Value::as_str).unwrap_or("");
                        saw_provider_output |= event_type.starts_with("response.output_")
                            || event_type.starts_with("response.function_call_");
                    }
                    match process_codex_ws_payload(
                        payload.as_ref(),
                        &parser,
                        &mut processor,
                        &tx_err,
                    )
                    .await
                    {
                        CodexPayloadState::Continue => {}
                        CodexPayloadState::Complete {
                            response_id,
                            assistant_fingerprint,
                        } => {
                            completed = true;
                            state.touch_activity();
                            state.continuation = response_id.map(|response_id| CodexContinuation {
                                response_id,
                                request_fingerprint: prepared.request_fingerprint.clone(),
                                message_fingerprints: prepared.message_fingerprints.clone(),
                                assistant_fingerprint,
                                volatile_context_fingerprint: prepared
                                    .volatile_context_fingerprint
                                    .clone(),
                            });
                            break;
                        }
                        CodexPayloadState::Error { error, retryable } => {
                            if should_retry_codex_api_event(
                                attempt_policy,
                                retryable,
                                saw_provider_output,
                                api_retries,
                            ) {
                                api_retries += 1;
                                state.continuation = None;
                                tokio::time::sleep(Duration::from_secs(1 << (api_retries - 1)))
                                    .await;
                                let retry_payload =
                                    AiClient::codex_ws_create_payload(prepared.full_body.clone());
                                if state
                                    .connection
                                    .as_mut()
                                    .expect("Codex connection initialized")
                                    .send(Message::Text(retry_payload.to_string()))
                                    .await
                                    .is_ok()
                                {
                                    continue;
                                }
                            }
                            let _ = tx_err.send(StreamPart::Error { error });
                            break;
                        }
                    }
                }
                Ok(Message::Close(frame)) => {
                    let (code, reason) = frame
                        .as_ref()
                        .map(|f| (f.code.to_string(), f.reason.to_string()))
                        .unzip();
                    let _ = tx_err.send(StreamPart::Error {
                        error: safe_provider_event_error(
                            "Codex websocket closed before completion",
                            code.as_deref(),
                            Some("server_error"),
                            reason.as_deref(),
                        ),
                    });
                    break;
                }
                Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {}
                Ok(Message::Frame(_)) => {}
                Err(e) => {
                    let detail = e.to_string();
                    let _ = tx_err.send(StreamPart::Error {
                        error: safe_provider_event_error(
                            "Codex websocket stream error",
                            None,
                            Some("server_error"),
                            Some(&detail),
                        ),
                    });
                    break;
                }
            }
        }

        if !completed {
            state.reset();
        }
        processor.finish().await;
    });

    Ok(rx)
}

async fn connect_codex_websocket(
    client: &AiClient,
    ws_url: &Url,
    options: &CallOptions,
) -> Result<CodexWebSocket> {
    let mut request = client
        .build_websocket_request(
            ws_url.as_str(),
            &[
                ("OpenAI-Beta", "responses_websockets=2026-02-06"),
                ("originator", "mitsuro"),
            ],
        )
        .map_err(|error| {
            anyhow::Error::msg(safe_provider_event_error(
                "ChatGPT Codex websocket request build failed",
                None,
                Some("invalid_request_error"),
                Some(&error.to_string()),
            ))
        })?;
    if let Some(session_id) = &options.session_id {
        match session_id.parse::<tokio_tungstenite::tungstenite::http::HeaderValue>() {
            Ok(value) => {
                request.headers_mut().insert("session_id", value);
            }
            Err(_) => {
                warn!(
                    session_id_bytes = session_id.len(),
                    error_category = "invalid_header_value",
                    "Invalid Codex session_id header"
                );
            }
        }
    }

    info!("Connecting ChatGPT Codex websocket");
    let (connection, response) = connect_async(request).await.map_err(|error| {
        anyhow::Error::msg(safe_provider_event_error(
            "ChatGPT Codex websocket connection failed",
            None,
            Some("server_error"),
            Some(&error.to_string()),
        ))
    })?;
    log_codex_quota_headers(response.headers());
    Ok(connection)
}

fn log_codex_quota_snapshot(
    primary_pct: Option<f64>,
    secondary_pct: Option<f64>,
    primary_reset: Option<u64>,
    secondary_reset: Option<u64>,
    source: &'static str,
) {
    if primary_pct.is_some() || secondary_pct.is_some() {
        let max_pct = primary_pct.unwrap_or(0.0).max(secondary_pct.unwrap_or(0.0));
        if max_pct >= 85.0 {
            warn!(
                source,
                primary_used_percent = primary_pct,
                secondary_used_percent = secondary_pct,
                primary_reset_secs = primary_reset,
                secondary_reset_secs = secondary_reset,
                "ChatGPT Codex quota usage is running low"
            );
        } else {
            info!(
                source,
                primary_used_percent = primary_pct,
                secondary_used_percent = secondary_pct,
                primary_reset_secs = primary_reset,
                secondary_reset_secs = secondary_reset,
                "ChatGPT Codex quota telemetry"
            );
        }
    }
}

fn log_codex_quota_headers(headers: &tokio_tungstenite::tungstenite::http::HeaderMap) {
    let parse_f64 = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<f64>().ok())
    };
    let parse_u64 = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
    };
    log_codex_quota_snapshot(
        parse_f64("x-codex-primary-used-percent"),
        parse_f64("x-codex-secondary-used-percent"),
        parse_u64("x-codex-primary-reset-after-seconds"),
        parse_u64("x-codex-secondary-reset-after-seconds"),
        "ws_handshake",
    );
}

fn log_codex_http_quota_headers(headers: &reqwest::header::HeaderMap) {
    let parse_f64 = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<f64>().ok())
    };
    let parse_u64 = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
    };
    log_codex_quota_snapshot(
        parse_f64("x-codex-primary-used-percent"),
        parse_f64("x-codex-secondary-used-percent"),
        parse_u64("x-codex-primary-reset-after-seconds"),
        parse_u64("x-codex-secondary-reset-after-seconds"),
        "http_fallback",
    );
}

fn extract_codex_ws_rate_limits(
    json: &Value,
) -> Option<(Option<f64>, Option<f64>, Option<u64>, Option<u64>)> {
    let limits = json
        .get("rate_limits")
        .or_else(|| json.pointer("/response/rate_limits"))
        .or_else(|| json.pointer("/response/usage/rate_limits"))?;

    let read_pct = |obj: &Value| {
        obj.get("used_percent")
            .or_else(|| obj.get("usedPercent"))
            .and_then(Value::as_f64)
    };
    let read_reset = |obj: &Value| {
        obj.get("reset_after_seconds")
            .or_else(|| obj.get("resets_in_seconds"))
            .or_else(|| obj.get("resetsInSeconds"))
            .and_then(Value::as_u64)
    };

    let primary = limits.get("primary");
    let secondary = limits.get("secondary");
    let primary_pct = primary.and_then(read_pct).or_else(|| read_pct(limits));
    let secondary_pct = secondary.and_then(read_pct);
    let primary_reset = primary.and_then(read_reset).or_else(|| read_reset(limits));
    let secondary_reset = secondary.and_then(read_reset);

    if primary_pct.is_some() || secondary_pct.is_some() {
        Some((primary_pct, secondary_pct, primary_reset, secondary_reset))
    } else {
        None
    }
}

fn log_codex_ws_rate_limits(json: &Value) {
    if let Some((primary_pct, secondary_pct, primary_reset, secondary_reset)) =
        extract_codex_ws_rate_limits(json)
    {
        log_codex_quota_snapshot(
            primary_pct,
            secondary_pct,
            primary_reset,
            secondary_reset,
            "ws_event",
        );
    }
}

async fn call_streaming_chatgpt_codex_http(
    client: &AiClient,
    body: Value,
    call_start: Instant,
) -> Result<mpsc::UnboundedReceiver<StreamPart>> {
    let request = client
        .build_request(&client.config().api_url())
        .header("OpenAI-Beta", "responses=experimental");

    info!("Falling back to ChatGPT Codex HTTP streaming");
    let response = request.json(&body).send().await?;
    log_codex_http_quota_headers(response.headers());
    let response = ensure_success_stream_response(
        response,
        call_start,
        "ChatGPT Codex HTTP response",
        "ChatGPT Codex HTTP fallback error",
    )
    .await?;

    Ok(start_sse_stream(
        response,
        OpenAIParser::new(),
        "Codex HTTP",
        client.provider_id(),
        client.config().api_format,
        &client.config().model,
    ))
}

fn resolve_codex_ws_url(api_url: &str) -> Result<Url> {
    let mut url = Url::parse(api_url).map_err(|_| {
        anyhow::Error::msg(safe_provider_event_error(
            "Invalid Codex API URL",
            None,
            Some("invalid_request_error"),
            Some(api_url),
        ))
    })?;

    url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
        .map_err(|_| {
            anyhow::Error::msg(safe_provider_event_error(
                "Failed to set Codex websocket scheme",
                None,
                Some("invalid_request_error"),
                Some(api_url),
            ))
        })?;

    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::{
        extract_codex_ws_rate_limits, should_retry_codex_api_event,
        should_retry_missing_codex_continuation, RemoteAttemptPolicy,
    };

    #[test]
    fn extracts_codex_ws_rate_limit_telemetry() {
        let payload = serde_json::json!({
            "type": "response.completed",
            "response": {
                "rate_limits": {
                    "primary": { "used_percent": 91.5, "reset_after_seconds": 1800 },
                    "secondary": { "used_percent": 42.0, "resets_in_seconds": 86400 }
                }
            }
        });
        assert_eq!(
            extract_codex_ws_rate_limits(&payload),
            Some((Some(91.5), Some(42.0), Some(1800), Some(86400)))
        );
    }

    #[test]
    fn governed_codex_stream_never_resends_after_remote_request() {
        assert!(!should_retry_missing_codex_continuation(
            RemoteAttemptPolicy::GovernedSingleAttempt,
            true,
            false,
            Some("previous_response_not_found"),
        ));
        assert!(!should_retry_codex_api_event(
            RemoteAttemptPolicy::GovernedSingleAttempt,
            true,
            false,
            0,
        ));

        assert!(should_retry_missing_codex_continuation(
            RemoteAttemptPolicy::ConfiguredRetries,
            true,
            false,
            Some("previous_response_not_found"),
        ));
        assert!(should_retry_codex_api_event(
            RemoteAttemptPolicy::ConfiguredRetries,
            true,
            false,
            0,
        ));
    }
}
