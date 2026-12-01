import {
  canDisableAutoFollowFromScroll,
  latestUserMessageId,
  shouldRevealOlderHistoryOnScroll,
} from "../components/chat/transcriptScrollPolicy.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals<T>(actual: T, expected: T, message: string) {
  if (!Object.is(actual, expected)) {
    throw new Error(
      `${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`,
    );
  }
}

Deno.test("passive FlatList layout/scroll events never disable auto-follow", () => {
  assertEquals(
    canDisableAutoFollowFromScroll({
      isUserScrolling: false,
      nowMs: 5000,
      programmaticScrollUntilMs: 1000,
    }),
    false,
    "passive onScroll after programmatic settle must not turn off autoFollow",
  );
  assertEquals(
    canDisableAutoFollowFromScroll({
      isUserScrolling: true,
      nowMs: 900,
      programmaticScrollUntilMs: 1000,
    }),
    false,
    "scroll inside programmatic settle window must not disable autoFollow",
  );
  assertEquals(
    canDisableAutoFollowFromScroll({
      isUserScrolling: true,
      nowMs: 1200,
      programmaticScrollUntilMs: 1000,
    }),
    true,
    "explicit user drag/fling after settle cleanly disables autoFollow",
  );
});

Deno.test("history reveal stays disarmed until viewport moves past top and list exceeds screen", () => {
  assertEquals(
    shouldRevealOlderHistoryOnScroll({
      isUserDragging: true,
      historyRevealArmed: false,
      hiddenHistoricalTurnCount: 12,
      offsetY: 0,
      contentHeight: 4000,
      listHeight: 800,
      threshold: 72,
    }),
    false,
    "first touch after open with disarmed reveal must not prepend older turns",
  );
  assertEquals(
    shouldRevealOlderHistoryOnScroll({
      isUserDragging: true,
      historyRevealArmed: true,
      hiddenHistoricalTurnCount: 12,
      offsetY: 10,
      contentHeight: 750,
      listHeight: 800,
      threshold: 72,
    }),
    false,
    "unmeasured or short content must not trigger upward history prepend",
  );
  assertEquals(
    shouldRevealOlderHistoryOnScroll({
      isUserDragging: true,
      historyRevealArmed: true,
      hiddenHistoricalTurnCount: 12,
      offsetY: 40,
      contentHeight: 4000,
      listHeight: 800,
      threshold: 72,
    }),
    true,
    "deliberate upward drag to top edge once armed reveals older turns",
  );
});

Deno.test("latestUserMessageId tracks newly sent user prompts", () => {
  assertEquals(latestUserMessageId([]), null, "empty transcript has no user message");
  assertEquals(
    latestUserMessageId([
      { id: "u1", role: "user" },
      { id: "a1", role: "assistant" },
      { id: "u2", role: "user" },
      { id: "a2", role: "assistant" },
    ]),
    "u2",
    "returns the newest user message ID",
  );
});
