use std::collections::HashMap;

use super::super::config::{
    AuthHeader, FastMode, ModelInfo, ProviderConfig, ProviderId, ReasoningControl, ReasoningEffort,
    ReasoningFormat,
};

pub(super) fn curated_providers() -> Vec<ProviderConfig> {
    vec![
        openrouter_provider(),
        opencode_go_provider(),
        opencode_provider(),
        zai_provider(),
        minimax_provider(),
        anthropic_provider(),
        openai_provider(),
        grok_provider(),
        exo_provider(),
        ollama_provider(),
        lm_studio_provider(),
        llama_cpp_provider(),
        vllm_provider(),
        openai_compatible_provider(),
    ]
}

fn openrouter_provider() -> ProviderConfig {
    ProviderConfig {
        id: ProviderId::OpenRouter,
        name: "OpenRouter".to_string(),
        description: "Live catalog of routed models".to_string(),
        base_url: "https://openrouter.ai/api/v1/messages".to_string(),
        auth_header: AuthHeader::Bearer,
        models: vec![
            ModelInfo::new(
                "anthropic/claude-opus-5.5",
                "Claude Opus 5.5",
                1_000_000,
                128_000,
            )
            .with_vision()
            .with_anthropic_thinking()
            .with_reasoning_levels(
                &[
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::Medium,
            )
            .with_mandatory_reasoning()
            .with_reasoning_control(ReasoningControl::AnthropicAdaptive)
            .with_fast_mode(FastMode::Priority),
            ModelInfo::new(
                "anthropic/claude-fable-5.2",
                "Claude Fable 5.2",
                1_000_000,
                128_000,
            )
            .with_vision()
            .with_anthropic_thinking()
            .with_reasoning_levels(
                &[
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::High,
            )
            .with_mandatory_reasoning()
            .with_reasoning_control(ReasoningControl::AnthropicAdaptive)
            .with_fast_mode(FastMode::Priority),
            ModelInfo::new(
                "anthropic/claude-sonnet-5.5",
                "Claude Sonnet 5.5",
                1_000_000,
                128_000,
            )
            .with_vision()
            .with_anthropic_thinking()
            .with_reasoning_levels(
                &[
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::Medium,
            )
            .with_reasoning_control(ReasoningControl::AnthropicAdaptive)
            .with_fast_mode(FastMode::Priority),
            ModelInfo::new(
                "anthropic/claude-haiku-5.5",
                "Claude Haiku 5.5",
                1_000_000,
                128_000,
            )
            .with_vision()
            .with_anthropic_thinking()
            .with_reasoning_levels(
                &[
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::Medium,
            )
            .with_reasoning_control(ReasoningControl::AnthropicAdaptive)
            .with_fast_mode(FastMode::Priority),
            ModelInfo::new("openai/gpt-6.2-sol", "GPT-6.2 Sol", 1_050_000, 128_000)
                .with_vision()
                .with_reasoning(ReasoningFormat::Anthropic)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_mandatory_reasoning()
                .with_reasoning_control(ReasoningControl::OpenAiEffort)
                .with_fast_mode(FastMode::Priority),
        ],
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: None,
        custom_headers: HashMap::new(),
    }
}

fn opencode_go_provider() -> ProviderConfig {
    use crate::ai::models::ApiFormat;

    let mut custom_headers = HashMap::new();
    custom_headers.insert("x-opencode-client".to_string(), "mitsuro".to_string());

    ProviderConfig {
        id: ProviderId::OpenCodeGo,
        name: "OpenCode Go".to_string(),
        description: "Flat-rate OpenCode Go subscription (live discovery)".to_string(),
        base_url: "https://opencode.ai/inference/go/openai/v1/chat/completions".to_string(),
        auth_header: AuthHeader::Bearer,
        models: vec![
            ModelInfo::new("glm-5.3", "GLM 5.3", 1_000_000, 131_072)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("glm-5.3-flash", "GLM 5.3 Flash", 200_000, 131_072)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("deepseek-v4-pro", "DeepSeek V4 Pro", 1_000_000, 128_000)
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::None,
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new(
                "deepseek-v4.1-flash",
                "DeepSeek V4.1 Flash",
                1_000_000,
                128_000,
            )
            .with_api_format(ApiFormat::OpenAI)
            .with_reasoning(ReasoningFormat::OpenAI)
            .with_reasoning_levels(
                &[ReasoningEffort::None, ReasoningEffort::High],
                ReasoningEffort::High,
            )
            .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("kimi-k3.1-pro", "Kimi K3.1 Pro", 1_000_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::None,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("kimi-k3", "Kimi K3", 262_144, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("qwen4-max", "Qwen 4 Max", 1_000_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::None,
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("qwen3.8-max", "Qwen 3.8 Max", 1_000_000, 65_536)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("minimax-m3", "MiniMax M3", 1_000_000, 131_072)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("mimo-v2.5-pro", "MiMo V2.5 Pro", 262_144, 65_536)
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
        ],
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: Some("OpenCode Go subscription ($10/mo+)".to_string()),
        custom_headers,
    }
}

fn opencode_provider() -> ProviderConfig {
    use crate::ai::models::ApiFormat;

    let mut custom_headers = HashMap::new();
    custom_headers.insert("x-opencode-client".to_string(), "mitsuro".to_string());

    ProviderConfig {
        id: ProviderId::OpenCode,
        name: "OpenCode Console".to_string(),
        description: "Unified frontier & open-weight models via OpenCode Console".to_string(),
        base_url: "https://opencode.ai/inference/openai/v1/chat/completions".to_string(),
        auth_header: AuthHeader::Bearer,
        models: vec![
            ModelInfo::new("claude-opus-5-5", "Claude Opus 5.5", 1_000_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::Anthropic)
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_mandatory_reasoning()
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive),
            ModelInfo::new("claude-sonnet-5-5", "Claude Sonnet 5.5", 1_000_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::Anthropic)
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive),
            ModelInfo::new("claude-haiku-5-5", "Claude Haiku 5.5", 1_000_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::Anthropic)
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive),
            ModelInfo::new("gpt-6.1-sol", "GPT-6.1 Sol", 1_050_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::OpenAIResponses)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::None,
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("gpt-5.6-luna", "GPT-5.6 Luna", 1_050_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::OpenAIResponses)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::None,
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                    ],
                    ReasoningEffort::Low,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("gemini-3.8-flash", "Gemini 3.8 Flash", 1_000_000, 65_536)
                .with_vision()
                .with_api_format(ApiFormat::Google),
            ModelInfo::new("deepseek-v4-pro", "DeepSeek V4 Pro", 1_000_000, 128_000)
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::None,
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("glm-5.3", "GLM 5.3", 1_000_000, 131_072)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("kimi-k3", "Kimi K3", 262_144, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("qwen4-max", "Qwen 4 Max", 1_000_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::OpenAI)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::None,
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("grok-4.7", "Grok 4.7", 500_000, 128_000)
                .with_vision()
                .with_api_format(ApiFormat::OpenAIResponses)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
        ],
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: Some("OpenCode Console pay-as-you-go".to_string()),
        custom_headers,
    }
}

fn zai_provider() -> ProviderConfig {
    ProviderConfig {
        id: ProviderId::ZAi,
        name: "Z.ai".to_string(),
        description: "GLM-5.4 / 5.3 Coding Plan (live discovery)".to_string(),
        base_url: "https://api.z.ai/api/coding/paas/v4/chat/completions".to_string(),
        auth_header: AuthHeader::Bearer,
        models: vec![
            ModelInfo::new("glm-5.4", "GLM 5.4", 1_000_000, 128_000)
                .with_vision()
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::High,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::Max,
                )
                .with_mandatory_reasoning()
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("glm-5.3", "GLM 5.3", 1_000_000, 128_000)
                .with_vision()
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::High,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::Max,
                )
                .with_mandatory_reasoning()
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("glm-5.3-flash", "GLM 5.3 Flash", 200_000, 128_000)
                .with_vision()
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("glm-5.2", "GLM 5.2", 1_000_000, 128_000)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::None,
                        ReasoningEffort::High,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::Max,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort),
            ModelInfo::new("glm-5-turbo", "GLM 5 Turbo", 200_000, 128_000)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("glm-4.7", "GLM 4.7", 200_000, 128_000)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::Boolean),
        ],
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: None,
        custom_headers: HashMap::new(),
    }
}

fn minimax_provider() -> ProviderConfig {
    ProviderConfig {
        id: ProviderId::MiniMax,
        name: "MiniMax".to_string(),
        description: "M3.1 Flash + M3 coding models".to_string(),
        base_url: "https://api.minimax.io/anthropic/v1/messages".to_string(),
        auth_header: AuthHeader::XApiKey,
        models: vec![
            ModelInfo::new(
                "MiniMax-M3.1-Flash",
                "MiniMax M3.1 Flash",
                1_000_000,
                131_072,
            )
            .with_vision()
            .with_anthropic_thinking()
            .with_reasoning_levels(
                &[
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::Max,
            )
            .with_mandatory_reasoning()
            .with_reasoning_control(ReasoningControl::AnthropicAdaptive)
            .with_fast_mode(FastMode::Priority),
            ModelInfo::new("MiniMax-M3", "MiniMax M3", 1_000_000, 131_072)
                .with_vision()
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[ReasoningEffort::None, ReasoningEffort::High],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive)
                .with_fast_mode(FastMode::Priority),
            ModelInfo::new("MiniMax-M2.7", "MiniMax M2.7", 204_800, 131_072)
                .with_anthropic_thinking()
                .with_reasoning_levels(&[ReasoningEffort::High], ReasoningEffort::High)
                .with_mandatory_reasoning()
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new(
                "MiniMax-M2.7-highspeed",
                "MiniMax M2.7 Highspeed",
                204_800,
                131_072,
            )
            .with_anthropic_thinking()
            .with_reasoning_levels(&[ReasoningEffort::High], ReasoningEffort::High)
            .with_mandatory_reasoning()
            .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new("MiniMax-M2.5", "MiniMax M2.5", 204_800, 131_072)
                .with_anthropic_thinking()
                .with_reasoning_levels(&[ReasoningEffort::High], ReasoningEffort::High)
                .with_mandatory_reasoning()
                .with_reasoning_control(ReasoningControl::Boolean),
            ModelInfo::new(
                "MiniMax-M2.5-highspeed",
                "MiniMax M2.5 Highspeed",
                204_800,
                131_072,
            )
            .with_anthropic_thinking()
            .with_reasoning_levels(&[ReasoningEffort::High], ReasoningEffort::High)
            .with_mandatory_reasoning()
            .with_reasoning_control(ReasoningControl::Boolean),
        ],
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: None,
        custom_headers: HashMap::new(),
    }
}

fn anthropic_provider() -> ProviderConfig {
    ProviderConfig {
        id: ProviderId::Anthropic,
        name: "Anthropic".to_string(),
        description: "Claude 5.5 + Fable 5.2 (OAuth or API key)".to_string(),
        base_url: "https://api.anthropic.com/v1/messages".to_string(),
        auth_header: AuthHeader::Bearer,
        models: vec![
            ModelInfo::new("claude-opus-5-5", "Claude Opus 5.5", 1_000_000, 128_000)
                .with_vision()
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_mandatory_reasoning()
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive)
                .with_fast_mode(FastMode::AnthropicFast),
            ModelInfo::new("claude-fable-5-2", "Claude Fable 5.2", 1_000_000, 128_000)
                .with_vision()
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::High,
                )
                .with_mandatory_reasoning()
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive),
            ModelInfo::new("claude-sonnet-5-5", "Claude Sonnet 5.5", 1_000_000, 128_000)
                .with_vision()
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive),
            ModelInfo::new("claude-haiku-5-5", "Claude Haiku 5.5", 1_000_000, 128_000)
                .with_vision()
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive),
            ModelInfo::new("claude-opus-4-8", "Claude Opus 4.8", 1_000_000, 128_000)
                .with_vision()
                .with_anthropic_thinking()
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                        ReasoningEffort::Max,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::AnthropicAdaptive)
                .with_fast_mode(FastMode::AnthropicFast),
            ModelInfo::new(
                "claude-haiku-4-5-20251001",
                "Claude Haiku 4.5",
                200_000,
                64_000,
            )
            .with_vision()
            .with_anthropic_thinking()
            .with_reasoning_control(ReasoningControl::AnthropicBudget),
        ],
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: None,
        custom_headers: HashMap::new(),
    }
}

fn grok_provider() -> ProviderConfig {
    let mut custom_headers = HashMap::new();
    custom_headers.insert(
        "x-grok-client-version".to_string(),
        grok_auth::DEFAULT_CLIENT_VERSION.to_string(),
    );
    custom_headers.insert(
        "x-grok-client-identifier".to_string(),
        "mitsuro".to_string(),
    );
    custom_headers.insert("X-XAI-Token-Auth".to_string(), "xai-grok-cli".to_string());

    ProviderConfig {
        id: ProviderId::Grok,
        name: "Grok".to_string(),
        description: "Grok 4.7 + Grok Build via X subscription auth".to_string(),
        base_url: "https://cli-chat-proxy.grok.com/v1/responses".to_string(),
        auth_header: AuthHeader::Bearer,
        models: vec![
            // Public xAI Grok 4.7 flagship: low/medium/high/xhigh graded effort.
            ModelInfo::new("grok-4.7", "Grok 4.7", 500_000, 128_000)
                .with_vision()
                .with_api_format(crate::ai::models::ApiFormat::OpenAIResponses)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort)
                .with_mandatory_reasoning(),
            ModelInfo::new("grok-build", "Grok Build", 512_000, 32_768)
                .with_vision()
                .with_api_format(crate::ai::models::ApiFormat::OpenAIResponses)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_control(ReasoningControl::OutputOnly),
            ModelInfo::new("grok-composer-2.5-fast", "Composer 2.5", 200_000, 32_768)
                .with_vision()
                .with_api_format(crate::ai::models::ApiFormat::OpenAIResponses)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_control(ReasoningControl::OutputOnly),
            ModelInfo::new("grok-4.6", "Grok 4.6", 500_000, 32_768)
                .with_vision()
                .with_api_format(crate::ai::models::ApiFormat::OpenAIResponses)
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                    ],
                    ReasoningEffort::High,
                )
                .with_reasoning_control(ReasoningControl::OpenAiEffort)
                .with_mandatory_reasoning(),
        ],
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: Some("Uses your X/Grok subscription session".to_string()),
        custom_headers,
    }
}

fn openai_provider() -> ProviderConfig {
    ProviderConfig {
        id: ProviderId::OpenAI,
        name: "OpenAI".to_string(),
        description: "GPT-6.2 + GPT-5 + Codex (OAuth or API key)".to_string(),
        base_url: "https://api.openai.com/v1/chat/completions".to_string(),
        auth_header: AuthHeader::Bearer,
        models: vec![
            // The offline fallback follows the public API contract. Signed-in
            // ChatGPT/Codex discovery is identity-scoped and replaces these
            // rows with the account's exact subscription metadata.
            openai_model(
                "gpt-6.2-sol",
                "GPT-6.2 Sol",
                1_050_000,
                &[
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::Medium,
                true,
                true,
            ),
            openai_model(
                "gpt-6.2-astra",
                "GPT-6.2 Astra",
                1_050_000,
                &[
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::High,
                true,
                true,
            ),
            openai_model(
                "gpt-6.1-terra",
                "GPT-6.1 Terra",
                1_050_000,
                &[
                    ReasoningEffort::None,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::Medium,
                false,
                true,
            ),
            openai_model(
                "gpt-6-luna",
                "GPT-6 Luna",
                1_050_000,
                &[
                    ReasoningEffort::None,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                ReasoningEffort::Low,
                false,
                true,
            ),
            openai_model(
                "gpt-5.6-sol",
                "GPT-5.6 Sol",
                1_050_000,
                &[
                    ReasoningEffort::None,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                    ReasoningEffort::Max,
                ],
                ReasoningEffort::Medium,
                false,
                true,
            ),
            openai_model(
                "gpt-5.5",
                "GPT-5.5",
                1_050_000,
                &[
                    ReasoningEffort::None,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                ReasoningEffort::Medium,
                false,
                true,
            ),
            openai_model(
                "gpt-5.4",
                "GPT-5.4",
                1_050_000,
                &[
                    ReasoningEffort::None,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                ReasoningEffort::None,
                false,
                true,
            ),
            openai_model(
                "gpt-5.4-mini",
                "GPT-5.4 Mini",
                400_000,
                &[
                    ReasoningEffort::None,
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                ReasoningEffort::None,
                false,
                true,
            ),
            ModelInfo::new("chat-latest", "Chat Latest", 400_000, 128_000).with_vision(),
            ModelInfo::new("gpt-5.3-codex", "GPT-5.3 Codex", 400_000, 128_000)
                .with_vision()
                .with_reasoning(ReasoningFormat::OpenAI)
                .with_reasoning_levels(
                    &[
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::XHigh,
                    ],
                    ReasoningEffort::Medium,
                )
                .with_mandatory_reasoning(),
            ModelInfo::new(
                "gpt-5.3-codex-spark",
                "GPT-5.3 Codex Spark",
                128_000,
                32_000,
            )
            .with_vision()
            .with_reasoning(ReasoningFormat::OpenAI)
            .with_reasoning_levels(
                &[
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                    ReasoningEffort::XHigh,
                ],
                ReasoningEffort::High,
            )
            .with_mandatory_reasoning(),
        ],
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: None,
        custom_headers: HashMap::new(),
    }
}

fn openai_model(
    id: &str,
    display_name: &str,
    context_window: usize,
    levels: &[ReasoningEffort],
    default: ReasoningEffort,
    mandatory: bool,
    supports_fast: bool,
) -> ModelInfo {
    let mut model = ModelInfo::new(id, display_name, context_window, 128_000)
        .with_vision()
        .with_api_format(crate::ai::models::ApiFormat::OpenAIResponses)
        .with_reasoning(ReasoningFormat::OpenAI)
        .with_reasoning_levels(levels, default)
        .with_reasoning_control(ReasoningControl::OpenAiEffort);
    if mandatory {
        model = model.with_mandatory_reasoning();
    }
    if supports_fast {
        model = model.with_fast_mode(FastMode::Priority);
    }
    model
}

fn local_provider(
    id: ProviderId,
    name: &str,
    description: &str,
    default_root: &str,
) -> ProviderConfig {
    ProviderConfig {
        id,
        name: name.to_string(),
        description: description.to_string(),
        base_url: format!("{default_root}/v1/chat/completions"),
        auth_header: AuthHeader::Bearer,
        models: Vec::new(),
        supports_tools: true,
        dynamic_models: true,
        pricing_hint: Some("Local".to_string()),
        custom_headers: HashMap::new(),
    }
}

fn exo_provider() -> ProviderConfig {
    local_provider(
        ProviderId::Exo,
        "Exo",
        "Distributed local AI clusters across Apple Silicon & Linux (port 52415)",
        "http://127.0.0.1:52415",
    )
}

fn ollama_provider() -> ProviderConfig {
    local_provider(
        ProviderId::Ollama,
        "Ollama",
        "Local model runtime with native context & tool discovery (port 11434)",
        "http://127.0.0.1:11434",
    )
}

fn lm_studio_provider() -> ProviderConfig {
    local_provider(
        ProviderId::LmStudio,
        "LM Studio",
        "Local MLX & GGUF desktop/CLI server with live context metadata (port 1234)",
        "http://127.0.0.1:1234",
    )
}

fn llama_cpp_provider() -> ProviderConfig {
    local_provider(
        ProviderId::LlamaCpp,
        "llama.cpp",
        "Bare-metal llama-server with /props context & vision detection (port 8080)",
        "http://127.0.0.1:8080",
    )
}

fn vllm_provider() -> ProviderConfig {
    local_provider(
        ProviderId::Vllm,
        "vLLM",
        "High-throughput multi-GPU OpenAI-compatible inference server (port 8000)",
        "http://127.0.0.1:8000",
    )
}

fn openai_compatible_provider() -> ProviderConfig {
    local_provider(
        ProviderId::OpenAiCompatible,
        "OpenAI-Compatible",
        "Custom local/LAN endpoint (MLX-LM, SGLang, LiteLLM, TabbyAPI, etc.)",
        "http://127.0.0.1:8080",
    )
}
