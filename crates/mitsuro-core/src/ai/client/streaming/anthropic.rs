use anyhow::Result;
use serde_json::Value;
use std::time::Instant;
use tokio::sync::mpsc;
use tracing::{debug, info};

use super::super::config::{anthropic_prompt_cache_control, CallOptions};
use super::super::core::AiClient;
use super::shared::{ensure_success_stream_response, log_request_metrics, start_sse_stream};
use crate::ai::format::anthropic::AnthropicFormat;
use crate::ai::format::FormatHandler;
use crate::ai::model_profile::SystemPromptSections;
use crate::ai::parsers::AnthropicParser;
use crate::ai::providers::{ProviderCapabilities, ProviderId, ReasoningControl};
use crate::ai::reasoning::ReasoningConfig;
use crate::ai::streaming::StreamPart;
use crate::ai::transform::apply_request_body_transform;
use crate::ai::types::{ModelMessage, Usage};
use crate::ai::usage::parse_anthropic_usage;

impl AiClient {
    /// Build an Anthropic Messages request body shared between live streaming
    /// turns and 1-token prompt-cache keepalive probes so both emit an exact
    /// byte-for-byte `tools -> system -> messages` cache prefix.
    pub(crate) fn build_anthropic_messages_body(
        &self,
        messages: &[ModelMessage],
        options: &CallOptions,
        max_tokens_override: Option<u32>,
        stream: bool,
    ) -> (Value, SystemPromptSections, bool) {
        let format_handler = AnthropicFormat::new();
        let mut anthropic_messages =
            format_handler.convert_messages(messages, Some(self.provider_id()));
        let prompt_sections = self.system_prompt_sections(
            &self.config().model,
            messages,
            options.system_prompt.as_deref(),
            options.tools.as_deref(),
        );
        // Determine max_tokens based on reasoning format
        let fallback_tokens = options.max_tokens.unwrap_or(self.config().max_tokens) as u32;
        let legacy_thinking = options.thinking.is_some();
        let active_reasoning_format = legacy_thinking
            .then_some(options.reasoning_format)
            .flatten();
        let max_tokens = max_tokens_override.unwrap_or_else(|| {
            ReasoningConfig::max_tokens_for_format(
                active_reasoning_format,
                fallback_tokens,
                legacy_thinking,
            )
        });

        let is_anthropic_oauth = self.provider_id() == ProviderId::Anthropic
            && crate::auth::is_anthropic_oauth_token(self.api_key());

        // Gate caching on both the caller's flag AND the provider's capability.
        // `enable_caching` defaults to true for all providers, but only Anthropic
        // actually supports cache_control blocks. Sending them to MiniMax, Z.ai,
        // etc. may cause errors since they use Anthropic format but don't support caching.
        let provider_caps = ProviderCapabilities::for_provider(self.provider_id());
        let cache_control = anthropic_prompt_cache_control(options, self.provider_id());
        let use_caching = cache_control.is_some();

        // Keep volatile session_context OUT of `body["system"]` when caching is
        // enabled: Anthropic evaluates prefix caches across `tools -> system -> messages`,
        // so mutating `system` before `messages[0]` invalidates the entire conversation
        // history cache on every turn. Place volatile session context at the tail of
        // `messages` (matching OpenAI Responses/Codex) and place a single cache
        // breakpoint on the final stable system block to stay well under Anthropic's
        // 4-breakpoint limit even with OAuth + top-level auto-caching.
        let system_value = if let Some(cache_control) = cache_control.as_ref() {
            let mut system_blocks: Vec<Value> = Vec::new();

            if is_anthropic_oauth {
                system_blocks.push(serde_json::json!({
                    "type": "text",
                    "text": "You are Claude Code, Anthropic's official CLI for Claude."
                }));
            }

            if !prompt_sections.base_prompt.is_empty() {
                system_blocks.push(serde_json::json!({
                    "type": "text",
                    "text": prompt_sections.base_prompt.as_str()
                }));
            }

            if !prompt_sections.identity_context.is_empty() {
                system_blocks.push(serde_json::json!({
                    "type": "text",
                    "text": prompt_sections.identity_context.as_str()
                }));
                debug!(
                    "Hive identity block added ({} chars, cached)",
                    prompt_sections.identity_context.len()
                );
            }

            if !prompt_sections.project_context.is_empty() {
                system_blocks.push(serde_json::json!({
                    "type": "text",
                    "text": prompt_sections.project_context.as_str()
                }));
                debug!(
                    "Project context block added ({} chars, cached)",
                    prompt_sections.project_context.len()
                );
            }

            if let Some(last_stable) = system_blocks.last_mut().and_then(Value::as_object_mut) {
                last_stable.insert("cache_control".to_string(), cache_control.clone());
            }

            if !prompt_sections.session_context.is_empty() {
                append_volatile_session_context(
                    &mut anthropic_messages,
                    prompt_sections.session_context.as_str(),
                );
                debug!(
                    "Session context appended to trailing user turn ({} chars, preserving prefix cache)",
                    prompt_sections.session_context.len()
                );
            }

            debug!("System prompt split into cache-optimized blocks");
            (!system_blocks.is_empty()).then_some(Value::Array(system_blocks))
        } else {
            let system = prompt_sections.combined();
            (!system.is_empty()).then_some(Value::String(system))
        };

        // Ensure non-streaming keepalive requests always end on a valid `user` turn
        // without altering any earlier cached message blocks.
        if !stream {
            let ends_with_user = anthropic_messages
                .last()
                .and_then(|msg| msg.get("role"))
                .and_then(Value::as_str)
                == Some("user");
            if !ends_with_user {
                anthropic_messages.push(serde_json::json!({
                    "role": "user",
                    "content": [{ "type": "text", "text": "." }]
                }));
            }
        }

        // Build request body
        let mut body = serde_json::json!({
            "model": self.config().model,
            "messages": anthropic_messages,
            "max_tokens": max_tokens,
            "stream": stream,
        });
        if let Some(system) = system_value {
            body["system"] = system;
        }

        // Temperature incompatible with reasoning - only add if reasoning is off
        let reasoning_enabled = options.thinking.is_some();
        if !reasoning_enabled {
            if let Some(temp) = options.temperature {
                body["temperature"] = serde_json::json!(temp);
            }
        }

        // Build tools array — sorted deterministically by name.
        // Tool ordering is part of the cached prefix. Non-deterministic ordering
        // (e.g., from HashMap iteration) silently breaks the cache between turns.
        let mut all_tools: Vec<Value> = Vec::new();

        if let Some(tools) = &options.tools {
            let mut sorted_tools: Vec<_> = tools.iter().collect();
            sorted_tools.sort_by(|a, b| a.name.cmp(&b.name));
            for tool in sorted_tools {
                all_tools.push(serde_json::json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.input_schema,
                }));
            }
        }

        // Add server-executed tools based on provider capabilities
        self.add_server_tools(&mut all_tools, &mut body, options, &provider_caps);

        // Add all tools to body — no manual cache breakpoint needed,
        // auto-caching handles the last-block breakpoint automatically.
        if !all_tools.is_empty() {
            body["tools"] = Value::Array(all_tools);
        }

        // Enable auto-caching at the request level.
        // The API automatically places a cache breakpoint on the last cacheable
        // block in the request, so we don't need to manually navigate JSON to
        // find the last tool or last message. Block-level breakpoints on system
        // prompt blocks above still work alongside auto-caching for the static prefix.
        if let Some(cache_control) = cache_control {
            body["cache_control"] = cache_control;
            debug!("Auto-caching enabled at request level");
        }

        // Add reasoning/thinking config
        self.add_reasoning_config(&mut body, options, reasoning_enabled);

        // Add context management
        self.add_context_management(&mut body, options);

        // Add provider-specific parameters
        self.add_provider_params(&mut body, reasoning_enabled);
        if let Some(service_tier) = options.service_tier_for_provider(self.provider_id()) {
            body["service_tier"] = serde_json::json!(service_tier);
        }
        if options.uses_anthropic_fast_mode(self.provider_id()) {
            body["speed"] = serde_json::json!("fast");
        }
        let body = apply_request_body_transform(
            body,
            self.provider_id(),
            self.config().api_format,
            &self.config().model,
        );
        (body, prompt_sections, use_caching)
    }

    /// Send a 1-token non-streaming keepalive request matching the live
    /// Anthropic streaming prefix to refresh the 5-minute ephemeral prompt cache.
    pub async fn warm_anthropic_prompt_cache(
        &self,
        messages: &[ModelMessage],
        options: &CallOptions,
    ) -> Result<Option<Usage>> {
        let canonical = self.canonical_call_options(&self.config().model, options);
        if !crate::ai::client::config::supports_anthropic_cache_keepalive(
            self.provider_id(),
            self.config().api_format,
            &canonical,
        ) {
            return Ok(None);
        }
        if canonical.thinking.is_some()
            && canonical.reasoning_control != Some(ReasoningControl::AnthropicAdaptive)
            && self.provider_id() == ProviderId::Anthropic
        {
            return Ok(None);
        }

        let (body, _, _) = self.build_anthropic_messages_body(messages, &canonical, Some(1), false);
        let beta_headers = self.build_beta_headers(&canonical);
        let session_id = canonical
            .session_id
            .as_deref()
            .or(canonical.prompt_cache_key.as_deref());
        let request = self.build_request_with_beta_and_session(
            &self.config().api_url(),
            &beta_headers,
            session_id,
        );

        debug!(
            provider = %self.provider_id(),
            model = %self.config().model,
            "Sending 1-token Anthropic prompt-cache keepalive"
        );
        let response = request.json(&body).send().await?;
        let response = self.handle_error_response(response).await?;
        let json: Value = response.json().await?;
        Ok(parse_anthropic_usage(&json))
    }

    /// Streaming call using Anthropic format
    pub(super) async fn call_streaming_anthropic(
        &self,
        messages: Vec<ModelMessage>,
        options: &CallOptions,
        call_start: Instant,
    ) -> Result<mpsc::UnboundedReceiver<StreamPart>> {
        let (body, prompt_sections, use_caching) =
            self.build_anthropic_messages_body(&messages, options, None, true);
        log_request_metrics(
            "anthropic_stream",
            &prompt_sections,
            &messages,
            options.tools.as_deref(),
            options.system_prompt.is_some(),
            if use_caching { "ephemeral" } else { "none" },
            false,
            serde_json::to_vec(&body).map_or(0, |value| value.len()),
        );

        debug!("Calling {} API with streaming", self.provider_id());

        // Build beta headers
        let beta_headers = self.build_beta_headers(options);
        let session_id = options
            .session_id
            .as_deref()
            .or(options.prompt_cache_key.as_deref());
        let request = self.build_request_with_beta_and_session(
            &self.config().api_url(),
            &beta_headers,
            session_id,
        );

        // Send request
        info!("Sending API request...");
        let response = request.json(&body).send().await?;
        let response =
            ensure_success_stream_response(response, call_start, "API response", "API error")
                .await?;

        info!("Starting Anthropic stream processing task");
        Ok(start_sse_stream(
            response,
            AnthropicParser::new(),
            "Anthropic",
            self.provider_id(),
            self.config().api_format,
            &self.config().model,
        ))
    }
}

fn append_volatile_session_context(messages: &mut Vec<Value>, session_context: &str) {
    let block = serde_json::json!({
        "type": "text",
        "text": format!("[RUNTIME SESSION CONTEXT]\n{session_context}\n[/RUNTIME SESSION CONTEXT]")
    });
    if let Some(last) = messages.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some("user") {
            match last.get_mut("content") {
                Some(Value::Array(blocks)) => {
                    blocks.push(block);
                    return;
                }
                Some(Value::String(existing)) => {
                    let prev = std::mem::take(existing);
                    last["content"] = serde_json::json!([
                        { "type": "text", "text": prev },
                        block
                    ]);
                    return;
                }
                _ => {}
            }
        }
    }
    messages.push(serde_json::json!({
        "role": "user",
        "content": [block]
    }));
}
