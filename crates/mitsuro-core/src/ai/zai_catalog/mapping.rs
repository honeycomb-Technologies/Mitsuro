use crate::ai::models::{ApiFormat, ModelMetadata};
use crate::ai::providers::{ProviderId, ReasoningControl, ReasoningEffort, ReasoningFormat};

use super::types::ZaiModel;

const GLM_GRADED_LEVELS: &[ReasoningEffort] = &[
    ReasoningEffort::Low,
    ReasoningEffort::High,
    ReasoningEffort::Max,
];
const GLM_OPTIONAL_GRADED_LEVELS: &[ReasoningEffort] = &[
    ReasoningEffort::None,
    ReasoningEffort::High,
    ReasoningEffort::Max,
];
const GLM_BOOLEAN_LEVELS: &[ReasoningEffort] = &[ReasoningEffort::None, ReasoningEffort::High];

struct CuratedCapabilities {
    display_name: &'static str,
    context_window: usize,
    max_output: usize,
    reasoning_levels: &'static [ReasoningEffort],
    default_reasoning_level: ReasoningEffort,
    reasoning_is_mandatory: bool,
    reasoning_control: ReasoningControl,
    supports_vision: bool,
}

pub(super) fn is_useful_model(id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    let normalized = lower.strip_prefix("z-ai/").unwrap_or(&lower);
    if normalized.is_empty() {
        return false;
    }

    const EXCLUDED: &[&str] = &[
        "embedding",
        "cogview",
        "cogvideo",
        "rerank",
        "moderation",
        "asr",
        "tts",
        "voice",
        "realtime",
        "charglm",
        "emohaa",
    ];
    if EXCLUDED.iter().any(|marker| normalized.contains(marker)) {
        return false;
    }

    normalized.starts_with("glm-")
}

pub(super) fn parse_model(raw: ZaiModel) -> Option<ModelMetadata> {
    let id = raw.id.trim().to_string();
    if !is_useful_model(&id) {
        return None;
    }

    let curated = curated_capabilities(&id);
    let display_name = raw
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != id)
        .map(ToOwned::to_owned)
        .or_else(|| curated.as_ref().map(|item| item.display_name.to_string()))
        .unwrap_or_else(|| humanize_glm_id(&id));

    let mut metadata = ModelMetadata::new(&id, &display_name, ProviderId::ZAi);
    metadata.api_format = ApiFormat::OpenAI;
    metadata.supports_tools = true;

    if let Some(curated) = curated {
        metadata.context_window = curated.context_window;
        metadata.max_output = curated.max_output;
        metadata.supports_thinking = true;
        metadata.reasoning_format = Some(ReasoningFormat::OpenAI);
        metadata.supported_reasoning_levels = curated.reasoning_levels.to_vec();
        metadata.default_reasoning_level = Some(curated.default_reasoning_level);
        metadata.reasoning_is_mandatory = curated.reasoning_is_mandatory;
        metadata.reasoning_control = Some(curated.reasoning_control);
        metadata.supports_vision = curated.supports_vision;
    } else if glm_major_version(&id).is_some_and(|major| major >= 5) {
        // Forward-compatible defaults for newer GLM-5+ / GLM-6+ releases discovered live.
        metadata.context_window = 1_000_000;
        metadata.max_output = 128_000;
        metadata.supports_thinking = true;
        metadata.reasoning_format = Some(ReasoningFormat::OpenAI);
        metadata.supported_reasoning_levels = GLM_GRADED_LEVELS.to_vec();
        metadata.default_reasoning_level = Some(ReasoningEffort::Max);
        metadata.reasoning_is_mandatory = false;
        metadata.reasoning_control = Some(ReasoningControl::OpenAiEffort);
        metadata.supports_vision = true;
    } else {
        metadata.context_window = 200_000;
        metadata.max_output = 128_000;
        metadata.supports_thinking = true;
        metadata.reasoning_format = Some(ReasoningFormat::OpenAI);
        metadata.supported_reasoning_levels = GLM_BOOLEAN_LEVELS.to_vec();
        metadata.default_reasoning_level = Some(ReasoningEffort::High);
        metadata.reasoning_control = Some(ReasoningControl::Boolean);
    }

    Some(metadata)
}

fn curated_capabilities(id: &str) -> Option<CuratedCapabilities> {
    match id.trim().to_ascii_lowercase().as_str() {
        "glm-5.4" => Some(CuratedCapabilities {
            display_name: "GLM 5.4",
            context_window: 1_000_000,
            max_output: 128_000,
            reasoning_levels: GLM_GRADED_LEVELS,
            default_reasoning_level: ReasoningEffort::Max,
            reasoning_is_mandatory: true,
            reasoning_control: ReasoningControl::OpenAiEffort,
            supports_vision: true,
        }),
        "glm-5.3" => Some(CuratedCapabilities {
            display_name: "GLM 5.3",
            context_window: 1_000_000,
            max_output: 128_000,
            reasoning_levels: GLM_GRADED_LEVELS,
            default_reasoning_level: ReasoningEffort::Max,
            reasoning_is_mandatory: true,
            reasoning_control: ReasoningControl::OpenAiEffort,
            supports_vision: true,
        }),
        "glm-5.3-flash" => Some(CuratedCapabilities {
            display_name: "GLM 5.3 Flash",
            context_window: 200_000,
            max_output: 128_000,
            reasoning_levels: GLM_BOOLEAN_LEVELS,
            default_reasoning_level: ReasoningEffort::High,
            reasoning_is_mandatory: false,
            reasoning_control: ReasoningControl::Boolean,
            supports_vision: true,
        }),
        "glm-5.2" => Some(CuratedCapabilities {
            display_name: "GLM 5.2",
            context_window: 1_000_000,
            max_output: 128_000,
            reasoning_levels: GLM_OPTIONAL_GRADED_LEVELS,
            default_reasoning_level: ReasoningEffort::Max,
            reasoning_is_mandatory: false,
            reasoning_control: ReasoningControl::OpenAiEffort,
            supports_vision: false,
        }),
        "glm-5-turbo" => Some(CuratedCapabilities {
            display_name: "GLM 5 Turbo",
            context_window: 200_000,
            max_output: 128_000,
            reasoning_levels: GLM_BOOLEAN_LEVELS,
            default_reasoning_level: ReasoningEffort::High,
            reasoning_is_mandatory: false,
            reasoning_control: ReasoningControl::Boolean,
            supports_vision: false,
        }),
        "glm-4.7" => Some(CuratedCapabilities {
            display_name: "GLM 4.7",
            context_window: 200_000,
            max_output: 128_000,
            reasoning_levels: GLM_BOOLEAN_LEVELS,
            default_reasoning_level: ReasoningEffort::High,
            reasoning_is_mandatory: false,
            reasoning_control: ReasoningControl::Boolean,
            supports_vision: false,
        }),
        _ => None,
    }
}

fn glm_major_version(id: &str) -> Option<u32> {
    let lower = id.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("glm-")?;
    rest.split(|ch: char| !ch.is_ascii_digit())
        .find(|seg| !seg.is_empty())
        .and_then(|seg| seg.parse().ok())
}

fn humanize_glm_id(id: &str) -> String {
    id.split('-')
        .map(|part| {
            if part.eq_ignore_ascii_case("glm") {
                "GLM".to_string()
            } else {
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

#[cfg(test)]
mod tests {
    use super::{is_useful_model, parse_model};
    use crate::ai::providers::{ReasoningControl, ReasoningEffort};
    use crate::ai::zai_catalog::types::ZaiModel;

    #[test]
    fn filters_non_chat_zai_models() {
        assert!(is_useful_model("glm-5.4"));
        assert!(is_useful_model("glm-5.3-flash"));
        assert!(is_useful_model("glm-6.0"));
        assert!(!is_useful_model("embedding-3"));
        assert!(!is_useful_model("cogview-4"));
        assert!(!is_useful_model("cogvideox-3"));
        assert!(!is_useful_model("glm-realtime"));
    }

    #[test]
    fn enriches_glm_5_4_and_future_glm_releases() {
        let glm_54 = parse_model(ZaiModel {
            id: "glm-5.4".to_string(),
            name: None,
        })
        .expect("glm-5.4 parses");
        assert_eq!(glm_54.display_name, "GLM 5.4");
        assert_eq!(glm_54.context_window, 1_000_000);
        assert!(glm_54.supports_vision);
        assert!(glm_54.reasoning_is_mandatory);
        assert_eq!(
            glm_54.reasoning_control,
            Some(ReasoningControl::OpenAiEffort)
        );
        assert_eq!(glm_54.default_reasoning_level, Some(ReasoningEffort::Max));

        let future = parse_model(ZaiModel {
            id: "glm-6.0-pro".to_string(),
            name: None,
        })
        .expect("future glm-6.0-pro parses");
        assert_eq!(future.display_name, "GLM 6.0 Pro");
        assert_eq!(future.context_window, 1_000_000);
        assert!(future.supports_thinking);
    }
}
