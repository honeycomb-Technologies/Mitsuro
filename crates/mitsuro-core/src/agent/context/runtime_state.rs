use std::path::Path;

use tracing::warn;

use crate::storage::DelegatedRunStore;

use super::{open_context_database, truncate_utf8};

const MAX_DELEGATED_SCOPES: usize = 6;
const MAX_DELEGATED_SCOPE_CHARS: usize = 120;
const MAX_DELEGATED_REVIEW_CHARS: usize = 240;

pub(super) fn build_delegated_context(db_path: &Path, session_id: &str) -> String {
    let Some(db) = open_context_database(db_path, "building delegated context") else {
        return String::new();
    };
    let store = DelegatedRunStore::new(db);
    let recent = match store.list_runs_for_session(session_id, 3) {
        Ok(runs) => runs,
        Err(error) => {
            warn!(session_id = %session_id, error = %error, "Failed to load delegated runs for context");
            return String::new();
        }
    };
    if recent.is_empty() {
        return String::new();
    }

    let mut lines = vec![
        "[RECENT DELEGATED RUNS]".to_string(),
        String::new(),
        "Recent delegated investigations exist for this session.".to_string(),
        "- Reuse relevant completed evidence. The `agent` tool's status action reads terminal evidence; do not poll running children.".to_string(),
        "- Continue useful independent work directly. Prior delegation does not require delegating again or replacing fresh inspection with another child.".to_string(),
        String::new(),
        "Most recent delegated runs:".to_string(),
    ];

    for run in recent {
        let scopes = if run.target_scope.is_empty() {
            "(no scope)".to_string()
        } else {
            run.target_scope
                .iter()
                .take(MAX_DELEGATED_SCOPES)
                .map(|scope| truncate_utf8(&scope.label, MAX_DELEGATED_SCOPE_CHARS))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let role = match run.role {
            crate::storage::DelegatedRunRole::Explore => "explore",
            crate::storage::DelegatedRunRole::Build => "build",
            crate::storage::DelegatedRunRole::Planner => "planner",
            crate::storage::DelegatedRunRole::Verifier => "verifier",
        };
        let review = run
            .human_review
            .as_deref()
            .unwrap_or("No finalized review was recorded.")
            .lines()
            .next()
            .unwrap_or("No finalized review was recorded.");
        lines.push(format!(
            "- {} run {} on [{}]: stage={:?}, resumable={}, semantic_review=\"{}\"",
            role,
            run.delegated_run_id,
            scopes,
            run.stage,
            run.resumable,
            truncate_utf8(review, MAX_DELEGATED_REVIEW_CHARS)
        ));
    }

    lines.join("\n")
}
