import {
  artifactKindLabel,
  artifactSupportsPreview,
  buildArtifactPreviewHtml,
  buildArtifactViewerUrl,
  buildWorkspaceFileArtifact,
  classifyArtifactContent,
  extractInlineArtifacts,
  extractSessionArtifacts,
  formatArtifactByteSize,
  isWorkspaceApkPath,
  isWorkspaceCsvPath,
  isWorkspaceImagePath,
  isWorkspaceVideoPath,
  matchesArtifactFilter,
  parseWorkspaceFileLink,
  reportSummaryToArtifact,
  reportToArtifact,
} from "../components/artifacts/artifactModel.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

Deno.test("classifies HTML, SVG, Mermaid, JSON, code, and markdown documents", () => {
  const html = classifyArtifactContent("<!doctype html><html><body>Hi</body></html>");
  assert(html.kind === "html" && html.language === "html", "should detect raw HTML document");

  const svg = classifyArtifactContent('<svg viewBox="0 0 10 10"><circle cx="5" cy="5" r="4"/></svg>');
  assert(svg.kind === "svg" && svg.language === "svg", "should detect raw SVG");

  const diagram = classifyArtifactContent("```mermaid\ngraph TD\nA --> B\n```");
  assert(diagram.kind === "diagram" && diagram.language === "mermaid", "should unwrap fenced mermaid");
  assert(diagram.body.includes("A --> B"), "should unwrap mermaid body");

  const json = classifyArtifactContent('{"status":"ok","items":[1,2,3]}');
  assert(json.kind === "json", "should detect valid JSON payload");

  const ts = classifyArtifactContent("export const x = 1;", "typescript");
  assert(ts.kind === "code" && ts.language === "typescript", "should detect typed code artifact");

  const md = classifyArtifactContent("# Architecture Notes\n\nSummary paragraph.");
  assert(md.kind === "document" && md.language === "markdown", "should default prose to markdown document");
});

Deno.test("extracts inline interactive and substantial code artifacts from assistant messages", () => {
  const longTs = Array.from({ length: 16 }, (_, idx) => `const line${idx} = ${idx};`).join("\n");
  const markdown = [
    "## Hero Card",
    "```html",
    "<section><h1>Hello</h1></section>",
    "```",
    "",
    "Tiny snippet that should stay inline:",
    "```ts",
    "const a = 1;",
    "```",
    "",
    "```svg",
    '<svg viewBox="0 0 24 24"><path d="M0 0h24v24H0z"/></svg>',
    "```",
    "",
    "```mermaid",
    "flowchart LR",
    "  Client[Expo Client] -->|SSE| Server[Mitsuro Server]",
    "```",
    "",
    "```typescript",
    "// src/widget.ts",
    longTs,
    "```",
  ].join("\n");

  const artifacts = extractInlineArtifacts(markdown, "msg-1", "2026-11-28T00:00:00Z");
  assert(artifacts.length === 4, `expected 4 artifacts, got ${artifacts.length}`);
  assert(artifacts[0]!.kind === "html" && artifacts[0]!.title === "Hero Card", "HTML artifact uses preceding heading");
  assert(artifacts[1]!.kind === "svg", "SVG block becomes visual artifact");
  assert(artifacts[2]!.kind === "diagram", "Mermaid block becomes diagram artifact");
  assert(
    artifacts[3]!.kind === "code" && artifacts[3]!.title === "src/widget.ts",
    "Substantial code block infers filename title",
  );
});

Deno.test("builds offline preview HTML for HTML, SVG, and Mermaid diagrams", () => {
  const svgHtml = buildArtifactPreviewHtml(
    { kind: "svg", title: "Star", content: "<svg><circle r='5'/></svg>" },
    "dark",
  );
  assert(svgHtml.includes("#0e0e11") && svgHtml.includes("<svg><circle r='5'/></svg>"), "SVG wraps with graphite theme");

  const diagramHtml = buildArtifactPreviewHtml(
    {
      kind: "diagram",
      title: "Flow",
      content: "flowchart TD\n  A[User] -->|prompt| B[Agent]\n  B --> C[Artifact]",
    },
    "light",
  );
  assert(diagramHtml.includes("User") && diagramHtml.includes("Agent"), "Mermaid preview renders parsed nodes");
  assert(diagramHtml.includes("prompt"), "Mermaid preview renders edge labels");
  assert(!diagramHtml.includes("https://"), "Offline preview must not load remote scripts");
});

Deno.test("maps server reports and filter pills consistently", () => {
  const summary = reportSummaryToArtifact({
    id: "rep-1",
    title: "System Topology",
    summary: "Mermaid architecture overview",
    tags: ["mermaid", "architecture"],
    created_at: "2026-11-28T00:00:00Z",
    project_dir: "/home/burgess/Work/Mitsuro",
  });
  assert(summary.kind === "diagram", "mermaid tag maps summary to diagram kind");
  assert(matchesArtifactFilter(summary.kind, "visual"), "diagram matches Visuals filter");
  assert(artifactSupportsPreview(summary.kind), "diagram supports preview");
  assert(artifactKindLabel(summary.kind, summary.language) === "Diagram", "diagram kind label");

  const full = reportToArtifact({
    id: "rep-2",
    session_id: "sess-1",
    title: "Status Page",
    summary: "Interactive status dashboard",
    content: "```html\n<main><h1>Healthy</h1></main>\n```",
    tags: ["status"],
    sources: [],
    created_at: "2026-11-28T00:00:00Z",
    project_dir: undefined,
  });
  assert(full.kind === "html" && full.content.includes("<h1>Healthy</h1>"), "unwraps fenced HTML report");
  assert(matchesArtifactFilter(full.kind, "html"), "HTML matches HTML filter");
});

Deno.test("parses sandbox and file links and extracts write-tool artifacts", () => {
  assert(
    parseWorkspaceFileLink("sandbox:/mnt/data/Work/Mitsuro/mouse-pong.html") ===
      "/mnt/data/Work/Mitsuro/mouse-pong.html",
    "sandbox:/ link resolves to absolute path",
  );
  assert(
    parseWorkspaceFileLink("file:///mnt/data/Work/Mitsuro/my%20game.html") ===
      "/mnt/data/Work/Mitsuro/my game.html",
    "file:/// link decodes URI path",
  );
  assert(
    parseWorkspaceFileLink("https://example.com/pong") === null,
    "HTTP links remain external",
  );
  assert(
    parseWorkspaceFileLink(
      "reviews/v0.40-resume/README.md",
      "/mnt/data/Work/Games/sd-prototype",
    ) === "/mnt/data/Work/Games/sd-prototype/reviews/v0.40-resume/README.md",
    "relative workspace markdown links resolve against workingDir",
  );
  assert(
    parseWorkspaceFileLink(
      "./reviews/v0.40-resume/field-views.jpg",
      "/mnt/data/Work/Games/sd-prototype/",
    ) === "/mnt/data/Work/Games/sd-prototype/reviews/v0.40-resume/field-views.jpg",
    "relative workspace image links resolve against workingDir",
  );
  assert(
    parseWorkspaceFileLink("../secret.txt", "/mnt/data/Work/Games/sd-prototype") === null,
    "parent traversal links are rejected",
  );
  assert(
    isWorkspaceImagePath("/mnt/data/Work/Games/sd-prototype/reviews/v0.40-resume/field-views.jpg") === true,
    "jpg workspace links are classified as images",
  );
  assert(
    isWorkspaceImagePath("/mnt/data/Work/Games/sd-prototype/reviews/v0.40-resume/README.md") === false,
    "markdown links stay document artifacts",
  );

  const fileArtifact = buildWorkspaceFileArtifact(
    "/mnt/data/Work/Mitsuro/mouse-pong.html",
    "<!doctype html><html><head><title>Afterhours • Mouse Pong</title></head><body></body></html>",
  );
  assert(
    fileArtifact.kind === "html" && fileArtifact.title === "Afterhours • Mouse Pong",
    "workspace HTML file infers title and HTML kind",
  );

  const extracted = extractSessionArtifacts([
    {
      id: "m-1",
      role: "assistant",
      content: "Open Mouse Pong in your browser.",
      toolCalls: [
        {
          id: "tc-1",
          name: "write",
          status: "error",
          arguments: { path: "/mnt/data/mouse-pong.html", content: "<html>bad</html>" },
        },
        {
          id: "tc-2",
          name: "write",
          status: "success",
          arguments: {
            path: "/mnt/data/Work/Mitsuro/mouse-pong.html",
            content:
              "<!doctype html><html><head><title>Afterhours • Mouse Pong</title></head><body><canvas></canvas></body></html>",
          },
        },
      ],
    },
  ]);
  assert(extracted.length === 1, `expected 1 successful write artifact, got ${extracted.length}`);
  assert(
    extracted[0]!.kind === "html" && extracted[0]!.title === "Afterhours • Mouse Pong",
    "extracts successful write tool HTML artifact and skips errored write",
  );
});

Deno.test("classifies workspace videos, PDFs, CSV tables, and Godot code files for in-app viewers", () => {
  assert(isWorkspaceVideoPath("reviews/terrace-district-walk.mp4"), "mp4 is recognized as video");
  assert(isWorkspaceVideoPath("clip.webm"), "webm is recognized as video");
  assert(isWorkspaceCsvPath("reviews/shots.csv"), "csv is recognized as csv");
  assert(artifactSupportsPreview("video"), "video supports in-app preview");
  assert(matchesArtifactFilter("video", "visual"), "video appears under Visuals filter");
  assert(artifactKindLabel("video") === "Video", "video label is Video");
  assert(artifactKindLabel("document", "csv") === "CSV", "csv label is CSV");

  assert(
    buildArtifactViewerUrl("https://honey.local/api/files/view/pv_1/walk.mp4", "video") ===
      "https://honey.local/api/files/view/pv_1/walk.mp4?viewer=video",
    "video preview URL appends viewer=video",
  );
  assert(
    buildArtifactViewerUrl("https://honey.local/api/files/view/pv_1/book.pdf", "pdf") ===
      "https://honey.local/api/files/view/pv_1/book.pdf?viewer=pdf",
    "pdf preview URL appends viewer=pdf",
  );

  const gdArtifact = buildWorkspaceFileArtifact("scripts/terrace.gd", "extends Node3D\nfunc _ready(): pass\n");
  assert(
    gdArtifact.kind === "code" && gdArtifact.language === "gdscript",
    ".gd files classify as gdscript code instead of markdown",
  );

  const csvArtifact = buildWorkspaceFileArtifact("reviews/metrics.csv", "route,shots\nr01,12\n");
  assert(
    csvArtifact.kind === "document" && csvArtifact.language === "csv",
    ".csv files preserve csv language for table rendering",
  );

  const linked = extractSessionArtifacts(
    [
      {
        id: "m-media",
        role: "assistant",
        content:
          "[Watch the walking video](reviews/terrace-district-walk.mp4) and [shot metrics](reviews/shots.csv)",
      },
    ],
    "/mnt/data/Work/Games/sd-prototype",
  );
  assert(linked.length === 2, `expected 2 linked media/csv artifacts, got ${linked.length}`);
  assert(linked[0]!.kind === "video", "mp4 markdown link extracts as video artifact");
  assert(
    linked[1]!.kind === "document" && linked[1]!.language === "csv",
    "csv markdown link extracts as csv document artifact",
  );

  assert(isWorkspaceApkPath("apps/mobile/android/app/build/outputs/apk/release/app-release.apk"), "apk path recognized");
  assert(artifactKindLabel("apk") === "Android App", "apk label is Android App");
  assert(artifactSupportsPreview("apk"), "apk supports in-app transfer/install preview");
  assert(formatArtifactByteSize(173 * 1024 * 1024) === "173 MB", "formats MB cleanly");
  assert(formatArtifactByteSize(1.5 * 1024 * 1024 * 1024) === "1.5 GB", "formats GB cleanly");

  const apkLinked = extractSessionArtifacts(
    [
      {
        id: "m-apk",
        role: "assistant",
        content: "[Install Mitsuro Mobile Release](apps/mobile/android/app/build/outputs/apk/release/app-release.apk)",
      },
    ],
    "/home/burgess/Work/Mitsuro",
  );
  assert(apkLinked.length === 1 && apkLinked[0]!.kind === "apk", "extracts markdown apk link as apk artifact");
});
