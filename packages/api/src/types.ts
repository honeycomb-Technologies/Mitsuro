// ============================================================================
// Session Types
// ============================================================================

export interface SessionResponse {
  id: string;
  title: string;
  /** Latest durable execution state. Present on session-list responses. */
  agent_state?: string | null;
  token_count?: number | null;
  working_dir: string | null;
  project_dir: string | null;
  workspace_mode: WorkspaceMode;
  session_type: SessionType;
  parent_session_id: string | null;
  mode: SessionMode;
  updated_at: string;
  model?: string | null;
  /** Exact provider/auth/transport identity selected for this session. */
  model_key?: ModelKey | null;
  /** Catalog revision observed when model_key was selected. */
  model_catalog_revision?: string | null;
  target_branch?: string | null;
  permission_mode: PermissionMode;
  pinned_at?: string | null;
  archived_at?: string | null;
}

export interface SessionWithMessagesResponse {
  session: SessionResponse;
  messages: MessageResponse[];
}

export interface SessionChildAgentResponse {
  child_session_id: string;
  parent_session_id: string;
  title: string;
  task: string;
  mode: string;
  model: string;
  background: boolean;
  worktree: boolean;
  status: "running" | "completed" | "failed" | "cancelled";
  current_tool: string | null;
  tool_calls: number;
  tokens_used: number;
  started_at_ms: number | null;
  finished_at_ms: number | null;
  stop_reason: string | null;
  summary: string | null;
  recent_activity?: string[];
  updated_at: string;
}

export interface RecoveryToolArguments {
  value: unknown;
  redacted_paths?: string[];
}

export interface RecoveryToolCall {
  id: string;
  name: string;
  arguments?: RecoveryToolArguments | null;
}

export interface PendingQuestionOptionSnapshot {
  label: string;
  description?: string | null;
}

export interface PendingQuestionSnapshot {
  header: string;
  question: string;
  options?: PendingQuestionOptionSnapshot[];
  multi_select?: boolean;
}

export interface PendingPlanTaskSnapshot {
  description: string;
  completed: boolean;
}

export type PendingInteractionSnapshot =
  | {
    kind: "tool_approval";
    tool_call: RecoveryToolCall;
  }
  | {
    kind: "ask_user_question";
    tool_call_id: string;
    questions: PendingQuestionSnapshot[];
  }
  | {
    kind: "plan_confirm";
    tool_call_id: string;
    title: string;
    task_count: number;
    tasks?: PendingPlanTaskSnapshot[];
  };

export interface SessionRecoveryState {
  schema_version: number;
  status: string;
  stop_reason: string | null;
  last_error: string | null;
  partial_assistant: PartialAssistantState;
  pending_interactions?: PendingInteractionSnapshot[];
  decision: Record<string, unknown>;
}

export interface PartialAssistantState {
  text: string;
  citations?: Citation[];
  thinking?: string;
  tool_calls: RecoveryToolCall[];
}

export interface SessionStateResponse {
  id: string;
  agent_state: string;
  started_at: string | null;
  last_event_at: string | null;
  mode: SessionMode;
  permission_mode: PermissionMode;
  workflow?: WorkflowSnapshot | null;
  recovery?: SessionRecoveryState | null;
  pending_interactions?: PendingInteractionSnapshot[];
  live_partial_assistant?: PartialAssistantState | null;
  delegated_tools?: DelegatedToolStateResponse[];
  recent_delegated_runs?: DelegatedRunResponse[];
  delegated_run_summaries?: DelegatedRunSummaryResponse[];
  delegation_groups?: DelegationGroupStateResponse[];
  delegation_events?: DelegationEventResponse[];
  delegation_event_cursor?: number | null;
  last_event_sequence?: number | null;
  agent_stream_generation?: number;
  agent_stream_sequence?: number;
}

export type DelegationGroupState =
  | "created"
  | "queued"
  | "running"
  | "ready_for_parent"
  | "synthesizing"
  | "complete"
  | "degraded"
  | "failed"
  | "cancelled";

export type DelegationTaskState =
  | "created"
  | "queued"
  | "leased"
  | "running"
  | "retrying"
  | "complete"
  | "degraded"
  | "failed"
  | "cancelled";

export interface DelegationTaskStateResponse {
  delegation_task_id: string;
  task_key: string;
  role: "explore" | "build" | "planner" | "verifier";
  objective?: string;
  provider?: string | null;
  model?: string | null;
  working_dir?: string | null;
  state: DelegationTaskState;
  attempt_count: number;
  integration_state?: "pending" | "ready" | "failed" | null;
  depends_on?: string[];
  write_intent?: string[];
  created_at?: string;
  updated_at: string;
  completed_at?: string | null;
}

export interface DelegationGroupStateResponse {
  delegation_group_id: string;
  parent_tool_call_id?: string | null;
  state: DelegationGroupState;
  execution_mode: "foreground" | "detached";
  max_parallelism?: number;
  effective_parallelism?: number;
  parent_continuation_state:
    | "not_requested"
    | "pending"
    | "queued"
    | "promoted";
  tasks: DelegationTaskStateResponse[];
  created_at?: string;
  updated_at: string;
  completed_at?: string | null;
}

export type KnownDelegationEventType =
  | "group_created"
  | "group_queued"
  | "group_state_changed"
  | "task_claimed"
  | "task_running"
  | "task_activity"
  | "task_conversation"
  | "task_state_changed"
  | "parent_continuation_queued"
  | "parent_continuation_promoted";

/**
 * Event kinds are forward-compatible protocol strings. Known values retain
 * literal completion while newer values remain visible to older clients.
 */
export type DelegationEventType =
  | KnownDelegationEventType
  | (string & Record<never, never>);

export interface DelegationEventResponse {
  event_id: number;
  parent_session_id: string;
  delegation_group_id: string;
  delegation_task_id?: string | null;
  event_type: DelegationEventType;
  payload: Record<string, unknown>;
  created_at: string;
}

export type GoalStatus =
  | "draft"
  | "active"
  | "paused"
  | "blocked"
  | "completed"
  | "cancelled";
export type CriterionStatus = "pending" | "passed" | "failed" | "waived";
export type PlanRevisionStatus =
  | "proposed"
  | "approved"
  | "active"
  | "superseded"
  | "completed"
  | "cancelled";
export type WorkflowStepStatus =
  | "pending"
  | "in_progress"
  | "blocked"
  | "completed"
  | "failed"
  | "skipped"
  | "cancelled";
export type AttemptStatus =
  | "running"
  | "paused"
  | "succeeded"
  | "failed"
  | "cancelled";

export interface WorkflowGoal {
  id: string;
  session_id: string;
  title: string;
  objective: string;
  constraints: string[];
  status: GoalStatus;
  status_reason?: string | null;
  needs_definition: boolean;
  revision: number;
  token_budget?: number | null;
  tokens_used: number;
  source: string;
  legacy_plan_id?: string | null;
  created_at: string;
  updated_at: string;
  activated_at?: string | null;
  completed_at?: string | null;
  cancelled_at?: string | null;
}

export interface GoalCriterion {
  id: string;
  goal_id: string;
  position: number;
  description: string;
  required: boolean;
  status: CriterionStatus;
  evidence: string[];
  verifier?: string | null;
  verified_at?: string | null;
}

export interface WorkflowPlanRevision {
  id: string;
  goal_id: string;
  revision_number: number;
  status: PlanRevisionStatus;
  title: string;
  rationale?: string | null;
  source_message_id?: number | null;
  predecessor_id?: string | null;
  legacy_markdown?: string | null;
  created_at: string;
  approved_at?: string | null;
  completed_at?: string | null;
}

export interface WorkflowStep {
  id: string;
  plan_revision_id: string;
  parent_step_id?: string | null;
  display_key: string;
  position: number;
  description: string;
  context?: string | null;
  acceptance_criteria: string[];
  required: boolean;
  status: WorkflowStepStatus;
  outcome?: string | null;
  evidence: string[];
  claimed_attempt_id?: string | null;
  revision: number;
  created_at: string;
  started_at?: string | null;
  completed_at?: string | null;
}

export interface WorkflowStepDependency {
  step_id: string;
  depends_on_step_id: string;
}

export interface WorkflowExecutionAttempt {
  id: string;
  goal_id: string;
  plan_revision_id?: string | null;
  step_id?: string | null;
  status: AttemptStatus;
  stop_reason?: string | null;
  permission_mode: string;
  goal_revision_at_start: number;
  max_turns: number;
  max_tool_calls: number;
  max_wall_time_secs: number;
  max_research_actions: number;
  turn_count: number;
  tool_call_count: number;
  research_action_count: number;
  progress_revision: number;
  blocker_fingerprint?: string | null;
  blocker_streak: number;
  started_at: string;
  updated_at: string;
  ended_at?: string | null;
}

export interface WorkflowSnapshot {
  schema_version: number;
  aggregate_revision: number;
  collaboration_mode: "default" | "plan";
  permission_mode: string;
  goal: WorkflowGoal;
  criteria: GoalCriterion[];
  plan_revision?: WorkflowPlanRevision | null;
  steps: WorkflowStep[];
  dependencies: WorkflowStepDependency[];
  latest_attempt?: WorkflowExecutionAttempt | null;
  allowed_actions: string[];
}

export interface WorkflowMutation {
  changed: boolean;
  operation_id: string;
  snapshot: WorkflowSnapshot;
}

export interface CriterionInput {
  description: string;
  required?: boolean;
}

export interface CreateGoalInput {
  title: string;
  objective: string;
  constraints?: string[];
  criteria: CriterionInput[];
  token_budget?: number | null;
}

export interface EditGoalInput {
  title?: string;
  objective?: string;
  constraints?: string[];
  criteria?: CriterionInput[];
  token_budget?: number | null;
}

export interface WorkflowStepProposalInput {
  display_key: string;
  description: string;
  context?: string | null;
  parent_display_key?: string | null;
  dependencies?: string[];
  acceptance_criteria?: string[];
  required?: boolean;
}

export interface WorkflowPlanProposalInput {
  title: string;
  rationale?: string | null;
  source_message_id?: number | null;
  predecessor_id?: string | null;
  legacy_markdown?: string | null;
  steps: WorkflowStepProposalInput[];
}

interface WorkflowCommandBase {
  operation_id: string;
  goal_id: string;
  expected_revision: number;
}

export type WorkflowCommand =
  | { action: "create_goal"; operation_id: string; goal: CreateGoalInput }
  | {
    action: "import_legacy_plan";
    operation_id: string;
    goal: CreateGoalInput;
  }
  | ({ action: "edit_goal"; goal: EditGoalInput } & WorkflowCommandBase)
  | (
    & { action: "propose_plan"; plan: WorkflowPlanProposalInput }
    & WorkflowCommandBase
  )
  | ({
    action: "approve_plan";
    plan_revision_id: string;
  } & WorkflowCommandBase)
  | ({ action: "activate_goal" } & WorkflowCommandBase)
  | ({ action: "pause_goal"; reason: string } & WorkflowCommandBase)
  | ({ action: "resume_goal" } & WorkflowCommandBase)
  | ({ action: "block_goal"; reason: string } & WorkflowCommandBase)
  | ({ action: "cancel_goal"; reason?: string | null } & WorkflowCommandBase)
  | ({
    action: "start_attempt";
    attempt: {
      step_id?: string | null;
      permission_mode: PermissionMode;
      max_turns: number;
      max_tool_calls: number;
      max_wall_time_secs: number;
      max_research_actions: number;
    };
  } & WorkflowCommandBase)
  | ({
    action: "claim_step";
    attempt_id: string;
    step_id: string;
  } & WorkflowCommandBase)
  | ({
    action: "record_attempt_progress";
    attempt_id: string;
    progress: {
      turn_count: number;
      tool_call_count: number;
      research_action_count: number;
      material_progress: boolean;
      blocker_fingerprint?: string | null;
    };
  } & WorkflowCommandBase)
  | ({
    action: "complete_step";
    step_id: string;
    completion: {
      attempt_id: string;
      outcome: string;
      evidence: string[];
    };
  } & WorkflowCommandBase)
  | ({
    action: "finish_attempt";
    attempt_id: string;
    status: Exclude<AttemptStatus, "running">;
    reason: string;
  } & WorkflowCommandBase)
  | ({
    action: "set_criterion";
    criterion_id: string;
    criterion: {
      status: CriterionStatus;
      evidence: string[];
      verifier: string;
    };
  } & WorkflowCommandBase)
  | ({ action: "complete_goal" } & WorkflowCommandBase);

// ============================================================================
// Message Types
// ============================================================================

export interface MessageContent {
  type: "text" | "tool_use" | "tool_result" | "thinking";
  text?: string;
  id?: string;
  name?: string;
  input?: Record<string, unknown>;
  tool_use_id?: string;
  content?: string;
  thinking?: string;
  citations?: Citation[];
}

/** Source annotation attached to the text block it supports. */
export interface Citation {
  url: string;
  title: string;
  cited_text: string;
}

export interface MessageResponse {
  role: "user" | "assistant";
  content: MessageContent[];
}

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  content: string;
  thinking?: string;
  attachments?: ChatMessageAttachment[];
  toolCalls?: ToolCall[];
  renderParts?: ChatRenderPart[];
  isQueued?: boolean;
  queuedUntilNextRun?: boolean;
  kind?: "recovery_notice" | "live_partial" | "streaming" | "compaction_boundary";
}

export type ChatRenderPart =
  | {
    type: "text";
    id: string;
    content: string;
    citations?: Citation[];
  }
  | {
    type: "thinking";
    id: string;
    content: string;
  }
  | {
    type: "tool";
    id: string;
    toolCallId: string;
  }
  | {
    type: "attachments";
    id: string;
  };

export interface ChatMessageAttachment {
  type: "image" | "file";
  name?: string;
  mimeType?: string;
  uri?: string;
  base64?: string;
}

export interface ToolCall {
  id: string;
  name: string;
  description?: string;
  arguments?: Record<string, unknown>;
  output?: string;
  delegatedRunId?: string;
  delegated?: DelegatedArtifactState;
  status:
    | "pending"
    | "running"
    | "success"
    | "partial"
    | "error"
    | "awaiting_approval";
}

// ============================================================================
// Chat Request
// ============================================================================

export interface ToolResultRequest {
  session_id: string;
  tool_call_id: string;
  result: string;
  fast_mode?: boolean;
  thinking_enabled?: ThinkingLevel | boolean;
  permission_mode?: PermissionMode;
}

export interface ChatRequest {
  session_id?: string;
  message: string;
  content?: ContentBlock[];
  project_dir?: string | null;
  working_dir?: string | null;
  workspace_mode?: WorkspaceMode;
  target_branch?: string | null;
  targetBranch?: string | null;
  session_type?: SessionType;
  /** @deprecated Research is automatic in Chat; this compatibility field is ignored. */
  research_enabled?: boolean;
  /** Legacy model slug. Prefer model_key when it is available. */
  model?: string;
  /** Exact provider/auth/transport identity for a new or continued turn. */
  model_key?: ModelKey;
  thinking_enabled?: boolean | string;
  fast_mode?: boolean;
  permission_mode?: PermissionMode;
  /** Optional per-turn subset of the tools selected by server policy. */
  allowed_tools?: string[];
  mode?: SessionMode;
  /** Optional pre-creation or session draft key to clear atomically on send. */
  draft_key?: string;
}

export interface SteerRequest {
  session_id: string;
  message: string;
  content?: ContentBlock[];
}

export interface SteerResponse {
  status: "accepted" | "queued";
  pending_id: string;
  active_run_id?: string | null;
  staged_input_id?: string | null;
  successor_run_id?: string | null;
}

export interface AgentControlLeaseSummary {
  client_id: string;
  expires_at: string;
}

export interface AgentControlState {
  session_id: string;
  controller?: AgentControlLeaseSummary | null;
  ttl_seconds: number;
}

export interface AgentControlLease {
  resource_id: string;
  client_id: string;
  lease_token: string;
  expires_at: string;
}

export interface TakeAgentControlResponse {
  lease: AgentControlLease;
}

export type ContentBlock = TextContent | ImageContent;

export interface TextContent {
  type: "text";
  text: string;
  citations?: Citation[];
}

export type ImageSource = Base64ImageSource | UrlImageSource;

export interface Base64ImageSource {
  type: "base64";
  media_type: string;
  data: string;
}

export interface UrlImageSource {
  type: "url";
  url: string;
}

export interface ImageContent {
  type: "image";
  source: ImageSource;
}

// ============================================================================
// Delegation Types
// ============================================================================

export type DelegatedToolKind = "explore" | "plan" | "verify" | "build";
export type DelegatedProgressStatus =
  | "created"
  | "queued"
  | "leased"
  | "running"
  | "retrying"
  | "complete"
  | "degraded"
  | "cancelled"
  | "failed";
export type DelegatedRunStage =
  | "created"
  | "running"
  | "synthesizing"
  | "complete"
  | "degraded"
  | "failed"
  | "cancelled";

export interface DelegatedProgressEvent {
  delegated_run_id: string;
  tool_call_id: string;
  kind: DelegatedToolKind;
  stage: DelegatedRunStage;
  parent_session_id: string;
  task_id: string;
  agent_name: string;
  status: DelegatedProgressStatus;
  tool_count: number;
  tokens: number;
  current_action?: string | null;
  completion_summary?: string | null;
  lines_added: number;
  lines_removed: number;
  completed_plan_task?: string | null;
}

export interface DelegatedAgentState {
  taskId: string;
  name: string;
  status:
    | "pending"
    | "running"
    | "complete"
    | "degraded"
    | "cancelled"
    | "failed";
  success?: boolean;
  usableEvidence?: boolean;
  degradedSuccess?: boolean;
  termination?: string;
  outcomeReason?: string;
  toolCount: number;
  tokens: number;
  currentAction?: string;
  completionSummary?: string;
  linesAdded: number;
  linesRemoved: number;
  completedPlanTask?: string;
  /** Exact durable task state; `status` remains the compatibility projection. */
  taskState?: DelegationTaskState;
  /** Number of execution attempts already started for this logical task. */
  attemptCount?: number;
}

export interface DelegatedArtifactState {
  kind: DelegatedToolKind;
  name?: string;
  capabilities?: Array<"read" | "write" | "execute">;
  delegatedRunId?: string;
  stage?: DelegatedRunStage;
  /** Exact durable group state; `stage` remains the compatibility projection. */
  groupState?: DelegationGroupState;
  maxParallelism?: number;
  effectiveParallelism?: number;
  thinking?: string;
  message?: string;
  investigationSummary?: string;
  humanReview?: string;
  outcome?: "success" | "partial" | "failed" | "cancelled";
  confidence?: "high" | "medium" | "low";
  structuralCoverage?: "high" | "medium" | "low";
  semanticCoverage?: "high" | "medium" | "low";
  agents: DelegatedAgentState[];
  filesExamined: string[];
  errors: string[];
  agentCount?: number;
  usableAgents?: number;
  degradedAgents?: number;
  cancelledAgents?: number;
  successfulAgents?: number;
  failedAgents?: number;
  filesExaminedCount?: number;
  outcomeReason?: string;
  totalTurns?: number;
  totalDurationMs?: number;
  coverageGapNotice?: string;
  linesAdded?: number;
  linesRemoved?: number;
  filesModified?: number;
  lockContentions?: number;
  totalLockWaitMs?: number;
  totalTargets?: number;
  activeTargets?: number;
  waitingTargets?: number;
  integratingTargets?: number;
  completedTargets?: number;
  pendingTargets?: number;
}

export interface DelegatedAgentStateResponse {
  task_id: string;
  agent_name: string;
  status: DelegatedProgressStatus;
  tool_count: number;
  tokens: number;
  current_action?: string | null;
  completion_summary?: string | null;
  lines_added: number;
  lines_removed: number;
  completed_plan_task?: string | null;
}

export interface DelegatedToolStateResponse {
  delegated_run_id: string;
  tool_call_id: string;
  kind: DelegatedToolKind;
  stage: DelegatedRunStage;
  parent_session_id?: string | null;
  agents: DelegatedAgentStateResponse[];
}

export interface DelegatedRunScopeResponse {
  label: string;
  path: string;
  kind: string;
}

export interface DelegatedRunResponse {
  delegated_run_id: string;
  parent_tool_call_id?: string | null;
  kind: DelegatedToolKind;
  stage: DelegatedRunStage;
  provider?: string | null;
  model?: string | null;
  resumable: boolean;
  resumed_from_run_id?: string | null;
  child_name?: string | null;
  capabilities?: Array<"read" | "write" | "execute">;
  target_scope: DelegatedRunScopeResponse[];
  human_review?: string | null;
  artifact?: Record<string, unknown> | null;
  updated_at: string;
}

export interface DelegatedRunSummaryResponse {
  delegated_run_id: string;
  parent_tool_call_id: string;
  kind: DelegatedToolKind;
  stage: DelegatedRunStage;
  child_name?: string | null;
  capabilities?: Array<"read" | "write" | "execute">;
  updated_at: string;
}

// ============================================================================
// Shared Push, Memory & Schedule Types
// ============================================================================

export interface SimpleOkResponse {
  ok: boolean;
}

export type NotificationDeliveryLevel = "all" | "important" | "silent";
export type PushPlatform = "ios" | "android";

export interface ExpoPushRegisterResponse {
  id: string;
  registered: boolean;
}

export type MemoryType = "user" | "feedback" | "project" | "reference";

export interface AgentMemory {
  id: string;
  memory_type: MemoryType;
  title: string;
  content: string;
  project_dir?: string;
  created_at: string;
  updated_at: string;
  content_preview?: string;
  content_chars?: number;
  truncated?: boolean;
}

export interface PromoteReportToMemoryResponse {
  created: boolean;
  memory: AgentMemory;
}

export interface MemorySnapshotResponse {
  snapshot: AgentMemory | null;
}

export type ScheduleStatus = "enabled" | "paused" | "completed" | "cancelled";

export type ScheduleWeekday =
  | "sunday"
  | "monday"
  | "tuesday"
  | "wednesday"
  | "thursday"
  | "friday"
  | "saturday";

export type MonthlyDayPolicy = "skip" | "last_day";

export type RecurrenceV1 =
  | { kind: "once"; at: string }
  | { kind: "daily"; start_date: string; time: string }
  | { kind: "weekdays"; start_date: string; time: string }
  | { kind: "weekly"; start_date: string; time: string; weekdays: ScheduleWeekday[] }
  | {
      kind: "monthly";
      start_date: string;
      time: string;
      day: number;
      invalid_day_policy: MonthlyDayPolicy;
    };

export interface DstPolicy {
  gap: "shift_forward" | "skip";
  fold: "first" | "second";
}

export interface Schedule {
  id: string;
  owner_user_id?: string | null;
  title: string;
  prompt: string;
  project_dir?: string | null;
  recurrence: RecurrenceV1;
  timezone: string;
  dst_policy: DstPolicy;
  status: ScheduleStatus;
  model?: string | null;
  next_fire_at?: string | null;
  last_fired_at?: string | null;
  last_session_id?: string | null;
  last_error?: string | null;
  created_at: string;
  updated_at: string;
}

export interface CreateScheduleInput {
  title: string;
  prompt: string;
  project_dir?: string | null;
  recurrence: RecurrenceV1;
  timezone?: string;
  dst_policy?: DstPolicy;
  model?: string | null;
}

export interface UpdateScheduleInput {
  title?: string;
  prompt?: string;
  project_dir?: string | null;
  recurrence?: RecurrenceV1;
  timezone?: string;
  dst_policy?: DstPolicy;
  model?: string | null;
}

export interface ScheduleListResponse {
  schedules: Schedule[];
}

export interface RunScheduleResponse {
  schedule: Schedule;
  session_id: string;
}

// ============================================================================
// Stream Types
// ============================================================================

export interface PlanItem {
  id?: string;
  content: string;
  completed: boolean;
}

export interface SessionPinchedEvent {
  type: "session_pinched";
  reason: string;
  source_session_id: string;
  new_session_id: string;
  estimated_tokens_before: number;
}

export interface ContextCompactionStartedEvent {
  type: "context_compaction_started";
  reason: string;
}

export interface ContextCompactedEvent {
  type: "context_compacted";
  reason: string;
  estimated_tokens_before: number;
  estimated_tokens_after: number;
  replaced_messages: number;
  checkpoint_id: string;
  compaction_count: number;
}

export type SessionContinuationEvent =
  | SessionPinchedEvent
  | ContextCompactedEvent;

export interface WorkerInputStagedEvent {
  type: "worker_input_staged";
  worker_id: string;
  session_id: string;
  active_run_id: string;
  staged_input_id: string;
  successor_run_id?: string | null;
}

export interface WorkerResponseBoundaryEvent {
  type: "worker_response_pending" | "worker_response_committed";
  worker_id: string;
  session_id: string;
  run_id: string;
}

export interface UsageMetrics {
  /** Uncached input tokens billed at the provider's normal input rate. */
  promptTokens: number;
  /** Logical input: uncached input + cache writes + cache reads. */
  inputTokens: number;
  /** Generated output, including reasoning tokens. */
  completionTokens: number;
  /** Reasoning tokens contained within completionTokens. */
  reasoningTokens: number;
  cacheCreationInputTokens: number;
  cacheReadInputTokens: number;
  /** Logical input plus generated output. */
  totalTokens: number;
}

export type StreamEvent =
  | { type: "text_delta"; delta: string }
  | { type: "text_delta_with_citations"; delta: string; citations: Citation[] }
  | { type: "thinking_delta"; thinking?: string; delta?: string }
  | { type: "thinking_complete"; thinking: string; signature: string }
  | { type: "tool_call_start"; id: string; name: string }
  | {
    type: "tool_call_preparing";
    id: string;
    name: string;
    received_bytes: number;
  }
  | {
    type: "tool_call_complete";
    id: string;
    name: string;
    arguments: Record<string, unknown>;
  }
  | { type: "tool_executing"; id: string; name: string }
  | { type: "tool_output_delta"; id: string; delta: string }
  | ({ type: "delegated_progress" } & DelegatedProgressEvent)
  | { type: "delegation_event"; event: DelegationEventResponse }
  | { type: "tool_result"; id: string; output: string; is_error: boolean }
  | { type: "server_tool_start"; id: string; name: string }
  | { type: "server_tool_complete"; id: string; name: string }
  | { type: "web_search_results"; tool_use_id: string; results: unknown[] }
  | { type: "web_fetch_result"; tool_use_id: string; content: unknown }
  | { type: "server_tool_error"; tool_use_id: string; error_code: string }
  | { type: "awaiting_input"; tool_call_id: string; tool_name: string }
  | { type: "plan_update"; items: PlanItem[] }
  | {
    type: "workflow_updated";
    goal_id: string;
    aggregate_revision: number;
    operation_id: string;
  }
  | { type: "mode_change"; mode: string; reason?: string }
  | {
    type: "plan_complete";
    tool_call_id: string;
    title: string;
    task_count: number;
  }
  | {
    type: "usage";
    prompt_tokens: number;
    input_tokens?: number;
    completion_tokens: number;
    reasoning_tokens?: number;
    cache_creation_input_tokens?: number;
    cache_read_input_tokens?: number;
    total_tokens?: number;
  }
  | ContextCompactionStartedEvent
  | SessionPinchedEvent
  | ContextCompactedEvent
  | { type: "lagged"; skipped: number }
  | { type: "title_update"; title: string }
  | {
    type: "tool_approval_required";
    id: string;
    name: string;
    arguments: Record<string, unknown>;
  }
  | { type: "tool_approved"; id: string }
  | { type: "tool_denied"; id: string }
  | {
    type: "steering_injected";
    pending_id?: string;
    message: string;
  }
  | WorkerInputStagedEvent
  | WorkerResponseBoundaryEvent
  | { type: "turn_complete"; turn: number; has_more: boolean }
  | { type: "run_budget_resolved"; max_turns?: number | null; source: unknown }
  | { type: "provider_request_prepared"; turn: number; diagnostics: Record<string, unknown> }
  | {
    type: "microcompaction_applied";
    turn: number;
    generation: number;
    message_count: number;
    history_rewritten: boolean;
    tool_inputs_rewritten: boolean;
  }
  | { type: "progress_guard"; telemetry: Record<string, unknown> }
  | {
    type: "agent_background_started";
    delegated_run_id: string;
    agent_type: string;
    description: string;
  }
  | {
    type: "agent_background_completed";
    delegated_run_id: string;
    agent_type: string;
    success: boolean;
    summary: string;
  }
  | { type: "finish"; session_id: string; stop_reason: string }
  | { type: "error"; error: string }
  // Hive autonomous agent events
  | { type: "user_message"; title?: string; message: string; level: string }
  | { type: "agent_sleeping"; duration_secs: number; reason: string }
  | { type: "tick_injected"; tick_number: number }
  | {
    type: "classifier_decision";
    tool_name: string;
    decision: string;
    reason: string;
    stage: number;
  }
  | { type: "teammate_spawned"; name: string; role: string }
  | {
    type: "teammate_task_completed";
    name: string;
    task_id: string;
    result: string;
  }
  | {
    type: "teammate_task_failed";
    name: string;
    task_id: string;
    error: string;
  }
  | { type: "teammate_cancelled"; name: string };

export interface AgentStreamCursor {
  generation: number;
  sequence: number;
}

export interface AgentStreamEnvelope {
  generation: number;
  sequence: number;
  event: StreamEvent;
}

export interface StreamCallbacks {
  onSessionId?: (sessionId: string) => void;
  onTextDelta: (delta: string, citations?: Citation[]) => void;
  onThinkingDelta: (thinking: string) => void;
  onThinkingComplete?: (thinking: string, signature: string) => void;
  onToolCallStart: (id: string, name: string) => void;
  onToolCallPreparing?: (
    id: string,
    name: string,
    receivedBytes: number,
  ) => void;
  onToolCallComplete: (
    id: string,
    name: string,
    args: Record<string, unknown>,
  ) => void;
  onToolExecuting?: (id: string, name: string) => void;
  onToolResult: (id: string, output: string, isError: boolean) => void;
  onToolOutputDelta: (id: string, delta: string) => void;
  onServerToolStart?: (id: string, name: string) => void;
  onServerToolComplete?: (id: string, name: string) => void;
  onWebSearchResults?: (toolUseId: string, results: unknown[]) => void;
  onWebFetchResult?: (toolUseId: string, content: unknown) => void;
  onServerToolError?: (toolUseId: string, errorCode: string) => void;
  onAwaitingInput?: (toolCallId: string, toolName: string) => void;
  onDelegatedProgress?: (event: DelegatedProgressEvent) => void;
  onDelegationEvent?: (event: DelegationEventResponse) => void;
  onAgentBackgroundStarted?: (
    delegatedRunId: string,
    agentType: string,
    description: string,
  ) => void;
  onAgentBackgroundCompleted?: (
    delegatedRunId: string,
    agentType: string,
    success: boolean,
    summary: string,
  ) => void;
  onToolApprovalRequired?: (
    id: string,
    name: string,
    args: Record<string, unknown>,
  ) => void;
  onToolApproved?: (id: string) => void;
  onToolDenied?: (id: string) => void;
  onSteeringInjected?: (pendingId: string | undefined, message: string) => void;
  onWorkerInputStaged?: (event: WorkerInputStagedEvent) => void;
  onWorkerResponsePending?: (event: WorkerResponseBoundaryEvent) => void;
  onWorkerResponseCommitted?: (event: WorkerResponseBoundaryEvent) => void;
  onTurnComplete?: (turn: number, hasMore: boolean) => void;
  onPlanUpdate: (items: PlanItem[]) => void;
  onWorkflowUpdated?: (
    goalId: string,
    aggregateRevision: number,
    operationId: string,
  ) => void;
  onModeChange: (mode: string, reason?: string) => void;
  onPlanComplete: (
    toolCallId: string,
    title: string,
    taskCount: number,
  ) => void;
  onUsage: (
    promptTokens: number,
    completionTokens: number,
    metrics?: UsageMetrics,
  ) => void;
  onLagged?: (skipped: number) => void;
  onContextCompactionStarted?: (event: ContextCompactionStartedEvent) => void;
  onSessionPinched?: (event: SessionContinuationEvent) => void;
  onTitleUpdate: (title: string) => void;
  onFinish: (sessionId: string, stopReason?: string) => void;
  onError: (error: string) => void;
  // Hive autonomous agent callbacks
  onUserMessage?: (
    title: string | undefined,
    message: string,
    level: string,
  ) => void;
  onAgentSleeping?: (durationSecs: number, reason: string) => void;
  onTickInjected?: (tickNumber: number) => void;
  onClassifierDecision?: (
    toolName: string,
    decision: string,
    reason: string,
    stage: number,
  ) => void;
  onTeammateSpawned?: (name: string, role: string) => void;
  onTeammateTaskCompleted?: (
    name: string,
    taskId: string,
    result: string,
  ) => void;
  onTeammateTaskFailed?: (name: string, taskId: string, error: string) => void;
  onTeammateCancelled?: (name: string) => void;
}

// ============================================================================
// Git Types
// ============================================================================

export type GitDiffScope = "working_tree" | "branch";

export type GitShipMode = "direct_main" | "pull_request";

export interface GitStatusResponse {
  in_repo: boolean;
  repo_root: string | null;
  main_repo_root?: string | null;
  branch: string | null;
  default_branch?: string | null;
  head: string | null;
  upstream: string | null;
  has_remote?: boolean;
  is_unborn_head?: boolean;
  is_linked_worktree?: boolean;
  branch_files: number;
  branch_additions: number;
  branch_deletions: number;
  worktree_additions?: number;
  worktree_deletions?: number;
  pr_number: number | null;
  ahead: number;
  behind: number;
  staged: number;
  modified: number;
  untracked: number;
  conflicted: number;
  total_changes: number;
}

export interface GitChangedFile {
  path: string;
  status: string;
  additions: number;
  deletions: number;
}

export interface GitChangesResponse {
  in_repo: boolean;
  repo_root: string | null;
  scope?: GitDiffScope;
  base_ref?: string | null;
  files: GitChangedFile[];
  truncated?: boolean;
}

export interface GitFileDiffResponse {
  path: string;
  patch: string;
  truncated: boolean;
  binary: boolean;
}

export interface GitBranch {
  name: string;
  is_current: boolean;
  upstream: string | null;
  is_remote: boolean;
  checked_out_worktree?: string | null;
}

export interface GitBranchesResponse {
  repo_root: string;
  branches: GitBranch[];
}

export interface GitWorktree {
  path: string;
  branch: string | null;
  head: string | null;
  is_current: boolean;
  is_main?: boolean;
}

export interface GitWorktreesResponse {
  repo_root: string;
  worktrees: GitWorktree[];
}

export interface GitInitResponse {
  repo_root: string;
  branch: string;
  already_initialized: boolean;
  created_gitignore: boolean;
  status: GitStatusResponse;
}

export interface GitFetchResponse {
  fetched: boolean;
  status: GitStatusResponse;
}

export interface GitShipMessageResponse {
  message: string;
  generated_by_model: boolean;
}

export interface GitShipRequest {
  path?: string;
  message?: string;
  mode?: GitShipMode;
  cleanup_worktree?: boolean;
  files?: string[];
  model?: string;
}

export interface GitShipResponse {
  commit_sha: string | null;
  commit_message: string | null;
  branch: string;
  mode: GitShipMode;
  pushed: boolean;
  remote_ref: string | null;
  integrated_into_main: boolean;
  removed_worktree: string | null;
  new_working_dir: string | null;
  pr_url: string | null;
  pr_number: number | null;
  summary: string;
  status: GitStatusResponse;
}

export interface GitCreateWorktreeResponse {
  repo_root: string;
  worktree_path: string;
  branch: string;
  base_ref: string;
}

export interface GitRemoveWorktreeResponse {
  main_repo_root: string;
  removed_path: string;
  deleted_branch: string | null;
}

// ============================================================================
// Auth & Provider Types
// ============================================================================

export interface ProviderStatus {
  id: string;
  name: string;
  configured: boolean;
  has_oauth: boolean;
  supports_oauth: boolean;
  auth_methods?: Array<"api_key" | "oauth_browser" | "oauth_device" | "local_endpoint">;
  is_local?: boolean;
  base_url?: string | null;
  default_base_url?: string | null;
  context_window?: number | null;
  has_api_key?: boolean;
  discovered_models?: number | null;
  connection_error?: string | null;
}

export interface OAuthDeviceCodeInfo {
  user_code: string;
  verification_uri: string;
  verification_uri_complete?: string | null;
  expires_in: number;
}

export interface OAuthStartResponse {
  auth_url: string;
  provider: string;
  flow_type: "browser_callback" | "browser_process" | "device" | "paste_code";
  paste_code: boolean;
  device_code?: OAuthDeviceCodeInfo | null;
}

export interface OAuthStatusResponse {
  has_token: boolean;
  flow_active: boolean;
}

export interface OAuthExchangeResponse {
  success: boolean;
}

export interface TailscaleAccessResponse {
  status: string;
  url?: string | null;
  detail?: string | null;
}

export interface ServerAccessResponse {
  local_url: string;
  remote_access_enabled: boolean;
  remote_access_token_available: boolean;
  revealed_remote_access_token?: string | null;
  remote_launch_url?: string | null;
  tailscale: TailscaleAccessResponse;
}

// ============================================================================
// Presence Types
// ============================================================================

export type PresenceCapability = "observer" | "controller";

export interface SessionPresenceClientResponse {
  client_id: string;
  surface: string;
  capability: PresenceCapability;
  user_id?: string | null;
  last_seen_at: string;
  last_event_sequence?: number | null;
  stale: boolean;
}

export interface SessionPresenceResponse {
  session_id: string;
  active_viewers: number;
  active_controllers: number;
  stale_clients: number;
  clients: SessionPresenceClientResponse[];
}

// ============================================================================
// Model Types
// ============================================================================

/**
 * Provider-aware executable model identity.
 *
 * String-valued wire fields keep this client forward-compatible with new
 * providers, auth scopes, and API transports added by the server.
 */
export interface ModelKey {
  provider: string;
  model_id: string;
  auth_scope?: string | null;
  api_format: string;
}

export interface ModelInfo {
  /** Absent only when reading an older Mitsuro server response. */
  key?: ModelKey | null;
  id: string;
  display_name: string;
  provider: string;
  provider_id?: string | null;
  auth_scope?: string | null;
  api_format?: string | null;
  catalog_source?: string | null;
  catalog_revision?: string | null;
  context_window: number;
  max_output: number;
  /** Legacy flag retained for compatibility; prefer supported_reasoning_levels. */
  supports_thinking: boolean;
  reasoning_control?: ReasoningControl | null;
  supported_reasoning_levels?: ReasoningEffort[];
  default_reasoning_level?: ReasoningEffort | null;
  reasoning_is_mandatory?: boolean;
  supports_fast_mode?: boolean;
  fast_mode?: FastMode | null;
  supports_tools: boolean;
  supports_vision: boolean;
}

export type ReasoningEffort =
  | "none"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max"
  | "ultra";

export type ReasoningControl =
  | "open_ai_effort"
  | "anthropic_adaptive"
  | "anthropic_budget"
  | "boolean"
  | "output_only";

export type FastMode = "priority" | "anthropic_fast";

export interface ModelsResponse {
  models: ModelInfo[];
  default_model: string | null;
  /** Exact default selection; absent only on older Mitsuro servers. */
  default_model_key?: ModelKey | null;
}

// ============================================================================
// File Types
// ============================================================================

export interface TreeEntry {
  name: string;
  path: string;
  is_dir: boolean;
  children?: TreeEntry[];
}

// ============================================================================
// Preview / MCP / Skills Types
// ============================================================================

export type BrowserSessionKind = "interactive" | "agent";
export type BrowserSessionStatus =
  | "starting"
  | "ready"
  | "running"
  | "stopped"
  | "error";

export interface BrowserCapability {
  available: boolean;
  runtime: "agent-browser";
  version: string;
  executable?: string | null;
  live_stream: boolean;
  semantic_actions: boolean;
  agent_chat: boolean;
  control_leases: boolean;
  control_lease_version: number;
  control_lease_ttl_seconds: number;
  reason?: string | null;
}

/** Public controller identity; mutation authority is intentionally omitted. */
export interface BrowserControlLeaseSummary {
  client_id: string;
  expires_at: string;
}

/** Ephemeral, in-memory authority for one server-owned Browser session. */
export interface BrowserControlLease {
  resource_id: string;
  client_id: string;
  lease_token: string;
  expires_at: string;
}

export interface TakeBrowserControlResponse {
  lease: BrowserControlLease;
}

export interface BrowserSession {
  id: string;
  title: string;
  /** Canonical project directory frozen when the server-owned session is created. */
  project_dir: string;
  kind: BrowserSessionKind;
  status: BrowserSessionStatus;
  url?: string | null;
  /** Raw CDP is intentionally never exposed by Honey. */
  cdp_url?: null;
  debug_port?: null;
  stream_url?: string | null;
  viewers: number;
  controllers: number;
  controller?: BrowserControlLeaseSummary | null;
  last_error?: string | null;
  created_at: string;
  updated_at: string;
  viewport_mode: "mobile" | "desktop";
}

export interface BrowserSessionListResponse {
  sessions: BrowserSession[];
  capability: BrowserCapability;
}

export interface CreateBrowserSessionRequest {
  title?: string;
  /** Defaults to the authenticated workspace for older clients. */
  project_dir?: string;
  kind?: BrowserSessionKind;
  url?: string;
  launch_local?: boolean;
}

export type BrowserAction =
  | { type: "navigate"; url: string }
  | {
    type: "snapshot";
    interactive?: boolean;
    compact?: boolean;
    depth?: number;
  }
  | { type: "click"; target: string }
  | { type: "fill" | "type"; target: string; value: string }
  | { type: "press"; key: string }
  | { type: "hover"; target: string }
  | { type: "select"; target: string; values: string[] }
  | {
    type: "scroll";
    direction: "up" | "down" | "left" | "right";
    amount?: number;
  }
  | { type: "back" | "forward" | "reload" }
  | { type: "wait"; ms: number }
  | {
    type: "get";
    property: "text" | "html" | "value" | "title" | "url" | "count";
    target?: string;
  }
  | { type: "attribute"; target: string; name: string }
  | { type: "viewport"; mode: "mobile" | "desktop" };

export interface BrowserActionResponse {
  ok: boolean;
  results: unknown;
}

export interface BrowserAgentRequest {
  task: string;
  model?: string;
  max_steps?: number;
}

export interface BrowserAgentResponse {
  ok: boolean;
  result?: string | null;
  error?: string | null;
}

export interface PreviewSettings {
  enabled: boolean;
  auto_refresh_secs: number;
  show_only_http_like: boolean;
  probe_timeout_ms: number;
  allow_force_open_non_http: boolean;
  pinned_ports: number[];
  hidden_ports: number[];
  blocked_ports: number[];
}

export interface PreviewSettingsPatch {
  enabled?: boolean;
  auto_refresh_secs?: number;
  show_only_http_like?: boolean;
  probe_timeout_ms?: number;
  allow_force_open_non_http?: boolean;
  pinned_ports?: number[];
  hidden_ports?: number[];
  blocked_ports?: number[];
}

export type PortProbeStatus =
  | "ok"
  | "timeout"
  | "conn_refused"
  | "non_http"
  | "error";

export interface PortEntry {
  port: number;
  name: string;
  description: string | null;
  command: string | null;
  pid: number | null;
  source: string;
  active: boolean;
  pinned: boolean;
  is_http_like: boolean;
  is_previewable_http: boolean;
  probe_status: PortProbeStatus;
  last_probe_ms: number | null;
  preview_path: string;
}

export interface PortListResponse {
  ports: PortEntry[];
  settings: PreviewSettings;
  discovery_error?: string | null;
}

export interface McpToolResponse {
  name: string;
  description?: string | null;
}

export interface McpServerResponse {
  name: string;
  server_type: string;
  status: string;
  connected: boolean;
  tool_count: number;
  tools: McpToolResponse[];
  error?: string | null;
}

export type SkillSource = "global" | "project" | "package";

export interface SkillInfo {
  name: string;
  description: string;
  version?: string | null;
  author?: string | null;
  tags: string[];
  source: SkillSource;
  origin: string;
  path: string;
  enabled: boolean;
  permission: "allow" | "ask" | "deny";
  model_invocable: boolean;
}

// ============================================================================
// Common Types
// ============================================================================

export type SessionMode = "build" | "plan";
export type SessionType = "chat" | "code" | "hive";
export type PermissionMode = "supervised" | "autonomous";
export type WorkspaceMode = "neutral" | "selected" | "created";
export type ThinkingLevel =
  | "off"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max"
  | "ultra";

// ============================================================================
// Report Types
// ============================================================================

export interface ReportSummary {
  id: string;
  title: string;
  summary: string;
  tags: string[];
  created_at: string;
  project_dir?: string;
}

export interface Report extends ReportSummary {
  content: string;
  sources: string[];
  session_id: string;
}

// ============================================================================
// Projects, Cross-Thread Search, Queue, Tasks, Tree & Durable Waits
// ============================================================================

export interface ProjectDto {
  id: string;
  name: string;
  root_path?: string | null;
  default_branch?: string | null;
  settings: Record<string, unknown>;
  is_system: boolean;
  thread_count: number;
  created_at: string;
  updated_at: string;
}

export interface CreateProjectRequest {
  name: string;
  root_path?: string | null;
  default_branch?: string | null;
  settings?: Record<string, unknown>;
}

export interface UpdateProjectRequest {
  name?: string;
  root_path?: string | null;
  default_branch?: string | null;
  settings?: Record<string, unknown>;
}

export interface ProjectListResponse {
  projects: ProjectDto[];
}

export interface ThreadSearchHitDto {
  message_id: number;
  session_id: string;
  session_title: string;
  project_id?: string | null;
  project_dir?: string | null;
  role: string;
  snippet: string;
  created_at: string;
  rank: number;
}

export interface ThreadSearchResponse {
  query: string;
  hits: ThreadSearchHitDto[];
}

export type QueuedInputStatus =
  | "queued"
  | "processing"
  | "completed"
  | "cancelled";

export interface QueuedInputDto {
  id: string;
  session_id: string;
  client_turn_id?: string | null;
  content: unknown;
  status: QueuedInputStatus;
  created_at: string;
  updated_at: string;
}

export interface EnqueueInputRequest {
  content: unknown;
  client_turn_id?: string | null;
}

export interface QueuedInputListResponse {
  session_id: string;
  items: QueuedInputDto[];
}

export type ThreadTaskStatus =
  | "pending"
  | "in_progress"
  | "completed"
  | "skipped";

export interface ThreadTaskDto {
  id: string;
  session_id: string;
  position: number;
  title: string;
  status: ThreadTaskStatus;
  notes?: string | null;
  created_at: string;
  updated_at: string;
}

export interface CreateThreadTaskRequest {
  title: string;
  status?: ThreadTaskStatus;
  position?: number;
  notes?: string | null;
}

export interface UpdateThreadTaskRequest {
  title?: string;
  status?: ThreadTaskStatus;
  position?: number;
  notes?: string | null;
}

export interface ReplaceThreadTasksRequest {
  tasks: CreateThreadTaskRequest[];
}

export interface ThreadTaskListResponse {
  session_id: string;
  tasks: ThreadTaskDto[];
}

export interface SessionTreeNode {
  id: number;
  parent_message_id: number | null;
  role: string;
  entry_kind: string;
  compaction_checkpoint_id: string | null;
  preview: string;
  created_at: string;
  on_active_branch: boolean;
  is_active_leaf: boolean;
  is_branch_leaf: boolean;
  depth: number;
}

export interface SessionTree {
  session_id: string;
  active_leaf_id: number | null;
  active_branch_ids: number[];
  leaf_ids: number[];
  nodes: SessionTreeNode[];
}

export interface SwitchBranchRequest {
  target_message_id: number;
  summarize_abandoned?: boolean;
  branch_summary?: string | null;
}

export interface BranchSwitchResult {
  session_id: string;
  previous_leaf_id: number | null;
  active_leaf_id: number;
  branch_summary_message_id: number | null;
  active_message_count: number;
}

export type SessionWaitKind = "timer" | "child_run" | "process" | "webhook";
export type SessionWaitStatus = "pending" | "fired" | "cancelled" | "failed";

export interface SessionWait {
  wait_id: string;
  session_id: string;
  kind: SessionWaitKind;
  target_id: string | null;
  wake_at: string | null;
  payload_json: string;
  status: SessionWaitStatus;
  fired_at: string | null;
  error: string | null;
  created_at: string;
  updated_at: string;
}

export interface CreateSessionWaitRequest {
  kind: SessionWaitKind;
  target_id?: string | null;
  wake_at?: string | null;
  payload?: unknown;
}

export interface SessionWaitListResponse {
  session_id: string;
  waits: SessionWait[];
}

// ============================================================================
// Live Multi-Surface Sync & Composer Drafts
// ============================================================================

export interface SessionDraftDto {
  draft_key: string;
  session_id?: string | null;
  text: string;
  revision: number;
  cursor_offset?: number | null;
  updated_by_client_id?: string | null;
  updated_by_surface?: string | null;
  updated_at?: string | null;
}

export interface UpdateDraftRequest {
  text: string;
  cursor_offset?: number | null;
  base_revision?: number | null;
  client_id?: string | null;
  surface?: string | null;
}

export interface WorkspaceContinuityResponse {
  recommended_session_id?: string | null;
  recommendation_reason?: string | null;
  global_active_session_id?: string | null;
  global_active_surface?: string | null;
  directory_session_id?: string | null;
  live_session_ids: string[];
  active_drafts: SessionDraftDto[];
}

export interface SyncSessionSummaryDto {
  id: string;
  title: string;
  agent_state: string;
  session_type: string;
  mode: string;
  permission_mode: string;
  model?: string | null;
  working_dir?: string | null;
  project_dir?: string | null;
  token_count: number;
  pinned: boolean;
  archived: boolean;
  has_draft: boolean;
  updated_at: string;
}

export interface SyncPresenceClientDto {
  client_id: string;
  surface: string;
  capability: string;
  typing: boolean;
  last_seen_at: string;
}

export type SyncClientMessage =
  | {
      type: "hello";
      client_id: string;
      surface: string;
      working_dir?: string | null;
    }
  | {
      type: "subscribe_session";
      session_id: string;
      after_generation?: number;
      after_sequence?: number;
      focus?: boolean;
    }
  | {
      type: "unsubscribe_session";
      session_id: string;
    }
  | {
      type: "subscribe_draft";
      draft_key: string;
    }
  | {
      type: "unsubscribe_draft";
      draft_key: string;
    }
  | {
      type: "update_draft";
      draft_key: string;
      session_id?: string | null;
      text: string;
      cursor_offset?: number | null;
      base_revision?: number;
      local_seq?: number;
    }
  | {
      type: "set_active_session";
      session_id: string;
      working_dir?: string | null;
    }
  | {
      type: "ping";
    };

export type SyncServerMessage =
  | {
      type: "welcome";
      protocol_version: number;
      client_id: string;
      continuity: WorkspaceContinuityResponse;
    }
  | {
      type: "session_synced";
      session_id: string;
      agent_state: string;
      mode: string;
      permission_mode: string;
      model?: string | null;
      live_partial_assistant?: PartialAssistantState | null;
      pending_interactions: PendingInteractionSnapshot[];
      recovery?: SessionRecoveryState | null;
      draft?: SessionDraftDto | null;
      queued_inputs: QueuedInputDto[];
      tasks: ThreadTaskDto[];
      presence: SyncPresenceClientDto[];
      agent_stream_generation: number;
      agent_stream_sequence: number;
    }
  | {
      type: "draft_synced";
      draft: SessionDraftDto;
    }
  | {
      type: "draft_ack";
      draft_key: string;
      revision: number;
      local_seq: number;
    }
  | {
      type: "draft_updated";
      draft: SessionDraftDto;
    }
  | {
      type: "user_message_added";
      session_id: string;
      role: string;
      content: unknown;
      origin_client_id?: string | null;
      origin_surface?: string | null;
    }
  | {
      type: "agent_event";
      session_id: string;
      generation: number;
      sequence: number;
      event: StreamEvent;
    }
  | {
      type: "approval_resolved";
      session_id: string;
      tool_call_id: string;
      approved: boolean;
    }
  | {
      type: "interaction_resolved";
      session_id: string;
      tool_call_id: string;
      result: string;
    }
  | {
      type: "session_state_changed";
      session_id: string;
      agent_state: string;
    }
  | {
      type: "queue_updated";
      session_id: string;
      items: QueuedInputDto[];
    }
  | {
      type: "tasks_updated";
      session_id: string;
      tasks: ThreadTaskDto[];
    }
  | {
      type: "presence_updated";
      session_id: string;
      clients: SyncPresenceClientDto[];
    }
  | {
      type: "session_created";
      session: SyncSessionSummaryDto;
    }
  | {
      type: "session_updated";
      session: SyncSessionSummaryDto;
    }
  | {
      type: "session_deleted";
      session_id: string;
    }
  | {
      type: "active_context_changed";
      session_id: string;
      working_dir?: string | null;
      surface?: string | null;
    }
  | {
      type: "git_changed";
      repo_root: string;
      branch?: string | null;
      reason?: string | null;
    }
  | {
      type: "pong";
    }
  | {
      type: "error";
      message: string;
    };
