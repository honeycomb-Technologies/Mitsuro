import { parseWorkspaceFileLink } from "../artifacts/artifactModel";

export type ResolvedMarkdownImageTarget =
  | {
      kind: "external";
      uri: string;
    }
  | {
      kind: "workspace";
      path: string;
      filename: string;
      mimeType: string;
      isSvg: boolean;
    };

const EXTERNAL_SCHEME_RE = /^(?:https?:|data:|blob:)/i;
const UNKNOWN_SCHEME_RE = /^[a-z][a-z0-9+.-]*:/i;

const IMAGE_MIME_BY_EXT: Record<string, string> = {
  gif: "image/gif",
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  webp: "image/webp",
  avif: "image/avif",
  bmp: "image/bmp",
  ico: "image/x-icon",
  svg: "image/svg+xml",
};

function fileExtension(path: string): string {
  const base = path.split("/").pop() ?? path;
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || dot === base.length - 1) return "";
  return base.slice(dot + 1).toLowerCase();
}

function fileBasename(path: string): string {
  const normalized = path.replace(/\\/g, "/").replace(/\/+$/, "");
  return normalized.split("/").pop() || path;
}

function stripQueryAndHash(raw: string): string {
  const trimmed = raw.split(/[?#]/, 1)[0] ?? "";
  try {
    return decodeURIComponent(trimmed);
  } catch {
    return trimmed;
  }
}

function joinWorkspacePath(workspaceDir: string, relativePath: string): string {
  const cleanDir = workspaceDir.replace(/\\/g, "/").replace(/\/+$/, "");
  const cleanRel = relativePath.replace(/\\/g, "/").replace(/^\.\//, "");
  if (!cleanDir) return cleanRel;
  return `${cleanDir}/${cleanRel}`;
}

/**
 * Resolve a Markdown image target into either a direct external/data URI
 * or a workspace path that must be fetched from the connected Mitsuro server.
 */
export function resolveMarkdownImageTarget(
  rawUri: string,
  workspaceDir?: string | null,
): ResolvedMarkdownImageTarget | null {
  const trimmed = rawUri.trim();
  if (!trimmed) return null;

  if (EXTERNAL_SCHEME_RE.test(trimmed)) {
    return { kind: "external", uri: trimmed };
  }

  let workspacePath = parseWorkspaceFileLink(trimmed);
  if (!workspacePath) {
    if (trimmed.startsWith("/")) {
      workspacePath = stripQueryAndHash(trimmed);
    } else if (!UNKNOWN_SCHEME_RE.test(trimmed)) {
      const cleanRel = stripQueryAndHash(trimmed);
      if (!cleanRel) return null;
      workspacePath = workspaceDir?.trim()
        ? joinWorkspacePath(workspaceDir.trim(), cleanRel)
        : cleanRel;
    } else {
      return null;
    }
  }

  if (!workspacePath) return null;
  const ext = fileExtension(workspacePath);
  const mimeType = IMAGE_MIME_BY_EXT[ext] ?? "image/png";
  return {
    kind: "workspace",
    path: workspacePath,
    filename: fileBasename(workspacePath),
    mimeType,
    isSvg: ext === "svg",
  };
}
