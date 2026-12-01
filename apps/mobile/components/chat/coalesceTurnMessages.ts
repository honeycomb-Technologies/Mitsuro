import type { ChatMessage, ChatRenderPart, ToolCall } from "@mitsuro/api";
import { isHiddenToolCall } from "./toolPresentation";

const INTERNAL_TOOL_NAMES = new Set([
  "enter_plan_mode",
  "set_work_mode",
  "set_workspace_context",
  "task_start",
  "task_complete",
  "add_subtask",
  "set_dependency",
]);

function isInternalOrHiddenTool(toolCall: ToolCall): boolean {
  return (
    INTERNAL_TOOL_NAMES.has(toolCall.name) ||
    toolCall.name.trim().toLowerCase() === "spawn_agent" ||
    isHiddenToolCall(toolCall)
  );
}

function isStandaloneInteractiveTool(toolCall: ToolCall): boolean {
  const lower = toolCall.name.toLowerCase();
  if (
    toolCall.status === "awaiting_approval" ||
    toolCall.name === "AskUserQuestion" ||
    toolCall.name === "PlanConfirm" ||
    lower === "report"
  ) {
    return true;
  }
  return ["agent", "explore", "plan", "verify", "build"].includes(lower);
}

function explicitRenderParts(message: ChatMessage): ChatRenderPart[] {
  if (message.renderParts && message.renderParts.length > 0) {
    return message.renderParts;
  }
  const parts: ChatRenderPart[] = [];
  if (message.thinking) {
    parts.push({
      type: "thinking",
      id: "legacy-thinking",
      content: message.thinking,
    });
  }
  for (const tc of message.toolCalls ?? []) {
    parts.push({
      type: "tool",
      id: `legacy-tool-${tc.id}`,
      toolCallId: tc.id,
    });
  }
  if ((message.attachments?.length ?? 0) > 0) {
    parts.push({ type: "attachments", id: "legacy-attachments" });
  }
  if (message.content.length > 0) {
    parts.push({
      type: "text",
      id: "legacy-text",
      content: message.content,
    });
  }
  return parts;
}

type ClassifiedPart =
  | { kind: "work"; part: ChatRenderPart; toolCall?: ToolCall }
  | { kind: "standalone"; part: ChatRenderPart; toolCall?: ToolCall };

function classifyAssistantParts(message: ChatMessage): ClassifiedPart[] {
  const toolById = new Map(
    (message.toolCalls ?? []).map((tc) => [tc.id, tc]),
  );
  const parts = explicitRenderParts(message);
  const classified: ClassifiedPart[] = [];

  for (const part of parts) {
    switch (part.type) {
      case "thinking": {
        if (!part.content) break;
        classified.push({ kind: "work", part });
        break;
      }
      case "tool": {
        const tc = toolById.get(part.toolCallId);
        if (!tc || isInternalOrHiddenTool(tc)) break;
        if (isStandaloneInteractiveTool(tc)) {
          classified.push({ kind: "standalone", part, toolCall: tc });
        } else {
          classified.push({ kind: "work", part, toolCall: tc });
        }
        break;
      }
      case "attachments": {
        if ((message.attachments?.length ?? 0) === 0) break;
        classified.push({ kind: "standalone", part });
        break;
      }
      case "text": {
        if (part.content.trim().length === 0 && !part.citations?.length) break;
        classified.push({ kind: "standalone", part });
        break;
      }
    }
  }
  return classified;
}

function messageHasWorkParts(message: ChatMessage): boolean {
  if (message.role !== "assistant") return false;
  if (message.thinking) return true;
  if ((message.toolCalls?.length ?? 0) > 0) return true;
  return Boolean(
    message.renderParts?.some(
      (part) => part.type === "thinking" || part.type === "tool",
    ),
  );
}

interface PendingWorkBuffer {
  firstMessageId: string;
  parts: ChatRenderPart[];
  toolCalls: ToolCall[];
  toolCallIds: Set<string>;
  thinkingChunks: string[];
  kind?: ChatMessage["kind"];
  sourceCount: number;
  singleOriginal?: ChatMessage;
}

function createWorkBuffer(firstMessageId: string, kind?: ChatMessage["kind"]): PendingWorkBuffer {
  return {
    firstMessageId,
    parts: [],
    toolCalls: [],
    toolCallIds: new Set(),
    thinkingChunks: [],
    kind,
    sourceCount: 0,
  };
}

function appendWorkPart(
  buffer: PendingWorkBuffer,
  sourceMessageId: string,
  entry: ClassifiedPart,
  sourceKind?: ChatMessage["kind"],
): void {
  const uniquePartId = `${sourceMessageId}:${entry.part.id}`;
  if (entry.part.type === "thinking") {
    buffer.thinkingChunks.push(entry.part.content);
    buffer.parts.push({
      ...entry.part,
      id: uniquePartId,
    });
  } else if (entry.part.type === "tool" && entry.toolCall) {
    if (buffer.toolCallIds.has(entry.toolCall.id)) {
      // Never push a duplicate renderPart for the same toolCall.id across
      // persisted + live_partial snapshots; merge richer status/output in place.
      const existingIdx = buffer.toolCalls.findIndex(
        (tc) => tc.id === entry.toolCall!.id,
      );
      if (existingIdx >= 0) {
        const existing = buffer.toolCalls[existingIdx]!;
        const incoming = entry.toolCall;
        const incomingMoreSettled =
          (existing.status === "pending" || existing.status === "running") &&
          incoming.status !== "pending";
        if (incomingMoreSettled || (!existing.output && incoming.output)) {
          buffer.toolCalls[existingIdx] = {
            ...existing,
            ...incoming,
            arguments: incoming.arguments ?? existing.arguments,
            output: incoming.output ?? existing.output,
          };
        }
      }
      if (sourceKind) {
        buffer.kind = sourceKind;
      }
      return;
    }
    buffer.toolCallIds.add(entry.toolCall.id);
    buffer.toolCalls.push(entry.toolCall);
    buffer.parts.push({
      ...entry.part,
      id: uniquePartId,
    });
  }
  if (sourceKind) {
    buffer.kind = sourceKind;
  }
}

function finalizeWorkBuffer(buffer: PendingWorkBuffer): ChatMessage {
  if (buffer.sourceCount === 1 && buffer.singleOriginal) {
    return buffer.singleOriginal;
  }
  return {
    id: buffer.firstMessageId,
    role: "assistant",
    content: "",
    ...(buffer.thinkingChunks.length > 0
      ? { thinking: buffer.thinkingChunks.join("\n\n") }
      : {}),
    ...(buffer.toolCalls.length > 0 ? { toolCalls: buffer.toolCalls } : {}),
    renderParts: buffer.parts,
    ...(buffer.kind ? { kind: buffer.kind } : {}),
  };
}

function buildStandaloneSliceMessage(
  source: ChatMessage,
  sliceIndex: number,
  entries: ClassifiedPart[],
): ChatMessage {
  const renderParts: ChatRenderPart[] = [];
  const toolCalls: ToolCall[] = [];
  const textChunks: string[] = [];
  let hasAttachments = false;

  for (const entry of entries) {
    renderParts.push(entry.part);
    if (entry.part.type === "text") {
      textChunks.push(entry.part.content);
    } else if (entry.part.type === "tool" && entry.toolCall) {
      toolCalls.push(entry.toolCall);
    } else if (entry.part.type === "attachments") {
      hasAttachments = true;
    }
  }

  return {
    id: sliceIndex === 0 ? source.id : `${source.id}:prose:${sliceIndex}`,
    role: "assistant",
    content: textChunks.join("\n\n"),
    ...(toolCalls.length > 0 ? { toolCalls } : {}),
    ...(hasAttachments && source.attachments
      ? { attachments: source.attachments }
      : {}),
    renderParts,
    ...(source.kind ? { kind: source.kind } : {}),
  };
}

/**
 * Coalesce consecutive assistant work stretches (thinking + non-interactive
 * tool calls) across SQLite-persisted multi-step assistant messages into a
 * single presentation message per work stretch.
 *
 * Performance & hotpath invariants:
 * - Pure-prose turns (no toolCalls/thinking) return `turnMessages` untouched
 *   with exact reference identity (zero allocation).
 * - Live streaming tail messages that already contain prose text never mutate
 *   or merge back into finalized prefix cells, keeping `livePrefixRows` frozen
 *   on every token delta.
 */
export function coalesceAssistantTurnMessages(
  turnMessages: ChatMessage[],
): ChatMessage[] {
  if (turnMessages.length < 2) return turnMessages;

  // Fast exit when the turn has fewer than 2 assistant messages or no work at all.
  let assistantWithWorkCount = 0;
  for (const msg of turnMessages) {
    if (messageHasWorkParts(msg)) {
      assistantWithWorkCount += 1;
    }
  }
  if (assistantWithWorkCount === 0) return turnMessages;

  // Pre-classify only assistant messages that participate in work stretches.
  const classifiedByIndex = new Map<number, ClassifiedPart[]>();
  const getClassified = (index: number): ClassifiedPart[] => {
    let existing = classifiedByIndex.get(index);
    if (!existing) {
      existing = classifyAssistantParts(turnMessages[index]!);
      classifiedByIndex.set(index, existing);
    }
    return existing;
  };

  const isHiddenOnlyAssistant = (index: number): boolean => {
    const m = turnMessages[index]!;
    return (
      m.role === "assistant" &&
      getClassified(index).length === 0 &&
      (m.toolCalls?.length ?? 0) > 0 &&
      !m.content.trim()
    );
  };

  const nextVisibleAssistantIndex = (afterIndex: number): number => {
    for (let j = afterIndex + 1; j < turnMessages.length; j += 1) {
      if (isHiddenOnlyAssistant(j)) continue;
      return turnMessages[j]!.role === "assistant" ? j : -1;
    }
    return -1;
  };

  // Check if ANY adjacent assistant work pair (or hidden-only message to prune)
  // exists; if not, preserve exact input references.
  let hasAdjacentWorkMerge = false;
  for (let i = 0; i < turnMessages.length; i += 1) {
    if (isHiddenOnlyAssistant(i)) {
      hasAdjacentWorkMerge = true;
      break;
    }
    const curr = turnMessages[i]!;
    if (curr.role !== "assistant") continue;
    const nextIdx = nextVisibleAssistantIndex(i);
    if (nextIdx < 0) continue;
    const currParts = getClassified(i);
    const nextParts = getClassified(nextIdx);
    if (currParts.length === 0 || nextParts.length === 0) continue;
    const currEndsWork = currParts[currParts.length - 1]!.kind === "work";
    const nextStartsWork = nextParts[0]!.kind === "work";
    if (currEndsWork && nextStartsWork) {
      hasAdjacentWorkMerge = true;
      break;
    }
  }
  if (!hasAdjacentWorkMerge) return turnMessages;

  const result: ChatMessage[] = [];
  let workBuffer: PendingWorkBuffer | null = null;

  const flushWork = () => {
    if (!workBuffer) return;
    if (workBuffer.parts.length > 0) {
      result.push(finalizeWorkBuffer(workBuffer));
    }
    workBuffer = null;
  };

  for (let i = 0; i < turnMessages.length; i += 1) {
    const msg = turnMessages[i]!;
    if (msg.role !== "assistant") {
      flushWork();
      result.push(msg);
      continue;
    }

    const classified = getClassified(i);
    if (classified.length === 0) {
      // Hidden-only tool message (e.g., lone internal `set_workspace_context`):
      // drop cleanly instead of breaking an ongoing work phase!
      if ((msg.toolCalls?.length ?? 0) > 0 && !msg.content.trim()) {
        continue;
      }
      flushWork();
      result.push(msg);
      continue;
    }

    const hasStandalone = classified.some((c) => c.kind === "standalone");
    const hasWork = classified.some((c) => c.kind === "work");

    // Pure prose / interactive message: preserve exact object reference.
    if (!hasWork) {
      flushWork();
      result.push(msg);
      continue;
    }

    // Never peel a live streaming/partial message that already has prose back
    // into an earlier finalized work buffer (protects FlatList prefix identity).
    const isLiveStreamingText =
      (msg.kind === "streaming" || msg.kind === "live_partial") &&
      hasStandalone;
    if (isLiveStreamingText) {
      flushWork();
      result.push(msg);
      continue;
    }

    // Pure work-only assistant message: fold directly into the work buffer.
    if (!hasStandalone) {
      if (!workBuffer) {
        workBuffer = createWorkBuffer(msg.id, msg.kind);
        workBuffer.singleOriginal = msg;
      } else {
        workBuffer.singleOriginal = undefined;
      }
      workBuffer.sourceCount += 1;
      for (const entry of classified) {
        appendWorkPart(workBuffer, msg.id, entry, msg.kind);
      }
      continue;
    }

    // Mixed assistant message (contains BOTH prose/interactive and work):
    // Check if it connects to a pending work buffer before it OR another
    // work-starting assistant message after it (skipping hidden-only plumbing).
    const nextIdx = nextVisibleAssistantIndex(i);
    const nextMsg = nextIdx >= 0 ? turnMessages[nextIdx] : undefined;
    const nextStartsWithWork = Boolean(
      nextMsg &&
        !(
          (nextMsg.kind === "streaming" || nextMsg.kind === "live_partial") &&
          getClassified(nextIdx).some((c) => c.kind === "standalone")
        ) &&
        getClassified(nextIdx)[0]?.kind === "work",
    );
    const connectsBefore =
      workBuffer !== null && classified[0]?.kind === "work";
    const connectsAfter =
      nextStartsWithWork &&
      classified[classified.length - 1]?.kind === "work";

    if (!connectsBefore && !connectsAfter) {
      flushWork();
      result.push(msg);
      continue;
    }

    // Split into contiguous standalone vs work runs so work boundaries merge
    // seamlessly across adjacent messages while prose stands cleanly alone.
    let sliceIndex = 0;
    let usedBaseId = false;
    let standaloneRun: ClassifiedPart[] = [];
    const flushStandaloneRun = () => {
      if (standaloneRun.length === 0) return;
      flushWork();
      result.push(
        buildStandaloneSliceMessage(
          msg,
          usedBaseId ? sliceIndex + 1 : sliceIndex,
          standaloneRun,
        ),
      );
      usedBaseId = true;
      sliceIndex += 1;
      standaloneRun = [];
    };

    for (const entry of classified) {
      if (entry.kind === "standalone") {
        flushWork();
        standaloneRun.push(entry);
      } else {
        flushStandaloneRun();
        if (!workBuffer) {
          const workId = usedBaseId ? `${msg.id}:work:${sliceIndex}` : msg.id;
          usedBaseId = true;
          workBuffer = createWorkBuffer(workId, msg.kind);
        }
        workBuffer.singleOriginal = undefined;
        workBuffer.sourceCount += 1;
        appendWorkPart(workBuffer, msg.id, entry, msg.kind);
      }
    }
    flushStandaloneRun();
  }

  flushWork();
  return result;
}
