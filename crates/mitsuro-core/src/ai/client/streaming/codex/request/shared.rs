use serde_json::Value;

use super::super::super::super::core::AiClient;
use crate::ai::retry::safe_provider_event_error;

impl AiClient {
    pub(crate) fn codex_api_event_is_retryable(event: &Value) -> bool {
        let code = event
            .pointer("/error/code")
            .or_else(|| event.pointer("/response/error/code"))
            .and_then(Value::as_str);
        let error_type = event
            .pointer("/error/type")
            .or_else(|| event.pointer("/response/error/type"))
            .and_then(Value::as_str);

        let metadata = [code, error_type]
            .into_iter()
            .flatten()
            .map(|value| value.trim().to_ascii_lowercase())
            .collect::<Vec<_>>();

        if metadata.iter().any(|value| {
            matches!(
                value.as_str(),
                "api_error"
                    | "capacity_exceeded"
                    | "gateway_timeout"
                    | "internal_server_error"
                    | "overloaded_error"
                    | "rate_limit_error"
                    | "rate_limit_exceeded"
                    | "server_error"
                    | "service_unavailable"
                    | "too_many_requests"
            )
        }) {
            return true;
        }

        if metadata.iter().any(|value| {
            matches!(
                value.as_str(),
                "authentication_error"
                    | "bad_request"
                    | "billing_hard_limit_reached"
                    | "conflict"
                    | "content_policy_violation"
                    | "context_length_exceeded"
                    | "forbidden"
                    | "insufficient_quota"
                    | "invalid_request_error"
                    | "model_not_found"
                    | "not_found"
                    | "not_found_error"
                    | "permission_error"
                    | "quota_exceeded"
                    | "request_too_large"
                    | "unauthorized"
                    | "unprocessable_entity"
                    | "usage_limit_reached"
            )
        }) {
            return false;
        }

        // ChatGPT's Responses WebSocket occasionally returns backend-specific
        // code/type vocabulary for transient failures. Unknown metadata stays
        // fingerprint-only at the client boundary, but receives the same
        // bounded pre-output retry as recognized transient codes. Events with
        // no structured metadata remain terminal rather than being guessed at.
        !metadata.is_empty()
    }

    pub(crate) fn codex_ws_create_payload(body: Value) -> Value {
        match body {
            Value::Object(mut object) => {
                // WebSocket `response.create` mirrors the Responses body, but
                // transport-specific HTTP fields are not valid on the socket.
                object.remove("stream");
                object.remove("background");
                object.insert(
                    "type".to_string(),
                    Value::String("response.create".to_string()),
                );
                Value::Object(object)
            }
            other => serde_json::json!({
                "type": "response.create",
                "response": other
            }),
        }
    }

    pub(crate) fn codex_ws_error_message(event: &Value) -> Option<String> {
        let message = event
            .get("message")
            .and_then(|message| message.as_str())
            .or_else(|| {
                event
                    .pointer("/error/message")
                    .and_then(|message| message.as_str())
            })
            .or_else(|| {
                event
                    .pointer("/response/error/message")
                    .and_then(|message| message.as_str())
            })
            .or_else(|| {
                event
                    .pointer("/response/status_details/error/message")
                    .and_then(|message| message.as_str())
            })
            .or_else(|| event.get("error").and_then(|error| error.as_str()));
        let error_type = event
            .pointer("/error/type")
            .and_then(|value| value.as_str())
            .or_else(|| {
                event
                    .pointer("/response/error/type")
                    .and_then(|value| value.as_str())
            });
        let error_code = event
            .pointer("/error/code")
            .and_then(|value| value.as_str())
            .or_else(|| {
                event
                    .pointer("/response/error/code")
                    .and_then(|value| value.as_str())
            });

        if message.is_none() && error_type.is_none() && error_code.is_none() {
            return None;
        }

        let reset_hint = extract_codex_reset_hint(event);
        let label = codex_error_label(error_code, error_type, reset_hint.as_deref());
        Some(safe_provider_event_error(
            &label,
            error_code,
            error_type,
            message,
        ))
    }
}

/// Extract a purely numeric quota reset countdown (`resets_in_seconds` or
/// `resets_at` Unix timestamp) from a Codex error payload without reflecting
/// any untrusted provider strings.
fn extract_codex_reset_hint(event: &Value) -> Option<String> {
    let resets_in_secs = [
        event.pointer("/error/resets_in_seconds"),
        event.pointer("/resets_in_seconds"),
        event.pointer("/response/error/resets_in_seconds"),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_u64)
    .or_else(|| {
        let resets_at = [
            event.pointer("/error/resets_at"),
            event.pointer("/resets_at"),
            event.pointer("/response/error/resets_at"),
        ]
        .into_iter()
        .flatten()
        .find_map(Value::as_u64)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        resets_at.checked_sub(now)
    })?;

    if resets_in_secs == 0 {
        return None;
    }
    Some(format_reset_duration(resets_in_secs))
}

pub(crate) fn format_reset_duration(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    if hours > 0 && mins > 0 {
        format!("{hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h")
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        format!("{total_secs}s")
    }
}

fn codex_error_label(
    error_code: Option<&str>,
    error_type: Option<&str>,
    reset_hint: Option<&str>,
) -> String {
    let is_kind = |targets: &[&str]| {
        [error_code, error_type]
            .into_iter()
            .flatten()
            .any(|v| targets.iter().any(|t| v.trim().eq_ignore_ascii_case(t)))
    };

    if is_kind(&["usage_limit_reached"]) {
        return match reset_hint {
            Some(reset) => format!(
                "ChatGPT Codex usage limit reached (resets in {reset}) — wait for reset or switch models"
            ),
            None => {
                "ChatGPT Codex usage limit reached — wait for your quota reset or switch models"
                    .to_string()
            }
        };
    }
    if is_kind(&["insufficient_quota", "quota_exceeded", "billing_hard_limit_reached"]) {
        return "OpenAI/Codex usage quota exceeded — check account limits or switch models"
            .to_string();
    }
    if is_kind(&["rate_limit_exceeded", "rate_limit_error", "too_many_requests"]) {
        return match reset_hint {
            Some(reset) => format!("ChatGPT Codex rate limit reached (retry in {reset})"),
            None => "ChatGPT Codex rate limit reached — please wait a moment and retry".to_string(),
        };
    }
    "Codex websocket API error".to_string()
}

#[cfg(test)]
mod tests {
    use super::AiClient;

    #[test]
    fn websocket_error_metadata_never_reflects_provider_strings() {
        const MESSAGE_SENTINEL: &str = "WS_MESSAGE_SENTINEL_19b7";
        const CODE_SENTINEL: &str = "WS_CODE_SENTINEL_c42a";
        const TYPE_SENTINEL: &str = "WS_TYPE_SENTINEL_04de";
        let error = AiClient::codex_ws_error_message(&serde_json::json!({
            "type": "error",
            "error": {
                "message": MESSAGE_SENTINEL,
                "code": CODE_SENTINEL,
                "type": TYPE_SENTINEL
            }
        }))
        .expect("error metadata should be present");

        for sentinel in [MESSAGE_SENTINEL, CODE_SENTINEL, TYPE_SENTINEL] {
            assert!(!error.contains(sentinel));
        }
        assert!(error.contains("message_fingerprint=sha256:"));
        assert!(error.contains("code_fingerprint=sha256:"));
        assert!(error.contains("category_fingerprint=sha256:"));
    }

    #[test]
    fn websocket_payload_removes_http_transport_fields() {
        let payload = AiClient::codex_ws_create_payload(serde_json::json!({
            "model": "gpt-5.6",
            "stream": true,
            "background": false,
            "input": []
        }));

        assert_eq!(payload["type"], "response.create");
        assert!(payload.get("stream").is_none());
        assert!(payload.get("background").is_none());
    }

    #[test]
    fn websocket_server_errors_are_retryable_but_invalid_requests_are_not() {
        assert!(AiClient::codex_api_event_is_retryable(
            &serde_json::json!({"type":"error","error":{"code":"server_error"}})
        ));
        assert!(!AiClient::codex_api_event_is_retryable(
            &serde_json::json!({"type":"error","error":{"code":"invalid_request_error"}})
        ));
        assert!(AiClient::codex_api_event_is_retryable(&serde_json::json!({
            "type":"error",
            "error":{"code":"BACKEND_TRANSIENT_SENTINEL","type":"CUSTOM_FAILURE"}
        })));
        assert!(!AiClient::codex_api_event_is_retryable(
            &serde_json::json!({"type":"error","error":{"message":"unclassified"}})
        ));
    }
}
