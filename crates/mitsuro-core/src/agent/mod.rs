//! Agent system for Mitsuro
//!
//! ## Orchestrator (the canonical agentic loop)
//! - `AgenticOrchestrator` - Unified loop: streaming, tools, plans, failure detection
//! - `LoopEvent` / `LoopInput` - Event protocol between orchestrator and consumers
//! - `OrchestratorConfig` / `OrchestratorServices` - Configuration and dependencies
//!
//! ## Core Components
//! - `LoopEvent` / `LoopInput` - The single canonical event protocol
//! - `AgentCancellation` - Proper task cancellation
//!
//! ## Hooks
//! - `SafetyHook` - Blocks dangerous bash commands
//! - `LoggingHook` - Logs all tool executions
//! - `UserHookManager` - User-configurable hooks
//!
//! ## Pinch (Context Continuation)
//! - `PinchContext` - Structured context for session transitions
//! - `SummarizationResult` - Output from summarization agent
//!
//! ## Child Agents (`spawn_agent`)
//! - `subagent` - Streaming child `AgenticOrchestrator` runner + git worktree isolation

pub mod cancellation;
pub mod compaction;
pub mod constants;
pub mod context;
pub mod context_ledger;
pub mod executor;
pub mod failure;
pub mod history_policy;
pub mod hooks;
pub mod loop_events;
pub(crate) mod loop_kernel;
mod observability;
mod orchestrator;
pub mod pinch_context;
pub mod plan_handler;
pub mod progress;
pub mod run_spec;
pub mod state;
pub mod stream;
pub mod subagent;
pub mod summarizer;
mod tool_control;
pub mod user_hooks;

pub use cancellation::AgentCancellation;
pub(crate) use compaction::estimate_with_usage as estimate_tokens_with_usage;
pub use compaction::{
    effective_context_window_for_runtime, estimate_rendered_request_tokens,
    run_compaction_pipeline, CompactionManager, CompactionRequest, CompactionRequestBudget,
    CompactionResult, CompactionTrigger, RenderedRequestTokenEstimate,
};
pub use context::{
    build_plan_context, build_project_context, build_skills_context, inject_context,
};
pub use hooks::{LoggingHook, PlanModeHook, SafetyHook};
pub use loop_events::{LoopEvent, LoopInput, PlanTaskInfo, ProviderRequestSnapshot};
pub use observability::{ProviderCallTraceContext, ProviderCallTraceOutcome};
pub use orchestrator::{
    plan_interrupted_tool_recovery, InterruptedToolRecoveryPlan, OrchestratorServices,
};
pub use pinch_context::{PinchContext, PinchContextInput};
pub use progress::{ActionClass, ProgressGuardAction, ProgressGuardTelemetry, ProgressLedger};
pub use run_spec::{
    RunContextMode, RunKernel, RunProvenance, RunSpec, RunSpecBuilder, RunSpecError,
};
pub use state::{AgentConfig, RunBudget, RunBudgetResolution, RunBudgetSource};
pub use subagent::{
    parse_child_completion_text, ChildAgentRegistry, ChildAgentSnapshot, ChildAgentStatus,
    ChildCompletionEvent, ParsedChildCompletion, SpawnAgentMode, SpawnAgentModel, SpawnAgentOutput,
    SpawnAgentRequest, WorktreeDiffSummary, BACKGROUND_AGENT_COMPLETE_PREFIX,
};
pub use summarizer::{generate_summary, SummarizationResult};
pub use user_hooks::{
    PackageHookConfig, PackageHookLoadReport, UserHook, UserHookExecutor, UserHookManager,
    UserHookResult, UserHookSource, UserHookType, UserPostToolHook, UserPreToolHook,
};
