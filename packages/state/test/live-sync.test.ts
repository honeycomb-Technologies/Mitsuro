import type { MitsuroClient, SyncServerMessage } from "@mitsuro/api";
import { createDraftsStore } from "../src/drafts.ts";
import { createLiveSyncController } from "../src/sync.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals(actual: unknown, expected: unknown, message: string) {
  if (!Object.is(actual, expected)) {
    throw new Error(
      `${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`,
    );
  }
}

function assertDeepEquals(actual: unknown, expected: unknown, message: string) {
  const actualJson = JSON.stringify(actual);
  const expectedJson = JSON.stringify(expected);
  if (actualJson !== expectedJson) {
    throw new Error(
      `${message}\nexpected: ${expectedJson}\nactual: ${actualJson}`,
    );
  }
}

class FakeWebSocket {
  static OPEN = 1;
  static CLOSED = 3;
  readyState = FakeWebSocket.OPEN;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  sent: unknown[] = [];

  constructor(public readonly url: string) {
    queueMicrotask(() => this.onopen?.());
  }

  send(raw: string): void {
    this.sent.push(JSON.parse(raw));
  }

  emit(msg: SyncServerMessage): void {
    this.onmessage?.({ data: JSON.stringify(msg) });
  }

  close(): void {
    this.readyState = FakeWebSocket.CLOSED;
    this.onclose?.();
  }
}

Deno.test(
  "createLiveSyncController routes live drafts, presence, user messages, and agent events to the matching stores",
  async () => {
    const sockets: FakeWebSocket[] = [];
    const OriginalWebSocket = globalThis.WebSocket;
    (globalThis as unknown as { WebSocket: unknown }).WebSocket =
      class extends FakeWebSocket {
        constructor(url: string) {
          super(url);
          sockets.push(this);
        }
      };

    try {
      const drafts = createDraftsStore();
      const upserted: string[] = [];
      const removed: string[] = [];
      const remoteUsers: Array<{ sid: string; content: unknown }> = [];
      const remoteEvents: Array<{ sid: string; event: unknown }> = [];

      const fakeSessionsStore = {
        getState: () => ({
          upsertSession: (item: { id: string }) => upserted.push(item.id),
          setSessionArchived: () => {},
          removeSession: (sid: string) => removed.push(sid),
        }),
      };
      const fakeCodeSession = {
        getState: () => ({
          sessionId: "sess-1",
          applyRemoteSessionSynced: () => {},
          applyRemoteUserMessage: (sid: string, content: unknown) =>
            remoteUsers.push({ sid, content }),
          applyRemoteAgentEvent: (sid: string, event: unknown) =>
            remoteEvents.push({ sid, event }),
          applyRemoteApprovalResolved: () => {},
          applyRemoteSessionStateChanged: () => {},
        }),
      };
      const emptySession = {
        getState: () => ({
          sessionId: null,
          applyRemoteSessionSynced: () => {},
          applyRemoteUserMessage: () => {},
          applyRemoteAgentEvent: () => {},
          applyRemoteApprovalResolved: () => {},
          applyRemoteSessionStateChanged: () => {},
        }),
      };
      const fakeClient = {
        getClientId: () => "ios-1",
        getSurface: () => "ios",
        getSyncWebSocketUrl: () => "ws://127.0.0.1:4193/ws/sync",
      } as unknown as MitsuroClient;

      const controller = createLiveSyncController({
        client: fakeClient,
        drafts,
        sessions: fakeSessionsStore as never,
        modeStores: {
          chat: { session: emptySession as never },
          code: { session: fakeCodeSession as never },
          hive: { session: emptySession as never },
        },
      });

      controller.connect();
      await Promise.resolve();
      const ws = sockets[0]!;
      controller.setActiveTarget("sess-1", "sess-1", true);

      ws.emit({
        type: "draft_updated",
        draft: {
          draft_key: "sess-1",
          session_id: "sess-1",
          text: "Typing from Rune Desktop",
          cursor_offset: 24,
          revision: 5,
          updated_by_client_id: "desktop-1",
          updated_by_surface: "desktop",
          updated_at: "2026-11-28T00:00:00Z",
        },
      });
      assertEquals(
        drafts.getState().draftsByKey["sess-1"]?.text,
        "Typing from Rune Desktop",
        "draft update should flow into drafts store",
      );
      assertEquals(
        drafts.getState().remoteTypistByKey["sess-1"],
        "Desktop",
        "desktop surface should format as Desktop",
      );

      ws.emit({
        type: "user_message_added",
        session_id: "sess-1",
        role: "user",
        content: [{ type: "text", text: "Typing from Rune Desktop" }],
        origin_client_id: "desktop-1",
        origin_surface: "desktop",
      });
      assertEquals(
        remoteUsers.length,
        1,
        "remote user message should reach matching mode store",
      );

      ws.emit({
        type: "agent_event",
        session_id: "sess-1",
        generation: 1,
        sequence: 1,
        event: { type: "text_delta", delta: "Sure!" },
      });
      assertEquals(
        remoteEvents.length,
        1,
        "remote agent event should reach matching mode store",
      );

      ws.emit({
        type: "session_created",
        session: {
          id: "sess-2",
          title: "New thread",
          agent_state: "idle",
          session_type: "code",
          mode: "build",
          permission_mode: "supervised",
          token_count: 0,
          updated_at: "2026-11-28T00:00:00Z",
          has_draft: false,
          pinned: false,
          archived: false,
        },
      });
      assertDeepEquals(
        upserted,
        ["sess-2"],
        "session_created should upsert session summary",
      );

      ws.emit({
        type: "session_deleted",
        session_id: "sess-2",
      });
      assertDeepEquals(
        removed,
        ["sess-2"],
        "session_deleted should remove session",
      );

      controller.disconnect();
    } finally {
      (globalThis as unknown as { WebSocket: unknown }).WebSocket =
        OriginalWebSocket;
    }
  },
);
