import type { SessionResponse, SessionType } from "@mitsuro/api";

export type ThreadDensity = "comfortable" | "compact";
export type CodeThreadView = "priority" | "recent" | "projects";
export type SessionProviderKey =
  | "openai"
  | "anthropic"
  | "xai"
  | "minimax"
  | "openrouter"
  | "opencode_go"
  | "opencode"
  | "zai"
  | "exo"
  | "ollama"
  | "lm_studio"
  | "llama_cpp"
  | "vllm"
  | "openai_compatible"
  | "unknown";

export interface CodeProjectThreadGroup {
  directory: string;
  sessions: SessionResponse[];
  updatedAt: number;
  pinnedAt: number;
}

export interface ChronologicalThreadDayGroup {
  key: string;
  label: string;
  sessions: SessionResponse[];
  dayStart: number;
}

function updatedAt(session: SessionResponse): number {
  const value = new Date(session.updated_at).getTime();
  return Number.isFinite(value) ? value : 0;
}

function pinnedAt(session: SessionResponse): number {
  if (!session.pinned_at) return 0;
  const value = new Date(session.pinned_at).getTime();
  return Number.isFinite(value) ? value : 0;
}

function compareThreadOrder(left: SessionResponse, right: SessionResponse): number {
  const leftPinned = pinnedAt(left);
  const rightPinned = pinnedAt(right);
  if (leftPinned !== rightPinned) {
    if (leftPinned === 0) return 1;
    if (rightPinned === 0) return -1;
    return rightPinned - leftPinned;
  }
  return updatedAt(right) - updatedAt(left);
}

export function sessionProjectDirectory(session: SessionResponse): string {
  return session.project_dir ?? session.working_dir ?? "Neutral";
}

export function sessionModelLabel(model: string | null | undefined): string | null {
  if (!model) return null;
  const segments = model.split(/[/:]/).filter(Boolean);
  return segments.at(-1) ?? model;
}

export function sessionProviderKey(
  session: Pick<SessionResponse, "model" | "model_key">,
): SessionProviderKey {
  const raw = `${session.model_key?.provider ?? ""} ${session.model ?? ""}`
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]/g, "");
  if (raw.includes("openrouter")) return "openrouter";
  if (raw.includes("opencodego")) return "opencode_go";
  if (raw.includes("opencode")) return "opencode";
  if (raw.includes("openaicompatible")) return "openai_compatible";
  if (raw.includes("openai")) return "openai";
  if (raw.includes("anthropic") || raw.includes("claude")) return "anthropic";
  if (raw.includes("minimax")) return "minimax";
  if (raw.includes("xai") || raw.includes("grok")) return "xai";
  if (raw.includes("zai") || raw.includes("zhipu")) return "zai";
  if (raw.startsWith("exo")) return "exo";
  if (raw.includes("ollama")) return "ollama";
  if (raw.includes("lmstudio")) return "lm_studio";
  if (raw.includes("llamacpp")) return "llama_cpp";
  if (raw.includes("vllm")) return "vllm";
  return "unknown";
}

export function sessionProviderLabel(
  session: Pick<SessionResponse, "model" | "model_key">,
): string {
  switch (sessionProviderKey(session)) {
    case "openai":
      return "OpenAI";
    case "anthropic":
      return "Anthropic";
    case "xai":
      return "Grok";
    case "minimax":
      return "MiniMax";
    case "openrouter":
      return "OpenRouter";
    case "opencode_go":
      return "OpenCode Go";
    case "opencode":
      return "OpenCode Console";
    case "zai":
      return "Z.AI";
    case "exo":
      return "Exo";
    case "ollama":
      return "Ollama";
    case "lm_studio":
      return "LM Studio";
    case "llama_cpp":
      return "llama.cpp";
    case "vllm":
      return "vLLM";
    case "openai_compatible":
      return "Local";
    default:
      return "Agent";
  }
}

export function sessionStateLabel(
  agentState: string | null | undefined,
): string | null {
  switch (agentState) {
    case "streaming":
    case "thinking":
    case "tool_executing":
      return "Working";
    case "awaiting_input":
      return "Needs input";
    case "error":
    case "failed":
      return "Error";
    case "idle":
      return "Ready";
    default:
      return null;
  }
}

export function formatThreadMetric(value: number): string {
  if (value < 1_000) return String(value);
  const compact = value < 10_000 ? (value / 1_000).toFixed(1) : Math.round(value / 1_000).toString();
  return `${compact.replace(/\.0$/, "")}k`;
}

function isDelegatedChildSession(session: SessionResponse): boolean {
  return Boolean(session.parent_session_id) && /^Agent:\s/i.test(session.title ?? "");
}

function matchesSessionMode(
  session: SessionResponse,
  type: SessionType,
): boolean {
  if (isDelegatedChildSession(session)) {
    return false;
  }
  if (type === "code") {
    return session.session_type !== "hive";
  }
  return session.session_type === type;
}

export function chronologicalSessions(
  sessions: SessionResponse[],
  type: SessionType,
): SessionResponse[] {
  return sessions
    .filter(
      (session) => matchesSessionMode(session, type) && !session.archived_at,
    )
    .slice()
    .sort(compareThreadOrder);
}

function priorityBucket(agentState: string | null | undefined): number {
  switch (agentState) {
    case "awaiting_input":
      return 0;
    case "streaming":
    case "thinking":
    case "tool_executing":
      return 1;
    case "error":
    case "failed":
      return 2;
    default:
      return 3;
  }
}

/**
 * OpenCode-Android Inbox Sidebar ordering: sessions awaiting user input lead,
 * followed by actively working streams, errors, pinned threads, then newest.
 */
export function prioritySessions(
  sessions: SessionResponse[],
  type: SessionType,
): SessionResponse[] {
  return sessions
    .filter(
      (session) => matchesSessionMode(session, type) && !session.archived_at,
    )
    .slice()
    .sort((left, right) => {
      const leftBucket = priorityBucket(left.agent_state);
      const rightBucket = priorityBucket(right.agent_state);
      if (leftBucket !== rightBucket) {
        return leftBucket - rightBucket;
      }
      return compareThreadOrder(left, right);
    });
}

function localDayKey(date: Date): string {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function chronologicalDayLabel(date: Date, now: Date): string {
  const key = localDayKey(date);
  if (key === localDayKey(now)) return "Today";

  const yesterday = new Date(
    now.getFullYear(),
    now.getMonth(),
    now.getDate() - 1,
  );
  if (key === localDayKey(yesterday)) return "Yesterday";

  return new Intl.DateTimeFormat("en-US", {
    weekday: "long",
    month: "short",
    day: "numeric",
    ...(date.getFullYear() === now.getFullYear()
      ? {}
      : { year: "numeric" as const }),
  }).format(date);
}

export function chronologicalThreadDayGroups(
  sessions: SessionResponse[],
  type: SessionType,
  now = new Date(),
): ChronologicalThreadDayGroup[] {
  const groups = new Map<string, ChronologicalThreadDayGroup>();

  for (const session of chronologicalSessions(sessions, type)) {
    const date = new Date(updatedAt(session));
    const key = localDayKey(date);
    const existing = groups.get(key);
    if (existing) {
      existing.sessions.push(session);
      continue;
    }

    groups.set(key, {
      key,
      label: chronologicalDayLabel(date, now),
      sessions: [session],
      dayStart: new Date(
        date.getFullYear(),
        date.getMonth(),
        date.getDate(),
      ).getTime(),
    });
  }

  return Array.from(groups.values()).sort(
    (left, right) => right.dayStart - left.dayStart,
  );
}

export function archivedSessions(
  sessions: SessionResponse[],
  type: SessionType,
): SessionResponse[] {
  return sessions
    .filter(
      (session) => matchesSessionMode(session, type) && Boolean(session.archived_at),
    )
    .slice()
    .sort((left, right) => {
      const leftArchived = new Date(left.archived_at ?? 0).getTime();
      const rightArchived = new Date(right.archived_at ?? 0).getTime();
      return rightArchived - leftArchived;
    });
}

export function codeProjectThreadGroups(
  sessions: SessionResponse[],
): CodeProjectThreadGroup[] {
  const grouped = new Map<string, SessionResponse[]>();

  for (const session of sessions) {
    if (!matchesSessionMode(session, "code") || session.archived_at) {
      continue;
    }
    const directory = sessionProjectDirectory(session);
    const existing = grouped.get(directory) ?? [];
    existing.push(session);
    grouped.set(directory, existing);
  }

  return Array.from(grouped.entries())
    .map(([directory, projectSessions]) => {
      const sorted = projectSessions
        .slice()
        .sort(compareThreadOrder);
      return {
        directory,
        sessions: sorted,
        updatedAt: sorted[0] ? updatedAt(sorted[0]) : 0,
        pinnedAt: Math.max(0, ...projectSessions.map(pinnedAt)),
      };
    })
    .sort((left, right) => {
      if (left.pinnedAt !== right.pinnedAt) {
        if (left.pinnedAt === 0) return 1;
        if (right.pinnedAt === 0) return -1;
        return right.pinnedAt - left.pinnedAt;
      }
      return right.updatedAt - left.updatedAt;
    });
}

export type SessionListOverride =
  | { type: "remove" }
  | { type: "archive"; archived_at: string | null };

/**
 * Apply drawer-local delete/archive patches so the visible list can change
 * in the same render as the swipe action, even if the parent store is late.
 */
export function applySessionListOverrides<T extends { id: string; archived_at?: string | null }>(
  sessions: T[],
  overrides: Record<string, SessionListOverride>,
  extras: T[] = [],
): T[] {
  const seen = new Set(sessions.map((session) => session.id));
  const merged = [
    ...sessions,
    ...extras.filter((session) => !seen.has(session.id)),
  ];
  return merged.flatMap((session) => {
    const override = overrides[session.id];
    if (!override) {
      return [session];
    }
    if (override.type === "remove") {
      return [];
    }
    return [{ ...session, archived_at: override.archived_at }];
  });
}

export function codeDirectoryToAutoExpand(
  sessions: SessionResponse[],
  activeSessionId: string | null,
  lastAutoExpandedSessionId: string | null,
): string | null {
  if (!activeSessionId || activeSessionId === lastAutoExpandedSessionId) {
    return null;
  }

  const active = sessions.find(
    (session) =>
      session.id === activeSessionId && matchesSessionMode(session, "code"),
  );
  if (!active) {
    return null;
  }

  const directory = sessionProjectDirectory(active);
  return directory === "Neutral" ? null : directory;
}
