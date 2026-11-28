//! `mitsuro skills` CLI commands for inspecting, toggling, browsing, and
//! installing Agent Skills (`agentskills.io` / `openai/skills` / `skills.sh` / GitHub).

use std::collections::HashSet;
use std::path::Path;

use anyhow::Result;
use clap::Subcommand;
use mitsuro_core::skills::{
    install_skill_from_spec, list_openai_registry, parse_install_spec, search_skills_sh,
    SkillSource, SkillWriteScope, SkillsManager,
};

#[derive(Subcommand)]
pub enum SkillsCommand {
    /// List discovered skills across Mitsuro, Agents, Codex, Claude, OpenCode, and Pi roots
    List {
        /// Optional origin filter (e.g. mitsuro, agents, codex, claude, opencode, pi)
        #[arg(long)]
        origin: Option<String>,
        /// Show only enabled skills
        #[arg(long)]
        enabled_only: bool,
    },
    /// Show skill discovery roots and mute status
    Roots,
    /// Browse the open Agent Skills catalog (openai/skills .curated / .experimental)
    Browse {
        /// Browse experimental skills instead of curated skills
        #[arg(long)]
        experimental: bool,
    },
    /// Search the public skills.sh Agent Skills directory
    Search {
        /// Search query
        query: String,
    },
    /// Install a skill from openai/skills, skills.sh, or any GitHub owner/repo path or URL
    Install {
        /// Curated skill name, experimental:<name>, owner/repo@skill, owner/repo/path, or GitHub tree URL
        spec: String,
        /// Install into the current project's .mitsuro/skills instead of ~/.mitsuro/skills
        #[arg(long)]
        project: bool,
        /// Overwrite an existing skill directory with the same name
        #[arg(long)]
        force: bool,
    },
    /// Enable a skill in global or project policy
    Enable {
        name: String,
        #[arg(long)]
        project: bool,
    },
    /// Disable a skill from passive system-prompt advertising
    Disable {
        name: String,
        #[arg(long)]
        project: bool,
    },
    /// Mute an entire discovery origin (e.g. claude, codex)
    MuteRoot {
        origin: String,
        #[arg(long)]
        project: bool,
    },
    /// Unmute a previously muted discovery origin
    UnmuteRoot {
        origin: String,
        #[arg(long)]
        project: bool,
    },
}

pub async fn run(command: SkillsCommand, working_dir: &Path) -> Result<()> {
    let mut manager = SkillsManager::with_defaults(working_dir);
    match command {
        SkillsCommand::List {
            origin,
            enabled_only,
        } => {
            let skills = manager.list_skills();
            let mut shown = 0usize;
            for skill in skills {
                if enabled_only && !skill.enabled {
                    continue;
                }
                if let Some(ref wanted) = origin {
                    if !skill.origin.eq_ignore_ascii_case(wanted) {
                        continue;
                    }
                }
                let state = if skill.enabled {
                    skill.permission.as_str()
                } else {
                    "disabled"
                };
                let scope = match skill.source {
                    SkillSource::Project => "project",
                    SkillSource::Global => "global",
                    SkillSource::Package => "package",
                };
                println!(
                    "{:<34} [{:<8} {:<7}] {:<8} {}",
                    skill.name, skill.origin, scope, state, skill.description
                );
                shown += 1;
            }
            if shown == 0 {
                println!("No matching skills found.");
            } else {
                println!("\n{shown} skill(s) shown. Invoke any skill in TUI with /<name>.");
            }
        }
        SkillsCommand::Roots => {
            for origin in manager.list_origins() {
                let status = if origin.root_enabled {
                    "active"
                } else {
                    "muted"
                };
                println!(
                    "{:<12} {:>3}/{:<3} enabled  ({})",
                    origin.origin, origin.enabled_skills, origin.total_skills, status
                );
            }
        }
        SkillsCommand::Browse { experimental } => {
            let installed: HashSet<String> = manager
                .list_skills()
                .into_iter()
                .map(|skill| skill.name)
                .collect();
            let client = reqwest::Client::new();
            let entries = list_openai_registry(&client, experimental, &installed).await?;
            let label = if experimental {
                "openai/skills (.experimental)"
            } else {
                "openai/skills (.curated)"
            };
            println!("Skills from {label}:");
            for (idx, entry) in entries.iter().enumerate() {
                let mark = if entry.installed { " (installed)" } else { "" };
                println!("  {:>2}. {}{}", idx + 1, entry.name, mark);
            }
            println!("\nInstall with: mitsuro skills install <name>");
        }
        SkillsCommand::Search { query } => {
            let installed: HashSet<String> = manager
                .list_skills()
                .into_iter()
                .map(|skill| skill.name)
                .collect();
            let client = reqwest::Client::new();
            let entries = search_skills_sh(&client, &query, &installed).await?;
            if entries.is_empty() {
                println!("No skills found for '{query}'.");
            } else {
                for entry in entries {
                    let mark = if entry.installed { " [installed]" } else { "" };
                    println!(
                        "{:<30} {:<30}{}  {}",
                        entry.name, entry.repo, mark, entry.description
                    );
                }
                println!("\nInstall with: mitsuro skills install <owner>/<repo>@<name>");
            }
        }
        SkillsCommand::Install {
            spec,
            project,
            force,
        } => {
            let parsed = parse_install_spec(&spec)?;
            let scope = if project {
                SkillWriteScope::Project
            } else {
                SkillWriteScope::Global
            };
            let client = reqwest::Client::new();
            let report =
                install_skill_from_spec(&client, &mut manager, &parsed, scope, force).await?;
            println!(
                "Installed skill '{}' from {} ({} files) -> {}",
                report.name,
                report.source_repo,
                report.files_written,
                report.install_dir.display()
            );
            println!("Invoke in Mitsuro TUI with /{}", report.name);
        }
        SkillsCommand::Enable { name, project } => {
            let scope = if project {
                SkillWriteScope::Project
            } else {
                SkillWriteScope::Global
            };
            manager.set_skill_enabled_in_scope(&name, true, scope)?;
            println!("Enabled skill '{name}' ({scope:?}).");
        }
        SkillsCommand::Disable { name, project } => {
            let scope = if project {
                SkillWriteScope::Project
            } else {
                SkillWriteScope::Global
            };
            manager.set_skill_enabled_in_scope(&name, false, scope)?;
            println!("Disabled passive advertising for skill '{name}' ({scope:?}).");
        }
        SkillsCommand::MuteRoot { origin, project } => {
            let scope = if project {
                SkillWriteScope::Project
            } else {
                SkillWriteScope::Global
            };
            manager.set_origin_enabled(&origin, false, scope)?;
            println!("Muted skill root '{origin}' ({scope:?}).");
        }
        SkillsCommand::UnmuteRoot { origin, project } => {
            let scope = if project {
                SkillWriteScope::Project
            } else {
                SkillWriteScope::Global
            };
            manager.set_origin_enabled(&origin, true, scope)?;
            println!("Unmuted skill root '{origin}' ({scope:?}).");
        }
    }
    Ok(())
}
