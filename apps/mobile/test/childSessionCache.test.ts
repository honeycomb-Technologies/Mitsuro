import type {
  ChatMessage,
  PartialAssistantState,
  SessionChildAgentResponse,
} from "@mitsuro/api";
import {
  buildOptimisticChildMessages,
  getInitialChildSessionSnapshot,
  mergeLivePartialIntoChildMessages,
  rememberChildAgentMetadata,
  updateChildSessionCache,
} from "../components/chat/childSessionCache.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals<T>(actual: T, expected: T, message: string) {
  if (!Object.is(actual, expected)) {
    throw new Error(`${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`);
  }
}

Deno.test("buildOptimisticChildMessages renders task prompt and live activity before network hydration", () => {
  const runningMeta: SessionChildAgentResponse = {
    child_session_id: "child-opt-1",
    parent_session_id: "parent-1",
    title: "Create art.js",
    task: "Implement draw(c, s) in art.js",
    mode: "write",
    model: "inherit",
    background: true,
    worktree: false,
    status: "running",
    current_tool: "write",
    tool_calls: 3,
    tokens_used: 4200,
    started_at_ms: 1000,
    finished_at_ms: null,
    stop_reason: null,
    summary: null,
    recent_activity: ["read index.html", "write art.js"],
    updated_at: "2026-11-29T11:00:00Z",
  };

  const messages = buildOptimisticChildMessages(runningMeta);
  assertEquals(messages.length, 2, "running child should seed user prompt + live activity preview");
  assertEquals(messages[0]?.role, "user", "first optimistic message is the delegated prompt");
  assertEquals(messages[0]?.content, "Implement draw(c, s) in art.js", "prompt text preserved");
  assertEquals(messages[1]?.kind, "live_partial", "second optimistic message is marked live_partial");
  assertEquals(messages[1]?.content.includes("write"), true, "current tool shown in live seed");
  assertEquals(messages[1]?.content.includes("read index.html"), true, "recent activity included");
});

Deno.test("getInitialChildSessionSnapshot prefers full cache over optimistic metadata seed", () => {
  const childId = "child-cache-hit-1";
  rememberChildAgentMetadata([
    {
      child_session_id: childId,
      parent_session_id: "parent-1",
      title: "Build index.html",
      task: "Build index.html",
      mode: "write",
      model: "inherit",
      background: true,
      worktree: false,
      status: "completed",
      current_tool: null,
      tool_calls: 4,
      tokens_used: 9000,
      started_at_ms: 1000,
      finished_at_ms: 2000,
      stop_reason: "completed",
      summary: "Finished index.html",
      updated_at: "2026-11-29T11:00:00Z",
    },
  ]);

  const seed = getInitialChildSessionSnapshot(childId);
  assertEquals(seed?.isOptimisticSeed, true, "cold child should fall back to optimistic seed");
  assertEquals(seed?.messages.length, 2, "completed seed should include prompt and summary");

  const hydrated: ChatMessage[] = [
    { id: "m1", role: "user", content: "Build index.html" },
    { id: "m2", role: "assistant", content: "Updated index.html with responsive cabinet." },
  ];
  updateChildSessionCache(childId, "Build index.html", hydrated, false);

  const cached = getInitialChildSessionSnapshot(childId);
  assertEquals(cached?.isOptimisticSeed, false, "warm cache entry supersedes optimistic seed");
  assertEquals(cached?.messages.length, 2, "cached messages returned synchronously");
  assertEquals(cached?.messages[1]?.id, "m2", "exact cached message preserved");
});

Deno.test("mergeLivePartialIntoChildMessages overlays in-flight thinking, tools, and text", () => {
  const base: ChatMessage[] = [
    { id: "m1", role: "user", content: "Verify canvas bounds" },
  ];
  const partial: PartialAssistantState = {
    text: "Checking canvas geometry now.",
    thinking: "**Inspecting art.js**",
    tool_calls: [
      {
        id: "tc-live-1",
        name: "read",
        arguments: { value: { file_path: "art.js" } } as unknown as NonNullable<
          PartialAssistantState["tool_calls"]
        >[number]["arguments"],
      },
    ],
  };

  const merged = mergeLivePartialIntoChildMessages(base, partial, "child-live-9");
  assertEquals(merged.length, 2, "live partial appended onto base messages");
  const tail = merged[1];
  assertEquals(tail?.kind, "live_partial", "tail marked live_partial");
  assertEquals(tail?.thinking, "**Inspecting art.js**", "thinking preserved");
  assertEquals(tail?.toolCalls?.length, 1, "in-flight tool included");
  assertEquals(tail?.toolCalls?.[0]?.status, "running", "in-flight tool marked running");
  assertEquals(tail?.renderParts?.length, 3, "thinking + tool + text render parts built");
});
