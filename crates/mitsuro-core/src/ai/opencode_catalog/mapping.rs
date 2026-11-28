use crate::ai::models::{ApiFormat, ModelMetadata};
use crate::ai::providers::{
    get_provider, ProviderId, ReasoningControl, ReasoningEffort, ReasoningFormat,
};

use super::types::OpenCodeModel;

const ADAPTIVE_LEVELS: &[ReasoningEffort] = &[
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
    ReasoningEffort::XHigh,
    ReasoningEffort::Max,
];

const OPTIONAL_OPENAI_LEVELS: &[ReasoningEffort] = &[
    ReasoningEffort::None,
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
    ReasoningEffort::XHigh,
];

const GRADED_OPEN_WEIGHT_LEVELS: &[ReasoningEffort] = &[
    ReasoningEffort::None,
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
];

const BOOLEAN_LEVELS: &[ReasoningEffort] = &[ReasoningEffort::None, ReasoningEffort::High];

/// Strip redundant `opencode/` or `opencode-go/` provider prefixes if a proxy includes them.
pub(super) fn normalize_wire_id(raw_id: &str) -> String {
    let trimmed = raw_id.trim();
    trimmed
        .strip_prefix("opencode-go/")
        .or_else(|| trimmed.strip_prefix("opencode_go/"))
        .or_else(|| trimmed.strip_prefix("opencode/"))
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

/// Filter out non-conversational / unusable models returned by `/models`.
pub(super) fn is_useful_model(id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }

    const EXCLUDED: &[&str] = &[
        "embedding",
        "rerank",
        "moderation",
        "whisper",
        "tts",
        "speech",
        "transcribe",
        "dall-e",
        "imagen",
        "flux",
        "cogview",
        "cogvideo",
        "realtime",
        "systemone",
    ];
    !EXCLUDED.iter().any(|marker| lower.contains(marker))
}

/// Detect the wire API format for an OpenCode model slug when the catalog does
/// not advertise `supported_endpoints`.
pub fn detect_opencode_api_format(model_id: &str) -> ApiFormat {
    let normalized = normalize_wire_id(model_id).to_ascii_lowercase();
    let tail = normalized.rsplit('/').next().unwrap_or(&normalized);

    if normalized.starts_with("anthropic/") || tail.starts_with("claude") {
        return ApiFormat::Anthropic;
    }

    if normalized.starts_with("google/") || tail.starts_with("gemini") {
        return ApiFormat::Google;
    }

    if normalized.starts_with("xai/")
        || normalized.starts_with("x-ai/")
        || tail.starts_with("grok")
        || tail.contains("codex")
        || is_openai_o_series(tail)
        || gpt_major_version(tail).is_some_and(|major| major >= 5)
    {
        return ApiFormat::OpenAIResponses;
    }

    ApiFormat::OpenAI
}

fn format_from_supported_endpoints(endpoints: &[String], model_id: &str) -> ApiFormat {
    if endpoints.is_empty() {
        return detect_opencode_api_format(model_id);
    }

    let has_chat = endpoints.iter().any(|ep| ep.contains("/chat/completions"));
    let has_responses = endpoints.iter().any(|ep| ep.contains("/responses"));
    let has_messages = endpoints.iter().any(|ep| ep.contains("/messages"));
    let has_google = endpoints.iter().any(|ep| {
        ep.contains("generateContent") || ep.contains("/google/") || ep.contains("/v1beta/models")
    });

    let preferred = detect_opencode_api_format(model_id);
    match preferred {
        ApiFormat::Anthropic if has_messages => return ApiFormat::Anthropic,
        ApiFormat::OpenAIResponses if has_responses => return ApiFormat::OpenAIResponses,
        ApiFormat::Google if has_google => return ApiFormat::Google,
        ApiFormat::OpenAI if has_chat => return ApiFormat::OpenAI,
        _ => {}
    }

    if has_chat {
        ApiFormat::OpenAI
    } else if has_responses {
        ApiFormat::OpenAIResponses
    } else if has_messages {
        ApiFormat::Anthropic
    } else if has_google {
        ApiFormat::Google
    } else {
        preferred
    }
}

pub(super) fn parse_model(provider: ProviderId, raw: OpenCodeModel) -> Option<ModelMetadata> {
    let id = normalize_wire_id(&raw.id);
    if !is_useful_model(&id) {
        return None;
    }

    if raw.requires_approved_access == Some(true)
        && matches!(
            raw.access_status
                .as_deref()
                .map(str::trim)
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("rejected" | "revoked")
        )
    {
        return None;
    }

    let curated = find_curated_model(provider, &id);
    let api_format = if !raw.supported_endpoints.is_empty() {
        format_from_supported_endpoints(&raw.supported_endpoints, &id)
    } else if let Some(curated_format) = curated.as_ref().and_then(|item| item.api_format) {
        curated_format
    } else {
        detect_opencode_api_format(&id)
    };

    let display_name = non_empty(raw.display_name)
        .or_else(|| non_empty(raw.name))
        .filter(|name| !name.eq_ignore_ascii_case(&id))
        .or_else(|| curated.as_ref().map(|item| item.display_name.clone()))
        .unwrap_or_else(|| humanize_model_id(&id));

    let context_window = raw
        .context_length
        .or(raw.context_window)
        .or_else(|| raw.limit.as_ref().and_then(|limit| limit.context))
        .filter(|&tokens| tokens > 0)
        .or_else(|| curated.as_ref().map(|item| item.context_window))
        .unwrap_or_else(|| default_context_window(&id));

    let max_output = raw
        .max_completion_tokens
        .or(raw.max_output_tokens)
        .or_else(|| raw.limit.as_ref().and_then(|limit| limit.output))
        .filter(|&tokens| tokens > 0)
        .or_else(|| curated.as_ref().map(|item| item.max_output))
        .unwrap_or_else(|| default_max_output(&id));

    let advertised_vision = raw
        .input_modalities
        .iter()
        .chain(
            raw.modalities
                .iter()
                .flat_map(|modalities| modalities.input.iter()),
        )
        .any(|modality| modality.eq_ignore_ascii_case("image"));
    let supports_vision = advertised_vision
        || curated.as_ref().is_some_and(|item| item.supports_vision)
        || family_supports_vision(&id);

    let supports_tools = raw
        .tool_call
        .or_else(|| curated.as_ref().map(|item| item.supports_tools))
        .unwrap_or(true);

    let mut metadata = ModelMetadata::new(&id, &display_name, provider)
        .with_context(context_window, max_output)
        .with_transport(api_format);
    metadata.supports_tools = supports_tools;
    metadata.supports_vision = supports_vision;
    metadata.sub_provider = infer_sub_provider(&id, raw.owned_by.as_deref());
    metadata.is_free =
        id.to_ascii_lowercase().ends_with("-free") || id.to_ascii_lowercase().ends_with(":free");

    if let Some(pricing) = raw.pricing {
        metadata.input_price = pricing.input.map(normalize_price_per_million);
        metadata.output_price = pricing.output.map(normalize_price_per_million);
    }

    if let Some(curated) = curated {
        metadata.reasoning_format = curated.reasoning;
        metadata.supports_thinking = curated.reasoning.is_some();
        metadata.supported_reasoning_levels = curated.supported_reasoning_levels;
        metadata.default_reasoning_level = curated.default_reasoning_level;
        metadata.reasoning_is_mandatory = curated.reasoning_is_mandatory;
        metadata.reasoning_control = curated.reasoning_control;
        metadata.fast_mode = curated.fast_mode;
    } else if raw.reasoning != Some(false) {
        apply_family_reasoning_defaults(&mut metadata, api_format, raw.reasoning == Some(true));
    }

    Some(metadata)
}

fn find_curated_model(provider: ProviderId, id: &str) -> Option<crate::ai::providers::ModelInfo> {
    let primary = get_provider(provider).and_then(|cfg| {
        cfg.models
            .iter()
            .find(|candidate| candidate.id.eq_ignore_ascii_case(id))
            .cloned()
    });
    if primary.is_some() {
        return primary;
    }
    let sibling = match provider {
        ProviderId::OpenCodeGo => ProviderId::OpenCode,
        ProviderId::OpenCode => ProviderId::OpenCodeGo,
        _ => return None,
    };
    get_provider(sibling).and_then(|cfg| {
        cfg.models
            .iter()
            .find(|candidate| candidate.id.eq_ignore_ascii_case(id))
            .cloned()
    })
}

fn apply_family_reasoning_defaults(
    metadata: &mut ModelMetadata,
    api_format: ApiFormat,
    explicitly_advertised: bool,
) {
    let lower = metadata.id.to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);

    match api_format {
        ApiFormat::Anthropic if tail.starts_with("claude") => {
            metadata.supports_thinking = true;
            metadata.reasoning_format = Some(ReasoningFormat::Anthropic);
            metadata.reasoning_control = Some(ReasoningControl::AnthropicAdaptive);
            metadata.supported_reasoning_levels = ADAPTIVE_LEVELS.to_vec();
            metadata.default_reasoning_level = Some(ReasoningEffort::Medium);
        }
        ApiFormat::OpenAIResponses => {
            metadata.supports_thinking = true;
            metadata.reasoning_format = Some(ReasoningFormat::OpenAI);
            metadata.reasoning_control = Some(ReasoningControl::OpenAiEffort);
            metadata.supported_reasoning_levels = OPTIONAL_OPENAI_LEVELS.to_vec();
            metadata.default_reasoning_level = Some(ReasoningEffort::Medium);
        }
        ApiFormat::Google => {
            // Gemini models routed over OpenCode Google v1beta currently run
            // without explicit thinking-budget wire knobs in GoogleFormat.
            metadata.supports_thinking = false;
        }
        ApiFormat::OpenAI | ApiFormat::Anthropic => {
            if tail.starts_with("deepseek")
                || tail.starts_with("glm-")
                || tail.starts_with("kimi")
                || tail.starts_with("qwen")
                || tail.starts_with("minimax")
                || tail.starts_with("mimo")
                || explicitly_advertised
            {
                let graded = tail.contains("pro")
                    || tail.contains("max")
                    || tail.starts_with("glm-5.3")
                    || tail.starts_with("glm-5.4");
                metadata.supports_thinking = true;
                metadata.reasoning_format = Some(ReasoningFormat::OpenAI);
                if graded {
                    metadata.reasoning_control = Some(ReasoningControl::OpenAiEffort);
                    metadata.supported_reasoning_levels = GRADED_OPEN_WEIGHT_LEVELS.to_vec();
                    metadata.default_reasoning_level = Some(ReasoningEffort::High);
                } else {
                    metadata.reasoning_control = Some(ReasoningControl::Boolean);
                    metadata.supported_reasoning_levels = BOOLEAN_LEVELS.to_vec();
                    metadata.default_reasoning_level = Some(ReasoningEffort::High);
                }
            }
        }
    }
}

fn default_context_window(id: &str) -> usize {
    let lower = id.to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    if tail.starts_with("claude-")
        || tail.starts_with("gemini-")
        || tail.starts_with("deepseek-v4")
        || tail.starts_with("glm-5")
        || tail.starts_with("qwen4")
        || tail.starts_with("qwen3.8")
        || tail.starts_with("minimax-m3")
        || gpt_major_version(tail).is_some_and(|major| major >= 5)
    {
        1_000_000
    } else if tail.starts_with("grok-") {
        500_000
    } else if tail.starts_with("kimi-") || tail.starts_with("mimo-") {
        262_144
    } else {
        200_000
    }
}

fn default_max_output(id: &str) -> usize {
    let lower = id.to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    if tail.starts_with("gemini-") || tail.starts_with("mimo-") {
        65_536
    } else {
        128_000
    }
}

fn family_supports_vision(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    tail.starts_with("claude-")
        || tail.starts_with("gpt-")
        || tail.starts_with("gemini-")
        || tail.starts_with("grok-")
        || tail.starts_with("kimi-")
        || tail.starts_with("glm-5.3")
        || tail.starts_with("glm-5.4")
        || tail.starts_with("qwen")
        || tail.starts_with("minimax-m3")
}

fn infer_sub_provider(id: &str, owned_by: Option<&str>) -> Option<String> {
    if let Some((prefix, _)) = id.split_once('/') {
        let trimmed = prefix.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("opencode") {
            return Some(trimmed.to_string());
        }
    }
    if let Some(owner) = owned_by.map(str::trim).filter(|owner| {
        !owner.is_empty()
            && !owner.eq_ignore_ascii_case("opencode")
            && !owner.eq_ignore_ascii_case("opencode-go")
    }) {
        return Some(owner.to_string());
    }

    let lower = id.to_ascii_lowercase();
    if lower.starts_with("claude") {
        Some("anthropic".to_string())
    } else if lower.starts_with("gpt-") || is_openai_o_series(&lower) {
        Some("openai".to_string())
    } else if lower.starts_with("gemini") {
        Some("google".to_string())
    } else if lower.starts_with("deepseek") {
        Some("deepseek".to_string())
    } else if lower.starts_with("glm") {
        Some("z-ai".to_string())
    } else if lower.starts_with("kimi") {
        Some("moonshot".to_string())
    } else if lower.starts_with("qwen") {
        Some("qwen".to_string())
    } else if lower.starts_with("minimax") {
        Some("minimax".to_string())
    } else if lower.starts_with("grok") {
        Some("xai".to_string())
    } else if lower.starts_with("mimo") {
        Some("xiaomi".to_string())
    } else {
        None
    }
}

fn normalize_price_per_million(raw: f64) -> f64 {
    if raw <= 0.0 {
        0.0
    } else if raw < 0.01 {
        // Per-token pricing (e.g. 0.0000014 USD/token -> 1.40 USD/1M tokens).
        raw * 1_000_000.0
    } else {
        raw
    }
}

fn humanize_model_id(id: &str) -> String {
    let tail = id.rsplit('/').next().unwrap_or(id);
    tail.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "gpt" => "GPT".to_string(),
            "glm" => "GLM".to_string(),
            "deepseek" => "DeepSeek".to_string(),
            "minimax" => "MiniMax".to_string(),
            "mimo" => "MiMo".to_string(),
            "qwen" => "Qwen".to_string(),
            "kimi" => "Kimi".to_string(),
            "claude" => "Claude".to_string(),
            "gemini" => "Gemini".to_string(),
            "grok" => "Grok".to_string(),
            _ => {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

fn is_openai_o_series(model_id: &str) -> bool {
    model_id
        .strip_prefix('o')
        .and_then(|suffix| suffix.chars().next())
        .is_some_and(|ch| ch.is_ascii_digit())
}

fn gpt_major_version(model_id: &str) -> Option<u32> {
    let suffix = model_id.strip_prefix("gpt-")?;
    suffix
        .split(|ch: char| !ch.is_ascii_digit())
        .find(|segment| !segment.is_empty())?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_protocol_per_model_family() {
        assert_eq!(
            detect_opencode_api_format("claude-opus-5-5"),
            ApiFormat::Anthropic
        );
        assert_eq!(
            detect_opencode_api_format("gpt-6.1-sol"),
            ApiFormat::OpenAIResponses
        );
        assert_eq!(
            detect_opencode_api_format("grok-4.7"),
            ApiFormat::OpenAIResponses
        );
        assert_eq!(
            detect_opencode_api_format("gemini-3.8-flash"),
            ApiFormat::Google
        );
        assert_eq!(
            detect_opencode_api_format("deepseek-v4-pro"),
            ApiFormat::OpenAI
        );
        assert_eq!(detect_opencode_api_format("glm-5.3"), ApiFormat::OpenAI);
        assert_eq!(detect_opencode_api_format("kimi-k3"), ApiFormat::OpenAI);
    }

    #[test]
    fn parses_live_opencode_model_with_supported_endpoints_and_pricing() {
        let parsed = parse_model(
            ProviderId::OpenCodeGo,
            OpenCodeModel {
                id: "opencode-go/deepseek-v4.1-flash".to_string(),
                owned_by: Some("opencode".to_string()),
                context_length: Some(1_048_576),
                max_completion_tokens: Some(65_536),
                input_modalities: vec!["text".to_string(), "image".to_string()],
                supported_endpoints: vec!["/v1/chat/completions".to_string()],
                pricing: Some(super::super::types::ModelPricing {
                    input: Some(0.0000014),
                    output: Some(0.0000056),
                }),
                ..Default::default()
            },
        )
        .expect("deepseek model should parse");

        assert_eq!(parsed.id, "deepseek-v4.1-flash");
        assert_eq!(parsed.display_name, "DeepSeek V4.1 Flash");
        assert_eq!(parsed.provider, ProviderId::OpenCodeGo);
        assert_eq!(parsed.api_format, ApiFormat::OpenAI);
        assert_eq!(parsed.context_window, 1_048_576);
        assert_eq!(parsed.max_output, 65_536);
        assert!(parsed.supports_vision);
        assert!(parsed.supports_tools);
        assert_eq!(parsed.sub_provider.as_deref(), Some("deepseek"));
        assert!((parsed.input_price.unwrap() - 1.4).abs() < 1e-6);
        assert!((parsed.output_price.unwrap() - 5.6).abs() < 1e-6);
    }

    #[test]
    fn supported_endpoints_override_family_default_when_single_dialect() {
        let parsed = parse_model(
            ProviderId::OpenCodeGo,
            OpenCodeModel {
                id: "minimax-m3".to_string(),
                supported_endpoints: vec!["/v1/messages".to_string()],
                ..Default::default()
            },
        )
        .expect("minimax model should parse");

        assert_eq!(parsed.api_format, ApiFormat::Anthropic);
    }

    #[test]
    fn filters_non_chat_and_revoked_models() {
        assert!(parse_model(
            ProviderId::OpenCode,
            OpenCodeModel {
                id: "text-embedding-3-large".to_string(),
                ..Default::default()
            }
        )
        .is_none());

        assert!(parse_model(
            ProviderId::OpenCode,
            OpenCodeModel {
                id: "claude-opus-5-5".to_string(),
                requires_approved_access: Some(true),
                access_status: Some("revoked".to_string()),
                ..Default::default()
            }
        )
        .is_none());
    }
}
