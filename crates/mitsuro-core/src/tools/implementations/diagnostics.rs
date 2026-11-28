//! Diagnostics tool — structured compiler/typecheck errors (`cargo`, `tsc`, `deno`).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;

use crate::tools::parse_params;
use crate::tools::registry::{Tool, ToolContext, ToolResult};

pub struct DiagnosticsTool;

const MAX_DIAGNOSTICS: usize = 100;
const DIAGNOSTICS_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Deserialize)]
struct Params {
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    include_warnings: bool,
}

fn default_kind() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiagnosticEntry {
    pub severity: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub code: Option<String>,
    pub message: String,
}

#[async_trait]
impl Tool for DiagnosticsTool {
    fn name(&self) -> &str {
        "diagnostics"
    }

    fn description(&self) -> &str {
        "Run structured compiler/typecheck diagnostics (`cargo check --message-format=json`, `tsc --noEmit`, or `deno check`) and return concise parsed file:line:col diagnostics instead of raw logs."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": ["auto", "cargo", "tsc", "deno"],
                    "description": "Toolchain to check (default 'auto' detects Cargo.toml, tsconfig.json, or deno.json)"
                },
                "package": {
                    "type": "string",
                    "description": "Optional Cargo workspace package name (passed as `-p <package>`)"
                },
                "path": {
                    "type": "string",
                    "description": "Optional workspace-relative subdirectory to run diagnostics inside"
                },
                "include_warnings": {
                    "type": "boolean",
                    "description": "Include compiler warnings in addition to errors (default false)"
                }
            },
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };

        let target_dir = match params
            .path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(rel) => match ctx.sandboxed_resolve(rel) {
                Ok(p) => p,
                Err(err) => return ToolResult::error_with_code("invalid_path", err),
            },
            None => ctx.working_dir.clone(),
        };

        let kind = if params.kind == "auto" {
            detect_toolchain(&target_dir)
        } else {
            Some(params.kind.as_str())
        };

        let Some(kind) = kind else {
            return ToolResult::error_with_code(
                "toolchain_not_detected",
                format!(
                    "Could not detect Cargo.toml, tsconfig.json, or deno.json in {}",
                    target_dir.display()
                ),
            );
        };

        match kind {
            "cargo" => {
                run_cargo_diagnostics(
                    &target_dir,
                    params.package.as_deref(),
                    params.include_warnings,
                )
                .await
            }
            "tsc" => run_tsc_diagnostics(&target_dir).await,
            "deno" => run_deno_diagnostics(&target_dir).await,
            other => ToolResult::invalid_parameters(format!(
                "Unsupported diagnostics kind '{other}'. Expected: auto, cargo, tsc, deno"
            )),
        }
    }
}

fn detect_toolchain(dir: &Path) -> Option<&'static str> {
    if dir.join("Cargo.toml").is_file() {
        Some("cargo")
    } else if dir.join("tsconfig.json").is_file() {
        Some("tsc")
    } else if dir.join("deno.json").is_file() || dir.join("deno.jsonc").is_file() {
        Some("deno")
    } else {
        None
    }
}

async fn run_cargo_diagnostics(
    dir: &Path,
    package: Option<&str>,
    include_warnings: bool,
) -> ToolResult {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(dir)
        .arg("check")
        .arg("--message-format=json")
        .arg("-j")
        .arg("4")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(pkg) = package.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.arg("-p").arg(pkg);
    }

    let output = match tokio::time::timeout(DIAGNOSTICS_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => return ToolResult::error(format!("failed to spawn cargo check: {err}")),
        Err(_) => return ToolResult::error_with_code("timeout", "cargo check timed out after 90s"),
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let diagnostics = parse_cargo_json_diagnostics(&stdout, include_warnings);
    let errors = diagnostics.iter().filter(|d| d.severity == "error").count();
    let warnings = diagnostics
        .iter()
        .filter(|d| d.severity == "warning")
        .count();

    ToolResult::success_data(json!({
        "toolchain": "cargo",
        "ok": output.status.success(),
        "error_count": errors,
        "warning_count": warnings,
        "diagnostics": diagnostics,
    }))
}

async fn run_tsc_diagnostics(dir: &Path) -> ToolResult {
    let mut cmd = Command::new("npx");
    cmd.current_dir(dir)
        .args(["--no-install", "tsc", "--noEmit", "--pretty", "false"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = match tokio::time::timeout(DIAGNOSTICS_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => return ToolResult::error(format!("failed to spawn tsc: {err}")),
        Err(_) => return ToolResult::error_with_code("timeout", "tsc timed out after 90s"),
    };

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let diagnostics = parse_tsc_diagnostics(&combined);
    let errors = diagnostics.iter().filter(|d| d.severity == "error").count();

    ToolResult::success_data(json!({
        "toolchain": "tsc",
        "ok": output.status.success(),
        "error_count": errors,
        "warning_count": 0,
        "diagnostics": diagnostics,
    }))
}

async fn run_deno_diagnostics(dir: &Path) -> ToolResult {
    let mut cmd = Command::new("deno");
    cmd.current_dir(dir)
        .args(["check", "--no-lock"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = match tokio::time::timeout(DIAGNOSTICS_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => return ToolResult::error(format!("failed to spawn deno check: {err}")),
        Err(_) => return ToolResult::error_with_code("timeout", "deno check timed out after 90s"),
    };

    let stderr = String::from_utf8_lossy(&output.stderr);
    let diagnostics: Vec<DiagnosticEntry> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("TS") || line.starts_with("error:"))
        .take(MAX_DIAGNOSTICS)
        .map(|line| DiagnosticEntry {
            severity: "error".to_string(),
            file: None,
            line: None,
            column: None,
            code: None,
            message: line.to_string(),
        })
        .collect();

    ToolResult::success_data(json!({
        "toolchain": "deno",
        "ok": output.status.success(),
        "error_count": diagnostics.len(),
        "warning_count": 0,
        "diagnostics": diagnostics,
    }))
}

pub(crate) fn parse_cargo_json_diagnostics(
    stdout: &str,
    include_warnings: bool,
) -> Vec<DiagnosticEntry> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        if out.len() >= MAX_DIAGNOSTICS {
            break;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if value.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let Some(msg) = value.get("message") else {
            continue;
        };
        let level = msg.get("level").and_then(Value::as_str).unwrap_or("");
        if level != "error" && !(include_warnings && level == "warning") {
            continue;
        }
        let message = msg
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let code = msg
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let primary_span = msg
            .get("spans")
            .and_then(Value::as_array)
            .and_then(|spans| {
                spans
                    .iter()
                    .find(|s| s.get("is_primary").and_then(Value::as_bool) == Some(true))
                    .or_else(|| spans.first())
            });
        let file = primary_span
            .and_then(|s| s.get("file_name"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let line_num = primary_span
            .and_then(|s| s.get("line_start"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let col_num = primary_span
            .and_then(|s| s.get("column_start"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());

        out.push(DiagnosticEntry {
            severity: level.to_string(),
            file,
            line: line_num,
            column: col_num,
            code,
            message,
        });
    }
    out
}

pub(crate) fn parse_tsc_diagnostics(output: &str) -> Vec<DiagnosticEntry> {
    let re = Regex::new(r"^(.+?)\((\d+),(\d+)\):\s+(error|warning)\s+(TS\d+):\s+(.+)$")
        .expect("tsc regex");
    let mut out = Vec::new();
    for line in output.lines() {
        if out.len() >= MAX_DIAGNOSTICS {
            break;
        }
        let Some(caps) = re.captures(line.trim()) else {
            continue;
        };
        out.push(DiagnosticEntry {
            severity: caps[4].to_string(),
            file: Some(caps[1].to_string()),
            line: caps[2].parse().ok(),
            column: caps[3].parse().ok(),
            code: Some(caps[5].to_string()),
            message: caps[6].to_string(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_json_and_tsc_diagnostics() {
        let cargo_sample = r#"{"reason":"compiler-message","message":{"level":"error","message":"cannot find value `x`","code":{"code":"E0425"},"spans":[{"file_name":"src/lib.rs","line_start":42,"column_start":9,"is_primary":true}]}}
{"reason":"compiler-message","message":{"level":"warning","message":"unused variable","code":null,"spans":[{"file_name":"src/lib.rs","line_start":10,"column_start":5,"is_primary":true}]}}"#;

        let errors_only = parse_cargo_json_diagnostics(cargo_sample, false);
        assert_eq!(errors_only.len(), 1);
        assert_eq!(errors_only[0].file.as_deref(), Some("src/lib.rs"));
        assert_eq!(errors_only[0].line, Some(42));
        assert_eq!(errors_only[0].code.as_deref(), Some("E0425"));

        let with_warnings = parse_cargo_json_diagnostics(cargo_sample, true);
        assert_eq!(with_warnings.len(), 2);

        let tsc_sample =
            "src/app.ts(18,5): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        let tsc = parse_tsc_diagnostics(tsc_sample);
        assert_eq!(tsc.len(), 1);
        assert_eq!(tsc[0].file.as_deref(), Some("src/app.ts"));
        assert_eq!(tsc[0].line, Some(18));
        assert_eq!(tsc[0].column, Some(5));
        assert_eq!(tsc[0].code.as_deref(), Some("TS2322"));
    }
}
