import type { ToolCall } from "@mitsuro/api";
import {
  formatToolLabel,
  presentTool,
  shortPath,
} from "./toolPresentation";

export type WorkPhaseStep =
  | {
      kind: "tool";
      id: string;
      toolCall: ToolCall;
    }
  | {
      kind: "thought";
      id: string;
      heading: string | null;
      content: string;
    };

export interface AmpToolStepLine {
  verb: string;
  target: string;
  meta?: string;
  monoTarget: boolean;
  isError: boolean;
  isPolicyRedirect: boolean;
  isRunning: boolean;
  isAgent: boolean;
  childSessionId?: string;
}

export interface WorkPhaseSummary {
  title: string;
  isRunning: boolean;
  toolCount: number;
  thoughtCount: number;
  errorCount: number;
  agentCount: number;
  singleHeadingTitle: string | null;
}

/**
 * Extract a concise phase heading from a reasoning/thinking block when the
 * model emits a leading bold title (`**Preparing Chromium QA**`) or markdown
 * heading (`# Inspecting existing project`).
 */
export function extractThinkingHeading(content: string): string | null {
  if (!content) return null;
  const lines = content.split("\n");
  let firstLine = "";
  for (const raw of lines) {
    const trimmed = raw.trim();
    if (trimmed.length > 0) {
      firstLine = trimmed;
      break;
    }
  }
  if (!firstLine) return null;

  let candidate: string | null = null;
  const boldMatch = /^\*\*([^*\n]{2,80})\*\*/.exec(firstLine);
  if (boldMatch?.[1]) {
    candidate = boldMatch[1];
  } else {
    const headingMatch = /^#{1,4}\s+([^\n]{2,80})$/.exec(firstLine);
    if (headingMatch?.[1]) {
      candidate = headingMatch[1];
    }
  }

  if (!candidate) return null;
  const cleaned = candidate.replace(/[:.\s]+$/u, "").trim();
  if (cleaned.length < 2 || cleaned.length > 76) return null;
  if (/^[`[{]/.test(cleaned)) return null;
  return cleaned;
}

/**
 * Strip the leading heading line from a thought block when displaying the
 * expandable reasoning body so the heading is not repeated twice.
 */
export function stripLeadingThinkingHeading(content: string): string {
  const lines = content.split("\n");
  let firstIdx = -1;
  for (let i = 0; i < lines.length; i += 1) {
    if (lines[i]!.trim().length > 0) {
      firstIdx = i;
      break;
    }
  }
  if (firstIdx < 0) return "";
  const firstLine = lines[firstIdx]!.trim();
  const restLines = lines.slice(firstIdx + 1).join("\n").trim();
  const boldPrefix = /^\*\*[^*\n]{2,80}\*\*[:.\s-]*/u.exec(firstLine);
  if (boldPrefix) {
    const remainderAfterBold = firstLine.slice(boldPrefix[0].length).trim();
    if (remainderAfterBold && restLines) {
      return `${remainderAfterBold}\n\n${restLines}`;
    }
    return remainderAfterBold || restLines;
  }
  if (/^#{1,4}\s+/.test(firstLine)) {
    return restLines;
  }
  return content.trim();
}

function firstString(...values: unknown[]): string | undefined {
  for (const value of values) {
    if (typeof value === "string" && value.trim().length > 0) {
      return value.trim();
    }
  }
  return undefined;
}

function firstNumber(...values: unknown[]): number | undefined {
  for (const value of values) {
    if (typeof value === "number" && Number.isFinite(value)) {
      return value;
    }
  }
  return undefined;
}

function basenameOnly(rawPath: string): string {
  const trimmed = rawPath.trim().replace(/\/+$/u, "");
  if (!trimmed) return "";
  const parts = trimmed.split("/").filter(Boolean);
  return parts.length > 0 ? parts[parts.length - 1]! : trimmed;
}

function compactFilename(rawPath: string): string {
  const trimmed = rawPath.trim().replace(/\/+$/u, "");
  if (!trimmed) return "";
  const parts = trimmed.split("/").filter(Boolean);
  if (parts.length === 0) return trimmed;
  if (parts.length === 1) return parts[0]!;
  // Keep `file.ext` when inside a standard absolute workspace path, or `dir/file.ext`
  // for short relative paths so Amp rows read cleanly like `app.rs` / `src/theme.rs`.
  if (trimmed.startsWith("/")) {
    return parts[parts.length - 1]!;
  }
  return shortPath(trimmed, 38);
}

function extractShortErrorReason(toolCall: ToolCall): string | undefined {
  const raw = toolCall.output?.trim();
  if (!raw || /^\[old tool result content cleared\b/i.test(raw)) {
    return undefined;
  }

  let text = raw;
  if (raw.startsWith("{")) {
    try {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      const dataObj = parsed.data as Record<string, unknown> | undefined;
      const errObj = parsed.error as Record<string, unknown> | undefined;
      const exitCode = firstNumber(
        dataObj?.exit_code,
        dataObj?.exitCode,
        parsed.exit_code,
        parsed.exitCode,
      );
      if (exitCode !== undefined && exitCode !== 0) {
        return `exit ${exitCode}`;
      }
      const msg = firstString(
        errObj?.message,
        typeof parsed.error === "string" ? parsed.error : undefined,
        parsed.message,
        errObj?.code,
      );
      if (msg) text = msg;
    } catch {
      // Keep raw output text.
    }
  }

  const exitMatch = /exit(?:ed)?(?:\s+(?:with\s+)?code)?\s*[:=]?\s*(-?\d+)/i.exec(text);
  if (exitMatch?.[1] && Number(exitMatch[1]) !== 0) {
    return `exit ${exitMatch[1]}`;
  }
  if (/outside (?:the )?(?:workspace|filesystem|sandbox)|access denied/i.test(text)) {
    return "outside workspace";
  }
  if (/file not found|no such file|enoent/i.test(text)) {
    return "not found";
  }
  if (/timed out|timeout/i.test(text)) {
    return "timed out";
  }
  if (/permission denied|not permitted/i.test(text)) {
    return "permission denied";
  }
  if (/old_string not found|could not find|no match/i.test(text)) {
    return "match not found";
  }
  if (/blocked|not allowed/i.test(text)) {
    return "blocked";
  }

  const lines = text
    .split("\n")
    .map((line) => line.replace(/^Error:\s*/i, "").trim())
    .filter((line) => line.length > 0 && !line.startsWith("{") && !line.startsWith("}"));
  if (lines.length === 0) return undefined;

  // Prefer an explicit error/diagnostic line near the tail over stdout or source dumps.
  const errorLine = [...lines]
    .reverse()
    .find(
      (line) =>
        !/^\d+[:\t]/.test(line) &&
        /^(?:traceback\b|error\b|fatal\b|script error\b|parse error\b|syntaxerror\b|assertionerror\b|runtimeerror\b|valueerror\b|typeerror\b|keyerror\b|failed\b|command failed\b|permission denied\b)/i.test(
          line,
        ),
    );
  const candidate = errorLine ?? (lines.length === 1 && !/^\d+[:\t]/.test(lines[0]!) ? lines[0] : undefined);
  if (!candidate || candidate.startsWith("/") || candidate.startsWith("[")) return undefined;
  return candidate.length > 32 ? `${candidate.slice(0, 31)}…` : candidate;
}

function compactRelativePath(rawPath: string): string {
  const trimmed = rawPath.trim();
  if (!trimmed) return "";
  return shortPath(trimmed, 44);
}

function collapseCommand(rawCommand: string): string {
  const singleLine = rawCommand
    .replace(/\r?\n+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return singleLine;
}

/**
 * Produce a concise 1-line command shorthand for `Ran <cmd>` rows:
 * skips leading shell boilerplate (`# comments`, `set -euo pipefail`, `cd ... &&`)
 * and keeps only the first executable command line so heredoc bodies never leak.
 */
export function formatCommandShorthand(rawCommand: string): string {
  const lines = rawCommand.split(/\r?\n/);
  let chosen = "";
  for (const rawLine of lines) {
    let line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;

    // Strip leading `set -euo pipefail; ` / `set -e && ` prefixes or skip pure `set` lines.
    const setPrefixRe =
      /^set(?:\s+(?:-[a-zA-Z]*o\s+\w+|-[a-zA-Z]+|\+o\s+\w+))+(?:\s*(?:;|&&)\s*|$)/;
    while (setPrefixRe.test(line)) {
      line = line.replace(setPrefixRe, "").trim();
    }
    if (!line) continue;

    // Strip leading `cd <dir> && ` when followed by the actual command.
    const cdStripped = line.replace(/^cd\s+(?:'[^']*'|"[^"]*"|\S+)\s*&&\s*/, "").trim();
    if (cdStripped) {
      line = cdStripped;
    }

    chosen = line;
    break;
  }

  return collapseCommand(chosen || rawCommand);
}

function extractChildSessionId(toolCall: ToolCall): string | undefined {
  if (toolCall.delegatedRunId) return toolCall.delegatedRunId;
  if (!toolCall.output) return undefined;
  try {
    const parsed = JSON.parse(toolCall.output) as Record<string, unknown>;
    const direct = firstString(parsed.child_session_id, parsed.childSessionId);
    if (direct) return direct;
    const nested =
      (parsed.data as Record<string, unknown> | undefined) ??
      (parsed.result as Record<string, unknown> | undefined);
    if (nested && typeof nested === "object") {
      return firstString(nested.child_session_id, nested.childSessionId);
    }
  } catch {
    const match = /child_session_id["']?\s*[:=]\s*["']?([0-9a-f-]{8,})/i.exec(
      toolCall.output,
    );
    if (match?.[1]) return match[1];
  }
  return undefined;
}

function extractAgentToolCallsCount(toolCall: ToolCall): number | undefined {
  if (!toolCall.output) return undefined;
  try {
    const parsed = JSON.parse(toolCall.output) as Record<string, unknown>;
    const nested =
      (parsed.data as Record<string, unknown> | undefined) ??
      (parsed.result as Record<string, unknown> | undefined) ??
      parsed;
    return firstNumber(nested.tool_calls, nested.toolCalls);
  } catch {
    return undefined;
  }
}

function formatReadLineRange(args: Record<string, unknown>): string | undefined {
  const start = firstNumber(args.start_line, args.offset, args.line_start);
  const end = firstNumber(args.end_line, args.line_end);
  const limit = firstNumber(args.limit, args.lines);
  if (start !== undefined && end !== undefined && end >= start) {
    return `L${start}-${end}`;
  }
  if (start !== undefined && limit !== undefined && limit > 0) {
    return `L${start}-${start + limit - 1}`;
  }
  if (start !== undefined && start > 1) {
    return `L${start}+`;
  }
  if (limit !== undefined && limit > 0) {
    return `L1-${limit}`;
  }
  return undefined;
}

/**
 * Format a single tool call into an ultra-dense Amp-style 1-line row:
 * - `Read app.rs L70-250`
 * - `List crates/app/src/theme*`
 * - `Grep crates/app/src "pattern"`
 * - `Ran command -v Xvfb`
 * - `Write game.js +142`
 * - `Edit index.html +18 -4`
 * - `Agent Create art.js · 5 tools`
 */
export function formatAmpToolStepLine(
  toolCall: ToolCall,
  isStreaming = false,
): AmpToolStepLine {
  const presentation = presentTool(toolCall, { isStreaming });
  const args = toolCall.arguments ?? {};
  const normalized = toolCall.name.toLowerCase();
  const isRunning = toolCall.status === "running";
  const isPolicyRedirect = presentation.isPolicyRedirect;
  const isError = toolCall.status === "error" && !isPolicyRedirect;

  const errorMeta = isPolicyRedirect
    ? "Redirected"
    : isError
      ? (extractShortErrorReason(toolCall) ?? "failed")
      : undefined;

  if (presentation.family === "read") {
    const filePath = firstString(args.file_path, args.path, args.target);
    const target = filePath ? compactFilename(filePath) : presentation.summary;
    const range = formatReadLineRange(args);
    return {
      verb: "Read",
      target,
      meta: errorMeta ?? range,
      monoTarget: false,
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: false,
    };
  }

  if (
    normalized === "glob" ||
    normalized === "ls" ||
    normalized === "list" ||
    normalized === "list_files"
  ) {
    const pattern = firstString(args.pattern, args.path, args.directory);
    const target = pattern ? compactRelativePath(pattern) : presentation.summary;
    return {
      verb: "List",
      target,
      meta: errorMeta,
      monoTarget: false,
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: false,
    };
  }

  if (normalized === "grep" || normalized === "search") {
    const path = firstString(args.path, args.directory, args.file_path);
    const pattern = firstString(args.pattern, args.query);
    const target = path ? compactRelativePath(path) : "";
    const meta = pattern ? `"${pattern}"` : undefined;
    return {
      verb: "Grep",
      target: target || (pattern ? `"${pattern}"` : presentation.summary),
      meta: errorMeta ?? (target ? meta : undefined),
      monoTarget: false,
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: false,
    };
  }

  if (presentation.family === "bash") {
    const command = firstString(args.command, args.cmd);
    const target = command
      ? formatCommandShorthand(command)
      : presentation.summary;
    return {
      verb: isRunning ? "Running" : "Ran",
      target,
      meta: errorMeta,
      monoTarget: Boolean(command),
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: false,
    };
  }

  if (presentation.family === "write") {
    const filePath = firstString(args.file_path, args.path);
    const target = filePath ? compactFilename(filePath) : presentation.summary;
    const added = presentation.diff?.additions;
    return {
      verb: isRunning ? "Writing" : "Write",
      target,
      meta: errorMeta ?? (added && added > 0 ? `+${added}` : presentation.meta),
      monoTarget: false,
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: false,
    };
  }

  if (presentation.family === "edit") {
    const filePath = firstString(args.file_path, args.path);
    const target = filePath ? compactFilename(filePath) : presentation.summary;
    const diff = presentation.diff;
    let meta = presentation.meta;
    if (diff && (diff.additions > 0 || diff.deletions > 0)) {
      const parts: string[] = [];
      if (diff.additions > 0) parts.push(`+${diff.additions}`);
      if (diff.deletions > 0) parts.push(`-${diff.deletions}`);
      meta = parts.join(" ");
    }
    return {
      verb: isRunning ? "Editing" : "Edit",
      target,
      meta: errorMeta ?? meta,
      monoTarget: false,
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: false,
    };
  }

  if (presentation.family === "delegated" || normalized === "spawn_agent") {
    const outputName = (() => {
      if (!toolCall.output) return undefined;
      try {
        const parsed = JSON.parse(toolCall.output) as Record<string, unknown>;
        const inner = (parsed.data ?? parsed.result ?? parsed) as Record<string, unknown>;
        return firstString(inner.name);
      } catch {
        return undefined;
      }
    })();
    const task = firstString(
      args.name,
      outputName,
      toolCall.delegated?.name,
      args.description,
      args.task,
      args.instructions,
      args.prompt,
    );
    const childSessionId = extractChildSessionId(toolCall);
    const toolCount = extractAgentToolCallsCount(toolCall);
    const metaParts: string[] = [];
    if (isRunning) {
      metaParts.push("running");
    } else if (isError) {
      metaParts.push(extractShortErrorReason(toolCall) ?? "failed");
    }
    if (toolCount && toolCount > 0) {
      metaParts.push(`${toolCount} ${toolCount === 1 ? "tool" : "tools"}`);
    }
    return {
      verb: "Agent",
      target: task || presentation.summary || presentation.label,
      meta: metaParts.length > 0 ? metaParts.join(" · ") : undefined,
      monoTarget: false,
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: true,
      childSessionId,
    };
  }

  if (normalized === "web_search") {
    const query = firstString(args.query, args.q) ?? presentation.summary;
    return {
      verb: isRunning ? "Searching" : "Searched",
      target: query,
      meta: errorMeta,
      monoTarget: false,
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: false,
    };
  }

  if (normalized === "web_fetch") {
    const url = firstString(args.url) ?? presentation.summary;
    return {
      verb: isRunning ? "Fetching" : "Fetched",
      target: url,
      meta: errorMeta,
      monoTarget: false,
      isError,
      isPolicyRedirect,
      isRunning,
      isAgent: false,
    };
  }

  if (normalized === "tool_search") {
    const action = firstString(args.action)?.toLowerCase();
    const targetTool = firstString(args.tool, args.name);
    if (action === "execute" && targetTool) {
      const innerArgs =
        args.arguments && typeof args.arguments === "object"
          ? (args.arguments as Record<string, unknown>)
          : {};
      const innerAction = firstString(innerArgs.action);
      const innerDetail = firstString(
        innerArgs.pattern,
        innerArgs.query,
        innerArgs.url,
        innerArgs.path,
        innerArgs.file_path,
        innerArgs.port !== undefined ? `port ${innerArgs.port}` : undefined,
      );
      const target = [innerAction, innerDetail].filter(Boolean).join(" ") || targetTool;
      return {
        verb: formatToolLabel(targetTool),
        target,
        meta: errorMeta ?? presentation.meta,
        monoTarget: Boolean(innerDetail),
        isError,
        isPolicyRedirect,
        isRunning,
        isAgent: false,
      };
    }
  }

  return {
    verb: formatToolLabel(toolCall.name),
    target: presentation.summary,
    meta: errorMeta ?? presentation.meta,
    monoTarget: false,
    isError,
    isPolicyRedirect,
    isRunning,
    isAgent: false,
  };
}

function runningTitleForTool(toolCall: ToolCall): string {
  const line = formatAmpToolStepLine(toolCall, true);
  const normalized = toolCall.name.toLowerCase();
  if (normalized === "read") return line.target ? `Reading ${line.target}` : "Reading file";
  if (normalized === "grep" || normalized === "search") {
    return line.target ? `Searching ${line.target}` : "Searching codebase";
  }
  if (normalized === "glob" || normalized === "ls" || normalized === "list" || normalized === "list_files") {
    return line.target ? `Listing ${line.target}` : "Listing files";
  }
  if (normalized === "write") return line.target ? `Writing ${line.target}` : "Writing file";
  if (normalized === "edit" || normalized === "apply_patch" || normalized === "multiedit" || normalized === "multi_edit") {
    return line.target ? `Editing ${line.target}` : "Editing file";
  }
  if (normalized === "bash") {
    const description = firstString(toolCall.arguments?.description);
    if (description) {
      const clean = collapseCommand(description);
      return clean.length > 52 ? `${clean.slice(0, 51)}…` : clean;
    }
    const shortCmd = line.target.length > 42 ? `${line.target.slice(0, 41)}…` : line.target;
    return shortCmd ? `Running ${shortCmd}` : "Running command";
  }
  if (line.isAgent) return line.target ? `Running agent: ${line.target}` : "Running subagent";
  return line.target ? `${line.verb} ${line.target}` : line.verb;
}

function deriveNaturalSettledTitle(toolCalls: ToolCall[]): string {
  if (toolCalls.length === 0) return "Thought";
  if (toolCalls.length === 1) {
    const single = toolCalls[0]!;
    const description =
      single.name.toLowerCase() === "bash"
        ? firstString(single.arguments?.description)
        : undefined;
    if (description) {
      const clean = collapseCommand(description);
      return clean.length > 56 ? `${clean.slice(0, 55)}…` : clean;
    }
    const line = formatAmpToolStepLine(single, false);
    const target = line.target.length > 48 ? `${line.target.slice(0, 47)}…` : line.target;
    return target ? `${line.verb} ${target}` : line.verb;
  }

  const readFiles = new Set<string>();
  const modifiedFiles = new Set<string>();
  let searchCount = 0;
  let bashCount = 0;
  let agentCount = 0;

  for (const tc of toolCalls) {
    const p = presentTool(tc);
    const args = tc.arguments ?? {};
    const filePath = firstString(args.file_path, args.path);
    if (p.family === "read") {
      readFiles.add(filePath ? basenameOnly(filePath) : tc.id);
    } else if ((p.family === "write" || p.family === "edit") && tc.status !== "error") {
      modifiedFiles.add(filePath ? basenameOnly(filePath) : tc.id);
    } else if (p.family === "search" || p.family === "explore") {
      searchCount += 1;
    } else if (p.family === "bash") {
      bashCount += 1;
    } else if (p.family === "delegated" || tc.name.toLowerCase() === "spawn_agent") {
      agentCount += 1;
    }
  }

  // Mutations + optional verification / agents
  if (modifiedFiles.size > 0) {
    const fileList = [...modifiedFiles];
    const filePhrase =
      fileList.length === 1
        ? `Updated ${fileList[0]}`
        : fileList.length === 2
          ? `Updated ${fileList[0]} and ${fileList[1]}`
          : `Updated ${fileList.length} files`;
    if (bashCount > 0 && agentCount > 0) {
      return `${filePhrase}, ran checks with ${agentCount} ${agentCount === 1 ? "agent" : "agents"}`;
    }
    if (bashCount > 0) {
      return `${filePhrase} and ran ${bashCount === 1 ? "a check" : "checks"}`;
    }
    if (agentCount > 0) {
      return `${filePhrase} with ${agentCount} ${agentCount === 1 ? "agent" : "agents"}`;
    }
    return filePhrase;
  }

  // Pure agent delegation
  if (agentCount > 0 && bashCount === 0 && readFiles.size === 0 && searchCount === 0) {
    return agentCount === 1 ? "Ran 1 agent" : `Ran ${agentCount} agents`;
  }

  // Pure exploration (read / grep / glob / web)
  if (bashCount === 0 && agentCount === 0 && (readFiles.size > 0 || searchCount > 0)) {
    if (readFiles.size > 0 && searchCount > 0) {
      return `Explored ${readFiles.size} ${readFiles.size === 1 ? "file" : "files"} and ran ${searchCount} ${searchCount === 1 ? "search" : "searches"}`;
    }
    if (readFiles.size > 0) {
      return `Read ${readFiles.size} ${readFiles.size === 1 ? "file" : "files"}`;
    }
    return `Searched ${searchCount} ${searchCount === 1 ? "location" : "locations"}`;
  }

  // Pure commands
  if (bashCount === toolCalls.length) {
    return `Ran ${bashCount} commands`;
  }

  // Mixed commands + exploration / agents
  if (bashCount > 0 && agentCount > 0) {
    return `Ran ${agentCount} ${agentCount === 1 ? "agent" : "agents"} and ${bashCount} ${bashCount === 1 ? "command" : "commands"}`;
  }
  if (bashCount > 0 && (readFiles.size > 0 || searchCount > 0)) {
    return `Explored codebase and ran ${bashCount} ${bashCount === 1 ? "command" : "commands"}`;
  }

  return `Completed ${toolCalls.length} steps`;
}

/**
 * Derive the quiet single-line Amp accordion header for a work phase.
 */
export function summarizeWorkPhase(
  steps: ReadonlyArray<WorkPhaseStep>,
  isStreaming: boolean,
): WorkPhaseSummary {
  const toolCalls: ToolCall[] = [];
  const headings: string[] = [];
  let thoughtCount = 0;
  let errorCount = 0;
  let agentCount = 0;
  let runningTool: ToolCall | null = null;

  for (const step of steps) {
    if (step.kind === "thought") {
      thoughtCount += 1;
      if (step.heading) headings.push(step.heading);
      continue;
    }
    const tc = step.toolCall;
    toolCalls.push(tc);
    const p = presentTool(tc, { isStreaming });
    if (tc.status === "running") {
      runningTool = tc;
    } else if (tc.status === "error" && !p.isPolicyRedirect) {
      errorCount += 1;
    }
    if (p.family === "delegated" || tc.name.toLowerCase() === "spawn_agent") {
      agentCount += 1;
    }
  }

  const uniqueHeadings = [...new Set(headings)];
  const isRunning = Boolean(
    isStreaming && (runningTool !== null || (toolCalls.length === 0 && thoughtCount > 0)),
  );

  let title: string;
  let singleHeadingTitle: string | null = null;

  if (isRunning) {
    // While live, prefer the latest thinking heading if the last step is a
    // thought or if a heading directly precedes the running tool; otherwise
    // show the exact active tool verb.
    const lastStep = steps[steps.length - 1];
    if (lastStep?.kind === "thought" && lastStep.heading) {
      title = lastStep.heading;
    } else if (runningTool) {
      const latestHeading = headings[headings.length - 1];
      title = latestHeading ?? runningTitleForTool(runningTool);
    } else if (headings.length > 0) {
      title = headings[headings.length - 1]!;
    } else {
      title = "Thinking";
    }
    if (uniqueHeadings.length === 1 && title === uniqueHeadings[0]) {
      singleHeadingTitle = title;
    }
  } else if (toolCalls.length === 0) {
    // Pure thinking phase with no tools
    if (uniqueHeadings.length === 1) {
      title = uniqueHeadings[0]!;
      singleHeadingTitle = title;
    } else if (uniqueHeadings.length > 1) {
      title = uniqueHeadings[uniqueHeadings.length - 1]!;
    } else {
      title = "Thought";
    }
  } else if (uniqueHeadings.length === 1) {
    // Classic Amp single-phase match: e.g. `Building the one-click Mac update flow`
    title = uniqueHeadings[0]!;
    singleHeadingTitle = title;
  } else {
    // Multi-step work without a single governing heading: synthesize a crisp
    // action summary (`Updated 3 files and ran checks`).
    title = deriveNaturalSettledTitle(toolCalls);
  }

  return {
    title,
    isRunning,
    toolCount: toolCalls.length,
    thoughtCount,
    errorCount,
    agentCount,
    singleHeadingTitle,
  };
}
