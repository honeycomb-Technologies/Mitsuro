//! Mitsuro TUI v2.
//!
//! Terminal presentation and typed adapters to the shared agent runtime.

mod app;
mod components;
mod input;
mod layout;
mod model;
mod motion;
pub(crate) mod plugin_dock;
mod presentation;
mod projection;
mod render;
mod server_bridge;
mod services;
mod terminal;

#[cfg(test)]
mod test_support;

use std::path::PathBuf;

use anyhow::Result;

/// Startup options passed from CLI flags into the interactive TUI.
#[derive(Debug, Clone, Default)]
pub struct TuiLaunchOptions {
    pub cwd: Option<PathBuf>,
    pub resume_session_id: Option<String>,
    pub model: Option<String>,
    pub yolo: bool,
    pub local_only: bool,
    pub server_url: Option<String>,
}

/// How the TUI finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiOutcome {
    Quit,
    ApplyUpdate { version: String },
}

/// Run the terminal interface with default startup options.
#[allow(dead_code)]
pub async fn run() -> Result<TuiOutcome> {
    run_with_options(TuiLaunchOptions::default()).await
}

/// Run the terminal interface with explicit CLI startup options.
pub async fn run_with_options(options: TuiLaunchOptions) -> Result<TuiOutcome> {
    app::run_with_options(options).await
}
