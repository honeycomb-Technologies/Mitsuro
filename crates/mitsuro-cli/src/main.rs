//! Mitsuro - local-first AI coding assistant
//!
//! A terminal-based AI coding assistant with:
//! - Multi-provider AI with API key authentication
//! - Single-mode Chat UI with slash commands
//! - `mitsuro serve` — unified local/remote API server with built-in scheduler
//! - `mitsuro schedules` — manage recurring background tasks

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde::{de::DeserializeOwned, Deserialize};

// Re-export core modules for TUI usage
// Crate-root re-exports so terminal modules can use `crate::agent`, etc.
pub(crate) use mitsuro_core::{acp, agent, ai, paths, plan, process, storage, tools};

mod oneshot;
mod serve;
mod skills_cmd;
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
    /// Optional one-shot prompt (runs non-interactively and streams the reply)
    #[arg(value_name = "PROMPT")]
    prompt: Option<String>,

    /// Non-interactive print mode (reads prompt arg and/or piped stdin)
    #[arg(short = 'p', long = "print")]
    print_mode: bool,

    /// Working directory for this session or one-shot run
    #[arg(short = 'C', long = "cwd")]
    cwd: Option<PathBuf>,

    /// Select a project by name or ID
    #[arg(long = "project")]
    project: Option<String>,

    /// Resume a previous thread (pass an ID, or omit to resume the latest thread)
    #[arg(
        short = 'r',
        long = "resume",
        num_args = 0..=1,
        default_missing_value = oneshot::RESUME_LATEST_SENTINEL
    )]
    resume: Option<String>,

    /// Override the AI model for this run
    #[arg(short = 'm', long = "model")]
    model: Option<String>,

    /// Run in autonomous permission mode (skip interactive tool approvals)
    #[arg(long = "yolo")]
    yolo: bool,

    /// Force local in-process execution without attaching to a persistent server
    #[arg(long = "local")]
    local: bool,

    /// Explicit Mitsuro server URL (overrides MITSURO_SERVER_URL)
    #[arg(long = "server", global = true)]
    server: Option<String>,

    /// Emit machine-readable NDJSON events in one-shot mode
    #[arg(long = "json")]
    json: bool,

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

    /// Manage projects on the running Mitsuro server
    Projects {
        #[command(subcommand)]
        command: ProjectsCommand,
    },

    /// Search and inspect threads across projects
    Threads {
        #[command(subcommand)]
        command: ThreadsCommand,
    },

    /// Manage local skills, discovery roots, and install from open Agent Skills registries
    Skills {
        #[command(subcommand)]
        command: skills_cmd::SkillsCommand,
    },

    /// Internal isolated LibRetro dock worker process (spawned by Mitsuro TUI)
    #[command(name = "__dock-retroarch", hide = true)]
    DockRetroArch {
        #[arg(long)]
        core: PathBuf,
        #[arg(long)]
        rom: PathBuf,
        #[arg(long)]
        save_dir: PathBuf,
    },
}

#[derive(Subcommand)]
enum ProjectsCommand {
    /// List configured projects
    List,
    /// Register a new project
    Add {
        /// Project display name
        name: String,
        /// Optional root path (defaults to current working directory)
        #[arg(long)]
        path: Option<PathBuf>,
        /// Optional default git branch
        #[arg(long)]
        branch: Option<String>,
    },
}

#[derive(Subcommand)]
enum ThreadsCommand {
    /// Full-text search across past threads (FTS5)
    Search {
        /// Search query
        query: String,
        /// Optional maximum hits (default 20)
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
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

fn server_url(explicit: Option<&str>) -> String {
    explicit
        .map(str::to_owned)
        .or_else(|| mitsuro_core::identity::env_var("MITSURO_SERVER_URL").ok())
        .unwrap_or_else(|| "http://localhost:3000".to_string())
        .trim_end_matches('/')
        .to_owned()
}

async fn run_schedules_command(
    command: SchedulesCommand,
    server_override: Option<&str>,
) -> Result<()> {
    let base = server_url(server_override);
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

async fn run_projects_command(
    command: ProjectsCommand,
    server_override: Option<&str>,
) -> Result<()> {
    let base = server_url(server_override);
    let client = reqwest::Client::new();
    match command {
        ProjectsCommand::List => {
            let response: mitsuro_protocol::ProjectListResponse = request_json(
                client.get(format!("{base}/api/projects")),
                "Failed to list projects",
            )
            .await?;
            if response.projects.is_empty() {
                println!("No projects configured.");
                return Ok(());
            }
            println!(
                "{:<38} {:<20} {:<8} ROOT PATH",
                "PROJECT ID", "NAME", "THREADS"
            );
            println!("{}", "-".repeat(100));
            for project in response.projects {
                println!(
                    "{:<38} {:<20} {:<8} {}",
                    truncate(&project.id, 38),
                    truncate(&project.name, 20),
                    project.thread_count,
                    project.root_path.as_deref().unwrap_or("(system)"),
                );
            }
        }
        ProjectsCommand::Add { name, path, branch } => {
            let root_path = path
                .or_else(|| std::env::current_dir().ok())
                .map(|p| p.to_string_lossy().to_string());
            let body = mitsuro_protocol::CreateProjectRequest {
                name,
                root_path,
                default_branch: branch,
                settings: None,
            };
            let created: mitsuro_protocol::ProjectDto = request_json(
                client.post(format!("{base}/api/projects")).json(&body),
                "Failed to create project",
            )
            .await?;
            println!("Project created: {} ({})", created.name, created.id);
        }
    }
    Ok(())
}

async fn run_threads_command(command: ThreadsCommand, server_override: Option<&str>) -> Result<()> {
    let base = server_url(server_override);
    let client = reqwest::Client::new();
    match command {
        ThreadsCommand::Search { query, limit } => {
            let response: mitsuro_protocol::ThreadSearchResponse = request_json(
                client
                    .get(format!("{base}/api/threads/search"))
                    .query(&[("q", query.as_str()), ("limit", &limit.to_string())]),
                "Failed to search threads",
            )
            .await?;
            if response.hits.is_empty() {
                println!("No matches for '{}'.", response.query);
                return Ok(());
            }
            for hit in response.hits {
                println!(
                    "{}  [{}]  ({})",
                    hit.session_id, hit.session_title, hit.role
                );
                println!("  {}", truncate(&hit.snippet.replace('\n', " "), 120));
            }
        }
    }
    Ok(())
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
        return run_schedules_command(command, cli.server.as_deref()).await;
    }

    if let Some(Commands::Projects { command }) = cli.command {
        return run_projects_command(command, cli.server.as_deref()).await;
    }

    if let Some(Commands::Threads { command }) = cli.command {
        return run_threads_command(command, cli.server.as_deref()).await;
    }

    if let Some(Commands::Skills { command }) = cli.command {
        let working_dir = match cli.cwd {
            Some(path) => path,
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };
        return skills_cmd::run(command, &working_dir).await;
    }

    if let Some(Commands::DockRetroArch {
        core,
        rom,
        save_dir,
    }) = cli.command
    {
        return tui_v2::plugin_dock::retroarch_worker::run_worker(core, rom, save_dir);
    }

    if cli.command.is_none() {
        if let Some(prompt) = oneshot::resolve_prompt(cli.prompt.clone(), cli.print_mode)? {
            let working_dir = match cli.cwd {
                Some(path) => path,
                None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            };
            return oneshot::run(oneshot::OneShotOptions {
                prompt,
                working_dir,
                project: cli.project,
                resume_session_id: cli.resume,
                model: cli.model,
                yolo: cli.yolo,
                local_only: cli.local,
                server_url: cli.server,
                json_output: cli.json,
            })
            .await;
        }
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
            Commands::Serve { .. }
            | Commands::Schedules { .. }
            | Commands::Projects { .. }
            | Commands::Threads { .. }
            | Commands::Skills { .. }
            | Commands::DockRetroArch { .. }
            | Commands::Update { .. },
        ) => {
            unreachable!()
        }
        None => {
            let working_dir = cli
                .cwd
                .clone()
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let resume_session_id = if cli.local {
                cli.resume
                    .as_deref()
                    .and_then(|arg| oneshot::resolve_local_resume_session(arg, &working_dir))
            } else {
                cli.resume.clone()
            };
            let options = tui_v2::TuiLaunchOptions {
                cwd: cli.cwd,
                resume_session_id,
                model: cli.model,
                yolo: cli.yolo,
                local_only: cli.local,
                server_url: cli.server.clone(),
            };
            match tui_v2::run_with_options(options).await? {
                tui_v2::TuiOutcome::Quit => {}
                tui_v2::TuiOutcome::ApplyUpdate { version } => {
                    update_cmd::apply_and_relaunch(Some(&version)).await?;
                }
            }
        }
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
    fn oneshot_schedule_target_accepts_explicit_server_before_or_after_subcommand() {
        for args in [
            [
                "mitsuro",
                "--server",
                "http://example.test/",
                "schedules",
                "list",
            ],
            [
                "mitsuro",
                "schedules",
                "list",
                "--server",
                "http://example.test/",
            ],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(server_url(cli.server.as_deref()), "http://example.test");
        }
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

    #[test]
    fn oneshot_and_resume_flags_parse_cleanly() {
        let parsed = Cli::try_parse_from([
            "mitsuro",
            "-p",
            "--cwd",
            "/tmp/repo",
            "--project",
            "mitsuro",
            "--resume",
            "--model",
            "claude-sonnet-4-6",
            "--yolo",
            "--local",
            "--json",
            "summarize recent changes",
        ])
        .expect("one-shot flags");

        assert_eq!(parsed.prompt.as_deref(), Some("summarize recent changes"));
        assert!(parsed.print_mode);
        assert_eq!(parsed.cwd, Some(PathBuf::from("/tmp/repo")));
        assert_eq!(parsed.project.as_deref(), Some("mitsuro"));
        assert_eq!(
            parsed.resume.as_deref(),
            Some(oneshot::RESUME_LATEST_SENTINEL)
        );
        assert_eq!(parsed.model.as_deref(), Some("claude-sonnet-4-6"));
        assert!(parsed.yolo);
        assert!(parsed.local);
        assert!(parsed.json);

        let projects = Cli::try_parse_from(["mitsuro", "projects", "list"]).expect("projects list");
        assert!(matches!(
            projects.command,
            Some(Commands::Projects {
                command: ProjectsCommand::List
            })
        ));

        let search = Cli::try_parse_from(["mitsuro", "threads", "search", "Liquid Glass"])
            .expect("threads search");
        assert!(matches!(
            search.command,
            Some(Commands::Threads {
                command: ThreadsCommand::Search { query, .. }
            }) if query == "Liquid Glass"
        ));

        let skills_install = Cli::try_parse_from([
            "mitsuro",
            "skills",
            "install",
            "openai/skills/skills/.curated/gh-fix-ci",
            "--project",
        ])
        .expect("skills install");
        assert!(matches!(
            skills_install.command,
            Some(Commands::Skills {
                command: skills_cmd::SkillsCommand::Install { spec, project: true, .. }
            }) if spec == "openai/skills/skills/.curated/gh-fix-ci"
        ));
    }
}
