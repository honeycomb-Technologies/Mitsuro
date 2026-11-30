import type {
  DelegatedProgressEvent,
  DelegatedProgressStatus,
  DelegatedRunResponse,
  DelegatedRunSummaryResponse,
  DelegatedRunStage,
  DelegatedToolKind,
  DelegatedToolStateResponse,
  DelegationGroupStateResponse,
  DelegationTaskState,
} from '@mitsuro/api';

import type {
  ChatMessage,
  DelegatedAgentState,
  DelegatedArtifactState,
  ToolCall,
} from './types';

type DelegatedToolName = DelegatedToolKind | 'agent' | 'spawn_agent';
type ParsedToolEnvelope = {
  ok?: boolean;
  data?: Record<string, unknown>;
  error?: { message?: string };
  warnings?: string[];
};

function isDelegatedKind(value: unknown): value is DelegatedToolKind {
  return value === 'explore' || value === 'plan' || value === 'verify' || value === 'build';
}

function compatibilityAgentStatus(
  status: DelegatedProgressStatus,
): DelegatedAgentState['status'] {
  switch (status) {
    case 'complete':
    case 'degraded':
    case 'failed':
    case 'cancelled':
    case 'running':
      return status;
    case 'created':
    case 'queued':
    case 'leased':
    case 'retrying':
      return 'pending';
  }
}

function delegatedOutcomeForStage(
  stage: DelegatedRunStage | undefined,
): DelegatedArtifactState['outcome'] {
  switch (stage) {
    case 'complete':
      return 'success';
    case 'degraded':
      return 'partial';
    case 'failed':
      return 'failed';
    case 'cancelled':
      return 'cancelled';
    default:
      return undefined;
  }
}

function isTerminalDelegatedStage(
  stage: DelegatedRunStage | undefined,
): stage is Extract<
  DelegatedRunStage,
  'complete' | 'degraded' | 'failed' | 'cancelled'
> {
  return stage === 'complete'
    || stage === 'degraded'
    || stage === 'failed'
    || stage === 'cancelled';
}

function toolCallStatusForDelegatedStage(
  stage: DelegatedRunStage | undefined,
  current: ToolCall['status'],
): ToolCall['status'] {
  switch (stage) {
    case 'created':
    case 'running':
    case 'synthesizing':
      return 'running';
    case 'complete':
      return 'success';
    case 'degraded':
      return 'partial';
    case 'failed':
    case 'cancelled':
      return 'error';
    default:
      return current;
  }
}

function groupStage(
  state: DelegationGroupStateResponse['state'] | undefined,
): DelegatedRunStage | undefined {
  switch (state) {
    case 'created':
    case 'queued':
      return 'created';
    case 'running':
      return 'running';
    case 'ready_for_parent':
    case 'synthesizing':
      return 'synthesizing';
    case 'complete':
    case 'degraded':
    case 'failed':
    case 'cancelled':
      return state;
    default:
      return undefined;
  }
}

function groupAgents(
  group: DelegationGroupStateResponse,
  liveAgents: DelegatedAgentState[] = [],
): DelegatedAgentState[] {
  const liveByTask = new Map(liveAgents.map((agent) => [agent.taskId, agent]));
  return group.tasks.map((task) => {
    const live = liveByTask.get(task.delegation_task_id);
    const status: DelegatedAgentState['status'] = task.integration_state === 'pending'
      ? 'pending'
      : task.integration_state === 'failed'
      ? 'failed'
      : task.state === 'complete'
      ? 'complete'
      : task.state === 'degraded'
      ? 'degraded'
      : task.state === 'failed'
      ? 'failed'
      : task.state === 'cancelled'
      ? 'cancelled'
      : task.state === 'running'
      ? 'running'
      : 'pending';
    const canonicalAction = task.integration_state === 'pending'
      ? 'Integrating isolated changes'
      : task.integration_state === 'failed'
      ? 'Integration failed'
      : task.state === 'queued'
      ? (task.depends_on?.length ?? 0) > 0
        ? `Waiting for ${task.depends_on?.join(', ')}`
        : 'Queued'
      : task.state === 'leased'
      ? 'Waiting for provider capacity'
      : task.state === 'retrying'
      ? 'Retrying'
      : task.state === 'running'
      ? live?.currentAction
      : undefined;
    return {
      ...live,
      taskId: task.delegation_task_id,
      name: live?.name || task.task_key,
      // Durable lifecycle and attempts are authoritative. Process-local live
      // progress contributes presentation detail without being allowed to
      // reopen or regress the task after reconnect.
      status,
      taskState: task.state,
      integrationState: task.integration_state,
      attemptCount: task.attempt_count,
      toolCount: live?.toolCount ?? 0,
      tokens: live?.tokens ?? 0,
      currentAction: canonicalAction,
      linesAdded: live?.linesAdded ?? 0,
      linesRemoved: live?.linesRemoved ?? 0,
    };
  });
}

function applyGroupProjection(
  delegated: DelegatedArtifactState,
  group: DelegationGroupStateResponse | undefined,
): DelegatedArtifactState {
  if (!group) return delegated;
  const tasks = group.tasks;
  return {
    ...delegated,
    delegatedRunId: group.delegation_group_id,
    groupState: group.state,
    maxParallelism: group.max_parallelism,
    effectiveParallelism: group.effective_parallelism,
    agents: groupAgents(group, delegated.agents),
    agentCount: tasks.length,
    totalTargets: tasks.length,
    activeTargets: tasks.filter((task) => task.state === 'running').length,
    waitingTargets: tasks.filter((task) => task.state === 'leased').length,
    integratingTargets: tasks.filter(
      (task) => task.integration_state === 'pending',
    ).length,
    pendingTargets: tasks.filter(
      (task) => task.state === 'created'
        || task.state === 'queued'
        || task.state === 'retrying',
    ).length,
    completedTargets: tasks.filter(
      (task) => (
        (task.state === 'complete' || task.state === 'degraded')
          && task.integration_state !== 'pending'
          && task.integration_state !== 'failed'
      ) || task.state === 'failed' || task.state === 'cancelled',
    ).length,
    usableAgents: tasks.filter(
      (task) => (task.state === 'complete' || task.state === 'degraded')
        && task.integration_state !== 'pending'
        && task.integration_state !== 'failed',
    ).length,
    successfulAgents: tasks.filter(
      (task) => task.state === 'complete'
        && task.integration_state !== 'pending'
        && task.integration_state !== 'failed',
    ).length,
    degradedAgents: tasks.filter(
      (task) => task.state === 'degraded'
        && task.integration_state !== 'pending'
        && task.integration_state !== 'failed',
    ).length,
    cancelledAgents: tasks.filter((task) => task.state === 'cancelled').length,
    failedAgents: tasks.filter(
      (task) => task.state === 'failed' || task.integration_state === 'failed',
    ).length,
  };
}

function delegatedAgentStatus(record: Record<string, unknown>): DelegatedAgentState['status'] {
  const success = typeof record.success === 'boolean' ? record.success : undefined;
  const usableEvidence =
    typeof record.usable_evidence === 'boolean' ? record.usable_evidence : undefined;
  const termination = typeof record.termination === 'string' ? record.termination : undefined;
  const degradedSuccess = record.degraded_success === true
    || (usableEvidence === true
      && (termination === 'provider_max_tokens' || termination === 'provider_timeout'));

  if (degradedSuccess) return 'degraded';
  if (termination === 'cancelled' || record.cancelled === true) return 'cancelled';
  if (typeof record.error === 'string' || success === false || usableEvidence === false) {
    return 'failed';
  }
  return 'complete';
}

const DIFF_ENVELOPE_TOOL_NAMES = new Set([
  'edit',
  'write',
  'multiedit',
  'multi_edit',
  'apply_patch',
  'patch',
]);

export function formatToolOutputForDisplay(
  toolName: string,
  output?: string,
  args?: Record<string, unknown>,
): string | undefined {
  const delegatedKind = resolveDelegatedKind(toolName, args);
  if (delegatedKind) {
    return conciseDelegatedOutput(delegatedKind, output, args);
  }

  return conciseStructuredToolOutput(output, toolName);
}

function conciseStructuredToolOutput(
  output?: string,
  toolName?: string,
): string | undefined {
  if (!output) return output;
  const normalizedTool = (toolName ?? '').trim().toLowerCase();

  let parsed: unknown;
  try {
    parsed = JSON.parse(output);
  } catch {
    return output;
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    return typeof parsed === 'string' ? parsed : output;
  }

  const envelope = parsed as Record<string, unknown>;
  const summary = typeof envelope.summary === 'string' ? envelope.summary.trim() : '';
  const result = envelope.result;
  if (result && typeof result === 'object' && !Array.isArray(result)) {
    const resultRecord = result as Record<string, unknown>;
    const preview = typeof resultRecord.output_preview === 'string'
      ? resultRecord.output_preview.trim()
      : '';
    const error = typeof resultRecord.error === 'string'
      ? resultRecord.error.trim()
      : '';
    if (preview) return preview;
    if (error) return error;
    if (summary) return summary;
  }
  if (typeof result === 'string' && result.trim()) return result.trim();

  const error = envelope.error;
  if (typeof error === 'string' && error.trim()) return error.trim();
  if (error && typeof error === 'object' && !Array.isArray(error)) {
    const message = (error as Record<string, unknown>).message;
    if (typeof message === 'string' && message.trim()) return message.trim();
  }

  // Keep diff-bearing envelopes intact so mobile's ToolDiffViewer can extract
  // structured diff patches, file paths, and summaries.
  if (DIFF_ENVELOPE_TOOL_NAMES.has(normalizedTool)) {
    return output;
  }

  const data = envelope.data && typeof envelope.data === 'object' && !Array.isArray(envelope.data)
    ? (envelope.data as Record<string, unknown>)
    : undefined;
  if (data) {
    const textCandidate = [
      data.output,
      data.output_preview,
      data.stdout,
      data.content,
      data.text,
      data.stderr,
      data.message,
    ].find((value): value is string => typeof value === 'string' && value.trim().length > 0);
    if (textCandidate !== undefined) {
      if (normalizedTool === 'bash' && typeof data.exit_code === 'number') {
        const stderr = typeof data.stderr === 'string' && data.stderr.trim() && data.stderr !== textCandidate
          ? `\n${data.stderr.trimEnd()}`
          : '';
        return data.exit_code !== 0 && !/exit(?:\s*code)?\s*[:=]?\s*-?\d+/i.test(textCandidate)
          ? `${textCandidate}${stderr}\nexit code: ${data.exit_code}`
          : `${textCandidate}${stderr}`;
      }
      return textCandidate;
    }

    const matches = Array.isArray(data.matches)
      ? data.matches
      : Array.isArray(data.files)
        ? data.files
        : undefined;
    if (matches) {
      if (matches.length === 0) return 'No matches';
      return matches
        .slice(0, 80)
        .map((item) => (typeof item === 'string' ? item : JSON.stringify(item)))
        .join('\n');
    }

    if (normalizedTool === 'bash' && typeof data.exit_code === 'number') {
      return `exit ${data.exit_code}`;
    }
  }

  if (summary) return summary;

  return output;
}

export function isDelegatedToolName(name: string): name is DelegatedToolName {
  return name === 'agent' || name === 'spawn_agent' || isDelegatedKind(name);
}

export function resolveDelegatedKind(
  toolName: string,
  args?: Record<string, unknown>,
  fallbackKind?: DelegatedToolKind | null,
  authoritativeCapabilities?: unknown,
): DelegatedToolKind | undefined {
  if (isDelegatedKind(toolName)) {
    return toolName;
  }

  if (toolName === 'spawn_agent') {
    return args?.mode === 'write' ? 'build' : 'explore';
  }

  if (toolName === 'agent') {
    if (Array.isArray(authoritativeCapabilities)) {
      const capabilities = authoritativeCapabilities.filter(
        (value): value is string => typeof value === 'string',
      );
      if (capabilities.length > 0) {
        return capabilities.includes('write') ? 'build' : 'explore';
      }
      // Migration 51 represents pre-contract rows as an empty capability
      // array. Their persisted role/kind remains authoritative; do not turn
      // every legacy builder into an explorer or trust stale raw call labels.
      if (fallbackKind) return fallbackKind;
    }

    if (Array.isArray(args?.capabilities)) {
      const capabilities = args.capabilities.filter(
        (value): value is string => typeof value === 'string',
      );
      if (capabilities.length > 0) {
        return capabilities.includes('write') ? 'build' : 'explore';
      }
    }

    const agentType = args?.agent_type;
    if (isDelegatedKind(agentType)) {
      return agentType;
    }
    const profile = args?.profile;
    if (isDelegatedKind(profile)) {
      return profile;
    }
    const action = typeof args?.action === 'string' ? args.action : 'spawn';
    if (action === 'spawn') return 'explore';
  }

  return fallbackKind ?? undefined;
}

function defaultAgentName(
  kind: DelegatedToolKind,
  args?: Record<string, unknown>,
): string {
  if (typeof args?.name === 'string' && args.name.trim()) {
    return args.name.trim();
  }
  if (typeof args?.task === 'string' && args.task.trim()) {
    const mode = args.mode === 'write' ? 'write' : 'read';
    const modelSuffix =
      typeof args.model === 'string' && args.model.trim() && args.model !== 'inherit'
        ? ` (${args.model.trim()})`
        : '';
    return `${mode} agent${modelSuffix}`;
  }
  switch (kind) {
    case 'build':
      return 'builder';
    case 'plan':
      return 'planner';
    case 'verify':
      return 'verifier';
    case 'explore':
      return 'agent';
  }
}

function delegatedDisplayName(path: string, fallback: string): string {
  const parts = path.split('/').filter(Boolean);
  return (parts[parts.length - 1] || fallback).slice(0, 24);
}

function buildDelegatedTargets(
  kind: DelegatedToolKind,
  args?: Record<string, unknown>,
): string[] {
  if (!args) return [];

  const components = Array.isArray(args.components) ? args.components : [];
  const directories = Array.isArray(args.directories) ? args.directories : [];
  const files = Array.isArray(args.files) ? args.files : [];
  const scope = typeof args.scope === 'string' ? [args.scope] : [];

  const sources = kind === 'build'
    ? components
    : kind === 'explore'
      ? [...scope, ...directories, ...files]
      : [];

  return sources.filter(
    (value): value is string => typeof value === 'string' && value.trim().length > 0,
  );
}

function buildSeedDelegatedAgents(
  kind: DelegatedToolKind,
  args?: Record<string, unknown>,
): DelegatedAgentState[] {
  const declaredTasks = Array.isArray(args?.tasks)
    ? args.tasks.filter(
        (value): value is Record<string, unknown> =>
          Boolean(value) && typeof value === 'object' && !Array.isArray(value),
      )
    : [];
  if (declaredTasks.length > 0) {
    return declaredTasks.map((task, index) => {
      const taskId = typeof task.id === 'string' && task.id.trim()
        ? task.id.trim()
        : `task-${index + 1}`;
      const taskName = typeof task.name === 'string' && task.name.trim()
        ? task.name.trim()
        : taskId;
      const instructions = typeof task.instructions === 'string'
        ? task.instructions
        : typeof task.scope === 'string'
          ? task.scope
          : undefined;
      return {
        taskId: `declared:${taskId}`,
        name: taskName,
        status: 'pending' as const,
        toolCount: 0,
        tokens: 0,
        currentAction: instructions?.slice(0, 80),
        linesAdded: 0,
        linesRemoved: 0,
      };
    });
  }

  const sources = buildDelegatedTargets(kind, args);
  const fallbackName = defaultAgentName(kind, args);

  if (sources.length === 0) {
    const taskAction =
      typeof args?.task === 'string' && args.task.trim()
        ? args.task.trim().slice(0, 100)
        : typeof args?.instructions === 'string' && args.instructions.trim()
          ? args.instructions.trim().slice(0, 100)
          : undefined;
    return [
      {
        taskId: 'main',
        name: fallbackName,
        status: 'pending',
        toolCount: 0,
        tokens: 0,
        currentAction: taskAction,
        linesAdded: 0,
        linesRemoved: 0,
      },
    ];
  }

  return sources.map((source, index) => ({
    taskId: kind === 'explore' ? `dir-${index}` : `${kind}-${index}`,
    name:
      typeof args?.name === 'string' && args.name.trim()
        ? `${args.name.trim()} / ${delegatedDisplayName(source, fallbackName)}`
        : delegatedDisplayName(source, fallbackName),
    status: 'pending' as const,
    toolCount: 0,
    tokens: 0,
    currentAction:
      typeof args?.instructions === 'string'
        ? args.instructions.slice(0, 80)
        : typeof args?.prompt === 'string'
          ? args.prompt.slice(0, 80)
          : undefined,
    linesAdded: 0,
    linesRemoved: 0,
  }));
}

function parseToolEnvelope(output: string): ParsedToolEnvelope | undefined {
  try {
    const parsed = JSON.parse(output) as Record<string, unknown>;
    const unwrappedData =
      parsed.data && typeof parsed.data === 'object' && !Array.isArray(parsed.data)
        ? (parsed.data as Record<string, unknown>)
        : parsed.result && typeof parsed.result === 'object' && !Array.isArray(parsed.result)
          ? (parsed.result as Record<string, unknown>)
          : parsed;
    return {
      ok:
        typeof parsed.ok === 'boolean'
          ? parsed.ok
          : typeof parsed.is_error === 'boolean'
            ? !parsed.is_error
            : undefined,
      data: unwrappedData,
      error:
        parsed.error && typeof parsed.error === 'object'
          ? (parsed.error as { message?: string })
          : undefined,
      warnings: Array.isArray(parsed.warnings)
        ? parsed.warnings.filter((warning): warning is string => typeof warning === 'string')
        : [],
    };
  } catch {
    return undefined;
  }
}

export interface ParsedChildCompletion {
  childSessionId: string;
  mode: string;
  model: string;
  status: string;
  stopReason: string;
  success: boolean;
  toolCalls: number;
  tokensUsed: number;
  result: string;
}

const BACKGROUND_AGENT_COMPLETE_PREFIX = '[BACKGROUND AGENT COMPLETE]';
const COMPACTION_BOUNDARY_PREFIX = '[COMPACTION_BOUNDARY]';
const COMPACTION_SUMMARY_PREFIX = '# Conversation Compacted';

export interface ParsedCompactionBoundary {
  checkpointId?: string;
  compactionCount?: number;
  tokensBefore?: number;
  tokensAfter?: number;
  trigger?: string;
  label: string;
}

function formatCompactTokenCount(tokens: number): string {
  if (tokens < 1_000) return `${tokens}`;
  if (tokens < 10_000) return `${(tokens / 1_000).toFixed(1).replace(/\.0$/, '')}k`;
  return `${Math.round(tokens / 1_000)}k`;
}

/**
 * Parse an internal `[COMPACTION_BOUNDARY]` message persisted with
 * `role = "user"` so UI transcripts render a subtle compaction divider instead
 * of raw JSON inside a human chat bubble.
 */
export function parseCompactionBoundaryText(
  text: string | null | undefined,
): ParsedCompactionBoundary | undefined {
  if (!text) return undefined;
  const trimmed = text.trimStart();
  if (!trimmed.startsWith(COMPACTION_BOUNDARY_PREFIX)) return undefined;
  const payloadText = trimmed.slice(COMPACTION_BOUNDARY_PREFIX.length).trim();
  let parsed: Record<string, unknown> | null = null;
  if (payloadText.startsWith('{')) {
    try {
      parsed = JSON.parse(payloadText) as Record<string, unknown>;
    } catch {
      parsed = null;
    }
  }
  const tokensBefore =
    typeof parsed?.tokens_before === 'number' && Number.isFinite(parsed.tokens_before)
      ? parsed.tokens_before
      : undefined;
  const tokensAfter =
    typeof parsed?.tokens_after === 'number' && Number.isFinite(parsed.tokens_after)
      ? parsed.tokens_after
      : undefined;
  const compactionCount =
    typeof parsed?.compaction_count === 'number' && Number.isFinite(parsed.compaction_count)
      ? parsed.compaction_count
      : undefined;
  const trigger = typeof parsed?.trigger === 'string' ? parsed.trigger : undefined;
  const checkpointId = typeof parsed?.checkpoint_id === 'string' ? parsed.checkpoint_id : undefined;

  const label =
    tokensBefore !== undefined && tokensAfter !== undefined && tokensBefore > 0
      ? `Conversation compacted · ${formatCompactTokenCount(tokensBefore)} → ${formatCompactTokenCount(tokensAfter)} tokens`
      : 'Conversation compacted';

  return {
    checkpointId,
    compactionCount,
    tokensBefore,
    tokensAfter,
    trigger,
    label,
  };
}

/**
 * Detect the internal `# Conversation Compacted` continuation summary persisted
 * immediately after `[COMPACTION_BOUNDARY]` for the LLM.
 */
export function isCompactionSummaryText(text: string | null | undefined): boolean {
  if (!text) return false;
  const trimmed = text.trimStart();
  if (!trimmed.startsWith(COMPACTION_SUMMARY_PREFIX)) return false;
  return (
    trimmed.includes('This session is being continued from a previous conversation that was compacted')
    || trimmed.includes('## Latest User Objective')
  );
}

/**
 * Parse an internal `[BACKGROUND AGENT COMPLETE]` wake payload persisted with
 * `role = "user"` for the LLM. UI transcripts must suppress this block as a
 * human bubble and instead settle the corresponding `spawn_agent` entry.
 */
export function parseChildCompletionText(
  text: string | null | undefined,
): ParsedChildCompletion | undefined {
  if (!text) return undefined;
  const trimmed = text.trimStart();
  if (!trimmed.startsWith(BACKGROUND_AGENT_COMPLETE_PREFIX)) return undefined;

  const rest = trimmed.slice(BACKGROUND_AGENT_COMPLETE_PREFIX.length);
  const isSingleLine = !rest.includes('\n');
  const splitIdx = rest.indexOf('\n\n');
  const headerBlock = splitIdx >= 0 ? rest.slice(0, splitIdx) : rest;
  const bodyBlock = splitIdx >= 0 ? rest.slice(splitIdx + 2) : '';

  let childSessionId = '';
  let mode = '';
  let model = '';
  let status = '';
  let stopReason = '';
  let toolCalls = 0;
  let tokensUsed = 0;

  if (isSingleLine) {
    // Handle whitespace-flattened payloads recovered from legacy summaries/objectives.
    childSessionId = /child_session_id:\s*([A-Za-z0-9._:-]+)/.exec(rest)?.[1] ?? '';
    mode = /mode:\s*([A-Za-z0-9._-]+)/.exec(rest)?.[1] ?? '';
    model = /model:\s*([^\s]+)/.exec(rest)?.[1] ?? '';
    const statusMatch = /status:\s*([A-Za-z0-9_-]+)(?:\s*\(([^)]+)\))?/.exec(rest);
    if (statusMatch) {
      status = statusMatch[1] ?? '';
      stopReason = statusMatch[2]?.trim() ?? '';
    }
    const tcMatch = /tool_calls:\s*(\d+)/.exec(rest);
    if (tcMatch) toolCalls = Number.parseInt(tcMatch[1]!, 10);
    const tokMatch = /tokens_used:\s*(\d+)/.exec(rest);
    if (tokMatch) tokensUsed = Number.parseInt(tokMatch[1]!, 10);
  } else {
    for (const rawLine of headerBlock.split('\n')) {
      const line = rawLine.trim();
      if (line.startsWith('child_session_id:')) {
        childSessionId = line.slice('child_session_id:'.length).trim();
      } else if (line.startsWith('mode:')) {
        mode = line.slice('mode:'.length).trim();
      } else if (line.startsWith('model:')) {
        model = line.slice('model:'.length).trim();
      } else if (line.startsWith('status:')) {
        const raw = line.slice('status:'.length).trim();
        const openParen = raw.indexOf('(');
        if (openParen >= 0) {
          status = raw.slice(0, openParen).trim();
          stopReason = raw.slice(openParen + 1).replace(/\)\s*$/, '').trim();
        } else {
          status = raw;
        }
      } else if (line.startsWith('tool_calls:')) {
        const parsed = Number.parseInt(line.slice('tool_calls:'.length).trim(), 10);
        if (Number.isFinite(parsed) && parsed >= 0) toolCalls = parsed;
      } else if (line.startsWith('tokens_used:')) {
        const parsed = Number.parseInt(line.slice('tokens_used:'.length).trim(), 10);
        if (Number.isFinite(parsed) && parsed >= 0) tokensUsed = parsed;
      }
    }
  }

  if (!childSessionId) return undefined;

  let body = bodyBlock.trim();
  if (!body && isSingleLine) {
    const resultMatch = /(?:Result:|Error:)\s*([\s\S]*)$/.exec(rest);
    if (resultMatch?.[1]) {
      body = resultMatch[1].trim();
    }
  }
  if (body.startsWith('Result:')) {
    body = body.slice('Result:'.length).trim();
  } else if (body.startsWith('Error:')) {
    body = body.slice('Error:'.length).trim();
  }
  const synthesizeIdx = body.indexOf('Synthesize these findings');
  const result = (synthesizeIdx >= 0 ? body.slice(0, synthesizeIdx) : body).trim();
  const normalizedStatus = status.toLowerCase();
  const success = normalizedStatus === 'completed' || normalizedStatus === 'success';

  return {
    childSessionId,
    mode,
    model,
    status: normalizedStatus || (success ? 'completed' : 'failed'),
    stopReason,
    success,
    toolCalls,
    tokensUsed,
    result,
  };
}

function settleSpawnAgentToolCall(
  toolCall: ToolCall,
  completion: ParsedChildCompletion,
): ToolCall {
  const kind =
    resolveDelegatedKind(
      toolCall.name,
      toolCall.arguments,
      completion.mode === 'write' ? 'build' : 'explore',
    ) ?? 'explore';
  const stage: DelegatedRunStage = completion.success
    ? 'complete'
    : completion.status === 'cancelled' || completion.stopReason === 'cancelled'
      ? 'cancelled'
      : 'failed';
  const outcome: DelegatedArtifactState['outcome'] = completion.success
    ? 'success'
    : stage === 'cancelled'
      ? 'cancelled'
      : 'failed';
  const agentName =
    toolCall.delegated?.agents[0]?.name
    || toolCall.delegated?.name
    || defaultAgentName(kind, {
      ...toolCall.arguments,
      mode: completion.mode || toolCall.arguments?.mode,
      model: completion.model || toolCall.arguments?.model,
    });
  const summary = completion.result || toolCall.delegated?.message || '';
  return {
    ...toolCall,
    delegatedRunId: completion.childSessionId,
    status: completion.success ? 'success' : 'error',
    output: summary || toolCall.output,
    delegated: mergeDelegatedArtifactState(toolCall.delegated, {
      kind,
      name: agentName,
      delegatedRunId: completion.childSessionId,
      stage,
      outcome,
      message: summary || undefined,
      investigationSummary: summary || undefined,
      agents: [
        {
          taskId: `session:${completion.childSessionId}`,
          name: agentName,
          status: stage === 'complete' ? 'complete' : stage === 'cancelled' ? 'cancelled' : 'failed',
          success: completion.success,
          toolCount: completion.toolCalls || toolCall.delegated?.agents[0]?.toolCount || 0,
          tokens: completion.tokensUsed || toolCall.delegated?.agents[0]?.tokens || 0,
          currentAction: summary ? summary.slice(0, 120) : undefined,
          completionSummary: summary || undefined,
          linesAdded: 0,
          linesRemoved: 0,
        },
      ],
      filesExamined: [],
      errors: completion.success || !summary ? [] : [summary],
      agentCount: 1,
    }),
  };
}

/**
 * Settle the `spawn_agent` tool call matching `completion` inside a message
 * list. Returns a new message array when a match was updated, or the original
 * reference if nothing matched.
 */
export function settleBackgroundAgentInMessages(
  messages: ChatMessage[],
  completion: ParsedChildCompletion,
): ChatMessage[] {
  const matchesById = (call: ToolCall): boolean =>
    call.delegatedRunId === completion.childSessionId
    || call.delegated?.delegatedRunId === completion.childSessionId
    || call.delegated?.agents.some(
      (agent) => agent.taskId === `session:${completion.childSessionId}`,
    ) === true;

  // Pass 1: exact match by childSessionId (newest first).
  for (let mIdx = messages.length - 1; mIdx >= 0; mIdx -= 1) {
    const message = messages[mIdx];
    const toolCalls = message?.toolCalls;
    if (!toolCalls || toolCalls.length === 0) continue;
    const tIdx = toolCalls.findIndex(matchesById);
    if (tIdx >= 0) {
      const nextToolCalls = [...toolCalls];
      nextToolCalls[tIdx] = settleSpawnAgentToolCall(toolCalls[tIdx]!, completion);
      const nextMessages = [...messages];
      nextMessages[mIdx] = { ...message, toolCalls: nextToolCalls };
      return nextMessages;
    }
  }

  // Pass 2: fallback for pre-v0.11.4 persisted runs where `child_session_id`
  // was stripped from the summarized `spawn_agent` tool_result. Match the
  // oldest unsettled `spawn_agent` call that does not yet have a child ID.
  for (let mIdx = 0; mIdx < messages.length; mIdx += 1) {
    const message = messages[mIdx];
    const toolCalls = message?.toolCalls;
    if (!toolCalls || toolCalls.length === 0) continue;
    const tIdx = toolCalls.findIndex(
      (call) =>
        call.name === 'spawn_agent'
        && !call.delegatedRunId
        && !call.delegated?.delegatedRunId
        && !isTerminalDelegatedStage(call.delegated?.stage),
    );
    if (tIdx >= 0) {
      const nextToolCalls = [...toolCalls];
      nextToolCalls[tIdx] = settleSpawnAgentToolCall(toolCalls[tIdx]!, completion);
      const nextMessages = [...messages];
      nextMessages[mIdx] = { ...message, toolCalls: nextToolCalls };
      return nextMessages;
    }
  }

  return messages;
}

export interface ParsedProcessCompletion {
  processId: string;
  status: string;
  exitCode?: number;
  success: boolean;
  outputPreview: string;
}

const BACKGROUND_PROCESS_COMPLETE_PREFIX = '[BACKGROUND PROCESS COMPLETE]';

/**
 * Parse an internal `[BACKGROUND PROCESS COMPLETE]` wake payload persisted with
 * `role = "user"` for the LLM. UI transcripts must suppress this block as a
 * human bubble and instead settle the corresponding background `bash` call.
 */
export function parseBackgroundProcessCompletionText(
  text: string | null | undefined,
): ParsedProcessCompletion | undefined {
  if (!text) return undefined;
  const trimmed = text.trimStart();
  if (!trimmed.startsWith(BACKGROUND_PROCESS_COMPLETE_PREFIX)) return undefined;

  const rest = trimmed.slice(BACKGROUND_PROCESS_COMPLETE_PREFIX.length);
  const isSingleLine = !rest.includes('\n');
  let processId = '';
  let statusLine = '';
  const previewLines: string[] = [];
  let inPreview = false;

  if (isSingleLine) {
    processId = /process_id:\s*([A-Za-z0-9._:-]+)/.exec(rest)?.[1] ?? '';
    const statusMatch = /status:\s*(.*?)(?=\s+(?:command:|description:|output_preview:|Continue from this result\.)|$)/.exec(rest);
    statusLine = statusMatch?.[1]?.trim() ?? '';
    const previewMatch = /output_preview:\s*([\s\S]*?)(?=\s*Continue from this result\.|$)/.exec(rest);
    if (previewMatch?.[1]?.trim()) {
      previewLines.push(previewMatch[1].trim());
    }
  } else {
    for (const rawLine of rest.split('\n')) {
      if (inPreview) {
        if (rawLine.trim().startsWith('Continue from this result.')) {
          break;
        }
        previewLines.push(rawLine);
        continue;
      }
      const line = rawLine.trim();
      if (line.startsWith('process_id:')) {
        processId = line.slice('process_id:'.length).trim();
      } else if (line.startsWith('status:')) {
        statusLine = line.slice('status:'.length).trim();
      } else if (line === 'output_preview:') {
        inPreview = true;
      }
    }
  }

  if (!processId) return undefined;

  const lower = statusLine.toLowerCase();
  const exitMatch = /exit_code=(-?\d+)/i.exec(statusLine);
  const exitCode = exitMatch ? Number.parseInt(exitMatch[1]!, 10) : undefined;
  const success =
    lower.startsWith('completed') && (exitCode === undefined || exitCode === 0);

  return {
    processId,
    status: statusLine || (success ? 'completed' : 'failed'),
    exitCode,
    success,
    outputPreview: previewLines.join('\n').trim(),
  };
}

/**
 * Settle the background `bash` tool call matching `completion` inside a message
 * list so `[BACKGROUND PROCESS COMPLETE]` never renders as a user chat bubble.
 */
export function settleBackgroundProcessInMessages(
  messages: ChatMessage[],
  completion: ParsedProcessCompletion,
): ChatMessage[] {
  for (let mIdx = messages.length - 1; mIdx >= 0; mIdx -= 1) {
    const message = messages[mIdx];
    const toolCalls = message?.toolCalls;
    if (!toolCalls || toolCalls.length === 0) continue;
    const tIdx = toolCalls.findIndex(
      (call) =>
        call.name.toLowerCase() === 'bash'
        && typeof call.output === 'string'
        && call.output.includes(completion.processId),
    );
    if (tIdx >= 0) {
      const existing = toolCalls[tIdx]!;
      const nextOutput = completion.outputPreview
        ? `${completion.status}\n${completion.outputPreview}`
        : existing.output || completion.status;
      const nextToolCalls = [...toolCalls];
      nextToolCalls[tIdx] = {
        ...existing,
        status: completion.success ? 'success' : 'error',
        output: nextOutput,
      };
      const nextMessages = [...messages];
      nextMessages[mIdx] = { ...message, toolCalls: nextToolCalls };
      return nextMessages;
    }
  }
  return messages;
}

function conciseDelegatedOutput(
  kind: DelegatedToolKind,
  output?: string,
  args?: Record<string, unknown>,
): string | undefined {
  if (!output) return output;
  const envelope = parseToolEnvelope(output);
  const payload = envelope?.data;
  if (!payload) return output;

  const lines: string[] = [];
  const outcome =
    typeof payload.outcome === 'string'
      ? payload.outcome
      : typeof payload.success === 'boolean'
        ? payload.success
          ? 'success'
          : 'failed'
        : undefined;
  const delegatedRunId =
    typeof payload.delegated_run_id === 'string'
      ? payload.delegated_run_id
      : typeof payload.child_session_id === 'string'
        ? payload.child_session_id
        : undefined;
  const headline =
    typeof payload.response === 'string' && payload.response.trim()
      ? payload.response
      : typeof payload.message === 'string'
        ? payload.message
        : typeof payload.investigation_summary === 'string'
          ? payload.investigation_summary
          : typeof payload.findings === 'string'
            ? payload.findings
            : typeof payload.error === 'string'
              ? payload.error
              : undefined;

  const isBackgroundRunning =
    payload.background === true && payload.status === 'running';
  lines.push(
    `${kind} ${
      isBackgroundRunning
        ? 'running in background'
        : outcome ?? (envelope?.ok === false ? 'failed' : 'completed')
    }`,
  );
  if (delegatedRunId) lines.push(`run: ${delegatedRunId}`);
  if (headline) lines.push(headline.slice(0, 1200));

  const toolCalls =
    typeof payload.tool_calls === 'number' ? payload.tool_calls : undefined;
  const tokensUsed =
    typeof payload.tokens_used === 'number' ? payload.tokens_used : undefined;
  const agentCount =
    typeof payload.agent_count === 'number'
      ? payload.agent_count
      : typeof payload.builder_count === 'number'
        ? payload.builder_count
        : undefined;
  const failedAgents =
    typeof payload.failed_agents === 'number' ? payload.failed_agents : undefined;
  const degradedAgents =
    typeof payload.degraded_agents === 'number' ? payload.degraded_agents : undefined;
  const cancelledAgents =
    typeof payload.cancelled_agents === 'number' ? payload.cancelled_agents : undefined;
  const turns =
    typeof payload.total_turns === 'number'
      ? payload.total_turns
      : typeof payload.turns_used === 'number'
        ? payload.turns_used
        : undefined;
  const files =
    typeof payload.paths_examined_count === 'number'
      ? payload.paths_examined_count
      : typeof payload.files_examined_count === 'number'
        ? payload.files_examined_count
        : undefined;
  const stats = [
    agentCount !== undefined ? `${agentCount} agent${agentCount === 1 ? '' : 's'}` : undefined,
    toolCalls !== undefined ? `${toolCalls} tool${toolCalls === 1 ? '' : 's'}` : undefined,
    tokensUsed !== undefined ? `${tokensUsed.toLocaleString()} tokens` : undefined,
    degradedAgents !== undefined ? `${degradedAgents} degraded` : undefined,
    cancelledAgents !== undefined ? `${cancelledAgents} cancelled` : undefined,
    failedAgents !== undefined ? `${failedAgents} failed` : undefined,
    turns !== undefined ? `${turns} turns` : undefined,
    files !== undefined ? `${files} paths` : undefined,
  ].filter(Boolean);
  if (stats.length > 0) lines.push(stats.join(' · '));

  const targets = buildDelegatedTargets(kind, args).slice(0, 3);
  if (targets.length > 0) lines.push(`targets: ${targets.join(', ')}`);

  const warnings = envelope?.warnings?.slice(0, 2) ?? [];
  for (const warning of warnings) lines.push(`warning: ${warning}`);
  if (envelope?.error?.message) lines.push(`error: ${envelope.error.message}`);

  return lines.filter((line) => line.trim().length > 0).join('\n');
}

export function createDelegatedArtifactState(
  kind: DelegatedToolKind,
  args?: Record<string, unknown>,
): DelegatedArtifactState {
  const agents = buildSeedDelegatedAgents(kind, args);
  return {
    kind,
    name:
      typeof args?.name === 'string' && args.name.trim()
        ? args.name.trim()
        : undefined,
    capabilities: Array.isArray(args?.capabilities)
      ? args.capabilities.filter(
          (value): value is 'read' | 'write' | 'execute' =>
            value === 'read' || value === 'write' || value === 'execute',
        )
      : undefined,
    delegatedRunId: undefined,
    stage: 'created',
    thinking: undefined,
    agents,
    filesExamined: [],
    errors: [],
    totalTargets: agents.length,
  };
}

function mergeDelegatedAgents(
  current: DelegatedAgentState[] | undefined,
  next: DelegatedAgentState[],
): DelegatedAgentState[] {
  if (!current || current.length === 0) return next;
  if (next.length === 0) return current;

  const merged = [...current];
  for (const nextAgent of next) {
    const index = merged.findIndex(
      (agent) => agent.taskId === nextAgent.taskId || agent.name === nextAgent.name,
    );
    if (index >= 0) {
      merged[index] = { ...merged[index], ...nextAgent };
    } else {
      merged.push(nextAgent);
    }
  }
  return merged;
}

function canonicalTaskOrdinal(taskId: string, delegatedRunId: string): number | undefined {
  const prefix = `${delegatedRunId}:task:`;
  if (!taskId.startsWith(prefix)) return undefined;
  const ordinal = Number(taskId.slice(prefix.length));
  return Number.isSafeInteger(ordinal) && ordinal >= 0 ? ordinal : undefined;
}

export function annotateDelegatedArtifactState(
  artifact: DelegatedArtifactState,
): DelegatedArtifactState {
  const totalTargets =
    artifact.totalTargets ?? artifact.agentCount ?? artifact.agents.length;
  const activeTargets = artifact.agents.filter(
    (agent) => agent.status === 'running',
  ).length;
  const waitingTargets = artifact.agents.filter(
    (agent) => agent.taskState === 'leased',
  ).length;
  const integratingTargets = artifact.agents.filter(
    (agent) => agent.integrationState === 'pending',
  ).length;
  const completedTargets = artifact.agents.filter(
    (agent) => agent.status === 'complete' || agent.status === 'degraded',
  ).length;
  const pendingTargets = Math.max(
    totalTargets
      - activeTargets
      - waitingTargets
      - integratingTargets
      - completedTargets
      - artifact.agents.filter(
        (agent) => agent.status === 'failed' || agent.status === 'cancelled',
      ).length,
    artifact.agents.filter(
      (agent) => agent.status === 'pending'
        && agent.taskState !== 'leased'
        && agent.integrationState !== 'pending',
    ).length,
  );
  return {
    ...artifact,
    totalTargets,
    activeTargets,
    waitingTargets,
    integratingTargets,
    completedTargets,
    pendingTargets,
  };
}

export function mergeDelegatedArtifactState(
  current: DelegatedArtifactState | undefined,
  next: DelegatedArtifactState,
): DelegatedArtifactState {
  const delegatedRunId = next.delegatedRunId || current?.delegatedRunId;
  const canonicalAgents = delegatedRunId
    ? (current?.agents || []).filter(
        (agent) => canonicalTaskOrdinal(agent.taskId, delegatedRunId) !== undefined,
      )
    : [];
  const nextHasCanonicalAgents = delegatedRunId
    ? next.agents.some(
        (agent) => canonicalTaskOrdinal(agent.taskId, delegatedRunId) !== undefined,
      )
    : false;
  // The terminal Agent result contains report-oriented agent labels, while
  // live progress already carries canonical group task IDs. Keep those
  // canonical rows until durable group hydration arrives instead of briefly
  // appending a second set of report rows to the visible team.
  const preserveCanonicalAgents = canonicalAgents.length > 0
    && isTerminalDelegatedStage(next.stage)
    && next.agents.length > 0
    && !nextHasCanonicalAgents;
  return annotateDelegatedArtifactState({
    ...current,
    ...next,
    agents: preserveCanonicalAgents
      ? canonicalAgents
      : mergeDelegatedAgents(current?.agents, next.agents),
    filesExamined:
      next.filesExamined.length > 0
        ? next.filesExamined
        : current?.filesExamined || [],
    errors: next.errors.length > 0 ? next.errors : current?.errors || [],
  });
}

export function parseDelegatedArtifactState(
  toolName: string,
  output?: string,
  args?: Record<string, unknown>,
  fallbackKind?: DelegatedToolKind | null,
): DelegatedArtifactState | undefined {
  if (!output) return undefined;

  const envelope = parseToolEnvelope(output);
  const payload = envelope?.data;
  if (!payload) return undefined;

  try {
    const kind = resolveDelegatedKind(toolName, args, fallbackKind);
    if (!kind) return undefined;

    const childSessionId =
      typeof payload.child_session_id === 'string' && payload.child_session_id.trim()
        ? payload.child_session_id.trim()
        : toolName === 'spawn_agent' && typeof payload.delegated_run_id === 'string' && payload.delegated_run_id.trim()
          ? payload.delegated_run_id.trim()
          : undefined;
    const isSpawnAgentBackground =
      payload.status === 'background_started'
      || (payload.background === true && payload.status === 'running')
      || (toolName === 'spawn_agent' && payload.status === 'running');
    const spawnResponse =
      typeof payload.response === 'string' && payload.response.trim()
        ? payload.response.trim()
        : undefined;
    const spawnError =
      typeof payload.error === 'string' && payload.error.trim()
        ? payload.error.trim()
        : undefined;

    const artifact: DelegatedArtifactState = {
      kind,
      name:
        typeof args?.name === 'string' && args.name.trim()
          ? args.name.trim()
          : childSessionId
            ? defaultAgentName(kind, {
                ...args,
                mode: typeof payload.mode === 'string' ? payload.mode : args?.mode,
                model: typeof payload.model === 'string' ? payload.model : args?.model,
                task: typeof args?.task === 'string' ? args.task : 'child agent',
              })
            : undefined,
      capabilities: Array.isArray(args?.capabilities)
        ? args.capabilities.filter(
            (value): value is 'read' | 'write' | 'execute' =>
              value === 'read' || value === 'write' || value === 'execute',
          )
        : toolName === 'spawn_agent'
          ? (payload.mode === 'write' || args?.mode === 'write'
              ? ['read', 'write', 'execute']
              : ['read'])
          : undefined,
      delegatedRunId:
        typeof payload.delegated_run_id === 'string'
          ? payload.delegated_run_id
          : childSessionId,
      stage:
        isSpawnAgentBackground
          ? 'running'
          : payload.outcome === 'success'
            ? 'complete'
            : payload.outcome === 'partial'
              ? 'degraded'
              : payload.outcome === 'failed'
                ? 'failed'
                : payload.outcome === 'cancelled'
                  ? 'cancelled'
                  : typeof payload.success === 'boolean'
                    ? payload.success
                      ? 'complete'
                      : 'failed'
                    : undefined,
      message:
        typeof payload.message === 'string'
          ? payload.message
          : spawnResponse ?? spawnError,
      investigationSummary:
        typeof payload.investigation_summary === 'string'
          ? payload.investigation_summary
          : typeof payload.findings === 'string'
            ? payload.findings
            : spawnResponse,
      humanReview:
        typeof payload.human_review === 'string'
          ? payload.human_review
          : undefined,
      outcome:
        isSpawnAgentBackground
          ? undefined
          : payload.outcome === 'success'
            || payload.outcome === 'partial'
            || payload.outcome === 'failed'
            || payload.outcome === 'cancelled'
            ? payload.outcome
            : typeof payload.success === 'boolean'
              ? payload.success
                ? 'success'
                : 'failed'
              : undefined,
      confidence:
        payload.confidence === 'high'
        || payload.confidence === 'medium'
        || payload.confidence === 'low'
          ? payload.confidence
          : undefined,
      structuralCoverage:
        payload.structural_coverage === 'high'
        || payload.structural_coverage === 'medium'
        || payload.structural_coverage === 'low'
          ? payload.structural_coverage
          : undefined,
      semanticCoverage:
        payload.semantic_coverage === 'high'
        || payload.semantic_coverage === 'medium'
        || payload.semantic_coverage === 'low'
          ? payload.semantic_coverage
          : undefined,
      agents:
        childSessionId
          ? [
              {
                taskId: `session:${childSessionId}`,
                name: defaultAgentName(kind, {
                  ...args,
                  mode: typeof payload.mode === 'string' ? payload.mode : args?.mode,
                  model: typeof payload.model === 'string' ? payload.model : args?.model,
                  task: typeof args?.task === 'string' ? args.task : 'child agent',
                }),
                status: isSpawnAgentBackground
                  ? 'running'
                  : payload.success === false || Boolean(spawnError)
                    ? 'failed'
                    : 'complete',
                success: typeof payload.success === 'boolean' ? payload.success : undefined,
                toolCount: typeof payload.tool_calls === 'number' ? payload.tool_calls : 0,
                tokens: typeof payload.tokens_used === 'number' ? payload.tokens_used : 0,
                currentAction:
                  isSpawnAgentBackground
                    ? (typeof args?.task === 'string' && args.task.trim()
                        ? args.task.trim().slice(0, 120)
                        : typeof payload.message === 'string'
                          ? payload.message.slice(0, 120)
                          : 'Running in background')
                    : (spawnResponse ?? spawnError ?? (typeof args?.task === 'string' ? args.task : undefined))?.slice(0, 120),
                completionSummary: spawnResponse ?? spawnError,
                linesAdded: 0,
                linesRemoved: 0,
              },
            ]
          : payload.status === 'background_started'
            ? buildSeedDelegatedAgents(kind, args)
            : [],
      filesExamined: Array.isArray(payload.paths_examined)
        ? payload.paths_examined.filter(
            (value): value is string => typeof value === 'string',
          )
        : Array.isArray(payload.files_examined)
          ? payload.files_examined.filter(
              (value): value is string => typeof value === 'string',
            )
          : [],
      errors: Array.isArray(payload.errors)
        ? payload.errors.filter((value): value is string => typeof value === 'string')
        : spawnError
          ? [spawnError]
          : envelope.error?.message
            ? [envelope.error.message]
            : [],
      agentCount:
        typeof payload.agent_count === 'number'
          ? payload.agent_count
          : typeof payload.builder_count === 'number'
            ? payload.builder_count
            : childSessionId
              ? 1
              : undefined,
      usableAgents:
        typeof payload.usable_agents === 'number'
          ? payload.usable_agents
          : undefined,
      degradedAgents:
        typeof payload.degraded_agents === 'number'
          ? payload.degraded_agents
          : undefined,
      cancelledAgents:
        typeof payload.cancelled_agents === 'number'
          ? payload.cancelled_agents
          : undefined,
      successfulAgents:
        typeof payload.successful_agents === 'number'
          ? payload.successful_agents
          : undefined,
      failedAgents:
        typeof payload.failed_agents === 'number'
          ? payload.failed_agents
          : undefined,
      filesExaminedCount:
        typeof payload.paths_examined_count === 'number'
          ? payload.paths_examined_count
          : typeof payload.files_examined_count === 'number'
            ? payload.files_examined_count
            : undefined,
      outcomeReason:
        typeof payload.outcome_reason === 'string'
          ? payload.outcome_reason
          : undefined,
      totalTurns:
        typeof payload.total_turns === 'number'
          ? payload.total_turns
          : typeof payload.turns_used === 'number'
            ? payload.turns_used
            : undefined,
      totalDurationMs:
        typeof payload.total_duration_ms === 'number'
          ? payload.total_duration_ms
          : typeof payload.duration_ms === 'number'
            ? payload.duration_ms
            : undefined,
      linesAdded:
        typeof payload.lines_added === 'number'
          ? payload.lines_added
          : undefined,
      linesRemoved:
        typeof payload.lines_removed === 'number'
          ? payload.lines_removed
          : undefined,
      filesModified:
        typeof payload.files_modified === 'number'
          ? payload.files_modified
          : undefined,
      lockContentions:
        typeof payload.lock_contentions === 'number'
          ? payload.lock_contentions
          : undefined,
      totalLockWaitMs:
        typeof payload.total_lock_wait_ms === 'number'
          ? payload.total_lock_wait_ms
          : undefined,
      coverageGapNotice:
        typeof payload.coverage_gap_notice === 'string'
          ? payload.coverage_gap_notice
          : undefined,
    };

    const preferredAgents = kind === 'build' ? payload.builders : payload.agents;
    const fallbackAgents = kind === 'build' ? payload.agents : payload.builders;
    const agents = Array.isArray(preferredAgents) && preferredAgents.length > 0
      ? preferredAgents
      : fallbackAgents;
    if (Array.isArray(agents)) {
      artifact.agents = agents.flatMap((entry) => {
        if (!entry || typeof entry !== 'object') return [];
        const record = entry as Record<string, unknown>;
        const taskId =
          typeof record.agent === 'string'
            ? record.agent
            : typeof record.task_id === 'string'
              ? record.task_id
              : kind;
        const summary =
          typeof record.summary === 'string'
            ? record.summary
            : typeof record.output === 'string'
              ? record.output
              : undefined;
        const success = typeof record.success === 'boolean' ? record.success : undefined;
        const usableEvidence =
          typeof record.usable_evidence === 'boolean'
            ? record.usable_evidence
            : undefined;
        const termination =
          typeof record.termination === 'string' ? record.termination : undefined;
        const degradedSuccess =
          typeof record.degraded_success === 'boolean'
            ? record.degraded_success
            : (usableEvidence === true
                && (termination === 'provider_max_tokens' || termination === 'provider_timeout'));
        return [
          {
            taskId,
            name: delegatedDisplayName(taskId, defaultAgentName(kind, args)),
            status: delegatedAgentStatus(record),
            success,
            usableEvidence,
            degradedSuccess,
            termination,
            outcomeReason:
              typeof record.outcome_reason === 'string'
                ? record.outcome_reason
                : undefined,
            toolCount:
              typeof record.tool_calls === 'number'
                ? record.tool_calls
                : typeof record.turns_used === 'number'
                  ? record.turns_used
                  : 0,
            tokens: 0,
            currentAction: summary?.slice(0, 120),
            completionSummary: summary,
            linesAdded:
              typeof record.lines_added === 'number' ? record.lines_added : 0,
            linesRemoved:
              typeof record.lines_removed === 'number'
                ? record.lines_removed
                : 0,
            completedPlanTask:
              typeof record.completed_plan_task === 'string'
                ? record.completed_plan_task
                : undefined,
          },
        ];
      });

      const hasPerAgentSuccess = agents.some(
        (entry) => entry && typeof entry === 'object' && 'success' in entry,
      );
      const hasPerAgentUsability = agents.some(
        (entry) => entry && typeof entry === 'object' && 'usable_evidence' in entry,
      );
      const hasPerAgentDegradation = agents.some(
        (entry) => entry && typeof entry === 'object' && 'degraded_success' in entry,
      );
      if (hasPerAgentSuccess) {
        artifact.successfulAgents = artifact.agents.filter(
          (agent) => agent.success === true && agent.status !== 'degraded',
        ).length;
        artifact.failedAgents = artifact.agents.filter(
          (agent) => agent.status === 'failed',
        ).length;
      }
      if (hasPerAgentUsability) {
        artifact.usableAgents = artifact.agents.filter(
          (agent) => agent.usableEvidence === true,
        ).length;
      }
      if (hasPerAgentDegradation || artifact.agents.some((agent) => agent.status === 'degraded')) {
        artifact.degradedAgents = artifact.agents.filter(
          (agent) => agent.status === 'degraded',
        ).length;
      }
      if (artifact.agents.some((agent) => agent.status === 'cancelled')) {
        artifact.cancelledAgents = artifact.agents.filter(
          (agent) => agent.status === 'cancelled',
        ).length;
      }
      artifact.agentCount ??= artifact.agents.length;
    }

    return annotateDelegatedArtifactState(artifact);
  } catch {
    return undefined;
  }
}

export function applyDelegatedProgress(
  toolCall: ToolCall,
  event: DelegatedProgressEvent,
): ToolCall {
  const currentRunId = toolCall.delegated?.delegatedRunId || toolCall.delegatedRunId;
  if (
    isTerminalDelegatedStage(toolCall.delegated?.stage)
    && !isTerminalDelegatedStage(event.stage)
    && (!currentRunId || currentRunId === event.delegated_run_id)
  ) {
    // A late process-local progress frame must never reopen a run whose tool
    // result or durable hydration already established a terminal outcome.
    return toolCall;
  }

  const delegatedKind = resolveDelegatedKind(
    toolCall.name,
    toolCall.arguments,
    event.kind,
  ) ?? event.kind;
  const delegated = toolCall.delegated
    ? { ...toolCall.delegated, agents: [...toolCall.delegated.agents] }
    : createDelegatedArtifactState(delegatedKind, toolCall.arguments);
  delegated.delegatedRunId = event.delegated_run_id;
  delegated.stage = event.stage;
  delegated.kind = delegatedKind;
  const ordinal = canonicalTaskOrdinal(event.task_id, event.delegated_run_id);
  if (ordinal !== undefined) {
    delegated.agents = delegated.agents.filter((agent) => agent.taskId !== 'main');
  }
  let index = delegated.agents.findIndex((agent) => agent.taskId === event.task_id);
  if (
    index < 0
    && ordinal !== undefined
    && delegated.agents[ordinal]?.taskId.startsWith('declared:')
  ) {
    // Admission replaces the matching optimistic task row in place. This
    // keeps the table stable even when task progress arrives out of order.
    index = ordinal;
  }
  const previous = index >= 0 ? delegated.agents[index] : undefined;
  const agent: DelegatedAgentState = {
    ...previous,
    taskId: event.task_id,
    name: event.agent_name,
    status: compatibilityAgentStatus(event.status),
    taskState: event.status as DelegationTaskState,
    attemptCount: previous?.attemptCount,
    outcomeReason: previous?.outcomeReason,
    toolCount: event.tool_count,
    tokens: event.tokens,
    currentAction: event.current_action || undefined,
    completionSummary: event.completion_summary || undefined,
    linesAdded: event.lines_added,
    linesRemoved: event.lines_removed,
    completedPlanTask: event.completed_plan_task || undefined,
  };

  if (index >= 0) {
    delegated.agents[index] = agent;
  } else {
    delegated.agents.push(agent);
  }

  delegated.agentCount = Math.max(
    delegated.agentCount || 0,
    delegated.agents.length,
  );
  const successfulAgents = delegated.agents.filter(
    (entry) => entry.status === 'complete',
  ).length;
  const degradedAgents = delegated.agents.filter(
    (entry) => entry.status === 'degraded',
  ).length;
  const failedAgents = delegated.agents.filter(
    (entry) => entry.status === 'failed',
  ).length;
  const cancelledAgents = delegated.agents.filter(
    (entry) => entry.status === 'cancelled',
  ).length;
  delegated.successfulAgents = successfulAgents;
  delegated.usableAgents = successfulAgents + degradedAgents;
  delegated.degradedAgents = degradedAgents;
  delegated.cancelledAgents = cancelledAgents;
  delegated.failedAgents = failedAgents;
  delegated.outcome = delegatedOutcomeForStage(event.stage);
  return {
    ...toolCall,
    delegatedRunId: event.delegated_run_id,
    delegated: annotateDelegatedArtifactState(delegated),
    status: toolCallStatusForDelegatedStage(event.stage, toolCall.status),
  };
}

function parseRecentDelegatedRunArtifact(
  toolCall: ToolCall,
  recentRun: DelegatedRunResponse,
  kind: DelegatedToolKind,
): DelegatedArtifactState | undefined {
  if (!recentRun.artifact) return undefined;

  const artifact = parseDelegatedArtifactState(
    toolCall.name,
    JSON.stringify(recentRun.artifact),
    toolCall.arguments,
    kind,
  );
  if (!artifact) return undefined;

  artifact.kind = kind;
  artifact.delegatedRunId = recentRun.delegated_run_id;
  artifact.stage = recentRun.stage;
  artifact.outcome = delegatedOutcomeForStage(recentRun.stage) ?? artifact.outcome;
  artifact.humanReview = recentRun.human_review || artifact.humanReview;
  artifact.name = recentRun.child_name || artifact.name;
  if (recentRun.capabilities && recentRun.capabilities.length > 0) {
    artifact.capabilities = recentRun.capabilities;
  }
  if (recentRun.child_name && artifact.agents.length === 1) {
    artifact.agents[0].name = recentRun.child_name;
  }

  return annotateDelegatedArtifactState(artifact);
}

export function applyDelegatedSessionState(
  messages: ChatMessage[],
  delegatedTools: DelegatedToolStateResponse[] | null | undefined,
  recentRuns?: DelegatedRunResponse[] | null | undefined,
  runSummaries?: DelegatedRunSummaryResponse[] | null | undefined,
  delegationGroups?: DelegationGroupStateResponse[] | null | undefined,
): ChatMessage[] {
  if (
    (!delegatedTools || delegatedTools.length === 0)
    && (!recentRuns || recentRuns.length === 0)
    && (!runSummaries || runSummaries.length === 0)
    && (!delegationGroups || delegationGroups.length === 0)
  ) {
    return messages;
  }

  const delegatedByToolCall = new Map(
    (delegatedTools || []).map((snapshot) => [snapshot.tool_call_id, snapshot]),
  );
  const recentRunByToolCall = new Map<string, DelegatedRunResponse>();
  for (const run of recentRuns || []) {
    const toolCallId = run.parent_tool_call_id;
    if (!toolCallId) continue;
    const existing = recentRunByToolCall.get(toolCallId);
    if (
      !existing
      || run.updated_at > existing.updated_at
      || (
        run.updated_at === existing.updated_at
        && run.delegated_run_id > existing.delegated_run_id
      )
    ) {
      recentRunByToolCall.set(toolCallId, run);
    }
  }
  const summaryByToolCall = new Map<string, DelegatedRunSummaryResponse>();
  for (const summary of runSummaries || []) {
    const existing = summaryByToolCall.get(summary.parent_tool_call_id);
    if (
      !existing
      || summary.updated_at > existing.updated_at
      || (
        summary.updated_at === existing.updated_at
        && summary.delegated_run_id > existing.delegated_run_id
      )
    ) {
      summaryByToolCall.set(summary.parent_tool_call_id, summary);
    }
  }
  const groupByToolCall = new Map<string, DelegationGroupStateResponse>();
  for (const group of delegationGroups || []) {
    const toolCallId = group.parent_tool_call_id;
    if (!toolCallId) continue;
    const existing = groupByToolCall.get(toolCallId);
    if (!existing || group.updated_at > existing.updated_at) {
      groupByToolCall.set(toolCallId, group);
    }
  }

  return messages.map((message) => ({
    ...message,
    toolCalls: message.toolCalls?.map((toolCall) => {
      const unverifiedSnapshot = delegatedByToolCall.get(toolCall.id);
      const recentRun = recentRunByToolCall.get(toolCall.id);
      const group = groupByToolCall.get(toolCall.id);
      // New servers expose a compact, newest-per-tool durable index. It is the
      // lifecycle authority even when the full artifact has aged out of the
      // small recent window. Older servers fall back to the recent full row.
      const durableRun = summaryByToolCall.get(toolCall.id) ?? recentRun;
      const snapshot = unverifiedSnapshot && (
        !durableRun
        || durableRun.delegated_run_id === unverifiedSnapshot.delegated_run_id
      )
        ? unverifiedSnapshot
        : undefined;
      const durableArtifactRun = recentRun?.delegated_run_id === durableRun?.delegated_run_id
        ? recentRun
        : undefined;
      const delegatedKind = resolveDelegatedKind(
        toolCall.name,
        toolCall.arguments,
        snapshot?.kind ?? durableRun?.kind,
        durableRun?.capabilities,
      );
      if (!delegatedKind) return toolCall;

      const currentRunId = toolCall.delegated?.delegatedRunId || toolCall.delegatedRunId;
      const sameCurrentRun = !currentRunId
        || !durableRun
        || currentRunId === durableRun.delegated_run_id;
      const durableStage = groupStage(group?.state) ?? durableRun?.stage;
      const currentTerminalStage = sameCurrentRun
        && isTerminalDelegatedStage(toolCall.delegated?.stage)
        ? toolCall.delegated?.stage
        : undefined;

      if (!snapshot) {
        let delegated = toolCall.delegated
          ? { ...toolCall.delegated }
          : createDelegatedArtifactState(delegatedKind, toolCall.arguments);
        const durableArtifact = durableArtifactRun
          ? parseRecentDelegatedRunArtifact(toolCall, durableArtifactRun, delegatedKind)
          : undefined;
        if (durableArtifact) {
          delegated = mergeDelegatedArtifactState(delegated, durableArtifact);
          if (durableArtifact.agents.length > 0) {
            // A durable terminal artifact is authoritative; do not retain
            // optimistic launch rows that never received a matching live ID.
            delegated.agents = durableArtifact.agents;
          }
        }
        delegated.kind = delegatedKind;
        const canonicalStage = isTerminalDelegatedStage(durableStage)
          ? durableStage
          : currentTerminalStage ?? durableStage;
        if (canonicalStage) {
          delegated.stage = canonicalStage;
          delegated.outcome = delegatedOutcomeForStage(canonicalStage);
        }
        if (durableRun?.child_name) {
          delegated.name = durableRun.child_name;
          if (delegated.agents.length === 1) {
            delegated.agents[0].name = durableRun.child_name;
          }
        }
        if (durableRun?.capabilities && durableRun.capabilities.length > 0) {
          delegated.capabilities = durableRun.capabilities;
        }
        delegated = applyGroupProjection(delegated, group);
        return {
          ...toolCall,
          delegatedRunId:
            durableRun?.delegated_run_id || toolCall.delegatedRunId,
          delegated: annotateDelegatedArtifactState(delegated),
          status: toolCallStatusForDelegatedStage(canonicalStage, toolCall.status),
        };
      }

      const canonicalStage = isTerminalDelegatedStage(durableStage)
        ? durableStage
        : currentTerminalStage ?? snapshot.stage;

      const delegated: DelegatedArtifactState = {
        kind: delegatedKind,
        name: durableRun?.child_name || toolCall.delegated?.name,
        capabilities:
          durableRun?.capabilities && durableRun.capabilities.length > 0
            ? durableRun.capabilities
            : toolCall.delegated?.capabilities,
        delegatedRunId:
          snapshot.delegated_run_id
          || durableRun?.delegated_run_id
          || toolCall.delegatedRunId,
        stage: canonicalStage,
        agents: group ? groupAgents(group) : snapshot.agents.map((agent) => ({
          taskId: agent.task_id,
          name: agent.agent_name,
          status: agent.status as DelegatedAgentState['status'],
          outcomeReason: undefined,
          toolCount: agent.tool_count,
          tokens: agent.tokens,
          currentAction: agent.current_action || undefined,
          completionSummary: agent.completion_summary || undefined,
          linesAdded: agent.lines_added,
          linesRemoved: agent.lines_removed,
          completedPlanTask: agent.completed_plan_task || undefined,
        })),
        thinking: toolCall.delegated?.thinking,
        filesExamined: toolCall.delegated?.filesExamined || [],
        errors: toolCall.delegated?.errors || [],
        agentCount: Math.max(
          toolCall.delegated?.agentCount || 0,
          group?.tasks.length ?? snapshot.agents.length,
        ),
        usableAgents: snapshot.agents.filter(
          (agent) => agent.status === 'complete' || agent.status === 'degraded',
        ).length,
        degradedAgents: snapshot.agents.filter((agent) => agent.status === 'degraded')
          .length,
        cancelledAgents: snapshot.agents.filter(
          (agent) => agent.status === 'cancelled',
        ).length,
        successfulAgents: snapshot.agents.filter((agent) => agent.status === 'complete')
          .length,
        failedAgents: snapshot.agents.filter((agent) => agent.status === 'failed')
          .length,
        filesExaminedCount:
          toolCall.delegated?.filesExaminedCount
          || toolCall.delegated?.filesExamined?.length
          || 0,
        totalTargets:
          toolCall.delegated?.totalTargets
          || toolCall.delegated?.agentCount
          || snapshot.agents.length,
        outcome: delegatedOutcomeForStage(canonicalStage),
      };

      let canonicalDelegated = mergeDelegatedArtifactState(toolCall.delegated, delegated);
      const durableArtifact = durableArtifactRun
        ? parseRecentDelegatedRunArtifact(toolCall, durableArtifactRun, delegatedKind)
        : undefined;
      if (durableArtifact && isTerminalDelegatedStage(canonicalStage)) {
        canonicalDelegated = mergeDelegatedArtifactState(
          canonicalDelegated,
          durableArtifact,
        );
        if (durableArtifact.agents.length > 0) {
          canonicalDelegated.agents = durableArtifact.agents;
        }
        canonicalDelegated.stage = canonicalStage;
        canonicalDelegated.outcome = delegatedOutcomeForStage(canonicalStage);
      }
      canonicalDelegated = applyGroupProjection(canonicalDelegated, group);

      return {
        ...toolCall,
        delegatedRunId:
          snapshot.delegated_run_id
          || durableRun?.delegated_run_id
          || toolCall.delegatedRunId,
        delegated: annotateDelegatedArtifactState(canonicalDelegated),
        status: toolCallStatusForDelegatedStage(canonicalStage, toolCall.status),
      };
    }),
  }));
}
