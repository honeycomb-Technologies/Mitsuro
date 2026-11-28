//! Cost-gated Anthropic prompt cache warming policy (Pi 1.0 pattern).
//!
//! Anthropic's standard ephemeral prompt cache expires after 5 minutes of idle
//! time (for example while awaiting human approval or answers to questions).
//! This module decides when a 1-token keepalive is economically justified so
//! sessions avoid cold cache-rewrite penalties without wasting spend on tiny
//! prompts or abandoned sessions.

use std::time::Duration;

use crate::ai::models::ApiFormat;
use crate::ai::providers::{ProviderId, ReasoningControl};

use super::{anthropic_prompt_cache_control, CallOptions, PromptCacheRetention};

/// Anthropic's standard ephemeral cache TTL is 300s; warm at 240s to stay inside it.
pub const DEFAULT_CACHE_WARMUP_AFTER: Duration = Duration::from_secs(240);

/// Only send a keepalive when estimated avoided cache-rewrite savings exceed $0.05.
pub const DEFAULT_MIN_SAVINGS_USD: f64 = 0.05;

/// Cap consecutive warmups so abandoned sessions never spin indefinitely.
pub const DEFAULT_MAX_WARMUPS: u32 = 2;

/// Configuration governing when an idle Anthropic prompt cache should be warmed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CacheWarmingPolicy {
    pub warmup_after: Duration,
    pub min_savings_usd: f64,
    pub max_warmups: u32,
}

impl Default for CacheWarmingPolicy {
    fn default() -> Self {
        Self {
            warmup_after: DEFAULT_CACHE_WARMUP_AFTER,
            min_savings_usd: DEFAULT_MIN_SAVINGS_USD,
            max_warmups: DEFAULT_MAX_WARMUPS,
        }
    }
}

/// Runtime state tracked across idle pause windows for one session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheWarmingState {
    pub cached_prompt_tokens: usize,
    pub warmups_used: u32,
}

impl CacheWarmingState {
    pub fn record_cache_activity(&mut self, cached_prompt_tokens: usize) {
        self.cached_prompt_tokens = cached_prompt_tokens;
        self.warmups_used = 0;
    }

    pub fn record_warmup_sent(&mut self) {
        self.warmups_used = self.warmups_used.saturating_add(1);
    }
}

/// Outcome of evaluating whether to send a prompt-cache keepalive ping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CacheWarmingDecision {
    /// Warming is economically justified right now.
    WarmNow {
        estimated_savings_usd: f64,
        estimated_keepalive_cost_usd: f64,
    },
    /// Not eligible right now; wait for `remaining` before re-checking.
    Wait { remaining: Duration },
    /// Do not warm (ineligible provider/TTL, capped, or below cost threshold).
    Skip(CacheWarmingSkipReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheWarmingSkipReason {
    CachingUnavailable,
    ExtendedRetentionActive,
    BudgetThinkingActive,
    MaxWarmupsReached,
    BelowSavingsThreshold,
}

/// Approximate base input USD price per 1M tokens for Anthropic Claude families.
/// Used solely for conservative cache-warming cost-benefit gating.
fn estimated_anthropic_input_usd_per_mtok(model: &str) -> f64 {
    let lower = model.to_ascii_lowercase();
    if lower.contains("opus") || lower.contains("fable") {
        15.0
    } else if lower.contains("haiku") {
        1.0
    } else {
        // Sonnet and unknown Claude models default conservatively to Sonnet pricing.
        3.0
    }
}

/// Returns true when a client uses Anthropic Messages API ephemeral prompt
/// caching (as opposed to OpenAI/Grok Responses API session-key caching).
pub fn supports_anthropic_cache_keepalive(
    provider: ProviderId,
    api_format: ApiFormat,
    options: &CallOptions,
) -> bool {
    api_format == ApiFormat::Anthropic
        && matches!(provider, ProviderId::Anthropic | ProviderId::OpenRouter)
        && anthropic_prompt_cache_control(options, provider).is_some()
}

/// Evaluate whether an idle session should send a 1-token Anthropic cache keepalive.
pub fn evaluate_cache_warming(
    provider: ProviderId,
    api_format: ApiFormat,
    model: &str,
    options: &CallOptions,
    state: CacheWarmingState,
    idle_elapsed: Duration,
    policy: CacheWarmingPolicy,
) -> CacheWarmingDecision {
    if !supports_anthropic_cache_keepalive(provider, api_format, options) {
        return CacheWarmingDecision::Skip(CacheWarmingSkipReason::CachingUnavailable);
    }
    if options.prompt_cache_retention == PromptCacheRetention::Extended
        && provider == ProviderId::Anthropic
    {
        return CacheWarmingDecision::Skip(CacheWarmingSkipReason::ExtendedRetentionActive);
    }
    // Budget-based Anthropic thinking requires `max_tokens > budget_tokens`, so a
    // 1-token keepalive would fail with 400 (and toggling thinking off changes the
    // Anthropic cache key). Skip budget-thinking sessions cleanly (Pi 1.0 rule).
    if options.thinking.is_some()
        && options.reasoning_control != Some(ReasoningControl::AnthropicAdaptive)
        && provider == ProviderId::Anthropic
    {
        return CacheWarmingDecision::Skip(CacheWarmingSkipReason::BudgetThinkingActive);
    }
    if state.warmups_used >= policy.max_warmups {
        return CacheWarmingDecision::Skip(CacheWarmingSkipReason::MaxWarmupsReached);
    }
    if state.cached_prompt_tokens == 0 {
        return CacheWarmingDecision::Skip(CacheWarmingSkipReason::BelowSavingsThreshold);
    }

    let input_per_token = estimated_anthropic_input_usd_per_mtok(model) / 1_000_000.0;
    // Anthropic 5m ephemeral cache write costs 1.25x base input; cache read costs 0.10x.
    // Keepalive avoids paying 1.25x cold rewrite on the next turn by paying 0.10x read now
    // (plus negligible 1-token output cost).
    let cold_rewrite_cost = (state.cached_prompt_tokens as f64) * input_per_token * 1.25;
    let keepalive_cost =
        (state.cached_prompt_tokens as f64) * input_per_token * 0.10 + (input_per_token * 5.0);
    let estimated_savings_usd = (cold_rewrite_cost - keepalive_cost).max(0.0);

    if estimated_savings_usd < policy.min_savings_usd {
        return CacheWarmingDecision::Skip(CacheWarmingSkipReason::BelowSavingsThreshold);
    }

    if idle_elapsed < policy.warmup_after {
        return CacheWarmingDecision::Wait {
            remaining: policy.warmup_after - idle_elapsed,
        };
    }

    CacheWarmingDecision::WarmNow {
        estimated_savings_usd,
        estimated_keepalive_cost_usd: keepalive_cost,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn standard_cached_options() -> CallOptions {
        CallOptions {
            enable_caching: true,
            prompt_cache_retention: PromptCacheRetention::Standard,
            ..Default::default()
        }
    }

    #[test]
    fn skips_non_anthropic_providers_and_extended_1h_retention() {
        let state = CacheWarmingState {
            cached_prompt_tokens: 100_000,
            warmups_used: 0,
        };
        let options = standard_cached_options();
        assert_eq!(
            evaluate_cache_warming(
                ProviderId::OpenAI,
                ApiFormat::OpenAIResponses,
                "gpt-6.2-sol",
                &options,
                state,
                Duration::from_secs(250),
                CacheWarmingPolicy::default(),
            ),
            CacheWarmingDecision::Skip(CacheWarmingSkipReason::CachingUnavailable)
        );
        assert_eq!(
            evaluate_cache_warming(
                ProviderId::Grok,
                ApiFormat::OpenAIResponses,
                "grok-4.7",
                &options,
                state,
                Duration::from_secs(250),
                CacheWarmingPolicy::default(),
            ),
            CacheWarmingDecision::Skip(CacheWarmingSkipReason::CachingUnavailable)
        );

        let extended = CallOptions {
            enable_caching: true,
            prompt_cache_retention: PromptCacheRetention::Extended,
            ..Default::default()
        };
        assert_eq!(
            evaluate_cache_warming(
                ProviderId::Anthropic,
                ApiFormat::Anthropic,
                "claude-sonnet-5-5",
                &extended,
                state,
                Duration::from_secs(250),
                CacheWarmingPolicy::default(),
            ),
            CacheWarmingDecision::Skip(CacheWarmingSkipReason::ExtendedRetentionActive)
        );
    }

    #[test]
    fn cost_benefit_gate_skips_small_prompts_and_warms_large_prompts_when_due() {
        let options = standard_cached_options();
        let policy = CacheWarmingPolicy::default();

        // 5k tokens on Sonnet saves ~$0.017 < $0.05 -> skip
        let small = CacheWarmingState {
            cached_prompt_tokens: 5_000,
            warmups_used: 0,
        };
        assert_eq!(
            evaluate_cache_warming(
                ProviderId::Anthropic,
                ApiFormat::Anthropic,
                "claude-sonnet-5-5",
                &options,
                small,
                Duration::from_secs(250),
                policy,
            ),
            CacheWarmingDecision::Skip(CacheWarmingSkipReason::BelowSavingsThreshold)
        );

        // 50k tokens on Sonnet saves ~$0.172 >= $0.05 -> wait before 240s, warm after 240s
        let large = CacheWarmingState {
            cached_prompt_tokens: 50_000,
            warmups_used: 0,
        };
        assert_eq!(
            evaluate_cache_warming(
                ProviderId::Anthropic,
                ApiFormat::Anthropic,
                "claude-sonnet-5-5",
                &options,
                large,
                Duration::from_secs(200),
                policy,
            ),
            CacheWarmingDecision::Wait {
                remaining: Duration::from_secs(40),
            }
        );

        match evaluate_cache_warming(
            ProviderId::Anthropic,
            ApiFormat::Anthropic,
            "claude-sonnet-5-5",
            &options,
            large,
            Duration::from_secs(245),
            policy,
        ) {
            CacheWarmingDecision::WarmNow {
                estimated_savings_usd,
                estimated_keepalive_cost_usd,
            } => {
                assert!(estimated_savings_usd >= 0.05);
                assert!(estimated_keepalive_cost_usd < estimated_savings_usd);
            }
            other => panic!("expected WarmNow, got {other:?}"),
        }
    }

    #[test]
    fn respects_max_warmups_cap_and_resets_on_new_activity() {
        let options = standard_cached_options();
        let policy = CacheWarmingPolicy::default();
        let mut state = CacheWarmingState {
            cached_prompt_tokens: 80_000,
            warmups_used: 0,
        };

        state.record_warmup_sent();
        state.record_warmup_sent();
        assert_eq!(
            evaluate_cache_warming(
                ProviderId::Anthropic,
                ApiFormat::Anthropic,
                "claude-opus-5-5",
                &options,
                state,
                Duration::from_secs(250),
                policy,
            ),
            CacheWarmingDecision::Skip(CacheWarmingSkipReason::MaxWarmupsReached)
        );

        state.record_cache_activity(90_000);
        assert!(matches!(
            evaluate_cache_warming(
                ProviderId::Anthropic,
                ApiFormat::Anthropic,
                "claude-opus-5-5",
                &options,
                state,
                Duration::from_secs(250),
                policy,
            ),
            CacheWarmingDecision::WarmNow { .. }
        ));
    }

    #[test]
    fn skips_budget_thinking_but_allows_adaptive_thinking() {
        let state = CacheWarmingState {
            cached_prompt_tokens: 80_000,
            warmups_used: 0,
        };
        let budget = CallOptions {
            enable_caching: true,
            thinking: Some(crate::ai::types::ThinkingConfig::default()),
            reasoning_control: Some(ReasoningControl::AnthropicBudget),
            ..Default::default()
        };
        assert_eq!(
            evaluate_cache_warming(
                ProviderId::Anthropic,
                ApiFormat::Anthropic,
                "claude-haiku-4-5-20251001",
                &budget,
                state,
                Duration::from_secs(250),
                CacheWarmingPolicy::default(),
            ),
            CacheWarmingDecision::Skip(CacheWarmingSkipReason::BudgetThinkingActive)
        );

        let adaptive = CallOptions {
            enable_caching: true,
            thinking: Some(crate::ai::types::ThinkingConfig::default()),
            reasoning_control: Some(ReasoningControl::AnthropicAdaptive),
            ..Default::default()
        };
        assert!(matches!(
            evaluate_cache_warming(
                ProviderId::Anthropic,
                ApiFormat::Anthropic,
                "claude-opus-5-5",
                &adaptive,
                state,
                Duration::from_secs(250),
                CacheWarmingPolicy::default(),
            ),
            CacheWarmingDecision::WarmNow { .. }
        ));
    }
}
