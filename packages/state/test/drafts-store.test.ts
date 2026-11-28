import { createDraftsStore } from "../src/drafts.ts";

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

Deno.test(
  "createDraftsStore applies remote drafts, preserves monotonic revisions, and tracks remote typist presence",
  () => {
    const store = createDraftsStore();

    // Local typing updates text and clears remote typist label.
    store.getState().setLocalDraft("sess-1", "Hello from phone", 16);
    assertEquals(
      store.getState().draftsByKey["sess-1"]?.text,
      "Hello from phone",
      "local draft text should update",
    );
    assertEquals(
      store.getState().draftsByKey["sess-1"]?.source,
      "local",
      "local draft source should be local",
    );
    assertEquals(
      store.getState().remoteTypistByKey["sess-1"] ?? null,
      null,
      "local typing should clear remote typist",
    );

    // Remote draft from TUI updates live text and sets remoteTypist to "TUI".
    store.getState().applyRemoteDraft({
      draft_key: "sess-1",
      session_id: "sess-1",
      text: "Hello from TUI",
      cursor_offset: 14,
      revision: 3,
      updated_by_client_id: "tui-1",
      updated_by_surface: "tui",
      updated_at: "2026-11-28T00:00:01Z",
    });
    assertEquals(
      store.getState().draftsByKey["sess-1"]?.text,
      "Hello from TUI",
      "remote draft should update text",
    );
    assertEquals(
      store.getState().draftsByKey["sess-1"]?.source,
      "remote",
      "remote draft should mark source remote",
    );
    assertEquals(
      store.getState().remoteTypistByKey["sess-1"],
      "TUI",
      "remote draft should set remote typist label",
    );

    // Stale lower revision is ignored so out-of-order frames cannot rewind text.
    store.getState().applyRemoteDraft({
      draft_key: "sess-1",
      session_id: "sess-1",
      text: "Stale draft",
      cursor_offset: 5,
      revision: 2,
      updated_by_client_id: "tui-1",
      updated_by_surface: "tui",
      updated_at: "2026-11-28T00:00:00Z",
    });
    assertEquals(
      store.getState().draftsByKey["sess-1"]?.text,
      "Hello from TUI",
      "stale lower revision must not rewind draft text",
    );

    // Presence update showing remote typing active, then stopped.
    store.getState().applyPresence(
      "sess-1",
      [
        {
          client_id: "tui-1",
          surface: "tui",
          capability: "controller",
          typing: true,
          last_seen_at: "2026-11-28T00:00:02Z",
        },
      ],
      "ios-phone-1",
    );
    assertEquals(
      store.getState().remoteTypistByKey["sess-1"],
      "TUI",
      "active remote typing presence should set typist label",
    );

    store.getState().applyPresence(
      "sess-1",
      [
        {
          client_id: "tui-1",
          surface: "tui",
          capability: "controller",
          typing: false,
          last_seen_at: "2026-11-28T00:00:03Z",
        },
      ],
      "ios-phone-1",
    );
    assertEquals(
      store.getState().remoteTypistByKey["sess-1"],
      null,
      "stopped remote typing presence should clear typist label",
    );

    // Clear removes draft text cleanly.
    store.getState().clearDraft("sess-1");
    assertEquals(
      store.getState().draftsByKey["sess-1"]?.text ?? "",
      "",
      "clearing draft should remove draft text",
    );
  },
);
