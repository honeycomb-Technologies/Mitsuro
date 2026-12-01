import type { ChatMessage, ToolCall } from "@mitsuro/api";
import { assistantVisualSegments } from "../components/chat/assistantRenderPlan.ts";
import { coalesceAssistantTurnMessages } from "../components/chat/coalesceTurnMessages.ts";
import {
  extractThinkingHeading,
  formatAmpToolStepLine,
  stripLeadingThinkingHeading,
  summarizeWorkPhase,
  type WorkPhaseStep,
} from "../components/chat/workPhaseModel.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals<T>(actual: T, expected: T, message: string) {
  if (!Object.is(actual, expected)) {
    throw new Error(`${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`);
  }
}

Deno.test("extractThinkingHeading and stripLeadingThinkingHeading parse bold and markdown headers", () => {
  assertEquals(
    extractThinkingHeading("**Building the one-click Mac update flow**\nLet me inspect tests.rs first."),
    "Building the one-click Mac update flow",
    "bold heading should extract cleanly",
  );
  assertEquals(
    stripLeadingThinkingHeading("**Building the one-click Mac update flow**\nLet me inspect tests.rs first."),
    "Let me inspect tests.rs first.",
    "body after bold heading should strip the heading line",
  );
  assertEquals(
    extractThinkingHeading("### Preparing Chromium QA:\nRunning smoke checks."),
    "Preparing Chromium QA",
    "markdown heading should strip # prefix and trailing colon",
  );
  assertEquals(
    extractThinkingHeading("Plain paragraph without a bold title."),
    null,
    "plain prose should not become a heading",
  );
});

Deno.test("formatAmpToolStepLine formats Read, List, Grep, Ran, Write, Edit, and Agent rows cleanly", () => {
  const readLine = formatAmpToolStepLine({
    id: "r1",
    name: "read",
    arguments: { file_path: "/work/crates/app/src/app.rs", offset: 70, limit: 181 },
    status: "success",
  });
  assertEquals(readLine.verb, "Read", "read verb");
  assertEquals(readLine.target, "app.rs", "read target should compact absolute path to basename");
  assertEquals(readLine.meta, "L70-250", "read offset+limit should render Amp line range");

  const listLine = formatAmpToolStepLine({
    id: "g1",
    name: "glob",
    arguments: { pattern: "crates/app/src/theme*" },
    status: "success",
  });
  assertEquals(listLine.verb, "List", "glob uses Amp List verb");
  assertEquals(listLine.target, "crates/app/src/theme*", "glob pattern shown");

  const grepLine = formatAmpToolStepLine({
    id: "gr1",
    name: "grep",
    arguments: { path: "crates/app/src", pattern: "pub fn button" },
    status: "success",
  });
  assertEquals(grepLine.verb, "Grep", "grep verb");
  assertEquals(grepLine.target, "crates/app/src", "grep path");
  assertEquals(grepLine.meta, '"pub fn button"', "grep pattern quoted like Amp");

  const bashLine = formatAmpToolStepLine({
    id: "b1",
    name: "bash",
    arguments: { command: "command -v Xvfb" },
    status: "success",
  });
  assertEquals(bashLine.verb, "Ran", "completed bash uses Ran");
  assertEquals(bashLine.target, "command -v Xvfb", "bash command preserved");
  assertEquals(bashLine.monoTarget, true, "bash target uses monospace");

  const agentLine = formatAmpToolStepLine({
    id: "a1",
    name: "spawn_agent",
    arguments: { task: "Create art.js", mode: "write", background: true },
    output: JSON.stringify({
      result: {
        child_session_id: "3655483a-5067-4de3-a753-40590278ea1b",
        tool_calls: 5,
      },
    }),
    status: "success",
  });
  assertEquals(agentLine.verb, "Agent", "spawn_agent uses Agent verb");
  assertEquals(agentLine.target, "Create art.js", "agent task preserved");
  assertEquals(agentLine.meta, "5 tools", "agent tool count extracted");
  assertEquals(agentLine.childSessionId, "3655483a-5067-4de3-a753-40590278ea1b", "child session id extracted for sidechat jump");
});

Deno.test("summarizeWorkPhase matches Amp single-heading titles and natural multi-step summaries", () => {
  const singleHeadingSteps: WorkPhaseStep[] = [
    {
      kind: "thought",
      id: "th-1",
      heading: "Building the one-click Mac update flow",
      content: "**Building the one-click Mac update flow**",
    },
    {
      kind: "tool",
      id: "t-1",
      toolCall: { id: "t-1", name: "read", arguments: { file_path: "tests.rs" }, status: "success" },
    },
    {
      kind: "tool",
      id: "t-2",
      toolCall: { id: "t-2", name: "bash", arguments: { command: "command -v Xvfb" }, status: "success" },
    },
  ];
  const singleSummary = summarizeWorkPhase(singleHeadingSteps, false);
  assertEquals(
    singleSummary.title,
    "Building the one-click Mac update flow",
    "single governing thinking heading becomes the quiet Amp accordion title",
  );
  assertEquals(singleSummary.singleHeadingTitle, "Building the one-click Mac update flow", "singleHeadingTitle tracked to avoid rail duplication");

  const multiSteps: WorkPhaseStep[] = [
    {
      kind: "tool",
      id: "w-1",
      toolCall: { id: "w-1", name: "write", arguments: { file_path: "/work/game.js" }, status: "success" },
    },
    {
      kind: "tool",
      id: "b-1",
      toolCall: { id: "b-1", name: "bash", arguments: { command: "node --check game.js" }, status: "success" },
    },
    {
      kind: "tool",
      id: "b-2",
      toolCall: {
        id: "b-2",
        name: "bash",
        arguments: { command: "cat > /tmp/test.py" },
        output: "Bash file edit via 'cat' is not allowed here; use the dedicated write tool instead.",
        status: "error",
      },
    },
  ];
  const multiSummary = summarizeWorkPhase(multiSteps, false);
  assertEquals(multiSummary.title, "Updated game.js and ran checks", "natural settled summary generated");
  assertEquals(multiSummary.errorCount, 0, "policy redirect should not inflate real errorCount");
});

Deno.test("coalesceAssistantTurnMessages merges multi-message SQLite work stretches without touching pure prose", () => {
  // 1. Pure-prose turn returns exact same array reference (FlatList hotpath invariant)
  const pureProse: ChatMessage[] = [
    { id: "u1", role: "user", content: "hi" },
    { id: "a1", role: "assistant", content: "hello" },
    { id: "a2", role: "assistant", content: "more text" },
  ];
  assertEquals(
    coalesceAssistantTurnMessages(pureProse),
    pureProse,
    "pure-prose turn must keep exact array identity",
  );

  // 2. Multi-message SQLite run (`opening prose + tool`, hidden plumbing, 3 work-only turns, `leading thought + final prose`)
  const bash1: ToolCall = { id: "c1", name: "bash", arguments: { command: "pwd" }, status: "success" };
  const hiddenPlumbing: ToolCall = {
    id: "c-hidden",
    name: "tool_search",
    arguments: { action: "describe", tool: "set_workspace_context" },
    status: "success",
  };
  const write1: ToolCall = { id: "c2", name: "write", arguments: { file_path: "/work/game.js" }, status: "success" };
  const read1: ToolCall = { id: "c3", name: "read", arguments: { file_path: "/work/art.js" }, status: "success" };
  const bash2: ToolCall = { id: "c4", name: "bash", arguments: { command: "node --check game.js" }, status: "success" };

  const sqliteRun: ChatMessage[] = [
    { id: "u1", role: "user", content: "Build Lantern Leap" },
    {
      id: "m1440",
      role: "assistant",
      content: "I'll build a playable browser platformer.",
      toolCalls: [bash1],
      renderParts: [
        { type: "text", id: "t0", content: "I'll build a playable browser platformer." },
        { type: "tool", id: "tool-c1", toolCallId: "c1" },
      ],
    },
    {
      id: "m1441",
      role: "assistant",
      content: "",
      toolCalls: [hiddenPlumbing],
      renderParts: [{ type: "tool", id: "tool-hidden", toolCallId: "c-hidden" }],
    },
    {
      id: "m1442",
      role: "assistant",
      content: "",
      thinking: "**Writing game loop**",
      toolCalls: [write1],
      renderParts: [
        { type: "thinking", id: "th0", content: "**Writing game loop**" },
        { type: "tool", id: "tool-c2", toolCallId: "c2" },
      ],
    },
    {
      id: "m1444",
      role: "assistant",
      content: "",
      toolCalls: [read1, bash2],
      renderParts: [
        { type: "tool", id: "tool-c3", toolCallId: "c3" },
        { type: "tool", id: "tool-c4", toolCallId: "c4" },
      ],
    },
    {
      id: "m1500",
      role: "assistant",
      content: "I built Lantern Leap and verified it in Chromium.",
      thinking: "**Summarizing results**",
      renderParts: [
        { type: "thinking", id: "th1", content: "**Summarizing results**" },
        { type: "text", id: "t1", content: "I built Lantern Leap and verified it in Chromium." },
      ],
    },
  ];

  const coalesced = coalesceAssistantTurnMessages(sqliteRun);
  assertEquals(coalesced.length, 4, "turn should collapse into [user, opening prose, 1 work phase, final prose]");
  assertEquals(coalesced[0]?.id, "u1", "user message preserved");
  assertEquals(coalesced[1]?.content, "I'll build a playable browser platformer.", "opening prose preserved");
  assertEquals(coalesced[2]?.content, "", "middle coalesced cell holds all work");
  assertEquals(coalesced[2]?.toolCalls?.length, 4, "all 4 visible tools merged across hidden plumbing");
  assertEquals(coalesced[3]?.content, "I built Lantern Leap and verified it in Chromium.", "final prose preserved");

  // Unique IDs across split slices
  const ids = new Set(coalesced.map((m) => m.id));
  assertEquals(ids.size, coalesced.length, "every coalesced message must have a unique React key id");

  // Visual plan of the coalesced work cell splits cleanly on headed Amp milestones
  // while pruning finished empty heading-only thought phases (no tools, no body).
  const segments = assistantVisualSegments(coalesced[2]!, false, false);
  assertEquals(
    segments.length,
    2,
    "coalesced work cell should keep tool-backed Amp rows and prune empty trailing thought headings",
  );
  assertEquals(segments[0]?.type, "work_phase", "leading tool setup forms its own phase");
  assertEquals(segments[1]?.type, "work_phase", "headed milestone phase");
  if (
    segments[0]?.type === "work_phase" &&
    segments[1]?.type === "work_phase"
  ) {
    assertEquals(segments[0].steps.length, 1, "setup phase holds pwd");
    assertEquals(segments[1].steps.length, 4, "Writing game loop holds heading + 3 tools");
    assertEquals(
      summarizeWorkPhase(segments[1].steps, false).title,
      "Writing game loop",
      "milestone heading drives phase title",
    );
  }
});

Deno.test("groupWorkPhases still condenses unheaded consecutive thinking and tools into one phase", () => {
  const read1: ToolCall = { id: "u1", name: "read", arguments: { file_path: "/work/a.ts" }, status: "success" };
  const read2: ToolCall = { id: "u2", name: "read", arguments: { file_path: "/work/b.ts" }, status: "success" };
  const msg: ChatMessage = {
    id: "m-unheaded",
    role: "assistant",
    content: "",
    toolCalls: [read1, read2],
    renderParts: [
      { type: "thinking", id: "t1", content: "Checking the first file now." },
      { type: "tool", id: "tool-u1", toolCallId: "u1" },
      { type: "thinking", id: "t2", content: "Now checking the second file." },
      { type: "tool", id: "tool-u2", toolCallId: "u2" },
    ],
  };

  const segments = assistantVisualSegments(msg, false, false);
  assertEquals(segments.length, 1, "unheaded thoughts + tools should remain one condensed phase");
  assertEquals(segments[0]?.type, "work_phase", "condensed segment should be work_phase");
  if (segments[0]?.type === "work_phase") {
    assertEquals(segments[0].steps.length, 4, "both unheaded thoughts and both tools stay grouped");
  }
});

Deno.test("bash header prefers description while Ran row shows command shorthand", () => {
  const describedBash: ToolCall = {
    id: "b1",
    name: "bash",
    arguments: {
      command: "set -eu; python3 - <<'PY'\nprint('ok')\nPY",
      description: "Check source baseline and player routes for filming",
    },
    status: "success",
  };
  const stepLine = formatAmpToolStepLine(describedBash, false);
  assertEquals(stepLine.verb, "Ran", "settled bash verb is Ran");
  assertEquals(stepLine.target, "python3 - <<'PY'", "Ran row shows command shorthand without set/heredoc noise");
  assertEquals(stepLine.monoTarget, true, "Ran command shorthand renders in monospace");

  const cdBash: ToolCall = {
    id: "b1b",
    name: "bash",
    arguments: {
      command: "set -euo pipefail\ncd /mnt/data/Work/Mitsuro && cargo test -p mitsuro-server",
      description: "Run server tests",
    },
    status: "success",
  };
  assertEquals(
    formatAmpToolStepLine(cdBash, false).target,
    "cargo test -p mitsuro-server",
    "Ran row strips set/cd boilerplate to show the real command",
  );

  const settledSingle = summarizeWorkPhase([{ kind: "tool", id: "b1", toolCall: describedBash }], false);
  assertEquals(
    settledSingle.title,
    "Check source baseline and player routes for filming",
    "accordion header keeps human description rather than repeating raw shell snippet",
  );

  const failedRead: ToolCall = {
    id: "r1",
    name: "read",
    arguments: { file_path: "/home/burgess/.agents/skills/godot/SKILL.md" },
    status: "error",
    output: JSON.stringify({
      ok: false,
      error: { message: "Access denied: path is outside the workspace access root" },
    }),
  };
  const failedReadLine = formatAmpToolStepLine(failedRead, false);
  assertEquals(failedReadLine.isError, true, "outside-workspace read is an error");
  assertEquals(failedReadLine.meta, "outside workspace", "failed read surfaces short reason");

  const readRequiredEdit: ToolCall = {
    id: "e1",
    name: "edit",
    arguments: { file_path: "scripts/dressing.gd" },
    status: "error",
    output: JSON.stringify({
      ok: false,
      error: { code: "read_required", message: "Read required before modifying file" },
    }),
  };
  const redirectLine = formatAmpToolStepLine(readRequiredEdit, false);
  assertEquals(redirectLine.isPolicyRedirect, true, "read_required classifies as soft policy redirect");
  assertEquals(redirectLine.isError, false, "soft redirect is not a hard error");
  assertEquals(redirectLine.meta, "Redirected", "soft redirect shows Redirected badge");

  const timedOutBash: ToolCall = {
    id: "b2",
    name: "bash",
    arguments: { command: "ffmpeg ...", description: "Encode walking footage" },
    status: "error",
    output: "Command exited with code 124",
  };
  assertEquals(
    formatAmpToolStepLine(timedOutBash, false).meta,
    "exit 124",
    "command exit status parses cleanly",
  );

  const multiFileSummary = summarizeWorkPhase(
    [
      {
        kind: "tool",
        id: "w1",
        toolCall: {
          id: "w1",
          name: "write",
          arguments: { file_path: "reviews/v0.40-resume/walk_shot_plan.py" },
          status: "success",
        },
      },
      {
        kind: "tool",
        id: "w2",
        toolCall: {
          id: "w2",
          name: "write",
          arguments: { file_path: "reviews/v0.40-resume/walk_shots.gd" },
          status: "success",
        },
      },
      { kind: "tool", id: "e1", toolCall: readRequiredEdit },
      { kind: "tool", id: "r1", toolCall: failedRead },
    ],
    false,
  );
  assertEquals(
    multiFileSummary.title,
    "Updated walk_shot_plan.py and walk_shots.gd",
    "multi-file settled title uses concise basenames",
  );
  assertEquals(
    multiFileSummary.errorCount,
    1,
    "only real failures (not read_required redirects) increment errorCount",
  );

  // spawn_agent is dock-owned and must not create a split inline work cell.
  const spawnTurn: ChatMessage[] = [
    { id: "u-spawn", role: "user", content: "Run workers" },
    {
      id: "a-spawn",
      role: "assistant",
      content: "Delegating work to parallel specialists.",
      toolCalls: [{ id: "sp1", name: "spawn_agent", arguments: { name: "Builder" }, status: "success" }],
      renderParts: [
        { type: "text", id: "t1", content: "Delegating work to parallel specialists." },
        { type: "tool", id: "tool-sp1", toolCallId: "sp1" },
      ],
    },
  ];
  const coalescedSpawn = coalesceAssistantTurnMessages(spawnTurn);
  assertEquals(coalescedSpawn.length, 2, "text + spawn_agent stays a single clean prose message");
  assertEquals(
    coalescedSpawn[1]?.content,
    "Delegating work to parallel specialists.",
    "spawn_agent prose content stays intact",
  );
});

Deno.test("deduplicates live_partial tool calls, avoids duplicate streaming heading, and labels tool_search execute", () => {
  // 1. Duplicate tool call IDs across persisted + live_partial must collapse to 1 renderPart
  const persistedCall: ToolCall = {
    id: "call_dup_1",
    name: "bash",
    arguments: { command: "godot --export-debug Android", description: "Export APK" },
    status: "running",
  };
  const livePartialDup: ToolCall = {
    id: "call_dup_1",
    name: "bash",
    arguments: { command: "godot --export-debug Android", description: "Export APK" },
    status: "running",
  };
  const dupTurn: ChatMessage[] = [
    { id: "u-dup", role: "user", content: "Build APK" },
    {
      id: "m-persisted",
      role: "assistant",
      content: "",
      toolCalls: [persistedCall],
      renderParts: [{ type: "tool", id: "tool-call_dup_1", toolCallId: "call_dup_1" }],
    },
    {
      id: "live-partial-1",
      role: "assistant",
      kind: "live_partial",
      content: "",
      toolCalls: [livePartialDup],
      renderParts: [{ type: "tool", id: "live-partial-tool-call_dup_1", toolCallId: "call_dup_1" }],
    },
  ];
  const coalesced = coalesceAssistantTurnMessages(dupTurn);
  assertEquals(coalesced.length, 2, "persisted + live_partial collapse into 1 work bubble");
  assertEquals(coalesced[1]?.toolCalls?.length, 1, "toolCalls deduplicated by ID");
  assertEquals(
    coalesced[1]?.renderParts?.filter((p) => p.type === "tool").length,
    1,
    "renderParts must not emit duplicate rows for the same toolCall.id",
  );

  // 2. Single-heading streaming phase sets singleHeadingTitle so heading isn't repeated in rail
  const liveSummary = summarizeWorkPhase(
    [
      {
        kind: "thought",
        id: "th-live",
        heading: "Shooting the restaurant baseline",
        content: "**Shooting the restaurant baseline**",
      },
      { kind: "tool", id: "t-live", toolCall: persistedCall },
    ],
    true,
  );
  assertEquals(
    liveSummary.title,
    "Shooting the restaurant baseline",
    "streaming single heading drives live accordion title",
  );
  assertEquals(
    liveSummary.singleHeadingTitle,
    "Shooting the restaurant baseline",
    "streaming single heading suppresses duplicate rail row",
  );

  // 3. Deferred tool_search(action=execute, tool=processes) displays as Processes instead of Tool Search
  const deferredProc: ToolCall = {
    id: "ts-proc-1",
    name: "tool_search",
    arguments: {
      action: "execute",
      tool: "processes",
      arguments: { action: "wait_ready", pattern: "DISTRICT_FILM", timeout_secs: 30 },
    },
    status: "error",
    output: JSON.stringify({
      ok: false,
      error: { code: "wait_ready_timeout", message: "Timed out after 30s waiting for readiness" },
    }),
  };
  const procLine = formatAmpToolStepLine(deferredProc, false);
  assertEquals(procLine.verb, "Processes", "deferred tool_search execute shows underlying tool name");
  assertEquals(procLine.target, "wait_ready DISTRICT_FILM", "target shows nested action and pattern");
  assertEquals(procLine.meta, "timed out", "error badge stays concise");
});
