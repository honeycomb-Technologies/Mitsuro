import { isHiddenToolCall, presentTool } from "../components/chat/toolPresentation.ts";
import { assistantVisualSegments } from "../components/chat/assistantRenderPlan.ts";
import { buildSessionAgentsDockModel } from "../components/chat/sessionAgentsDockModel.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals<T>(actual: T, expected: T, message: string) {
  if (!Object.is(actual, expected)) {
    throw new Error(`${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`);
  }
}

Deno.test("agent presentation prefers parent name and exact capabilities", () => {
  const presentation = presentTool({
    id: "tool-1",
    name: "agent",
    arguments: {
      name: "focused validator",
      instructions: "Run the focused checks",
      capabilities: ["execute"],
    },
    status: "running",
  });

  assertEquals(presentation.family, "delegated", "new Agent API must use delegated UI");
  assertEquals(presentation.label, "focused validator", "parent name must be visible");
  assertEquals(presentation.summary, "Run the focused checks", "instructions must be visible");
  assertEquals(presentation.meta, "execute", "execute-only must remain distinct");
});

Deno.test("agent presentation retains legacy agent_type fallback", () => {
  const presentation = presentTool({
    id: "tool-legacy",
    name: "agent",
    arguments: { agent_type: "verify", prompt: "check" },
    status: "running",
  });

  assertEquals(presentation.label, "verify", "legacy label must remain compatible");
});

Deno.test("delegated presentation preserves degraded and cancelled stage labels", () => {
  const degraded = presentTool({
    id: "tool-degraded",
    name: "agent",
    arguments: { capabilities: ["write"] },
    status: "partial",
    delegated: {
      kind: "build",
      stage: "degraded",
      outcome: "partial",
      agents: [],
      filesExamined: [],
      errors: [],
    },
  });
  const cancelled = presentTool({
    id: "tool-cancelled",
    name: "agent",
    arguments: { capabilities: ["execute"] },
    status: "error",
    delegated: {
      kind: "verify",
      stage: "cancelled",
      outcome: "cancelled",
      agents: [],
      filesExamined: [],
      errors: [],
    },
  });

  assertEquals(
    degraded.meta?.includes("degraded"),
    true,
    "degraded terminal state must not collapse to generic partial/success copy",
  );
  assertEquals(
    cancelled.meta?.includes("cancelled"),
    true,
    "cancelled terminal state must not collapse to failed copy",
  );
});

Deno.test("spawn_agent presentation formats mode, model, worktree, and task summary", () => {
  const presentation = presentTool({
    id: "tool-spawn-1",
    name: "spawn_agent",
    arguments: {
      task: "Inspect auth refresh path",
      mode: "write",
      model: "fast",
      worktree: true,
    },
    status: "running",
  });

  assertEquals(presentation.family, "delegated", "spawn_agent must classify as delegated");
  assertEquals(presentation.label, "write agent", "mode-derived agent label must be visible");
  assertEquals(presentation.summary, "Inspect auth refresh path", "task must drive summary");
  assertEquals(presentation.meta?.includes("write"), true, "meta must include mode");
  assertEquals(presentation.meta?.includes("fast"), true, "meta must include model override");
  assertEquals(presentation.meta?.includes("worktree"), true, "meta must include worktree flag");
});

Deno.test("web_search, web_fetch, and tool_search classify into clean exploration surfaces", () => {
  const webSearch = presentTool({
    id: "ws-1",
    name: "web_search",
    arguments: { query: "rust axum sse" },
    status: "success",
  });
  const webFetch = presentTool({
    id: "wf-1",
    name: "web_fetch",
    arguments: { url: "https://docs.rs/axum" },
    status: "success",
  });
  const toolSearch = presentTool({
    id: "ts-1",
    name: "tool_search",
    arguments: { query: "git" },
    status: "success",
  });

  assertEquals(webSearch.family, "search", "web_search must use search family");
  assertEquals(webSearch.label, "web search", "web_search label should be readable");
  assertEquals(webSearch.summary, "rust axum sse", "web_search should show query");
  assertEquals(webFetch.family, "explore", "web_fetch must use explore family");
  assertEquals(webFetch.label, "web fetch", "web_fetch label should be readable");
  assertEquals(webFetch.summary, "https://docs.rs/axum", "web_fetch should show url");
  assertEquals(toolSearch.family, "search", "tool_search must use search family");
  assertEquals(toolSearch.label, "tool search", "tool_search label should be readable");
});

Deno.test("tool_search formats action/tool cleanly without leaking raw JSON and hides internal workspace plumbing", () => {
  const describeInternal = {
    id: "ts-int-1",
    name: "tool_search",
    arguments: { action: "describe", tool: "set_workspace_context" },
    output: '{"data":{"allowed_in_plan_mode":true}}',
    status: "success" as const,
  };
  assertEquals(
    isHiddenToolCall(describeInternal),
    true,
    "internal set_workspace_context tool_search should be hidden from transcript",
  );

  const describeReal = presentTool({
    id: "ts-real-1",
    name: "tool_search",
    arguments: { action: "describe", tool: "git_diff" },
    output: '{"data":{"description":"Show diff"}}',
    status: "success",
  });
  assertEquals(
    describeReal.summary,
    "describe git_diff",
    "tool_search describe must show action and tool name instead of raw JSON",
  );
});

Deno.test("assistantVisualSegments condenses mixed tool steps and hides internal tool_search", () => {
  const segments = assistantVisualSegments(
    {
      id: "asst-1",
      role: "assistant",
      content: "Done building.",
      toolCalls: [
        {
          id: "t1",
          name: "tool_search",
          arguments: { action: "execute", tool: "set_workspace_context" },
          status: "success",
        },
        {
          id: "t2",
          name: "spawn_agent",
          arguments: { task: "Create art.js", mode: "write", background: true },
          status: "running",
        },
        {
          id: "t3",
          name: "write",
          arguments: { file_path: "/work/lantern-leap/game.js" },
          status: "success",
        },
        {
          id: "t4",
          name: "bash",
          arguments: { command: "node --check game.js" },
          status: "success",
        },
      ],
      renderParts: [
        { type: "tool", id: "tool-t1", toolCallId: "t1" },
        { type: "tool", id: "tool-t2", toolCallId: "t2" },
        { type: "tool", id: "tool-t3", toolCallId: "t3" },
        { type: "tool", id: "tool-t4", toolCallId: "t4" },
        { type: "text", id: "text-0", content: "Done building." },
      ],
    },
    true,
    false,
  );

  assertEquals(segments.length, 2, "all 3 visible tools should condense into 1 work_phase + 1 text segment");
  assertEquals(segments[0]?.type, "work_phase", "first segment should be condensed work_phase accordion");
  if (segments[0]?.type === "work_phase") {
    assertEquals(segments[0].steps.length, 3, "internal tool_search should be filtered out");
  }
});

Deno.test("buildSessionAgentsDockModel merges live children with counter and running-first ordering", () => {
  const dock = buildSessionAgentsDockModel(
    [
      {
        child_session_id: "child-done",
        parent_session_id: "parent-1",
        title: "Build index.html",
        task: "Build index.html",
        mode: "write",
        model: "inherit",
        background: true,
        worktree: false,
        status: "completed",
        current_tool: null,
        tool_calls: 9,
        tokens_used: 21188,
        started_at_ms: 1000,
        finished_at_ms: 2000,
        stop_reason: "completed",
        summary: "Updated index.html",
        updated_at: "2026-11-29T08:06:44Z",
      },
      {
        child_session_id: "child-live",
        parent_session_id: "parent-1",
        title: "Create art.js",
        task: "Create art.js",
        mode: "write",
        model: "inherit",
        background: true,
        worktree: false,
        status: "running",
        current_tool: "write",
        tool_calls: 5,
        tokens_used: 15595,
        started_at_ms: 1100,
        finished_at_ms: null,
        stop_reason: null,
        summary: null,
        updated_at: "2026-11-29T08:07:25Z",
      },
    ],
    [],
  );

  assertEquals(dock?.totalCount, 2, "both children should be tracked");
  assertEquals(dock?.runningCount, 1, "1 child should be running");
  assertEquals(dock?.completedCount, 1, "1 child should be completed");
  assertEquals(dock?.totalToolCalls, 14, "tool count should aggregate across children");
  assertEquals(dock?.agents[0]?.childSessionId, "child-live", "running agent should sort first");
  assertEquals(dock?.headline, "1 agent running", "headline should show active count");
  assertEquals(dock?.counterLabel, "1/2 · 14 tools", "counter should show active ratio + tools");
});
