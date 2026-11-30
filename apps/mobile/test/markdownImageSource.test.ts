import { resolveMarkdownImageTarget } from "../components/chat/markdownImageSource";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals<T>(actual: T, expected: T, message?: string): void {
  const a = JSON.stringify(actual);
  const b = JSON.stringify(expected);
  if (a !== b) {
    throw new Error(message ?? `Expected ${b}, got ${a}`);
  }
}

Deno.test("resolves sandbox: and file:// workspace images including GIFs and SVGs", () => {
  assertEquals(
    resolveMarkdownImageTarget(
      "sandbox:/mnt/data/Work/lantern-leap/gameplay-preview.gif",
    ),
    {
      kind: "workspace",
      path: "/mnt/data/Work/lantern-leap/gameplay-preview.gif",
      filename: "gameplay-preview.gif",
      mimeType: "image/gif",
      isSvg: false,
    },
  );

  assertEquals(
    resolveMarkdownImageTarget(
      "file:///mnt/data/Work/charts/architecture.svg?v=2",
    ),
    {
      kind: "workspace",
      path: "/mnt/data/Work/charts/architecture.svg",
      filename: "architecture.svg",
      mimeType: "image/svg+xml",
      isSvg: true,
    },
  );
});

Deno.test("resolves absolute and relative workspace image paths", () => {
  assertEquals(
    resolveMarkdownImageTarget("/mnt/data/Work/demo/shot%201.png"),
    {
      kind: "workspace",
      path: "/mnt/data/Work/demo/shot 1.png",
      filename: "shot 1.png",
      mimeType: "image/png",
      isSvg: false,
    },
  );

  assertEquals(
    resolveMarkdownImageTarget("./gameplay-preview.gif", "/mnt/data/Work/lantern-leap/"),
    {
      kind: "workspace",
      path: "/mnt/data/Work/lantern-leap/gameplay-preview.gif",
      filename: "gameplay-preview.gif",
      mimeType: "image/gif",
      isSvg: false,
    },
  );
});

Deno.test("preserves https and data URLs as external targets", () => {
  assertEquals(
    resolveMarkdownImageTarget("https://example.com/preview.webp"),
    {
      kind: "external",
      uri: "https://example.com/preview.webp",
    },
  );

  assertEquals(
    resolveMarkdownImageTarget("data:image/png;base64,AAAA"),
    {
      kind: "external",
      uri: "data:image/png;base64,AAAA",
    },
  );
});

Deno.test("rejects unsupported unknown URI schemes", () => {
  assertEquals(resolveMarkdownImageTarget("javascript:alert(1)"), null);
  assertEquals(resolveMarkdownImageTarget("   "), null);
});
