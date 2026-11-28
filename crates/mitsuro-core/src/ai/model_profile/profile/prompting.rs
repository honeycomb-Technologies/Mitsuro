use std::path::Path;

use crate::ai::client::core::MITSURO_SYSTEM_PROMPT;
use crate::ai::models::ApiFormat;
use crate::ai::providers::ProviderId;

use super::ModelProfile;

const MAX_SYSTEM_OVERRIDE_BYTES: usize = 32 * 1024;
const MAX_SYSTEM_APPEND_BYTES: usize = 16 * 1024;

impl ModelProfile {
    pub fn layered_system_prompt(
        self,
        _provider: ProviderId,
        _api_format: ApiFormat,
        _model_id: &str,
        custom_system_prompt: Option<&str>,
    ) -> String {
        resolve_base_system_prompt(
            custom_system_prompt,
            &crate::paths::system_prompt_override_path(),
            &crate::paths::system_prompt_append_path(),
        )
    }
}

fn resolve_base_system_prompt(
    custom_system_prompt: Option<&str>,
    override_path: &Path,
    append_path: &Path,
) -> String {
    if let Some(custom) = custom_system_prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return custom.to_string();
    }

    // Pi-style transparent prompt customization: `~/.mitsuro/SYSTEM.md` replaces
    // the default base prompt; `~/.mitsuro/APPEND_SYSTEM.md` appends to it.
    let mut base = read_bounded_prompt_file(override_path, MAX_SYSTEM_OVERRIDE_BYTES)
        .unwrap_or_else(|| MITSURO_SYSTEM_PROMPT.to_string());

    if let Some(append) = read_bounded_prompt_file(append_path, MAX_SYSTEM_APPEND_BYTES) {
        if !base.is_empty() {
            base.push_str("\n\n");
        }
        base.push_str(&append);
    }

    base
}

fn read_bounded_prompt_file(path: &Path, max_bytes: usize) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let content = std::fs::read_to_string(path).ok()?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() <= max_bytes {
        return Some(trimmed.to_string());
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(trimmed[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::resolve_base_system_prompt;
    use crate::ai::client::core::MITSURO_SYSTEM_PROMPT;
    use tempfile::TempDir;

    #[test]
    fn user_system_md_and_append_system_md_customize_base_prompt() {
        let temp = TempDir::new().expect("temp dir");
        let override_path = temp.path().join("SYSTEM.md");
        let append_path = temp.path().join("APPEND_SYSTEM.md");

        // Neither file exists -> default prompt
        assert_eq!(
            resolve_base_system_prompt(None, &override_path, &append_path),
            MITSURO_SYSTEM_PROMPT
        );

        // APPEND_SYSTEM.md appends cleanly to default
        std::fs::write(&append_path, "Prefer ripgrep.").expect("write append");
        let appended = resolve_base_system_prompt(None, &override_path, &append_path);
        assert!(appended.starts_with(MITSURO_SYSTEM_PROMPT));
        assert!(appended.ends_with("Prefer ripgrep."));

        // SYSTEM.md replaces default, still respects APPEND_SYSTEM.md
        std::fs::write(&override_path, "Custom base contract.").expect("write override");
        let overridden = resolve_base_system_prompt(None, &override_path, &append_path);
        assert_eq!(overridden, "Custom base contract.\n\nPrefer ripgrep.");

        // Explicit caller custom_system_prompt takes highest precedence
        let explicit = resolve_base_system_prompt(
            Some("Explicit caller override."),
            &override_path,
            &append_path,
        );
        assert_eq!(explicit, "Explicit caller override.");
    }
}
