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
  updatedAt: string;
}

export interface SessionAgentsDockModel {
  agents: DockAgentItem[];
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

function normalizeStatusFromToolCall(toolCall: ToolCall): DockAgentStatus {
  const stage = toolCall.delegated?.stage;
  if (stage === "running") return "running";
  if (stage === "cancelled") return "cancelled";
  if (stage === "failed" || toolCall.status === "error") return "failed";
  if (stage === "complete" || stage === "degraded") return "completed";
  if (toolCall.status === "running" || toolCall.status === "pending") return "running";
  return "completed";
}

function extractFallbackAgentsFromMessages(messages: ChatMessage[]): DockAgentItem[] {
  const items: DockAgentItem[] = [];
  for (const message of messages) {
    if (message.role !== "assistant" || !message.toolCalls?.length) continue;
    for (const toolCall of message.toolCalls) {
      if (toolCall.name.toLowerCase() !== "spawn_agent") continue;
      const agent = toolCall.delegated?.agents[0];
      const childSessionId =
        toolCall.delegatedRunId ||
        toolCall.delegated?.delegatedRunId ||
        (agent?.taskId.startsWith("session:")
          ? agent.taskId.slice("session:".length).trim()
          : null) ||
        null;
      const args = toolCall.arguments ?? {};
      const taskArg = typeof args.task === "string" ? args.task : undefined;
      const modeArg = typeof args.mode === "string" ? args.mode : "write";
      const modelArg = typeof args.model === "string" ? args.model : "inherit";
      const status = normalizeStatusFromToolCall(toolCall);
      items.push({
        id: childSessionId || `tool:${toolCall.id}`,
        childSessionId,
        title: cleanAgentTitle(
          taskArg || toolCall.delegated?.name || agent?.name,
          `${modeArg} agent`,
        ),
        mode: modeArg,
        model: modelArg,
        status,
        currentTool: null,
        currentAction:
          agent?.currentAction ||
          (status === "running" ? "Working in background" : toolCall.delegated?.message || null),
        toolCalls: agent?.toolCount ?? 0,
        tokensUsed: agent?.tokens ?? 0,
        summary:
          agent?.completionSummary ||
          toolCall.delegated?.investigationSummary ||
          toolCall.delegated?.message ||
          null,
        updatedAt: "",
      });
    }
  }
  return items;
}

export function formatCompactTokens(tokens: number): string | null {
  if (tokens <= 0) return null;
  if (tokens < 1_000) return `${tokens} tok`;
  const compact = tokens < 10_000 ? (tokens / 1_000).toFixed(1) : Math.round(tokens / 1_000).toString();
  return `${compact.replace(/\.0$/, "")}k tok`;
}

/**
 * Merge authoritative parent-scoped child sessions (`GET /api/sessions/:id/children`
 * + live SSE updates) with any `spawn_agent` tool calls present in the active
 * transcript so the bottom stacked Agents dock renders immediately and stays
 * accurate across live runs and reloads.
 */
export function buildSessionAgentsDockModel(
  childAgents: SessionChildAgentResponse[] | undefined,
  messages: ChatMessage[],
): SessionAgentsDockModel | null {
  const byId = new Map<string, DockAgentItem>();

  for (const child of childAgents ?? []) {
    byId.set(child.child_session_id, {
      id: child.child_session_id,
      childSessionId: child.child_session_id,
      title: cleanAgentTitle(child.title || child.task, `${child.mode || "write"} agent`),
      mode: child.mode || "write",
      model: child.model || "inherit",
      status: child.status,
      currentTool: child.current_tool,
      currentAction: child.current_tool
        ? `Running ${child.current_tool}`
        : child.status === "running"
          ? "Working in background"
          : child.summary,
      toolCalls: child.tool_calls,
      tokensUsed: child.tokens_used,
      summary: child.summary,
      updatedAt: child.updated_at,
    });
  }

  for (const fallback of extractFallbackAgentsFromMessages(messages)) {
    if (fallback.childSessionId && byId.has(fallback.childSessionId)) {
      const existing = byId.get(fallback.childSessionId)!;
      byId.set(fallback.childSessionId, {
        ...existing,
        title:
          existing.title && existing.title !== `${existing.mode} agent`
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

  const agents = [...byId.values()].sort((left, right) => {
    const leftRunning = left.status === "running" ? 1 : 0;
    const rightRunning = right.status === "running" ? 1 : 0;
    if (leftRunning !== rightRunning) return rightRunning - leftRunning;
    return right.updatedAt.localeCompare(left.updatedAt);
  });

  if (agents.length === 0) return null;

  const totalCount = agents.length;
  const runningCount = agents.filter((a) => a.status === "running").length;
  const completedCount = agents.filter((a) => a.status === "completed").length;
  const failedCount = agents.filter(
    (a) => a.status === "failed" || a.status === "cancelled",
  ).length;
  const totalToolCalls = agents.reduce((sum, a) => sum + a.toolCalls, 0);
  const totalTokens = agents.reduce((sum, a) => sum + a.tokensUsed, 0);

  const headline =
    runningCount > 0
      ? runningCount === 1
        ? "1 agent running"
        : `${runningCount} agents running`
      : failedCount > 0 && completedCount === 0
        ? failedCount === 1
          ? "1 agent failed"
          : `${failedCount} agents failed`
        : totalCount === 1
          ? "1 agent complete"
          : `${completedCount} of ${totalCount} agents complete`;

  const lead = agents[0]!;
  const subtitleParts: string[] = [];
  if (runningCount > 0) {
    if (lead.currentTool) {
      subtitleParts.push(`${lead.currentTool} · ${lead.title}`);
    } else {
      subtitleParts.push(lead.title);
    }
  } else {
    if (totalToolCalls > 0) {
      subtitleParts.push(
        totalToolCalls === 1 ? "1 tool call" : `${totalToolCalls} tool calls`,
      );
    }
    const tokenLabel = formatCompactTokens(totalTokens);
    if (tokenLabel) subtitleParts.push(tokenLabel);
    if (failedCount > 0) subtitleParts.push(`${failedCount} failed`);
    if (subtitleParts.length === 0) subtitleParts.push(lead.title);
  }

  const counterLabel =
    runningCount > 0
      ? totalToolCalls > 0
        ? `${runningCount}/${totalCount} · ${totalToolCalls} tools`
        : `${runningCount}/${totalCount}`
      : `${completedCount}/${totalCount}`;

  return {
    agents,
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
