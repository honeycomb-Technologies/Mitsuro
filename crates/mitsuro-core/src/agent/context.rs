//! Context injection for the agentic loop.
//!
//! Builds plan, skills, memory, report, and project context strings that get
//! injected as system messages at the head of the conversation before each AI
//! call.

mod episodes;
mod memory;
mod plan;
mod project;
mod reports;
mod runtime_state;
mod skills;
mod workspace;

#[cfg(test)]
mod tests;

use std::path::Path;

use tokio::sync::RwLock;
use tracing::warn;

use crate::ai::model_profile::ContextKind;
use crate::ai::types::{Content, ModelMessage, Role};
use crate::skills::SkillsManager;
use crate::storage::{Database, DelegationMode, ProjectSettings, WorkMode};

pub use plan::build_plan_context;
pub use project::{build_project_context, build_subagent_project_instructions};
pub use skills::build_skills_context;
pub use workspace::build_subagent_project_context;

/// Aggregate ceiling for request-time system context assembled by this module.
pub(super) const MAX_DYNAMIC_CONTEXT_BYTES: usize = 64 * 1024;

/// Build a conversation clone with context system messages prepended.
pub fn inject_context(
    conversation: &[ModelMessage],
    db_path: &Path,
    session_id: &str,
    working_dir: &Path,
    project_dir: Option<&Path>,
    work_mode: WorkMode,
    skills_manager: &RwLock<SkillsManager>,
    model_id: Option<&str>,
    session_type: Option<&str>,
    user_id: Option<&str>,
) -> Vec<ModelMessage> {
    let is_chat = session_type == Some("chat");

    if is_chat {
        let mut injected = Vec::with_capacity(conversation.len() + 1);
        let memory_ctx = memory::build_memory_context(db_path, None, user_id, conversation);
        if !memory_ctx.is_empty() {
            injected.push(ModelMessage {
                role: Role::System,
                content: vec![Content::text(memory_ctx)],
            });
        }
        injected.extend_from_slice(conversation);
        return injected;
    }

    let workspace_ctx = workspace::build_workspace_context(working_dir, project_dir);
    let env_ctx = workspace::build_environment_context(working_dir, model_id);
    let context_project_dir = project_dir.map(|p| p.to_string_lossy().to_string());
    let memory_ctx = memory::build_memory_context(
        db_path,
        context_project_dir.as_deref(),
        user_id,
        conversation,
    );
    let episode_ctx = episodes::build_episode_context(
        db_path,
        context_project_dir.as_deref(),
        user_id,
        None,
        session_id,
        conversation,
    );
    let plan_ctx = build_plan_context(db_path, session_id, work_mode);
    let delegated_ctx = runtime_state::build_delegated_context(db_path, session_id);
    let report_ctx = reports::build_report_context(
        db_path,
        context_project_dir.as_deref(),
        user_id,
        conversation,
    );
    let skills_ctx = build_skills_context(skills_manager, project_dir.is_some());
    let project_settings = project_dir.map(ProjectSettings::load).unwrap_or_default();
    let project_context =
        project::ProjectContext::load(working_dir, project_dir, &project_settings);
    let mut injected = Vec::with_capacity(conversation.len() + 8);

    for text in [workspace_ctx, env_ctx, memory_ctx, episode_ctx] {
        if !text.is_empty() {
            injected.push(ModelMessage {
                role: Role::System,
                content: vec![Content::text(text)],
            });
        }
    }
    if !project_context.instructions.is_empty() {
        injected.push(ModelMessage {
            role: Role::System,
            content: vec![Content::text(project_context.instructions)],
        });
    }
    let delegation_mode = project_settings
        .delegation_mode
        .unwrap_or(DelegationMode::Balanced);
    injected.push(ModelMessage {
        role: Role::System,
        content: vec![Content::text(delegation_mode.prompt_contract())],
    });
    for text in [
        project_context.settings,
        plan_ctx,
        delegated_ctx,
        report_ctx,
        skills_ctx,
    ] {
        if !text.is_empty() {
            injected.push(ModelMessage {
                role: Role::System,
                content: vec![Content::text(text)],
            });
        }
    }

    bound_dynamic_context_messages(&mut injected);
    injected.extend_from_slice(conversation);
    injected
}

fn bound_dynamic_context_messages(messages: &mut Vec<ModelMessage>) {
    let total_bytes = messages
        .iter()
        .filter_map(context_message_text)
        .map(str::len)
        .sum::<usize>();
    if total_bytes <= MAX_DYNAMIC_CONTEXT_BYTES {
        return;
    }

    let mut allocation_order = (0..messages.len()).collect::<Vec<_>>();
    allocation_order.sort_by(|left, right| {
        let left_text = context_message_text(&messages[*left]).unwrap_or_default();
        let right_text = context_message_text(&messages[*right]).unwrap_or_default();
        dynamic_context_priority(right_text)
            .cmp(&dynamic_context_priority(left_text))
            .then_with(|| left.cmp(right))
    });

    let mut remaining = MAX_DYNAMIC_CONTEXT_BYTES;
    let mut retained = vec![None; messages.len()];
    let mut omitted = Vec::new();
    let mut truncated = Vec::new();
    for index in allocation_order {
        let Some(text) = context_message_text(&messages[index]) else {
            continue;
        };
        let label = context_section_label(text);
        if text.len() <= remaining {
            retained[index] = Some(text.to_string());
            remaining -= text.len();
            continue;
        }

        let marker = format!("\n[{} TRUNCATED AT AGGREGATE CONTEXT BUDGET]", label);
        if remaining > marker.len() + 256 {
            let mut bounded = truncate_utf8_bytes(text, remaining - marker.len());
            bounded.push_str(&marker);
            retained[index] = Some(bounded);
            truncated.push(label);
            remaining = 0;
        } else {
            omitted.push(label);
        }
    }

    let mut bounded_messages = Vec::with_capacity(messages.len());
    for (index, mut message) in std::mem::take(messages).into_iter().enumerate() {
        if context_message_text(&message).is_none() {
            bounded_messages.push(message);
            continue;
        }
        let Some(text) = retained[index].take() else {
            continue;
        };
        message.content = vec![Content::text(text)];
        bounded_messages.push(message);
    }
    *messages = bounded_messages;

    warn!(
        total_bytes,
        retained_bytes = MAX_DYNAMIC_CONTEXT_BYTES - remaining,
        max_bytes = MAX_DYNAMIC_CONTEXT_BYTES,
        truncated_sections = ?truncated,
        omitted_sections = ?omitted,
        "Dynamic request context exceeded its aggregate budget"
    );
}

fn context_message_text(message: &ModelMessage) -> Option<&str> {
    if message.role != Role::System || message.content.len() != 1 {
        return None;
    }
    match &message.content[0] {
        Content::Text { text, .. } => Some(text),
        _ => None,
    }
}

fn dynamic_context_priority(text: &str) -> u8 {
    ContextKind::from_text(text).budget_priority()
}

fn context_section_label(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or("CONTEXT SECTION")
        .trim_matches(['[', ']'])
        .chars()
        .take(80)
        .collect()
}

pub(super) fn truncate_utf8(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let truncated: String = s.chars().take(max_chars).collect();
    format!("{}...", truncated)
}

pub(super) fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }

    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

pub(super) fn open_context_database(db_path: &Path, context: &'static str) -> Option<Database> {
    match Database::new(db_path) {
        Ok(db) => Some(db),
        Err(error) => {
            warn!(context, db_path = %db_path.display(), error = %error, "Failed to open context database");
            None
        }
    }
}
