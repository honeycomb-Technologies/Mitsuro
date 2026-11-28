import { presentTool } from "../components/chat/toolPresentation";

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
