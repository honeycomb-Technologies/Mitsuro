import { describe, expect, it } from "bun:test";
import {
  MitsuroSyncClient,
  draftKeyForContext,
  formatSyncSurfaceLabel,
} from "../src/sync.ts";
import type { SyncClientMessage, SyncServerMessage } from "../src/types.ts";

class FakeWebSocket {
  static OPEN = 1;
  static CLOSED = 3;
  readyState = FakeWebSocket.OPEN;
  sent: SyncClientMessage[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  closed = false;

  constructor(public readonly url: string) {
    queueMicrotask(() => {
      this.onopen?.();
    });
  }

  send(raw: string): void {
    this.sent.push(JSON.parse(raw) as SyncClientMessage);
  }

  emitServer(msg: SyncServerMessage): void {
    this.onmessage?.({ data: JSON.stringify(msg) });
  }

  close(): void {
    this.closed = true;
    this.readyState = FakeWebSocket.CLOSED;
    this.onclose?.();
  }
}

describe("MitsuroSyncClient live multi-surface sync", () => {
  it("formats surface labels and normalizes draft keys", () => {
    expect(formatSyncSurfaceLabel("ios")).toBe("iPhone");
    expect(formatSyncSurfaceLabel("desktop")).toBe("Desktop");
    expect(formatSyncSurfaceLabel("web")).toBe("Web");
    expect(formatSyncSurfaceLabel("tui")).toBe("TUI");
    expect(draftKeyForContext("sess-1", "/tmp/a")).toBe("sess-1");
    expect(draftKeyForContext(null, "/tmp/project/")).toBe("new:/tmp/project");
    expect(draftKeyForContext(null, null)).toBe("new:global");
  });

  it("sends Hello, subscribes to active session, debounces typing, and flushes clear immediately", async () => {
    const sockets: FakeWebSocket[] = [];
    const OriginalWebSocket = globalThis.WebSocket;
    (globalThis as unknown as { WebSocket: unknown }).WebSocket = class extends FakeWebSocket {
      constructor(url: string) {
        super(url);
        sockets.push(this);
      }
    };

    try {
      const received: SyncServerMessage[] = [];
      const sync = new MitsuroSyncClient({
        getUrl: () => "ws://127.0.0.1:4193/ws/sync",
        clientId: "ios-test-1",
        surface: "ios",
        onMessage: (msg) => received.push(msg),
      });

      sync.connect();
      await Promise.resolve();
      expect(sockets.length).toBe(1);
      const ws = sockets[0]!;
      expect(ws.sent[0]).toEqual({
        type: "hello",
        client_id: "ios-test-1",
        surface: "ios",
        working_dir: null,
      });

      sync.subscribeSession("sess-42", { focus: true });
      expect(ws.sent[1]).toEqual({
        type: "subscribe_session",
        session_id: "sess-42",
        after_generation: 0,
        after_sequence: 0,
        focus: true,
      });

      // Rapid keystrokes coalesce into a single debounced update_draft frame.
      sync.updateDraft("sess-42", "sess-42", "h", 1);
      sync.updateDraft("sess-42", "sess-42", "he", 2);
      sync.updateDraft("sess-42", "sess-42", "hel", 3);
      expect(ws.sent.length).toBe(2);

      await new Promise((resolve) => setTimeout(resolve, 90));
      expect(ws.sent.length).toBe(3);
      expect(ws.sent[2]).toMatchObject({
        type: "update_draft",
        draft_key: "sess-42",
        session_id: "sess-42",
        text: "hel",
        cursor_offset: 3,
      });

      // Clearing the composer flushes immediately without waiting for debounce.
      sync.updateDraft("sess-42", "sess-42", "", 0);
      expect(ws.sent.length).toBe(4);
      expect(ws.sent[3]).toMatchObject({
        type: "update_draft",
        draft_key: "sess-42",
        text: "",
        cursor_offset: 0,
      });

      // Remote draft updates dispatch to listeners.
      ws.emitServer({
        type: "draft_updated",
        draft: {
          draft_key: "sess-42",
          session_id: "sess-42",
          text: "from tui",
          cursor_offset: 8,
          revision: 4,
          updated_by_client_id: "tui-1",
          updated_by_surface: "tui",
          updated_at: "2026-11-28T00:00:00Z",
        },
      });
      expect(received).toHaveLength(1);
      expect(received[0]?.type).toBe("draft_updated");

      sync.disconnect();
      expect(ws.closed).toBe(true);
    } finally {
      (globalThis as unknown as { WebSocket: unknown }).WebSocket = OriginalWebSocket;
    }
  });
});
