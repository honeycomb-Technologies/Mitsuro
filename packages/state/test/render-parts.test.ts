/**
 * Deno tests for render-part text join parity (live stream vs stored reload).
 *
 * Run: deno test packages/state/test/render-parts.test.ts
 */

import { processStoredMessages } from "../src/session/messages.ts";
import { getMessageText } from "../src/session/messageText.ts";
import { MAX_MESSAGE_CONTENT_LENGTH } from "../src/session/constants.ts";
import { createStreamCallbacks } from "../src/session/streaming.ts";
import { createStreamingAssistantMessage } from "../src/session/transient.ts";
import type { AssistantMessageRef, SessionStoreState } from "../src/session/types.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals(actual: unknown, expected: unknown, message: string) {
  if (actual !== expected) {
    throw new Error(
      `${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`,
    );
  }
}

/** Must match streaming.ts and messages.ts joinAdjacentText policy. */
function joinAdjacentText(existing: string, next: string): string {
  if (!existing) return next;
  if (!next) return existing;
  return existing + next;
}

Deno.test("live and stored text joins use raw concatenation", () => {
  // Stream deltas: "Hel" + "lo" + " world"
  const live = ["Hel", "lo", " world"].reduce(
    (acc, chunk) => joinAdjacentText(acc, chunk),
    "",
  );
  // Stored consecutive text blocks for the same continuous prose
  const stored = ["Hello", " world"].reduce(
    (acc, chunk) => joinAdjacentText(acc, chunk),
    "",
  );
  assertEquals(live, "Hello world", "live stream should concat");
  assertEquals(stored, "Hello world", "stored blocks should match live");
  assertEquals(live, stored, "parity between live and stored join");
});

Deno.test("joinAdjacentText does not invent separators", () => {
  assertEquals(joinAdjacentText("code", "base"), "codebase", "no glue space");
  assertEquals(joinAdjacentText("a\n", "b"), "a\nb", "preserve existing newline");
  assertEquals(joinAdjacentText("", "only"), "only", "empty existing");
  assertEquals(joinAdjacentText("only", ""), "only", "empty next");
});

Deno.test("canonical reload and plain text preserve ordered prose and exact separators", () => {
  const [message] = processStoredMessages([{
    role: "assistant",
    content: [
      { type: "thinking", thinking: "Private reasoning is separate" },
      { type: "text", text: "Hello " },
      { type: "text", text: "world.\n" },
      { type: "tool_use", id: "read-1", name: "Read", input: { path: "a.ts" } },
      { type: "text", text: "The answer is complete." },
    ],
  }]);
  assertEquals(message.content, "Hello world.\nThe answer is complete.", "reload must not invent newlines");
  assertEquals(getMessageText(message), message.content, "ordered copy and convenience text agree below the bound");
  assertEquals(getMessageText({ content: "legacy prose" }), "legacy prose", "old messages without parts retain copy support");
});

Deno.test("canonical reload bounds only the convenience text and keeps the complete answer", () => {
  const answer = "a".repeat(MAX_MESSAGE_CONTENT_LENGTH) + "COMPLETE_TAIL";
  const [message] = processStoredMessages([{
    role: "assistant",
    content: [{ type: "text", text: answer }],
  }]);
  assertEquals(message.content.length, MAX_MESSAGE_CONTENT_LENGTH, "one oversized block must respect the convenience bound");
  assertEquals(getMessageText(message), answer, "the semantic answer must remain complete");
});

Deno.test("stored history preserves redacted_thinking and skips standalone tool role rows", () => {
  const messages = processStoredMessages([
    { role: "user", content: "Inspect tests" },
    {
      role: "assistant",
      content: [
        { type: "redacted_thinking", data: "opaque" },
        { type: "tool_use", id: "call-1", name: "bash", input: { command: "echo hi" } },
      ],
    },
    {
      role: "tool",
      content: [
        {
          type: "tool_result",
          tool_use_id: "call-1",
          output: JSON.stringify({ ok: true, data: { exit_code: 0, output: "hi\n" } }),
          is_error: false,
        },
      ],
    },
  ]);

  assertEquals(messages.length, 2, "tool role row must not create a phantom message");
  assertEquals(
    messages[1]?.thinking,
    "[Extended reasoning redacted by provider]",
    "redacted_thinking block must remain visible",
  );
  assertEquals(messages[1]?.toolCalls?.[0]?.output, "hi\n", "tool_result from tool role row must attach");
  assertEquals(messages[1]?.toolCalls?.[0]?.status, "success", "tool_result must mark tool complete");
});

Deno.test("live stream callbacks bind X-Session-Id early and handle tool_executing, thinking_complete, server tools, and background spawn_agent", () => {
  const ref: AssistantMessageRef = { current: createStreamingAssistantMessage() };
  let state: SessionStoreState = {
    sessionId: null,
    sessionType: "code",
    title: "",
    mode: "build",
    permissionMode: "autonomous",
    messages: [ref.current],
    queuedMessages: [],
    queuedRecoveryBlocked: false,
    isLoading: true,
    isStreaming: true,
    isThinking: false,
    thinkingContent: "",
    thinkingEnabled: true,
    thinkingLevel: "medium",
    fastModeEnabled: false,
    tokenCount: 0,
    tokenUsage: null,
    lastEventSequence: null,
    delegationEventCursor: null,
    error: null,
    model: null,
    modelKey: null,
    modelProvider: null,
    modelInfo: null,
  } as unknown as SessionStoreState;
  const set = (
    partial:
      | Partial<SessionStoreState>
      | ((current: SessionStoreState) => Partial<SessionStoreState>),
  ) => {
    const patch = typeof partial === "function" ? partial(state) : partial;
    state = { ...state, ...patch };
  };
  let boundSessionId: string | null = null;
  let loadSessionsCount = 0;

  const callbacks = createStreamCallbacks(ref, set, () => state, {
    planStore: { getState: () => ({ setItems: () => {}, setVisible: () => {}, noteWorkflowRevision: () => {} }) } as never,
    sessionsStore: { getState: () => ({ loadSessions: () => { loadSessionsCount += 1; } }) } as never,
    persistSessionMode: async () => {},
    onSessionOwnershipChange: (sid) => {
      boundSessionId = sid;
    },
  });

  callbacks.onSessionId?.("hdr-new-1");
  assertEquals(state.sessionId, "hdr-new-1", "X-Session-Id must bind sessionId immediately");
  assertEquals(boundSessionId, "hdr-new-1", "ownership callback must observe header session id");
  assertEquals(loadSessionsCount, 1, "sessions list refresh should trigger once");

  callbacks.onThinkingComplete?.("Planned the check", "sig-abc");
  assertEquals(ref.current.thinking, "Planned the check", "thinking_complete should seed reasoning when deltas were absent");
  assertEquals(state.isThinking, false, "thinking_complete should clear active thinking flag");

  callbacks.onToolCallStart("bash-1", "bash");
  callbacks.onToolCallPreparing?.("bash-1", "bash", 2048);
  callbacks.onToolExecuting?.("bash-1", "bash");
  assertEquals(ref.current.toolCalls?.[0]?.description, undefined, "tool_executing must clear preparing description");
  assertEquals(ref.current.toolCalls?.[0]?.status, "running", "tool_executing must mark tool running");

  callbacks.onServerToolStart?.("ws-1", "web_search");
  callbacks.onWebSearchResults?.("ws-1", [{ title: "Axum", url: "https://docs.rs/axum" }]);
  callbacks.onServerToolComplete?.("ws-1", "web_search");
  const webSearchCall = ref.current.toolCalls?.find((call) => call.id === "ws-1");
  assertEquals(webSearchCall?.status, "success", "server web_search must complete cleanly");
  assertEquals(webSearchCall?.output, "Axum — https://docs.rs/axum", "web search results should format cleanly");

  callbacks.onToolCallStart("spawn-1", "spawn_agent");
  callbacks.onToolCallComplete("spawn-1", "spawn_agent", { task: "Verify tests", mode: "read", background: true });
  callbacks.onToolResult(
    "spawn-1",
    JSON.stringify({
      ok: true,
      data: { child_session_id: "child-99", status: "running", background: true, mode: "read" },
    }),
    false,
  );
  const bgCall = ref.current.toolCalls?.find((call) => call.id === "spawn-1");
  assertEquals(bgCall?.status, "running", "background spawn_agent tool_result must keep status running");
  assertEquals(bgCall?.delegatedRunId, "child-99", "child_session_id must bind delegatedRunId");

  callbacks.onAgentBackgroundCompleted?.("child-99", "read", true, "All tests verified.");
  const completedBgCall = ref.current.toolCalls?.find((call) => call.id === "spawn-1");
  assertEquals(completedBgCall?.status, "success", "agent_background_completed must mark tool success");
  assertEquals(completedBgCall?.delegated?.stage, "complete", "delegated stage must complete");
});
