import type { BrowserControlLease, BrowserSession } from "@mitsuro/api";
import {
  canAutoClaimBrowserControl,
  isLocalLeaseStale,
  resolveBrowserEmptyState,
  shouldPruneControlLease,
  withControlLease,
} from "../components/toolbox/atlasBrowserState.ts";
import { withBrowserStreamAuthQuery } from "../platform/browser-stream-auth.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
  readTextFile(path: URL): Promise<string>;
};

function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

Deno.test("Atlas keeps Browser control leases ephemeral and observer-safe", async () => {
  const source = await Deno.readTextFile(
    new URL("../components/toolbox/AtlasMobileSurface.tsx", import.meta.url),
  );

  assert(
    source.includes("useRef(new Map<string, BrowserControlLease>())") &&
      source.includes("takeBrowserControl(session.id, browserClientId)") &&
      source.includes("setInterval(() => void heartbeat(), 5_000)"),
    "Browser authority must remain in a mounted in-memory map and be acquired explicitly",
  );
  assert(
    source.includes(
      "'controller',\n          browserClientId,\n          selectedLease",
    ) &&
      source.includes("runBrowserActions(selected.id, selectedLease"),
    "controller heartbeats and actions must carry the acquired lease",
  );
  assert(
    source.includes("'viewer'") &&
      source.includes("Take control") &&
      source.includes("const mutate=(value)=>interactive&&send(value)"),
    "a client without authority must render an honest observer stream with an explicit takeover",
  );
  assert(
    source.includes("withBrowserStreamAuthQuery(url, serverToken)") &&
      !source.includes("console.log(serverToken)") &&
      !source.includes("JSON.stringify(serverToken)"),
    "Atlas must keep its browser-only WebSocket auth compatibility boundary explicit and private",
  );
});

Deno.test("Atlas stream auth preserves lease parameters and adds only its account token", () => {
  const controller = withBrowserStreamAuthQuery(
    "wss://mitsuro.test/api/browser/browser-1/stream?capability=controller&client_id=mobile-a&lease_token=opaque-lease",
    "  private-account-bearer  ",
  );
  const url = new URL(controller);
  assert(
    url.searchParams.get("capability") === "controller",
    "capability was lost",
  );
  assert(
    url.searchParams.get("client_id") === "mobile-a",
    "client identity was lost",
  );
  assert(
    url.searchParams.get("lease_token") === "opaque-lease",
    "lease was lost",
  );
  assert(
    url.searchParams.get("token") === "private-account-bearer",
    "account auth was not added",
  );
  assert(
    withBrowserStreamAuthQuery(
      "ws://127.0.0.1/api/browser/browser-1/stream",
      null,
    ) ===
      "ws://127.0.0.1/api/browser/browser-1/stream",
    "an unauthenticated local stream should remain unchanged",
  );
});

function makeSession(overrides: Partial<BrowserSession> = {}): BrowserSession {
  return {
    id: "browser-1",
    title: "Browser",
    project_dir: "/workspace",
    kind: "interactive",
    status: "ready",
    url: "http://127.0.0.1:5173",
    stream_url: "/api/browser/browser-1/stream",
    viewers: 0,
    controllers: 0,
    controller: null,
    last_error: null,
    created_at: "2026-11-28T00:00:00Z",
    updated_at: "2026-11-28T00:00:00Z",
    viewport_mode: "mobile",
    ...overrides,
  };
}

function makeLease(overrides: Partial<BrowserControlLease> = {}): BrowserControlLease {
  return {
    resource_id: "browser-1",
    client_id: "mobile-a",
    lease_token: "opaque-lease",
    expires_at: "2026-11-28T00:00:15Z",
    ...overrides,
  };
}

Deno.test("Browser empty state never flashes unavailable before initial load finishes", () => {
  const preLoad = resolveBrowserEmptyState({
    hasClient: true,
    loaded: false,
    available: false,
    bootstrapping: true,
    selectedError: null,
    error: null,
  });
  assert(
    preLoad.kind === "loading" && preLoad.message === "Connecting to Browser…" && !preLoad.canRetry,
    "initial pre-load frame must stay in a calm loading state rather than flashing unavailable",
  );

  const starting = resolveBrowserEmptyState({
    hasClient: true,
    loaded: true,
    available: true,
    bootstrapping: true,
    selectedError: null,
    error: null,
  });
  assert(
    starting.kind === "loading" && starting.message === "Starting Browser…",
    "cold launch must show Starting Browser while creating the first tab",
  );

  const idleEmpty = resolveBrowserEmptyState({
    hasClient: true,
    loaded: true,
    available: true,
    bootstrapping: false,
    selectedError: null,
    error: null,
  });
  assert(
    idleEmpty.kind === "empty" && idleEmpty.canRetry && idleEmpty.actionLabel === "Open Browser",
    "closing the last tab must show an actionable empty state instead of infinite Starting Browser",
  );

  const disconnected = resolveBrowserEmptyState({
    hasClient: false,
    loaded: false,
    available: false,
    bootstrapping: false,
    selectedError: null,
    error: null,
  });
  assert(
    disconnected.kind === "unavailable" && disconnected.message.includes("Connect to Honey"),
    "missing connection should explain that Honey is not connected yet",
  );

  const errored = resolveBrowserEmptyState({
    hasClient: true,
    loaded: true,
    available: false,
    bootstrapping: false,
    selectedError: null,
    error: "Server offline",
  });
  assert(
    errored.kind === "error" && errored.message === "Server offline" && errored.canRetry,
    "startup errors must remain retryable even when capability probing failed",
  );
});

Deno.test("Browser auto-claim respects active other controllers and prunes expired leases", () => {
  const unclaimed = makeSession({ controller: null });
  const selfControlled = makeSession({
    controllers: 1,
    controller: { client_id: "mobile-a", expires_at: "2026-11-28T00:00:15Z" },
  });
  const otherControlled = makeSession({
    controllers: 1,
    controller: { client_id: "rune-desktop", expires_at: "2026-11-28T00:00:15Z" },
  });
  const stopped = makeSession({ status: "stopped", controller: null });

  assert(
    canAutoClaimBrowserControl(unclaimed, "mobile-a"),
    "unclaimed runnable tabs should auto-claim seamlessly on open",
  );
  assert(
    canAutoClaimBrowserControl(selfControlled, "mobile-a"),
    "tabs still carrying this app instance's client id should reclaim seamlessly after remount",
  );
  assert(
    !canAutoClaimBrowserControl(otherControlled, "mobile-a"),
    "tabs actively controlled by another client must stay in Observer mode",
  );
  assert(
    !canAutoClaimBrowserControl(stopped, "mobile-a"),
    "stopped tabs must not be auto-claimed",
  );

  const lease = makeLease();
  assert(
    shouldPruneControlLease(unclaimed, lease, "mobile-a"),
    "expired server leases (controller: null) must be pruned so returning tabs never stream with a dead token",
  );
  assert(
    shouldPruneControlLease(otherControlled, lease, "mobile-a"),
    "leases taken over by another client must be pruned",
  );
  assert(
    !shouldPruneControlLease(selfControlled, lease, "mobile-a"),
    "active leases owned by this client must be retained",
  );

  const updated = withControlLease(unclaimed, lease);
  assert(
    updated.controllers === 1 && updated.controller?.client_id === "mobile-a",
    "withControlLease must project controller ownership immediately",
  );

  assert(
    !isLocalLeaseStale(10_000, 20_000, 15_000, 2_000),
    "10s-old lease inside 15s TTL should still be fresh",
  );
  assert(
    isLocalLeaseStale(10_000, 23_500, 15_000, 2_000),
    "lease inside the 2s expiry margin should require revalidation before streaming",
  );
});

Deno.test("Atlas stream stays mounted per tab and ToolboxPanel avoids blank browser first frame", async () => {
  const surfaceSource = await Deno.readTextFile(
    new URL("../components/toolbox/AtlasMobileSurface.tsx", import.meta.url),
  );
  const toolboxSource = await Deno.readTextFile(
    new URL("../components/ToolboxPanel.tsx", import.meta.url),
  );

  assert(
    surfaceSource.includes("key={selected.id}") &&
      !surfaceSource.includes("key={`${selected?.id}:${controlRevision}:") &&
      surfaceSource.includes("window.__mitsuroConfigure=") &&
      surfaceSource.includes("const MAX_RECONNECTS=6;") &&
      surfaceSource.includes("frame.style.opacity='1'"),
    "AtlasStream must stay mounted per tab, apply control upgrades in place, fade in decoded frames, and cap reconnects",
  );
  assert(
    toolboxSource.includes(
      'useState(\n    () => visible && sessionType === "code" && activeTab === 0,\n  )',
    ),
    "ToolboxPanel must mount Browser on frame 0 when opened directly on the Browser tab",
  );
});
