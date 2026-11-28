use anyhow::Result;
use std::time::Instant;
use tokio::sync::mpsc;
use tracing::{debug, info};

use super::super::config::CallOptions;
use super::super::core::AiClient;
use super::shared::{ensure_success_stream_response, log_request_metrics, start_sse_stream};
use crate::ai::format::google::GoogleFormat;
use crate::ai::format::FormatHandler;
use crate::ai::parsers::GoogleParser;
use crate::ai::streaming::StreamPart;
use crate::ai::transform::apply_request_body_transform;
use crate::ai::types::ModelMessage;

impl AiClient {
    /// Streaming call using Google format
    pub(super) async fn call_streaming_google(
        &self,
        messages: Vec<ModelMessage>,
        options: &CallOptions,
        call_start: Instant,
    ) -> Result<mpsc::UnboundedReceiver<StreamPart>> {
        info!("Using Google/Gemini format for {}", self.config().model);

        let format_handler = GoogleFormat::new();
        let mut contents = format_handler.convert_messages(&messages, Some(self.provider_id()));
        let prompt_sections = self.system_prompt_sections(
            &self.config().model,
            &messages,
            options.system_prompt.as_deref(),
            options.tools.as_deref(),
        );
        // Keep volatile session_context out of `systemInstruction` so Gemini 2.5+
        // implicit prefix caching stays warm across turns.
        let system_instruction = stable_google_system_instruction(&prompt_sections);
        append_google_volatile_context(&mut contents, &prompt_sections.session_context);

        let max_tokens = options.max_tokens.unwrap_or(self.config().max_tokens);

        let mut body = serde_json::json!({
            "contents": contents,
            "generationConfig": {
                "maxOutputTokens": max_tokens,
            }
        });

        if !system_instruction.is_empty() {
            body["systemInstruction"] = serde_json::json!({
                "parts": [{"text": system_instruction}]
            });
        }

        if let Some(temp) = options.temperature {
            body["generationConfig"]["temperature"] = serde_json::json!(temp);
        }

        // Sort tools deterministically — Gemini 2.5+ uses implicit prefix caching.
        if let Some(tools) = &options.tools {
            let mut sorted: Vec<_> = tools.to_vec();
            sorted.sort_by(|a, b| a.name.cmp(&b.name));
            let google_tools = format_handler.convert_tools(&sorted);
            if !google_tools.is_empty() {
                body["tools"] = serde_json::json!([{
                    "functionDeclarations": google_tools
                }]);
            }
        }
        let body = apply_request_body_transform(
            body,
            self.provider_id(),
            self.config().api_format,
            &self.config().model,
        );
        log_request_metrics(
            "google_stream",
            &prompt_sections,
            &messages,
            options.tools.as_deref(),
            options.system_prompt.is_some(),
            "implicit",
            false,
            serde_json::to_vec(&body).map_or(0, |value| value.len()),
        );

        debug!("Google request to: {}", self.config().api_url());

        let session_id = options
            .session_id
            .as_deref()
            .or(options.prompt_cache_key.as_deref());
        let request = self.build_request_with_session(&self.config().api_url(), session_id);

        info!("Sending Google format request...");
        let response = request.json(&body).send().await?;
        let response =
            ensure_success_stream_response(response, call_start, "API response", "API error")
                .await?;

        info!("Starting Google stream processing task");
        Ok(start_sse_stream(
            response,
            GoogleParser::new(),
            "Google",
            self.provider_id(),
            self.config().api_format,
            &self.config().model,
        ))
    }
}

fn stable_google_system_instruction(
    sections: &crate::ai::model_profile::SystemPromptSections,
) -> String {
    [
        sections.base_prompt.trim(),
        sections.identity_context.trim(),
        sections.project_context.trim(),
    ]
    .into_iter()
    .filter(|section| !section.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n---\n\n")
}

fn append_google_volatile_context(contents: &mut Vec<serde_json::Value>, session_context: &str) {
    let context = session_context.trim();
    if context.is_empty() {
        return;
    }
    let part = serde_json::json!({
        "text": format!("[RUNTIME SESSION CONTEXT]\n{context}\n[/RUNTIME SESSION CONTEXT]")
    });
    if let Some(last) = contents.last_mut() {
        if last.get("role").and_then(serde_json::Value::as_str) == Some("user") {
            if let Some(parts) = last
                .get_mut("parts")
                .and_then(serde_json::Value::as_array_mut)
            {
                parts.push(part);
                return;
            }
        }
    }
    contents.push(serde_json::json!({
        "role": "user",
        "parts": [part]
    }));
}

#[cfg(test)]
mod tests {
    use super::{append_google_volatile_context, stable_google_system_instruction};
    use crate::ai::model_profile::build_system_prompt_sections;
    use crate::ai::models::ApiFormat;
    use crate::ai::providers::ProviderId;
    use crate::ai::types::{Content, ModelMessage, Role};

    #[test]
    fn google_keeps_volatile_session_context_out_of_system_instruction() {
        let messages = vec![
            ModelMessage {
                role: Role::System,
                content: vec![Content::text(
                    "[PROJECT INSTRUCTIONS - AGENTS.md]\nProject rule.".to_string(),
                )],
            },
            ModelMessage {
                role: Role::System,
                content: vec![Content::text("[ENVIRONMENT]\nDate: 2026-11-27".to_string())],
            },
        ];
        let sections = build_system_prompt_sections(
            ProviderId::OpenRouter,
            ApiFormat::Google,
            "gemini-2.5-pro",
            &messages,
            None,
            &[],
        );

        let system = stable_google_system_instruction(&sections);
        assert!(system.contains("Project rule."));
        assert!(!system.contains("Date: 2026-11-27"));

        let mut contents = vec![serde_json::json!({
            "role": "user",
            "parts": [{"text": "hello"}]
        })];
        append_google_volatile_context(&mut contents, &sections.session_context);
        assert_eq!(contents.len(), 1);
        assert_eq!(contents[0]["parts"].as_array().unwrap().len(), 2);
        assert!(contents[0]["parts"][1]["text"]
            .as_str()
            .unwrap()
            .contains("Date: 2026-11-27"));
    }
}
