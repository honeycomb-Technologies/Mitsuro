use crate::ai::providers::{
    builtin_providers, get_provider, AuthHeader, FastMode, ProviderId, ReasoningControl,
    ReasoningEffort,
};

#[test]
fn test_builtin_providers() {
    let providers = builtin_providers();
    assert_eq!(providers.len(), 14);
    assert!(providers.iter().any(|p| p.id == ProviderId::MiniMax));
    assert!(providers.iter().any(|p| p.id == ProviderId::OpenRouter));
    assert!(providers.iter().any(|p| p.id == ProviderId::OpenCodeGo));
    assert!(providers.iter().any(|p| p.id == ProviderId::OpenCode));
    assert!(providers.iter().any(|p| p.id == ProviderId::Anthropic));
    assert!(providers.iter().any(|p| p.id == ProviderId::OpenAI));
    assert!(providers.iter().any(|p| p.id == ProviderId::Grok));
    assert!(providers.iter().any(|p| p.id == ProviderId::ZAi));
    assert!(providers.iter().any(|p| p.id == ProviderId::Exo));
    assert!(providers.iter().any(|p| p.id == ProviderId::Ollama));
    assert!(providers.iter().any(|p| p.id == ProviderId::LmStudio));
    assert!(providers.iter().any(|p| p.id == ProviderId::LlamaCpp));
    assert!(providers.iter().any(|p| p.id == ProviderId::Vllm));
    assert!(providers
        .iter()
        .any(|p| p.id == ProviderId::OpenAiCompatible));
    assert!(
        providers.iter().all(|p| p.dynamic_models),
        "all 14 providers support live runtime model discovery"
    );
}

#[test]
fn test_local_provider_configs() {
    let expected = [
        (ProviderId::Exo, "http://127.0.0.1:52415"),
        (ProviderId::Ollama, "http://127.0.0.1:11434"),
        (ProviderId::LmStudio, "http://127.0.0.1:1234"),
        (ProviderId::LlamaCpp, "http://127.0.0.1:8080"),
        (ProviderId::Vllm, "http://127.0.0.1:8000"),
        (ProviderId::OpenAiCompatible, "http://127.0.0.1:8080"),
    ];
    for (id, default_root) in expected {
        assert!(id.is_local());
        assert_eq!(id.default_base_url(), Some(default_root));
        let cfg = get_provider(id).expect("local provider registered");
        assert!(cfg.dynamic_models);
        assert!(cfg.supports_tools);
        assert_eq!(cfg.auth_header, AuthHeader::Bearer);
        assert_eq!(cfg.base_url, format!("{default_root}/v1/chat/completions"));
    }
}

#[test]
fn test_get_provider() {
    let minimax = get_provider(ProviderId::MiniMax).unwrap();
    assert_eq!(minimax.name, "MiniMax");
    assert!(!minimax.models.is_empty());
}

#[test]
fn test_minimax_config() {
    let provider = get_provider(ProviderId::MiniMax).unwrap();
    assert_eq!(
        provider.base_url,
        "https://api.minimax.io/anthropic/v1/messages"
    );
    assert_eq!(provider.auth_header, AuthHeader::XApiKey);
    assert_eq!(provider.default_model(), "MiniMax-M3.1-Flash");
    let m31 = provider.models.first().expect("M3.1 Flash fallback");
    assert_eq!(
        m31.reasoning_control,
        Some(ReasoningControl::AnthropicAdaptive)
    );
    assert_eq!(m31.default_reasoning_level, Some(ReasoningEffort::Max));
    assert_eq!(m31.fast_mode, Some(FastMode::Priority));
    assert!(m31.reasoning_is_mandatory);

    let m3 = provider
        .models
        .iter()
        .find(|model| model.id == "MiniMax-M3")
        .expect("M3 fallback");
    assert_eq!(
        m3.reasoning_control,
        Some(ReasoningControl::AnthropicAdaptive)
    );
    assert!(!m3.reasoning_is_mandatory);
}

#[test]
fn test_openrouter_config() {
    let provider = get_provider(ProviderId::OpenRouter).unwrap();
    assert_eq!(provider.base_url, "https://openrouter.ai/api/v1/messages");
    assert_eq!(provider.auth_header, AuthHeader::Bearer);
    assert!(provider.dynamic_models);
    let fable = provider
        .models
        .iter()
        .find(|model| model.id == "anthropic/claude-fable-5.2")
        .expect("OpenRouter Fable 5.2 fallback");
    assert_eq!(fable.context_window, 1_000_000);
    assert!(fable.reasoning_is_mandatory);
    assert_eq!(fable.fast_mode, Some(FastMode::Priority));

    let sonnet = provider
        .models
        .iter()
        .find(|model| model.id == "anthropic/claude-sonnet-5.5")
        .expect("OpenRouter Sonnet 5.5 fallback");
    assert_eq!(sonnet.context_window, 1_000_000);
    assert_eq!(sonnet.max_output, 128_000);
    assert_eq!(
        sonnet.default_reasoning_level,
        Some(ReasoningEffort::Medium)
    );
}

#[test]
fn test_anthropic_fallback_matches_current_public_models() {
    let provider = get_provider(ProviderId::Anthropic).unwrap();
    assert_eq!(provider.default_model(), "claude-opus-5-5");

    let opus = provider
        .models
        .iter()
        .find(|model| model.id == "claude-opus-5-5")
        .expect("Claude Opus 5.5 fallback");
    assert_eq!(opus.context_window, 1_000_000);
    assert_eq!(opus.max_output, 128_000);
    assert_eq!(opus.default_reasoning_level, Some(ReasoningEffort::Medium));
    assert_eq!(opus.fast_mode, Some(FastMode::AnthropicFast));

    let fable = provider
        .models
        .iter()
        .find(|model| model.id == "claude-fable-5-2")
        .expect("Claude Fable 5.2 fallback");
    assert_eq!(fable.context_window, 1_000_000);
    assert_eq!(fable.max_output, 128_000);
    assert!(fable.reasoning_is_mandatory);
    assert_eq!(
        fable.reasoning_control,
        Some(ReasoningControl::AnthropicAdaptive)
    );

    let sonnet = provider
        .models
        .iter()
        .find(|model| model.id == "claude-sonnet-5-5")
        .expect("Claude Sonnet 5.5 fallback");
    assert_eq!(sonnet.context_window, 1_000_000);
    assert_eq!(sonnet.max_output, 128_000);

    let haiku = provider
        .models
        .iter()
        .find(|model| model.id == "claude-haiku-5-5")
        .expect("Claude Haiku 5.5 fallback");
    assert_eq!(haiku.context_window, 1_000_000);
    assert_eq!(haiku.max_output, 128_000);
    assert_eq!(
        haiku.reasoning_control,
        Some(ReasoningControl::AnthropicAdaptive)
    );
}

#[test]
fn test_openai_config_uses_curated_models() {
    let provider = get_provider(ProviderId::OpenAI).unwrap();
    let ids: Vec<_> = provider
        .models
        .iter()
        .map(|model| model.id.as_str())
        .collect();

    assert_eq!(provider.default_model(), "gpt-6.2-sol");
    assert_eq!(
        ids,
        vec![
            "gpt-6.2-sol",
            "gpt-6.2-astra",
            "gpt-6.1-terra",
            "gpt-6-luna",
            "gpt-5.6-sol",
            "gpt-5.5",
            "gpt-5.4",
            "gpt-5.4-mini",
            "chat-latest",
            "gpt-5.3-codex",
            "gpt-5.3-codex-spark"
        ]
    );
    let sol = provider
        .models
        .iter()
        .find(|model| model.id == "gpt-6.2-sol")
        .expect("GPT-6.2 Sol fallback");
    assert_eq!(sol.context_window, 1_050_000);
    assert_eq!(sol.default_reasoning_level, Some(ReasoningEffort::Medium));
    assert!(sol.reasoning_is_mandatory);
    assert!(!sol
        .supported_reasoning_levels
        .contains(&ReasoningEffort::None));
    assert!(sol
        .supported_reasoning_levels
        .contains(&ReasoningEffort::Max));

    let terra = provider
        .models
        .iter()
        .find(|model| model.id == "gpt-6.1-terra")
        .expect("GPT-6.1 Terra fallback");
    assert!(!terra.reasoning_is_mandatory);
    assert!(terra
        .supported_reasoning_levels
        .contains(&ReasoningEffort::None));

    let chat_latest = provider
        .models
        .iter()
        .find(|model| model.id == "chat-latest")
        .expect("Chat Latest fallback");
    assert!(chat_latest.reasoning.is_none());
}

#[test]
fn test_grok_config() {
    let provider = get_provider(ProviderId::Grok).unwrap();
    assert_eq!(provider.name, "Grok");
    assert_eq!(
        provider.base_url,
        "https://cli-chat-proxy.grok.com/v1/responses"
    );
    assert_eq!(provider.auth_header, AuthHeader::Bearer);
    assert_eq!(provider.default_model(), "grok-4.7");
    assert!(provider.has_model("grok-4.7"));
    assert!(provider.has_model("grok-4.6"));
    assert!(provider.has_model("grok-composer-2.5-fast"));
    assert!(provider
        .models
        .iter()
        .all(|model| model.reasoning.is_some()));
    assert!(
        provider
            .models
            .iter()
            .all(|model| !model.id.starts_with("grok-4.5") && !model.id.starts_with("grok-4-5")),
        "Grok 4.5 is retired from the curated catalog"
    );

    let grok_47 = provider
        .models
        .iter()
        .find(|model| model.id == "grok-4.7")
        .expect("grok-4.7");
    assert_eq!(
        grok_47.reasoning_control,
        Some(ReasoningControl::OpenAiEffort)
    );
    assert_eq!(
        grok_47.supported_reasoning_levels,
        vec![
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
        ]
    );
    assert!(grok_47.reasoning_is_mandatory);
    assert_eq!(grok_47.context_window, 500_000);
    assert_eq!(grok_47.max_output, 128_000);

    let build = provider
        .models
        .iter()
        .find(|model| model.id == "grok-build")
        .expect("grok-build");
    assert_eq!(build.reasoning_control, Some(ReasoningControl::OutputOnly));

    assert!(provider.supports_tools);
    assert!(provider.dynamic_models);
    assert!(provider
        .custom_headers
        .contains_key("x-grok-client-version"));
    assert_eq!(
        provider
            .custom_headers
            .get("X-XAI-Token-Auth")
            .map(String::as_str),
        Some("xai-grok-cli")
    );
}

#[test]
fn test_model_validation() {
    let minimax = get_provider(ProviderId::MiniMax).unwrap();
    assert!(minimax.has_model("MiniMax-M3.1-Flash"));
    assert!(minimax.has_model("MiniMax-Future"));

    let openrouter = get_provider(ProviderId::OpenRouter).unwrap();
    assert!(openrouter.has_model("anthropic/claude-opus-5.5"));
    assert!(openrouter.has_model("openai/gpt-6.2-sol"));
}

#[test]
fn test_zai_coding_plan_uses_openai_compatible_transport() {
    let provider = get_provider(ProviderId::ZAi).unwrap();
    assert_eq!(
        provider.base_url,
        "https://api.z.ai/api/coding/paas/v4/chat/completions"
    );
    assert_eq!(provider.auth_header, AuthHeader::Bearer);
    assert!(provider.dynamic_models);
    assert_eq!(provider.default_model(), "glm-5.4");
    assert_eq!(
        provider.models[0].reasoning_control,
        Some(ReasoningControl::OpenAiEffort)
    );
    assert!(provider.models[0].supports_vision);
    assert!(provider.models[0].reasoning_is_mandatory);
}

#[test]
fn test_openai_config() {
    let provider = get_provider(ProviderId::OpenAI).unwrap();
    assert_eq!(provider.name, "OpenAI");
    assert_eq!(
        provider.base_url,
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(provider.auth_header, AuthHeader::Bearer);
    assert!(provider.supports_tools);
    assert!(provider.dynamic_models);
    assert!(!provider.models.is_empty());
}

#[test]
fn test_opencode_go_and_console_configs() {
    let go = get_provider(ProviderId::OpenCodeGo).unwrap();
    assert_eq!(go.name, "OpenCode Go");
    assert_eq!(
        go.base_url,
        "https://opencode.ai/inference/go/openai/v1/chat/completions"
    );
    assert_eq!(go.auth_header, AuthHeader::Bearer);
    assert!(go.dynamic_models);
    assert!(go.supports_tools);
    assert_eq!(go.default_model(), "glm-5.3");
    assert!(!go.models.is_empty());

    let console = get_provider(ProviderId::OpenCode).unwrap();
    assert_eq!(console.name, "OpenCode Console");
    assert_eq!(
        console.base_url,
        "https://opencode.ai/inference/openai/v1/chat/completions"
    );
    assert_eq!(console.auth_header, AuthHeader::Bearer);
    assert!(console.dynamic_models);
    assert!(console.supports_tools);
    assert_eq!(console.default_model(), "claude-opus-5-5");
    assert!(!console.models.is_empty());
}
