//! Session title derivation and fast, lowest-thinking async title generation.
//!
//! New sessions start immediately with a condensed zero-token fallback title
//! (`derive_title`) and asynchronously upgrade via the fastest, lowest-thinking
//! model available for the selected provider without blocking or interrupting
//! the main agent run.

use std::time::Duration;

use super::client::config::{AnthropicAdaptiveEffort, CodexReasoningEffort};
use super::client::{AiClient, CallOptions, RemoteAttemptPolicy};
use super::models::{ModelMetadata, ResolvedModelRuntime};
use super::providers::ReasoningEffort;
use super::types::ThinkingConfig;

const MAX_FALLBACK_TITLE_CHARS: usize = 46;
const MAX_FALLBACK_TITLE_WORDS: usize = 7;
const MAX_GENERATED_TITLE_CHARS: usize = 44;
const MAX_GENERATED_TITLE_WORDS: usize = 6;
const MAX_TITLE_INPUT_CHARS: usize = 600;
const TITLE_REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

const TITLE_SYSTEM_PROMPT: &str = "\
Generate a short, concrete session title (2 to 5 words, max 36 characters) summarizing the user's request.\n\
Rules:\n\
- Output ONLY the title text.\n\
- Be concise and specific (e.g. 'Villa v0.40 Audit', 'Fix Stream Stop Hang', 'Subagent Title Cleanup').\n\
- No quotes, no markdown, no leading labels like 'Title:', no trailing punctuation.\n\
- No filler phrases like 'Help with', 'Request to', 'User wants', or 'I want to'.";

/// Derive a compact, non-verbose, Unicode-safe fallback title from user-authored text.
pub fn derive_title(content: &str) -> String {
    let normalized = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return String::new();
    }

    let trimmed = strip_conversational_prefix(&normalized);
    let source = if trimmed.is_empty() {
        normalized.as_str()
    } else {
        trimmed
    };

    // Stop at the first sentence boundary if the first sentence is already meaningful.
    let first_clause = source
        .split(['\n', '?', '!'])
        .next()
        .unwrap_or(source)
        .split(". ")
        .next()
        .unwrap_or(source)
        .trim();
    let candidate = if first_clause.chars().count() >= 6 {
        first_clause
    } else {
        source
    };

    let mut title = String::new();
    let mut truncated = false;
    let mut char_truncated = false;
    for (index, word) in candidate.split_whitespace().enumerate() {
        let separator = usize::from(!title.is_empty());
        if index == MAX_FALLBACK_TITLE_WORDS
            || title.chars().count() + separator + word.chars().count() > MAX_FALLBACK_TITLE_CHARS
        {
            if title.is_empty() {
                title.extend(word.chars().take(MAX_FALLBACK_TITLE_CHARS.saturating_sub(1)));
                char_truncated = true;
            }
            truncated = true;
            break;
        }
        if separator == 1 {
            title.push(' ');
        }
        title.push_str(word);
    }

    let cleaned = trim_trailing_stopwords(
        title
            .trim_end_matches(|c: char| matches!(c, ',' | '.' | ':' | ';' | '-' | '—' | '–'))
            .trim(),
    );
    let mut result = capitalize_first(if cleaned.is_empty() { &title } else { cleaned });
    if truncated && (char_truncated || result.chars().count() >= MAX_FALLBACK_TITLE_CHARS) {
        while result.chars().count() > MAX_FALLBACK_TITLE_CHARS.saturating_sub(1) {
            result.pop();
        }
        result.push('…');
    }
    result
}

/// Returns `true` when `current_title` is still a default/placeholder or the
/// initial auto-derived title, so an async generated title can replace it
/// without clobbering a manual user rename.
pub fn is_auto_replaceable_title(current_title: &str, initial_title: &str) -> bool {
    let cur = current_title.trim();
    cur.is_empty()
        || cur == initial_title.trim()
        || cur.eq_ignore_ascii_case("new chat")
        || cur.eq_ignore_ascii_case("new session")
        || cur.eq_ignore_ascii_case("untitled")
}

/// Pick the fastest, lowest-thinking model available within the **same provider**
/// (and same `auth_scope`, when scoped) as the active run model.
///
/// Never crosses providers. Returns `None` when `provider_models` has no
/// compatible entries (caller falls back to the active run client at minimal thinking).
pub fn select_fast_title_model(
    current: &ResolvedModelRuntime,
    provider_models: &[ModelMetadata],
) -> Option<ModelMetadata> {
    let mut candidates: Vec<&ModelMetadata> = provider_models
        .iter()
        .filter(|m| m.provider == current.key.provider)
        .filter(|m| {
            current.key.auth_scope.is_none()
                || m.auth_scope.is_none()
                || m.auth_scope == current.key.auth_scope
        })
        .filter(|m| !is_non_chat_utility_model(&m.id))
        .collect();

    if candidates.is_empty() {
        return None;
    }

    candidates.sort_by(|left, right| {
        fast_title_model_rank(left, &current.wire_model_id)
            .cmp(&fast_title_model_rank(right, &current.wire_model_id))
            .then_with(|| left.id.cmp(&right.id))
    });

    candidates.first().copied().cloned()
}

/// Build lowest-thinking, non-cached, short-output `CallOptions` for title
/// generation on `resolved`.
pub fn lowest_thinking_title_options(resolved: &ResolvedModelRuntime) -> CallOptions {
    let caps = &resolved.capabilities;
    let lowest_effort = lowest_supported_effort(caps);
    let mandatory = caps.reasoning_is_mandatory;

    // Mandatory-reasoning models spend part of max_tokens on internal reasoning
    // before emitting the final text; give them modest headroom so the short
    // title is never truncated to empty.
    let max_tokens = if mandatory { 256 } else { 48 };
    let thinking = if mandatory {
        Some(ThinkingConfig {
            budget_tokens: 1024,
        })
    } else {
        None
    };

    let codex_reasoning_effort = match lowest_effort {
        ReasoningEffort::None => None,
        ReasoningEffort::Minimal => Some(CodexReasoningEffort::Minimal),
        ReasoningEffort::Low => Some(CodexReasoningEffort::Low),
        ReasoningEffort::Medium => Some(CodexReasoningEffort::Medium),
        ReasoningEffort::High => Some(CodexReasoningEffort::High),
        ReasoningEffort::XHigh => Some(CodexReasoningEffort::XHigh),
        ReasoningEffort::Max | ReasoningEffort::Ultra => Some(CodexReasoningEffort::Max),
    };

    let anthropic_adaptive_effort = if mandatory {
        Some(match lowest_effort {
            ReasoningEffort::None | ReasoningEffort::Minimal | ReasoningEffort::Low => {
                AnthropicAdaptiveEffort::Low
            }
            ReasoningEffort::Medium => AnthropicAdaptiveEffort::Medium,
            ReasoningEffort::High => AnthropicAdaptiveEffort::High,
            ReasoningEffort::XHigh => AnthropicAdaptiveEffort::XHigh,
            ReasoningEffort::Max | ReasoningEffort::Ultra => AnthropicAdaptiveEffort::Max,
        })
    } else {
        None
    };

    CallOptions {
        max_tokens: Some(max_tokens),
        temperature: (!mandatory).then_some(0.2),
        tools: None,
        system_prompt: Some(TITLE_SYSTEM_PROMPT.to_string()),
        thinking,
        reasoning_effort: Some(lowest_effort),
        codex_reasoning_effort,
        anthropic_adaptive_effort,
        enable_caching: false,
        session_id: None,
        prompt_cache_key: None,
        fast_mode: caps.fast_mode.is_some(),
        fast_mode_format: caps.fast_mode,
        ..Default::default()
    }
}

/// Sanitize a raw LLM-produced title into a short, crisp, single-line title.
pub fn sanitize_generated_title(raw: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if first_line.is_empty() {
        return String::new();
    }

    let mut cleaned = first_line
        .trim_start_matches(|c: char| matches!(c, '#' | '-' | '*' | '>' | ' '))
        .trim();
    for prefix in ["title:", "session title:", "chat title:", "session:"] {
        if let Some(rest) = strip_ascii_prefix_ci(cleaned, prefix) {
            cleaned = rest.trim();
            break;
        }
    }
    cleaned = cleaned
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '*' | '_' | '“' | '”' | '‘' | '’'))
        .trim();

    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    for (index, word) in collapsed.split_whitespace().enumerate() {
        if index >= MAX_GENERATED_TITLE_WORDS {
            break;
        }
        let sep = usize::from(!out.is_empty());
        if out.chars().count() + sep + word.chars().count() > MAX_GENERATED_TITLE_CHARS {
            if out.is_empty() {
                out.extend(word.chars().take(MAX_GENERATED_TITLE_CHARS));
            }
            break;
        }
        if sep == 1 {
            out.push(' ');
        }
        out.push_str(word);
    }

    let final_title = trim_trailing_stopwords(
        out.trim_end_matches(|c: char| {
            matches!(c, '.' | '!' | '?' | ':' | ';' | ',' | '-' | '—' | '–')
        })
        .trim(),
    );

    if final_title.len() < 2
        || final_title.eq_ignore_ascii_case("title")
        || final_title.eq_ignore_ascii_case("new chat")
        || final_title.eq_ignore_ascii_case("new session")
        || final_title.eq_ignore_ascii_case("untitled")
    {
        return String::new();
    }

    final_title.to_string()
}

/// Generate a short, non-verbose session title using the provided `AiClient`
/// at lowest thinking effort, bounded by a short timeout and zero retries so
/// it never blocks or disrupts the main agent turn.
pub async fn generate_concise_title(client: &AiClient, first_message: &str) -> Option<String> {
    let trimmed = first_message.trim();
    if trimmed.is_empty() {
        return None;
    }

    let snippet: String = trimmed.chars().take(MAX_TITLE_INPUT_CHARS).collect();
    let user_prompt = format!("User request:\n{snippet}\n\nShort title:");
    let model = client.resolved_model().wire_model_id.clone();
    let options = lowest_thinking_title_options(client.resolved_model());

    let result = tokio::time::timeout(
        TITLE_REQUEST_TIMEOUT,
        client.call_simple_with_options(
            &model,
            &user_prompt,
            options,
            RemoteAttemptPolicy::GovernedSingleAttempt,
        ),
    )
    .await;

    match result {
        Ok(Ok(response)) => {
            let title = sanitize_generated_title(&response.text);
            (!title.is_empty()).then_some(title)
        }
        Ok(Err(error)) => {
            tracing::debug!(model = %model, %error, "Fast session title call failed; keeping fallback title");
            None
        }
        Err(_) => {
            tracing::debug!(model = %model, "Fast session title call timed out; keeping fallback title");
            None
        }
    }
}

/// Async title generator that tries the fast lowest-thinking model first and
/// falls back cleanly to deterministic `derive_title`.
pub async fn generate_title(client: &AiClient, first_message: &str) -> String {
    if let Some(title) = generate_concise_title(client, first_message).await {
        return title;
    }
    derive_title(first_message)
}

const COMMIT_MESSAGE_SYSTEM_PROMPT: &str = "\
Generate a concise single-line git commit subject (max 72 characters) summarizing the provided repository changes.\n\
Rules:\n\
- Output ONLY the single-line commit subject.\n\
- Prefer conventional commit style when obvious (e.g. 'feat(ui): add ship button', 'fix(git): handle unborn HEAD', 'chore: update dependencies').\n\
- Imperative mood, specific to the real files/diff.\n\
- No quotes, no markdown fences, no trailing period, no extra explanation.";

/// Deterministic fallback commit message derived from git status/diff context.
pub fn derive_commit_message(diff_context: &str) -> String {
    let mut files = Vec::new();
    let mut in_files = false;
    for line in diff_context.lines() {
        let trimmed = line.trim();
        if trimmed == "Changed files:" {
            in_files = true;
            continue;
        }
        if in_files {
            if trimmed.is_empty() || trimmed.ends_with(':') {
                break;
            }
            if let Some(path) = trimmed.split_whitespace().last() {
                let name = std::path::Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(path);
                files.push(name.to_string());
            }
        }
    }
    match files.len() {
        0 => "chore: ship workspace changes".to_string(),
        1 => format!("chore: update {}", files[0]),
        2 => format!("chore: update {} and {}", files[0], files[1]),
        n => format!("chore: update {}, {} and {} more files", files[0], files[1], n - 2),
    }
}

/// Sanitize an LLM-generated single-line commit subject.
pub fn sanitize_commit_message(raw: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```"))
        .unwrap_or("");
    let cleaned = first_line
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`'))
        .trim_end_matches('.')
        .trim();
    let bounded: String = cleaned.chars().take(72).collect();
    bounded.trim().to_string()
}

/// Draft a crisp commit message using the provider's fastest lowest-thinking model.
pub async fn generate_commit_message(client: &AiClient, diff_context: &str) -> Option<String> {
    let trimmed = diff_context.trim();
    if trimmed.is_empty() {
        return None;
    }
    let snippet: String = trimmed.chars().take(3_600).collect();
    let user_prompt = format!("Repository changes:\n{snippet}\n\nCommit subject:");
    let model = client.resolved_model().wire_model_id.clone();
    let mut options = lowest_thinking_title_options(client.resolved_model());
    options.system_prompt = Some(COMMIT_MESSAGE_SYSTEM_PROMPT.to_string());
    options.max_tokens = Some(options.max_tokens.unwrap_or(0).max(64));

    let result = tokio::time::timeout(
        TITLE_REQUEST_TIMEOUT,
        client.call_simple_with_options(
            &model,
            &user_prompt,
            options,
            RemoteAttemptPolicy::GovernedSingleAttempt,
        ),
    )
    .await;

    match result {
        Ok(Ok(response)) => {
            let msg = sanitize_commit_message(&response.text);
            (!msg.is_empty()).then_some(msg)
        }
        Ok(Err(error)) => {
            tracing::debug!(model = %model, %error, "Fast commit message call failed; using fallback");
            None
        }
        Err(_) => {
            tracing::debug!(model = %model, "Fast commit message call timed out; using fallback");
            None
        }
    }
}

/// Derive the next session's title from explicit direction first, then the
/// compacted summary, and finally the parent title.
pub fn derive_pinch_title(parent_title: &str, summary: &str, direction: Option<&str>) -> String {
    if let Some(direction) = direction.filter(|value| !value.trim().is_empty()) {
        return derive_title(direction);
    }

    if let Some(summary_line) = summary
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let title = derive_title(summary_line);
        if !title.is_empty() {
            return title;
        }
    }

    continuation_title(parent_title)
}

/// Backward-compatible async wrapper with no provider request.
pub async fn generate_pinch_title(
    _client: &AiClient,
    parent_title: &str,
    summary: &str,
    direction: Option<&str>,
) -> String {
    derive_pinch_title(parent_title, summary, direction)
}

fn continuation_title(parent_title: &str) -> String {
    const SUFFIX: &str = " (cont.)";
    let available = MAX_FALLBACK_TITLE_CHARS.saturating_sub(SUFFIX.chars().count());
    let mut title: String = parent_title.trim().chars().take(available).collect();
    if title.is_empty() {
        return "Continued session".to_string();
    }
    title.push_str(SUFFIX);
    title
}

fn lowest_supported_effort(caps: &super::models::ModelCapabilities) -> ReasoningEffort {
    if !caps.reasoning_is_mandatory
        && (caps.supported_reasoning_levels.is_empty()
            || caps
                .supported_reasoning_levels
                .contains(&ReasoningEffort::None))
    {
        return ReasoningEffort::None;
    }

    const ORDER: &[ReasoningEffort] = &[
        ReasoningEffort::None,
        ReasoningEffort::Minimal,
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
        ReasoningEffort::XHigh,
        ReasoningEffort::Max,
        ReasoningEffort::Ultra,
    ];
    for level in ORDER {
        if caps.reasoning_is_mandatory && *level == ReasoningEffort::None {
            continue;
        }
        if caps.supported_reasoning_levels.contains(level) {
            return *level;
        }
    }

    if caps.reasoning_is_mandatory {
        ReasoningEffort::Low
    } else {
        ReasoningEffort::None
    }
}

fn effort_rank(level: ReasoningEffort) -> u8 {
    match level {
        ReasoningEffort::None => 0,
        ReasoningEffort::Minimal => 1,
        ReasoningEffort::Low => 2,
        ReasoningEffort::Medium => 3,
        ReasoningEffort::High => 4,
        ReasoningEffort::XHigh => 5,
        ReasoningEffort::Max => 6,
        ReasoningEffort::Ultra => 7,
    }
}

fn is_non_chat_utility_model(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    lower.contains("embed")
        || lower.contains("whisper")
        || lower.contains("tts")
        || lower.contains("dall-e")
        || lower.contains("image")
        || lower.contains("moderation")
        || lower.contains("realtime")
        || lower.contains("audio")
}

/// Lower tuple sorts earlier (= faster / lighter / lower thinking).
fn fast_title_model_rank(
    model: &ModelMetadata,
    current_model_id: &str,
) -> (u8, u8, u8, u8, u32, u8) {
    let id = model.id.to_ascii_lowercase();
    let name = model.display_name.to_ascii_lowercase();
    let hay = format!("{id} {name}");

    let is_heavy = hay.contains("opus")
        || hay.contains("fable")
        || hay.contains("astra")
        || hay.contains("ultra")
        || hay.contains("o1")
        || hay.contains("o3");

    let speed_tier = if hay.contains("nano")
        || hay.contains("flash-lite")
        || hay.contains("haiku")
        || hay.contains("spark")
        || hay.contains("mini")
    {
        0
    } else if hay.contains("flash")
        || hay.contains("fast")
        || hay.contains("composer")
        || hay.contains("turbo")
        || hay.contains("lite")
        || hay.contains("small")
        || hay.contains("luna")
    {
        1
    } else if !is_heavy && !hay.contains("pro") && !hay.contains("max") && !hay.contains("sol") {
        2
    } else if !is_heavy {
        3
    } else {
        4
    };

    let mandatory_rank = u8::from(model.reasoning_is_mandatory);

    let caps = model.resolve_runtime().capabilities;
    let min_effort = effort_rank(lowest_supported_effort(&caps));

    let fast_tier_rank = u8::from(model.fast_mode.is_none());

    // Price tie-breaker (scaled in hundredths of a cent per M tokens, unknown = high).
    let price_rank = model
        .input_price
        .filter(|p| p.is_finite() && *p >= 0.0)
        .map(|p| (p * 100.0).min(u32::MAX as f64) as u32)
        .unwrap_or(50_000);

    // Final tie-breaker: prefer current model if otherwise equal so we don't churn unnecessarily.
    let same_model_rank = u8::from(model.id != current_model_id);

    (
        speed_tier,
        mandatory_rank,
        min_effort,
        fast_tier_rank,
        price_rank,
        same_model_rank,
    )
}

fn strip_ascii_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then_some(&value[prefix.len()..])
}

fn strip_conversational_prefix(input: &str) -> &str {
    const PREFIXES: &[&str] = &[
        "i'd like to ",
        "i’d like to ",
        "i would like to ",
        "i want to ",
        "i need to ",
        "can you please ",
        "could you please ",
        "can you ",
        "could you ",
        "would you ",
        "please help me ",
        "help me ",
        "please ",
        "let's ",
        "let’s ",
        "lets ",
        "hey, ",
        "hi, ",
        "okay ",
        "ok ",
    ];
    let mut current = input.trim();
    loop {
        let mut matched = false;
        for prefix in PREFIXES {
            if let Some(rest) = strip_ascii_prefix_ci(current, prefix) {
                current = rest.trim_start();
                matched = true;
                break;
            }
        }
        if !matched {
            return current;
        }
    }
}

fn trim_trailing_stopwords(text: &str) -> &str {
    const STOPWORDS: &[&str] = &[
        "from", "of", "for", "with", "and", "or", "in", "on", "to", "the", "a", "an", "by", "at",
        "our", "this", "that",
    ];
    let mut current = text.trim();
    while let Some((head, tail)) = current.rsplit_once(' ') {
        if STOPWORDS.iter().any(|w| tail.eq_ignore_ascii_case(w)) && !head.trim().is_empty() {
            current = head.trim_end();
        } else {
            break;
        }
    }
    current
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(text.len());
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::models::{ApiFormat, ModelAuthScope};
    use crate::ai::providers::ProviderId;

    #[test]
    fn title_is_compact_and_strips_conversational_filler() {
        assert_eq!(
            derive_title("  I’d like to resume development on this game. Want to do a deep audit."),
            "Resume development on this game"
        );
        assert_eq!(
            derive_title("  Build  a\nsmall provider parity dashboard for me please  "),
            "Build a small provider parity dashboard"
        );
    }

    #[test]
    fn title_has_a_unicode_safe_bound() {
        let title = derive_title(
            "🦀 implement reliable cancellation streaming persistence telemetry provider parity and graceful recovery now",
        );
        assert!(title.chars().count() <= MAX_FALLBACK_TITLE_CHARS);

        let long_unbroken = derive_title(&"🦀".repeat(100));
        assert_eq!(long_unbroken.chars().count(), MAX_FALLBACK_TITLE_CHARS);
        assert!(long_unbroken.ends_with('…'));
    }

    #[test]
    fn sanitize_generated_title_enforces_concise_plain_output() {
        assert_eq!(
            sanitize_generated_title("Title: \"Villa v0.40 Audit.\"\nExtra explanation"),
            "Villa v0.40 Audit"
        );
        assert_eq!(
            sanitize_generated_title("**Fix Stream Stop Hang**"),
            "Fix Stream Stop Hang"
        );
        assert_eq!(sanitize_generated_title("New Chat"), "");
    }

    #[test]
    fn select_fast_title_model_picks_fastest_lowest_thinking_same_provider_model() {
        let mut astra = ModelMetadata::new("gpt-6.2-astra", "GPT-6.2 Astra", ProviderId::OpenAI)
            .with_transport(ApiFormat::OpenAIResponses);
        astra.auth_scope = Some(ModelAuthScope::OAuth);
        astra.reasoning_is_mandatory = true;
        astra.supported_reasoning_levels = vec![ReasoningEffort::Low, ReasoningEffort::High];

        let mut mini = ModelMetadata::new("gpt-5.4-mini", "GPT-5.4 Mini", ProviderId::OpenAI)
            .with_transport(ApiFormat::OpenAIResponses);
        mini.auth_scope = Some(ModelAuthScope::OAuth);
        mini.reasoning_is_mandatory = false;
        mini.supported_reasoning_levels = vec![ReasoningEffort::None, ReasoningEffort::Low];

        let mut haiku =
            ModelMetadata::new("claude-haiku-5-5", "Claude Haiku 5.5", ProviderId::Anthropic);
        haiku.reasoning_is_mandatory = false;

        let chosen = select_fast_title_model(
            &astra.resolve_runtime(),
            &[astra.clone(), haiku, mini.clone()],
        )
        .expect("should choose fast OpenAI model");
        assert_eq!(chosen.id, "gpt-5.4-mini");

        let opts = lowest_thinking_title_options(&chosen.resolve_runtime());
        assert_eq!(opts.reasoning_effort, Some(ReasoningEffort::None));
        assert!(opts.thinking.is_none());
        assert_eq!(opts.max_tokens, Some(48));

        // Mandatory reasoning model still gets lowest effort + headroom
        let mandatory_opts = lowest_thinking_title_options(&astra.resolve_runtime());
        assert_eq!(mandatory_opts.reasoning_effort, Some(ReasoningEffort::Low));
        assert_eq!(mandatory_opts.max_tokens, Some(256));
    }

    #[test]
    fn pinch_title_prefers_user_direction_without_provider_work() {
        assert_eq!(
            derive_pinch_title(
                "Old topic",
                "Previous work summary",
                Some("Verify the mobile release on a physical device")
            ),
            "Verify the mobile release on a physical"
        );
    }

    #[test]
    fn empty_pinch_context_has_a_stable_fallback() {
        assert_eq!(
            derive_pinch_title("Core audit", "", None),
            "Core audit (cont.)"
        );
        assert_eq!(derive_pinch_title("", "", None), "Continued session");
    }

    #[test]
    fn auto_replaceable_title_protects_manual_renames() {
        assert!(is_auto_replaceable_title("New Chat", "New Chat"));
        assert!(is_auto_replaceable_title("Resume game", "Resume game"));
        assert!(!is_auto_replaceable_title("SD Prototype", "Resume game"));
    }
}
