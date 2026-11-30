use tokio::sync::RwLock;
use tracing::warn;

use crate::skills::{SkillPermission, SkillsManager};

use super::{truncate_utf8, truncate_utf8_bytes};

const MAX_SKILL_ITEMS: usize = 24;
const MAX_SKILLS_CONTEXT_BYTES: usize = 6 * 1024;
const MAX_SKILL_DESCRIPTION_CHARS: usize = 160;
const MAX_SKILL_TAGS: usize = 6;

/// Build skills context listing available skills.
pub fn build_skills_context(
    skills_manager: &RwLock<SkillsManager>,
    include_project_skills: bool,
) -> String {
    let mut guard = match skills_manager.try_write() {
        Ok(g) => g,
        Err(_) => {
            warn!(
                include_project_skills,
                "Skipping skills context because the skills manager is busy"
            );
            return String::new();
        }
    };

    let mut skills = guard.list_model_skills(include_project_skills);
    if skills.is_empty() {
        return String::new();
    }
    // Prioritize project skills and native Mitsuro skills ahead of third-party
    // global roots, and deprioritize cloud/IDE-only skills so large global
    // folders cannot starve local skills via alphabetical truncation.
    skills.sort_by(|left, right| {
        skill_prompt_rank(left)
            .cmp(&skill_prompt_rank(right))
            .then_with(|| left.name.cmp(&right.name))
    });

    let total_skills = skills.len();
    let header = "[AVAILABLE SKILLS]\n\nSkills follow the Agent Skills standard and are loaded on demand. Load any skill by name via `tool_search(action: \"execute\", tool: \"skill\", arguments: {\"skill\": \"<name>\"})`. Project-local `allow` skills that list a workspace file path may also be opened directly with `read`; never call `read` on global skills outside the workspace. Loading instructions never relaxes the parent tool permission policy.\n\n";
    let footer = "\nPolicies: load global skills via `tool_search` -> `skill`; project-local allow skills also list a workspace file path; ask requires mediated `skill` execution in a supervised parent session. Denied, disabled, and user-only skills are not advertised.\n";
    // Reserve space for the omitted-skills notice and footer so budget bounding
    // trims tail entries cleanly without truncating the omitted count itself.
    let omitted_reserve = 96;
    let entry_budget = MAX_SKILLS_CONTEXT_BYTES
        .saturating_sub(footer.len())
        .saturating_sub(omitted_reserve);

    let mut context = String::from(header);
    let mut shown_skills = 0usize;
    for info in skills.into_iter().take(MAX_SKILL_ITEMS) {
        let expose_direct_read_path = info.permission == SkillPermission::Allow
            && info.source == crate::skills::SkillSource::Project;
        let mut entry = if expose_direct_read_path {
            format!(
                "- **{}** ({}; {}; path: {}): {}\n",
                info.name,
                info.origin,
                info.permission,
                info.path.display(),
                truncate_utf8(&info.description, MAX_SKILL_DESCRIPTION_CHARS)
            )
        } else {
            format!(
                "- **{}** ({}; {}): {}\n",
                info.name,
                info.origin,
                info.permission,
                truncate_utf8(&info.description, MAX_SKILL_DESCRIPTION_CHARS)
            )
        };
        if !info.tags.is_empty() {
            entry.push_str(&format!(
                "  Tags: {}\n",
                info.tags
                    .iter()
                    .take(MAX_SKILL_TAGS)
                    .map(|tag| truncate_utf8(tag, 60))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if context.len() + entry.len() > entry_budget {
            break;
        }
        context.push_str(&entry);
        shown_skills += 1;
    }
    if total_skills > shown_skills {
        context.push_str(&format!(
            "- ... {} more skills omitted from prompt; invoke a known skill by name.\n",
            total_skills - shown_skills
        ));
    }
    context.push_str(footer);

    if context.len() <= MAX_SKILLS_CONTEXT_BYTES {
        return context;
    }

    const MARKER: &str = "\n[SKILL CATALOG TRUNCATED AT REQUEST BUDGET]";
    let mut bounded = truncate_utf8_bytes(&context, MAX_SKILLS_CONTEXT_BYTES - MARKER.len());
    bounded.push_str(MARKER);
    bounded
}

fn skill_prompt_rank(info: &crate::skills::SkillInfo) -> u8 {
    if info.source == crate::skills::SkillSource::Project {
        0
    } else if info.origin == "mitsuro" {
        1
    } else if !info.is_cloud_only() {
        2
    } else {
        3
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;
    use tokio::sync::RwLock;

    use super::{build_skills_context, MAX_SKILLS_CONTEXT_BYTES};
    use crate::skills::{SkillPermission, SkillWriteScope, SkillsManager};

    #[test]
    fn stock_discovered_skills_stay_disabled_and_inject_zero_context() {
        let temp = TempDir::new().expect("temp dir");
        let global = temp.path().join("skills");
        let dir = global.join("unopted-skill");
        fs::create_dir_all(&dir).expect("skill dir");
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: unopted-skill\ndescription: Opt-in test\n---\nbody",
        )
        .expect("skill file");

        let manager = RwLock::new(SkillsManager::new(global, None));
        let context = build_skills_context(&manager, true);
        assert!(
            context.is_empty(),
            "stock skills must not inject prompt context until opted in"
        );
    }

    #[test]
    fn skills_context_is_bounded_and_limits_catalog_entries() {
        let temp = TempDir::new().expect("temp dir");
        let global = temp.path().join("skills");
        fs::create_dir_all(&global).expect("skills dir");
        for index in 0..40 {
            let dir = global.join(format!("skill-{index:02}"));
            fs::create_dir_all(&dir).expect("skill dir");
            fs::write(
                dir.join("SKILL.md"),
                format!(
                    "---\nname: skill-{index:02}\ndescription: {}\n---\nbody",
                    "long discovery description ".repeat(30)
                ),
            )
            .expect("skill file");
        }

        let mut raw = SkillsManager::new(global, None);
        raw.set_origin_enabled("mitsuro", true, SkillWriteScope::Global)
            .expect("enable mitsuro root");
        let manager = RwLock::new(raw);
        let context = build_skills_context(&manager, false);

        assert!(context.len() <= MAX_SKILLS_CONTEXT_BYTES);
        assert!(context.contains("more skills omitted"));
        assert!(!context.contains("skill-39"));
    }

    #[test]
    fn skills_context_excludes_disabled_denied_and_user_only_skills() {
        let temp = TempDir::new().expect("temp dir");
        let global = temp.path().join("skills");
        for (name, extra) in [
            ("visible-skill", ""),
            ("disabled-skill", ""),
            ("denied-skill", ""),
            ("user-only-skill", "disable-model-invocation: true\n"),
        ] {
            let dir = global.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: {name} description\n{extra}---\nbody"),
            )
            .unwrap();
        }
        let mut manager = SkillsManager::new(global, None);
        manager
            .set_origin_enabled("mitsuro", true, SkillWriteScope::Global)
            .unwrap();
        manager.set_skill_enabled("disabled-skill", false).unwrap();
        manager
            .set_skill_permission("denied-skill", SkillPermission::Deny)
            .unwrap();
        let context = build_skills_context(&RwLock::new(manager), true);

        assert!(context.contains("visible-skill"));
        assert!(!context.contains("path:"));
        assert!(!context.contains("disabled-skill"));
        assert!(!context.contains("denied-skill"));
        assert!(!context.contains("user-only-skill"));
    }

    #[test]
    fn project_allow_skills_expose_direct_read_path_while_global_and_ask_stay_mediated() {
        let temp = TempDir::new().expect("temp dir");
        let global = temp.path().join("global-skills");
        let project = temp.path().join("project-skills");
        for (root, name) in [
            (&global, "global-allow-skill"),
            (&project, "project-allow-skill"),
            (&project, "project-ask-skill"),
        ] {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: {name} desc\n---\nbody"),
            )
            .unwrap();
        }
        let mut manager = SkillsManager::new(global, Some(project));
        manager
            .set_origin_enabled("mitsuro", true, SkillWriteScope::Global)
            .unwrap();
        manager
            .set_skill_permission("project-ask-skill", SkillPermission::Ask)
            .unwrap();
        let context = build_skills_context(&RwLock::new(manager), true);

        let global_line = context
            .lines()
            .find(|line| line.contains("**global-allow-skill**"))
            .expect("global allow skill line");
        let project_allow_line = context
            .lines()
            .find(|line| line.contains("**project-allow-skill**"))
            .expect("project allow skill line");
        let project_ask_line = context
            .lines()
            .find(|line| line.contains("**project-ask-skill**"))
            .expect("project ask skill line");

        assert!(
            !global_line.contains("path:"),
            "global skills outside workspace must load via `skill` tool, not `read`"
        );
        assert!(project_allow_line.contains("path:"));
        assert!(project_allow_line.contains("SKILL.md"));
        assert!(!project_ask_line.contains("path:"));
    }
}
