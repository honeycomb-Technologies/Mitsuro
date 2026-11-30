import type { ChatMessage, Report, ReportSummary } from "@mitsuro/api";

export type ArtifactKind =
  | "document"
  | "html"
  | "pdf"
  | "video"
  | "apk"
  | "image"
  | "binary"
  | "svg"
  | "diagram"
  | "code"
  | "json";

export type ArtifactFilter = "all" | "document" | "html" | "code" | "visual";

export interface ArtifactItem {
  id: string;
  title: string;
  summary: string;
  kind: ArtifactKind;
  language: string | null;
  content: string;
  tags: string[];
  sources: string[];
  source: "saved" | "session";
  reportId?: string;
  projectDir?: string | null;
  workspacePath?: string;
  previewUrl?: string;
  downloadUrl?: string;
  allowedUrlPrefix?: string;
  sizeBytes?: number;
  createdAt: string;
  lineCount: number;
}

const HTML_LANGUAGES = new Set(["html", "htm"]);
const SVG_LANGUAGES = new Set(["svg", "image/svg+xml"]);
const DIAGRAM_LANGUAGES = new Set(["mermaid", "diagram"]);
const JSON_LANGUAGES = new Set(["json", "jsonc"]);
const DOC_LANGUAGES = new Set(["md", "markdown", "mdx", "txt", "text", "csv"]);
const MIN_CODE_ARTIFACT_LINES = 14;

const EXTENSION_LANGUAGE_MAP: Record<string, string> = {
  html: "html",
  htm: "html",
  svg: "svg",
  mmd: "mermaid",
  mermaid: "mermaid",
  json: "json",
  jsonc: "json",
  md: "markdown",
  markdown: "markdown",
  mdx: "markdown",
  txt: "markdown",
  csv: "csv",
  ts: "typescript",
  tsx: "tsx",
  js: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  jsx: "jsx",
  rs: "rust",
  py: "python",
  gd: "gdscript",
  gdshader: "glsl",
  tscn: "ini",
  tres: "ini",
  cfg: "ini",
  ini: "ini",
  css: "css",
  scss: "scss",
  sh: "bash",
  bash: "bash",
  zsh: "bash",
  sql: "sql",
  yml: "yaml",
  yaml: "yaml",
  toml: "toml",
  xml: "xml",
  go: "go",
  java: "java",
  kt: "kotlin",
  swift: "swift",
  c: "c",
  h: "c",
  cpp: "cpp",
  cc: "cpp",
  hpp: "cpp",
};

const WORKSPACE_IMAGE_EXTENSIONS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "avif",
  "bmp",
  "ico",
]);

const WORKSPACE_VIDEO_EXTENSIONS = new Set([
  "mp4",
  "webm",
  "mov",
  "m4v",
  "mkv",
]);

const WORKSPACE_BINARY_EXTENSIONS = new Set([
  "zip",
  "tar",
  "gz",
  "gzip",
  "tgz",
  "7z",
  "rar",
  "mp3",
  "wav",
  "ogg",
  "aab",
  "ipa",
  "dmg",
  "appimage",
  "deb",
  "exe",
  "msi",
  "iso",
  "pck",
  "bin",
]);

function filePathExtension(filePath: string): string {
  const withoutQueryOrHash = filePath.trim().split(/[?#]/, 1)[0] ?? "";
  const dot = withoutQueryOrHash.lastIndexOf(".");
  if (dot <= 0 || dot === withoutQueryOrHash.length - 1) return "";
  return withoutQueryOrHash.slice(dot + 1).toLowerCase();
}

export function isWorkspaceImagePath(filePath: string): boolean {
  return WORKSPACE_IMAGE_EXTENSIONS.has(filePathExtension(filePath));
}

export function isWorkspaceVideoPath(filePath: string): boolean {
  return WORKSPACE_VIDEO_EXTENSIONS.has(filePathExtension(filePath));
}

export function isWorkspaceApkPath(filePath: string): boolean {
  return filePathExtension(filePath) === "apk";
}

export function isWorkspacePdfPath(filePath: string): boolean {
  return filePathExtension(filePath) === "pdf";
}

export function isWorkspaceCsvPath(filePath: string): boolean {
  return filePathExtension(filePath) === "csv";
}

export function isWorkspaceHtmlPath(filePath: string): boolean {
  const ext = filePathExtension(filePath);
  return ext === "html" || ext === "htm";
}

export function isWorkspaceBinaryPath(filePath: string): boolean {
  return WORKSPACE_BINARY_EXTENSIONS.has(filePathExtension(filePath));
}

export function buildArtifactViewerUrl(
  previewUrl: string,
  kind: ArtifactKind,
): string {
  if (kind !== "video" && kind !== "pdf") {
    return previewUrl;
  }
  if (/[?&]viewer=/.test(previewUrl)) {
    return previewUrl;
  }
  const [withoutHash, hash] = previewUrl.split("#", 2);
  const sep = (withoutHash ?? previewUrl).includes("?") ? "&" : "?";
  const viewer = kind === "video" ? "video" : "pdf";
  return `${withoutHash ?? previewUrl}${sep}viewer=${viewer}${hash !== undefined ? `#${hash}` : ""}`;
}

export function formatArtifactByteSize(bytes?: number | null): string {
  if (!bytes || !Number.isFinite(bytes) || bytes <= 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1).replace(/\.0$/, "")} KB`;
  if (bytes < 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1).replace(/\.0$/, "")} MB`;
  }
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2).replace(/\.?0+$/, "")} GB`;
}

export function parseWorkspaceFileLink(
  rawUrl: string,
  workingDir?: string | null,
): string | null {
  const trimmed = rawUrl.trim();
  if (!trimmed) return null;

  let path: string | null = null;
  if (/^sandbox:/i.test(trimmed)) {
    const rest = trimmed.slice("sandbox:".length);
    if (rest.startsWith("///")) {
      path = `/${rest.slice(3).replace(/^\/+/, "")}`;
    } else if (rest.startsWith("//")) {
      path = `/${rest.slice(2).replace(/^\/+/, "")}`;
    } else {
      path = rest;
    }
  } else if (/^file:\/\//i.test(trimmed)) {
    const rest = trimmed.slice("file://".length);
    if (rest.startsWith("/")) {
      path = rest;
    } else if (rest.toLowerCase().startsWith("localhost/")) {
      path = `/${rest.slice("localhost/".length)}`;
    } else {
      return null;
    }
  } else if (workingDir && workingDir.trim().length > 0) {
    // Resolve clean relative workspace links like `reviews/v0.40-resume/README.md`
    // or `./field-views.jpg` against the active session's working directory.
    if (
      /^[a-z][a-z0-9+.-]*:/i.test(trimmed) ||
      trimmed.startsWith("//") ||
      trimmed.startsWith("#")
    ) {
      return null;
    }
    const cleanRel = trimmed.split(/[?#]/, 1)[0] ?? "";
    if (!cleanRel) return null;
    let decodedRel: string;
    try {
      decodedRel = decodeURIComponent(cleanRel);
    } catch {
      decodedRel = cleanRel;
    }
    if (decodedRel.startsWith("/")) {
      return decodedRel;
    }
    const normalizedRel = decodedRel.replace(/^\.\//, "");
    const segments = normalizedRel.split("/").filter(Boolean);
    if (segments.length === 0 || segments.some((seg) => seg === "..")) {
      return null;
    }
    const base = workingDir.trim().replace(/\/+$/, "");
    return `${base}/${segments.join("/")}`;
  } else {
    return null;
  }

  const withoutQueryOrHash = path.split(/[?#]/, 1)[0] ?? "";
  if (!withoutQueryOrHash) return null;
  try {
    return decodeURIComponent(withoutQueryOrHash);
  } catch {
    return withoutQueryOrHash;
  }
}

export function languageFromFilePath(filePath: string): string | null {
  const normalized = filePath.trim().replace(/\\/g, "/");
  const base = normalized.split("/").pop() ?? normalized;
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || dot === base.length - 1) return null;
  const ext = base.slice(dot + 1).toLowerCase();
  return EXTENSION_LANGUAGE_MAP[ext] ?? null;
}

function fileBasename(filePath: string): string {
  const normalized = filePath.trim().replace(/\\/g, "/").replace(/\/+$/, "");
  return normalized.split("/").pop() || filePath;
}

export function buildWorkspaceFileArtifact(
  filePath: string,
  content: string,
  createdAt = new Date().toISOString(),
  idPrefix = "file",
): ArtifactItem {
  const languageHint = languageFromFilePath(filePath);
  const classified = classifyArtifactContent(content, languageHint);
  const baseName = fileBasename(filePath);
  let title = baseName;
  if (classified.kind === "html" || classified.kind === "svg") {
    title = inferTitleFromHtmlOrSvg(classified.body, baseName);
  }
  const lineCount = countLines(classified.body);
  const tags = Array.from(
    new Set(
      [classified.language ?? classified.kind, baseName].filter(
        (tag): tag is string => Boolean(tag),
      ),
    ),
  );

  return {
    id: `${idPrefix}:${filePath}`,
    title,
    summary: baseName === title ? `${lineCount} lines` : `${baseName} · ${lineCount} lines`,
    kind: classified.kind,
    language: classified.language,
    content: classified.body,
    tags,
    sources: [filePath],
    source: "session",
    createdAt,
    lineCount,
  };
}

export function artifactKindLabel(kind: ArtifactKind, language?: string | null): string {
  switch (kind) {
    case "html":
      return "HTML";
    case "pdf":
      return "PDF";
    case "video":
      return "Video";
    case "apk":
      return "Android App";
    case "image":
      return "Image";
    case "binary":
      return language ? language.toUpperCase() : "File";
    case "svg":
      return "SVG";
    case "diagram":
      return "Diagram";
    case "json":
      return "JSON";
    case "code":
      return language ? language.toUpperCase() : "Code";
    case "document":
    default:
      return language?.toLowerCase() === "csv" ? "CSV" : "Markdown";
  }
}

export function artifactSupportsPreview(kind: ArtifactKind): boolean {
  return (
    kind === "html" ||
    kind === "pdf" ||
    kind === "video" ||
    kind === "apk" ||
    kind === "image" ||
    kind === "binary" ||
    kind === "svg" ||
    kind === "diagram" ||
    kind === "document"
  );
}

export function matchesArtifactFilter(
  kind: ArtifactKind,
  filter: ArtifactFilter,
): boolean {
  switch (filter) {
    case "all":
      return true;
    case "document":
      return kind === "document" || kind === "pdf";
    case "html":
      return kind === "html";
    case "code":
      return kind === "code" || kind === "json";
    case "visual":
      return kind === "svg" || kind === "diagram" || kind === "image" || kind === "video";
  }
}

function normalizeLanguage(raw?: string | null): string | null {
  if (!raw) return null;
  const token = raw.trim().split(/\s+/, 1)[0]?.toLowerCase() ?? "";
  return token || null;
}

function unwrapSingleFencedBlock(
  raw: string,
): { language: string | null; body: string } | null {
  const trimmed = raw.trim();
  const match = trimmed.match(/^(`{3,}|~{3,})([^\n]*)\n([\s\S]*?)\n\1\s*$/);
  if (!match) return null;
  return {
    language: normalizeLanguage(match[2]),
    body: match[3] ?? "",
  };
}

export function classifyArtifactContent(
  rawContent: string,
  languageHint?: string | null,
  tags: string[] = [],
): { kind: ArtifactKind; language: string | null; body: string } {
  const normalizedHint = normalizeLanguage(languageHint);
  const singleFence = unwrapSingleFencedBlock(rawContent);
  const language = normalizedHint ?? singleFence?.language ?? null;
  const body = singleFence ? singleFence.body : rawContent;
  const trimmed = body.trim();
  const lowerTags = tags.map((tag) => tag.trim().toLowerCase());

  if (
    (language && HTML_LANGUAGES.has(language)) ||
    lowerTags.includes("html") ||
    /^<!doctype\s+html/i.test(trimmed) ||
    (/^<html[\s>]/i.test(trimmed) && /<\/html>\s*$/i.test(trimmed))
  ) {
    return { kind: "html", language: "html", body };
  }

  if (
    (language && SVG_LANGUAGES.has(language)) ||
    lowerTags.includes("svg") ||
    (/^<svg[\s>]/i.test(trimmed) && /<\/svg>\s*$/i.test(trimmed))
  ) {
    return { kind: "svg", language: "svg", body };
  }

  if (
    (language && DIAGRAM_LANGUAGES.has(language)) ||
    lowerTags.includes("mermaid") ||
    lowerTags.includes("diagram")
  ) {
    return { kind: "diagram", language: "mermaid", body };
  }

  if (language && JSON_LANGUAGES.has(language)) {
    return { kind: "json", language: "json", body };
  }

  if (
    (trimmed.startsWith("{") && trimmed.endsWith("}")) ||
    (trimmed.startsWith("[") && trimmed.endsWith("]"))
  ) {
    try {
      JSON.parse(trimmed);
      return { kind: "json", language: "json", body };
    } catch {
      // Fall through to prose/code classification.
    }
  }

  if (language && !DOC_LANGUAGES.has(language)) {
    return { kind: "code", language, body };
  }

  if (singleFence && singleFence.language && !DOC_LANGUAGES.has(singleFence.language)) {
    return { kind: "code", language: singleFence.language, body };
  }

  if (language === "csv") {
    return { kind: "document", language: "csv", body: rawContent };
  }

  return { kind: "document", language: "markdown", body: rawContent };
}

function inferTitleFromHtmlOrSvg(body: string, fallback: string): string {
  const titleMatch = body.match(/<title[^>]*>([^<]+)<\/title>/i);
  if (titleMatch?.[1]?.trim()) {
    return titleMatch[1].trim().slice(0, 72);
  }
  const h1Match = body.match(/<h1[^>]*>([^<]+)<\/h1>/i);
  if (h1Match?.[1]?.trim()) {
    return h1Match[1].trim().slice(0, 72);
  }
  return fallback;
}

function inferTitleFromPrecedingHeading(
  markdownBeforeFence: string,
): string | null {
  const lines = markdownBeforeFence.trimEnd().split("\n");
  for (let index = lines.length - 1; index >= Math.max(0, lines.length - 4); index -= 1) {
    const line = lines[index]?.trim() ?? "";
    if (!line) continue;
    const heading = line.match(/^#{1,4}\s+(.+)$/);
    if (heading?.[1]?.trim()) {
      return heading[1].replace(/[*`]/g, "").trim().slice(0, 72);
    }
    const boldTitle = line.match(/^\*\*([^*]{3,64})\*\*:?$/);
    if (boldTitle?.[1]?.trim()) {
      return boldTitle[1].trim();
    }
    break;
  }
  return null;
}

function inferTitleFromCode(body: string, language: string | null): string {
  const firstLine = body.split("\n")[0]?.trim() ?? "";
  const fileComment = firstLine.match(
    /^(?:\/\/|#|\/\*|<!--)\s*([A-Za-z0-9._/-]+\.[A-Za-z0-9]{1,8})/,
  );
  if (fileComment?.[1]) {
    return fileComment[1];
  }
  const symbol = body.match(
    /(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:function|class|interface|type|struct|enum|fn|def|const)\s+([A-Za-z_][A-Za-z0-9_]*)/,
  );
  if (symbol?.[1]) {
    return `${symbol[1]}${language ? ` (${language})` : ""}`;
  }
  return language ? `${language.toUpperCase()} Snippet` : "Code Artifact";
}

function countLines(text: string): number {
  if (!text) return 0;
  return text.split("\n").length;
}

function summarizeBody(_kind: ArtifactKind, body: string, _language: string | null): string {
  const lines = countLines(body);
  return `${lines} ${lines === 1 ? "line" : "lines"}`;
}

export function extractInlineArtifacts(
  markdown: string,
  messageId: string,
  createdAt = new Date().toISOString(),
): ArtifactItem[] {
  if (!markdown || !markdown.includes("```")) {
    return [];
  }

  const artifacts: ArtifactItem[] = [];
  const fenceRegex = /```([^\n]*)\n([\s\S]*?)```/g;
  let match: RegExpExecArray | null;
  let blockIndex = 0;

  while ((match = fenceRegex.exec(markdown)) !== null) {
    const info = match[1]?.trim() ?? "";
    const body = (match[2] ?? "").replace(/\n$/, "");
    if (!body.trim()) continue;

    const language = normalizeLanguage(info);
    const classified = classifyArtifactContent(body, language);
    const lineCount = countLines(classified.body);

    const isInteractiveKind =
      classified.kind === "html" ||
      classified.kind === "svg" ||
      classified.kind === "diagram";
    const isExplicitArtifact = /\bartifact\b/i.test(info);
    const isSubstantialCode =
      (classified.kind === "code" || classified.kind === "json") &&
      lineCount >= MIN_CODE_ARTIFACT_LINES;

    if (!isInteractiveKind && !isExplicitArtifact && !isSubstantialCode) {
      continue;
    }

    const beforeFence = markdown.slice(0, match.index);
    const headingTitle = inferTitleFromPrecedingHeading(beforeFence);
    let title = headingTitle ?? "";
    if (!title) {
      if (classified.kind === "html") {
        title = inferTitleFromHtmlOrSvg(classified.body, "Interactive HTML");
      } else if (classified.kind === "svg") {
        title = inferTitleFromHtmlOrSvg(classified.body, "SVG Graphic");
      } else if (classified.kind === "diagram") {
        title = "Architecture Diagram";
      } else {
        title = inferTitleFromCode(classified.body, classified.language);
      }
    }

    artifacts.push({
      id: `session:${messageId}:${blockIndex}`,
      title,
      summary: summarizeBody(classified.kind, classified.body, classified.language),
      kind: classified.kind,
      language: classified.language,
      content: classified.body,
      tags: classified.language ? [classified.language] : [classified.kind],
      sources: [],
      source: "session",
      createdAt,
      lineCount,
    });
    blockIndex += 1;
  }

  return artifacts;
}

function extractLinkedWorkspaceArtifacts(
  markdown: string,
  messageId: string,
  workingDir?: string | null,
  createdAt = new Date().toISOString(),
): ArtifactItem[] {
  if (!markdown || !markdown.includes("](")) return [];
  const artifacts: ArtifactItem[] = [];
  const seenPaths = new Set<string>();
  // Match Markdown links `[label](href)` (including `![alt](href)`).
  const linkRegex = /!?\[([^\]\n]{1,140})\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g;
  let match: RegExpExecArray | null;
  let idx = 0;

  while ((match = linkRegex.exec(markdown)) !== null) {
    const rawLabel = (match[1] ?? "").replace(/[*_`]/g, "").trim();
    const rawHref = (match[2] ?? "").trim();
    if (!rawHref) continue;

    const workspacePath = parseWorkspaceFileLink(rawHref, workingDir);
    if (!workspacePath || seenPaths.has(workspacePath)) continue;

    const ext = filePathExtension(workspacePath);
    let kind: ArtifactKind | null = null;
    let language: string | null = ext || null;
    if (isWorkspacePdfPath(workspacePath)) {
      kind = "pdf";
      language = "pdf";
    } else if (isWorkspaceVideoPath(workspacePath)) {
      kind = "video";
      language = ext || "mp4";
    } else if (isWorkspaceApkPath(workspacePath)) {
      kind = "apk";
      language = "apk";
    } else if (isWorkspaceHtmlPath(workspacePath)) {
      kind = "html";
      language = "html";
    } else if (isWorkspaceImagePath(workspacePath)) {
      kind = "image";
    } else if (ext === "svg") {
      kind = "svg";
      language = "svg";
    } else if (isWorkspaceCsvPath(workspacePath)) {
      kind = "document";
      language = "csv";
    } else if (isWorkspaceBinaryPath(workspacePath)) {
      kind = "binary";
    } else {
      continue;
    }

    seenPaths.add(workspacePath);
    const baseName = fileBasename(workspacePath);
    const title = rawLabel.length >= 3 ? rawLabel : baseName;
    artifacts.push({
      id: `link:${messageId}:${idx}:${workspacePath}`,
      title,
      summary: baseName,
      kind,
      language,
      content: "",
      tags: Array.from(new Set([kind, ext, baseName].filter(Boolean))),
      sources: [workspacePath],
      source: "session",
      workspacePath,
      createdAt,
      lineCount: 0,
    });
    idx += 1;
  }

  return artifacts;
}

export function extractSessionArtifacts(
  messages: ChatMessage[],
  workingDir?: string | null,
): ArtifactItem[] {
  const results: ArtifactItem[] = [];
  const seenWrittenPaths = new Set<string>();

  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index];
    if (!message || message.role !== "assistant") continue;

    if (message.content) {
      const linked = extractLinkedWorkspaceArtifacts(
        message.content,
        message.id,
        workingDir,
        new Date().toISOString(),
      );
      for (const item of linked) {
        if (item.workspacePath && seenWrittenPaths.has(item.workspacePath)) continue;
        if (item.workspacePath) seenWrittenPaths.add(item.workspacePath);
        results.push(item);
      }

      const found = extractInlineArtifacts(
        message.content,
        message.id,
        new Date().toISOString(),
      );
      for (let i = found.length - 1; i >= 0; i -= 1) {
        results.push(found[i]!);
      }
    }

    const toolCalls = message.toolCalls ?? [];
    for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
      const tc = toolCalls[i];
      if (!tc || tc.status === "error") continue;
      const toolName = tc.name.trim().toLowerCase();
      if (toolName !== "write" && toolName !== "write_file") continue;
      const args = tc.arguments;
      if (!args) continue;
      const rawPath =
        (typeof args.file_path === "string" && args.file_path.trim()) ||
        (typeof args.path === "string" && args.path.trim()) ||
        "";
      const rawContent = typeof args.content === "string" ? args.content : "";
      if (!rawPath || !rawContent.trim() || seenWrittenPaths.has(rawPath)) continue;

      const resolvedPath = parseWorkspaceFileLink(rawPath, workingDir) ?? rawPath;
      if (seenWrittenPaths.has(resolvedPath)) continue;

      const artifact = buildWorkspaceFileArtifact(
        rawPath,
        rawContent,
        new Date().toISOString(),
        `write:${message.id}:${tc.id}`,
      );
      artifact.workspacePath = resolvedPath;
      const isRichKind =
        artifact.kind === "html" ||
        artifact.kind === "svg" ||
        artifact.kind === "diagram" ||
        artifact.kind === "document";
      const isSubstantialCode =
        (artifact.kind === "code" || artifact.kind === "json") &&
        artifact.lineCount >= MIN_CODE_ARTIFACT_LINES;
      if (!isRichKind && !isSubstantialCode) continue;

      seenWrittenPaths.add(rawPath);
      seenWrittenPaths.add(resolvedPath);
      results.push(artifact);
    }
  }
  return results;
}

export function reportSummaryToArtifact(summary: ReportSummary): ArtifactItem {
  const lowerTags = (summary.tags ?? []).map((tag) => tag.toLowerCase());
  let kind: ArtifactKind = "document";
  let language: string | null = "markdown";
  if (lowerTags.includes("html")) {
    kind = "html";
    language = "html";
  } else if (lowerTags.includes("svg")) {
    kind = "svg";
    language = "svg";
  } else if (lowerTags.includes("mermaid") || lowerTags.includes("diagram")) {
    kind = "diagram";
    language = "mermaid";
  } else if (lowerTags.includes("json")) {
    kind = "json";
    language = "json";
  } else if (lowerTags.includes("code")) {
    kind = "code";
    language = null;
  }

  return {
    id: `report:${summary.id}`,
    title: summary.title || "Untitled Artifact",
    summary: summary.summary || "",
    kind,
    language,
    content: "",
    tags: summary.tags ?? [],
    sources: [],
    source: "saved",
    reportId: summary.id,
    projectDir: summary.project_dir ?? null,
    createdAt: summary.created_at,
    lineCount: 0,
  };
}

export function reportToArtifact(report: Report): ArtifactItem {
  const classified = classifyArtifactContent(report.content, null, report.tags);
  return {
    id: `report:${report.id}`,
    title: report.title || "Untitled Artifact",
    summary: report.summary || "",
    kind: classified.kind,
    language: classified.language,
    content: classified.body,
    tags: report.tags ?? [],
    sources: report.sources ?? [],
    source: "saved",
    reportId: report.id,
    projectDir: report.project_dir ?? null,
    createdAt: report.created_at,
    lineCount: countLines(classified.body),
  };
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function parseMermaidNodesAndEdges(source: string): {
  header: string;
  nodes: Array<{ id: string; label: string }>;
  edges: Array<{ from: string; to: string; label: string }>;
} {
  const lines = source
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("%%"));
  const header = lines[0] ?? "diagram";
  const nodeMap = new Map<string, string>();
  const edges: Array<{ from: string; to: string; label: string }> = [];

  const registerNode = (token: string): string => {
    const cleaned = token.trim().replace(/;$/, "");
    const labeled = cleaned.match(/^([A-Za-z0-9_.-]+)\s*(?:\[\"?([^\]]+?)\"?\]|\(\"?([^)]+?)\"?\)|\{\"?([^}]+?)\"?\})$/);
    if (labeled) {
      const id = labeled[1]!;
      const label = (labeled[2] ?? labeled[3] ?? labeled[4] ?? id).replace(/^["']|["']$/g, "");
      nodeMap.set(id, label);
      return id;
    }
    const id = cleaned.replace(/^["']|["']$/g, "");
    if (id && !nodeMap.has(id)) {
      nodeMap.set(id, id);
    }
    return id;
  };

  for (let i = 1; i < lines.length; i += 1) {
    const line = lines[i]!;
    if (/^(?:subgraph|end|classDef|class|style|direction|participant|actor)\b/i.test(line)) {
      const participant = line.match(/^(?:participant|actor)\s+([A-Za-z0-9_.-]+)(?:\s+as\s+(.+))?$/i);
      if (participant?.[1]) {
        nodeMap.set(participant[1], participant[2]?.trim() || participant[1]);
      }
      continue;
    }
    const arrowMatch = line.match(
      /^(.+?)\s*(?:-->|-.->|==>|-->>|->>|->|--)\s*(?:\|([^|]+)\|)?\s*(.+?)(?:\s*:\s*(.+))?$/,
    );
    if (arrowMatch) {
      const from = registerNode(arrowMatch[1]!);
      const to = registerNode(arrowMatch[3]!);
      const label = (arrowMatch[2] ?? arrowMatch[4] ?? "").trim();
      if (from && to) {
        edges.push({ from, to, label });
      }
    }
  }

  return {
    header,
    nodes: Array.from(nodeMap.entries()).map(([id, label]) => ({ id, label })),
    edges,
  };
}

/**
 * Build a self-contained offline-safe HTML document for WebView previewing
 * HTML, SVG, and Mermaid diagram artifacts without external network access.
 */
export function buildArtifactPreviewHtml(
  artifact: Pick<ArtifactItem, "kind" | "content" | "title">,
  scheme: "dark" | "light",
): string {
  const bg = scheme === "dark" ? "#0e0e11" : "#f6f3ee";
  const card = scheme === "dark" ? "#19181d" : "#ffffff";
  const fg = scheme === "dark" ? "#e8e5ea" : "#242326";
  const muted = scheme === "dark" ? "#9e98a3" : "#716d72";
  const border = scheme === "dark" ? "rgba(154,130,165,0.28)" : "rgba(36,35,38,0.16)";
  const accent = scheme === "dark" ? "#9d73ff" : "#75617e";

  if (artifact.kind === "html") {
    const trimmed = artifact.content.trim();
    if (/^<!doctype\s+html|^<html[\s>]/i.test(trimmed)) {
      return artifact.content;
    }
    return `<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<style>
  html, body { margin: 0; padding: 16px; background: ${bg}; color: ${fg}; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }
  * { box-sizing: border-box; }
</style>
</head>
<body>${artifact.content}</body>
</html>`;
  }

  if (artifact.kind === "svg") {
    const grid = scheme === "dark" ? "rgba(232,229,234,0.05)" : "rgba(36,35,38,0.05)";
    return `<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<style>
  * { box-sizing: border-box; }
  html, body {
    margin: 0; padding: 16px; width: 100%; min-height: 100vh;
    background-color: ${bg};
    background-image: radial-gradient(${grid} 1px, transparent 1px);
    background-size: 16px 16px;
    display: flex; align-items: center; justify-content: center;
  }
  .svg-stage {
    width: 100%; min-height: calc(100vh - 32px);
    display: flex; align-items: center; justify-content: center;
  }
  .svg-stage > svg {
    width: min(82vw, 380px);
    height: auto;
    max-width: 100%;
    max-height: 76vh;
    display: block;
  }
</style>
</head>
<body><div class="svg-stage">${artifact.content}</div></body>
</html>`;
  }

  // Offline-safe structured Mermaid diagram preview (zero external CDN scripts).
  const parsed = parseMermaidNodesAndEdges(artifact.content);
  const edgeRows = parsed.edges
    .map((edge) => {
      const fromLabel =
        parsed.nodes.find((n) => n.id === edge.from)?.label ?? edge.from;
      const toLabel =
        parsed.nodes.find((n) => n.id === edge.to)?.label ?? edge.to;
      return `<div class="flow-row">
        <div class="node">${escapeHtml(fromLabel)}</div>
        <div class="arrow">${edge.label ? `<span class="edge-label">${escapeHtml(edge.label)}</span>` : ""}<span>→</span></div>
        <div class="node">${escapeHtml(toLabel)}</div>
      </div>`;
    })
    .join("");
  const nodePills = parsed.nodes
    .map((node) => `<span class="pill">${escapeHtml(node.label)}</span>`)
    .join("");

  return `<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<style>
  * { box-sizing: border-box; }
  body { margin: 0; padding: 16px; background: ${bg}; color: ${fg}; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }
  .badge { display: inline-block; font-size: 11px; font-weight: 700; letter-spacing: 0.06em; text-transform: uppercase; color: ${accent}; background: rgba(157,115,255,0.14); border: 1px solid ${border}; padding: 4px 10px; border-radius: 999px; margin-bottom: 14px; }
  .flow { display: flex; flex-direction: column; gap: 10px; }
  .flow-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .node { background: ${card}; border: 1px solid ${border}; border-radius: 10px; padding: 8px 12px; font-size: 13px; font-weight: 600; color: ${fg}; }
  .arrow { display: flex; align-items: center; gap: 6px; color: ${accent}; font-weight: 700; font-size: 14px; }
  .edge-label { font-size: 11px; font-weight: 500; color: ${muted}; background: rgba(154,130,165,0.12); padding: 2px 7px; border-radius: 6px; }
  .pills { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 10px; }
  .pill { background: ${card}; border: 1px solid ${border}; border-radius: 10px; padding: 7px 11px; font-size: 13px; }
  pre { margin: 12px 0 0; padding: 12px; border-radius: 10px; background: ${card}; border: 1px solid ${border}; color: ${muted}; font-size: 12px; overflow-x: auto; }
</style>
</head>
<body>
  <div class="badge">${escapeHtml(parsed.header)}</div>
  ${edgeRows ? `<div class="flow">${edgeRows}</div>` : nodePills ? `<div class="pills">${nodePills}</div>` : `<pre>${escapeHtml(artifact.content)}</pre>`}
</body>
</html>`;
}
