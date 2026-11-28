use mitsuro_core::ai::providers::ProviderId;

pub fn parse_provider(s: &str) -> Option<ProviderId> {
    ProviderId::parse_key(s)
}

pub fn provider_display_name(provider_id: ProviderId) -> &'static str {
    match provider_id {
        ProviderId::MiniMax => "MiniMax",
        ProviderId::OpenRouter => "OpenRouter",
        ProviderId::OpenCodeGo => "OpenCode Go",
        ProviderId::OpenCode => "OpenCode Console",
        ProviderId::ZAi => "Z.ai",
        ProviderId::Anthropic => "Anthropic",
        ProviderId::OpenAI => "OpenAI",
        ProviderId::Grok => "xAI",
        ProviderId::Exo => "Exo",
        ProviderId::Ollama => "Ollama",
        ProviderId::LmStudio => "LM Studio",
        ProviderId::LlamaCpp => "llama.cpp",
        ProviderId::Vllm => "vLLM",
        ProviderId::OpenAiCompatible => "OpenAI-Compatible",
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_provider, provider_display_name};
    use mitsuro_core::ai::providers::ProviderId;

    #[test]
    fn parse_provider_accepts_xai_aliases() {
        assert_eq!(parse_provider("grok"), Some(ProviderId::Grok));
        assert_eq!(parse_provider("xai"), Some(ProviderId::Grok));
        assert_eq!(parse_provider("x_ai"), Some(ProviderId::Grok));
    }

    #[test]
    fn provider_display_name_uses_product_casing() {
        assert_eq!(provider_display_name(ProviderId::MiniMax), "MiniMax");
        assert_eq!(provider_display_name(ProviderId::OpenCodeGo), "OpenCode Go");
        assert_eq!(
            provider_display_name(ProviderId::OpenCode),
            "OpenCode Console"
        );
        assert_eq!(provider_display_name(ProviderId::OpenAI), "OpenAI");
        assert_eq!(provider_display_name(ProviderId::Grok), "xAI");
        assert_eq!(provider_display_name(ProviderId::Exo), "Exo");
        assert_eq!(provider_display_name(ProviderId::Ollama), "Ollama");
        assert_eq!(provider_display_name(ProviderId::LmStudio), "LM Studio");
        assert_eq!(provider_display_name(ProviderId::LlamaCpp), "llama.cpp");
        assert_eq!(provider_display_name(ProviderId::Vllm), "vLLM");
        assert_eq!(
            provider_display_name(ProviderId::OpenAiCompatible),
            "OpenAI-Compatible"
        );
    }

    #[test]
    fn parse_provider_accepts_local_aliases() {
        assert_eq!(parse_provider("exo"), Some(ProviderId::Exo));
        assert_eq!(parse_provider("ollama"), Some(ProviderId::Ollama));
        assert_eq!(parse_provider("lm_studio"), Some(ProviderId::LmStudio));
        assert_eq!(parse_provider("lmstudio"), Some(ProviderId::LmStudio));
        assert_eq!(parse_provider("llama_cpp"), Some(ProviderId::LlamaCpp));
        assert_eq!(parse_provider("llama.cpp"), Some(ProviderId::LlamaCpp));
        assert_eq!(parse_provider("vllm"), Some(ProviderId::Vllm));
        assert_eq!(
            parse_provider("openai_compatible"),
            Some(ProviderId::OpenAiCompatible)
        );
        assert_eq!(
            parse_provider("openai-compat"),
            Some(ProviderId::OpenAiCompatible)
        );
        assert_eq!(parse_provider("opencode-go"), Some(ProviderId::OpenCodeGo));
        assert_eq!(
            parse_provider("opencode_console"),
            Some(ProviderId::OpenCode)
        );
    }
}
