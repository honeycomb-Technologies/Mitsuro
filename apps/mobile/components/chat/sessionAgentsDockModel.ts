import type { ChatMessage, SessionChildAgentResponse, ToolCall } from "@mitsuro/api";

export type DockAgentStatus = "running" | "completed" | "failed" | "cancelled";

export interface DockAgentItem {
  id: string;
  childSessionId: string | null;
  title: string;
  mode: string;
  model: string;
  status: DockAgentStatus;
  currentTool: string | null;
  currentAction: string | null;
  toolCalls: number;
  tokensUsed: number;
  summary: string | null;
  startedAtMs: number | null;
  updatedAt: string;
}

export interface SessionAgentsDockModel {
  /** Active or current-task delegated subagents shown in the primary stack. */
  agents: DockAgentItem[];
  /** Settled delegated subagents from earlier tasks in this conversation. */
  archivedAgents: DockAgentItem[];
  archivedCount: number;
  totalCount: number;
  runningCount: number;
  completedCount: number;
  failedCount: number;
  totalToolCalls: number;
  totalTokens: number;
  headline: string;
  subtitle: string;
  counterLabel: string;
}

function cleanAgentTitle(raw: string | null | undefined, fallback: string): string {
  const trimmed = (raw ?? "").trim().replace(/^Agent:\s*/i, "");
  if (!trimmed) return fallback;
  const firstLine = trimmed.split("\n")[0]?.trim() ?? trimmed;
  return firstLine.length > 96 ? `${firstLine.slice(0, 95).trimEnd()}…` : firstLine;
}

function cleanSingleLinePreview(raw: string | null | undefined, maxChars = 110): string | null {
  if (!raw) return null;
  const plain = raw
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/[`*~#]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
  if (!plain) return null;
  return plain.length > maxChars ? `${plain.slice(0, maxChars - 1).trimEnd()}…` : plain;
}

function normalizeStatusFromToolCall(toolCall: ToolCall): DockAgentStatus {
  const stage = toolCall.delegated?.stage;
  if (stage === "running") return "running";
  if (stage === "cancelled") return "cancelled";
  if (stage === "failed" || toolCall.status === "error") return "failed";
  if (stage === "complete" || stage === "degraded") return "completed";
  if (toolCall.status === "running" || toolCall.status === "pending") return "running";
  return "completed";
}

function extractFallbackAgentsFromMessages(
  messages: ChatMessage[],
  parentSessionId?: string | null,
): DockAgentItem[] {
  const items: DockAgentItem[] = [];
  for (const message of messages) {
    if (message.role !== "assistant" || !message.toolCalls?.length) continue;
    for (const toolCall of message.toolCalls) {
      if (toolCall.name.toLowerCase() !== "spawn_agent") continue;
      const agent = toolCall.delegated?.agents[0];
      const rawChildSessionId =
        toolCall.delegatedRunId ||
        toolCall.delegated?.delegatedRunId ||
        (agent?.taskId.startsWith("session:")
          ? agent.taskId.slice("session:".length).trim()
          : null) ||
        null;
      const childSessionId =
        rawChildSessionId && rawChildSessionId !== parentSessionId
          ? rawChildSessionId
          : null;
      if (rawChildSessionId && rawChildSessionId === parentSessionId) {
        continue;
      }
      const args = toolCall.arguments ?? {};
      const nameArg = typeof args.name === "string" ? args.name : undefined;
      const outputName = (() => {
        if (!toolCall.output) return undefined;
        try {
          const parsed = JSON.parse(toolCall.output) as Record<string, unknown>;
          const inner = (parsed.data ?? parsed.result ?? parsed) as Record<string, unknown>;
          return typeof inner.name === "string" && inner.name.trim()
            ? inner.name.trim()
            : undefined;
        } catch {
          return undefined;
        }
      })();
      const taskArg = typeof args.task === "string" ? args.task : undefined;
      const modeArg = typeof args.mode === "string" ? args.mode : "write";
      const modelArg = typeof args.model === "string" ? args.model : "inherit";
      const status = normalizeStatusFromToolCall(toolCall);
      items.push({
        id: childSessionId || `tool:${toolCall.id}`,
        childSessionId,
        title: cleanAgentTitle(
          nameArg || outputName || toolCall.delegated?.name || agent?.name || taskArg,
          `${modeArg} subagent`,
        ),
        mode: modeArg,
        model: modelArg,
        status,
        currentTool: null,
        currentAction:
          cleanSingleLinePreview(agent?.currentAction) ||
          (status === "running"
            ? "Working in background"
            : cleanSingleLinePreview(toolCall.delegated?.message)),
        toolCalls: agent?.toolCount ?? 0,
        tokensUsed: agent?.tokens ?? 0,
        summary:
          agent?.completionSummary ||
          toolCall.delegated?.investigationSummary ||
          toolCall.delegated?.message ||
          null,
        startedAtMs: null,
        updatedAt: "",
      });
    }
  }
  return items;
}

function sortAgents(items: DockAgentItem[]): DockAgentItem[] {
  return [...items].sort((left, right) => {
    const leftRunning = left.status === "running" ? 1 : 0;
    const rightRunning = right.status === "running" ? 1 : 0;
    if (leftRunning !== rightRunning) return rightRunning - leftRunning;
    // Keep stable creation/spawn order instead of re-shuffling by `updatedAt`
    // on every tool step so named subagents stay anchored in place.
    const leftStart = left.startedAtMs ?? Number.MAX_SAFE_INTEGER;
    const rightStart = right.startedAtMs ?? Number.MAX_SAFE_INTEGER;
    if (leftStart !== rightStart) return leftStart - rightStart;
    return left.id.localeCompare(right.id);
  });
}

export function formatCompactTokens(tokens: number): string | null {
  if (tokens <= 0) return null;
  if (tokens < 1_000) return `${tokens} tok`;
  const compact =
    tokens < 10_000
      ? (tokens / 1_000).toFixed(1)
      : Math.round(tokens / 1_000).toString();
  return `${compact.replace(/\.0$/, "")}k tok`;
}

/**
 * Merge authoritative parent-scoped child sessions (`GET /api/sessions/:id/children`
 * + live SSE updates) with `spawn_agent` tool calls in the transcript, scoped to
 * delegated subagents only (never the main parent session).
 *
 * Active/current-task subagents populate the bottom dock (`agents`); completed
 * subagents from prior user turns move into `archivedAgents` so starting a new
 * task clears the dock cleanly instead of stacking indefinitely.
 */
export function buildSessionAgentsDockModel(
  childAgents: SessionChildAgentResponse[] | undefined,
  messages: ChatMessage[],
  parentSessionId?: string | null,
): SessionAgentsDockModel | null {
  const byId = new Map<string, DockAgentItem>();

  for (const child of childAgents ?? []) {
    // Hard boundary: never include the main/parent session itself in the subagent stack.
    if (parentSessionId && child.child_session_id === parentSessionId) {
      continue;
    }
    byId.set(child.child_session_id, {
      id: child.child_session_id,
      childSessionId: child.child_session_id,
      title: cleanAgentTitle(
        child.title || child.task,
        `${child.mode || "write"} subagent`,
      ),
      mode: child.mode || "write",
      model: child.model || "inherit",
      status: child.status,
      currentTool: child.current_tool,
      currentAction: child.current_tool
        ? `Running ${child.current_tool}`
        : child.status === "running"
          ? "Working in background"
          : cleanSingleLinePreview(child.summary),
      toolCalls: child.tool_calls,
      tokensUsed: child.tokens_used,
      summary: child.summary,
      startedAtMs: child.started_at_ms ?? null,
      updatedAt: child.updated_at,
    });
  }

  let lastUserIndex = -1;
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    if (messages[i]?.role === "user") {
      lastUserIndex = i;
      break;
    }
  }

  const previousTurnMessages =
    lastUserIndex > 0 ? messages.slice(0, lastUserIndex) : [];
  const currentTurnMessages =
    lastUserIndex >= 0 ? messages.slice(lastUserIndex + 1) : messages;

  const previousTurnFallbacks = extractFallbackAgentsFromMessages(
    previousTurnMessages,
    parentSessionId,
  );
  const currentTurnFallbacks = extractFallbackAgentsFromMessages(
    currentTurnMessages,
    parentSessionId,
  );

  const previousTurnChildIds = new Set<string>();
  for (const item of previousTurnFallbacks) {
    if (item.childSessionId) previousTurnChildIds.add(item.childSessionId);
  }
  const currentTurnChildIds = new Set<string>();
  const currentTurnFallbackIds = new Set<string>();
  let currentTurnUnlinkedCount = 0;
  for (const item of currentTurnFallbacks) {
    currentTurnFallbackIds.add(item.id);
    if (item.childSessionId) {
      currentTurnChildIds.add(item.childSessionId);
    } else {
      currentTurnUnlinkedCount += 1;
    }
  }

  const allFallbacks = [...previousTurnFallbacks, ...currentTurnFallbacks];
  for (const fallback of allFallbacks) {
    if (fallback.childSessionId && byId.has(fallback.childSessionId)) {
      const existing = byId.get(fallback.childSessionId)!;
      byId.set(fallback.childSessionId, {
        ...existing,
        title:
          existing.title &&
          existing.title !== `${existing.mode} subagent` &&
          existing.title !== `${existing.mode} agent`
            ? existing.title
            : fallback.title,
        toolCalls: Math.max(existing.toolCalls, fallback.toolCalls),
        tokensUsed: Math.max(existing.tokensUsed, fallback.tokensUsed),
        summary: existing.summary || fallback.summary,
      });
      continue;
    }
    // If we already have authoritative child sessions from the server and this
    // fallback lacks a childSessionId (pre-v0.11.4 persisted call), skip adding
    // a duplicate unlinked shell.
    if (!fallback.childSessionId && (childAgents?.length ?? 0) > 0) {
      continue;
    }
    byId.set(fallback.id, fallback);
  }

  const allAgents = sortAgents([...byId.values()]);
  if (allAgents.length === 0) return null;

  let currentAgents: DockAgentItem[];
  let archivedAgents: DockAgentItem[];

  if (lastUserIndex < 0) {
    // No human turn messages loaded yet (e.g., direct metadata render or test):
    // keep all known subagents visible.
    currentAgents = allAgents;
    archivedAgents = [];
  } else {
    currentAgents = [];
    archivedAgents = [];
    const unmatchedCandidates: DockAgentItem[] = [];

    for (const agent of allAgents) {
      if (agent.status === "running") {
        currentAgents.push(agent);
      } else if (
        (agent.childSessionId && currentTurnChildIds.has(agent.childSessionId)) ||
        (!agent.childSessionId && currentTurnFallbackIds.has(agent.id))
      ) {
        currentAgents.push(agent);
      } else if (
        agent.childSessionId &&
        previousTurnChildIds.has(agent.childSessionId)
      ) {
        archivedAgents.push(agent);
      } else {
        unmatchedCandidates.push(agent);
      }
    }

    // If the current turn has pre-v0.11.4 unlinked `spawn_agent` calls (no
    // child_session_id in tool output), claim only up to that exact count of
    // newest unmatched server children; older ones stay archived.
    let remainingUnlinked =
      currentTurnChildIds.size === 0 ? currentTurnUnlinkedCount : 0;
    for (const candidate of unmatchedCandidates) {
      if (remainingUnlinked > 0) {
        currentAgents.push(candidate);
        remainingUnlinked -= 1;
      } else {
        archivedAgents.push(candidate);
      }
    }

    currentAgents = sortAgents(currentAgents);
    archivedAgents = [...archivedAgents].sort((a, b) => {
      const aTime = a.updatedAt ? Date.parse(a.updatedAt) : 0;
      const bTime = b.updatedAt ? Date.parse(b.updatedAt) : 0;
      if (aTime !== bTime) return bTime - aTime;
      return a.id.localeCompare(b.id);
    });
  }

  // Clear the active dock when a new task starts and has no active or
  // current-turn subagents.
  if (currentAgents.length === 0) return null;

  const totalCount = currentAgents.length;
  const runningCount = currentAgents.filter((a) => a.status === "running").length;
  const completedCount = currentAgents.filter((a) => a.status === "completed").length;
  const failedCount = currentAgents.filter(
    (a) => a.status === "failed" || a.status === "cancelled",
  ).length;
  const totalToolCalls = currentAgents.reduce((sum, a) => sum + a.toolCalls, 0);
  const totalTokens = currentAgents.reduce((sum, a) => sum + a.tokensUsed, 0);

  const headline =
    runningCount > 0
      ? runningCount === 1
        ? "1 subagent running"
        : `${runningCount} subagents running`
      : failedCount > 0 && completedCount === 0
        ? failedCount === 1
          ? "1 subagent stopped"
          : `${failedCount} subagents stopped`
        : totalCount === 1
          ? "1 subagent complete"
          : `${completedCount} of ${totalCount} subagents complete`;

  const lead = currentAgents[0]!;
  const subtitleParts: string[] = [];
  if (runningCount > 0) {
    const runningAgents = currentAgents.filter((a) => a.status === "running");
    if (runningAgents.length === 1) {
      subtitleParts.push(lead.title);
    } else if (runningAgents.length === 2) {
      subtitleParts.push(`${runningAgents[0]!.title} · ${runningAgents[1]!.title}`);
    } else {
      subtitleParts.push(
        `${runningAgents[0]!.title} · ${runningAgents[1]!.title} +${runningAgents.length - 2}`,
      );
    }
  } else {
    if (totalToolCalls > 0) {
      subtitleParts.push(
        totalToolCalls === 1 ? "1 tool call" : `${totalToolCalls} tool calls`,
      );
    }
    const tokenLabel = formatCompactTokens(totalTokens);
    if (tokenLabel) subtitleParts.push(tokenLabel);
    if (failedCount > 0) subtitleParts.push(`${failedCount} stopped`);
    if (subtitleParts.length === 0) subtitleParts.push(lead.title);
  }

  const counterLabel =
    runningCount > 0
      ? totalToolCalls > 0
        ? `${runningCount}/${totalCount} · ${totalToolCalls} tools`
        : `${runningCount}/${totalCount}`
      : `${completedCount}/${totalCount}`;

  return {
    agents: currentAgents,
    archivedAgents,
    archivedCount: archivedAgents.length,
    totalCount,
    runningCount,
    completedCount,
    failedCount,
    totalToolCalls,
    totalTokens,
    headline,
    subtitle: subtitleParts.join(" · "),
    counterLabel,
  };
}
