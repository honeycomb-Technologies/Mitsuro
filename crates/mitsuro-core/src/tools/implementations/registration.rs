use std::sync::Arc;

use crate::agent::AgentCancellation;
use crate::ai::client::AiClient;
use crate::tools::registry::ToolRegistry;

use super::{
    AddSubtaskTool, ApplyPatchTool, AskUserQuestionTool, BashTool, BrowserCheckTool,
    DiagnosticsTool, EditTool, EnterPlanModeTool, GitTool, GlobTool, GrepTool, ListTool,
    MemoryTool, MultiEditTool, ProcessesTool, ProjectsTool, ReadTool, ReportTool,
    SearchCompactionSegmentsTool, SendUserMessageTool, SetDependencyTool, SetWorkModeTool,
    SetWorkspaceContextTool, SkillTool, SpawnAgentTool, TaskCompleteTool, TaskStartTool,
    ThreadsTool, ToolSearchTool, WebFetchTool, WebSearchTool, WorkflowProposeTool,
    WorkflowReadTool, WorkflowUpdateTool, WriteTool,
};

/// Register all built-in tools (except agent which needs client)
pub async fn register_all_tools(registry: &ToolRegistry) {
    registry.register(Arc::new(ReadTool)).await;
    registry.register(Arc::new(WriteTool)).await;
    registry.register(Arc::new(EditTool)).await;
    registry.register(Arc::new(MultiEditTool)).await;
    registry.register(Arc::new(BashTool)).await;
    registry.register(Arc::new(BrowserCheckTool)).await;
    registry.register(Arc::new(DiagnosticsTool)).await;
    registry.register(Arc::new(GitTool)).await;
    registry.register(Arc::new(GrepTool)).await;
    registry.register(Arc::new(GlobTool)).await;
    registry.register(Arc::new(ListTool)).await;
    registry.register(Arc::new(WebSearchTool)).await;
    registry.register(Arc::new(WebFetchTool)).await;
    registry.register(Arc::new(ApplyPatchTool)).await;
    registry.register(Arc::new(ProcessesTool)).await;
    registry.register(Arc::new(ProjectsTool)).await;
    registry.register(Arc::new(SkillTool)).await;
    registry.register(Arc::new(MemoryTool)).await;
    registry.register(Arc::new(ReportTool)).await;
    registry.register(Arc::new(ThreadsTool)).await;
    registry
        .register(Arc::new(SearchCompactionSegmentsTool))
        .await;
    registry.register(Arc::new(AskUserQuestionTool)).await;
    registry.register(Arc::new(TaskCompleteTool)).await;
    registry.register(Arc::new(TaskStartTool)).await;
    registry.register(Arc::new(AddSubtaskTool)).await;
    registry.register(Arc::new(SetDependencyTool)).await;
    registry.register(Arc::new(SetWorkspaceContextTool)).await;
    registry.register(Arc::new(SetWorkModeTool)).await;
    registry.register(Arc::new(EnterPlanModeTool)).await;
    registry.register(Arc::new(WorkflowProposeTool)).await;
    registry.register(Arc::new(WorkflowUpdateTool)).await;
    registry.register(Arc::new(WorkflowReadTool)).await;
    registry.register(Arc::new(ToolSearchTool)).await;
    registry.register(Arc::new(SendUserMessageTool)).await;
}

/// Register tools for ACP.
///
/// ACP relays supervised approvals through the editor, but an approval dialog is
/// not an operating-system sandbox. Do not expose tools that can execute arbitrary
/// host commands or manage long-lived host processes until ACP can give them an
/// isolated execution boundary. File tools remain path-scoped to the canonical
/// session workspace. Read-only web tools are also exposed so ACP sessions can
/// answer current-information questions without shell access.
pub async fn register_acp_tools(registry: &ToolRegistry) {
    registry.register(Arc::new(ReadTool)).await;
    registry.register(Arc::new(WriteTool)).await;
    registry.register(Arc::new(EditTool)).await;
    registry.register(Arc::new(MultiEditTool)).await;
    registry.register(Arc::new(GrepTool)).await;
    registry.register(Arc::new(GlobTool)).await;
    registry.register(Arc::new(ListTool)).await;
    registry.register(Arc::new(WebSearchTool)).await;
    registry.register(Arc::new(WebFetchTool)).await;
    registry.register(Arc::new(ApplyPatchTool)).await;
    registry.register(Arc::new(ToolSearchTool)).await;
}

/// Register the lean streaming `spawn_agent` tool.
///
/// Call this after authentication when the AI client is available.
pub async fn register_agent_tool(
    registry: &ToolRegistry,
    client: Arc<AiClient>,
    cancellation: AgentCancellation,
) {
    let children = registry.child_agent_registry();
    registry
        .register(Arc::new(SpawnAgentTool::new(
            client,
            cancellation,
            children,
        )))
        .await;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::agent::AgentCancellation;
    use crate::ai::client::{AiClient, AiClientConfig, MITSURO_SYSTEM_PROMPT};
    use crate::ai::format::get_format_handler;
    use crate::ai::models::ApiFormat;
    use crate::tools::registry::ToolRegistry;

    #[tokio::test]
    async fn acp_tools_exclude_unsandboxable_host_execution_tools() {
        let registry = ToolRegistry::new();

        register_acp_tools(&registry).await;

        assert!(registry.get("read").await.is_some());
        assert!(registry.get("write").await.is_some());
        assert!(registry.get("edit").await.is_some());
        assert!(registry.get("grep").await.is_some());
        assert!(registry.get("glob").await.is_some());
        assert!(registry.get("web_search").await.is_some());
        assert!(registry.get("web_fetch").await.is_some());
        assert!(registry.get("tool_search").await.is_some());
        assert!(registry.get("bash").await.is_none());
        assert!(registry.get("processes").await.is_none());
    }

    #[tokio::test]
    async fn default_wire_surface_is_bounded_but_catalog_remains_reachable() {
        let registry = ToolRegistry::new();
        register_all_tools(&registry).await;
        register_agent_tool(
            &registry,
            Arc::new(AiClient::new(AiClientConfig::default(), String::new())),
            AgentCancellation::new(),
        )
        .await;

        let wire_tools = registry.get_ai_tools().await;
        let catalog = registry.get_ai_tools_all().await;

        assert!(wire_tools.len() <= crate::tools::registry::DEFAULT_CODE_TOOL_LIMIT);
        assert_eq!(wire_tools.len(), 11);
        assert!(wire_tools.iter().any(|tool| tool.name == "tool_search"));
        assert!(wire_tools.iter().any(|tool| tool.name == "edit"));
        assert!(wire_tools.iter().any(|tool| tool.name == "write"));
        assert!(!wire_tools.iter().any(|tool| tool.name == "apply_patch"));
        assert!(catalog.len() > wire_tools.len());
        assert!(catalog.iter().any(|tool| tool.name == "memory"));
        assert!(catalog.iter().any(|tool| tool.name == "apply_patch"));
        assert!(catalog.iter().any(|tool| tool.name == "browser_check"));
        assert!(!wire_tools.iter().any(|tool| tool.name == "browser_check"));
        for tool in &catalog {
            let serialized = serde_json::to_string(&tool.input_schema).expect("serialize schema");
            assert!(
                !serialized.contains("\"oneOf\"")
                    && !serialized.contains("\"anyOf\"")
                    && !serialized.contains("\"allOf\"")
                    && !serialized.contains("\"const\""),
                "tool '{}' schema uses provider-hostile JSON Schema keywords: {}",
                tool.name,
                serialized
            );
        }
        let spawn = catalog
            .iter()
            .find(|tool| tool.name == "spawn_agent")
            .expect("spawn_agent tool should be registered");
        assert_eq!(spawn.input_schema["required"], serde_json::json!(["task"]));
        assert!(catalog.iter().all(|tool| tool.name != "agent"));

        let provider_tools =
            get_format_handler(ApiFormat::OpenAIResponses).convert_tools(&wire_tools);
        assert!(serde_json::to_string(&provider_tools)
            .expect("serialize provider tools")
            .contains("spawn_agent"));
        for (tool, provider_tool) in wire_tools.iter().zip(provider_tools.iter()) {
            println!(
                "tool_schema name={} bytes={}",
                tool.name,
                serde_json::to_vec(provider_tool).unwrap().len()
            );
        }
        let tool_bytes = serde_json::to_vec(&provider_tools).unwrap().len();
        let base_prompt_bytes = MITSURO_SYSTEM_PROMPT.len();
        let fixed_bytes = base_prompt_bytes + tool_bytes;
        let estimated_tokens = fixed_bytes.div_ceil(4);
        println!(
            "default_tool_count={} base_prompt_bytes={} tool_bytes={} fixed_bytes={} estimated_tokens={}",
            wire_tools.len(),
            base_prompt_bytes,
            tool_bytes,
            fixed_bytes,
            estimated_tokens
        );
        assert!(
            estimated_tokens <= 4_500,
            "fixed no-project budget exceeded: tool_count={} base_prompt_bytes={} tool_bytes={} fixed_bytes={} estimated_tokens={} ceiling=4500",
            wire_tools.len(),
            base_prompt_bytes,
            tool_bytes,
            fixed_bytes,
            estimated_tokens
        );
    }
}
