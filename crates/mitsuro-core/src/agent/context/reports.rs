use std::collections::HashSet;
use std::path::Path;

use tracing::warn;

use crate::agent::context_ledger::ContextLedger;
use crate::ai::types::ModelMessage;
use crate::storage::{Report, ReportStore};

use super::{open_context_database, truncate_utf8};

const MAX_KNOWLEDGE_TITLE_CHARS: usize = 160;
const MAX_REPORT_QUERY_TERMS: usize = 10;
const MAX_REPORT_SIGNAL_KEYWORDS: usize = 6;
const REPORT_QUERY_STOPWORDS: &[&str] = &[
    "about", "after", "again", "agent", "always", "because", "before", "being", "between", "could",
    "every", "finish", "first", "found", "from", "have", "into", "just", "make", "more", "need",
    "over", "please", "report", "should", "some", "that", "their", "them", "there", "these",
    "they", "this", "through", "what", "when", "with", "work",
];

/// Build context for recent reports in this project.
pub(super) fn build_report_context(
    db_path: &Path,
    project_dir: Option<&str>,
    user_id: Option<&str>,
    conversation: &[ModelMessage],
) -> String {
    let Some(db) = open_context_database(db_path, "building report context") else {
        return String::new();
    };
    let store = ReportStore::new(db);
    let reports = match store.list_reports_for_memory_reader(project_dir, user_id, None) {
        Ok(r) => r,
        Err(error) => {
            warn!(project_dir = ?project_dir, error = %error, "Failed to load reports for context");
            return String::new();
        }
    };
    if reports.is_empty() {
        return String::new();
    }

    let selection = select_reports_for_context(&reports, &build_report_relevance_terms(conversation), 5);
    if selection.reports.is_empty() {
        return String::new();
    }

    let mut lines = vec!["[RELEVANT REPORTS]".to_string()];
    for report in selection.reports {
        let summary = truncate_utf8(&report.summary, 200);
        lines.push(format!(
            "- id={} | \"{}\" ({}): {}",
            report.id,
            truncate_utf8(&report.title, MAX_KNOWLEDGE_TITLE_CHARS),
            report.created_at,
            summary
        ));
    }
    lines.push(
        "Read full content with `tool_search(action: \"execute\", tool: \"report\", arguments: {\"action\": \"read\", \"report_id\": \"...\"})`."
            .to_string(),
    );

    lines.join("\n")
}

struct ReportContextSelection<'a> {
    reports: Vec<&'a Report>,
}

fn select_reports_for_context<'a>(
    reports: &'a [Report],
    query_terms: &[String],
    limit: usize,
) -> ReportContextSelection<'a> {
    if reports.is_empty() || limit == 0 {
        return ReportContextSelection {
            reports: Vec::new(),
        };
    }

    let mut scored = reports
        .iter()
        .enumerate()
        .map(|(index, report)| (index, score_report_for_context(report, query_terms), report))
        .collect::<Vec<_>>();

    if !scored.iter().any(|(_, score, _)| *score > 0) {
        return ReportContextSelection {
            reports: Vec::new(),
        };
    }

    scored.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));

    let mut selected = Vec::new();
    for (_, _, report) in scored.iter().filter(|(_, score, _)| *score > 0) {
        if selected.len() >= limit {
            break;
        }
        selected.push(*report);
    }

    ReportContextSelection { reports: selected }
}

fn score_report_for_context(report: &Report, query_terms: &[String]) -> usize {
    if query_terms.is_empty() {
        return 0;
    }

    let title = report.title.to_lowercase();
    let summary = report.summary.to_lowercase();
    let tags = report
        .tags
        .iter()
        .map(|tag| tag.to_lowercase())
        .collect::<Vec<_>>();
    let sources = report
        .sources
        .iter()
        .map(|source| source.to_lowercase())
        .collect::<Vec<_>>();

    query_terms.iter().fold(0, |score, term| {
        let normalized = term.trim().to_lowercase();
        if normalized.is_empty() {
            return score;
        }

        let mut term_score = 0;
        if title.contains(&normalized) {
            term_score += 6;
        }
        if summary.contains(&normalized) {
            term_score += 4;
        }
        if tags.iter().any(|tag| tag.contains(&normalized)) {
            term_score += 5;
        }
        if sources.iter().any(|source| source.contains(&normalized)) {
            term_score += 3;
        }

        score + term_score
    })
}

fn build_report_relevance_terms(conversation: &[ModelMessage]) -> Vec<String> {
    let mut terms = Vec::new();

    if let Some(objective) = ContextLedger::from_conversation(conversation).latest_user_objective {
        terms.push(objective.clone());
        terms.extend(extract_report_keywords(&objective));
    }

    let mut seen = HashSet::new();
    terms.retain(|term| {
        let normalized = term.trim().to_lowercase();
        !normalized.is_empty() && seen.insert(normalized)
    });
    terms.truncate(MAX_REPORT_QUERY_TERMS);
    terms
}

fn extract_report_keywords(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter_map(|part| {
            let normalized = part.trim().to_lowercase();
            if normalized.len() < 4 || REPORT_QUERY_STOPWORDS.contains(&normalized.as_str()) {
                return None;
            }
            if seen.insert(normalized.clone()) {
                Some(normalized)
            } else {
                None
            }
        })
        .take(MAX_REPORT_SIGNAL_KEYWORDS)
        .collect()
}
