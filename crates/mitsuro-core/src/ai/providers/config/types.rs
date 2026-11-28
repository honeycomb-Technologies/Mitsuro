use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

use crate::ai::models::ApiFormat;

/// ChatGPT backend API for OAuth users (Responses API).
/// This endpoint is required for tokens obtained via ChatGPT OAuth flow.
/// Note: ChatGPT's Codex API does NOT use /v1/ prefix unlike the standard OpenAI API.
pub const CHATGPT_RESPONSES_API: &str = "https://chatgpt.com/backend-api/codex/responses";

/// Standard OpenAI API for API key users (Chat Completions).
/// This endpoint is used when authenticating with an API key.
pub const OPENAI_CHAT_API: &str = "https://api.openai.com/v1/chat/completions";
/// Standard OpenAI Responses API for API key users.
pub const OPENAI_RESPONSES_API: &str = "https://api.openai.com/v1/responses";

/// Unique identifier for each supported provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    #[default]
    MiniMax,
    OpenRouter,
    /// OpenCode Go flat-rate subscription gateway (`https://opencode.ai/inference/go`).
    OpenCodeGo,
    /// OpenCode Console pay-as-you-go managed inference (`https://opencode.ai/inference`).
    OpenCode,
    ZAi,
    Anthropic,
    OpenAI,
    Grok,
    /// Exo distributed local cluster (default http://127.0.0.1:52415).
    Exo,
    /// Ollama local runtime (default http://127.0.0.1:11434).
    Ollama,
    /// LM Studio local server / CLI daemon (default http://127.0.0.1:1234).
    LmStudio,
    /// llama.cpp `llama-server` (default http://127.0.0.1:8080).
    LlamaCpp,
    /// vLLM OpenAI-compatible GPU server (default http://127.0.0.1:8000).
    Vllm,
    /// Generic OpenAI-compatible local/self-hosted server (MLX-LM, SGLang, LiteLLM, etc.).
    OpenAiCompatible,
}

impl ProviderId {
    /// Get all available provider IDs.
    /// Order: Cloud providers first, followed by local & self-hosted providers.
    pub fn all() -> &'static [ProviderId] {
        &[
            ProviderId::MiniMax,
            ProviderId::Anthropic,
            ProviderId::OpenAI,
            ProviderId::Grok,
            ProviderId::ZAi,
            ProviderId::OpenRouter,
            ProviderId::OpenCodeGo,
            ProviderId::OpenCode,
            ProviderId::Exo,
            ProviderId::Ollama,
            ProviderId::LmStudio,
            ProviderId::LlamaCpp,
            ProviderId::Vllm,
            ProviderId::OpenAiCompatible,
        ]
    }

    /// Parse a canonical storage key or common user alias into a `ProviderId`.
    pub fn parse_key(raw: &str) -> Option<ProviderId> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "minimax" => Some(ProviderId::MiniMax),
            "openrouter" => Some(ProviderId::OpenRouter),
            "opencode_go" | "opencode-go" | "opencodego" => Some(ProviderId::OpenCodeGo),
            "opencode" | "opencode_console" | "opencode-console" | "opencodeconsole"
            | "opencode_zen" | "opencode-zen" | "opencodezen" => Some(ProviderId::OpenCode),
            "z_ai" | "zai" | "z.ai" => Some(ProviderId::ZAi),
            "openai" => Some(ProviderId::OpenAI),
            "anthropic" => Some(ProviderId::Anthropic),
            "grok" | "xai" | "x_ai" | "x.ai" => Some(ProviderId::Grok),
            "exo" => Some(ProviderId::Exo),
            "ollama" => Some(ProviderId::Ollama),
            "lm_studio" | "lmstudio" | "lm-studio" => Some(ProviderId::LmStudio),
            "llama_cpp" | "llamacpp" | "llama-cpp" | "llama.cpp" | "llama-server"
            | "llama_server" => Some(ProviderId::LlamaCpp),
            "vllm" => Some(ProviderId::Vllm),
            "openai_compatible" | "openai-compatible" | "openai_compat" | "openai-compat"
            | "custom_local" | "local" | "mlx" => Some(ProviderId::OpenAiCompatible),
            _ => None,
        }
    }

    /// Get the storage key for this provider (used in credentials.json).
    pub fn storage_key(&self) -> &'static str {
        match self {
            ProviderId::MiniMax => "minimax",
            ProviderId::OpenRouter => "openrouter",
            ProviderId::OpenCodeGo => "opencode_go",
            ProviderId::OpenCode => "opencode",
            ProviderId::ZAi => "z_ai",
            ProviderId::Anthropic => "anthropic",
            ProviderId::OpenAI => "openai",
            ProviderId::Grok => "grok",
            ProviderId::Exo => "exo",
            ProviderId::Ollama => "ollama",
            ProviderId::LmStudio => "lm_studio",
            ProviderId::LlamaCpp => "llama_cpp",
            ProviderId::Vllm => "vllm",
            ProviderId::OpenAiCompatible => "openai_compatible",
        }
    }

    /// Whether this provider routes through OpenCode's managed inference gateway
    /// (OpenCode Go subscription or OpenCode Console pay-as-you-go).
    pub fn is_opencode(&self) -> bool {
        matches!(self, ProviderId::OpenCodeGo | ProviderId::OpenCode)
    }

    /// Whether this provider runs on a user-configured local or self-hosted HTTP endpoint.
    pub fn is_local(&self) -> bool {
        matches!(
            self,
            ProviderId::Exo
                | ProviderId::Ollama
                | ProviderId::LmStudio
                | ProviderId::LlamaCpp
                | ProviderId::Vllm
                | ProviderId::OpenAiCompatible
        )
    }

    /// Default root HTTP endpoint URL for local/self-hosted providers.
    pub fn default_base_url(&self) -> Option<&'static str> {
        match self {
            ProviderId::Exo => Some("http://127.0.0.1:52415"),
            ProviderId::Ollama => Some("http://127.0.0.1:11434"),
            ProviderId::LmStudio => Some("http://127.0.0.1:1234"),
            ProviderId::LlamaCpp => Some("http://127.0.0.1:8080"),
            ProviderId::Vllm => Some("http://127.0.0.1:8000"),
            ProviderId::OpenAiCompatible => Some("http://127.0.0.1:8080"),
            _ => None,
        }
    }

    /// Environment variable for overriding a local/self-hosted provider's base URL.
    pub fn endpoint_env_var(&self) -> Option<&'static str> {
        match self {
            ProviderId::Exo => Some("EXO_BASE_URL"),
            ProviderId::Ollama => Some("OLLAMA_BASE_URL"),
            ProviderId::LmStudio => Some("LM_STUDIO_BASE_URL"),
            ProviderId::LlamaCpp => Some("LLAMA_CPP_BASE_URL"),
            ProviderId::Vllm => Some("VLLM_BASE_URL"),
            ProviderId::OpenAiCompatible => Some("OPENAI_COMPATIBLE_BASE_URL"),
            _ => None,
        }
    }

    /// Environment variable for this provider's API key (optional for local providers).
    pub fn api_key_env_var(&self) -> &'static str {
        match self {
            ProviderId::MiniMax => "MINIMAX_API_KEY",
            ProviderId::OpenRouter => "OPENROUTER_API_KEY",
            ProviderId::OpenCodeGo => "OPENCODE_GO_API_KEY",
            ProviderId::OpenCode => "OPENCODE_API_KEY",
            ProviderId::ZAi => "Z_AI_API_KEY",
            ProviderId::Anthropic => "ANTHROPIC_API_KEY",
            ProviderId::OpenAI => "OPENAI_API_KEY",
            ProviderId::Grok => "GROK_ACCESS_TOKEN",
            ProviderId::Exo => "EXO_API_KEY",
            ProviderId::Ollama => "OLLAMA_API_KEY",
            ProviderId::LmStudio => "LM_STUDIO_API_KEY",
            ProviderId::LlamaCpp => "LLAMA_CPP_API_KEY",
            ProviderId::Vllm => "VLLM_API_KEY",
            ProviderId::OpenAiCompatible => "OPENAI_COMPATIBLE_API_KEY",
        }
    }

    /// Check if this provider supports OAuth authentication.
    pub fn supports_oauth(&self) -> bool {
        matches!(
            self,
            ProviderId::OpenAI | ProviderId::Anthropic | ProviderId::Grok
        )
    }

    /// Get the authentication methods supported by this provider.
    pub fn auth_methods(&self) -> Vec<crate::auth::AuthMethod> {
        use crate::auth::AuthMethod;
        if self.is_local() {
            return vec![AuthMethod::LocalEndpoint];
        }
        match self {
            ProviderId::OpenAI => vec![
                AuthMethod::OAuthBrowser,
                AuthMethod::OAuthDevice,
                AuthMethod::ApiKey,
            ],
            ProviderId::Anthropic => vec![AuthMethod::OAuthBrowser, AuthMethod::ApiKey],
            ProviderId::Grok => vec![AuthMethod::OAuthBrowser],
            _ => vec![AuthMethod::ApiKey],
        }
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProviderId::MiniMax => write!(f, "MiniMax"),
            ProviderId::OpenRouter => write!(f, "OpenRouter"),
            ProviderId::OpenCodeGo => write!(f, "OpenCode Go"),
            ProviderId::OpenCode => write!(f, "OpenCode Console"),
            ProviderId::ZAi => write!(f, "Z.ai"),
            ProviderId::Anthropic => write!(f, "Anthropic"),
            ProviderId::OpenAI => write!(f, "OpenAI"),
            ProviderId::Grok => write!(f, "Grok"),
            ProviderId::Exo => write!(f, "Exo"),
            ProviderId::Ollama => write!(f, "Ollama"),
            ProviderId::LmStudio => write!(f, "LM Studio"),
            ProviderId::LlamaCpp => write!(f, "llama.cpp"),
            ProviderId::Vllm => write!(f, "vLLM"),
            ProviderId::OpenAiCompatible => write!(f, "OpenAI-Compatible"),
        }
    }
}

/// How to send the API key in requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AuthHeader {
    /// Use `x-api-key: <key>` header (Anthropic style).
    #[default]
    XApiKey,
    /// Use `Authorization: Bearer <key>` header (OpenAI style).
    Bearer,
    /// Use `x-goog-api-key: <key>` header (Google Gemini style).
    GoogleApiKey,
}

/// Different reasoning/thinking formats used by various providers.
/// When enabled, the request layer maps the active UI effort to provider wire values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReasoningFormat {
    /// Anthropic Claude: `thinking.budget_tokens`.
    Anthropic,
    /// OpenAI o1/o3/GPT-5 and Grok Build: OpenAI-style `reasoning` / `reasoning_effort`.
    OpenAI,
    /// DeepSeek R1: `reasoning.enabled: true`.
    DeepSeek,
}

/// User-selectable reasoning effort advertised by a model catalog.
///
/// Keep this independent from provider request enums: catalog values describe
/// what the account/model supports, while the request layer may normalize a
/// value (for example Codex `ultra`) to a different wire value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
    Ultra,
}

/// How a selected reasoning level is represented by the active transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningControl {
    OpenAiEffort,
    AnthropicAdaptive,
    AnthropicBudget,
    Boolean,
    /// The provider emits reasoning, but the configured transport rejects an
    /// explicit effort control (currently the Grok subscription CLI proxy).
    OutputOnly,
}

/// Model-specific implementation of Mitsuro's Standard/Fast control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FastMode {
    /// `service_tier: "priority"` (OpenAI/OpenRouter and compatible APIs).
    Priority,
    /// Anthropic Fast Mode: `speed: "fast"` plus its required beta header.
    AnthropicFast,
}

/// Information about a model offered by a provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Model ID to send in API requests.
    pub id: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Context window size in tokens.
    pub context_window: usize,
    /// Maximum output tokens.
    pub max_output: usize,
    /// Reasoning/thinking support (None = not supported).
    pub reasoning: Option<ReasoningFormat>,
    /// Exact selectable effort levels, in UI order.
    #[serde(default)]
    pub supported_reasoning_levels: Vec<ReasoningEffort>,
    /// Catalog-selected effort when the user has not chosen one explicitly.
    #[serde(default)]
    pub default_reasoning_level: Option<ReasoningEffort>,
    /// Whether the model requires reasoning to remain enabled.
    #[serde(default)]
    pub reasoning_is_mandatory: bool,
    /// Request encoding used by the configured transport.
    #[serde(default)]
    pub reasoning_control: Option<ReasoningControl>,
    /// Optional per-model Standard/Fast implementation.
    #[serde(default)]
    pub fast_mode: Option<FastMode>,
    /// Exact wire API used by this provider/model row.
    ///
    /// This remains optional for older provider definitions; resolution may
    /// apply a provider fallback only when the catalog omitted it.
    #[serde(default)]
    pub api_format: Option<ApiFormat>,
    /// Whether this exact model row accepts function/tool definitions.
    #[serde(default = "default_true")]
    pub supports_tools: bool,
    /// Whether this exact model row accepts image input.
    #[serde(default)]
    pub supports_vision: bool,
}

const fn default_true() -> bool {
    true
}

impl ModelInfo {
    pub fn new(id: &str, display_name: &str, context_window: usize, max_output: usize) -> Self {
        Self {
            id: id.to_string(),
            display_name: display_name.to_string(),
            context_window,
            max_output,
            reasoning: None,
            supported_reasoning_levels: Vec::new(),
            default_reasoning_level: None,
            reasoning_is_mandatory: false,
            reasoning_control: None,
            fast_mode: None,
            api_format: None,
            supports_tools: true,
            supports_vision: false,
        }
    }

    pub fn with_reasoning(mut self, reasoning: ReasoningFormat) -> Self {
        self.reasoning = Some(reasoning);
        self.reasoning_control = Some(match reasoning {
            ReasoningFormat::OpenAI => ReasoningControl::OpenAiEffort,
            ReasoningFormat::Anthropic => ReasoningControl::AnthropicBudget,
            ReasoningFormat::DeepSeek => ReasoningControl::Boolean,
        });
        self
    }

    pub fn with_reasoning_levels(
        mut self,
        levels: &[ReasoningEffort],
        default: ReasoningEffort,
    ) -> Self {
        self.supported_reasoning_levels = levels.to_vec();
        self.default_reasoning_level = Some(default);
        self
    }

    pub fn with_reasoning_control(mut self, control: ReasoningControl) -> Self {
        self.reasoning_control = Some(control);
        self
    }

    pub fn with_mandatory_reasoning(mut self) -> Self {
        self.reasoning_is_mandatory = true;
        self
    }

    pub fn with_fast_mode(mut self, fast_mode: FastMode) -> Self {
        self.fast_mode = Some(fast_mode);
        self
    }

    pub fn with_api_format(mut self, api_format: ApiFormat) -> Self {
        self.api_format = Some(api_format);
        self
    }

    pub fn with_tools(mut self, supports_tools: bool) -> Self {
        self.supports_tools = supports_tools;
        self
    }

    pub fn with_vision(mut self) -> Self {
        self.supports_vision = true;
        self
    }

    /// Add Anthropic-style extended thinking support.
    pub fn with_anthropic_thinking(self) -> Self {
        self.with_reasoning(ReasoningFormat::Anthropic)
    }
}

/// Configuration for an AI provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// Unique identifier.
    pub id: ProviderId,
    /// Display name.
    pub name: String,
    /// Short description for UI.
    pub description: String,
    /// API base URL (without trailing slash).
    pub base_url: String,
    /// How to send authentication.
    pub auth_header: AuthHeader,
    /// Available models (empty for dynamic providers like OpenRouter).
    pub models: Vec<ModelInfo>,
    /// Whether this provider supports tool calling.
    pub supports_tools: bool,
    /// Whether models can have dynamic list (fetched from API).
    pub dynamic_models: bool,
    /// Pricing hint to show in UI.
    pub pricing_hint: Option<String>,
    /// Custom headers to send with requests.
    #[serde(default)]
    pub custom_headers: HashMap<String, String>,
}

impl ProviderConfig {
    /// Get the default model ID for this provider.
    /// Returns the first model in the list, or a hardcoded fallback for dynamic providers.
    pub fn default_model(&self) -> &str {
        if let Some(first) = self.models.first() {
            &first.id
        } else {
            match self.id {
                ProviderId::OpenRouter => "openai/gpt-6.2-sol",
                ProviderId::OpenCodeGo => "glm-5.3",
                ProviderId::OpenCode => "claude-opus-5-5",
                ProviderId::OpenAI => "gpt-6.2-sol",
                ProviderId::Grok => "grok-4.7",
                ProviderId::Anthropic => "claude-opus-5-5",
                ProviderId::ZAi => "glm-5.4",
                ProviderId::MiniMax => "MiniMax-M3.1-Flash",
                ProviderId::Exo
                | ProviderId::Ollama
                | ProviderId::LmStudio
                | ProviderId::LlamaCpp
                | ProviderId::Vllm
                | ProviderId::OpenAiCompatible => "",
            }
        }
    }

    /// Check if a model ID is valid for this provider.
    pub fn has_model(&self, model_id: &str) -> bool {
        if self.dynamic_models {
            return true;
        }
        self.models.iter().any(|m| m.id == model_id)
    }
}
