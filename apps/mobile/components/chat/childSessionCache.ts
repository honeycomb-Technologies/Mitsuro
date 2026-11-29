import type {
  ChatMessage,
  MitsuroClient,
  PartialAssistantState,
  SessionChildAgentResponse,
  ToolCall,
} from "@mitsuro/api";
import { processStoredMessages } from "@mitsuro/state";

export interface CachedChildSession {
  title: string | null;
  messages: ChatMessage[];
  active: boolean;
  fetchedAt: number;
  isOptimisticSeed?: boolean;
}

const MAX_CACHED_CHILD_SESSIONS = 24;
const COMPLETED_FRESH_MS = 15_000;

const sessionCache = new Map<string, CachedChildSession>();
const metadataById = new Map<string, SessionChildAgentResponse>();
const inFlight = new Map<string, Promise<CachedChildSession | null>>();

function setCacheEntry(childSessionId: string, entry: CachedChildSession) {
  sessionCache.delete(childSessionId);
  sessionCache.set(childSessionId, entry);
  while (sessionCache.size > MAX_CACHED_CHILD_SESSIONS) {
    const oldest = sessionCache.keys().next().value;
    if (!oldest) break;
    sessionCache.delete(oldest);
  }
}

export function rememberChildAgentMetadata(
  agents: ReadonlyArray<SessionChildAgentResponse>,
): void {
  for (const agent of agents) {
    metadataById.set(agent.child_session_id, agent);
  }
  while (metadataById.size > MAX_CACHED_CHILD_SESSIONS * 2) {
    const oldest = metadataById.keys().next().value;
    if (!oldest) break;
    metadataById.delete(oldest);
  }
}

export function buildOptimisticChildMessages(
  meta: SessionChildAgentResponse | undefined,
): ChatMessage[] {
  if (!meta) return [];
  const messages: ChatMessage[] = [];
  const promptText = (meta.task || meta.title || "").trim();
  if (promptText) {
    messages.push({
      id: `seed-user-${meta.child_session_id}`,
      role: "user",
      content: promptText,
    });
  }
  const recentLines = (meta.recent_activity ?? []).filter(
    (line) => typeof line === "string" && line.trim().length > 0,
  );
  if (meta.status === "running") {
    const statusParts: string[] = [];
    if (meta.current_tool) {
      statusParts.push(`Running \`${meta.current_tool}\`…`);
    }
    if (recentLines.length > 0) {
      statusParts.push(recentLines.slice(-6).join("\n"));
    }
    if (statusParts.length > 0) {
      messages.push({
        id: `seed-live-${meta.child_session_id}`,
        role: "assistant",
        content: statusParts.join("\n\n"),
        kind: "live_partial",
      });
    }
  } else if (meta.summary?.trim()) {
    messages.push({
      id: `seed-summary-${meta.child_session_id}`,
      role: "assistant",
      content: meta.summary.trim(),
    });
  }
  return messages;
}

export function getInitialChildSessionSnapshot(
  childSessionId: string,
): CachedChildSession | null {
  const cached = sessionCache.get(childSessionId);
  if (cached) return cached;
  const meta = metadataById.get(childSessionId);
  if (!meta) return null;
  const messages = buildOptimisticChildMessages(meta);
  if (messages.length === 0) return null;
  return {
    title: meta.title || meta.task || null,
    messages,
    active: meta.status === "running",
    fetchedAt: 0,
    isOptimisticSeed: true,
  };
}

export function mergeLivePartialIntoChildMessages(
  baseMessages: ChatMessage[],
  partial: PartialAssistantState | null | undefined,
  childSessionId: string,
): ChatMessage[] {
  if (!partial) return baseMessages;
  const hasText = Boolean(partial.text?.trim());
  const hasThinking = Boolean(partial.thinking?.trim());
  const rawTools = partial.tool_calls ?? [];
  if (!hasText && !hasThinking && rawTools.length === 0) {
    return baseMessages;
  }

  const toolCalls: ToolCall[] = rawTools.map((tc) => ({
    id: tc.id,
    name: tc.name,
    arguments:
      tc.arguments && typeof tc.arguments.value === "object" && tc.arguments.value !== null
        ? (tc.arguments.value as Record<string, unknown>)
        : undefined,
    status: "running",
  }));
  const renderParts: NonNullable<ChatMessage["renderParts"]> = [];
  if (hasThinking) {
    renderParts.push({
      type: "thinking",
      id: `live-thinking-${childSessionId}`,
      content: partial.thinking ?? "",
    });
  }
  for (const tc of toolCalls) {
    renderParts.push({
      type: "tool",
      id: `live-tool-${tc.id}`,
      toolCallId: tc.id,
    });
  }
  if (hasText) {
    renderParts.push({
      type: "text",
      id: `live-text-${childSessionId}`,
      content: partial.text,
      ...(partial.citations?.length ? { citations: partial.citations } : {}),
    });
  }

  const liveMessage: ChatMessage = {
    id: `live-partial-${childSessionId}`,
    role: "assistant",
    content: partial.text ?? "",
    thinking: partial.thinking,
    toolCalls,
    renderParts,
    kind: "live_partial",
  };
  return [...baseMessages, liveMessage];
}

export function updateChildSessionCache(
  childSessionId: string,
  title: string | null,
  messages: ChatMessage[],
  active: boolean,
): CachedChildSession {
  const entry: CachedChildSession = {
    title,
    messages,
    active,
    fetchedAt: Date.now(),
    isOptimisticSeed: false,
  };
  setCacheEntry(childSessionId, entry);
  return entry;
}

/**
 * Single-flight background prefetch for a child session so tapping a row in
 * `SessionAgentsDock` paints on frame 0 with zero loading spinner.
 */
export function prefetchChildSession(
  client: MitsuroClient | null | undefined,
  childSessionId: string,
  knownActive = false,
): Promise<CachedChildSession | null> {
  if (!client || !childSessionId) return Promise.resolve(null);
  const existing = sessionCache.get(childSessionId);
  if (
    existing &&
    !existing.isOptimisticSeed &&
    !existing.active &&
    !knownActive &&
    Date.now() - existing.fetchedAt < COMPLETED_FRESH_MS
  ) {
    return Promise.resolve(existing);
  }
  const activePromise = inFlight.get(childSessionId);
  if (activePromise) return activePromise;

  const task = client
    .getSession(childSessionId)
    .then((sessionData) => {
      const previous = sessionCache.get(childSessionId)?.messages ?? [];
      const parsed = processStoredMessages(sessionData.messages, previous);
      const isActive =
        knownActive ||
        sessionData.session.agent_state === "streaming" ||
        sessionData.session.agent_state === "thinking" ||
        sessionData.session.agent_state === "tool_executing";
      return updateChildSessionCache(
        childSessionId,
        sessionData.session.title || null,
        parsed,
        isActive,
      );
    })
    .catch(() => null)
    .finally(() => {
      inFlight.delete(childSessionId);
    });

  inFlight.set(childSessionId, task);
  return task;
}
