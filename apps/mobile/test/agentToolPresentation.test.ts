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

  assertEquals(segments.length, 2, "visible tools should condense into 1 work_phase + 1 text segment");
  assertEquals(segments[0]?.type, "work_phase", "first segment should be condensed work_phase accordion");
  if (segments[0]?.type === "work_phase") {
    assertEquals(
      segments[0].steps.length,
      2,
      "internal tool_search and dock-owned spawn_agent should be filtered out of inline work phases",
    );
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
  assertEquals(dock?.headline, "1 subagent running", "headline should show active subagent count");
  assertEquals(dock?.counterLabel, "1/2 · 14 tools", "counter should show active ratio + tools");
});

Deno.test("buildSessionAgentsDockModel excludes main session, clears on new task, and archives prior-turn subagents", () => {
  const makeChild = (
    id: string,
    status: "running" | "completed" | "failed" | "cancelled",
    updatedAt: string,
    toolCalls = 4,
  ) => ({
    child_session_id: id,
    parent_session_id: "parent-main",
    title: `Task ${id}`,
    task: `Task ${id}`,
    mode: "write" as const,
    model: "inherit",
    background: true,
    worktree: false,
    status,
    current_tool: status === "running" ? "edit" : null,
    tool_calls: toolCalls,
    tokens_used: 1000,
    started_at_ms: 1000,
    finished_at_ms: status === "running" ? null : 2000,
    stop_reason: status === "running" ? null : status,
    summary: status === "running" ? null : `Summary ${id}`,
    updated_at: updatedAt,
  });

  // 1. Parent/main session ID must never leak into the subagent stack.
  const onlyParent = buildSessionAgentsDockModel(
    [makeChild("parent-main", "running", "2026-11-29T08:10:00Z")],
    [],
    "parent-main",
  );
  assertEquals(onlyParent, null, "main parent session must be excluded from subagent stack");

  // 2. Starting a new user turn with no new subagents clears the bottom stack.
  const priorTurnMessages = [
    { id: "u1", role: "user" as const, content: "Build Lantern Leap" },
    {
      id: "a1",
      role: "assistant" as const,
      content: "",
      toolCalls: [
        {
          id: "tc-1",
          name: "spawn_agent",
          arguments: { task: "Build index.html" },
          status: "success" as const,
          delegatedRunId: "child-old-1",
        },
        {
          id: "tc-2",
          name: "spawn_agent",
          arguments: { task: "Create art.js" },
          status: "success" as const,
          delegatedRunId: "child-old-2",
        },
      ],
    },
    { id: "u2", role: "user" as const, content: "Now explain the score loop" },
  ];
  const clearedDock = buildSessionAgentsDockModel(
    [
      makeChild("child-old-1", "completed", "2026-11-29T08:05:00Z"),
      makeChild("child-old-2", "completed", "2026-11-29T08:06:00Z"),
    ],
    priorTurnMessages,
    "parent-main",
  );
  assertEquals(clearedDock, null, "new task without subagents should clear the active stack");

  // 3. New task spawns 1 subagent: stack shows only 1/1 and puts earlier ones in archive.
  const nextTurnMessages = [
    ...priorTurnMessages,
    {
      id: "a2",
      role: "assistant" as const,
      content: "",
      toolCalls: [
        {
          id: "tc-3",
          name: "spawn_agent",
          arguments: { task: "Add audio synth" },
          status: "running" as const,
          delegatedRunId: "child-new-1",
        },
      ],
    },
  ];
  const scopedDock = buildSessionAgentsDockModel(
    [
      makeChild("parent-main", "running", "2026-11-29T08:09:00Z"),
      makeChild("child-old-1", "completed", "2026-11-29T08:05:00Z"),
      makeChild("child-old-2", "completed", "2026-11-29T08:06:00Z"),
      makeChild("child-new-1", "running", "2026-11-29T08:08:00Z", 3),
    ],
    nextTurnMessages,
    "parent-main",
  );
  assertEquals(scopedDock?.totalCount, 1, "active stack should contain only current-task subagent");
  assertEquals(scopedDock?.agents[0]?.childSessionId, "child-new-1", "current-turn child should be lead");
  assertEquals(scopedDock?.counterLabel, "1/1 · 3 tools", "counter should reflect only current-turn subagents");
  assertEquals(scopedDock?.archivedCount, 2, "prior-turn subagents should move to archive");
  assertEquals(
    scopedDock?.archivedAgents.map((a) => a.childSessionId).join(","),
    "child-old-2,child-old-1",
    "archived subagents should sort newest first",
  );

  // 4. A still-running subagent from an earlier turn remains active until it settles.
  const stillRunningDock = buildSessionAgentsDockModel(
    [
      makeChild("child-old-1", "running", "2026-11-29T08:05:00Z", 2),
      makeChild("child-old-2", "completed", "2026-11-29T08:06:00Z", 5),
    ],
    priorTurnMessages,
    "parent-main",
  );
  assertEquals(stillRunningDock?.totalCount, 1, "running subagent stays active across user follow-up");
  assertEquals(stillRunningDock?.agents[0]?.childSessionId, "child-old-1", "still-running child remains in active list");
  assertEquals(stillRunningDock?.archivedCount, 1, "settled sibling moves to archive");
});
