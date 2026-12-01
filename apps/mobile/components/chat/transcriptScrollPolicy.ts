export interface AutoFollowDisableInput {
  isUserScrolling: boolean;
  nowMs: number;
  programmaticScrollUntilMs: number;
}

/**
 * Only user-driven scrolling (active drag or user momentum fling) may disable
 * auto-follow once programmatic scroll settling has passed. Passive layout
 * waves, FlatList batch measurements, and image/Markdown hydration must never
 * flip auto-follow off and strand the viewport mid-thread.
 */
export function canDisableAutoFollowFromScroll({
  isUserScrolling,
  nowMs,
  programmaticScrollUntilMs,
}: AutoFollowDisableInput): boolean {
  return isUserScrolling && nowMs >= programmaticScrollUntilMs;
}

export interface HistoryRevealTriggerInput {
  isUserDragging: boolean;
  historyRevealArmed: boolean;
  hiddenHistoricalTurnCount: number;
  offsetY: number;
  contentHeight: number;
  listHeight: number;
  threshold: number;
}

/**
 * Reveal older historical turns only when the list has laid out taller than the
 * viewport, the user has previously moved away from offset 0 (arming reveal),
 * and the user is actively dragging back to the top boundary.
 */
export function shouldRevealOlderHistoryOnScroll({
  isUserDragging,
  historyRevealArmed,
  hiddenHistoricalTurnCount,
  offsetY,
  contentHeight,
  listHeight,
  threshold,
}: HistoryRevealTriggerInput): boolean {
  if (!isUserDragging || !historyRevealArmed || hiddenHistoricalTurnCount <= 0) {
    return false;
  }
  if (listHeight <= 0 || contentHeight <= listHeight + threshold) {
    return false;
  }
  return offsetY <= threshold;
}

/**
 * Return the ID of the newest user-authored message in the transcript, or null
 * when none exists. Used to re-engage bottom tracking whenever the user sends a
 * new prompt, even if they were scrolled up or had an accordion expanded.
 */
export function latestUserMessageId(
  messages: ReadonlyArray<{ id: string; role: string }>,
): string | null {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const msg = messages[i];
    if (msg?.role === "user") {
      return msg.id;
    }
  }
  return null;
}
