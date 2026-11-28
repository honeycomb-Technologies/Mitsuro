//! Open Agent Skills registry client (`agentskills.io` / `openai/skills` / `skills.sh` / GitHub).
//!
//! Fetches and validates standard `SKILL.md` skill packages from public (or
//! token-authenticated) GitHub repositories and installs them atomically into
//! `~/.mitsuro/skills/<name>` (or `<project>/.mitsuro/skills/<name>`).

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use serde::{Deserialize, Serialize};

use super::loader::{MAX_SKILL_DEFINITION_BYTES, MAX_SKILL_RESOURCE_BYTES};
use super::manager::{SkillWriteScope, SkillsManager};
use super::skill::{validate_skill_name, Skill, SkillSource};

pub const OPENAI_SKILLS_REPO: &str = "openai/skills";
pub const OPENAI_CURATED_PATH: &str = "skills/.curated";
pub const OPENAI_EXPERIMENTAL_PATH: &str = "skills/.experimental";
const MAX_INSTALL_FILES: usize = 128;
const MAX_INSTALL_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_GITHUB_DEPTH: usize = 5;

/// One skill entry discovered from a remote Agent Skills registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSkillEntry {
    pub name: String,
    pub description: String,
    pub source_label: String,
    pub repo: String,
    pub path: String,
    pub git_ref: String,
    pub installed: bool,
}

/// Parsed target specification for installing one remote skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillInstallSpec {
    pub owner: String,
    pub repo: String,
    pub git_ref: String,
    pub path: String,
    pub skill_name: String,
}

/// Result returned after successfully installing a skill into a local root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledSkillReport {
    pub name: String,
    pub description: String,
    pub install_dir: PathBuf,
    pub files_written: usize,
    pub source_repo: String,
}

#[derive(Debug, Deserialize)]
struct GitHubContentItem {
    name: String,
    path: String,
    #[serde(rename = "type")]
    kind: String,
    size: Option<u64>,
    download_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SkillsShSearchResponse {
    #[serde(default)]
    skills: Vec<SkillsShItem>,
}

#[derive(Debug, Deserialize)]
struct SkillsShItem {
    #[serde(default)]
    name: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    description: String,
    #[serde(default, alias = "topSource", alias = "source")]
    repo: String,
    #[serde(default)]
    path: String,
}

/// Parse a user-facing skill install specifier:
/// - `<name>` -> `openai/skills` at `skills/.curated/<name>`
/// - `experimental:<name>` -> `openai/skills` at `skills/.experimental/<name>`
/// - `owner/repo/path/to/skill` -> GitHub `owner/repo` on `main`
/// - `owner/repo@skill` -> GitHub `owner/repo` at `skills/<skill>`
/// - `https://github.com/owner/repo/tree/<ref>/<path>` -> exact GitHub tree
pub fn parse_install_spec(raw: &str) -> Result<SkillInstallSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("Skill install specifier must not be empty"));
    }

    if let Some(rest) = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
    {
        let parts: Vec<&str> = rest.trim_matches('/').split('/').collect();
        if parts.len() >= 5 && parts[2] == "tree" {
            let owner = sanitize_repo_segment(parts[0], "owner")?;
            let repo = sanitize_repo_segment(parts[1], "repo")?;
            let git_ref = sanitize_ref(parts[3])?;
            let path = sanitize_repo_path(&parts[4..].join("/"))?;
            let skill_name = path
                .rsplit('/')
                .next()
                .ok_or_else(|| anyhow!("Cannot infer skill name from URL path '{path}'"))?
                .to_string();
            validate_skill_name(&skill_name)?;
            return Ok(SkillInstallSpec {
                owner,
                repo,
                git_ref,
                path,
                skill_name,
            });
        }
        return Err(anyhow!(
            "GitHub URL must have the shape https://github.com/<owner>/<repo>/tree/<ref>/<path>"
        ));
    }

    if let Some(name) = trimmed.strip_prefix("experimental:") {
        let name = name.trim();
        validate_skill_name(name)?;
        return Ok(SkillInstallSpec {
            owner: "openai".to_string(),
            repo: "skills".to_string(),
            git_ref: "main".to_string(),
            path: format!("{OPENAI_EXPERIMENTAL_PATH}/{name}"),
            skill_name: name.to_string(),
        });
    }

    if let Some((repo_part, skill_part)) = trimmed.split_once('@') {
        let segments: Vec<&str> = repo_part.trim_matches('/').split('/').collect();
        if segments.len() == 2 {
            let owner = sanitize_repo_segment(segments[0], "owner")?;
            let repo = sanitize_repo_segment(segments[1], "repo")?;
            let skill_name = skill_part.trim();
            validate_skill_name(skill_name)?;
            return Ok(SkillInstallSpec {
                owner,
                repo,
                git_ref: "main".to_string(),
                path: format!("skills/{skill_name}"),
                skill_name: skill_name.to_string(),
            });
        }
    }

    if trimmed.contains('/') {
        let segments: Vec<&str> = trimmed.trim_matches('/').split('/').collect();
        if segments.len() < 3 {
            return Err(anyhow!(
                "Expected <owner>/<repo>/<path/to/skill> or <owner>/<repo>@<skill>"
            ));
        }
        let owner = sanitize_repo_segment(segments[0], "owner")?;
        let repo = sanitize_repo_segment(segments[1], "repo")?;
        let path = sanitize_repo_path(&segments[2..].join("/"))?;
        let skill_name = path
            .rsplit('/')
            .next()
            .ok_or_else(|| anyhow!("Cannot infer skill name from path '{path}'"))?
            .to_string();
        validate_skill_name(&skill_name)?;
        return Ok(SkillInstallSpec {
            owner,
            repo,
            git_ref: "main".to_string(),
            path,
            skill_name,
        });
    }

    validate_skill_name(trimmed)?;
    Ok(SkillInstallSpec {
        owner: "openai".to_string(),
        repo: "skills".to_string(),
        git_ref: "main".to_string(),
        path: format!("{OPENAI_CURATED_PATH}/{trimmed}"),
        skill_name: trimmed.to_string(),
    })
}

/// List skills from the official open `openai/skills` catalog (`.curated` or `.experimental`).
pub async fn list_openai_registry(
    client: &reqwest::Client,
    experimental: bool,
    installed_names: &HashSet<String>,
) -> Result<Vec<RemoteSkillEntry>> {
    let dir_path = if experimental {
        OPENAI_EXPERIMENTAL_PATH
    } else {
        OPENAI_CURATED_PATH
    };
    let source_label = if experimental {
        "openai/skills (experimental)"
    } else {
        "openai/skills (curated)"
    };
    let items = fetch_github_directory(client, "openai", "skills", "main", dir_path).await?;
    let mut entries: Vec<RemoteSkillEntry> = items
        .into_iter()
        .filter(|item| item.kind == "dir" && validate_skill_name(&item.name).is_ok())
        .map(|item| RemoteSkillEntry {
            installed: installed_names.contains(&item.name),
            name: item.name,
            description: String::new(),
            source_label: source_label.to_string(),
            repo: OPENAI_SKILLS_REPO.to_string(),
            path: item.path,
            git_ref: "main".to_string(),
        })
        .collect();
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

/// Search the public `skills.sh` Agent Skills directory by keyword.
pub async fn search_skills_sh(
    client: &reqwest::Client,
    query: &str,
    installed_names: &HashSet<String>,
) -> Result<Vec<RemoteSkillEntry>> {
    let query = query.trim();
    if query.is_empty() {
        return list_openai_registry(client, false, installed_names).await;
    }
    let encoded_query: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("https://skills.sh/api/search?q={encoded_query}");
    let response = client
        .get(&url)
        .header(USER_AGENT, "mitsuro-skills/1.0")
        .header(ACCEPT, "application/json")
        .send()
        .await
        .context("Failed to query skills.sh registry")?;
    if !response.status().is_success() {
        return Err(anyhow!(
            "skills.sh search failed with HTTP {}",
            response.status()
        ));
    }
    let body: SkillsShSearchResponse = response
        .json()
        .await
        .context("Failed to decode skills.sh search response")?;
    let mut results = Vec::new();
    for item in body.skills {
        let name = if !item.name.is_empty() {
            item.name
        } else {
            item.id.rsplit('/').next().unwrap_or_default().to_string()
        };
        if validate_skill_name(&name).is_err() || item.repo.is_empty() {
            continue;
        }
        let path = if !item.path.is_empty() {
            item.path
        } else {
            format!("skills/{name}")
        };
        results.push(RemoteSkillEntry {
            installed: installed_names.contains(&name),
            name,
            description: item.description,
            source_label: "skills.sh".to_string(),
            repo: item.repo,
            path,
            git_ref: "main".to_string(),
        });
    }
    Ok(results)
}

/// Download, validate, and atomically install a remote Agent Skill package into
/// `~/.mitsuro/skills/<name>` (Global) or `<project>/.mitsuro/skills/<name>` (Project).
pub async fn install_skill_from_spec(
    client: &reqwest::Client,
    manager: &mut SkillsManager,
    spec: &SkillInstallSpec,
    scope: SkillWriteScope,
    overwrite: bool,
) -> Result<InstalledSkillReport> {
    let target_root = match scope {
        SkillWriteScope::Global => manager.global_dir().clone(),
        SkillWriteScope::Project => manager
            .project_dir()
            .cloned()
            .ok_or_else(|| anyhow!("Project skill scope requires an active project workspace"))?,
    };
    let final_dir = target_root.join(&spec.skill_name);
    if final_dir.exists() && !overwrite {
        return Err(anyhow!(
            "Skill '{}' is already installed at {}",
            spec.skill_name,
            final_dir.display()
        ));
    }

    let mut files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut total_bytes = 0usize;
    collect_github_tree(
        client,
        &spec.owner,
        &spec.repo,
        &spec.git_ref,
        &spec.path,
        Path::new(""),
        0,
        &mut files,
        &mut total_bytes,
    )
    .await?;

    let skill_md_bytes = files
        .iter()
        .find(|(rel, _)| rel == Path::new("SKILL.md"))
        .map(|(_, bytes)| bytes)
        .ok_or_else(|| {
            anyhow!(
                "Remote skill {}/{}/{} is missing SKILL.md",
                spec.owner,
                spec.repo,
                spec.path
            )
        })?;
    if skill_md_bytes.len() > MAX_SKILL_DEFINITION_BYTES {
        return Err(anyhow!(
            "Remote SKILL.md exceeds {MAX_SKILL_DEFINITION_BYTES} byte limit"
        ));
    }
    let skill_md_text =
        std::str::from_utf8(skill_md_bytes).context("Remote SKILL.md is not valid UTF-8")?;
    let parsed = Skill::parse(
        skill_md_text,
        final_dir.clone(),
        match scope {
            SkillWriteScope::Global => SkillSource::Global,
            SkillWriteScope::Project => SkillSource::Project,
        },
    )
    .context("Remote SKILL.md failed Agent Skills validation")?;
    if parsed.name != spec.skill_name {
        return Err(anyhow!(
            "Remote SKILL.md declares name '{}' which does not match directory '{}'",
            parsed.name,
            spec.skill_name
        ));
    }

    fs::create_dir_all(&target_root)
        .with_context(|| format!("creating skill root {}", target_root.display()))?;
    let staging = target_root.join(format!(
        ".{}.staging-{}",
        spec.skill_name,
        uuid::Uuid::new_v4()
    ));
    let write_res: Result<()> = (|| {
        fs::create_dir_all(&staging)?;
        for (rel, bytes) in &files {
            validate_relative_path(rel)?;
            let dest = staging.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&dest, bytes)?;
        }
        if final_dir.exists() {
            fs::remove_dir_all(&final_dir)?;
        }
        fs::rename(&staging, &final_dir)?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    manager.refresh();
    Ok(InstalledSkillReport {
        name: parsed.name,
        description: parsed.description,
        install_dir: final_dir,
        files_written: files.len(),
        source_repo: format!("{}/{}", spec.owner, spec.repo),
    })
}

async fn fetch_github_directory(
    client: &reqwest::Client,
    owner: &str,
    repo: &str,
    git_ref: &str,
    path: &str,
) -> Result<Vec<GitHubContentItem>> {
    let encoded_ref: String = url::form_urlencoded::byte_serialize(git_ref.as_bytes()).collect();
    let url = format!(
        "https://api.github.com/repos/{owner}/{repo}/contents/{}?ref={encoded_ref}",
        path.trim_matches('/'),
    );
    let mut req = client
        .get(&url)
        .header(USER_AGENT, "mitsuro-skills/1.0")
        .header(ACCEPT, "application/vnd.github+json");
    if let Ok(token) = std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN")) {
        if !token.trim().is_empty() {
            req = req.header(AUTHORIZATION, format!("Bearer {}", token.trim()));
        }
    }
    let response = req
        .send()
        .await
        .with_context(|| format!("Failed to reach GitHub API for {owner}/{repo}/{path}"))?;
    if !response.status().is_success() {
        return Err(anyhow!(
            "GitHub API returned {} for {owner}/{repo}/{path}",
            response.status()
        ));
    }
    response
        .json::<Vec<GitHubContentItem>>()
        .await
        .with_context(|| {
            format!("Failed to parse GitHub directory listing for {owner}/{repo}/{path}")
        })
}

#[allow(clippy::too_many_arguments)]
fn collect_github_tree<'a>(
    client: &'a reqwest::Client,
    owner: &'a str,
    repo: &'a str,
    git_ref: &'a str,
    remote_path: &'a str,
    local_rel: &'a Path,
    depth: usize,
    files: &'a mut Vec<(PathBuf, Vec<u8>)>,
    total_bytes: &'a mut usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
    Box::pin(async move {
        if depth > MAX_GITHUB_DEPTH {
            return Err(anyhow!(
                "Remote skill exceeds max directory depth ({MAX_GITHUB_DEPTH})"
            ));
        }
        let items = fetch_github_directory(client, owner, repo, git_ref, remote_path).await?;
        for item in items {
            if files.len() >= MAX_INSTALL_FILES {
                return Err(anyhow!(
                    "Remote skill exceeds max file limit ({MAX_INSTALL_FILES})"
                ));
            }
            let rel = local_rel.join(&item.name);
            validate_relative_path(&rel)?;
            match item.kind.as_str() {
                "dir" => {
                    collect_github_tree(
                        client,
                        owner,
                        repo,
                        git_ref,
                        &item.path,
                        &rel,
                        depth + 1,
                        files,
                        total_bytes,
                    )
                    .await?;
                }
                "file" => {
                    if let Some(size) = item.size {
                        if size > MAX_SKILL_RESOURCE_BYTES as u64 {
                            return Err(anyhow!(
                                "Remote file '{}' exceeds max size ({MAX_SKILL_RESOURCE_BYTES} bytes)",
                                rel.display()
                            ));
                        }
                    }
                    let download_url = item.download_url.ok_or_else(|| {
                        anyhow!("GitHub entry '{}' is missing download_url", item.path)
                    })?;
                    let mut req = client
                        .get(&download_url)
                        .header(USER_AGENT, "mitsuro-skills/1.0");
                    if let Ok(token) =
                        std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN"))
                    {
                        if !token.trim().is_empty() {
                            req = req.header(AUTHORIZATION, format!("Bearer {}", token.trim()));
                        }
                    }
                    let resp = req
                        .send()
                        .await
                        .with_context(|| format!("Failed to download {}", item.path))?;
                    if !resp.status().is_success() {
                        return Err(anyhow!(
                            "Failed to download {}: HTTP {}",
                            item.path,
                            resp.status()
                        ));
                    }
                    let bytes = resp.bytes().await?.to_vec();
                    if bytes.len() > MAX_SKILL_RESOURCE_BYTES {
                        return Err(anyhow!(
                            "Remote file '{}' exceeds max size ({MAX_SKILL_RESOURCE_BYTES} bytes)",
                            rel.display()
                        ));
                    }
                    *total_bytes = total_bytes.saturating_add(bytes.len());
                    if *total_bytes > MAX_INSTALL_TOTAL_BYTES {
                        return Err(anyhow!(
                            "Remote skill exceeds total size limit ({MAX_INSTALL_TOTAL_BYTES} bytes)"
                        ));
                    }
                    files.push((rel, bytes));
                }
                _ => {}
            }
        }
        Ok(())
    })
}

fn sanitize_repo_segment(segment: &str, label: &str) -> Result<String> {
    let s = segment.trim();
    if s.is_empty()
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(anyhow!("Invalid GitHub {label} segment: '{segment}'"));
    }
    Ok(s.to_string())
}

fn sanitize_ref(git_ref: &str) -> Result<String> {
    let s = git_ref.trim();
    if s.is_empty() || s.contains("..") || s.contains('\\') || s.contains(char::is_whitespace) {
        return Err(anyhow!("Invalid git ref: '{git_ref}'"));
    }
    Ok(s.to_string())
}

fn sanitize_repo_path(path: &str) -> Result<String> {
    let cleaned = path.trim_matches('/');
    if cleaned.is_empty() {
        return Err(anyhow!("Repository skill path must not be empty"));
    }
    validate_relative_path(Path::new(cleaned))?;
    Ok(cleaned.to_string())
}

fn validate_relative_path(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(anyhow!("Path must be relative: {}", path.display()));
    }
    for component in path.components() {
        if matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(anyhow!("Path traversal rejected: {}", path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_curated_experimental_shorthand_and_github_urls() {
        let curated = parse_install_spec("gh-address-comments").unwrap();
        assert_eq!(curated.owner, "openai");
        assert_eq!(curated.repo, "skills");
        assert_eq!(curated.path, "skills/.curated/gh-address-comments");
        assert_eq!(curated.skill_name, "gh-address-comments");

        let exp = parse_install_spec("experimental:deploy-bot").unwrap();
        assert_eq!(exp.path, "skills/.experimental/deploy-bot");
        assert_eq!(exp.skill_name, "deploy-bot");

        let at = parse_install_spec("vercel-labs/agent-skills@react-best-practices").unwrap();
        assert_eq!(at.owner, "vercel-labs");
        assert_eq!(at.repo, "agent-skills");
        assert_eq!(at.path, "skills/react-best-practices");
        assert_eq!(at.skill_name, "react-best-practices");

        let url = parse_install_spec(
            "https://github.com/openai/skills/tree/main/skills/.curated/pdf-tools",
        )
        .unwrap();
        assert_eq!(url.owner, "openai");
        assert_eq!(url.repo, "skills");
        assert_eq!(url.git_ref, "main");
        assert_eq!(url.path, "skills/.curated/pdf-tools");
        assert_eq!(url.skill_name, "pdf-tools");
    }

    #[test]
    fn rejects_traversal_and_invalid_skill_specs() {
        assert!(parse_install_spec("openai/skills/../../etc/passwd").is_err());
        assert!(parse_install_spec("https://github.com/openai/skills/blob/main/foo").is_err());
        assert!(parse_install_spec("Invalid_Name").is_err());
    }
}
