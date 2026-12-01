import {
  memo,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  FlatList,
  Keyboard,
  NativeScrollEvent,
  NativeSyntheticEvent,
  Platform,
  Pressable,
  processColor,
  StyleSheet,
  View,
} from "react-native";
import { ArrowDown } from "lucide-react-native";
import { LinearGradient } from "../../platform/linear-gradient";
import { BlurTargetView, BlurView } from "../../platform/blur";
import {
  HAS_MITSURO_ANDROID_BACKDROP_BLUR,
  MitsuroBackdropTargetView,
} from "../../modules/mitsuro-backdrop-blur";
import {
  AdaptiveMaterial,
  useAdaptiveMaterialBlurTarget,
} from "../ui/AdaptiveMaterial";
import { useBreakpoint } from "../../hooks/useBreakpoint";
import { useThemeContext } from "../../hooks/useTheme";
import { MessageBubble } from "./MessageBubble";
import {
  findTurnIndexForMessage,
  splitTranscriptTurnsCached,
  type TranscriptTurnsCache,
  turnContainsMessage,
} from "./transcriptTurns";
import {
  findTranscriptRowIndex,
  splitTranscriptRowsCached,
  type TranscriptMessageRow,
  type TranscriptRowsCache,
} from "./transcriptRows";
import { ConversationSkeleton } from "../ui/Skeleton";
import type { ChatMessage } from "@mitsuro/api";
import type { SessionType } from "@mitsuro/api";
import {
  beginMitsuroPerformanceSpan,
  recordMitsuroPerformanceMetric,
} from "@mitsuro/state";
import { summarizeTranscriptRenderBudget } from "./transcriptRenderBudget";
import { TranscriptAutoFollowContext } from "./transcriptAutoFollowContext";
import {
  canDisableAutoFollowFromScroll,
  latestUserMessageId,
  shouldRevealOlderHistoryOnScroll,
} from "./transcriptScrollPolicy";

const MAX_COMMITTED_TRANSCRIPT_CACHES = 4;

interface ChatTranscriptProps {
  messages: ChatMessage[];
  sessionId?: string | null;
  sessionType?: SessionType;
  scrollStateKey?: string;
  isStreaming: boolean;
  isThinking?: boolean;
  isLoading?: boolean;
  activeToolCallId?: string | null;
  onApproveTool?: (sessionId: string, toolCallId: string) => void;
  onDenyTool?: (sessionId: string, toolCallId: string) => void;
  onSubmitToolResult?: (
    sessionId: string,
    toolCallId: string,
    result: string,
  ) => void | Promise<void>;
  onPlanConfirm?: (
    sessionId: string,
    toolCallId: string,
    choice: "execute" | "abandon",
  ) => void | Promise<void>;
  emptyState?: ReactNode;
  bottomPadding?: number;
  /** Optional explicit bottom anchor for the jump-to-latest FAB so it stays inline with bottom docks. */
  jumpToLatestBottom?: number;
  topFadeHeight?: number;
  topFadeOffset?: number;
  topContentPadding?: number;
  scrollToMessageId?: string | null;
  onScrollTargetHandled?: () => void;
  hideJumpToLatest?: boolean;
  /** When false, skip auto-scroll and interaction work for warm-but-hidden shells. */
  isActive?: boolean;
}

const DESKTOP_TOP_EDGE_HEIGHT = 64;
const MOBILE_TOP_EDGE_HEIGHT = 78;
const DESKTOP_TOP_EDGE_OFFSET = -28;
const MOBILE_TOP_EDGE_OFFSET = -34;
const DESKTOP_BOTTOM_EDGE_HEIGHT = 116;
const MOBILE_BOTTOM_SCRIM_MIN_HEIGHT = 148;
const MOBILE_BOTTOM_SCRIM_MAX_HEIGHT = 228;
const EDGE_GAP = 12;
const SCROLL_FOLLOW_THRESHOLD = 72;
const BOTTOM_CONTROL_INSET = 10;
const BOTTOM_CONTROL_SIZE = 56;
const BOTTOM_CONTROL_RADIUS = 18;
const PROGRAMMATIC_SCROLL_SETTLE_MS = 700;
const OPEN_ANCHOR_SETTLE_MS = 2500;
const IDLE_GROWTH_EXTEND_MS = 600;
const MAX_OPEN_ANCHOR_WINDOW_MS = 4500;
/** Keep cold mode activation bounded; older turns enter only as the user scrolls up.
 *  Prior defaults (1 / 2) made long chats look like earlier messages were deleted
 *  once the live turn advanced. Keep a usable recent window mounted by default. */
const INITIAL_HISTORICAL_TURN_COUNT = 24;
const HISTORICAL_TURN_PAGE_SIZE = 16;

interface CachedTranscriptScrollState {
  offset: number;
  autoFollow: boolean;
}

const MAX_TRANSCRIPT_SCROLL_CACHE = 40;
const transcriptScrollCache = new Map<string, CachedTranscriptScrollState>();

function setTranscriptScrollCache(
  key: string,
  value: CachedTranscriptScrollState,
) {
  transcriptScrollCache.delete(key);
  transcriptScrollCache.set(key, value);
  while (transcriptScrollCache.size > MAX_TRANSCRIPT_SCROLL_CACHE) {
    const oldest = transcriptScrollCache.keys().next().value;
    if (!oldest) break;
    transcriptScrollCache.delete(oldest);
  }
}

function distanceFromBottom(
  contentHeight: number,
  viewportHeight: number,
  offsetY: number,
) {
  return Math.max(0, contentHeight - (offsetY + viewportHeight));
}

function ChatTranscriptComponent({
  messages,
  sessionId,
  sessionType = "chat",
  scrollStateKey = sessionId ?? "empty",
  isStreaming,
  isThinking,
  isLoading = false,
  activeToolCallId,
  onApproveTool,
  onDenyTool,
  onSubmitToolResult,
  onPlanConfirm,
  emptyState,
  bottomPadding = 130,
  jumpToLatestBottom,
  topFadeHeight: topFadeHeightOverride,
  topFadeOffset: topFadeOffsetOverride,
  topContentPadding: topContentPaddingOverride,
  scrollToMessageId,
  onScrollTargetHandled,
  hideJumpToLatest = false,
  isActive = true,
}: ChatTranscriptProps) {
  const { theme } = useThemeContext();
  const { isDesktop } = useBreakpoint();
  const restoredScrollStateRef = useRef(
    transcriptScrollCache.get(scrollStateKey) ?? null,
  );
  const flatListRef = useRef<FlatList<TranscriptMessageRow>>(null);
  const listHeightRef = useRef(0);
  const contentHeightRef = useRef(0);
  const scrollOffsetRef = useRef(
    restoredScrollStateRef.current?.offset ?? 0,
  );
  const autoFollowRef = useRef(
    restoredScrollStateRef.current?.autoFollow ?? true,
  );
  const pendingAutoScrollRef = useRef(false);
  const pendingAutoScrollAnimatedRef = useRef(false);
  const bottomAnchorFrameRef = useRef<number | null>(null);
  const pendingBottomAnchorAnimatedRef = useRef(false);
  const isUserDraggingRef = useRef(false);
  const isUserScrollingRef = useRef(false);
  const historyRevealArmedRef = useRef(false);
  const programmaticScrollUntilRef = useRef(0);
  // Allow idle geometry settling right after session switch or new messages,
  // but do NOT yank the viewport to bottom when the user expands an accordion
  // in an already-settled thread.
  const allowIdleGeometryAnchorUntilRef = useRef(
    Date.now() + OPEN_ANCHOR_SETTLE_MS,
  );
  const idleAnchorCeilingRef = useRef(
    Date.now() + MAX_OPEN_ANCHOR_WINDOW_MS,
  );
  const lastAnchoredMessageCountRef = useRef(messages.length);
  const lastPromptSessionKeyRef = useRef(`${scrollStateKey}::${sessionId ?? "new"}`);
  const lastSeenUserMessageIdRef = useRef<string | null>(
    latestUserMessageId(messages),
  );
  const wasLoadingRef = useRef(isLoading);
  const loadedSessionIdRef = useRef<string | null>(
    restoredScrollStateRef.current
      ? `${scrollStateKey}::${sessionId ?? "new"}`
      : null,
  );
  const committedTurnCachesRef = useRef(
    new Map<string, TranscriptTurnsCache>(),
  );
  const committedRowCachesRef = useRef(
    new Map<string, TranscriptRowsCache>(),
  );
  const finishFirstPaintSpanRef = useRef<(() => number | null) | null>(null);
  const firstPaintGenerationRef = useRef(0);
  const firstPaintFrameRef = useRef<number | null>(null);
  const firstPaintTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(
    null,
  );
  const [isNearBottom, setIsNearBottom] = useState(
    restoredScrollStateRef.current?.autoFollow ?? true,
  );
  const t = theme.colors;
  const blurTint = theme.scheme === "dark"
    ? "systemChromeMaterialDark"
    : "systemChromeMaterialLight";

  const messageCount = messages.length;
  const transcriptCacheKey = `${scrollStateKey}::${sessionId ?? "new"}`;
  const turnSplit = useMemo(
    () => {
      const previous = committedTurnCachesRef.current.get(transcriptCacheKey);
      const cacheState = !previous
        ? "miss"
        : previous.sourceMessages === messages &&
            previous.isStreaming === isStreaming
        ? "hit"
        : "tail";
      const finishDeriveSpan = beginMitsuroPerformanceSpan(
        "transcript.derive",
        `${sessionType}:${cacheState}`,
      );
      try {
        return splitTranscriptTurnsCached(
          messages,
          isStreaming,
          previous,
        );
      } finally {
        finishDeriveSpan();
      }
    },
    [isStreaming, messages, transcriptCacheKey],
  );
  const { historicalTurns, liveTurn } = turnSplit;
  const cachedScrollState = transcriptScrollCache.get(scrollStateKey) ?? null;
  const initialHistoricalTurnCount = cachedScrollState?.autoFollow === false
    ? historicalTurns.length
    : Math.min(INITIAL_HISTORICAL_TURN_COUNT, historicalTurns.length);
  const [historyWindow, setHistoryWindow] = useState(() => ({
    key: transcriptCacheKey,
    count: initialHistoricalTurnCount,
    sourceLength: historicalTurns.length,
    preserveRevealedWindow: cachedScrollState?.autoFollow === false,
  }));
  const visibleHistoricalTurnCount = historyWindow.key === transcriptCacheKey
    ? Math.min(historyWindow.count, historicalTurns.length)
    : initialHistoricalTurnCount;
  const hiddenHistoricalTurnCount = Math.max(
    0,
    historicalTurns.length - visibleHistoricalTurnCount,
  );
  const visibleHistoricalTurns = useMemo(
    () =>
      hiddenHistoricalTurnCount > 0
        ? historicalTurns.slice(hiddenHistoricalTurnCount)
        : historicalTurns,
    [
      hiddenHistoricalTurnCount,
      historicalTurns,
    ],
  );
  const rowSplit = useMemo(
    () =>
      splitTranscriptRowsCached(
        visibleHistoricalTurns,
        liveTurn,
        committedRowCachesRef.current.get(transcriptCacheKey),
      ),
    [liveTurn, transcriptCacheKey, visibleHistoricalTurns],
  );
  const { rows: transcriptRows, liveFooterRow } = rowSplit;
  const visibleLatestTurn = liveTurn ??
    visibleHistoricalTurns[visibleHistoricalTurns.length - 1] ??
    null;
  const visibleLatestTurnBudget = useMemo(
    () =>
      visibleLatestTurn
        ? summarizeTranscriptRenderBudget(visibleLatestTurn.messages)
        : null,
    [visibleLatestTurn],
  );
  useEffect(() => {
    if (isStreaming || !visibleLatestTurnBudget) return;
    recordMitsuroPerformanceMetric("transcript.visible_messages", {
      count: visibleLatestTurnBudget.messageCount,
    });
    recordMitsuroPerformanceMetric("transcript.visible_render_parts", {
      count: visibleLatestTurnBudget.renderPartCount,
    });
    recordMitsuroPerformanceMetric("transcript.visible_tools", {
      count: visibleLatestTurnBudget.toolCount,
    });
    recordMitsuroPerformanceMetric("transcript.visible_markdown_characters", {
      count: visibleLatestTurnBudget.markdownCharacterCount,
    });
  }, [isStreaming, visibleLatestTurnBudget]);
  useEffect(() => {
    setHistoryWindow((current) => {
      if (current.key !== transcriptCacheKey) {
        return {
          key: transcriptCacheKey,
          count: initialHistoricalTurnCount,
          sourceLength: historicalTurns.length,
          preserveRevealedWindow: cachedScrollState?.autoFollow === false,
        };
      }

      if (current.sourceLength === historicalTurns.length) {
        if (current.count === 0 && initialHistoricalTurnCount > 0) {
          return {
            ...current,
            count: initialHistoricalTurnCount,
          };
        }
        return current;
      }

      let count = Math.min(current.count, historicalTurns.length);
      if (historicalTurns.length > current.sourceLength) {
        if (current.preserveRevealedWindow) {
          // Keep deliberately revealed rows mounted when the former live turn
          // becomes historical. Explicit upward page/scroll targets grow with
          // new turns so older context does not vanish mid-session.
          count = Math.min(
            historicalTurns.length,
            current.count + historicalTurns.length - current.sourceLength,
          );
        } else {
          // Auto-follow keeps the newest recent window mounted (not a single
          // row). Without this, finishing a turn unmounts earlier messages and
          // looks like conversation text was deleted.
          count = Math.min(
            historicalTurns.length,
            Math.max(count, initialHistoricalTurnCount),
          );
        }
      } else if (count === 0 && initialHistoricalTurnCount > 0) {
        count = initialHistoricalTurnCount;
      }

      return {
        key: transcriptCacheKey,
        count,
        sourceLength: historicalTurns.length,
        preserveRevealedWindow: current.preserveRevealedWindow,
      };
    });
  }, [
    cachedScrollState?.autoFollow,
    historicalTurns.length,
    initialHistoricalTurnCount,
    transcriptCacheKey,
  ]);
  useEffect(() => {
    const caches = committedTurnCachesRef.current;
    caches.delete(transcriptCacheKey);
    caches.set(transcriptCacheKey, turnSplit.cache);
    while (caches.size > MAX_COMMITTED_TRANSCRIPT_CACHES) {
      const oldestKey = caches.keys().next().value;
      if (oldestKey === undefined) break;
      caches.delete(oldestKey);
    }
  }, [transcriptCacheKey, turnSplit.cache]);
  useEffect(() => {
    const caches = committedRowCachesRef.current;
    caches.delete(transcriptCacheKey);
    caches.set(transcriptCacheKey, rowSplit.cache);
    while (caches.size > MAX_COMMITTED_TRANSCRIPT_CACHES) {
      const oldestKey = caches.keys().next().value;
      if (oldestKey === undefined) break;
      caches.delete(oldestKey);
    }
  }, [rowSplit.cache, transcriptCacheKey]);
  const finishFirstPaint = useCallback((generation?: number) => {
    if (
      generation !== undefined &&
      generation !== firstPaintGenerationRef.current
    ) {
      return;
    }
    if (firstPaintFrameRef.current !== null) {
      cancelAnimationFrame(firstPaintFrameRef.current);
      firstPaintFrameRef.current = null;
    }
    if (firstPaintTimeoutRef.current !== null) {
      clearTimeout(firstPaintTimeoutRef.current);
      firstPaintTimeoutRef.current = null;
    }
    finishFirstPaintSpanRef.current?.();
    finishFirstPaintSpanRef.current = null;
  }, []);
  const markFirstPaintReady = useCallback(() => {
    if (
      !finishFirstPaintSpanRef.current ||
      firstPaintFrameRef.current !== null
    ) {
      return;
    }
    const generation = firstPaintGenerationRef.current;
    firstPaintFrameRef.current = requestAnimationFrame(() => {
      firstPaintFrameRef.current = null;
      finishFirstPaint(generation);
    });
  }, [finishFirstPaint]);
  useLayoutEffect(() => {
    finishFirstPaint();
    const generation = firstPaintGenerationRef.current + 1;
    firstPaintGenerationRef.current = generation;
    finishFirstPaintSpanRef.current = beginMitsuroPerformanceSpan(
      "transcript.first_paint",
      transcriptCacheKey,
    );
    // A stable same-size FlatList may not emit another layout callback. Never
    // let a stale span survive until an unrelated session change.
    firstPaintTimeoutRef.current = setTimeout(
      () => finishFirstPaint(generation),
      1_000,
    );
    return () => {
      finishFirstPaint(generation);
    };
  }, [finishFirstPaint, transcriptCacheKey]);
  const topFadeHeight = topFadeHeightOverride ??
    (isDesktop ? DESKTOP_TOP_EDGE_HEIGHT : MOBILE_TOP_EDGE_HEIGHT);
  const topFadeOffset = topFadeOffsetOverride ??
    (isDesktop ? DESKTOP_TOP_EDGE_OFFSET : MOBILE_TOP_EDGE_OFFSET);
  // Content starts lower than the raised fade so the blur sits under header chrome.
  const topContentGap = topContentPaddingOverride ?? (isDesktop ? 28 : 34);
  const bottomScrimHeight = isDesktop
    ? Math.max(DESKTOP_BOTTOM_EDGE_HEIGHT, Math.min(bottomPadding + 40, 188))
    : Math.max(
      MOBILE_BOTTOM_SCRIM_MIN_HEIGHT,
      Math.min(bottomPadding + 96, MOBILE_BOTTOM_SCRIM_MAX_HEIGHT),
    );
  const bottomScrimOffset = 0;
  const listTopPadding = topContentGap;
  const listBottomPadding = bottomPadding + EDGE_GAP;
  const showJumpToLatest = messageCount > 0 && !isNearBottom &&
    !hideJumpToLatest;

  const cancelBottomAnchor = useCallback(() => {
    if (bottomAnchorFrameRef.current !== null) {
      cancelAnimationFrame(bottomAnchorFrameRef.current);
      bottomAnchorFrameRef.current = null;
    }
    pendingBottomAnchorAnimatedRef.current = false;
  }, []);

  const markProgrammaticScroll = useCallback(
    (durationMs = PROGRAMMATIC_SCROLL_SETTLE_MS) => {
      programmaticScrollUntilRef.current = Date.now() + durationMs;
    },
    [],
  );

  const scrollToBottom = useCallback((animated: boolean) => {
    const contentHeight = contentHeightRef.current;
    const listHeight = listHeightRef.current;
    if (!listHeight) {
      return;
    }

    if (!contentHeight || contentHeight <= listHeight) {
      scrollOffsetRef.current = 0;
      setIsNearBottom(true);
      markProgrammaticScroll(120);
      flatListRef.current?.scrollToOffset({ animated: false, offset: 0 });
      return;
    }

    // onContentSizeChange has committed this measurement before the sole rAF
    // scheduler runs. Include content-container insets explicitly on web; on
    // native FlatList, scrollToEnd uses the freshest native layout extent
    // including ListFooterComponent and bottom padding.
    const targetOffset = Math.max(0, contentHeight - listHeight);
    scrollOffsetRef.current = targetOffset;
    setIsNearBottom(true);
    markProgrammaticScroll(animated ? PROGRAMMATIC_SCROLL_SETTLE_MS : 260);
    if (Platform.OS === "web") {
      flatListRef.current?.scrollToOffset({ animated, offset: targetOffset });
    } else {
      flatListRef.current?.scrollToEnd({ animated });
    }
  }, [markProgrammaticScroll]);

  const stickToBottomNow = useCallback(
    (animated: boolean) => {
      if (!autoFollowRef.current || isUserDraggingRef.current) {
        return;
      }
      scrollToBottom(animated);
    },
    [scrollToBottom],
  );

  const scheduleBottomAnchor = useCallback(
    (animated: boolean) => {
      // Content-size changes can arrive in bursts while a token frame lays out.
      // One frame is the sole bottom-follow scheduler; later requests coalesce.
      pendingBottomAnchorAnimatedRef.current ||= animated;
      if (bottomAnchorFrameRef.current !== null) return;
      bottomAnchorFrameRef.current = requestAnimationFrame(() => {
        bottomAnchorFrameRef.current = null;
        const useAnimated = pendingBottomAnchorAnimatedRef.current;
        pendingBottomAnchorAnimatedRef.current = false;
        if (!autoFollowRef.current || isUserDraggingRef.current) return;
        stickToBottomNow(useAnimated);
      });
    },
    [stickToBottomNow],
  );

  const queueAutoScroll = useCallback((animated: boolean) => {
    pendingAutoScrollRef.current = true;
    pendingAutoScrollAnimatedRef.current = animated;
  }, []);

  const revealOlderHistory = useCallback(() => {
    if (
      hiddenHistoricalTurnCount === 0 ||
      !historyRevealArmedRef.current
    ) {
      return;
    }
    historyRevealArmedRef.current = false;

    setHistoryWindow((current) => {
      const currentCount = current.key === transcriptCacheKey
        ? current.count
        : initialHistoricalTurnCount;
      return {
        key: transcriptCacheKey,
        count: Math.min(
          historicalTurns.length,
          currentCount + HISTORICAL_TURN_PAGE_SIZE,
        ),
        sourceLength: historicalTurns.length,
        preserveRevealedWindow: true,
      };
    });
  }, [
    hiddenHistoricalTurnCount,
    historicalTurns.length,
    initialHistoricalTurnCount,
    transcriptCacheKey,
  ]);

  const updateNearBottom = useCallback((
    offsetY = scrollOffsetRef.current,
    options: { allowDisable?: boolean; allowEnable?: boolean } = {},
  ) => {
    const nextNearBottom = distanceFromBottom(
      contentHeightRef.current,
      listHeightRef.current,
      offsetY,
    ) <= SCROLL_FOLLOW_THRESHOLD;

    setIsNearBottom((current) =>
      current === nextNearBottom ? current : nextNearBottom
    );

    if (nextNearBottom && options.allowEnable !== false) {
      autoFollowRef.current = true;
    } else if (!nextNearBottom && options.allowDisable) {
      autoFollowRef.current = false;
    }

    return nextNearBottom;
  }, []);

  const flushAutoScroll = useCallback(() => {
    if (!pendingAutoScrollRef.current || isUserDraggingRef.current) {
      return;
    }

    if (!autoFollowRef.current) {
      pendingAutoScrollRef.current = false;
      return;
    }

    pendingAutoScrollRef.current = false;
    const animated = pendingAutoScrollAnimatedRef.current;
    scheduleBottomAnchor(animated);
  }, [scheduleBottomAnchor]);

  const handleListScroll = useCallback(
    (event: NativeSyntheticEvent<NativeScrollEvent>) => {
      const offsetY = event.nativeEvent.contentOffset.y;
      scrollOffsetRef.current = offsetY;
      if (offsetY > SCROLL_FOLLOW_THRESHOLD * 2) {
        historyRevealArmedRef.current = true;
      } else if (
        shouldRevealOlderHistoryOnScroll({
          isUserDragging: isUserDraggingRef.current,
          historyRevealArmed: historyRevealArmedRef.current,
          hiddenHistoricalTurnCount,
          offsetY,
          contentHeight: contentHeightRef.current,
          listHeight: listHeightRef.current,
          threshold: SCROLL_FOLLOW_THRESHOLD,
        })
      ) {
        revealOlderHistory();
      }
      updateNearBottom(offsetY, {
        allowDisable: canDisableAutoFollowFromScroll({
          isUserScrolling: isUserScrollingRef.current,
          nowMs: Date.now(),
          programmaticScrollUntilMs: programmaticScrollUntilRef.current,
        }),
      });
    },
    [hiddenHistoricalTurnCount, revealOlderHistory, updateNearBottom],
  );

  const handleJumpToLatest = useCallback(() => {
    autoFollowRef.current = true;
    isUserScrollingRef.current = false;
    const now = Date.now();
    allowIdleGeometryAnchorUntilRef.current = now + OPEN_ANCHOR_SETTLE_MS;
    idleAnchorCeilingRef.current = now + MAX_OPEN_ANCHOR_WINDOW_MS;
    setIsNearBottom(true);
    scheduleBottomAnchor(false);
  }, [scheduleBottomAnchor]);

  const pauseAutoFollowForDisclosure = useCallback(() => {
    autoFollowRef.current = false;
    pendingAutoScrollRef.current = false;
    allowIdleGeometryAnchorUntilRef.current = 0;
    idleAnchorCeilingRef.current = 0;
    cancelBottomAnchor();
    updateNearBottom(scrollOffsetRef.current, { allowEnable: false });
  }, [cancelBottomAnchor, updateNearBottom]);

  useEffect(() => cancelBottomAnchor, [cancelBottomAnchor]);

  useEffect(
    () => () => {
      setTranscriptScrollCache(scrollStateKey, {
        offset: scrollOffsetRef.current,
        autoFollow: autoFollowRef.current,
      });
    },
    [scrollStateKey],
  );

  useEffect(() => {
    if (!sessionId) {
      loadedSessionIdRef.current = null;
      restoredScrollStateRef.current = null;
      historyRevealArmedRef.current = false;
      isUserScrollingRef.current = false;
      autoFollowRef.current = true;
      pendingAutoScrollRef.current = false;
      cancelBottomAnchor();
      scrollOffsetRef.current = 0;
      contentHeightRef.current = 0;
      setIsNearBottom(true);
      return;
    }

    // Identity key includes mode so chat/code/hive shells stay independent.
    const selectionKey = `${scrollStateKey}::${sessionId}`;
    if (loadedSessionIdRef.current === selectionKey) {
      return;
    }

    const cached = transcriptScrollCache.get(scrollStateKey) ?? null;
    restoredScrollStateRef.current = cached;
    loadedSessionIdRef.current = selectionKey;
    historyRevealArmedRef.current = Boolean(
      cached && cached.offset > SCROLL_FOLLOW_THRESHOLD * 2,
    );
    isUserScrollingRef.current = false;
    autoFollowRef.current = cached?.autoFollow ?? true;
    const now = Date.now();
    allowIdleGeometryAnchorUntilRef.current =
      cached?.autoFollow === false ? 0 : now + OPEN_ANCHOR_SETTLE_MS;
    idleAnchorCeilingRef.current =
      cached?.autoFollow === false ? 0 : now + MAX_OPEN_ANCHOR_WINDOW_MS;
    pendingAutoScrollRef.current = false;
    cancelBottomAnchor();
    scrollOffsetRef.current = cached?.offset ?? 0;
    contentHeightRef.current = 0;
    setIsNearBottom(cached?.autoFollow ?? true);

    // Restore without remounting the FlatList tree. contentOffset only applies
    // on first mount, so explicit scroll is required on thread switches.
    requestAnimationFrame(() => {
      if (!flatListRef.current) {
        return;
      }
      if (cached && cached.offset > 0 && cached.autoFollow === false) {
        markProgrammaticScroll(120);
        flatListRef.current.scrollToOffset({
          animated: false,
          offset: cached.offset,
        });
        return;
      }
      scheduleBottomAnchor(false);
    });
  }, [
    cancelBottomAnchor,
    markProgrammaticScroll,
    scheduleBottomAnchor,
    scrollStateKey,
    sessionId,
  ]);

  const currentLatestUserId = useMemo(
    () => latestUserMessageId(messages),
    [messages],
  );

  useEffect(() => {
    const sameSession = lastPromptSessionKeyRef.current === transcriptCacheKey;
    const prevUserId = lastSeenUserMessageIdRef.current;
    lastPromptSessionKeyRef.current = transcriptCacheKey;
    lastSeenUserMessageIdRef.current = currentLatestUserId;

    // When the user sends a new prompt inside the active session, always
    // re-engage bottom tracking even if they were scrolled up or had an
    // accordion expanded beforehand.
    if (
      sameSession &&
      currentLatestUserId !== null &&
      currentLatestUserId !== prevUserId
    ) {
      const now = Date.now();
      autoFollowRef.current = true;
      isUserScrollingRef.current = false;
      allowIdleGeometryAnchorUntilRef.current = now + OPEN_ANCHOR_SETTLE_MS;
      idleAnchorCeilingRef.current = now + MAX_OPEN_ANCHOR_WINDOW_MS;
      setIsNearBottom(true);
      scheduleBottomAnchor(false);
    }
  }, [currentLatestUserId, scheduleBottomAnchor, transcriptCacheKey]);

  useEffect(() => {
    const wasLoading = wasLoadingRef.current;
    wasLoadingRef.current = isLoading;
    if (wasLoading && !isLoading && autoFollowRef.current && messageCount > 0) {
      const now = Date.now();
      allowIdleGeometryAnchorUntilRef.current = now + OPEN_ANCHOR_SETTLE_MS;
      idleAnchorCeilingRef.current = now + MAX_OPEN_ANCHOR_WINDOW_MS;
      scheduleBottomAnchor(false);
    }
  }, [isLoading, messageCount, scheduleBottomAnchor]);

  useEffect(() => {
    if (messageCount !== lastAnchoredMessageCountRef.current) {
      lastAnchoredMessageCountRef.current = messageCount;
      if (autoFollowRef.current) {
        const now = Date.now();
        allowIdleGeometryAnchorUntilRef.current = now + OPEN_ANCHOR_SETTLE_MS;
        idleAnchorCeilingRef.current = now + MAX_OPEN_ANCHOR_WINDOW_MS;
        scheduleBottomAnchor(false);
      }
    }
  }, [messageCount, scheduleBottomAnchor]);

  useEffect(() => {
    if (!isActive || messageCount !== 0) {
      return;
    }
    pendingAutoScrollRef.current = false;
    autoFollowRef.current = true;
    cancelBottomAnchor();
    scrollOffsetRef.current = 0;
    setIsNearBottom(true);
  }, [cancelBottomAnchor, isActive, messageCount]);

  const maintainBottomAfterGeometryChange = useCallback(() => {
    if (!isActive || !autoFollowRef.current) return;
    if (isUserDraggingRef.current) {
      queueAutoScroll(false);
      return;
    }

    // Geometry callbacks are the sole auto-follow authority. The native list
    // receives one coalesced end request after the new layout is committed.
    setIsNearBottom(true);
    scheduleBottomAnchor(false);
  }, [isActive, queueAutoScroll, scheduleBottomAnchor]);

  useEffect(() => {
    if (!isActive || !scrollToMessageId) {
      return;
    }

    if (turnContainsMessage(liveTurn, scrollToMessageId)) {
      autoFollowRef.current = false;
      requestAnimationFrame(() => {
        markProgrammaticScroll();
        const rowIndex = findTranscriptRowIndex(
          transcriptRows,
          scrollToMessageId,
        );
        if (rowIndex >= 0) {
          flatListRef.current?.scrollToIndex({
            index: rowIndex,
            animated: true,
            viewPosition: 0.35,
          });
        } else {
          // Only the actively changing tail message remains in the footer.
          flatListRef.current?.scrollToEnd({ animated: true });
        }
        onScrollTargetHandled?.();
      });
      return;
    }

    const targetIndex = findTurnIndexForMessage(
      historicalTurns,
      scrollToMessageId,
    );
    if (targetIndex < 0) {
      onScrollTargetHandled?.();
      return;
    }

    const firstVisibleHistoricalIndex = historicalTurns.length -
      visibleHistoricalTurns.length;
    if (targetIndex < firstVisibleHistoricalIndex) {
      setHistoryWindow({
        key: transcriptCacheKey,
        count: historicalTurns.length - targetIndex,
        sourceLength: historicalTurns.length,
        preserveRevealedWindow: true,
      });
      return;
    }

    autoFollowRef.current = false;
    requestAnimationFrame(() => {
      markProgrammaticScroll();
      const visibleRowIndex = findTranscriptRowIndex(
        transcriptRows,
        scrollToMessageId,
      );
      if (visibleRowIndex < 0) {
        onScrollTargetHandled?.();
        return;
      }
      flatListRef.current?.scrollToIndex({
        index: visibleRowIndex,
        animated: true,
        viewPosition: 0.35,
      });
      onScrollTargetHandled?.();
    });
  }, [
    historicalTurns,
    isActive,
    liveTurn,
    markProgrammaticScroll,
    onScrollTargetHandled,
    scrollToMessageId,
    transcriptRows,
    transcriptCacheKey,
    visibleHistoricalTurns.length,
  ]);

  const renderTranscriptRow = useCallback(
    ({ item }: { item: TranscriptMessageRow }) => (
      <TranscriptMessageRowView
        row={item}
        isLastTranscriptMessage={false}
        isStreaming={false}
        isThinking={false}
        activeToolCallId={activeToolCallId}
        sessionId={sessionId}
        onApproveTool={onApproveTool}
        onDenyTool={onDenyTool}
        onSubmitToolResult={onSubmitToolResult}
        onPlanConfirm={onPlanConfirm}
      />
    ),
    [
      activeToolCallId,
      onApproveTool,
      onDenyTool,
      onPlanConfirm,
      onSubmitToolResult,
      sessionId,
    ],
  );

  const liveFooter = useMemo(() => {
    if (!liveFooterRow) {
      return <View style={styles.liveFooterSpacer} />;
    }

    return (
      <View style={styles.liveFooter}>
        <TranscriptMessageRowView
          row={liveFooterRow}
          isLastTranscriptMessage
          isStreaming={isStreaming}
          isThinking={isThinking}
          activeToolCallId={activeToolCallId}
          sessionId={sessionId}
          onApproveTool={onApproveTool}
          onDenyTool={onDenyTool}
          onSubmitToolResult={onSubmitToolResult}
          onPlanConfirm={onPlanConfirm}
        />
      </View>
    );
  }, [
    activeToolCallId,
    isStreaming,
    isThinking,
    liveFooterRow,
    onApproveTool,
    onDenyTool,
    onPlanConfirm,
    onSubmitToolResult,
    sessionId,
  ]);

  const isAndroid = Platform.OS === "android";
  const blurTarget = useAdaptiveMaterialBlurTarget();
  const hasMessages = messages.length > 0;
  const useSharedAndroidBackdrop =
    HAS_MITSURO_ANDROID_BACKDROP_BLUR && Boolean(blurTarget);
  const backdropClearColor = useMemo(() => {
    const processed = processColor(t.background);
    return typeof processed === "number" ? processed : undefined;
  }, [t.background]);

  const keyExtractor = useCallback((row: TranscriptMessageRow) => row.id, []);

  const handleScrollBeginDrag = useCallback(() => {
    isUserDraggingRef.current = true;
    isUserScrollingRef.current = true;
    cancelBottomAnchor();
    Keyboard.dismiss();
  }, [cancelBottomAnchor]);

  const handleScrollEndDrag = useCallback(
    (event: NativeSyntheticEvent<NativeScrollEvent>) => {
      isUserDraggingRef.current = false;
      const velocityY = event.nativeEvent.velocity?.y ?? 0;
      if (Math.abs(velocityY) < 0.05) {
        isUserScrollingRef.current = false;
      }
      updateNearBottom();
      flushAutoScroll();
    },
    [flushAutoScroll, updateNearBottom],
  );

  const handleMomentumScrollBegin = useCallback(() => {
    isUserScrollingRef.current = true;
  }, []);

  const handleMomentumScrollEnd = useCallback(() => {
    isUserDraggingRef.current = false;
    isUserScrollingRef.current = false;
    updateNearBottom();
    flushAutoScroll();
  }, [flushAutoScroll, updateNearBottom]);

  const handleListLayout = useCallback(
    (event: { nativeEvent: { layout: { height: number } } }) => {
      markFirstPaintReady();
      const nextHeight = event.nativeEvent.layout.height;
      if (nextHeight !== listHeightRef.current) {
        listHeightRef.current = nextHeight;
        maintainBottomAfterGeometryChange();
      }
    },
    [maintainBottomAfterGeometryChange, markFirstPaintReady],
  );

  const handleContentSizeChange = useCallback(
    (_width: number, height: number) => {
      markFirstPaintReady();
      if (height === contentHeightRef.current) return;
      contentHeightRef.current = height;
      const now = Date.now();
      const withinIdleAnchorWindow =
        now <= allowIdleGeometryAnchorUntilRef.current;
      if (isStreaming || isLoading || withinIdleAnchorWindow) {
        if (autoFollowRef.current && withinIdleAnchorWindow) {
          allowIdleGeometryAnchorUntilRef.current = Math.min(
            idleAnchorCeilingRef.current,
            now + IDLE_GROWTH_EXTEND_MS,
          );
        }
        maintainBottomAfterGeometryChange();
      } else {
        updateNearBottom(scrollOffsetRef.current, { allowEnable: false });
      }
    },
    [
      isLoading,
      isStreaming,
      maintainBottomAfterGeometryChange,
      markFirstPaintReady,
      updateNearBottom,
    ],
  );

  const handleScrollToIndexFailed = useCallback(
    ({ index }: { index: number }) => {
      const clampedIndex = Math.max(
        0,
        Math.min(index, Math.max(transcriptRows.length - 1, 0)),
      );
      requestAnimationFrame(() => {
        if (transcriptRows.length === 0) {
          flatListRef.current?.scrollToEnd({ animated: true });
          return;
        }
        flatListRef.current?.scrollToIndex({
          index: clampedIndex,
          animated: true,
          viewPosition: 0.35,
        });
      });
    },
    [transcriptRows.length],
  );

  const listContentContainerStyle = useMemo(
    () => [
      styles.list,
      isDesktop && styles.listDesktop,
      {
        paddingTop: listTopPadding,
        paddingBottom: listBottomPadding,
      },
    ],
    [isDesktop, listBottomPadding, listTopPadding],
  );

  useLayoutEffect(() => {
    if (!isAndroid || useSharedAndroidBackdrop || !blurTarget) return;
    blurTarget.notifyBlurTargetReady();
  }, [blurTarget, isAndroid, useSharedAndroidBackdrop]);

  const backdropContent = !hasMessages ? (
    <Pressable style={styles.empty} onPress={Keyboard.dismiss}>
      {isLoading ? <ConversationSkeleton /> : emptyState}
    </Pressable>
  ) : (
      <FlatList
        ref={flatListRef}
        data={transcriptRows}
        keyExtractor={keyExtractor}
        // Completed messages are isolated from live tail stream ticks.
        extraData={liveFooterRow?.id ?? "no-live"}
        // Keep three viewports on either side mounted. The previous one-row,
        // three-window policy could be outrun by a normal phone fling and
        // exposed blank cells while expensive Markdown rows caught up.
        windowSize={7}
        maxToRenderPerBatch={6}
        initialNumToRender={8}
        updateCellsBatchingPeriod={32}
        // Native Android content-only alpha fading edges: fades scrolling text
        // cleanly at top & bottom without tinting or banding the background.
        fadingEdgeLength={isAndroid ? { start: 72, end: 112 } : undefined}
        // removeClippedSubviews is a known native crash source on iOS New
        // Architecture with nested message/tool cells and absolute chrome.
        removeClippedSubviews={false}
        onScrollBeginDrag={handleScrollBeginDrag}
        onScrollEndDrag={handleScrollEndDrag}
        onMomentumScrollBegin={handleMomentumScrollBegin}
        onMomentumScrollEnd={handleMomentumScrollEnd}
        onScroll={handleListScroll}
        scrollEventThrottle={32}
        contentOffset={{
          x: 0,
          y: restoredScrollStateRef.current?.offset ?? 0,
        }}
        renderItem={renderTranscriptRow}
        ListFooterComponent={liveFooter}
        maintainVisibleContentPosition={historyWindow.preserveRevealedWindow
          ? { minIndexForVisible: 0 }
          : undefined}
        style={styles.flex}
        contentContainerStyle={listContentContainerStyle}
        onLayout={handleListLayout}
        onContentSizeChange={handleContentSizeChange}
        onScrollToIndexFailed={handleScrollToIndexFailed}
        keyboardDismissMode="interactive"
        keyboardShouldPersistTaps="handled"
        showsVerticalScrollIndicator={false}
      />
  );

  // One permanent backdrop target wraps empty and populated states alike so
  // switching threads never unmounts native blur targets or remounts glass.
  return (
    <TranscriptAutoFollowContext.Provider value={pauseAutoFollowForDisclosure}>
    <View style={[styles.flex, { backgroundColor: t.background }]}>
      {useSharedAndroidBackdrop && blurTarget ? (
        <MitsuroBackdropTargetView
          targetKey={blurTarget.targetKey}
          blurRadius={18}
          clearColor={backdropClearColor}
          paused={blurTarget.suspended}
          style={[styles.flex, { backgroundColor: t.background }]}
        >
          {backdropContent}
        </MitsuroBackdropTargetView>
      ) : isAndroid && blurTarget ? (
        <BlurTargetView
          ref={blurTarget.ref}
          style={[styles.flex, { backgroundColor: t.background }]}
        >
          {backdropContent}
        </BlurTargetView>
      ) : backdropContent}

      {!hasMessages || isAndroid ? null : (
        <>
          <View
            style={[
              styles.edgeMask,
              styles.edgeMaskTop,
              styles.ignorePointerEvents,
              { height: topFadeHeight, top: topFadeOffset },
            ]}
          >
            {isDesktop
              ? (
                <BlurView
                  intensity={18}
                  tint={blurTint}
                  style={StyleSheet.absoluteFill}
                />
              )
              : null}
            <LinearGradient
              colors={isDesktop
                ? [t.background, `${t.background}b8`, `${t.background}00`]
                : [
                  t.background,
                  `${t.background}c8`,
                  `${t.background}18`,
                  `${t.background}00`,
                ]}
              locations={isDesktop ? [0, 0.42, 1] : [0, 0.28, 0.58, 1]}
              start={{ x: 0.5, y: 0 }}
              end={{ x: 0.5, y: 1 }}
              style={StyleSheet.absoluteFill}
            />
          </View>
          <View
            style={[
              styles.edgeMask,
              styles.edgeMaskBottom,
              styles.ignorePointerEvents,
              { height: bottomScrimHeight, bottom: bottomScrimOffset },
            ]}
          >
            {isDesktop
              ? (
                <BlurView
                  intensity={28}
                  tint={blurTint}
                  style={StyleSheet.absoluteFill}
                />
              )
              : null}
            <LinearGradient
              colors={isDesktop
                ? [`${t.background}00`, `${t.background}d0`, t.background]
                : [
                  `${t.background}00`,
                  `${t.background}20`,
                  `${t.background}d8`,
                  t.background,
                ]}
              locations={isDesktop ? undefined : [0, 0.36, 0.7, 1]}
              start={{ x: 0.5, y: 0 }}
              end={{ x: 0.5, y: 1 }}
              style={StyleSheet.absoluteFill}
            />
          </View>
        </>
      )}
      {hasMessages && showJumpToLatest
        ? (
          <View
            style={[
              styles.jumpToLatestSlot,
              styles.pointerBoxNone,
              { bottom: jumpToLatestBottom ?? (bottomPadding + EDGE_GAP) },
            ]}
          >
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Jump to latest"
              onPress={handleJumpToLatest}
              style={[styles.jumpToLatest, { borderColor: t.glass.border }]}
            >
              <AdaptiveMaterial
                borderRadius={BOTTOM_CONTROL_RADIUS}
                blurIntensity={20}
                tone="regular"
              />
              <View
                style={[styles.jumpToLatestInner, styles.ignorePointerEvents]}
              >
                <ArrowDown size={22} color={t.foreground} strokeWidth={2.1} />
              </View>
            </Pressable>
          </View>
        )
        : null}
    </View>
    </TranscriptAutoFollowContext.Provider>
  );
}

export const ChatTranscript = memo(ChatTranscriptComponent);

interface TranscriptMessageRowViewProps {
  row: TranscriptMessageRow;
  isLastTranscriptMessage: boolean;
  isStreaming: boolean;
  isThinking?: boolean;
  activeToolCallId?: string | null;
  sessionId?: string | null;
  onApproveTool?: (sessionId: string, toolCallId: string) => void;
  onDenyTool?: (sessionId: string, toolCallId: string) => void;
  onSubmitToolResult?: (
    sessionId: string,
    toolCallId: string,
    result: string,
  ) => void | Promise<void>;
  onPlanConfirm?: (
    sessionId: string,
    toolCallId: string,
    choice: "execute" | "abandon",
  ) => void | Promise<void>;
}

const TranscriptMessageRowView = memo(function TranscriptMessageRowView({
  row,
  isLastTranscriptMessage,
  isStreaming,
  isThinking,
  activeToolCallId,
  sessionId,
  onApproveTool,
  onDenyTool,
  onSubmitToolResult,
  onPlanConfirm,
}: TranscriptMessageRowViewProps) {
  const handleApprove = useCallback(
    (toolCallId: string) => {
      if (sessionId && onApproveTool) {
        onApproveTool(sessionId, toolCallId);
      }
    },
    [onApproveTool, sessionId],
  );
  const handleDeny = useCallback(
    (toolCallId: string) => {
      if (sessionId && onDenyTool) {
        onDenyTool(sessionId, toolCallId);
      }
    },
    [onDenyTool, sessionId],
  );
  const handleSubmit = useCallback(
    (toolCallId: string, result: string) => {
      if (sessionId && onSubmitToolResult) {
        return onSubmitToolResult(sessionId, toolCallId, result);
      }
    },
    [onSubmitToolResult, sessionId],
  );
  const handleConfirm = useCallback(
    (toolCallId: string, choice: "execute" | "abandon") => {
      if (sessionId && onPlanConfirm) {
        return onPlanConfirm(sessionId, toolCallId, choice);
      }
    },
    [onPlanConfirm, sessionId],
  );

  return (
    <View
      style={[
        row.isLastMessageInTurn && styles.turn,
        row.isLastMessageInTurn && row.isLive && styles.turnLive,
      ]}
    >
      <MessageBubble
        message={row.message}
        sessionId={sessionId}
        isLast={isLastTranscriptMessage}
        isStreaming={isStreaming}
        isThinking={isThinking}
        activeToolCallId={activeToolCallId}
        onApproveTool={sessionId && onApproveTool ? handleApprove : undefined}
        onDenyTool={sessionId && onDenyTool ? handleDeny : undefined}
        onSubmitToolResult={sessionId && onSubmitToolResult ? handleSubmit : undefined}
        onPlanConfirm={sessionId && onPlanConfirm ? handleConfirm : undefined}
      />
    </View>
  );
}, (previous, next) => (
  previous.row.renderSignature === next.row.renderSignature &&
  previous.row.isLive === next.row.isLive &&
  previous.row.isLastMessageInTurn === next.row.isLastMessageInTurn &&
  previous.isLastTranscriptMessage === next.isLastTranscriptMessage &&
  previous.isStreaming === next.isStreaming &&
  previous.isThinking === next.isThinking &&
  previous.activeToolCallId === next.activeToolCallId &&
  previous.sessionId === next.sessionId &&
  previous.onApproveTool === next.onApproveTool &&
  previous.onDenyTool === next.onDenyTool &&
  previous.onSubmitToolResult === next.onSubmitToolResult &&
  previous.onPlanConfirm === next.onPlanConfirm
));

const styles = StyleSheet.create({
  flex: {
    flex: 1,
  },
  pointerBoxNone: {
    pointerEvents: "box-none",
  },
  ignorePointerEvents: {
    pointerEvents: "none",
  },
  empty: {
    flex: 1,
  },
  list: {
    paddingHorizontal: 16,
  },
  listDesktop: {
    // Parent desktopChatColumn already caps width; fill the fluid band.
    width: "100%",
    maxWidth: "100%",
    // Slightly tighter side pad so messages expand with the window.
    paddingHorizontal: 12,
  },
  turn: {
    marginBottom: 12,
  },
  turnLive: {
    marginBottom: 14,
  },
  liveFooter: {
    // Keep footer spacing identical to previous in-list last turn spacing.
  },
  liveFooterSpacer: {
    height: 0,
  },
  edgeMask: {
    position: "absolute",
    left: 0,
    right: 0,
  },
  edgeMaskTop: {
    position: "absolute",
    top: 0,
  },
  edgeMaskBottom: {
    position: "absolute",
  },
  jumpToLatestSlot: {
    position: "absolute",
    right: BOTTOM_CONTROL_INSET,
    width: BOTTOM_CONTROL_SIZE,
    alignItems: "center",
    zIndex: 60,
  },
  jumpToLatest: {
    width: BOTTOM_CONTROL_SIZE,
    height: BOTTOM_CONTROL_SIZE,
    alignItems: "center",
    justifyContent: "center",
    position: "relative",
    borderRadius: BOTTOM_CONTROL_RADIUS,
    overflow: "hidden",
    borderWidth: StyleSheet.hairlineWidth,
  },
  jumpToLatestInner: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    position: "relative",
    zIndex: 1,
  },
});
