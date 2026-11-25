//! Agent module constants
//!
//! Centralized constants for agent configuration, avoiding magic numbers.

/// Token limits for different model tiers
pub mod token_limits {
    /// Small model token limit (Haiku)
    pub const SMALL: u32 = 4096;
    /// Medium model token limit (Sonnet)
    pub const MEDIUM: u32 = 8192;
    /// Large model token limit (Opus)
    pub const LARGE: u32 = 16384;
}

/// Timeout configurations
pub mod timeouts {
    use std::time::Duration;

    /// Default tool execution timeout
    pub const TOOL_EXECUTION: Duration = Duration::from_secs(30);
    /// Default streaming timeout
    pub const STREAMING: Duration = Duration::from_secs(600);
    /// Explorer sub-agent per-turn API call timeout
    pub const EXPLORER_API_CALL: Duration = Duration::from_secs(300);
    /// Backward-compatible alias for older explorer call sites.
    pub const SINGLE_EXPLORER_API_CALL: Duration = EXPLORER_API_CALL;
    /// Builder sub-agent per-turn API call timeout
    pub const BUILDER_API_CALL: Duration = Duration::from_secs(300);
}

/// Retry configuration
pub mod retry {
    use std::time::Duration;

    /// Retry delay progression in milliseconds
    pub const DELAYS_MS: &[u64] = &[50, 100, 200, 400, 800, 1000, 1000, 1000, 1000, 1000];

    /// Maximum retry attempts
    pub const MAX_ATTEMPTS: usize = 10;

    /// Minimum wait time before logging retry
    pub const LOG_THRESHOLD: Duration = Duration::from_millis(100);
}

/// Sub-agent execution context limits
pub mod subagent {
    /// Maximum messages to keep in context before pruning
    pub const MAX_MESSAGES: usize = 100;
}
