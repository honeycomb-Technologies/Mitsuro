//! Grep tool - Search files with ripgrep (SDK-aligned)

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use std::process::Stdio;
use tokio::process::Command;

use crate::tools::registry::Tool;
use crate::tools::{parse_params, ToolContext, ToolResult};

/// Maximum allowed pattern length to prevent resource exhaustion
const MAX_PATTERN_LENGTH: usize = 1000;

pub struct GrepTool;

/// Validates a regex pattern for potential ReDoS vulnerabilities.
///
/// While ripgrep uses a DFA-based engine that is immune to catastrophic backtracking,
/// we still validate patterns to:
/// 1. Fail fast with clear error messages
/// 2. Prevent extremely long patterns from consuming memory during compilation
/// 3. Maintain defense in depth
fn validate_pattern(pattern: &str) -> Result<(), String> {
    // Check pattern length
    if pattern.len() > MAX_PATTERN_LENGTH {
        return Err(format!(
            "Pattern too long ({} chars, max {}). Consider breaking into smaller searches.",
            pattern.len(),
            MAX_PATTERN_LENGTH
        ));
    }

    // Detect nested quantifiers that could indicate problematic patterns.
    // Look for: [+*] followed by ) followed by optional ? then [+*]
    // This catches patterns like (a+)+, (a*)+, (a+)*, (a+)+?, etc.
    let bytes = pattern.as_bytes();
    let len = bytes.len();

    for i in 0..len.saturating_sub(2) {
        let a = bytes[i];
        let b = bytes[i + 1];

        // Check for quantifier followed by closing paren
        if matches!(a, b'+' | b'*') && b == b')' {
            // Check what follows the closing paren
            let next_idx = i + 2;
            if next_idx < len {
                let c = bytes[next_idx];
                // Direct quantifier after paren: +)+ or +)*
                if matches!(c, b'+' | b'*') {
                    return Err(format!(
                        "Potentially dangerous pattern: nested quantifiers near position {}. \
                         Patterns like (a+)+ or (a*)* can cause performance issues in some contexts.",
                        i
                    ));
                }
                // Non-greedy then quantifier: +)?+ or +)?*
                if c == b'?' {
                    if let Some(&d) = bytes.get(next_idx + 1) {
                        if matches!(d, b'+' | b'*') {
                            return Err(format!(
                                "Potentially dangerous pattern: nested quantifiers near position {}. \
                                 Patterns like (a+)+? can cause performance issues in some contexts.",
                                i
                            ));
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

#[derive(Deserialize)]
struct Params {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    glob: Option<String>,
    #[serde(default, rename = "type")]
    file_type: Option<String>,
    #[serde(default)]
    output_mode: Option<String>,
    #[serde(default, rename = "-i")]
    case_insensitive: Option<bool>,
    #[serde(default, rename = "-C")]
    context: Option<usize>,
    #[serde(default)]
    head_limit: Option<usize>,
}

#[async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }

    fn description(&self) -> &str {
        "Search file contents with ripgrep regex; filter by glob or type."
    }

    fn prompt(&self) -> Option<&str> {
        Some(
            r#"Use instead of shell grep/rg for file-content search. Supports ripgrep regex syntax.

Output modes: content (default), files_with_matches, count. Use head_limit to cap results and glob/type to filter files.

Use multiline:true for multi-line patterns; -C for context; -i for case-insensitive search."#,
        )
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string"
                },
                "path": {
                    "type": "string",
                    "description": "File or directory (default: cwd)"
                },
                "glob": {
                    "type": "string",
                    "description": "File glob"
                },
                "type": {
                    "type": "string",
                    "description": "Ripgrep file type"
                },
                "output_mode": {
                    "type": "string",
                    "enum": ["content", "files_with_matches", "count"]
                },
                "-i": {
                    "type": "boolean",
                    "description": "Ignore case"
                },
                "-C": {
                    "type": "integer",
                    "description": "Context lines"
                },
                "head_limit": {
                    "type": "integer",
                    "description": "Maximum matches"
                }
            },
            "required": ["pattern"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };

        // Validate pattern for ReDoS vulnerabilities
        if let Err(e) = validate_pattern(&params.pattern) {
            return ToolResult::error(e);
        }

        let output_mode = params.output_mode.as_deref().unwrap_or("content");
        let head_limit = params.head_limit.unwrap_or(100);

        let mut cmd = Command::new("rg");
        cmd.arg("--json");

        if params.case_insensitive.unwrap_or(false) {
            cmd.arg("-i");
        }

        if let Some(c) = params.context {
            cmd.arg("-C").arg(c.to_string());
        }

        if let Some(glob) = params
            .glob
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            cmd.arg("--glob").arg(glob);
        }

        if let Some(file_type) = params
            .file_type
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            cmd.arg("--type").arg(file_type);
        }

        cmd.arg("--").arg(&params.pattern);

        // Resolve and validate search path within sandbox
        match &params.path {
            Some(path) => {
                let resolved = match ctx.sandboxed_resolve(path) {
                    Ok(p) => p,
                    Err(e) => return ToolResult::error(e),
                };
                cmd.arg(&resolved);
            }
            None => {
                cmd.current_dir(&ctx.working_dir);
            }
        }

        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        match cmd.output().await {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);

                if !output.status.success() && output.status.code() != Some(1) {
                    return ToolResult::error(format!("Search failed: {}", stderr));
                }

                parse_rg_json(&stdout, output_mode, head_limit, params.context.is_some())
            }
            Err(e) => ToolResult::error(format!(
                "Failed to execute ripgrep: {}. Is 'rg' installed?",
                e
            )),
        }
    }
}

/// Parse ripgrep JSON output into SDK-compatible format
fn parse_rg_json(
    stdout: &str,
    output_mode: &str,
    head_limit: usize,
    include_context: bool,
) -> ToolResult {
    let mut matches: Vec<Value> = Vec::new();
    let mut match_count_collected = 0usize;
    let mut files_seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut file_counts: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut total_matches = 0;

    for line in stdout.lines() {
        if line.is_empty() {
            continue;
        }

        let event: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let event_type = event.get("type").and_then(|t| t.as_str()).unwrap_or("");

        if event_type == "match" {
            total_matches += 1;

            let data = match event.get("data") {
                Some(d) => d,
                None => continue,
            };

            let file = data
                .get("path")
                .and_then(|p| p.get("text"))
                .and_then(|t| t.as_str())
                .unwrap_or("");

            files_seen.insert(file.to_string());
            *file_counts.entry(file.to_string()).or_insert(0) += 1;

            // For content mode, collect match details
            if output_mode == "content" && match_count_collected < head_limit {
                match_count_collected += 1;
                let line_number = data.get("line_number").and_then(|n| n.as_u64());
                let line_text = data
                    .get("lines")
                    .and_then(|l| l.get("text"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .trim_end();

                let mut match_obj = json!({
                    "file": file,
                    "line": line_text
                });

                if let Some(ln) = line_number {
                    match_obj["line_number"] = json!(ln);
                }

                matches.push(match_obj);
            }
        } else if event_type == "context"
            && include_context
            && output_mode == "content"
            && match_count_collected <= head_limit
        {
            let Some(data) = event.get("data") else {
                continue;
            };
            let file = data
                .get("path")
                .and_then(|p| p.get("text"))
                .and_then(|t| t.as_str())
                .unwrap_or("");
            let line_number = data.get("line_number").and_then(|n| n.as_u64());
            let line_text = data
                .get("lines")
                .and_then(|l| l.get("text"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim_end();
            let mut context_obj = json!({
                "file": file,
                "line": line_text,
                "context": true
            });
            if let Some(ln) = line_number {
                context_obj["line_number"] = json!(ln);
            }
            matches.push(context_obj);
        }
    }

    // Build output based on mode
    let output = match output_mode {
        "files_with_matches" => {
            let files: Vec<String> = files_seen.into_iter().take(head_limit).collect();
            let count = files.len();
            json!({
                "files": files,
                "count": count
            })
        }
        "count" => {
            let counts: Vec<Value> = file_counts
                .into_iter()
                .take(head_limit)
                .map(|(file, count)| json!({"file": file, "count": count}))
                .collect();
            json!({
                "counts": counts,
                "total": total_matches
            })
        }
        _ => {
            // content mode (default)
            json!({
                "matches": matches,
                "total_matches": total_matches
            })
        }
    };

    ToolResult::success_data(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_pattern_accepts_normal_patterns() {
        assert!(validate_pattern("hello").is_ok());
        assert!(validate_pattern("foo.*bar").is_ok());
        assert!(validate_pattern(r"\d+").is_ok());
        assert!(validate_pattern("[a-z]+").is_ok());
        assert!(validate_pattern("(foo)+").is_ok());
        assert!(validate_pattern("(bar)*").is_ok());
        assert!(validate_pattern("a+b+c+").is_ok());
    }

    #[test]
    fn test_validate_pattern_rejects_nested_quantifiers() {
        assert!(validate_pattern("(a+)+").is_err());
        assert!(validate_pattern("(a*)*").is_err());
        assert!(validate_pattern("(a+)*").is_err());
        assert!(validate_pattern("(a*)+").is_err());
        assert!(validate_pattern("(a+)+?").is_err());
        assert!(validate_pattern("([a-z]+)+").is_err());
    }

    #[test]
    fn test_validate_pattern_rejects_long_patterns() {
        let pattern_999 = "a".repeat(999);
        assert!(validate_pattern(&pattern_999).is_ok());
        let pattern_1001 = "a".repeat(1001);
        assert!(validate_pattern(&pattern_1001).is_err());
    }

    #[test]
    fn test_validate_pattern_error_messages() {
        let result = validate_pattern("(a+)+");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("nested quantifiers"));

        let long_pattern = "x".repeat(1500);
        let result = validate_pattern(&long_pattern);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("1500 chars"));
    }

    fn ripgrep_is_available() -> bool {
        std::process::Command::new("rg")
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    #[tokio::test]
    async fn empty_optional_filters_are_omitted() {
        if !ripgrep_is_available() {
            eprintln!("skipping grep filter test: ripgrep (rg) is not installed");
            return;
        }

        let result = GrepTool
            .execute(
                json!({
                    "pattern": "Grep tool",
                    "path": "src/tools/implementations/grep.rs",
                    "glob": "   ",
                    "type": ""
                }),
                &ToolContext {
                    working_dir: std::env::current_dir().expect("current directory"),
                    ..Default::default()
                },
            )
            .await;

        assert!(!result.is_error, "{}", result.output);
    }
}
