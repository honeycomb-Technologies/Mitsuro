//! Provider-specific transformations and parameters
//!
//! Handles model-specific and provider-specific API parameters, message
//! transformations, and compatibility layers.

mod messages;
mod params;
mod sanitize;

pub(crate) use messages::apply_request_body_transform_with_options;
pub use messages::{apply_request_body_transform, transform_message_for_provider};
pub use params::{
    build_provider_params, chat_template_args_for_model, supports_reasoning_effort,
    temperature_for_model, top_k_for_model, top_p_for_model, wrap_provider_options,
    ProviderOptions, ProviderSpecificParams,
};
pub use sanitize::apply_stream_part_transform;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::models::ApiFormat;
    use crate::ai::providers::ProviderId;
    use crate::ai::streaming::StreamPart;
    use crate::ai::types::AiToolCall;
    use serde_json::{json, Value};

    #[test]
    fn test_temperature_for_model() {
        assert_eq!(
            temperature_for_model(ProviderId::OpenRouter, "qwen-coder"),
            Some(0.55)
        );
        assert_eq!(
            temperature_for_model(ProviderId::Anthropic, "claude-sonnet-4"),
            None
        );
        assert_eq!(
            temperature_for_model(ProviderId::OpenRouter, "gemini-3-pro"),
            Some(1.0)
        );
        assert_eq!(temperature_for_model(ProviderId::ZAi, "GLM-5"), Some(1.0));
        assert_eq!(
            temperature_for_model(ProviderId::MiniMax, "minimax-m2.5"),
            Some(1.0)
        );
    }

    #[test]
    fn test_top_p_for_model() {
        assert_eq!(
            top_p_for_model(ProviderId::OpenRouter, "qwen-coder"),
            Some(1.0)
        );
        assert_eq!(
            top_p_for_model(ProviderId::MiniMax, "minimax-m2.5"),
            Some(0.95)
        );
        assert_eq!(
            top_p_for_model(ProviderId::OpenRouter, "gemini-3-pro"),
            Some(0.95)
        );
        assert_eq!(
            top_p_for_model(ProviderId::Anthropic, "claude-sonnet-4"),
            None
        );
    }

    #[test]
    fn test_top_k_for_model() {
        assert_eq!(top_k_for_model(ProviderId::MiniMax, "minimax-m2.5"), None);
        assert_eq!(top_k_for_model(ProviderId::MiniMax, "minimax-m2"), None);
        assert_eq!(
            top_k_for_model(ProviderId::OpenRouter, "gemini-3-pro"),
            Some(64)
        );
        assert_eq!(
            top_k_for_model(ProviderId::Anthropic, "claude-sonnet-4"),
            None
        );
    }

    #[test]
    fn test_supports_reasoning_effort() {
        assert!(!supports_reasoning_effort("deepseek-r1"));
        assert!(!supports_reasoning_effort("GLM-5"));
        assert!(!supports_reasoning_effort("minimax-m2.5"));
        assert!(!supports_reasoning_effort("mistral-large"));
        assert!(supports_reasoning_effort("gpt-5"));
        assert!(supports_reasoning_effort("claude-sonnet-4"));
    }

    #[test]
    fn test_chat_template_args_for_model() {
        let args = chat_template_args_for_model(ProviderId::ZAi, "GLM-5", true);
        assert!(args.is_some());
        let binding = args.unwrap();
        let obj = binding.as_object().unwrap();
        assert_eq!(obj.get("enableThinking").unwrap().as_bool(), Some(true));

        let args = chat_template_args_for_model(ProviderId::ZAi, "GLM-5", false);
        assert!(args.is_none());

        let args = chat_template_args_for_model(ProviderId::MiniMax, "minimax-m2.5", true);
        assert!(args.is_none());

        let args = chat_template_args_for_model(ProviderId::Anthropic, "claude-sonnet-4", true);
        assert!(args.is_none());
    }

    #[test]
    fn request_transform_sets_parallel_tool_calls_for_responses() {
        let body = json!({
            "model": "gpt-5.3-codex",
            "tools": [{"name": "read"}]
        });

        let transformed = apply_request_body_transform(
            body,
            ProviderId::OpenAI,
            ApiFormat::OpenAIResponses,
            "gpt-5.3-codex",
        );

        assert_eq!(transformed["parallel_tool_calls"], Value::Bool(true));
    }

    #[test]
    fn request_transform_converts_responses_input_tool_messages() {
        let body = json!({
            "model": "grok-build",
            "input": [{
                "role": "tool",
                "tool_call_id": "call_123",
                "content": "segment data"
            }]
        });

        let transformed = apply_request_body_transform(
            body,
            ProviderId::Grok,
            ApiFormat::OpenAIResponses,
            "grok-build",
        );

        assert_eq!(transformed["input"][0]["type"], "function_call_output");
        assert_eq!(transformed["input"][0]["call_id"], "call_123");
    }

    #[test]
    fn request_transform_sets_parallel_tool_calls_for_grok_responses() {
        let body = json!({
            "model": "grok-build",
            "tools": [{"name": "read"}]
        });

        let transformed = apply_request_body_transform(
            body,
            ProviderId::Grok,
            ApiFormat::OpenAIResponses,
            "grok-build",
        );

        assert_eq!(transformed["parallel_tool_calls"], Value::Bool(true));
    }

    #[test]
    fn request_transform_sanitizes_message_tool_ids() {
        let body = json!({
            "messages": [{
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "toolCallId": "call_1:weird"
                }]
            }]
        });

        let transformed = apply_request_body_transform(
            body,
            ProviderId::MiniMax,
            ApiFormat::Anthropic,
            "minimax-m2.5",
        );

        assert_eq!(
            transformed["messages"][0]["content"][0]["toolCallId"],
            Value::String("call1weir".to_string())
        );
    }

    #[test]
    fn request_transform_sets_coding_sampling_defaults_for_local_openai_providers() {
        let body = json!({
            "model": "mlx-community/Qwen3.5-9B-4bit",
            "messages": [{"role": "user", "content": "write pong"}]
        });

        let transformed = apply_request_body_transform(
            body,
            ProviderId::Exo,
            ApiFormat::OpenAI,
            "mlx-community/Qwen3.5-9B-4bit",
        );

        assert_eq!(transformed["presence_penalty"], json!(0.0));
        assert_eq!(transformed["temperature"], json!(0.6));
    }

    #[test]
    fn request_transform_preserves_explicit_local_sampling_overrides_and_skips_cloud() {
        let local_override = apply_request_body_transform(
            json!({
                "model": "mlx-community/Qwen3.5-9B-4bit",
                "presence_penalty": 0.2,
                "temperature": 0.25,
                "messages": [{"role": "user", "content": "hi"}]
            }),
            ProviderId::Exo,
            ApiFormat::OpenAI,
            "mlx-community/Qwen3.5-9B-4bit",
        );
        assert_eq!(local_override["presence_penalty"], json!(0.2));
        assert_eq!(local_override["temperature"], json!(0.25));

        let cloud = apply_request_body_transform(
            json!({
                "model": "gpt-4.1",
                "messages": [{"role": "user", "content": "hi"}]
            }),
            ProviderId::OpenAI,
            ApiFormat::OpenAI,
            "gpt-4.1",
        );
        assert!(cloud.get("presence_penalty").is_none());
        assert!(cloud.get("temperature").is_none());

        let reasoning_proxy = apply_request_body_transform(
            json!({
                "model": "openai/o3-mini",
                "messages": [{"role": "user", "content": "hi"}]
            }),
            ProviderId::OpenAiCompatible,
            ApiFormat::OpenAI,
            "openai/o3-mini",
        );
        assert!(reasoning_proxy.get("presence_penalty").is_none());
        assert!(reasoning_proxy.get("temperature").is_none());
    }

    #[test]
    fn stream_part_transform_sanitizes_tool_ids() {
        let part = StreamPart::ToolCallComplete {
            tool_call: AiToolCall {
                id: "call_1:weird".to_string(),
                name: "read".to_string(),
                arguments: json!({}),
            },
        };

        let transformed = apply_stream_part_transform(
            part,
            ProviderId::MiniMax,
            ApiFormat::Anthropic,
            "minimax-m2.5",
        );

        match transformed {
            StreamPart::ToolCallComplete { tool_call } => {
                assert_eq!(tool_call.id, "call1weir");
            }
            other => panic!("unexpected part: {other:?}"),
        }
    }

    #[test]
    fn request_transform_with_options_emits_exo_enable_thinking_only_for_explicit_boolean_or_recovery(
    ) {
        use crate::ai::client::CallOptions;
        use crate::ai::providers::{ReasoningControl, ReasoningEffort};
        use crate::ai::types::ThinkingConfig;

        let base = json!({
            "model": "mlx-community/Qwen3.5-9B-4bit",
            "messages": [{"role": "user", "content": "hi"}]
        });

        let unspecified = apply_request_body_transform_with_options(
            base.clone(),
            ProviderId::Exo,
            ApiFormat::OpenAI,
            "mlx-community/Qwen3.5-9B-4bit",
            &CallOptions {
                reasoning_control: Some(ReasoningControl::Boolean),
                ..Default::default()
            },
        );
        assert!(unspecified.get("enable_thinking").is_none());

        let explicit_on = apply_request_body_transform_with_options(
            base.clone(),
            ProviderId::Exo,
            ApiFormat::OpenAI,
            "mlx-community/Qwen3.5-9B-4bit",
            &CallOptions {
                reasoning_control: Some(ReasoningControl::Boolean),
                thinking: Some(ThinkingConfig::default()),
                reasoning_effort: Some(ReasoningEffort::High),
                ..Default::default()
            },
        );
        assert_eq!(explicit_on["enable_thinking"], Value::Bool(true));

        let explicit_off = apply_request_body_transform_with_options(
            base.clone(),
            ProviderId::Exo,
            ApiFormat::OpenAI,
            "mlx-community/Qwen3.5-9B-4bit",
            &CallOptions {
                reasoning_control: Some(ReasoningControl::Boolean),
                reasoning_effort: Some(ReasoningEffort::None),
                ..Default::default()
            },
        );
        assert_eq!(explicit_off["enable_thinking"], Value::Bool(false));

        let output_only = apply_request_body_transform_with_options(
            base,
            ProviderId::Exo,
            ApiFormat::OpenAI,
            "mlx-community/Qwen3.5-9B-4bit",
            &CallOptions {
                reasoning_control: Some(ReasoningControl::OutputOnly),
                thinking: Some(ThinkingConfig::default()),
                ..Default::default()
            },
        );
        assert!(output_only.get("enable_thinking").is_none());
    }
}
