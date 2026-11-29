//! Typed slash-command parsing for the conversation composer.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlashCommand {
    /// `/home`, `/new`, and `/clear` — Home screen with a fresh draft session.
    NewConversation,
    Sessions,
    Model,
    Fast,
    Connections,
    InitializeProject,
    Appearance,
    Compact,
    Tree,
    Help,
    Processes,
    Extensions,
    Dock,
    PlanGoal,
    Permissions,
    Pair,
    Update,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SlashInput<'a> {
    NotCommand,
    Known {
        command: SlashCommand,
        arguments: &'a str,
    },
    Unknown {
        name: &'a str,
        arguments: &'a str,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlashDefinition {
    pub primary: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
}

pub const DEFINITIONS: &[SlashDefinition] = &[
    SlashDefinition {
        primary: "/home",
        aliases: &["/new", "/clear"],
        description: "Home - start a fresh conversation",
    },
    SlashDefinition {
        primary: "/load",
        aliases: &[],
        description: "Open a conversation",
    },
    SlashDefinition {
        primary: "/model",
        aliases: &[],
        description: "Choose the exact model",
    },
    SlashDefinition {
        primary: "/fast",
        aliases: &[],
        description: "Toggle fast mode",
    },
    SlashDefinition {
        primary: "/auth",
        aliases: &["/connections", "/connect", "/providers"],
        description: "Manage connections",
    },
    SlashDefinition {
        primary: "/init",
        aliases: &[],
        description: "Create or improve KRAB.md",
    },
    SlashDefinition {
        primary: "/theme",
        aliases: &[],
        description: "Theme and motion",
    },
    SlashDefinition {
        primary: "/pinch",
        aliases: &["/compact"],
        description: "Compact this conversation",
    },
    SlashDefinition {
        primary: "/tree",
        aliases: &["/branch"],
        description: "Inspect or switch conversation branches",
    },
    SlashDefinition {
        primary: "/cmd",
        aliases: &["/help"],
        description: "Show all controls",
    },
    SlashDefinition {
        primary: "/ps",
        aliases: &["/processes"],
        description: "Inspect background processes",
    },
    SlashDefinition {
        primary: "/extensions",
        aliases: &["/skills", "/plugins", "/mcp", "/hooks"],
        description: "Manage extensions and services",
    },
    SlashDefinition {
        primary: "/dock",
        aliases: &["/plugin", "/game"],
        description: "Open a bottom dock plugin (snake, gameboy, list, close)",
    },
    SlashDefinition {
        primary: "/plan",
        aliases: &["/goal"],
        description: "Inspect the plan and Goal",
    },
    SlashDefinition {
        primary: "/permissions",
        aliases: &["/perm"],
        description: "Toggle permission mode",
    },
    SlashDefinition {
        primary: "/pair",
        aliases: &["/qr", "/devices"],
        description: "Pair a phone via QR code and manage paired devices",
    },
    SlashDefinition {
        primary: "/update",
        aliases: &[],
        description: "Install the available Mitsuro update",
    },
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillSlashItem {
    pub name: String,
    pub description: String,
    pub origin: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlashSuggestion {
    pub command: String,
    pub description: String,
    pub badge: Option<String>,
    pub is_skill: bool,
}

pub fn suggestions(input: &str) -> Vec<&'static SlashDefinition> {
    let query = input.trim();
    if !query.starts_with('/')
        || query.contains(char::is_whitespace)
        || query.get(1..).is_some_and(|value| value.contains('/'))
    {
        return Vec::new();
    }
    let query = query.to_ascii_lowercase();
    DEFINITIONS
        .iter()
        .filter(|definition| {
            definition.primary.starts_with(&query)
                || definition
                    .aliases
                    .iter()
                    .any(|alias| alias.starts_with(&query))
        })
        .collect()
}

/// Built-in commands + discovered skills for composer `/` autocomplete.
/// Supports `/<skill-name>` and `/skill:<skill-name>` (disambiguates collisions).
pub fn suggestions_with_skills(input: &str, skills: &[SkillSlashItem]) -> Vec<SlashSuggestion> {
    let query = input.trim();
    if !query.starts_with('/')
        || query.contains(char::is_whitespace)
        || query.get(1..).is_some_and(|value| value.contains('/'))
    {
        return Vec::new();
    }
    let query_lower = query.to_ascii_lowercase();
    let mut out: Vec<SlashSuggestion> = suggestions(input)
        .into_iter()
        .map(|def| SlashSuggestion {
            command: def.primary.to_owned(),
            description: def.description.to_owned(),
            badge: None,
            is_skill: false,
        })
        .collect();

    let skill_query = query_lower
        .strip_prefix("/skill:")
        .or_else(|| query_lower.strip_prefix('/'))
        .unwrap_or("");
    let explicit_prefix = query_lower.starts_with("/skill:");

    for skill in skills {
        let name_lower = skill.name.to_ascii_lowercase();
        let matches = if explicit_prefix {
            skill_query.is_empty() || name_lower.contains(skill_query)
        } else if skill_query.is_empty() {
            true
        } else if skill_query.len() == 1 {
            name_lower.starts_with(skill_query)
        } else {
            name_lower.contains(skill_query)
        };
        if !matches {
            continue;
        }
        let collides = is_builtin_command_name(&format!("/{name_lower}"));
        let command = if explicit_prefix || collides {
            format!("/skill:{}", skill.name)
        } else {
            format!("/{}", skill.name)
        };
        out.push(SlashSuggestion {
            command,
            description: skill.description.clone(),
            badge: Some(skill.origin.clone()),
            is_skill: true,
        });
    }
    out
}

fn is_builtin_command_name(slash_name: &str) -> bool {
    DEFINITIONS.iter().any(|def| {
        def.primary.eq_ignore_ascii_case(slash_name)
            || def
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(slash_name))
    })
}

/// Extract a skill name from `/skill:<name>` or `/<unknown-command>`.
pub fn extract_skill_invocation<'a>(
    name: &'a str,
    arguments: &'a str,
) -> Option<(&'a str, &'a str)> {
    let trimmed = name.trim();
    if let Some(rest) = trimmed
        .strip_prefix("/skill:")
        .or_else(|| trimmed.strip_prefix("/SKILL:"))
    {
        let skill_name = rest.trim();
        if !skill_name.is_empty() {
            return Some((skill_name, arguments));
        }
        return None;
    }
    let skill_name = trimmed.strip_prefix('/')?.trim();
    if skill_name.is_empty() {
        None
    } else {
        Some((skill_name, arguments))
    }
}

pub fn parse(input: &str) -> SlashInput<'_> {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') || trimmed.contains('\n') {
        return SlashInput::NotCommand;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let name = parts.next().unwrap_or_default();
    let arguments = parts.next().unwrap_or_default().trim();
    if name.get(1..).is_some_and(|name| name.contains('/')) {
        return SlashInput::NotCommand;
    }
    let command = match name.to_ascii_lowercase().as_str() {
        // Home / new / clear are the same product action: leave the active
        // session draft and land on Home ready for a fresh conversation.
        "/home" | "/new" | "/clear" => SlashCommand::NewConversation,
        "/load" => SlashCommand::Sessions,
        "/model" => SlashCommand::Model,
        "/fast" => SlashCommand::Fast,
        "/auth" | "/connections" | "/connect" | "/providers" => SlashCommand::Connections,
        "/init" => SlashCommand::InitializeProject,
        "/theme" => SlashCommand::Appearance,
        "/pinch" | "/compact" => SlashCommand::Compact,
        "/tree" | "/branch" => SlashCommand::Tree,
        "/cmd" | "/help" => SlashCommand::Help,
        "/ps" | "/processes" => SlashCommand::Processes,
        "/skills" | "/plugins" | "/extensions" | "/mcp" | "/hooks" => SlashCommand::Extensions,
        "/dock" | "/plugin" | "/game" => SlashCommand::Dock,
        "/plan" | "/goal" => SlashCommand::PlanGoal,
        "/permissions" | "/perm" => SlashCommand::Permissions,
        "/pair" | "/qr" | "/devices" => SlashCommand::Pair,
        "/update" => SlashCommand::Update,
        _ => {
            return SlashInput::Unknown { name, arguments };
        }
    };
    SlashInput::Known { command, arguments }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_resolve_to_one_typed_command() {
        assert_eq!(
            parse("/compact preserve the current task"),
            SlashInput::Known {
                command: SlashCommand::Compact,
                arguments: "preserve the current task",
            }
        );
        for name in ["/home", "/new", "/clear"] {
            assert_eq!(
                parse(name),
                SlashInput::Known {
                    command: SlashCommand::NewConversation,
                    arguments: "",
                },
                "{name} must start a fresh home conversation"
            );
        }
        for name in ["/auth", "/connections", "/connect", "/providers"] {
            assert_eq!(
                parse(name),
                SlashInput::Known {
                    command: SlashCommand::Connections,
                    arguments: "",
                },
                "{name} must open connections"
            );
        }
    }

    #[test]
    fn paths_multiline_text_and_unknown_commands_are_not_misclassified() {
        assert_eq!(parse("src/main.rs"), SlashInput::NotCommand);
        assert_eq!(parse("/tmp/project"), SlashInput::NotCommand);
        assert_eq!(parse("/model\nthen continue"), SlashInput::NotCommand);
        assert_eq!(
            parse("/release candidate"),
            SlashInput::Unknown {
                name: "/release",
                arguments: "candidate",
            }
        );
    }

    #[test]
    fn slash_opens_the_complete_scrollable_command_catalog() {
        let all = suggestions("/");
        assert_eq!(all.len(), DEFINITIONS.len());
        assert!(all.iter().any(|command| command.primary == "/permissions"));
        assert!(all.iter().any(|command| command.primary == "/tree"));
        assert!(all.iter().any(|command| command.primary == "/update"));
        assert_eq!(suggestions("/plugins")[0].primary, "/extensions");
        assert_eq!(suggestions("/connections")[0].primary, "/auth");
        assert_eq!(suggestions("/conn")[0].primary, "/auth");
        assert!(suggestions("/tmp/project").is_empty());
        assert!(suggestions("/model now").is_empty());
    }
}
