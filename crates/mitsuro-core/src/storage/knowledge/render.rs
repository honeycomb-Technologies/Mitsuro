use crate::agent::loop_events::LoopStopReason;
use crate::storage::{is_compaction_flush_memory, AgentMemory, MemoryType, Report};

use super::activity::SnapshotRunSummary;
use super::promote_report_content;

const SNAPSHOT_MAX_MEMORY_ITEMS: usize = 6;
const SNAPSHOT_MAX_REPORT_ITEMS: usize = 4;
const SNAPSHOT_MAX_RUN_ITEMS: usize = 4;
const SNAPSHOT_MAX_CONTENT_CHARS: usize = 180;

pub(super) fn build_current_snapshot_content(
    memories: &[AgentMemory],
    reports: &[Report],
    recent_runs: &[SnapshotRunSummary],
    project_dir: Option<&str>,
) -> Option<String> {
    let carry_forward = memories
        .iter()
        .filter(|memory| {
            !(is_compaction_flush_memory(memory)
                || memory.memory_type == MemoryType::Project
                    && memory.title == super::CURRENT_SNAPSHOT_TITLE)
        })
        .collect::<Vec<_>>();

    if carry_forward.is_empty() && reports.is_empty() && recent_runs.is_empty() {
        return None;
    }

    let mut sections = vec![
        "A compact summary of durable project knowledge, recent outcomes, and recent activity. Use this as orientation, then inspect the underlying memories, reports, or threads for detail.".to_string(),
    ];

    if let Some(project_dir) = project_dir {
        sections.push(format!("Scope: {}", project_dir));
    }

    sections.push(format!("Durable memories: {}", carry_forward.len()));
    sections.push(format!("Recent reports: {}", reports.len()));
    sections.push(format!("Recent runs: {}", recent_runs.len()));

    if !carry_forward.is_empty() {
        sections.push("## Carry Forward".to_string());
        for memory in carry_forward.iter().take(SNAPSHOT_MAX_MEMORY_ITEMS) {
            sections.push(format!(
                "- [{}] {}: {}",
                format_memory_kind(memory.memory_type),
                memory.title,
                truncate_utf8(&memory.content, SNAPSHOT_MAX_CONTENT_CHARS)
            ));
        }
    }

    if !recent_runs.is_empty() {
        sections.push("## Active Work".to_string());
        for run in recent_runs.iter().take(SNAPSHOT_MAX_RUN_ITEMS) {
            sections.push(format_run_summary(run));
        }
    }

    if !reports.is_empty() {
        sections.push("## Recent Reports".to_string());
        for report in reports.iter().take(SNAPSHOT_MAX_REPORT_ITEMS) {
            sections.push(format!(
                "- \"{}\" ({}): {}",
                report.title,
                report.created_at,
                truncate_utf8(&promote_report_content(report), SNAPSHOT_MAX_CONTENT_CHARS)
            ));
        }
    }
    Some(sections.join("\n"))
}

fn format_memory_kind(memory_type: MemoryType) -> &'static str {
    match memory_type {
        MemoryType::User => "User",
        MemoryType::Feedback => "Feedback",
        MemoryType::Project => "Project",
        MemoryType::Reference => "Reference",
    }
}

fn format_run_summary(run: &SnapshotRunSummary) -> String {
    let mut details = Vec::new();
    if let Some(stop_reason) = run.last_stop_reason.as_ref() {
        details.push(format!("latest stop {}", format_stop_reason(stop_reason)));
    }
    if run.awaiting_input_events > 0 {
        details.push(format!("{} awaited input", run.awaiting_input_events));
    }
    if run.provider_failures > 0 {
        details.push(format!("{} provider failures", run.provider_failures));
    }
    if run.tool_errors > 0 {
        details.push(format!("{} tool errors", run.tool_errors));
    }
    if run.tool_calls > 0 {
        details.push(format!("{} tool calls", run.tool_calls));
    }
    if details.is_empty() {
        details.push("no recent run signals".to_string());
    }
    format!(
        "- \"{}\" ({}): {}",
        run.title,
        run.updated_at,
        details.join(", ")
    )
}

fn format_stop_reason(reason: &LoopStopReason) -> &'static str {
    match reason {
        LoopStopReason::Completed => "completed",
        LoopStopReason::AwaitingInput => "awaiting input",
        LoopStopReason::Sleeping => "sleeping",
        LoopStopReason::BudgetExhausted => "budget exhausted",
        LoopStopReason::ProviderError => "provider error",
        LoopStopReason::LoopGuardTriggered => "loop guard",
        LoopStopReason::StreamIdleTimeout => "stream idle timeout",
        LoopStopReason::UserAbort => "cancelled",
        LoopStopReason::Pinched => "compacted",
        LoopStopReason::PinchFailed => "compaction failed",
    }
}

fn truncate_utf8(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    format!("{truncated}...")
}
