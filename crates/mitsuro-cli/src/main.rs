//! Mitsuro - local-first AI coding assistant
//!
//! A terminal-based AI coding assistant with:
//! - Multi-provider AI with API key authentication
//! - Single-mode Chat UI with slash commands
//! - `mitsuro serve` — unified local/remote API server with built-in scheduler
//! - `mitsuro schedules` — manage recurring background tasks

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde::{de::DeserializeOwned, Deserialize};

// Re-export core modules for TUI usage
// Crate-root re-exports so terminal modules can use `crate::agent`, etc.
pub(crate) use mitsuro_core::{acp, agent, ai, paths, plan, process, storage, tools};

mod serve;
mod tui_support;
mod tui_v2;
mod update_cmd;

/// Mitsuro - AI Coding Assistant
#[derive(Parser)]
#[command(name = "mitsuro")]
#[command(
    about = "Mitsuro, a local-first AI coding assistant",
    long_about = None,
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run as ACP (Agent Client Protocol) server
    ///
    /// Mitsuro runs as an ACP-compatible Agent that communicates
    /// via JSON-RPC over stdin/stdout. This mode is used when Mitsuro is
    /// spawned by an ACP-compatible editor (Zed, Neovim, etc.).
    ///
    /// Uses credentials from TUI configuration, or override with env vars:
    /// - MITSURO_PROVIDER + MITSURO_API_KEY (+ optional MITSURO_MODEL)
    /// - Or provider-specific: ANTHROPIC_API_KEY, OPENROUTER_API_KEY, etc.
    Acp,

    /// Start the Mitsuro API server and background scheduler
    Serve {
        /// Port to listen on
        #[arg(short, long, default_value_t = 3000)]
        port: u16,
        /// Run as the persistent loopback companion for native desktop clients
        #[arg(long)]
        desktop_managed: bool,
    },

    /// Check for or apply a Mitsuro release update
    Update {
        /// Download the latest release and replace this install
        #[arg(long)]
        apply: bool,
        /// Install this version instead of GitHub latest (for example 0.9.23)
        #[arg(long)]
        version: Option<String>,
    },

    /// Manage recurring background schedules on the running Mitsuro server
    Schedules {
        #[command(subcommand)]
        command: SchedulesCommand,
    },
}

#[derive(Subcommand)]
enum SchedulesCommand {
    /// List configured schedules
    List,
    /// Trigger an immediate background run for a schedule
    Run {
        /// Schedule ID
        id: String,
    },
    /// Pause a schedule
    Pause {
        /// Schedule ID
        id: String,
    },
    /// Resume a paused schedule
    Resume {
        /// Schedule ID
        id: String,
    },
    /// Delete a schedule
    Delete {
        /// Schedule ID
        id: String,
    },
}

#[derive(Debug, Deserialize)]
struct ScheduleListResponse {
    schedules: Vec<mitsuro_core::storage::Schedule>,
}

#[derive(Debug, Deserialize)]
struct RunScheduleResponse {
    session_id: String,
}

fn server_url() -> String {
    mitsuro_core::identity::env_var("MITSURO_SERVER_URL")
        .unwrap_or_else(|_| "http://localhost:3000".to_string())
}

async fn run_schedules_command(command: SchedulesCommand) -> Result<()> {
    let base = server_url();
    let client = reqwest::Client::new();

    match command {
        SchedulesCommand::List => {
            let response: ScheduleListResponse = request_json(
                client.get(format!("{base}/api/schedules")),
                "Failed to list schedules",
            )
            .await?;
            print_schedules(&response.schedules);
        }
        SchedulesCommand::Run { id } => {
            let response: RunScheduleResponse = request_json(
                client.post(format!("{base}/api/schedules/{id}/run")),
                "Failed to trigger schedule",
            )
            .await?;
            println!("Triggered schedule {id}");
            println!("  Session: {}", response.session_id);
        }
        SchedulesCommand::Pause { id } => {
            let _: serde_json::Value = request_json(
                client.post(format!("{base}/api/schedules/{id}/pause")),
                "Failed to pause schedule",
            )
            .await?;
            println!("Paused schedule {id}");
        }
        SchedulesCommand::Resume { id } => {
            let _: serde_json::Value = request_json(
                client.post(format!("{base}/api/schedules/{id}/resume")),
                "Failed to resume schedule",
            )
            .await?;
            println!("Resumed schedule {id}");
        }
        SchedulesCommand::Delete { id } => {
            request_empty(
                client.delete(format!("{base}/api/schedules/{id}")),
                "Failed to delete schedule",
            )
            .await?;
            println!("Deleted schedule {id}");
        }
    }

    Ok(())
}

async fn request_json<T>(request: reqwest::RequestBuilder, context: &str) -> Result<T>
where
    T: DeserializeOwned,
{
    let response = request.send().await.with_context(|| context.to_string())?;
    let response = ensure_success(response).await?;
    response
        .json::<T>()
        .await
        .with_context(|| format!("{context}: failed to parse response"))
}

async fn request_empty(request: reqwest::RequestBuilder, context: &str) -> Result<()> {
    let response = request.send().await.with_context(|| context.to_string())?;
    let _ = ensure_success(response).await?;
    Ok(())
}

async fn ensure_success(response: reqwest::Response) -> Result<reqwest::Response> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    anyhow::bail!("Server returned {status}: {text}");
}

fn print_schedules(schedules: &[mitsuro_core::storage::Schedule]) {
    if schedules.is_empty() {
        println!("No schedules configured.");
        return;
    }

    println!(
        "{:<38} {:<10} {:<24} {:<36}",
        "SCHEDULE ID", "STATUS", "NEXT FIRE", "TITLE"
    );
    println!("{}", "-".repeat(112));
    for schedule in schedules {
        println!(
            "{:<38} {:<10} {:<24} {:<36}",
            schedule.id,
            schedule.status.as_str(),
            truncate(schedule.next_fire_at.as_deref().unwrap_or("-"), 24),
            truncate(&schedule.title, 36),
        );
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    let char_count = value.chars().count();
    if char_count <= max_chars {
        return value.to_string();
    }
    let truncated: String = value.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{truncated}...")
}

/// Restore terminal state - called on panic or unexpected exit
fn restore_terminal() {
    use std::io::Write;

    use crossterm::{
        event::DisableMouseCapture,
        execute,
        terminal::{disable_raw_mode, LeaveAlternateScreen},
    };
    let _ = disable_raw_mode();
    let _ = execute!(std::io::stdout(), LeaveAlternateScreen, DisableMouseCapture);
    let _ = std::io::stdout().flush();
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Some(Commands::Update { apply, version }) = &cli.command {
        return update_cmd::run(*apply, version.clone()).await;
    }

    if let Some(Commands::Serve {
        port,
        desktop_managed,
    }) = cli.command
    {
        return serve::run(port, desktop_managed).await;
    }

    if let Some(Commands::Schedules { command }) = cli.command {
        return run_schedules_command(command).await;
    }

    // Set up panic hook to restore terminal state (TUI/ACP modes)
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        original_hook(panic_info);
    }));

    // Initialize logging to file (not stdout/stderr which would mess up TUI)
    let log_dir = paths::logs_dir();
    if let Err(e) = std::fs::create_dir_all(&log_dir) {
        eprintln!("Failed to create log directory: {}", e);
    }

    #[cfg(unix)]
    let null_device = "/dev/null";
    #[cfg(windows)]
    let null_device = "NUL";

    let log_file = match std::fs::File::create(log_dir.join("mitsuro.log")) {
        Ok(file) => file,
        Err(e) => {
            eprintln!(
                "Failed to create log file: {}, falling back to null device",
                e
            );
            match std::fs::File::create(null_device) {
                Ok(file) => file,
                Err(e) => {
                    eprintln!(
                        "Failed to create null device {}: {}, logging disabled",
                        null_device, e
                    );
                    return Err(e.into());
                }
            }
        }
    };

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive(tracing::Level::INFO.into()),
        )
        .with_writer(std::sync::Mutex::new(log_file))
        .with_ansi(false)
        .init();

    // Apply any pending update before starting TUI
    match mitsuro_core::updater::apply_pending_update() {
        Ok(Some(version)) => tracing::info!("Applied pending update to v{}", version),
        Ok(None) => {}
        Err(error) => tracing::warn!("Pending update was not applied: {}", error),
    }

    match cli.command {
        Some(Commands::Acp) => {
            tracing::info!("Starting Mitsuro in ACP server mode");
            let server = acp::AcpServer::new()?;
            server.run().await?;
        }
        Some(
            Commands::Serve { .. } | Commands::Schedules { .. } | Commands::Update { .. },
        ) => {
            unreachable!()
        }
        None => match tui_v2::run().await? {
            tui_v2::TuiOutcome::Quit => {}
            tui_v2::TuiOutcome::ApplyUpdate { version } => {
                update_cmd::apply_and_relaunch(Some(&version)).await?;
            }
        },
    }

    Ok(())
}

#[cfg(test)]
mod cli_contract_tests {
    use super::*;

    #[test]
    fn canonical_cli_exposes_the_package_version() {
        let version = match Cli::try_parse_from(["mitsuro", "--version"]) {
            Ok(_) => panic!("Clap must return DisplayVersion for --version"),
            Err(error) => error,
        };
        assert_eq!(version.kind(), clap::error::ErrorKind::DisplayVersion);
        assert_eq!(
            version.to_string().trim(),
            format!("mitsuro {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn serve_accepts_explicit_desktop_managed_mode() {
        let parsed =
            Cli::try_parse_from(["mitsuro", "serve", "--desktop-managed", "--port", "4123"])
                .expect("desktop-managed serve arguments");

        assert!(matches!(
            parsed.command,
            Some(Commands::Serve {
                port: 4123,
                desktop_managed: true,
            })
        ));
    }

    #[test]
    fn schedules_subcommand_parses_list_and_run() {
        let list = Cli::try_parse_from(["mitsuro", "schedules", "list"]).expect("schedules list");
        assert!(matches!(
            list.command,
            Some(Commands::Schedules {
                command: SchedulesCommand::List
            })
        ));

        let run =
            Cli::try_parse_from(["mitsuro", "schedules", "run", "sched-1"]).expect("schedules run");
        assert!(matches!(
            run.command,
            Some(Commands::Schedules {
                command: SchedulesCommand::Run { id }
            }) if id == "sched-1"
        ));
    }
}
