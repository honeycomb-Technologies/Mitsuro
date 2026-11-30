import {
  parseChildCompletionText,
  parseDelegatedArtifactState,
} from "../src/session/delegated.ts";
import { processStoredMessages } from "../src/session/messages.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals<T>(actual: T, expected: T, message: string) {
  if (!Object.is(actual, expected)) {
    throw new Error(
      `${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`,
    );
  }
}

Deno.test("parseChildCompletionText extracts metadata and trims synthesis footer", () => {
  const raw = [
    "[BACKGROUND AGENT COMPLETE]",
    "child_session_id: 3655483a-5067-4de3-a753-40590278ea1b",
    "mode: write",
    "model: inherit",
    "status: completed (completed)",
    "tool_calls: 5",
    "tokens_used: 15595",
    "",
    "Result:",
    "Implemented draw(c, s) in art.js.",
    "",
    "Synthesize these findings into your ongoing work without repeating work already completed by the child.",
  ].join("\n");

  const parsed = parseChildCompletionText(raw);
  assertEquals(Boolean(parsed), true, "completion payload should parse");
  assertEquals(
    parsed?.childSessionId,
    "3655483a-5067-4de3-a753-40590278ea1b",
    "childSessionId should match",
  );
  assertEquals(parsed?.success, true, "completed status should be success");
  assertEquals(parsed?.toolCalls, 5, "toolCalls should parse");
  assertEquals(parsed?.tokensUsed, 15595, "tokensUsed should parse");
  assertEquals(
    parsed?.result,
    "Implemented draw(c, s) in art.js.",
    "synthesis instruction footer should be stripped",
  );
});

Deno.test("parseDelegatedArtifactState unwraps persisted history_policy result envelope", () => {
  const persistedOutput = JSON.stringify({
    is_error: false,
    tool: "spawn_agent",
    retention: "drop_after_compaction",
    summary: "Agent child running: Child agent launched in background.",
    result: {
      child_session_id: "3655483a-5067-4de3-a753-40590278ea1b",
      delegated_run_id: "3655483a-5067-4de3-a753-40590278ea1b",
      background: true,
      mode: "write",
      status: "running",
      message: "Child agent launched in background.",
    },
  });

  const artifact = parseDelegatedArtifactState("spawn_agent", persistedOutput, {
    task: "Build art.js",
    mode: "write",
    background: true,
  });

  assertEquals(artifact?.stage, "running", "persisted background spawn_agent must parse as running");
  assertEquals(
    artifact?.delegatedRunId,
    "3655483a-5067-4de3-a753-40590278ea1b",
    "child_session_id must survive history_policy result unwrapping",
  );
  assertEquals(artifact?.agents.length, 1, "child agent row should be populated");
  assertEquals(
    artifact?.agents[0]?.taskId,
    "session:3655483a-5067-4de3-a753-40590278ea1b",
    "child taskId should link to session inspector",
  );
});

Deno.test("processStoredMessages suppresses [BACKGROUND AGENT COMPLETE] bubbles and settles pre-v0.11.4 spawn_agent calls", () => {
  const messages = processStoredMessages([
    {
      role: "user",
      content: [{ type: "text", text: "Make a platformer" }],
    },
    {
      role: "assistant",
      content: [
        {
          type: "tool_use",
          id: "call-spawn-art",
          name: "spawn_agent",
          input: { task: "Create art.js", mode: "write", background: true },
        },
      ],
    },
    {
      role: "user",
      content: [
        {
          type: "tool_result",
          tool_use_id: "call-spawn-art",
          // Legacy v0.11.3 history summary where child_session_id was omitted.
          output: {
            is_error: false,
            result: {
              delegated_run_id: null,
              status: "running",
              message: "Child agent launched in background.",
            },
            summary: "Agent child running",
            tool: "spawn_agent",
          },
        },
      ],
    },
    {
      role: "user",
      content: [
        {
          type: "text",
          text:
            "[BACKGROUND AGENT COMPLETE]\nchild_session_id: 3655483a-5067-4de3-a753-40590278ea1b\nmode: write\nmodel: inherit\nstatus: completed (completed)\ntool_calls: 5\ntokens_used: 15595\n\nResult:\nImplemented draw(c, s) in art.js.",
        },
      ],
    },
    {
      role: "assistant",
      content: [{ type: "text", text: "Lantern Leap is ready!" }],
    },
  ]);

  const userMessages = messages.filter((m) => m.role === "user");
  assertEquals(
    userMessages.length,
    1,
    "[BACKGROUND AGENT COMPLETE] must never appear as a user chat bubble",
  );
  assertEquals(userMessages[0]?.content, "Make a platformer", "human prompt must remain");

  const assistantWithSpawn = messages.find((m) =>
    m.toolCalls?.some((tc) => tc.id === "call-spawn-art"),
  );
  const spawnCall = assistantWithSpawn?.toolCalls?.find(
    (tc) => tc.id === "call-spawn-art",
  );
  assertEquals(spawnCall?.status, "success", "spawn_agent call must settle to success");
  assertEquals(spawnCall?.delegated?.stage, "complete", "delegated stage must settle to complete");
  assertEquals(
    spawnCall?.delegatedRunId,
    "3655483a-5067-4de3-a753-40590278ea1b",
    "fallback settlement should bind child_session_id",
  );
  assertEquals(spawnCall?.delegated?.agents[0]?.toolCount, 5, "tool count should be populated");
  assertEquals(spawnCall?.delegated?.agents[0]?.tokens, 15595, "tokens should be populated");
});

Deno.test("processStoredMessages ignores internal pending_user wake rows", () => {
  const messages = processStoredMessages([
    {
      role: "user",
      content: [{ type: "text", text: "Run smoke test" }],
    },
    {
      role: "assistant",
      content: [{ type: "text", text: "Smoke test passed." }],
    },
    {
      role: "pending_user:proc-wake-123",
      content: [{ type: "text", text: "[BACKGROUND PROCESS COMPLETE]\nprocess_id: abc" }],
    },
  ]);

  assertEquals(messages.length, 2, "pending_user wake row must not appear in transcript");
  assertEquals(messages[1]?.content, "Smoke test passed.", "final assistant reply remains intact");
});

Deno.test("processStoredMessages suppresses promoted [BACKGROUND PROCESS COMPLETE] user wakes and settles matching bash call", () => {
  const messages = processStoredMessages([
    {
      role: "user",
      content: [{ type: "text", text: "Audit the game" }],
    },
    {
      role: "assistant",
      content: [
        {
          type: "tool_use",
          id: "call-bash-bg",
          name: "bash",
          input: { command: "godot --headless --script probe.gd", run_in_background: true },
        },
      ],
    },
    {
      role: "user",
      content: [
        {
          type: "tool_result",
          tool_use_id: "call-bash-bg",
          output: JSON.stringify({
            is_error: false,
            result: { process_id: "proc-999", message: "Process started in background" },
          }),
        },
      ],
    },
    {
      role: "user",
      content: [
        {
          type: "text",
          text: "[BACKGROUND PROCESS COMPLETE]\nprocess_id: proc-999\nstatus: completed exit_code=0 duration_ms=1141\ncommand: /usr/bin/bwrap --die-with-parent ...\noutput_preview:\nPROBE PASS\n\nContinue from this result.",
        },
      ],
    },
    {
      role: "assistant",
      content: [{ type: "text", text: "Audit complete." }],
    },
  ]);

  const userMessages = messages.filter((m) => m.role === "user");
  assertEquals(
    userMessages.length,
    1,
    "promoted [BACKGROUND PROCESS COMPLETE] must never appear as a user chat bubble",
  );
  assertEquals(userMessages[0]?.content, "Audit the game", "original prompt remains");

  const bashCall = messages
    .flatMap((m) => m.toolCalls ?? [])
    .find((tc) => tc.id === "call-bash-bg");
  assertEquals(bashCall?.status, "success", "matching bash call settles cleanly");
});

Deno.test("processStoredMessages projects compaction boundary as divider and handles single-line flattened process wakes", () => {
  const messages = processStoredMessages([
    {
      role: "user",
      content: [
        {
          type: "text",
          text: '[COMPACTION_BOUNDARY]\n{"checkpoint_id":"cp-1","compaction_count":1,"tokens_before":240318,"tokens_after":26827,"trigger":"auto"}',
        },
      ],
    },
    {
      role: "assistant",
      content: [
        {
          type: "text",
          text: "# Conversation Compacted\n\nThis session is being continued from a previous conversation that was compacted to stay within the context window.",
        },
      ],
    },
    {
      role: "user",
      content: [{ type: "text", text: "Resume walkthrough" }],
    },
    {
      role: "assistant",
      content: [
        {
          type: "tool_use",
          id: "call-bash-flat",
          name: "bash",
          input: { command: "godot --headless", run_in_background: true },
        },
      ],
    },
    {
      role: "user",
      content: [
        {
          type: "tool_result",
          tool_use_id: "call-bash-flat",
          output: JSON.stringify({
            is_error: false,
            result: { process_id: "ac502936-8423-4526-872c-084dc0244b66" },
          }),
        },
      ],
    },
    {
      role: "user",
      content: [
        {
          type: "text",
          text: "[BACKGROUND PROCESS COMPLETE] process_id: ac502936-8423-4526-872c-084dc0244b66 status: failed duration_ms=210284: Exit code: 124 command: /usr/bin/bwrap",
        },
      ],
    },
  ]);

  const dividers = messages.filter((m) => m.kind === "compaction_boundary");
  assertEquals(dividers.length, 1, "compaction boundary + summary collapse into one divider");
  assertEquals(
    dividers[0]?.content,
    "Conversation compacted · 240k → 27k tokens",
    "compaction divider formats token reduction",
  );

  const userMessages = messages.filter((m) => m.role === "user");
  assertEquals(userMessages.length, 1, "neither compaction nor flattened wake leaks as user bubble");
  assertEquals(userMessages[0]?.content, "Resume walkthrough", "original user prompt remains");

  const bashCall = messages
    .flatMap((m) => m.toolCalls ?? [])
    .find((tc) => tc.id === "call-bash-flat");
  assertEquals(bashCall?.status, "error", "single-line failed process wake settles matching bash call");
});
