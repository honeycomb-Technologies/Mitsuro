//! AI provider layer
//!
//! Handles communication with AI providers (MiniMax, OpenRouter, ZAi, OpenAI, etc.)
//! Supports multiple API formats: Anthropic, OpenAI, and Google.

// Modular architecture
pub mod anthropic_catalog;
pub mod catalog;
pub mod client;
pub mod context_policy;
pub mod format;
pub mod format_detection;
pub mod grok;
pub mod local_catalog;
pub mod minimax_catalog;
pub mod opencode_catalog;
pub mod retry;
pub mod zai_catalog;

// Provider-specific configuration
pub mod glm;
pub mod model_profile;
pub mod models;
pub mod openai;
pub mod openrouter;

// Shared infrastructure
pub mod parsers;
pub mod providers;
pub mod reasoning;
pub mod sse;
pub mod stream_smoothing;
pub mod streaming;
pub mod title;
pub mod transform;
pub mod transport_policy;
pub mod types;
pub(crate) mod usage;

// Re-export main types from new module
pub use client::{
    AiClient, AiClientConfig, CallOptions, PromptCacheRetention, RemoteAttemptPolicy,
    MITSURO_SYSTEM_PROMPT,
};

pub use title::{
    derive_commit_message, derive_pinch_title, derive_title, generate_commit_message,
    generate_concise_title, generate_pinch_title, generate_title, is_auto_replaceable_title,
    lowest_thinking_title_options, sanitize_commit_message, sanitize_generated_title,
    select_fast_title_model,
};
